use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use directories::{BaseDirs, ProjectDirs};
use tempfile::NamedTempFile;

use crate::error::{CoreError, CoreResult};

/// Resolved filesystem layout for XCVoxel.
///
/// Supports standard OS directories, `XCVOXEL_DATA_DIR` override, and Portable Mode
/// (enabled automatically when `portable.txt` is placed beside the executable).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LauncherPaths {
    root: PathBuf,
    portable: bool,
}

impl LauncherPaths {
    /// Detect and resolve the active launcher data root.
    pub fn detect() -> CoreResult<Self> {
        if let Ok(override_dir) = std::env::var("XCVOXEL_DATA_DIR") {
            let trimmed = override_dir.trim();
            if !trimmed.is_empty() {
                return Ok(Self { root: PathBuf::from(trimmed), portable: false });
            }
        }

        if let Ok(exe_path) = std::env::current_exe()
            && let Some(exe_dir) = exe_path.parent()
            && exe_dir.join("portable.txt").is_file()
        {
            return Ok(Self { root: exe_dir.join("data"), portable: true });
        }

        let proj =
            ProjectDirs::from("dev", "xcrafttm", "XCVoxel").ok_or(CoreError::MissingDataDir)?;
        Ok(Self { root: proj.data_local_dir().to_path_buf(), portable: false })
    }

    /// Construct a `LauncherPaths` rooted at a custom directory (primarily for tests & portable tools).
    pub fn from_root(root: impl Into<PathBuf>, portable: bool) -> Self {
        Self { root: root.into(), portable }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn is_portable(&self) -> bool {
        self.portable
    }

    pub fn config_file(&self) -> PathBuf {
        self.root.join("config.toml")
    }

    pub fn database_file(&self) -> PathBuf {
        self.root.join("xcvoxel.db")
    }

    pub fn accounts_file(&self) -> PathBuf {
        self.root.join("accounts.json")
    }

    pub fn assets_dir(&self) -> PathBuf {
        self.root.join("assets")
    }

    pub fn libraries_dir(&self) -> PathBuf {
        self.root.join("libraries")
    }

    pub fn cache_dir(&self) -> PathBuf {
        self.root.join("cache")
    }

    /// Answers of stores and other servers.
    pub fn http_cache_file(&self) -> PathBuf {
        self.cache_dir().join("http.db")
    }

    pub fn blobs_dir(&self) -> PathBuf {
        self.cache_dir().join("blobs")
    }

    pub fn image_cache_dir(&self) -> PathBuf {
        self.cache_dir().join("images")
    }

    /// Downloaded updates of the launcher itself.
    pub fn update_dir(&self) -> PathBuf {
        self.cache_dir().join("update")
    }

    pub fn runtimes_dir(&self) -> PathBuf {
        self.root.join("runtimes")
    }

    pub fn plugins_dir(&self) -> PathBuf {
        self.root.join("plugins")
    }

    pub fn themes_dir(&self) -> PathBuf {
        self.root.join("themes")
    }

    pub fn locales_dir(&self) -> PathBuf {
        self.root.join("locales")
    }

    /// Images the user or a pack chose as instance icons.
    pub fn icons_dir(&self) -> PathBuf {
        self.root.join("icons")
    }

    pub fn skins_dir(&self) -> PathBuf {
        self.root.join("skins")
    }

    /// Options, server lists and shared packs for local sync profiles.
    pub fn sync_dir(&self) -> PathBuf {
        self.root.join("sync")
    }

    /// Profile definitions for local cross-instance sync (`sync/profiles.toml`).
    pub fn sync_config_file(&self) -> PathBuf {
        self.sync_dir().join("profiles.toml")
    }

    /// Device-local cross-device sync settings (`sync/device.toml`).
    pub fn device_sync_config_file(&self) -> PathBuf {
        self.sync_dir().join("device.toml")
    }

    /// Last synced 3-way baseline state for cross-device sync (`sync/device_state.json`).
    pub fn device_sync_state_file(&self) -> PathBuf {
        self.sync_dir().join("device_state.json")
    }

    /// Automatic local rollback snapshots taken before cross-device sync overwrites files.
    pub fn sync_backups_dir(&self) -> PathBuf {
        self.cache_dir().join("sync-backups")
    }

    pub fn instances_dir(&self) -> PathBuf {
        self.root.join("instances")
    }

    /// Ensure all top-level launcher directories exist on disk.
    pub fn ensure_dirs(&self) -> CoreResult<()> {
        let dirs = [
            self.root.clone(),
            self.assets_dir(),
            self.libraries_dir(),
            self.blobs_dir(),
            self.image_cache_dir(),
            self.runtimes_dir(),
            self.plugins_dir(),
            self.themes_dir(),
            self.locales_dir(),
            self.icons_dir(),
            self.skins_dir(),
            self.instances_dir(),
        ];
        for dir in dirs {
            fs::create_dir_all(&dir).map_err(|source| CoreError::Io { path: dir, source })?;
        }
        Ok(())
    }
}

/// The `.toml` files directly inside `dir`, sorted by name.
pub(crate) fn toml_files(dir: Option<&Path>) -> Vec<PathBuf> {
    let Some(Ok(entries)) = dir.map(fs::read_dir) else { return Vec::new() };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "toml"))
        .collect();
    files.sort();
    files
}

