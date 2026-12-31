//! Local cross-instance sync profiles, option categories, and known client mod configs.

use std::fs;
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};

use crate::error::{CoreError, CoreResult};
use crate::paths::write_file_atomic;

/// Stable ID of the built-in default sync profile.
pub const DEFAULT_SYNC_PROFILE_ID: &str = "default";

/// A well-known, client-side QoL mod whose configuration is safe to share across instances.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownClientConfig {
    pub id: &'static str,
    pub name: &'static str,
    /// Relative paths under `config/`.
    pub paths: &'static [&'static str],
    /// Case-insensitive substrings matched against JAR file names in `mods/`.
    pub mod_hints: &'static [&'static str],
}

/// Curated catalog of safe, strictly client-side mod configs (never gameplay/modpack balance).
pub const KNOWN_CLIENT_CONFIGS: &[KnownClientConfig] = &[
    KnownClientConfig {
        id: "sodium",
        name: "Sodium",
        paths: &["sodium-options.json"],
        mod_hints: &["sodium", "embeddium", "rubidium"],
    },
    KnownClientConfig {
        id: "iris",
        name: "Iris Shaders",
        paths: &["iris.properties"],
        mod_hints: &["iris", "oculus"],
    },
    KnownClientConfig {
        id: "modmenu",
        name: "Mod Menu",
        paths: &["modmenu.json"],
        mod_hints: &["modmenu"],
    },
    KnownClientConfig {
        id: "minihud",
        name: "MiniHUD",
        paths: &["minihud.json"],
        mod_hints: &["minihud"],
    },
    KnownClientConfig {
        id: "litematica",
        name: "Litematica",
        paths: &["litematica.json"],
        mod_hints: &["litematica"],
    },
    KnownClientConfig {
        id: "tweakeroo",
        name: "Tweakeroo",
        paths: &["tweakeroo.json"],
        mod_hints: &["tweakeroo"],
    },
    KnownClientConfig {
        id: "itemscroller",
        name: "Item Scroller",
        paths: &["itemscroller.json"],
        mod_hints: &["itemscroller"],
    },
    KnownClientConfig {
        id: "xaeros-minimap",
        name: "Xaero's Minimap",
        paths: &["xaerominimap.txt"],
        mod_hints: &["xaeros_minimap", "xaerominimap", "xaerosminimap"],
    },
    KnownClientConfig {
        id: "xaeros-worldmap",
        name: "Xaero's World Map",
        paths: &["xaeroworldmap.txt"],
        mod_hints: &["xaerosworldmap", "xaeroworldmap"],
    },
    KnownClientConfig {
        id: "appleskin",
        name: "AppleSkin",
        paths: &["appleskin.json5"],
        mod_hints: &["appleskin"],
    },
    KnownClientConfig {
        id: "immediatelyfast",
        name: "ImmediatelyFast",
        paths: &["immediatelyfast.json"],
        mod_hints: &["immediatelyfast"],
    },
    KnownClientConfig {
        id: "voicechat",
        name: "Simple Voice Chat",
        paths: &["voicechat/voicechat-client.properties"],
        mod_hints: &["voicechat"],
    },
    KnownClientConfig {
        id: "zoomify",
        name: "Zoomify",
        paths: &["zoomify.json"],
        mod_hints: &["zoomify"],
    },
    KnownClientConfig { id: "bobby", name: "Bobby", paths: &["bobby.conf"], mod_hints: &["bobby"] },
    KnownClientConfig {
        id: "dynamic-fps",
        name: "Dynamic FPS",
        paths: &["dynamic_fps.json"],
        mod_hints: &["dynamic-fps", "dynamic_fps", "dynamicfps"],
    },
    KnownClientConfig {
        id: "entityculling",
        name: "Entity Culling",
        paths: &["entityculling.json"],
        mod_hints: &["entityculling"],
    },
    KnownClientConfig {
        id: "continuity",
        name: "Continuity",
        paths: &["continuity.json"],
        mod_hints: &["continuity"],
    },
    KnownClientConfig {
        id: "jade",
        name: "Jade",
        paths: &["jade/jade.json"],
        mod_hints: &["jade"],
    },
    KnownClientConfig { id: "emi", name: "EMI", paths: &["emi.css"], mod_hints: &["emi"] },
    KnownClientConfig {
        id: "controlify",
        name: "Controlify",
        paths: &["controlify.json"],
        mod_hints: &["controlify"],
    },
];

