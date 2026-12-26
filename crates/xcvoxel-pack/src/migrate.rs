//! Finds instances of other launchers on this computer and copies them over.
//!
//! The other launcher's files are only read, never changed.

use std::fs;
use std::path::{Path, PathBuf};

use directories::BaseDirs;
use rusqlite::{Connection, OpenFlags, Row};
use serde::Deserialize;
use serde_json::Value;
use xcvoxel_core::{
    ArgumentOptions, LoaderKind, MemoryOptions, OwnOptions, list_files, parse_rfc3339, safe_join,
    user_data_dir,
};
use xcvoxel_instance::{ContentIndex, ContentKind, InstanceSettings, LinkedPack, TrackedFile};
use xcvoxel_store::FileSource;

use crate::model::{PackError, PackResult};
use crate::read::{loader_from_id, meta_file, prism};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SourceLauncher {
    Prism,
    MultiMc,
    Modrinth,
    CurseForge,
    Official,
}

impl SourceLauncher {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Prism => "Prism Launcher",
            Self::MultiMc => "MultiMC",
            Self::Modrinth => "Modrinth App",
            Self::CurseForge => "CurseForge App",
            Self::Official => "Minecraft Launcher",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FoundInstance {
    pub launcher: SourceLauncher,
    pub name: String,
    pub group: Option<String>,
    pub mc_version: String,
    pub loader: LoaderKind,
    pub loader_version: Option<String>,
    /// Folder with `mods`, `saves` and so on.
    pub game_dir: PathBuf,
    /// Folder with `patches` and `jarmods`, for launchers that have them.
    pub instance_dir: Option<PathBuf>,
    /// The user's own picture.
    pub icon: Option<PathBuf>,
    /// Key of an icon that comes with both launchers.
    pub icon_key: Option<String>,
    pub playtime_secs: i64,
    pub last_played: Option<i64>,
    pub settings: InstanceSettings,
}

/// Look in the usual places of all known launchers.
pub fn find_instances() -> Vec<FoundInstance> {
    let (Some(dirs), Some(data)) = (BaseDirs::new(), user_data_dir()) else { return Vec::new() };
    let home = dirs.home_dir();
    let mut found = Vec::new();
    for (name, launcher) in [
        ("PrismLauncher", SourceLauncher::Prism),
        ("PolyMC", SourceLauncher::Prism),
        ("multimc", SourceLauncher::MultiMc),
    ] {
        let flatpak = home.join(".var/app/org.prismlauncher.PrismLauncher/data").join(name);
        for root in [data.join(name), flatpak] {
            found.extend(scan_prism(&root, launcher));
        }
    }
    for name in ["ModrinthApp", "com.modrinth.theseus"] {
        found.extend(scan_modrinth(&data.join(name)));
    }
    for folder in ["curseforge/minecraft/Instances", "Documents/curseforge/minecraft/Instances"] {
        found.extend(scan_curseforge(&home.join(folder)));
    }
    let official = if cfg!(target_os = "windows") {
        data.join(".minecraft")
    } else if cfg!(target_os = "macos") {
        data.join("minecraft")
    } else {
        home.join(".minecraft")
    };
    found.extend(scan_official(&official));
    found
}

/// Look for instances in a folder the user picked.
pub fn scan_folder(folder: &Path) -> Vec<FoundInstance> {
    let mut found = scan_prism(folder, SourceLauncher::Prism);
    if found.is_empty() {
        found = scan_prism_instances(folder, folder, SourceLauncher::Prism);
    }
    if found.is_empty() {
        found = scan_modrinth(folder);
    }
    if found.is_empty() {
        found = scan_curseforge(folder);
    }
    if found.is_empty() {
        found = scan_official(folder);
    }
    found
}

fn subfolders(folder: &Path) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    folders.sort();
    folders
}

fn image(folder: &Path, stem: &str) -> Option<PathBuf> {
    ["png", "webp", "jpg", "jpeg", "gif"]
        .into_iter()
        .map(|ext| folder.join(format!("{stem}.{ext}")))
        .find(|path| path.is_file())
}

