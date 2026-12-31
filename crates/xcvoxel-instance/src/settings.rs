//! Settings of an instance (`instance.toml`).

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use xcvoxel_core::{
    CoreError, InstanceSyncConfig, InstanceSyncMode, OwnOptions, profile_slug, safe_join, save_toml,
};

use crate::error::InstanceResult;

pub const SETTINGS_FILE: &str = "instance.toml";
const PATCHES_DIR: &str = "patches";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InstanceSettings {
    pub game: OwnOptions,
    /// Optional account override (`AccountRecord::id`). `None` follows the active account.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// What the user wrote down about it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub notes: String,
    /// LWJGL version that replaces the one Minecraft ships with.
    pub lwjgl_version: Option<String>,
    /// Extra Minecraft versions accepted when searching, installing, or updating content
    /// (for example allowing `26.4` mods on a `26.4.1` instance).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compatible_mc_versions: Vec<String>,
    /// Legacy free-text group name kept for backwards compatibility with older `instance.toml`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sync_group: Option<String>,
    /// Local cross-instance sync participation and per-instance overrides.
    #[serde(default, skip_serializing_if = "InstanceSyncConfig::is_default")]
    pub sync: InstanceSyncConfig,
    /// Folder of a Gradle project whose newest JAR is copied into `mods` before each start.
    pub dev_project: Option<PathBuf>,
    /// Modpack this instance was installed from.
    pub pack: Option<LinkedPack>,
    #[serde(rename = "patch", skip_serializing_if = "Vec::is_empty")]
    pub patches: Vec<CustomPatch>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LinkedPack {
    pub store_id: String,
    pub project_id: String,
    pub version_id: String,
    pub name: String,
    pub version: String,
}

/// A JSON component in the `patches` folder, applied in list order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomPatch {
    /// File name below `patches/`.
    pub file: String,
    pub name: String,
    #[serde(default = "enabled")]
    pub enabled: bool,
}

fn enabled() -> bool {
    true
}

impl InstanceSettings {
    pub fn load(instance_dir: &Path) -> InstanceResult<Self> {
        let path = instance_dir.join(SETTINGS_FILE);
        if !path.is_file() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(&path)
            .map_err(|source| CoreError::Io { path: path.clone(), source })?;
        Ok(toml::from_str(&raw).map_err(CoreError::toml(path))?)
    }

    pub fn save(&self, instance_dir: &Path) -> InstanceResult<()> {
        Ok(save_toml(&instance_dir.join(SETTINGS_FILE), self)?)
    }

    /// Path of a custom patch file. Rejects names that leave the `patches` folder.
    pub fn patch_path(instance_dir: &Path, file: &str) -> InstanceResult<PathBuf> {
        Ok(safe_join(&instance_dir.join(PATCHES_DIR), file)?)
    }

    /// Primary Minecraft version followed by any unique extra compatible versions.
    pub fn accepted_mc_versions(&self, mc_version: &str) -> Vec<String> {
        let mut versions = vec![mc_version.to_string()];
        for extra in &self.compatible_mc_versions {
            let trimmed = extra.trim();
            if !trimmed.is_empty() && !versions.iter().any(|v| v == trimmed) {
                versions.push(trimmed.to_string());
            }
        }
        versions
    }

    /// Resolved sync configuration, seamlessly migrating legacy `sync_group` values.
    pub fn effective_sync(&self) -> InstanceSyncConfig {
        if self.sync.mode == InstanceSyncMode::Default
            && self.sync.profile.is_none()
            && let Some(group) = self.sync_group.as_deref().map(str::trim).filter(|g| !g.is_empty())
        {
            return InstanceSyncConfig {
                mode: InstanceSyncMode::Profile,
                profile: Some(profile_slug(group)),
                ..self.sync.clone()
            };
        }
        self.sync.clone()
    }
}

/// Split a command line like a shell does: spaces separate, quotes keep together.
pub fn split_command_line(raw: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    for c in raw.chars() {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => current.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                started = true;
            }
            None if c.is_whitespace() => {
                if started || !current.is_empty() {
                    parts.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            None => current.push(c),
        }
    }
    if started || !current.is_empty() {
        parts.push(current);
    }
    parts
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use tempfile::TempDir;
    use xcvoxel_core::{LaunchCommands, MemoryOptions};

    use super::*;

    #[test]
    fn settings_round_trip_and_default_when_missing() {
        let tmp = TempDir::new().expect("temp dir");
        assert_eq!(
            InstanceSettings::load(tmp.path()).expect("default"),
            InstanceSettings::default()
        );
        let settings = InstanceSettings {
            game: OwnOptions {
                memory: Some(MemoryOptions::up_to(6144)),
                env: Some(BTreeMap::from([("__GL_THREADED".into(), "1".into())])),
                commands: Some(LaunchCommands {
                    wrapper: "gamescope --".into(),
                    ..LaunchCommands::default()
                }),
                ..OwnOptions::default()
            },
            patches: vec![CustomPatch { file: "x.json".into(), name: "X".into(), enabled: false }],
            ..Default::default()
        };
        settings.save(tmp.path()).expect("save");
        assert_eq!(InstanceSettings::load(tmp.path()).expect("load"), settings);
    }

    #[test]
    fn saving_keeps_what_a_newer_version_wrote() {
        let tmp = TempDir::new().expect("temp dir");
        let file = tmp.path().join(SETTINGS_FILE);
        let raw = "notes = \"old\"\nhologram = true\n\
                   [pack]\nname = \"Pack\"\nflavor = \"new\"\n\
                   [[patch]]\nfile = \"x.json\"\nname = \"X\"\n";
        fs::write(&file, raw).expect("write");
        let mut settings = InstanceSettings::load(tmp.path()).expect("load");
        settings.notes.clear();
        settings.save(tmp.path()).expect("save");
        let raw = fs::read_to_string(&file).expect("read");
        assert!(raw.contains("hologram = true") && raw.contains("flavor = \"new\""), "{raw}");
        assert_eq!(InstanceSettings::load(tmp.path()).expect("load"), settings);

        // An instance that leaves its pack does not keep a rest of it.
        settings.pack = None;
        settings.save(tmp.path()).expect("save");
        assert_eq!(InstanceSettings::load(tmp.path()).expect("load"), settings);
    }

    #[test]
    fn patch_files_stay_in_their_folder() {
        let dir = Path::new("instance");
        assert!(InstanceSettings::patch_path(dir, "custom.json").is_ok());
        assert!(InstanceSettings::patch_path(dir, "../instance.toml").is_err());
    }

    #[test]
    fn accepted_mc_versions_deduplicates_and_keeps_primary_first() {
        let settings = InstanceSettings {
            compatible_mc_versions: vec![
                "26.4".into(),
                " 26.4.1 ".into(),
                "26.4".into(),
                "".into(),
                "26.3".into(),
            ],
            ..Default::default()
        };
        assert_eq!(settings.accepted_mc_versions("26.4.1"), vec!["26.4.1", "26.4", "26.3"]);
    }

    #[test]
    fn command_lines_respect_quotes() {
        assert_eq!(
            split_command_line(r#"-Da=1  "-Dpath=C:\Program Files\x" 'two words' """#),
            ["-Da=1", r"-Dpath=C:\Program Files\x", "two words", ""]
        );
        assert!(split_command_line("   ").is_empty());
    }
}