/// Popular custom files and folders inside `minecraft/` that players often want to sync.
pub const POPULAR_CUSTOM_PATHS: &[(&str, &str)] = &[
    ("schematics", "Litematica Schematics"),
    ("XaeroWaypoints", "Xaero's Waypoints"),
    ("XaeroWorldMap", "Xaero's World Map"),
    ("journeymap", "JourneyMap"),
    ("optionsof.txt", "OptiFine Options"),
    ("optionsshaders.txt", "OptiFine Shaders"),
    ("screenshots", "Screenshots"),
];

/// Look up catalog metadata for a normalized relative config path.
pub fn known_client_config(rel_path: &str) -> Option<&'static KnownClientConfig> {
    let lower = rel_path.to_ascii_lowercase();
    KNOWN_CLIENT_CONFIGS
        .iter()
        .find(|entry| entry.paths.iter().any(|p| p.eq_ignore_ascii_case(&lower)))
}

/// Whether every system allows a file with this name and takes it for the same one. Windows reads
/// `mods.` as `mods`, and `a:b` as a part of the file `a`.
pub fn is_portable_name(name: &str) -> bool {
    let is_allowed = |c: char| !c.is_control() && !r#"<>:"/\|?*"#.contains(c);
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let is_device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || ["COM", "LPT"].iter().any(|device| {
            let mut number = stem.strip_prefix(device).unwrap_or_default().chars();
            number.next().is_some_and(|c| c.is_ascii_digit() || "\u{b9}\u{b2}\u{b3}".contains(c))
                && number.next().is_none()
        });
    !name.is_empty()
        && !name.starts_with(' ')
        && !name.ends_with([' ', '.'])
        && !is_device
        && name.chars().all(is_allowed)
}

