//! Plugins on disk: `.xcvplugin` files, installed folders and what the user decided about them.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use xcvoxel_core::{CoreError, ZipReader, list_files, safe_join, write_file_atomic};

use crate::manifest::{Permissions, PluginManifest};

pub type PluginResult<T> = Result<T, PluginError>;

const MANIFEST: &str = "plugin.toml";
const MAX_FILES: usize = 500;
const MAX_SIZE: u64 = 32 * 1024 * 1024;
const MAX_SCRIPT: u64 = 4 * 1024 * 1024;

#[derive(Debug, Error)]
pub enum PluginError {
    #[error("could not access {path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },

    #[error("{0}")]
    Core(#[from] CoreError),

    #[error("this is not a plugin: {MANIFEST} is missing")]
    NotAPlugin,

    #[error("{MANIFEST} is not valid: {0}")]
    Manifest(String),

    #[error("the plugin is too large")]
    TooLarge,

    #[error("the plugin has not been allowed to run")]
    NotApproved,

    #[error("the plugin took too long")]
    Timeout,

    #[error("the plugin does not have the function '{0}'")]
    MissingFunction(&'static str),

    #[error("the plugin failed: {0}")]
    Script(String),
}

impl PluginError {
    fn io(path: &Path) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.to_path_buf();
        move |source| Self::Io { path, source }
    }
}

/// A plugin that is not installed yet.
#[derive(Debug, Clone)]
pub struct PluginPackage {
    pub manifest: PluginManifest,
    source: PathBuf,
    /// Folder inside a ZIP, with a slash at the end or empty.
    prefix: String,
}

impl PluginPackage {
    /// Look at a `.xcvplugin` file or a folder. Nothing is executed.
    pub fn read(source: &Path) -> PluginResult<Self> {
        let (raw, prefix) = if source.is_dir() {
            let path = source.join(MANIFEST);
            if !path.is_file() {
                return Err(PluginError::NotAPlugin);
            }
            (fs::read_to_string(&path).map_err(PluginError::io(&path))?, String::new())
        } else {
            let mut zip = ZipReader::open(source)?;
            let name = zip
                .files()
                .filter(|name| {
                    *name == MANIFEST
                        || (name.ends_with("/plugin.toml") && name.matches('/').count() == 1)
                })
                .min_by_key(|name| name.len())
                .map(str::to_string)
                .ok_or(PluginError::NotAPlugin)?;
            let prefix = name.trim_end_matches(MANIFEST).to_string();
            (zip.read_text(&name)?, prefix)
        };
        let manifest = PluginManifest::parse(&raw).map_err(PluginError::Manifest)?;
        Ok(Self { manifest, source: source.to_path_buf(), prefix })
    }

    /// Install or update the plugin. The caller has shown its permissions to the user.
    pub fn install(&self, plugins_dir: &Path) -> PluginResult<InstalledPlugin> {
        let dir = plugins_dir.join(&self.manifest.id);
        let staging = plugins_dir.join(format!(".{}.new", self.manifest.id));
        let old = plugins_dir.join(format!(".{}.old", self.manifest.id));
        for leftover in [&staging, &old] {
            if leftover.exists() {
                fs::remove_dir_all(leftover).map_err(PluginError::io(leftover))?;
            }
        }
        fs::create_dir_all(&staging).map_err(PluginError::io(&staging))?;
        let copied = self.copy_to(&staging).and_then(|()| {
            // What was checked has to be what is installed.
            let copy = PluginPackage::read(&staging)?;
            if copy.manifest == self.manifest { Ok(()) } else { Err(PluginError::NotAPlugin) }
        });
        if let Err(err) = copied {
            let _ = fs::remove_dir_all(&staging);
            return Err(err);
        }
        if dir.exists() {
            fs::rename(&dir, &old).map_err(PluginError::io(&dir))?;
        }
        if let Err(err) = fs::rename(&staging, &dir) {
            let _ = fs::rename(&old, &dir);
            return Err(PluginError::Io { path: dir, source: err });
        }
        let _ = fs::remove_dir_all(&old);

        let mut state = PluginState::load(plugins_dir, &self.manifest.id);
        state.enabled = true;
        state.granted = self.manifest.permissions.clone();
        state.save(plugins_dir, &self.manifest.id)?;
        Ok(InstalledPlugin { manifest: self.manifest.clone(), dir, state })
    }