/// What comes closest to the icons that are part of Prism Launcher.
const PRISM_ICONS: [(&str, &str); 24] = [
    ("fabricmc", "fabricmc"),
    ("forge", "forge"),
    ("neoforged", "neoforged"),
    ("quiltmc", "quiltmc"),
    ("bee", "minecraft:bee_spawn_egg"),
    ("brick", "minecraft:bricks"),
    ("chicken", "minecraft:chicken_spawn_egg"),
    ("creeper", "minecraft:creeper_head"),
    ("diamond", "minecraft:diamond"),
    ("dirt", "minecraft:dirt"),
    ("enderman", "minecraft:enderman_spawn_egg"),
    ("enderpearl", "minecraft:ender_pearl"),
    ("flame", "minecraft:blaze_powder"),
    ("fox", "minecraft:fox_spawn_egg"),
    ("gear", "minecraft:comparator"),
    ("gold", "minecraft:gold_block"),
    ("iron", "minecraft:iron_block"),
    ("meat", "minecraft:cooked_beef"),
    ("netherstar", "minecraft:nether_star"),
    ("planks", "minecraft:oak_planks"),
    ("skeleton", "minecraft:skeleton_skull"),
    ("steve", "minecraft:player_head"),
    ("stone", "minecraft:stone"),
    ("tnt", "minecraft:tnt"),
];

/// Icon of a Prism instance: a picture of the user or the key of one like it. The default icon
/// is left out, so that the icon of the mod loader takes its place.
fn prism_icon(icons: &Path, game_dir: &Path, key: &str) -> (Option<PathBuf>, Option<String>) {
    let folders = std::iter::once(icons.to_path_buf()).chain(subfolders(icons));
    if let Some(own) = folders.into_iter().find_map(|folder| image(&folder, key)) {
        return (Some(own), None);
    }
    let bundled = key.strip_suffix("_legacy").unwrap_or(key);
    if let Some((_, own)) = PRISM_ICONS.iter().find(|(prism, _)| *prism == bundled) {
        return (None, Some(own.to_string()));
    }
    // Prism keeps a copy of the current icon next to the game's files.
    (image(game_dir, "icon").filter(|_| key != "default"), None)
}

fn scan_prism(root: &Path, launcher: SourceLauncher) -> Vec<FoundInstance> {
    let config = ["prismlauncher.cfg", "polymc.cfg", "multimc.cfg"]
        .into_iter()
        .find_map(|name| fs::read_to_string(root.join(name)).ok())
        .map(|raw| prism::Config::parse(&raw));
    let folder = |key: &str, default: &str| {
        let value = config.as_ref().and_then(|config| config.get(key)).unwrap_or(default);
        root.join(value)
    };
    let instances = folder("InstanceDir", "instances");
    if !instances.is_dir() {
        return Vec::new();
    }
    scan_prism_instances(&instances, &folder("IconsDir", "icons"), launcher)
}

fn scan_prism_instances(
    instances: &Path,
    icons: &Path,
    launcher: SourceLauncher,
) -> Vec<FoundInstance> {
    let groups: Value = fs::read(instances.join("instgroups.json"))
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default();
    let group_of = |folder: &str| {
        groups["groups"].as_object()?.iter().find_map(|(name, group)| {
            let members = group["instances"].as_array()?;
            members.iter().any(|member| member.as_str() == Some(folder)).then(|| name.clone())
        })
    };
    subfolders(instances)
        .into_iter()
        .filter_map(|path| {
            let (plan, settings, config) = prism::read_instance_folder(&path, true).ok()?;
            let folder = path.file_name()?.to_string_lossy().into_owned();
            let game_dir = ["minecraft", ".minecraft"]
                .into_iter()
                .map(|name| path.join(name))
                .find(|path| path.is_dir())?;
            let (icon, icon_key) =
                prism_icon(icons, &game_dir, config.get("iconKey").unwrap_or("default"));
            Some(FoundInstance {
                launcher,
                name: config.get("name").unwrap_or(&folder).to_string(),
                group: group_of(&folder),
                mc_version: plan.mc_version,
                loader: plan.loader,
                loader_version: plan.loader_version,
                icon,
                icon_key,
                game_dir,
                instance_dir: Some(path),
                playtime_secs: config.number("totalTimePlayed").unwrap_or(0),
                last_played: config
                    .number::<i64>("lastLaunchTime")
                    .filter(|time| *time > 0)
                    .map(|time| time / 1000),
                settings,
            })
        })
        .collect()
}

