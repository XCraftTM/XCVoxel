//! Share an instance as a pack.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde_json::json;
use xcvoxel_core::{LoaderKind, ZipBuilder, list_files};
use xcvoxel_instance::content::DISABLED_SUFFIX;
use xcvoxel_instance::{ContentIndex, ContentKind, InstanceSettings, TrackedFile};
use xcvoxel_net::{FileHashes, HashAlgorithm, hash_file, verify_file};

use crate::model::{PackError, PackResult};
use crate::read::prism::{Component, INSTANCE_FOLDERS, MmcPack};
use crate::read::xcvpack::{self, PackSettings, StoreRef, XcvPack};

/// Servers `.mrpack` files may link to, as the format demands.
const MRPACK_HOSTS: [&str; 4] = [
    "https://cdn.modrinth.com/",
    "https://github.com/",
    "https://raw.githubusercontent.com/",
    "https://gitlab.com/",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Mrpack,
    CurseForge,
    Prism,
    Packwiz,
    XcvPack,
}

impl ExportFormat {
    pub const ALL: [Self; 5] =
        [Self::Mrpack, Self::CurseForge, Self::XcvPack, Self::Prism, Self::Packwiz];

    pub fn extension(self) -> &'static str {
        match self {
            Self::Mrpack => "mrpack",
            Self::XcvPack => "xcvpack",
            Self::CurseForge | Self::Prism | Self::Packwiz => "zip",
        }
    }
}

/// Counts of linked vs. embedded files written into an exported modpack.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExportSummary {
    pub linked: usize,
    pub embedded: usize,
}

/// The instance to export.
#[derive(Debug, Clone)]
pub struct ExportSource {
    pub instance_dir: PathBuf,
    pub game_dir: PathBuf,
    pub mc_version: String,
    pub loader: LoaderKind,
    pub loader_version: Option<String>,
    pub icon: Option<PathBuf>,
    /// `(id, name, address)` of the stores the user has set up.
    pub stores: Vec<(String, String, Option<String>)>,
    /// Optional CurseForge `(project_id, file_id)` matches keyed by enabled relative path
    /// (for example `"mods/sodium.jar"`), used by [`ExportFormat::CurseForge`].
    pub cf_matches: HashMap<String, (u32, u32)>,
}

#[derive(Debug, Clone)]
pub struct ExportOptions {
    pub format: ExportFormat,
    pub name: String,
    pub version: String,
    pub summary: String,
    /// Files and folders of the game folder to include, relative to it.
    pub selected: Vec<String>,
}

/// Entries of the game folder, and whether they usually belong into a pack.
pub fn suggested_files(game_dir: &Path) -> Vec<(String, bool)> {
    const WANTED: [&str; 14] = [
        "mods",
        "config",
        "defaultconfigs",
        "resourcepacks",
        "shaderpacks",
        "datapacks",
        "kubejs",
        "scripts",
        "resources",
        "global_packs",
        "openloader",
        "coremods",
        "servers.dat",
        "options.txt",
    ];
    // Never offer things that are private or rebuilt by the game.
    const HIDDEN: [&str; 9] = [
        "logs",
        "crash-reports",
        "usercache.json",
        "usernamecache.json",
        "realms_persistence.json",
        "command_history.txt",
        "webcache",
        "downloads",
        "debug",
    ];
    let Ok(entries) = std::fs::read_dir(game_dir) else { return Vec::new() };
    let mut names: Vec<(String, bool)> = entries
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| !name.starts_with('.') && !HIDDEN.contains(&name.as_str()))
        .map(|name| {
            let wanted = WANTED.contains(&name.as_str());
            (name, wanted)
        })
        .collect();
    names.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    names
}

/// A file of the game folder that is part of the export.
struct Selected {
    relative: String,
    path: PathBuf,
    tracked: Option<TrackedFile>,
}

impl Selected {
    fn is_disabled(&self) -> bool {
        self.relative.ends_with(DISABLED_SUFFIX)
    }