/// Normalize and validate a relative path inside an instance's `minecraft/` folder (file or
/// directory). Rejects traversal (`..`), absolute paths, and volatile lock/runtime folders.
pub fn normalize_game_path(raw: &str, allow_saves: bool) -> Option<String> {
    let trimmed = raw.trim().replace('\\', "/");
    let trimmed = trimmed.strip_prefix("minecraft/").unwrap_or(&trimmed);
    let path = Path::new(trimmed);
    if path.is_absolute() {
        return None;
    }
    let mut parts = Vec::new();
    for comp in path.components() {
        match comp {
            Component::Normal(part) => {
                let s = part.to_str()?.trim();
                if !is_portable_name(s) {
                    return None;
                }
                parts.push(s);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    let first = parts.first()?.to_ascii_lowercase();
    let blocked = [
        "logs",
        "crash-reports",
        "mods",
        "coremods",
        "natives",
        "libraries",
        "assets",
        ".index",
    ];
    if blocked.contains(&first.as_str()) || (!allow_saves && first == "saves") {
        return None;
    }
    if parts.last().is_some_and(|last| last.eq_ignore_ascii_case("session.lock")) {
        return None;
    }
    Some(parts.join("/"))
}

/// Normalize and validate a relative path under `config/`.
/// Rejects absolute paths, parent traversal (`..`), and empty paths.
pub fn normalize_config_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim().replace('\\', "/");
    let trimmed = trimmed.strip_prefix("config/").unwrap_or(&trimmed);
    let path = Path::new(trimmed);
    if path.is_absolute() {
        return None;
    }
    let mut parts = Vec::new();
    for comp in path.components() {
        match comp {
            Component::Normal(part) => {
                let s = part.to_str()?.trim();
                if !is_portable_name(s) {
                    return None;
                }
                parts.push(s);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if parts.is_empty() { None } else { Some(parts.join("/")) }
}

/// Categories inside Minecraft's `options.txt` that can be shared independently.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OptionsSyncCategories {
    /// Mouse sensitivity, toggle sneak/sprint, auto-jump, and key bindings (`key_*`).
    pub controls: bool,
    /// Sound volume sliders and subtitles (`soundCategory_*`). Output device stays local.
    pub audio: bool,
    /// Language, chat layout, accessibility, dark loading screen, and skin model parts.
    pub interface_and_chat: bool,
    /// FOV, brightness, render distance, FPS limit, clouds, particles, and smooth lighting.
    pub video: bool,
}

impl Default for OptionsSyncCategories {
    fn default() -> Self {
        Self { controls: true, audio: true, interface_and_chat: true, video: false }
    }
}

impl OptionsSyncCategories {
    pub fn any(&self) -> bool {
        self.controls || self.audio || self.interface_and_chat || self.video
    }
}

/// Settings shared by all instances linked to one sync profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncProfile {
    /// Folder-safe stable identifier (e.g. `"default"`, `"pvp"`).
    pub id: String,
    /// User-facing name (empty on `"default"` so the UI uses the localized default name).
    pub name: String,
    pub options: OptionsSyncCategories,
    /// Merge multiplayer server entries in `servers.dat` by address.
    pub servers: bool,
    /// Share `hotbar.nbt` and `command_history.txt`.
    pub hotbar_and_commands: bool,
    /// Hardlink shared resource packs from the profile's `resourcepacks/` pool.
    pub resource_packs: bool,
    /// Hardlink shared shader packs from the profile's `shaderpacks/` pool.
    pub shader_packs: bool,
    /// Normalized relative paths under `config/` synced into matching modded instances.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mod_configs: Vec<String>,
    /// Custom relative files or folders inside `minecraft/` (e.g. `schematics`, `XaeroWaypoints`,
    /// `optionsof.txt`) synced across instances using this profile.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_paths: Vec<String>,
}

impl Default for SyncProfile {
    fn default() -> Self {
        Self {
            id: DEFAULT_SYNC_PROFILE_ID.to_string(),
            name: String::new(),
            options: OptionsSyncCategories::default(),
            servers: true,
            hotbar_and_commands: true,
            resource_packs: false,
            shader_packs: false,
            mod_configs: Vec::new(),
            custom_paths: Vec::new(),
        }
    }
}

impl SyncProfile {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self { id: id.into(), name: name.into(), ..Self::default() }
    }

    pub fn has_mod_config(&self, rel_path: &str) -> bool {
        self.mod_configs.iter().any(|existing| existing.eq_ignore_ascii_case(rel_path))
    }

    pub fn set_mod_config(&mut self, raw_path: &str, enabled: bool) -> bool {
        let Some(norm) = normalize_config_path(raw_path) else {
            return false;
        };
        if enabled {
            if !self.has_mod_config(&norm) {
                self.mod_configs.push(norm);
                self.mod_configs.sort();
            }
        } else {
            self.mod_configs.retain(|existing| !existing.eq_ignore_ascii_case(&norm));
        }
        true
    }

    pub fn has_custom_path(&self, rel_path: &str) -> bool {
        self.custom_paths.iter().any(|existing| existing.eq_ignore_ascii_case(rel_path))
    }

    pub fn set_custom_path(&mut self, raw_path: &str, enabled: bool) -> bool {
        let Some(norm) = normalize_game_path(raw_path, false) else {
            return false;
        };
        if enabled {
            if !self.has_custom_path(&norm) {
                self.custom_paths.push(norm);
                self.custom_paths.sort();
            }
        } else {
            self.custom_paths.retain(|existing| !existing.eq_ignore_ascii_case(&norm));
        }
        true
    }
}

/// Global local-sync configuration persisted in `sync/profiles.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalSyncConfig {
    /// Whether instances in `InstanceSyncMode::Default` participate in local sync.
    pub enabled: bool,
    /// Profile used by instances in `InstanceSyncMode::Default`.
    pub default_profile: String,
    #[serde(rename = "profile")]
    pub profiles: Vec<SyncProfile>,
}

impl Default for LocalSyncConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            default_profile: DEFAULT_SYNC_PROFILE_ID.to_string(),
            profiles: vec![SyncProfile::default()],
        }
    }
}

impl LocalSyncConfig {
    pub fn load_or_default(path: &Path) -> CoreResult<Self> {
        let mut config = if path.is_file() {
            let raw = fs::read_to_string(path)
                .map_err(|source| CoreError::Io { path: path.to_path_buf(), source })?;
            toml::from_str(&raw).map_err(CoreError::toml(path))?
        } else {
            Self::default()
        };
        config.ensure_valid();
        Ok(config)
    }

    pub fn save(&self, path: &Path) -> CoreResult<()> {
        let mut copy = self.clone();
        copy.ensure_valid();
        let encoded = toml::to_string_pretty(&copy)?;
        write_file_atomic(path, encoded.as_bytes())
    }

