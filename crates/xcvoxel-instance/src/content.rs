//! Installed mods, resource packs, shaders and data packs of an instance.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use xcvoxel_core::{ContentType, LoaderKind, ZipReader, copy_game_dir, in_parallel, safe_join};
use xcvoxel_net::{HashAlgorithm, hash_bytes};

use crate::error::{InstanceError, InstanceResult};
use crate::index::{ContentIndex, TrackedFile, enabled_name};
use crate::mod_meta::{
    DependencyKind, ModMetadata, PackMetadata, descriptions, for_loader, inspect_pack,
};
use crate::pack_format::{self, Formats};

pub const DISABLED_SUFFIX: &str = ".disabled";

const ICON_LIMIT: u64 = 8 * 1024 * 1024;
const ICON_SIZE: u32 = 96;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ContentKind {
    Mod,
    ResourcePack,
    Shader,
    DataPack,
}

impl ContentKind {
    pub const ALL: [Self; 4] = [Self::Mod, Self::ResourcePack, Self::Shader, Self::DataPack];

    pub fn dir_name(self) -> &'static str {
        match self {
            Self::Mod => "mods",
            Self::ResourcePack => "resourcepacks",
            Self::Shader => "shaderpacks",
            // Folder read by the common "global data pack" mods.
            Self::DataPack => "datapacks",
        }
    }

    pub fn from_content_type(content: ContentType) -> Option<Self> {
        match content {
            ContentType::Mod => Some(Self::Mod),
            ContentType::ResourcePack => Some(Self::ResourcePack),
            ContentType::Shader => Some(Self::Shader),
            ContentType::DataPack => Some(Self::DataPack),
            ContentType::Modpack | ContentType::World => None,
        }
    }

    pub fn content_type(self) -> ContentType {
        match self {
            Self::Mod => ContentType::Mod,
            Self::ResourcePack => ContentType::ResourcePack,
            Self::Shader => ContentType::Shader,
            Self::DataPack => ContentType::DataPack,
        }
    }

    fn accepts(self, path: &Path) -> bool {
        let name = path.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase());
        let Some(name) = name else { return false };
        let name = enabled_name(&name);
        match self {
            Self::Mod => name.ends_with(".jar") || name.ends_with(".litemod"),
            _ => name.ends_with(".zip") || path.is_dir(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentItem {
    pub kind: ContentKind,
    /// Name on disk, including `.disabled`.
    pub file_name: String,
    pub path: PathBuf,
    pub enabled: bool,
    pub size: u64,
    /// Last modification time as Unix seconds (0 if unavailable).
    pub modified: i64,
    /// What the file says to the mod loader of the instance.
    pub meta: Option<ModMetadata>,
    pub pack: Option<PackMetadata>,
    /// Icon copied out of the archive.
    pub icon: Option<PathBuf>,
    pub tracked: Option<TrackedFile>,
}

impl ContentItem {
    pub fn title(&self) -> &str {
        if let Some(meta) = &self.meta {
            return &meta.name;
        }
        if let Some(tracked) = &self.tracked {
            return &tracked.name;
        }
        self.stem()
    }

    /// Name of the file without its ending.
    pub fn stem(&self) -> &str {
        let name = enabled_name(&self.file_name);
        name.rsplit_once('.').map_or(name, |(stem, _)| stem)
    }

    pub fn version(&self) -> Option<&str> {
        let from_file = self.meta.as_ref().map(|meta| meta.version.as_str());
        let from_store = self.tracked.as_ref().map(|tracked| tracked.version_name.as_str());
        from_file.filter(|v| !v.is_empty()).or(from_store).filter(|v| !v.is_empty())
    }

    fn pack_formats(&self) -> Option<Formats> {
        // Some shaders have formats as well, but the game does not look at them.
        self.pack.as_ref().filter(|_| self.kind != ContentKind::Shader)?.formats
    }

    /// The oldest and the newest Minecraft release a pack says it is made for.
    pub fn mc_versions(&self) -> Option<(String, String)> {
        pack_format::releases_for(self.kind, self.pack_formats()?)
    }

    /// The Minecraft version ranges a mod declares it needs, if any.
    pub fn mc_requirement(&self) -> Option<String> {
        if self.kind != ContentKind::Mod {
            return None;
        }
        let ranges: Vec<&str> = self
            .meta
            .as_ref()?
            .dependencies
            .iter()
            .filter(|dep| dep.id == "minecraft" && dep.kind == DependencyKind::Required)
            .flat_map(|dep| dep.versions.iter().map(String::as_str))
            .map(str::trim)
            .filter(|r| !r.is_empty() && *r != "*" && !r.contains("${"))
            .collect();
        (!ranges.is_empty()).then(|| ranges.join(", "))
    }

    /// Whether the game takes a mod or pack without a version mismatch. `None` where not known.
    pub fn fits(&self, mc_version: &str) -> Option<bool> {
        if self.kind == ContentKind::Mod {
            let meta = self.meta.as_ref()?;
            let is_real = |r: &String| {
                let r = r.trim();
                !r.is_empty() && r != "*" && !r.contains("${")
            };
            let mut has_required = false;
            let mut required_ok = true;
            for dep in meta.dependencies.iter().filter(|dep| dep.id == "minecraft") {
                if !dep.versions.iter().any(is_real) {
                    continue;
                }
                match dep.kind {
                    DependencyKind::Conflict if dep.accepts(mc_version) => return Some(false),
                    DependencyKind::Required => {
                        has_required = true;
                        required_ok &= dep.accepts(mc_version);
                    }
                    _ => {}
                }
            }
            return has_required.then_some(required_ok);
        }
        pack_format::fits(self.kind, self.pack_formats()?, mc_version)
    }

    /// Whether a mod targets the instance's mod loader. `None` where not applicable or unknown.
    pub fn fits_loader(&self, loader: LoaderKind) -> Option<bool> {
        if self.kind != ContentKind::Mod {
            return None;
        }
        let accepted = loader.compatible_mod_loaders();
        if accepted.is_empty() {
            return None;
        }
        let meta = self.meta.as_ref()?;
        if meta.loaders.is_empty() {
            return None;
        }
        let fits = meta.loaders.iter().any(|l| accepted.contains(l));
        let is_unclear =
            loader.shares_description_with().is_some_and(|l| meta.loaders.contains(&l));
        (fits || !is_unclear).then_some(fits)
    }

    /// Whether a mod or pack fits at least one of the given Minecraft versions.
    pub fn fits_any(&self, mc_versions: &[String]) -> Option<bool> {
        let mut saw_false = false;
        for version in mc_versions {
            match self.fits(version) {
                Some(true) => return Some(true),
                Some(false) => saw_false = true,
                None => {}
            }
        }
        saw_false.then_some(false)
    }

    /// Whether a mod or pack is known not to fit the instance's Minecraft version or loader.
    pub fn is_incompatible(&self, mc_version: &str, loader: LoaderKind) -> bool {
        self.fits(mc_version) == Some(false) || self.fits_loader(loader) == Some(false)
    }

    /// Whether a mod or pack is known not to fit any of the accepted Minecraft versions or loader.
    pub fn is_incompatible_with(&self, mc_versions: &[String], loader: LoaderKind) -> bool {
        self.fits_any(mc_versions) == Some(false) || self.fits_loader(loader) == Some(false)
    }
}

#[derive(Clone)]
struct Inspected {
    size: u64,
    modified: Option<SystemTime>,
    /// One for each mod loader.
    metas: Vec<ModMetadata>,
    pack: Option<PackMetadata>,
    icon: Option<PathBuf>,
}

/// Lists content and remembers what it learned about unchanged files.
pub struct ContentScanner {
    icon_dir: PathBuf,
    known: Mutex<HashMap<PathBuf, Inspected>>,
}

impl ContentScanner {
    /// `icon_dir` receives small copies of the icons found in archives.
    pub fn new(icon_dir: PathBuf) -> Self {
        Self { icon_dir, known: Mutex::new(HashMap::new()) }
    }

    pub fn scan(
        &self,
        instance_dir: &Path,
        game_dir: &Path,
        kind: ContentKind,
        loader: LoaderKind,
    ) -> Vec<ContentItem> {
        let index = ContentIndex::new(instance_dir);
        self.scan_dir(&game_dir.join(kind.dir_name()), kind, loader, &index)
    }

    /// Scan any folder, for example the data packs of one world.
    pub fn scan_dir(
        &self,
        dir: &Path,
        kind: ContentKind,
        loader: LoaderKind,
        index: &ContentIndex,
    ) -> Vec<ContentItem> {
        let Ok(entries) = fs::read_dir(dir) else {
            return Vec::new();
        };
        let paths: Vec<PathBuf> = entries
            .flatten()
            .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
            .map(|entry| entry.path())
            .filter(|path| kind.accepts(path))
            .collect();

        let mut items = in_parallel(&paths, |part| {
            part.iter().filter_map(|path| self.item(path, kind, loader, index)).collect()
        });
        items.sort_by_cached_key(|item| (item.title().to_lowercase(), item.file_name.clone()));
        items
    }

    fn item(
        &self,
        path: &Path,
        kind: ContentKind,
        loader: LoaderKind,
        index: &ContentIndex,
    ) -> Option<ContentItem> {
        let file_name = path.file_name()?.to_string_lossy().into_owned();
        let stat = fs::metadata(path).ok()?;
        let modified = stat.modified().ok();
        // Enabling or disabling only renames the file, so remember it under its plain name.
        let key = path.with_file_name(enabled_name(&file_name));
        let remembered = self
            .known
            .lock()
            .ok()
            .and_then(|known| known.get(&key).cloned())
            .filter(|seen| seen.size == stat.len() && seen.modified == modified);
        let info = remembered.unwrap_or_else(|| {
            let info = self.inspect(path, kind, stat.len(), modified);
            if let Ok(mut known) = self.known.lock() {
                known.insert(key, info.clone());
            }
            info
        });
        let modified_secs = modified
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs() as i64);
        Some(ContentItem {
            kind,
            enabled: !file_name.ends_with(DISABLED_SUFFIX),
            path: path.to_path_buf(),
            size: stat.len(),
            modified: modified_secs,
            meta: for_loader(&info.metas, loader).cloned(),
            pack: info.pack,
            icon: info.icon,
            tracked: index.get(kind, &file_name),
            file_name,
        })
    }

    fn inspect(
        &self,
        path: &Path,
        kind: ContentKind,
        size: u64,
        modified: Option<SystemTime>,
    ) -> Inspected {
        let (mut metas, mut pack) = (Vec::new(), None);
        if kind == ContentKind::Mod {
            metas = descriptions(path).unwrap_or_default();
        } else {
            pack = inspect_pack(path).ok().flatten();
        }
        let entry = metas
            .first()
            .and_then(|meta| meta.icon.as_deref())
            .or_else(|| pack.as_ref().and_then(|pack| pack.icon.as_deref()));
        let icon = entry.and_then(|entry| self.store_icon(path, entry));
        Inspected { size, modified, metas, pack, icon }
    }

    /// Save a small PNG of an icon. The name is the hash of the source, so equal icons share it.
    fn store_icon(&self, archive: &Path, entry: &str) -> Option<PathBuf> {
        let bytes = if archive.is_dir() {
            fs::read(safe_join(archive, entry).ok()?).ok()?
        } else {
            ZipReader::open(archive).ok()?.read_limited(entry, ICON_LIMIT).ok()?
        };
        let target = self.icon_dir.join(format!("{}.png", hash_bytes(&bytes, HashAlgorithm::Sha1)));
        if target.is_file() {
            return Some(target);
        }
        write_thumbnail(&bytes, &target, ICON_SIZE).ok()?;
        Some(target)
    }
}

/// Decode an image and save a copy that fits into `size` x `size` pixels as PNG.
pub fn write_thumbnail(bytes: &[u8], target: &Path, size: u32) -> InstanceResult<()> {
    let image_error = |err: image::ImageError| InstanceError::Image {
        path: target.to_path_buf(),
        message: err.to_string(),
    };
    let image = image::load_from_memory(bytes).map_err(image_error)?;
    // Pixel art stays sharp; only shrinking needs smoothing.
    let small = if image.width() > size || image.height() > size {
        image.thumbnail(size, size)
    } else {
        image
    };
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(InstanceError::io(parent))?;
    }
    small.save_with_format(target, image::ImageFormat::Png).map_err(image_error)
}