    fn copy_to(&self, target: &Path) -> PluginResult<()> {
        if self.source.is_dir() {
            let files = list_files(&self.source)?;
            let size = files.iter().filter_map(|(_, path)| path.metadata().ok()).map(|m| m.len());
            if files.len() > MAX_FILES || size.sum::<u64>() > MAX_SIZE {
                return Err(PluginError::TooLarge);
            }
            for (relative, path) in files {
                let to = safe_join(target, &relative)?;
                if let Some(parent) = to.parent() {
                    fs::create_dir_all(parent).map_err(PluginError::io(parent))?;
                }
                fs::copy(&path, &to).map_err(PluginError::io(&path))?;
            }
            return Ok(());
        }
        let mut zip = ZipReader::open(&self.source)?;
        let names: Vec<String> =
            zip.files().filter(|name| name.starts_with(&self.prefix)).map(str::to_string).collect();
        if names.len() > MAX_FILES {
            return Err(PluginError::TooLarge);
        }
        let mut left = MAX_SIZE;
        for name in names {
            let bytes = zip.read_limited(&name, left).map_err(|_| PluginError::TooLarge)?;
            left = left.saturating_sub(bytes.len() as u64);
            let to = safe_join(target, &name[self.prefix.len()..])?;
            write_file_atomic(&to, &bytes)?;
        }
        Ok(())
    }
}

/// What the user decided about a plugin. Kept next to its folder, so updates do not touch it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginState {
    pub enabled: bool,
    pub granted: Permissions,
    /// Values of the settings. Secrets are only in the system's keyring.
    pub settings: BTreeMap<String, String>,
}

impl PluginState {
    fn path(plugins_dir: &Path, id: &str) -> PathBuf {
        plugins_dir.join(format!("{id}.json"))
    }

    fn load(plugins_dir: &Path, id: &str) -> Self {
        fs::read(Self::path(plugins_dir, id))
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default()
    }

    fn save(&self, plugins_dir: &Path, id: &str) -> PluginResult<()> {
        let raw = serde_json::to_vec_pretty(self).unwrap_or_default();
        Ok(write_file_atomic(&Self::path(plugins_dir, id), &raw)?)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledPlugin {
    pub manifest: PluginManifest,
    pub dir: PathBuf,
    pub state: PluginState,
}

impl InstalledPlugin {
    /// Plugins only run while enabled, and only with permissions the user has seen. A plugin
    /// whose files were changed to ask for more has to be reviewed again.
    pub fn may_run(&self) -> bool {
        self.state.enabled && !self.needs_review()
    }

    pub fn needs_review(&self) -> bool {
        !self.manifest.permissions.is_covered_by(&self.state.granted)
    }

    /// Accept the permissions the plugin asks for now.
    pub fn approve(&mut self) -> PluginResult<()> {
        self.state.granted = self.manifest.permissions.clone();
        self.save()
    }

    pub fn set_enabled(&mut self, enabled: bool) -> PluginResult<()> {
        self.state.enabled = enabled;
        self.save()
    }

    pub fn set_setting(&mut self, key: &str, value: &str) -> PluginResult<()> {
        self.state.settings.insert(key.to_string(), value.to_string());
        self.save()
    }

    fn save(&self) -> PluginResult<()> {
        let parent = self.dir.parent().unwrap_or(&self.dir);
        self.state.save(parent, &self.manifest.id)
    }

    /// The plugin's program.
    pub(crate) fn script(&self) -> PluginResult<String> {
        let entry = self.manifest.entry.as_deref().ok_or(PluginError::NotAPlugin)?;
        let path = safe_join(&self.dir, entry)?;
        let size = fs::metadata(&path).map_err(PluginError::io(&path))?.len();
        if size > MAX_SCRIPT {
            return Err(PluginError::TooLarge);
        }
        fs::read_to_string(&path).map_err(PluginError::io(&path))
    }

    /// `.toml` files in one of the plugin's folders, for themes and translations.
    pub fn data_files(&self, folder: &str) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = fs::read_dir(self.dir.join(folder))
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_file() && path.extension().is_some_and(|ext| ext == "toml"))
            .collect();
        files.sort();
        files
    }
}