/// The Modrinth App keeps its profiles in a database.
fn scan_modrinth(root: &Path) -> Vec<FoundInstance> {
    let database = root.join("app.db");
    if !database.is_file() {
        return Vec::new();
    }
    // Work on a copy: the app may be running, and opening its database could change files.
    let read = || -> Option<Vec<FoundInstance>> {
        let temp = tempfile::tempdir().ok()?;
        for name in ["app.db", "app.db-wal"] {
            if root.join(name).is_file() {
                fs::copy(root.join(name), temp.path().join(name)).ok()?;
            }
        }
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE;
        let db = Connection::open_with_flags(temp.path().join("app.db"), flags).ok()?;
        let mut query = db.prepare("SELECT * FROM profiles").ok()?;
        let rows = query.query_map([], |row| Ok(modrinth_profile(root, row))).ok()?;
        Some(rows.flatten().flatten().collect())
    };
    read().unwrap_or_default()
}

fn modrinth_profile(root: &Path, row: &Row<'_>) -> Option<FoundInstance> {
    let text = |name: &str| row.get::<_, Option<String>>(name).ok().flatten();
    let number = |name: &str| row.get::<_, Option<i64>>(name).ok().flatten();
    let path = safe_join(&root.join("profiles"), &text("path")?).ok()?;
    let loader = text("mod_loader").and_then(|name| loader_from_id(&name)).unwrap_or_default();
    let groups: Vec<String> =
        text("groups").and_then(|raw| serde_json::from_str(&raw).ok()).unwrap_or_default();
    let pack = text("linked_project_id").zip(text("linked_version_id"));
    path.is_dir().then(|| FoundInstance {
        launcher: SourceLauncher::Modrinth,
        name: text("name").unwrap_or_default(),
        group: groups.into_iter().next(),
        mc_version: text("game_version").unwrap_or_default(),
        loader,
        loader_version: text("mod_loader_version").filter(|_| loader != LoaderKind::Vanilla),
        icon: text("icon_path").map(PathBuf::from).filter(|path| path.is_file()),
        icon_key: None,
        game_dir: path,
        instance_dir: None,
        playtime_secs: number("submitted_time_played").unwrap_or(0)
            + number("recent_time_played").unwrap_or(0),
        last_played: number("last_played"),
        settings: InstanceSettings {
            game: with_memory(number("override_mc_memory_max").and_then(|mb| mb.try_into().ok())),
            pack: pack.map(|(project_id, version_id)| LinkedPack {
                store_id: "modrinth".into(),
                project_id,
                version_id,
                name: text("name").unwrap_or_default(),
                version: String::new(),
            }),
            ..InstanceSettings::default()
        },
    })
}