/// Enable or disable a file by renaming it. Returns the new path.
pub fn set_enabled(path: &Path, enabled: bool) -> InstanceResult<PathBuf> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let plain = enabled_name(&name);
    let wanted = if enabled { plain.to_string() } else { format!("{plain}{DISABLED_SUFFIX}") };
    let target = path.with_file_name(&wanted);
    if target == path {
        return Ok(target);
    }
    if target.exists() {
        return Err(InstanceError::AlreadyExists(wanted));
    }
    fs::rename(path, &target).map_err(InstanceError::io(path))?;
    Ok(target)
}

/// Guess what a dropped file or folder is, by looking inside.
pub fn detect_kind(path: &Path) -> Option<ContentKind> {
    if path.is_dir() {
        // Minecraft worlds contain `level.dat` and belong in `saves/`, not content folders.
        if path.join("level.dat").is_file() {
            return None;
        }
        if path.join("shaders").is_dir() {
            return Some(ContentKind::Shader);
        }
        if path.join("pack.mcmeta").is_file() {
            let data_only = path.join("data").is_dir() && !path.join("assets").is_dir();
            return Some(if data_only { ContentKind::DataPack } else { ContentKind::ResourcePack });
        }
        return None;
    }
    let extension = path.extension()?.to_string_lossy().to_ascii_lowercase();
    match extension.as_str() {
        "jar" | "litemod" => Some(ContentKind::Mod),
        "zip" => {
            let zip = ZipReader::open(path).ok()?;
            let has = |prefix: &str| zip.files().any(|name| name.starts_with(prefix));
            if has("shaders/") {
                Some(ContentKind::Shader)
            } else if zip.contains("pack.mcmeta") {
                let data_only = has("data/") && !has("assets/");
                Some(if data_only { ContentKind::DataPack } else { ContentKind::ResourcePack })
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Copy a file or unzipped pack directory from anywhere into the matching content folder.
pub fn import_file(game_dir: &Path, source: &Path, kind: ContentKind) -> InstanceResult<PathBuf> {
    let name = source.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let target = safe_join(&game_dir.join(kind.dir_name()), &name)?;
    if target.exists() {
        return Err(InstanceError::AlreadyExists(name));
    }
    if source.is_dir() {
        if kind == ContentKind::Mod {
            return Err(InstanceError::Io {
                path: source.to_path_buf(),
                source: std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("{name} is a folder, not a mod archive"),
                ),
            });
        }
        copy_game_dir(source, &target)?;
        return Ok(target);
    }
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(InstanceError::io(parent))?;
    }
    fs::copy(source, &target).map_err(InstanceError::io(source))?;
    Ok(target)
}

/// Something that will likely keep the game from starting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentProblem {
    /// `needed_by` cannot start without the mod `id`.
    MissingDependency {
        id: String,
        needed_by: String,
        versions: Vec<String>,
    },
    /// The mod is there, but in a version the other mod does not accept.
    WrongVersion {
        id: String,
        needed_by: String,
        installed: String,
        versions: Vec<String>,
    },
    Conflict {
        first: String,
        second: String,
    },
    /// Two enabled files contain the same mod.
    Duplicate {
        name: String,
        files: Vec<String>,
    },
    /// The file is made for another mod loader.
    WrongLoader {
        name: String,
        file: String,
    },
    /// The mod declares a Minecraft version range that does not include the instance's version.
    WrongMinecraft {
        name: String,
        file: String,
        required: String,
    },
}

/// Ids that are not files in the `mods` folder.
const BUILTIN_IDS: [&str; 12] = [
    "minecraft",
    "java",
    "fabricloader",
    "fabric-loader",
    "quilt_loader",
    "quilt_base",
    "forge",
    "neoforge",
    "fml",
    "mcp",
    "mixinextras",
    "javafml",
];

/// Check enabled mods for missing dependencies, conflicts, duplicates, wrong loaders and
/// incompatible Minecraft versions.
pub fn find_problems(
    items: &[ContentItem],
    loader: LoaderKind,
    mc_version: &str,
) -> Vec<ContentProblem> {
    find_problems_for(items, loader, &[mc_version.to_string()])
}

/// Like [`find_problems`], accepting mods that fit any version in `mc_versions`.
pub fn find_problems_for(
    items: &[ContentItem],
    loader: LoaderKind,
    mc_versions: &[String],
) -> Vec<ContentProblem> {
    let enabled: Vec<(&ContentItem, &ModMetadata)> = items
        .iter()
        .filter(|item| item.enabled && item.kind == ContentKind::Mod)
        .filter_map(|item| Some((item, item.meta.as_ref()?)))
        .collect();

    let mut problems = Vec::new();
    let mut files_by_id: BTreeMap<&str, Vec<&ContentItem>> = BTreeMap::new();
    let mut installed: HashMap<&str, &str> = HashMap::new();
    for (item, meta) in &enabled {
        files_by_id.entry(&meta.id).or_default().push(item);
        for (id, version) in &meta.embedded {
            installed.entry(id).or_insert(version);
        }
        for id in &meta.provides {
            installed.entry(id).or_insert(&meta.version);
        }
    }
    for (_, meta) in &enabled {
        installed.insert(&meta.id, &meta.version);
    }

    for files in files_by_id.values().filter(|files| files.len() > 1) {
        problems.push(ContentProblem::Duplicate {
            name: files[0].title().to_string(),
            files: files.iter().map(|item| item.file_name.clone()).collect(),
        });
    }

    let accepted = loader.compatible_mod_loaders();
    let mut reported = HashSet::new();
    for (item, meta) in &enabled {
        if !accepted.is_empty()
            && !meta.loaders.is_empty()
            && !meta.loaders.iter().any(|loader| accepted.contains(loader))
        {
            problems.push(ContentProblem::WrongLoader {
                name: meta.name.clone(),
                file: item.file_name.clone(),
            });
            continue;
        }
        if item.fits_any(mc_versions) == Some(false) {
            problems.push(ContentProblem::WrongMinecraft {
                name: meta.name.clone(),
                file: item.file_name.clone(),
                required: item.mc_requirement().unwrap_or_default(),
            });
            continue;
        }
        for dep in &meta.dependencies {
            if BUILTIN_IDS.contains(&dep.id.as_str()) {
                continue;
            }
            let present = installed.get(dep.id.as_str()).copied();
            match (dep.kind, present) {
                (DependencyKind::Required, None) => {
                    if reported.insert(dep.id.clone()) {
                        problems.push(ContentProblem::MissingDependency {
                            id: dep.id.clone(),
                            needed_by: meta.name.clone(),
                            versions: dep.versions.clone(),
                        });
                    }
                }
                (DependencyKind::Required, Some(version)) if !dep.accepts(version) => {
                    problems.push(ContentProblem::WrongVersion {
                        id: dep.id.clone(),
                        needed_by: meta.name.clone(),
                        installed: version.to_string(),
                        versions: dep.versions.clone(),
                    });
                }
                (DependencyKind::Conflict, Some(version)) if dep.accepts(version) => {
                    problems.push(ContentProblem::Conflict {
                        first: meta.name.clone(),
                        second: dep.id.clone(),
                    });
                }
                _ => {}
            }
        }
    }
    problems
}

/// Version of another file of the same mod, read from its name. `sodium-0.8.13+mc1.21.1.jar` is
/// known to be `0.8.13+mc1.21.1`, so `sodium-0.9.0+mc1.21.1.jar` has to be `0.9.0+mc1.21.1`.
/// `None` if the author does not name files alike.
pub fn version_from_name(known: &ContentItem, other_file: &str) -> Option<String> {
    let name = enabled_name(&known.file_name);
    let full = known.meta.as_ref()?.version.as_str();
    let without_build = full.split('+').next().unwrap_or(full);
    [full, without_build].into_iter().filter(|version| !version.is_empty()).find_map(|version| {
        name.match_indices(version).find_map(|(at, _)| {
            let (before, after) = (&name[..at], &name[at + version.len()..]);
            let other = other_file.strip_prefix(before)?.strip_suffix(after)?;
            other.starts_with(|c: char| c.is_ascii_digit()).then(|| other.to_string())
        })
    })
}

/// An enabled mod that works with the installed version of `item`, but not with `new_version`.
pub fn broken_by_update<'a>(
    items: &'a [ContentItem],
    item: &ContentItem,
    new_version: &str,
) -> Option<&'a ContentItem> {
    let meta = item.meta.as_ref().filter(|_| item.enabled)?;
    let breaks = |other: &&ContentItem| {
        let dependencies = other.meta.iter().flat_map(|other| &other.dependencies);
        dependencies.filter(|dep| dep.id == meta.id || meta.provides.contains(&dep.id)).any(|dep| {
            let (works, will_match) = (dep.accepts(&meta.version), dep.accepts(new_version));
            match dep.kind {
                DependencyKind::Required => works && !will_match,
                DependencyKind::Conflict => !works && will_match,
                DependencyKind::Optional => false,
            }
        })
    };
    items.iter().filter(|other| other.enabled && other.path != item.path).find(breaks)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;
    use xcvoxel_core::ZipBuilder;

    use super::*;

    fn add_mod(game_dir: &Path, file: &str, json: &str) {
        let mut zip = ZipBuilder::create(&game_dir.join("mods").join(file)).expect("create");
        zip.add_bytes("fabric.mod.json", json.as_bytes()).expect("add");
        zip.finish().expect("finish");
    }

    fn scan(tmp: &TempDir) -> Vec<ContentItem> {
        ContentScanner::new(tmp.path().join("icons")).scan(
            tmp.path(),
            &tmp.path().join("minecraft"),
            ContentKind::Mod,
            LoaderKind::Fabric,
        )
    }

    #[test]
    fn toggling_keeps_metadata_and_origin() {
        let tmp = TempDir::new().expect("temp dir");
        let game = tmp.path().join("minecraft");
        add_mod(&game, "a.jar", r#"{"id": "a", "name": "Alpha", "version": "1"}"#);
        let tracked =
            TrackedFile { name: "Alpha".into(), file_name: "a.jar".into(), ..Default::default() };
        ContentIndex::new(tmp.path()).put(ContentKind::Mod, &tracked).expect("track");

        let disabled = set_enabled(&game.join("mods/a.jar"), false).expect("disable");
        let items = scan(&tmp);
        assert_eq!((items[0].title(), items[0].enabled), ("Alpha", false));
        assert!(items[0].tracked.is_some());
        set_enabled(&disabled, true).expect("enable");
        assert!(scan(&tmp)[0].enabled);
    }

    #[test]
    fn finds_missing_wrong_duplicate_and_conflicting_mods() {
        let tmp = TempDir::new().expect("temp dir");
        let game = tmp.path().join("minecraft");
        add_mod(
            &game,
            "a.jar",
            r#"{"id": "a", "name": "A", "version": "1", "depends":
                {"minecraft": "*", "lib": ">=2", "gone": "*"}, "breaks": {"bad": "<3"}}"#,
        );
        add_mod(&game, "lib.jar", r#"{"id": "lib", "name": "Lib", "version": "1.5"}"#);
        add_mod(&game, "bad.jar", r#"{"id": "bad", "name": "Bad", "version": "2"}"#);
        add_mod(&game, "bad-copy.jar", r#"{"id": "bad", "name": "Bad", "version": "2"}"#);
        add_mod(&game, "off.jar.disabled", r#"{"id": "off", "depends": {"missing": "*"}}"#);

        let problems = find_problems(&scan(&tmp), LoaderKind::Fabric, "1.21.4");
        let has = |check: fn(&ContentProblem) -> bool| problems.iter().any(check);
        assert_eq!(problems.len(), 4, "{problems:?}");
        assert!(has(|p| matches!(p, ContentProblem::Duplicate { files, .. } if files.len() == 2)));
        assert!(has(|p| matches!(p, ContentProblem::MissingDependency { id, .. } if id == "gone")));
        assert!(has(|p| matches!(p, ContentProblem::WrongVersion { id, .. } if id == "lib")));
        assert!(has(|p| matches!(p, ContentProblem::Conflict { second, .. } if second == "bad")));

        let on_forge = find_problems(&scan(&tmp), LoaderKind::Forge, "1.21.4");
        assert!(on_forge.iter().any(|p| matches!(p, ContentProblem::WrongLoader { .. })));
    }

    #[test]
    fn flags_mods_made_for_another_minecraft_version() {
        let tmp = TempDir::new().expect("temp dir");
        let game = tmp.path().join("minecraft");
        add_mod(
            &game,
            "old.jar",
            r#"{"id": "old", "name": "Old Mod", "version": "1.0",
                "depends": {"minecraft": "~1.20.1", "missing_old_dep": "*"}}"#,
        );
        add_mod(
            &game,
            "ok.jar",
            r#"{"id": "ok", "name": "OK Mod", "version": "2.0",
                "depends": {"minecraft": ">=1.21 <1.21.5"}}"#,
        );
        add_mod(
            &game,
            "any.jar",
            r#"{"id": "any", "name": "Any Mod", "version": "1.0", "depends": {"minecraft": "*"}}"#,
        );
        add_mod(
            &game,
            "disabled-old.jar.disabled",
            r#"{"id": "dis", "name": "Disabled Old", "version": "1.0",
                "depends": {"minecraft": "1.19.4"}}"#,
        );

        let items = scan(&tmp);
        let old = items.iter().find(|i| i.title() == "Old Mod").expect("old");
        let ok = items.iter().find(|i| i.title() == "OK Mod").expect("ok");
        let any = items.iter().find(|i| i.title() == "Any Mod").expect("any");
        let dis = items.iter().find(|i| i.title() == "Disabled Old").expect("dis");

        assert_eq!(old.fits("1.21.4"), Some(false));
        assert_eq!(old.fits("1.20.1"), Some(true));
        assert_eq!(old.mc_requirement().as_deref(), Some("~1.20.1"));
        assert!(old.is_incompatible("1.21.4", LoaderKind::Fabric));
        assert!(!old.is_incompatible("1.20.1", LoaderKind::Fabric));
        assert_eq!(ok.fits("1.21.4"), Some(true));
        assert_eq!(any.fits("1.21.4"), None);
        assert_eq!(any.mc_requirement(), None);
        assert!(dis.is_incompatible("1.21.4", LoaderKind::Fabric));

        // Disabled incompatible mods are marked on their row via `is_incompatible`,
        // while `find_problems` only reports enabled mods and skips deps of wrong-MC mods.
        let problems = find_problems(&items, LoaderKind::Fabric, "1.21.4");
        assert_eq!(
            problems,
            vec![ContentProblem::WrongMinecraft {
                name: "Old Mod".into(),
                file: "old.jar".into(),
                required: "~1.20.1".into(),
            }]
        );

        let accepted = vec!["1.21.4".to_string(), "1.20.1".to_string()];
        assert_eq!(old.fits_any(&accepted), Some(true));
        assert!(!old.is_incompatible_with(&accepted, LoaderKind::Fabric));
        let accepted_problems = find_problems_for(&items, LoaderKind::Fabric, &accepted);
        assert!(
            !accepted_problems.iter().any(|p| matches!(p, ContentProblem::WrongMinecraft { .. })),
            "extra compatible version should clear WrongMinecraft: {accepted_problems:?}"
        );
        assert!(accepted_problems.iter().any(|p| matches!(
            p,
            ContentProblem::MissingDependency { id, .. } if id == "missing_old_dep"
        )));
    }

    #[test]
    fn updates_that_break_another_mod_are_noticed() {
        let tmp = TempDir::new().expect("temp dir");
        let game = tmp.path().join("minecraft");
        let lib = r#"{"id": "lib", "name": "Lib", "version": "0.8.13+mc1.21.1"}"#;
        add_mod(&game, "lib-fabric-0.8.13+mc1.21.1.jar", lib);
        add_mod(&game, "a.jar", r#"{"id": "a", "version": "1", "depends": {"lib": ["0.8.x"]}}"#);
        add_mod(&game, "b.jar", r#"{"id": "b", "version": "1", "breaks": {"lib": ">=0.8.20"}}"#);

        let items = scan(&tmp);
        let lib = items.iter().find(|item| item.title() == "Lib").expect("lib");
        let new = |file| version_from_name(lib, file);
        assert_eq!(new("lib-fabric-0.9.0+mc1.21.1.jar").as_deref(), Some("0.9.0+mc1.21.1"));
        assert_eq!(new("lib-fabric-0.9.0+mc26.1.jar").as_deref(), Some("0.9.0+mc26.1"));
        assert_eq!(new("lib_0.9.0.jar"), None);

        let breaks = |version| broken_by_update(&items, lib, version).map(|m| m.file_name.as_str());
        assert_eq!(breaks("0.8.14+mc1.21.1"), None);
        assert_eq!(breaks("0.9.0+mc1.21.1"), Some("a.jar"));
        assert_eq!(breaks("0.8.21+mc1.21.1"), Some("b.jar"));
    }

    #[test]
    fn dropped_files_are_recognized_by_their_content() {
        let tmp = TempDir::new().expect("temp dir");
        let make = |name: &str, entry: &str| {
            let path = tmp.path().join(name);
            let mut zip = ZipBuilder::create(&path).expect("create");
            zip.add_bytes("pack.mcmeta", b"{}").expect("add");
            zip.add_bytes(entry, b"x").expect("add");
            zip.finish().expect("finish");
            path
        };
        assert_eq!(detect_kind(&make("s.zip", "shaders/a.fsh")), Some(ContentKind::Shader));
        assert_eq!(detect_kind(&make("r.zip", "assets/a.png")), Some(ContentKind::ResourcePack));
        assert_eq!(detect_kind(&make("d.zip", "data/a.json")), Some(ContentKind::DataPack));
        assert_eq!(detect_kind(Path::new("notes.txt")), None);

        let game = tmp.path().join("minecraft");
        let source = tmp.path().join("r.zip");
        import_file(&game, &source, ContentKind::ResourcePack).expect("import");
        assert!(matches!(
            import_file(&game, &source, ContentKind::ResourcePack),
            Err(InstanceError::AlreadyExists(_))
        ));

        // Unzipped pack directories are also recognized and imported cleanly.
        let rp_dir = tmp.path().join("MyPack");
        fs::create_dir_all(rp_dir.join("assets")).expect("dir");
        fs::write(rp_dir.join("pack.mcmeta"), b"{}").expect("mcmeta");
        assert_eq!(detect_kind(&rp_dir), Some(ContentKind::ResourcePack));
        let imported = import_file(&game, &rp_dir, ContentKind::ResourcePack).expect("import dir");
        assert!(imported.join("pack.mcmeta").is_file());

        let dp_dir = tmp.path().join("MyData");
        fs::create_dir_all(dp_dir.join("data")).expect("dir");
        fs::write(dp_dir.join("pack.mcmeta"), b"{}").expect("mcmeta");
        assert_eq!(detect_kind(&dp_dir), Some(ContentKind::DataPack));

        let sh_dir = tmp.path().join("MyShader");
        fs::create_dir_all(sh_dir.join("shaders")).expect("dir");
        assert_eq!(detect_kind(&sh_dir), Some(ContentKind::Shader));

        let world_dir = tmp.path().join("MyWorld");
        fs::create_dir_all(&world_dir).expect("dir");
        fs::write(world_dir.join("level.dat"), b"x").expect("level");
        fs::write(world_dir.join("pack.mcmeta"), b"{}").expect("mcmeta");
        assert_eq!(detect_kind(&world_dir), None);
    }
}