    fn enabled_path(&self) -> &str {
        self.relative.strip_suffix(DISABLED_SUFFIX).unwrap_or(&self.relative)
    }

    fn size(&self) -> u64 {
        std::fs::metadata(&self.path).map_or(0, |meta| meta.len())
    }

    /// The link only helps if it leads to exactly this file.
    fn is_original(&self) -> bool {
        self.tracked
            .as_ref()
            .and_then(|tracked| tracked.hashes.best())
            .is_some_and(|hash| verify_file(&self.path, &hash).unwrap_or(false))
    }

    fn url(&self) -> Option<&str> {
        self.tracked.as_ref()?.url.as_deref().filter(|url| url.starts_with("https://"))
    }
}

/// Write the pack to `target`. Blocks, so call it on a worker thread.
pub fn export_instance(
    source: &ExportSource,
    options: &ExportOptions,
    target: &Path,
) -> PackResult<ExportSummary> {
    let files = select_files(source, options)?;
    let settings = InstanceSettings::load(&source.instance_dir)?;
    let mut zip = ZipBuilder::create(target)?;
    let summary = match options.format {
        ExportFormat::Mrpack => write_mrpack(&mut zip, source, options, &files)?,
        ExportFormat::CurseForge => write_curseforge(&mut zip, source, options, &files, &settings)?,
        ExportFormat::XcvPack => write_xcvpack(&mut zip, source, options, &files, &settings)?,
        ExportFormat::Prism => write_prism(&mut zip, source, options, &files, &settings)?,
        ExportFormat::Packwiz => write_packwiz(&mut zip, source, options, &files)?,
    };
    zip.finish()?;
    Ok(summary)
}