/// All installed plugins, by name. Broken ones are left out with a warning in the log.
pub fn installed_plugins(plugins_dir: &Path) -> Vec<InstalledPlugin> {
    let mut found: Vec<InstalledPlugin> = fs::read_dir(plugins_dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_dir() && !path.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'))
        })
        .filter_map(|dir| match PluginPackage::read(&dir) {
            Ok(package) if dir.file_name().is_some_and(|n| n == package.manifest.id.as_str()) => {
                let state = PluginState::load(plugins_dir, &package.manifest.id);
                Some(InstalledPlugin { manifest: package.manifest, dir, state })
            }
            Ok(package) => {
                tracing::warn!(id = package.manifest.id, ?dir, "plugin folder has the wrong name");
                None
            }
            Err(err) => {
                tracing::warn!(?dir, %err, "skipping plugin");
                None
            }
        })
        .collect();
    found.sort_by_key(|plugin| plugin.manifest.name.to_lowercase());
    found
}

/// Remove a plugin and its settings. Secrets have to be removed by the caller.
pub fn uninstall_plugin(plugin: &InstalledPlugin) -> PluginResult<()> {
    fs::remove_dir_all(&plugin.dir).map_err(PluginError::io(&plugin.dir))?;
    if let Some(parent) = plugin.dir.parent() {
        let _ = fs::remove_file(PluginState::path(parent, &plugin.manifest.id));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;
    use xcvoxel_core::ZipBuilder;

    use super::*;

    fn manifest(host: &str) -> String {
        format!(
            "id = \"a.b\"\nname = \"A\"\nversion = \"1\"\napi_version = 1\nentry = \"index.js\"\n\
             kind = [\"events\"]\n[permissions]\nnet_hosts = [\"{host}\"]\n"
        )
    }

    fn package(path: &Path, host: &str, extra: &[(&str, &str)]) {
        let mut zip = ZipBuilder::create(path).expect("zip");
        zip.add_bytes("plugin/plugin.toml", manifest(host).as_bytes()).expect("manifest");
        zip.add_bytes("plugin/index.js", b"export function gameStarted() {}").expect("script");
        for (name, content) in extra {
            zip.add_bytes(name, content.as_bytes()).expect("extra");
        }
        zip.finish().expect("finish");
    }

    #[test]
    fn plugins_need_approval_for_new_permissions() {
        let tmp = TempDir::new().expect("temp dir");
        let plugins = tmp.path().join("plugins");
        let file = tmp.path().join("a.xcvplugin");
        package(&file, "one.example.org", &[]);
        let mut plugin =
            PluginPackage::read(&file).expect("read").install(&plugins).expect("install");
        assert!(plugin.may_run());
        plugin.set_setting("color", "blue").expect("setting");

        // Somebody swaps the files: the plugin may no longer run.
        fs::write(plugins.join("a.b/plugin.toml"), manifest("evil.example.org")).expect("write");
        let changed = &installed_plugins(&plugins)[0];
        assert!(changed.needs_review() && !changed.may_run());

        package(&file, "two.example.org", &[]);
        let updated = PluginPackage::read(&file).expect("read").install(&plugins).expect("update");
        assert!(updated.may_run());
        assert_eq!(updated.state.settings["color"], "blue");
        uninstall_plugin(&updated).expect("uninstall");
        assert!(installed_plugins(&plugins).is_empty());
    }

    #[test]
    fn archives_cannot_write_elsewhere() {
        let tmp = TempDir::new().expect("temp dir");
        let file = tmp.path().join("a.xcvplugin");
        package(&file, "one.example.org", &[("plugin/../../evil.js", "x")]);
        let plugins = tmp.path().join("deep/plugins");
        let result = PluginPackage::read(&file).and_then(|package| package.install(&plugins));
        assert!(result.is_err());
        assert!(!tmp.path().join("deep/evil.js").exists() && !tmp.path().join("evil.js").exists());
        assert!(installed_plugins(&plugins).is_empty());
    }
}