/// A file name without what some systems do not allow in it. It may become empty.
pub fn clean_file_name(name: &str) -> String {
    let is_allowed = |c: char| !c.is_control() && !r#"<>:"/\|?*"#.contains(c);
    let name: String = name.chars().map(|c| if is_allowed(c) { c } else { '-' }).collect();
    name.trim_start().trim_end_matches(['.', ' ']).to_string()
}

/// Whether Windows takes a name for something else than a file in its folder: `a:b` is a drive or
/// a hidden stream, `nul.txt` a device, and `a.` the same as `a`.
fn is_special_on_windows(name: &str) -> bool {
    const DEVICES: [&str; 6] = ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"];
    let stem = name.split('.').next().unwrap_or(name).trim_end().to_uppercase();
    let is_port = ["COM", "LPT"].iter().any(|port| {
        let number = stem.strip_prefix(port).map(|rest| rest.chars().collect::<Vec<_>>());
        matches!(number.as_deref(), Some(['0'..='9' | '¹' | '²' | '³']))
    });
    name.contains(':') || name.ends_with(['.', ' ']) || is_port || DEVICES.contains(&&*stem)
}

/// Safely join a relative untrusted archive/manifest path under `base`, rejecting
/// absolute paths, `..` traversal components, and what Windows does not take for a plain name.
pub fn safe_join(base: &Path, relative: &str) -> CoreResult<PathBuf> {
    let refused = || CoreError::UnsafePath(relative.to_string());
    let mut joined = base.to_path_buf();
    let mut is_empty = true;
    for component in Path::new(relative).components() {
        match component {
            Component::Normal(part) => {
                if cfg!(windows) && is_special_on_windows(&part.to_string_lossy()) {
                    return Err(refused());
                }
                joined.push(part);
                is_empty = false;
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(refused());
            }
        }
    }
    if is_empty || !joined.starts_with(base) {
        return Err(refused());
    }
    Ok(joined)
}

/// Atomically write bytes to `target` by flushing a temporary file in the same directory
/// and renaming it into place.
pub fn write_file_atomic(target: &Path, contents: &[u8]) -> CoreResult<()> {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|source| CoreError::Io { path: parent.to_path_buf(), source })?;

    let mut temp = NamedTempFile::new_in(parent)
        .map_err(|source| CoreError::Io { path: parent.to_path_buf(), source })?;
    temp.write_all(contents)
        .map_err(|source| CoreError::Io { path: target.to_path_buf(), source })?;
    temp.as_file()
        .sync_all()
        .map_err(|source| CoreError::Io { path: target.to_path_buf(), source })?;

    temp.persist(target)
        .map_err(|err| CoreError::Io { path: target.to_path_buf(), source: err.error })?;
    Ok(())
}

/// Whether the launcher runs in the sandbox of Flatpak.
pub fn is_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
}

/// Where the programs of this user keep their data. In a sandbox, `BaseDirs` only knows the
/// folder of the launcher itself.
pub fn user_data_dir() -> Option<PathBuf> {
    let dirs = BaseDirs::new()?;
    let hidden = is_flatpak().then(|| dirs.home_dir().join(".local/share"));
    Some(hidden.unwrap_or_else(|| dirs.data_dir().to_path_buf()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn ensure_dirs_and_atomic_write_work() {
        let tmp = TempDir::new().expect("temp dir");
        let paths = LauncherPaths::from_root(tmp.path(), true);
        assert!(paths.is_portable());
        paths.ensure_dirs().expect("ensure dirs");

        assert!(paths.instances_dir().is_dir());
        assert!(paths.blobs_dir().is_dir());
        assert!(paths.plugins_dir().is_dir());

        let file = paths.config_file();
        write_file_atomic(&file, b"theme_id = \"midnight-aqua\"\n").expect("atomic write");
        assert_eq!(fs::read_to_string(&file).expect("read"), "theme_id = \"midnight-aqua\"\n");
    }

    #[test]
    fn safe_join_blocks_traversal_and_absolute_paths() {
        let base = Path::new("instances/test/minecraft");
        assert!(safe_join(base, "mods/sodium.jar").is_ok());
        assert!(safe_join(base, "./config/sodium.json").is_ok());
        assert!(safe_join(base, "../escape.jar").is_err());
        assert!(safe_join(base, "mods/../../escape.jar").is_err());
        assert!(safe_join(base, "/etc/passwd").is_err());
        assert!(safe_join(base, "").is_err());
    }

    #[test]
    fn names_with_a_meaning_on_windows_are_refused_there() {
        let base = Path::new("instances/test/minecraft");
        for name in [
            "mods/C:evil.dll",
            "mods/D:/a.txt",
            "mods/x.jar:stream",
            "nul",
            "config/Aux.json",
            "config/com1 .txt",
            "config/lpt¹",
            "config./a.txt",
            "config/a ",
        ] {
            assert_eq!(safe_join(base, name).is_err(), cfg!(windows), "{name}");
        }
        for name in ["config/console.txt", "config/com10", "config/.nul", "config/a b.c.txt"] {
            assert!(safe_join(base, name).is_ok(), "{name}");
        }
    }
}