fn with_memory(max_mb: Option<u32>) -> OwnOptions {
    OwnOptions { memory: max_mb.map(MemoryOptions::up_to), ..OwnOptions::default() }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CurseInstance {
    name: String,
    game_version: String,
    #[serde(default)]
    base_mod_loader: Option<CurseLoader>,
    #[serde(default)]
    installed_addons: Vec<Addon>,
    #[serde(default)]
    last_played: Option<String>,
    #[serde(default)]
    is_memory_override: bool,
    #[serde(default)]
    allocated_memory: Option<u32>,
    #[serde(default, rename = "projectID")]
    project_id: Option<u32>,
    #[serde(default, rename = "fileID")]
    file_id: Option<u32>,
}

#[derive(Deserialize)]
struct CurseLoader {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Addon {
    #[serde(rename = "addonID")]
    addon_id: u32,
    #[serde(default)]
    name: String,
    #[serde(default)]
    installed_file: Option<AddonFile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddonFile {
    id: u32,
    #[serde(default)]
    display_name: String,
    file_name: String,
}

fn read_curse_instance(path: &Path) -> Option<CurseInstance> {
    serde_json::from_slice(&fs::read(path.join("minecraftinstance.json")).ok()?).ok()
}

fn scan_curseforge(instances: &Path) -> Vec<FoundInstance> {
    subfolders(instances)
        .into_iter()
        .filter_map(|path| {
            let raw = read_curse_instance(&path)?;
            let (loader, loader_version) = raw
                .base_mod_loader
                .as_ref()
                .and_then(|loader| {
                    let (id, version) = loader.name.split_once('-')?;
                    // Fabric and Quilt add the Minecraft version: `fabric-0.16.9-1.21.1`.
                    let version =
                        version.trim_end_matches(&format!("-{}", raw.game_version)).to_string();
                    Some((loader_from_id(id)?, Some(version)))
                })
                .unwrap_or_default();
            Some(FoundInstance {
                launcher: SourceLauncher::CurseForge,
                group: None,
                mc_version: raw.game_version,
                loader,
                loader_version,
                game_dir: path,
                instance_dir: None,
                icon: None,
                icon_key: None,
                playtime_secs: 0,
                last_played: raw
                    .last_played
                    .as_deref()
                    .and_then(parse_rfc3339)
                    .filter(|time| *time > 0),
                settings: InstanceSettings {
                    game: with_memory(raw.allocated_memory.filter(|_| raw.is_memory_override)),
                    pack: raw.project_id.zip(raw.file_id).map(|(project, file)| LinkedPack {
                        store_id: "curseforge".into(),
                        project_id: project.to_string(),
                        version_id: file.to_string(),
                        name: raw.name.clone(),
                        version: String::new(),
                    }),
                    ..InstanceSettings::default()
                },
                name: raw.name,
            })
        })
        .collect()
}

/// Folders and files of `.minecraft` that belong to the launcher, not to a profile.
const LAUNCHER_FILES: [&str; 14] = [
    "assets",
    "libraries",
    "versions",
    "bin",
    "runtime",
    "webcache2",
    "logs",
    "crash-reports",
    "launcher_profiles.json",
    "launcher_accounts.json",
    "launcher_log.txt",
    "launcher_settings.json",
    "usercache.json",
    "treatment_tags.json",
];

fn scan_official(root: &Path) -> Vec<FoundInstance> {
    let Some(raw) = fs::read(root.join("launcher_profiles.json")).ok() else { return Vec::new() };
    let Ok(raw) = serde_json::from_slice::<Value>(&raw) else { return Vec::new() };
    let Some(profiles) = raw["profiles"].as_object() else { return Vec::new() };
    let mut found: Vec<FoundInstance> = Vec::new();
    for profile in profiles.values() {
        let Some(id) = profile["lastVersionId"].as_str() else { continue };
        let (mc_version, loader, loader_version) = parse_version_id(root, id);
        let Some(mc_version) = mc_version else { continue };
        let last_played =
            profile["lastUsed"].as_str().and_then(parse_rfc3339).filter(|time| *time > 100_000_000);
        // The two default profiles always exist, even if nobody ever used them.
        if last_played.is_none() {
            continue;
        }
        let game_dir = profile["gameDir"].as_str().map_or_else(|| root.into(), PathBuf::from);
        let name = profile["name"].as_str().filter(|name| !name.trim().is_empty());
        if !game_dir.is_dir() {
            continue;
        }
        let arguments = profile["javaArgs"]
            .as_str()
            .map(|java| ArgumentOptions { java: java.into(), ..ArgumentOptions::default() });
        found.push(FoundInstance {
            launcher: SourceLauncher::Official,
            name: name.map_or_else(|| format!("Minecraft {mc_version}"), str::to_string),
            group: None,
            mc_version,
            loader,
            loader_version,
            game_dir,
            instance_dir: None,
            icon: None,
            icon_key: None,
            playtime_secs: 0,
            last_played,
            settings: InstanceSettings {
                game: OwnOptions { arguments, ..OwnOptions::default() },
                ..InstanceSettings::default()
            },
        });
    }
    found
}

/// Installed version ids of the official launcher: `1.21.1`, `fabric-loader-0.16.9-1.21.1`,
/// `1.20.1-forge-47.2.0`, `neoforge-21.1.51`.
fn parse_version_id(root: &Path, id: &str) -> (Option<String>, LoaderKind, Option<String>) {
    // Loaders name the version they build upon.
    let parent = || {
        let file = root.join("versions").join(id).join(format!("{id}.json"));
        let raw: Value = serde_json::from_slice(&fs::read(file).ok()?).ok()?;
        raw["inheritsFrom"].as_str().map(str::to_string)
    };
    for (prefix, loader) in
        [("fabric-loader-", LoaderKind::Fabric), ("quilt-loader-", LoaderKind::Quilt)]
    {
        if let Some((version, mc)) = id.strip_prefix(prefix).and_then(|rest| rest.split_once('-')) {
            return (Some(mc.to_string()), loader, Some(version.to_string()));
        }
    }
    if let Some(version) = id.strip_prefix("neoforge-") {
        return (parent(), LoaderKind::NeoForge, Some(version.to_string()));
    }
    if let Some((mc, version)) = id.split_once("-forge-") {
        return (Some(mc.to_string()), LoaderKind::Forge, Some(version.to_string()));
    }
    if let Some((mc, version)) = id.split_once("-forge") {
        let version = version.trim_start_matches(mc).trim_matches('-');
        let version = version.strip_prefix(&format!("{mc}-")).unwrap_or(version);
        let version = version.strip_suffix(&format!("-{mc}")).unwrap_or(version);
        return (Some(mc.to_string()), LoaderKind::Forge, Some(version.to_string()));
    }
    match id {
        "latest-release" | "latest-snapshot" => (None, LoaderKind::Vanilla, None),
        _ => (Some(parent().unwrap_or_else(|| id.to_string())), LoaderKind::Vanilla, None),
    }
}

const NOTE_ENDING: &str = ".pw.toml";

/// What Prism adds to the files of packwiz.
#[derive(Deserialize)]
struct PrismNote {
    #[serde(default, rename = "x-prismlauncher-version-number")]
    version: String,
}

/// Copy a found instance. `game_dir` and `instance_dir` belong to XCVoxel and must be new.
pub fn copy_instance(
    found: &FoundInstance,
    instance_dir: &Path,
    game_dir: &Path,
    on_progress: impl Fn(usize, usize),
) -> PackResult<()> {
    let mut jobs: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (relative, path) in list_files(&found.game_dir)? {
        let top = relative.split('/').next().unwrap_or_default();
        let foreign = LAUNCHER_FILES.contains(&top) && found.launcher == SourceLauncher::Official;
        // Notes of Prism about where files come from. Those of shaders are next to the files.
        let is_note = relative.contains("/.index/") || relative.ends_with(NOTE_ENDING);
        if foreign || is_note || relative == "minecraftinstance.json" {
            continue;
        }
        jobs.push((path, safe_join(game_dir, &relative)?));
    }
    if let Some(source) = &found.instance_dir {
        for folder in prism::INSTANCE_FOLDERS {
            let folder_path = source.join(folder);
            if folder_path.is_dir() {
                for (relative, path) in list_files(&folder_path)? {
                    jobs.push((path, safe_join(&instance_dir.join(folder), &relative)?));
                }
            }
        }
    }
    let total = jobs.len();
    for (done, (from, to)) in jobs.into_iter().enumerate() {
        on_progress(done, total);
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).map_err(PackError::io(parent))?;
        }
        fs::copy(&from, &to).map_err(PackError::io(&from))?;
    }
    fs::create_dir_all(game_dir).map_err(PackError::io(game_dir))?;
    take_over_index(found, instance_dir, game_dir)?;
    found.settings.save(instance_dir)?;
    on_progress(total, total);
    Ok(())
}

/// Remember which store the files came from, so updates keep working.
fn take_over_index(found: &FoundInstance, instance_dir: &Path, game_dir: &Path) -> PackResult<()> {
    let index = ContentIndex::new(instance_dir);
    let exists = |kind: ContentKind, name: &str| {
        let folder = game_dir.join(kind.dir_name());
        folder.join(name).is_file() || folder.join(format!("{name}.disabled")).is_file()
    };
    for kind in ContentKind::ALL {
        let folder = found.game_dir.join(kind.dir_name());
        let entries = [folder.join(".index"), folder].map(fs::read_dir).into_iter().flatten();
        for entry in entries.flatten().flatten() {
            if !entry.file_name().to_string_lossy().ends_with(NOTE_ENDING) {
                continue;
            }
            let Ok(raw) = fs::read_to_string(entry.path()) else { continue };
            let Ok(Some(file)) = meta_file("x.pw.toml", &raw) else { continue };
            let note = toml::from_str::<PrismNote>(&raw);
            let Some((store_id, project_id, version_id)) = file.origin else { continue };
            if !exists(kind, &file.file.file_name) {
                continue;
            }
            let tracked = TrackedFile {
                name: file.title.unwrap_or_default(),
                file_name: file.file.file_name,
                store_id,
                project_id,
                version_id,
                version_name: note.map(|note| note.version).unwrap_or_default(),
                url: match file.file.source {
                    FileSource::Direct { urls, .. } => urls.into_iter().next(),
                    FileSource::Manual { .. } => None,
                },
                hashes: file.file.hashes,
                ..TrackedFile::default()
            };
            index.put(kind, &tracked)?;
        }
    }
    if found.launcher == SourceLauncher::CurseForge
        && let Some(raw) = read_curse_instance(&found.game_dir)
    {
        for addon in raw.installed_addons {
            let Some(file) = addon.installed_file else { continue };
            let kind = ContentKind::ALL.into_iter().find(|kind| exists(*kind, &file.file_name));
            if let Some(kind) = kind {
                let tracked = TrackedFile {
                    name: addon.name,
                    file_name: file.file_name,
                    store_id: "curseforge".into(),
                    project_id: addon.addon_id.to_string(),
                    version_id: file.id.to_string(),
                    version_name: file.display_name,
                    ..TrackedFile::default()
                };
                index.put(kind, &tracked)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    fn write(root: &Path, name: &str, content: &str) {
        let path = root.join(name);
        fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        fs::write(path, content).expect("file");
    }

    #[test]
    fn prism_instances_are_found_and_copied() {
        let tmp = TempDir::new().expect("temp dir");
        let root = tmp.path().join("PrismLauncher");
        write(&root, "prismlauncher.cfg", "[General]\nInstanceDir=instances\nIconsDir=icons\n");
        write(&root, "icons/cool.png", "png");
        write(
            &root,
            "instances/instgroups.json",
            r#"{"formatVersion":"1","groups":{"Games":{"hidden":false,"instances":["One"]}}}"#,
        );
        write(
            &root,
            "instances/One/instance.cfg",
            "[General]\nname=First\niconKey=cool\ntotalTimePlayed=60\nlastLaunchTime=5000\n",
        );
        write(
            &root,
            "instances/One/mmc-pack.json",
            r#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.21.1"},
            {"uid":"net.fabricmc.fabric-loader","version":"0.16.9"}]}"#,
        );
        let note = |file: &str| {
            format!(
                "name = \"A\"\nfilename = \"{file}\"\nside = \"both\"\n\
                 x-prismlauncher-version-number = \"1.2\"\n[download]\nurl = \"https://x/a\"\n\
                 hash-format = \"sha512\"\nhash = \"aa\"\n\
                 [update.modrinth]\nmod-id = \"P\"\nversion = \"V\"\n"
            )
        };
        write(&root, "instances/One/minecraft/mods/a.jar.disabled", "jar");
        write(&root, "instances/One/minecraft/mods/.index/a.pw.toml", &note("a.jar"));
        write(&root, "instances/One/minecraft/shaderpacks/s.zip", "zip");
        write(&root, "instances/One/minecraft/shaderpacks/s.pw.toml", &note("s.zip"));

        let found = scan_folder(&root);
        assert_eq!(found.len(), 1);
        let one = &found[0];
        assert_eq!((one.name.as_str(), one.group.as_deref()), ("First", Some("Games")));
        assert_eq!((one.playtime_secs, one.last_played), (60, Some(5)));
        assert!(one.icon.is_some());

        let instance = tmp.path().join("new");
        copy_instance(one, &instance, &instance.join("minecraft"), |_, _| {}).expect("copy");
        assert!(instance.join("minecraft/mods/a.jar.disabled").is_file());
        assert!(!instance.join("minecraft/mods/.index").exists());
        assert!(!instance.join("minecraft/shaderpacks/s.pw.toml").exists());
        for (kind, file) in [(ContentKind::Mod, "a.jar"), (ContentKind::Shader, "s.zip")] {
            let index = ContentIndex::new(&instance).list(kind);
            let known = [&index[0].file_name, &index[0].project_id, &index[0].version_name];
            assert_eq!(known, [file, "P", "1.2"]);
        }
        assert!(root.join("instances/One/minecraft/mods/.index/a.pw.toml").is_file());
    }

    #[test]
    fn known_icons_keep_their_key_and_the_default_follows_the_loader() {
        let tmp = TempDir::new().expect("temp dir");
        let (icons, game) = (tmp.path().join("icons"), tmp.path().join("game"));
        write(&icons, "Pack of icons/Furnace.webp", "picture");
        write(&game, "icon.png", "current icon");

        let icon = |key| prism_icon(&icons, &game, key);
        assert_eq!(icon("Furnace"), (Some(icons.join("Pack of icons/Furnace.webp")), None));
        assert_eq!(icon("fox"), (None, Some("minecraft:fox_spawn_egg".into())));
        assert_eq!(icon("creeper_legacy"), (None, Some("minecraft:creeper_head".into())));
        assert_eq!(icon("default"), (None, None));
        assert_eq!(icon("ftb_logo"), (Some(game.join("icon.png")), None));
    }

    #[test]
    fn official_profiles_name_their_loader() {
        let tmp = TempDir::new().expect("temp dir");
        let root = tmp.path();
        write(
            root,
            "versions/neoforge-21.1.51/neoforge-21.1.51.json",
            r#"{"inheritsFrom":"1.21.1"}"#,
        );
        let parse = |id: &str| {
            let (mc, loader, version) = parse_version_id(root, id);
            (mc.unwrap_or_default(), loader, version.unwrap_or_default())
        };
        let expect =
            |mc: &str, loader, version: &str| (mc.to_string(), loader, version.to_string());
        assert_eq!(parse("1.21.1"), expect("1.21.1", LoaderKind::Vanilla, ""));
        assert_eq!(
            parse("fabric-loader-0.16.9-1.21.1"),
            expect("1.21.1", LoaderKind::Fabric, "0.16.9")
        );
        assert_eq!(parse("1.20.1-forge-47.2.0"), expect("1.20.1", LoaderKind::Forge, "47.2.0"));
        assert_eq!(
            parse("1.7.10-Forge10.13.4.1614-1.7.10".to_lowercase().as_str()),
            expect("1.7.10", LoaderKind::Forge, "10.13.4.1614")
        );
        assert_eq!(parse("neoforge-21.1.51"), expect("1.21.1", LoaderKind::NeoForge, "21.1.51"));

        write(
            root,
            "launcher_profiles.json",
            r#"{"profiles":{"a":{"lastVersionId":"latest-release","lastUsed":"1970-01-01T00:00:00Z","name":""},
            "b":{"lastVersionId":"1.8.8","lastUsed":"2026-06-24T14:56:24.515Z","name":""}}}"#,
        );
        write(root, "saves/w/level.dat", "x");
        write(root, "assets/a", "x");
        let found = scan_official(root);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "Minecraft 1.8.8");
        let target = root.join("copy");
        copy_instance(&found[0], &target, &target.join("minecraft"), |_, _| {}).expect("copy");
        assert!(target.join("minecraft/saves/w/level.dat").is_file());
        assert!(!target.join("minecraft/assets").exists());
    }
}