    pub fn ensure_valid(&mut self) {
        if !self.profiles.iter().any(|p| p.id == DEFAULT_SYNC_PROFILE_ID) {
            self.profiles.insert(0, SyncProfile::default());
        }
        if !self.profiles.iter().any(|p| p.id == self.default_profile) {
            self.default_profile = DEFAULT_SYNC_PROFILE_ID.to_string();
        }
    }

    pub fn profile(&self, id: &str) -> Option<&SyncProfile> {
        self.profiles.iter().find(|p| p.id == id)
    }

    pub fn profile_mut(&mut self, id: &str) -> Option<&mut SyncProfile> {
        self.profiles.iter_mut().find(|p| p.id == id)
    }

    /// Ensure a profile with `id` (or slugified legacy `sync_group` name) exists and return its ID.
    pub fn ensure_profile(&mut self, raw_name: &str) -> String {
        let slug = profile_slug(raw_name);
        if self.profile(&slug).is_none() {
            let label = raw_name.trim();
            let display = if label.is_empty() { slug.clone() } else { label.to_string() };
            self.profiles.push(SyncProfile::new(slug.clone(), display));
        }
        slug
    }

    /// Create a new named profile with a unique folder-safe ID.
    pub fn add_profile(&mut self, name: &str) -> &SyncProfile {
        let trimmed = name.trim();
        let base = profile_slug(trimmed);
        let mut id = base.clone();
        let mut n = 2usize;
        while self.profile(&id).is_some() {
            id = format!("{base}-{n}");
            n += 1;
        }
        let label = if trimmed.is_empty() { id.clone() } else { trimmed.to_string() };
        self.profiles.push(SyncProfile::new(id, label));
        self.profiles.last().expect("just pushed")
    }

    /// Remove a custom profile. The built-in `default` profile cannot be removed.
    pub fn remove_profile(&mut self, id: &str) -> bool {
        if id == DEFAULT_SYNC_PROFILE_ID {
            return false;
        }
        let before = self.profiles.len();
        self.profiles.retain(|p| p.id != id);
        if self.default_profile == id {
            self.default_profile = DEFAULT_SYNC_PROFILE_ID.to_string();
        }
        self.profiles.len() != before
    }
}

/// Convert a profile or legacy sync group name into a safe, lowercase folder slug.
pub fn profile_slug(name: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = true;
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash {
            slug.push('-');
            last_dash = true;
        }
    }
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() { "profile".to_string() } else { slug }
}

/// How an individual instance participates in local sync.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstanceSyncMode {
    /// Follow the launcher's default profile whenever local sync is enabled.
    #[default]
    Default,
    /// Always follow a specific profile selected on this instance.
    Profile,
    /// Never sync game settings or shared files for this instance.
    Off,
}

/// Per-instance sync settings persisted in `instance.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InstanceSyncConfig {
    pub mode: InstanceSyncMode,
    /// Profile ID used when `mode == InstanceSyncMode::Profile`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exclude_controls: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exclude_audio: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exclude_interface_and_chat: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exclude_video: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exclude_servers: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exclude_hotbar_and_commands: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exclude_packs: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exclude_mod_configs: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub exclude_custom_paths: bool,
    /// Whether this instance is included in cross-device sync (default: true).
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub device_sync: bool,
    /// Extra files or folders inside this instance's `minecraft/` synced across devices
    /// (for example `saves/Survival`, `schematics`, `screenshots`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub device_custom_paths: Vec<String>,
}

fn default_true() -> bool {
    true
}

fn is_true(value: &bool) -> bool {
    *value
}

impl Default for InstanceSyncConfig {
    fn default() -> Self {
        Self {
            mode: InstanceSyncMode::Default,
            profile: None,
            exclude_controls: false,
            exclude_audio: false,
            exclude_interface_and_chat: false,
            exclude_video: false,
            exclude_servers: false,
            exclude_hotbar_and_commands: false,
            exclude_packs: false,
            exclude_mod_configs: false,
            exclude_custom_paths: false,
            device_sync: true,
            device_custom_paths: Vec::new(),
        }
    }
}

impl InstanceSyncConfig {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    pub fn has_exclusions(&self) -> bool {
        self.exclude_controls
            || self.exclude_audio
            || self.exclude_interface_and_chat
            || self.exclude_video
            || self.exclude_servers
            || self.exclude_hotbar_and_commands
            || self.exclude_packs
            || self.exclude_mod_configs
            || self.exclude_custom_paths
    }