fn select_files(source: &ExportSource, options: &ExportOptions) -> PackResult<Vec<Selected>> {
    let index = ContentIndex::new(&source.instance_dir);
    let mut tracked: BTreeMap<String, TrackedFile> = BTreeMap::new();
    for kind in ContentKind::ALL {
        for file in index.list(kind) {
            tracked.insert(format!("{}/{}", kind.dir_name(), file.file_name), file);
        }
    }
    let is_selected = |path: &str| {
        options.selected.iter().any(|entry| {
            path.strip_prefix(entry.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
    };
    Ok(list_files(&source.game_dir)?
        .into_iter()
        .filter(|(path, _)| is_selected(path))
        .map(|(relative, path)| {
            let mut file = Selected { relative, path, tracked: None };
            file.tracked = tracked.remove(file.enabled_path());
            file
        })
        .collect())
}

fn json_bytes(value: &impl serde::Serialize) -> PackResult<Vec<u8>> {
    serde_json::to_vec_pretty(value).map_err(|err| PackError::Invalid(err.to_string()))
}

fn add_icon(zip: &mut ZipBuilder, source: &ExportSource, name: &str) -> PackResult<()> {
    match &source.icon {
        Some(icon) if icon.is_file() => Ok(zip.add_file(name, icon)?),
        _ => Ok(()),
    }
}

/// Loader names of `.mrpack` and packwiz.
fn loader_id(loader: LoaderKind) -> PackResult<Option<&'static str>> {
    Ok(Some(match loader {
        LoaderKind::Vanilla => return Ok(None),
        LoaderKind::Fabric => "fabric",
        LoaderKind::Quilt => "quilt",
        LoaderKind::Forge => "forge",
        LoaderKind::NeoForge => "neoforge",
        LoaderKind::LiteLoader => "liteloader",
        other => {
            let name = other.display_name();
            return Err(PackError::Invalid(format!("this format does not know {name}")));
        }
    }))
}

fn write_mrpack(
    zip: &mut ZipBuilder,
    source: &ExportSource,
    options: &ExportOptions,
    files: &[Selected],
) -> PackResult<ExportSummary> {
    let mut dependencies = BTreeMap::from([("minecraft", source.mc_version.clone())]);
    if let Some(id) = loader_id(source.loader)? {
        let id = match id {
            "fabric" => "fabric-loader",
            "quilt" => "quilt-loader",
            "liteloader" => {
                return Err(PackError::Invalid("this format does not know LiteLoader".into()));
            }
            other => other,
        };
        dependencies.insert(id, source.loader_version.clone().unwrap_or_default());
    }
    let mut entries = Vec::new();
    let mut summary = ExportSummary::default();
    for file in files {
        let url = file.url().filter(|url| MRPACK_HOSTS.iter().any(|host| url.starts_with(host)));
        match url {
            Some(url) if file.is_original() => {
                summary.linked += 1;
                entries.push(json!({
                    "path": file.enabled_path(),
                    "hashes": {
                        "sha1": hash_file(&file.path, HashAlgorithm::Sha1)?,
                        "sha512": hash_file(&file.path, HashAlgorithm::Sha512)?,
                    },
                    "env": {
                        "client": if file.is_disabled() { "optional" } else { "required" },
                        "server": "optional",
                    },
                    "downloads": [url],
                    "fileSize": file.size(),
                }));
            }
            _ => {
                summary.embedded += 1;
                zip.add_file(&format!("overrides/{}", file.relative), &file.path)?;
            }
        }
    }
    let index = json!({
        "formatVersion": 1,
        "game": "minecraft",
        "versionId": options.version,
        "name": options.name,
        "summary": options.summary,
        "files": entries,
        "dependencies": dependencies,
    });
    zip.add_bytes("modrinth.index.json", &json_bytes(&index)?)?;
    add_icon(zip, source, "icon.png")?;
    Ok(summary)
}

fn write_curseforge(
    zip: &mut ZipBuilder,
    source: &ExportSource,
    options: &ExportOptions,
    files: &[Selected],
    settings: &InstanceSettings,
) -> PackResult<ExportSummary> {
    let mut mod_loaders = Vec::new();
    if let Some(id) = loader_id(source.loader)? {
        if id == "liteloader" {
            return Err(PackError::Invalid("this format does not know LiteLoader".into()));
        }
        let mut ver = source.loader_version.clone().unwrap_or_else(|| "recommended".into());
        // CurseForge names the first NeoForge after its Minecraft version as well.
        if source.loader == LoaderKind::NeoForge && source.mc_version == "1.20.1" {
            ver = format!("1.20.1-{ver}");
        }
        mod_loaders.push(json!({
            "id": format!("{id}-{ver}"),
            "primary": true,
        }));
    }
    let mut manifest_files = Vec::new();
    let mut summary = ExportSummary::default();
    for file in files {
        let tracked_cf = file
            .tracked
            .as_ref()
            .filter(|t| t.store_id == "curseforge" && file.is_original())
            .and_then(|t| {
                Some((t.project_id.parse::<u32>().ok()?, t.version_id.parse::<u32>().ok()?))
            });
        let cf_id = tracked_cf.or_else(|| source.cf_matches.get(file.enabled_path()).copied());
        if let Some((project_id, file_id)) = cf_id {
            summary.linked += 1;
            manifest_files.push(json!({
                "projectID": project_id,
                "fileID": file_id,
                "required": !file.is_disabled(),
            }));
        } else {
            summary.embedded += 1;
            zip.add_file(&format!("overrides/{}", file.relative), &file.path)?;
        }
    }
    let mut minecraft = serde_json::Map::new();
    minecraft.insert("version".into(), json!(source.mc_version));
    minecraft.insert("modLoaders".into(), json!(mod_loaders));
    if let Some(memory) = &settings.game.memory
        && memory.max_mb > 0
    {
        minecraft.insert("recommendedRam".into(), json!(memory.max_mb));
    }
    let manifest = json!({
        "minecraft": minecraft,
        "manifestType": "minecraftModpack",
        "manifestVersion": 1,
        "name": options.name,
        "version": options.version,
        "author": "",
        "files": manifest_files,
        "overrides": "overrides",
    });
    zip.add_bytes("manifest.json", &json_bytes(&manifest)?)?;
    Ok(summary)
}

fn write_xcvpack(
    zip: &mut ZipBuilder,
    source: &ExportSource,
    options: &ExportOptions,
    files: &[Selected],
    settings: &InstanceSettings,
) -> PackResult<ExportSummary> {
    let mut entries = Vec::new();
    let mut stores: Vec<StoreRef> = Vec::new();
    let mut summary = ExportSummary::default();
    for file in files {
        let Some(tracked) = file.tracked.as_ref().filter(|_| file.is_original()) else {
            summary.embedded += 1;
            zip.add_file(&format!("overrides/{}", file.relative), &file.path)?;
            continue;
        };
        summary.linked += 1;
        let store = StoreRef { id: tracked.store_id.clone(), name: String::new(), url: None };
        let known = source.stores.iter().find(|(id, ..)| *id == store.id);
        if stores.iter().all(|other| other.id != store.id) {
            stores.push(match known {
                Some((_, name, url)) => StoreRef { name: name.clone(), url: url.clone(), ..store },
                None => StoreRef { name: store.id.clone(), ..store },
            });
        }
        entries.push(xcvpack::File {
            path: file.enabled_path().to_string(),
            title: Some(tracked.name.clone()),
            urls: file.url().map(str::to_string).into_iter().collect(),
            hashes: FileHashes {
                sha512: Some(hash_file(&file.path, HashAlgorithm::Sha512)?),
                ..tracked.hashes.clone()
            },
            size: Some(file.size()),
            origin: Some(xcvpack::Origin {
                store: tracked.store_id.clone(),
                project: tracked.project_id.clone(),
                version: tracked.version_id.clone(),
            }),
            optional: file.is_disabled(),
        });
    }
    let manifest = XcvPack {
        format_version: xcvpack::FORMAT_VERSION,
        name: options.name.clone(),
        version: options.version.clone(),
        summary: options.summary.clone(),
        mc_version: source.mc_version.clone(),
        loader: source.loader,
        loader_version: source.loader_version.clone(),
        settings: PackSettings {
            memory_mb: settings.game.memory.as_ref().map(|memory| memory.max_mb),
            jvm_preset: settings.game.arguments.as_ref().map(|arguments| arguments.preset),
            lwjgl_version: settings.lwjgl_version.clone(),
            patches: settings.patches.clone(),
        },
        stores,
        files: entries,
    };
    zip.add_bytes("xcvpack.json", &json_bytes(&manifest)?)?;
    for folder in INSTANCE_FOLDERS {
        let path = source.instance_dir.join(folder);
        if path.is_dir() {
            zip.add_dir(&format!("instance/{folder}/"), &path)?;
        }
    }
    add_icon(zip, source, "icon.png")?;
    Ok(summary)
}

fn write_prism(
    zip: &mut ZipBuilder,
    source: &ExportSource,
    options: &ExportOptions,
    files: &[Selected],
    settings: &InstanceSettings,
) -> PackResult<ExportSummary> {
    let mut components = Vec::new();
    if let Some(version) = &settings.lwjgl_version {
        let uid = if version.starts_with('2') { "org.lwjgl" } else { "org.lwjgl3" };
        components.push(Component {
            uid: uid.to_string(),
            version: Some(version.clone()),
            ..Component::default()
        });
    }
    components.push(Component {
        uid: "net.minecraft".to_string(),
        version: Some(source.mc_version.clone()),
        important: true,
        ..Component::default()
    });
    if source.loader != LoaderKind::Vanilla {
        let uid = source.loader.component_uid().ok_or_else(|| {
            let name = source.loader.display_name();
            PackError::Invalid(format!("this format does not know {name}"))
        })?;
        components.push(Component {
            uid: uid.to_string(),
            version: source.loader_version.clone(),
            ..Component::default()
        });
    }
    for patch in &settings.patches {
        let uid = patch.file.trim_end_matches(".json");
        // Files named like a part of the game replace it without an entry of their own.
        if components.iter().all(|component| component.uid != uid) {
            components.push(Component {
                uid: uid.to_string(),
                cached_name: Some(patch.name.clone()),
                disabled: !patch.enabled,
                ..Component::default()
            });
        }
    }
    zip.add_bytes("mmc-pack.json", &json_bytes(&MmcPack { components, format_version: 1 })?)?;

    let escape = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"").replace('\n', "\\n");
    let mut config = format!(
        "[General]\nConfigVersion=1.2\nInstanceType=OneSix\niconKey=xcvoxel_icon\nname=\"{}\"\nnotes=\"{}\"\nExportVersion=\"{}\"\n",
        escape(&options.name),
        escape(&options.summary),
        escape(&options.version),
    );
    if let Some(memory) = &settings.game.memory {
        let (max, min) = (memory.max_mb, memory.min_mb);
        config.push_str(&format!("OverrideMemory=true\nMaxMemAlloc={max}\nMinMemAlloc={min}\n"));
    }
    if let Some(arguments) = settings.game.arguments.as_ref().filter(|args| !args.java.is_empty()) {
        let args = escape(&arguments.java);
        config.push_str(&format!("OverrideJavaArgs=true\nJvmArgs=\"{args}\"\n"));
    }
    zip.add_bytes("instance.cfg", config.as_bytes())?;
    for file in files {
        zip.add_file(&format!("minecraft/{}", file.relative), &file.path)?;
    }
    for folder in INSTANCE_FOLDERS {
        let path = source.instance_dir.join(folder);
        if path.is_dir() {
            zip.add_dir(&format!("{folder}/"), &path)?;
        }
    }
    add_icon(zip, source, "xcvoxel_icon.png")?;
    Ok(ExportSummary { linked: 0, embedded: files.len() })
}

fn write_packwiz(
    zip: &mut ZipBuilder,
    source: &ExportSource,
    options: &ExportOptions,
    files: &[Selected],
) -> PackResult<ExportSummary> {
    let sha256 = |bytes: &[u8]| xcvoxel_net::hash_bytes(bytes, HashAlgorithm::Sha256);
    let mut index = Vec::new();
    let mut summary = ExportSummary::default();
    for file in files {
        let tracked = file.tracked.as_ref().filter(|_| file.is_original());
        let link = tracked.zip(file.url());
        let Some((tracked, url)) = link else {
            summary.embedded += 1;
            zip.add_file(&file.relative, &file.path)?;
            index.push(toml::toml! {
                file = (file.relative.clone())
                hash = (hash_file(&file.path, HashAlgorithm::Sha256)?)
            });
            continue;
        };
        summary.linked += 1;
        let mut meta = toml::Table::new();
        meta.insert("name".into(), tracked.name.clone().into());
        meta.insert("filename".into(), tracked.file_name.clone().into());
        meta.insert("side".into(), "both".into());
        meta.insert(
            "download".into(),
            toml::Value::Table(toml::toml! {
                url = (url.to_string())
                hash-format = "sha512"
                hash = (hash_file(&file.path, HashAlgorithm::Sha512)?)
            }),
        );
        if tracked.store_id == "modrinth" {
            meta.insert(
                "update".into(),
                toml::Value::Table(toml::toml! {
                    modrinth = { mod-id = (tracked.project_id.clone()), version = (tracked.version_id.clone()) }
                }),
            );
        }
        if file.is_disabled() {
            meta.insert(
                "option".into(),
                toml::Value::Table(toml::toml! {
                    optional = true
                    default = false
                }),
            );
        }
        let path = file.enabled_path();
        let stem = path.rsplit_once('.').map_or(path, |(stem, _)| stem);
        let name = format!("{stem}.pw.toml");
        let raw = toml::to_string(&meta).map_err(|err| PackError::Invalid(err.to_string()))?;
        zip.add_bytes(&name, raw.as_bytes())?;
        index.push(toml::toml! {
            file = name
            hash = (sha256(raw.as_bytes()))
            metafile = true
        });
    }
    let mut table = toml::Table::new();
    table.insert("hash-format".into(), "sha256".into());
    table.insert(
        "files".into(),
        index.into_iter().map(toml::Value::Table).collect::<Vec<_>>().into(),
    );
    let index = toml::to_string(&table).map_err(|err| PackError::Invalid(err.to_string()))?;
    zip.add_bytes("index.toml", index.as_bytes())?;

    let mut versions = toml::Table::new();
    versions.insert("minecraft".into(), source.mc_version.clone().into());
    if let Some(id) = loader_id(source.loader)? {
        versions.insert(id.into(), source.loader_version.clone().unwrap_or_default().into());
    }
    let mut pack = toml::Table::new();
    pack.insert("name".into(), options.name.clone().into());
    pack.insert("version".into(), options.version.clone().into());
    pack.insert("description".into(), options.summary.clone().into());
    pack.insert("pack-format".into(), "packwiz:1.1.0".into());
    pack.insert(
        "index".into(),
        toml::Value::Table(toml::toml! {
            file = "index.toml"
            hash-format = "sha256"
            hash = (sha256(index.as_bytes()))
        }),
    );
    pack.insert("versions".into(), toml::Value::Table(versions));
    let pack = toml::to_string(&pack).map_err(|err| PackError::Invalid(err.to_string()))?;
    zip.add_bytes("pack.toml", pack.as_bytes())?;
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;
    use xcvoxel_net::hash_bytes;
    use xcvoxel_store::{FileSource, StoreRegistry};

    use super::*;
    use crate::PackFormat;
    use crate::read::{detect_format, read_pack};

    #[test]
    fn curseforge_names_the_first_neoforge_after_its_minecraft_version() {
        let tmp = TempDir::new().expect("temp dir");
        let source = ExportSource {
            instance_dir: tmp.path().join("i"),
            game_dir: tmp.path().join("i/minecraft"),
            mc_version: "1.20.1".into(),
            loader: LoaderKind::NeoForge,
            loader_version: Some("47.1.79".into()),
            icon: None,
            stores: Vec::new(),
            cf_matches: HashMap::new(),
        };
        let options = ExportOptions {
            format: ExportFormat::CurseForge,
            name: "P".into(),
            version: "1".into(),
            summary: String::new(),
            selected: Vec::new(),
        };
        let target = tmp.path().join("pack.zip");
        export_instance(&source, &options, &target).expect("export");
        let mut zip = xcvoxel_core::ZipReader::open(&target).expect("zip");
        let raw = zip.read("manifest.json").expect("manifest");
        let manifest: serde_json::Value = serde_json::from_slice(&raw).expect("json");
        assert_eq!(manifest["minecraft"]["modLoaders"][0]["id"], "neoforge-1.20.1-47.1.79");
    }

    /// Every format has to be readable by the importer again.
    #[tokio::test]
    async fn exports_can_be_imported_again() {
        let tmp = TempDir::new().expect("temp dir");
        let instance = tmp.path().join("i");
        let game = instance.join("minecraft");
        for (name, content) in [
            ("mods/known.jar", "known"),
            ("mods/off.jar.disabled", "off"),
            ("mods/changed.jar", "changed"),
            ("mods/local.jar", "local"),
            ("config/a.toml", "a"),
            ("logs/latest.log", "secret"),
        ] {
            let path = game.join(name);
            fs::create_dir_all(path.parent().expect("parent")).expect("dir");
            fs::write(path, content).expect("file");
        }
        let index = ContentIndex::new(&instance);
        for (name, content) in [("known", "known"), ("off", "off"), ("changed", "original")] {
            let entry = TrackedFile {
                name: name.into(),
                file_name: format!("{name}.jar"),
                store_id: "modrinth".into(),
                project_id: format!("p-{name}"),
                version_id: "v".into(),
                url: Some(format!("https://cdn.modrinth.com/data/p-{name}/versions/v/{name}.jar")),
                hashes: FileHashes {
                    sha512: Some(hash_bytes(content.as_bytes(), HashAlgorithm::Sha512)),
                    ..FileHashes::default()
                },
                ..TrackedFile::default()
            };
            index.put(ContentKind::Mod, &entry).expect("put");
        }
        let source = ExportSource {
            instance_dir: instance.clone(),
            game_dir: game.clone(),
            mc_version: "1.21.1".into(),
            loader: LoaderKind::NeoForge,
            loader_version: Some("21.1.51".into()),
            icon: None,
            stores: vec![("modrinth".into(), "Modrinth".into(), None)],
            cf_matches: HashMap::from([("mods/known.jar".into(), (238222, 500001))]),
        };
        let suggested = suggested_files(&game);
        assert_eq!(suggested, [("config".to_string(), true), ("mods".to_string(), true)]);

        for format in ExportFormat::ALL {
            let options = ExportOptions {
                format,
                name: "My \"Pack\"".into(),
                version: "2".into(),
                summary: "Line".into(),
                selected: vec!["mods".into(), "config".into()],
            };
            let target = tmp.path().join(format!("{format:?}.{}", format.extension()));
            let summary = export_instance(&source, &options, &target).expect("export");
            let expected = match format {
                ExportFormat::Mrpack => PackFormat::Modrinth,
                ExportFormat::CurseForge => PackFormat::CurseForge,
                ExportFormat::Prism => PackFormat::Prism,
                ExportFormat::Packwiz => PackFormat::Packwiz,
                ExportFormat::XcvPack => PackFormat::XcvPack,
            };
            assert_eq!(detect_format(&target), Some(expected));
            if format == ExportFormat::CurseForge {
                assert_eq!(summary.linked, 1);
                assert_eq!(summary.embedded, 4);
                let mut zip = xcvoxel_core::ZipReader::open(&target).expect("zip");
                let raw = zip.read("manifest.json").expect("manifest");
                let manifest: serde_json::Value = serde_json::from_slice(&raw).expect("json");
                assert_eq!(manifest["minecraft"]["version"], "1.21.1");
                assert_eq!(manifest["minecraft"]["modLoaders"][0]["id"], "neoforge-21.1.51");
                assert_eq!(manifest["files"][0]["projectID"], 238222);
                assert_eq!(manifest["files"][0]["fileID"], 500001);
                assert!(zip.contains("overrides/mods/local.jar"));
                assert!(zip.contains("overrides/config/a.toml"));
                assert!(!zip.contains("overrides/mods/known.jar"));
                continue;
            }
            let pack = read_pack(&target, &StoreRegistry::default()).await.expect("read");
            assert_eq!(pack.plan.name, "My \"Pack\"");
            assert_eq!(pack.plan.loader, LoaderKind::NeoForge);
            assert_eq!(pack.plan.loader_version.as_deref(), Some("21.1.51"));
            let linked: Vec<(&str, bool)> =
                pack.plan.files.iter().map(|file| (file.path.as_str(), file.optional)).collect();
            if format == ExportFormat::Prism {
                assert!(linked.is_empty(), "Prism packs contain all files");
            } else {
                assert_eq!(
                    linked,
                    [("mods/known.jar", false), ("mods/off.jar", true)],
                    "{format:?}"
                );
                assert!(matches!(&pack.plan.files[0].file.source, FileSource::Direct { urls, .. }
                    if urls[0].ends_with("/known.jar")));
                let origin = pack.plan.files[0].origin.as_ref().expect("origin");
                assert_eq!(origin.1, "p-known");
            }
        }
    }
}
