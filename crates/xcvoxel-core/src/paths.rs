use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use directories::ProjectDirs;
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

    pub fn blobs_dir(&self) -> PathBuf {
        self.cache_dir().join("blobs")
    }

    pub fn meta_cache_dir(&self) -> PathBuf {
        self.cache_dir().join("meta")
    }

    pub fn image_cache_dir(&self) -> PathBuf {
        self.cache_dir().join("images")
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
            self.meta_cache_dir(),
            self.image_cache_dir(),
            self.runtimes_dir(),
            self.plugins_dir(),
            self.themes_dir(),
            self.locales_dir(),
            self.instances_dir(),
        ];
        for dir in dirs {
            fs::create_dir_all(&dir).map_err(|source| CoreError::Io { path: dir, source })?;
        }
        Ok(())
    }
}

/// Safely join a relative untrusted archive/manifest path under `base`, rejecting
/// absolute paths, Windows drive prefixes, or `..` traversal components.
pub fn safe_join(base: &Path, relative: &str) -> CoreResult<PathBuf> {
    let rel_path = Path::new(relative);
    if rel_path.is_absolute() {
        return Err(CoreError::UnsafePath(relative.to_string()));
    }

    let mut clean = PathBuf::new();
    for component in rel_path.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(CoreError::UnsafePath(relative.to_string()));
            }
        }
    }

    if clean.as_os_str().is_empty() {
        return Err(CoreError::UnsafePath(relative.to_string()));
    }

    Ok(base.join(clean))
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
}