    pub fn set_device_custom_path(&mut self, raw_path: &str, enabled: bool) -> bool {
        let Some(norm) = normalize_game_path(raw_path, true) else {
            return false;
        };
        if enabled {
            if !self.device_custom_paths.iter().any(|p| p.eq_ignore_ascii_case(&norm)) {
                self.device_custom_paths.push(norm);
                self.device_custom_paths.sort();
            }
        } else {
            self.device_custom_paths.retain(|p| !p.eq_ignore_ascii_case(&norm));
        }
        true
    }

    /// Return a copy of `profile` with this instance's opt-outs applied.
    pub fn apply_exclusions(&self, profile: &SyncProfile) -> SyncProfile {
        let mut effective = profile.clone();
        if self.exclude_controls {
            effective.options.controls = false;
        }
        if self.exclude_audio {
            effective.options.audio = false;
        }
        if self.exclude_interface_and_chat {
            effective.options.interface_and_chat = false;
        }
        if self.exclude_video {
            effective.options.video = false;
        }
        if self.exclude_servers {
            effective.servers = false;
        }
        if self.exclude_hotbar_and_commands {
            effective.hotbar_and_commands = false;
        }
        if self.exclude_packs {
            effective.resource_packs = false;
            effective.shader_packs = false;
        }
        if self.exclude_mod_configs {
            effective.mod_configs.clear();
        }
        if self.exclude_custom_paths {
            effective.custom_paths.clear();
        }
        effective
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn profiles_round_trip_and_slugs_stay_unique() {
        let tmp = TempDir::new().expect("temp dir");
        let file = tmp.path().join("profiles.toml");
        let mut config = LocalSyncConfig::load_or_default(&file).expect("default");
        assert!(!config.enabled);
        assert_eq!(config.profiles.len(), 1);

        let first = config.add_profile("PvP 1.8").id.clone();
        let second = config.add_profile("PvP 1.8").id.clone();
        assert_eq!(first, "pvp-1-8");
        assert_eq!(second, "pvp-1-8-2");

        config.enabled = true;
        config.profile_mut(&first).unwrap().set_mod_config("config\\sodium-options.json", true);
        config.save(&file).expect("save");

        let reloaded = LocalSyncConfig::load_or_default(&file).expect("reload");
        assert_eq!(reloaded, config);
        assert!(reloaded.profile(&first).unwrap().has_mod_config("sodium-options.json"));
        assert!(!config.remove_profile(DEFAULT_SYNC_PROFILE_ID));
        assert!(config.remove_profile(&second));
    }

    #[test]
    fn config_paths_reject_traversal() {
        assert_eq!(
            normalize_config_path("sodium-options.json").as_deref(),
            Some("sodium-options.json")
        );
        assert_eq!(
            normalize_config_path("config\\voicechat\\voicechat-client.properties").as_deref(),
            Some("voicechat/voicechat-client.properties")
        );
        assert_eq!(normalize_config_path("../options.txt"), None);
        assert_eq!(normalize_config_path("/etc/passwd"), None);
        assert_eq!(normalize_config_path("   "), None);
    }

    #[test]
    fn nothing_leads_into_the_mods_folder() {
        for path in ["mods", "Mods/x.jar", "mods./x.jar", "./mods/x.jar", "mods::$DATA/x.jar"] {
            assert_eq!(normalize_game_path(path, true), None, "{path}");
        }
        for path in ["a:b", "maps/nul.txt", "maps/COM1", "maps/x ./y", "saves/World/x."] {
            assert_eq!(normalize_game_path(path, true), None, "{path}");
        }
        for path in ["schematics/house 1.2.litematic", "maps/community", "saves/Mein Übungsland"] {
            assert_eq!(normalize_game_path(path, true).as_deref(), Some(path));
        }
        assert_eq!(normalize_game_path("saves/World", false), None);
    }

    #[test]
    fn instance_exclusions_override_profile_categories() {
        let mut profile = SyncProfile::default();
        profile.options.video = true;
        profile.resource_packs = true;
        profile.set_mod_config("sodium-options.json", true);

        let inst = InstanceSyncConfig {
            exclude_video: true,
            exclude_packs: true,
            exclude_mod_configs: true,
            ..InstanceSyncConfig::default()
        };
        let effective = inst.apply_exclusions(&profile);
        assert!(effective.options.controls);
        assert!(!effective.options.video);
        assert!(!effective.resource_packs);
        assert!(effective.mod_configs.is_empty());
    }
}
