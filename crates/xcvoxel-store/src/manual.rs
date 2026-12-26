//! Files that may only be downloaded in the browser: recognize them in the user's download
//! folder and move them into place.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use xcvoxel_core::safe_join;
use xcvoxel_instance::{ContentIndex, ContentKind, TrackedFile};
use xcvoxel_net::{FileHashes, curseforge_fingerprint, verify_file};

use crate::error::StoreResult;
use crate::install::{InstanceDirs, place_file};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualDownload {
    pub title: String,
    pub page_url: String,
    pub file_name: String,
    pub hashes: FileHashes,
    pub fingerprint: Option<u32>,
    pub size: Option<u64>,
    /// Where the file belongs, relative to the game folder.
    pub path: String,
    /// Entry for the content index, if the file is tracked.
    pub tracked: Option<(ContentKind, TrackedFile)>,
}

impl ManualDownload {
    /// Whether `path` is the wanted file. Browsers rename files, so the content decides.
    fn matches(&self, path: &Path) -> bool {
        let Ok(meta) = fs::metadata(path) else { return false };
        if !meta.is_file() || self.size.is_some_and(|size| size != meta.len()) {
            return false;
        }
        if let Some(expected) = self.hashes.best() {
            return verify_file(path, &expected).unwrap_or(false);
        }
        match self.fingerprint {
            Some(wanted) => fs::read(path).is_ok_and(|raw| curseforge_fingerprint(&raw) == wanted),
            None => path.file_name().is_some_and(|name| name.to_string_lossy() == self.file_name),
        }
    }
}

/// Look for wanted files in `folder`. Returns `(index into wanted, path)`.
pub fn find_downloaded(folder: &Path, wanted: &[ManualDownload]) -> Vec<(usize, PathBuf)> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let candidates: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            let extension = path.extension().map(|ext| ext.to_string_lossy().to_ascii_lowercase());
            matches!(extension.as_deref(), Some("jar" | "zip" | "litemod"))
        })
        .collect();
    wanted
        .iter()
        .enumerate()
        .filter_map(|(index, wanted)| {
            Some((index, candidates.iter().find(|path| wanted.matches(path))?.clone()))
        })
        .collect()
}

/// Copy a found file to where it belongs. The user's own copy stays in the download folder.
pub fn import_downloaded(
    dirs: InstanceDirs<'_>,
    wanted: &ManualDownload,
    source: &Path,
) -> StoreResult<()> {
    let io_error = |path: &Path| {
        let path = path.to_path_buf();
        move |source| xcvoxel_instance::InstanceError::Io { path, source }
    };
    let copy = |target: &Path| {
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(io_error(parent))?;
        }
        fs::copy(source, target).map_err(io_error(source))
    };
    match &wanted.tracked {
        Some((kind, tracked)) => {
            let staged = safe_join(dirs.staging, &wanted.file_name)?;
            copy(&staged)?;
            place_file(&ContentIndex::new(dirs.instance), dirs.game, *kind, &staged, tracked)?;
        }
        None => {
            copy(&safe_join(dirs.game, &wanted.path)?)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn renamed_downloads_are_found_by_content() {
        let tmp = TempDir::new().expect("temp dir");
        let downloads = tmp.path().join("Downloads");
        fs::create_dir_all(&downloads).expect("dir");
        fs::write(downloads.join("mod (1).jar"), b"wanted").expect("file");
        fs::write(downloads.join("mod.jar"), b"others").expect("file");
        let [instance, game, staging] =
            ["i", "i/minecraft", "staging"].map(|name| tmp.path().join(name));
        let wanted = ManualDownload {
            title: "Mod".into(),
            page_url: String::new(),
            file_name: "mod.jar".into(),
            hashes: FileHashes::default(),
            fingerprint: Some(curseforge_fingerprint(b"wanted")),
            size: Some(6),
            path: "mods/mod.jar".into(),
            tracked: Some((
                ContentKind::Mod,
                TrackedFile { file_name: "mod.jar".into(), ..TrackedFile::default() },
            )),
        };
        let found = find_downloaded(&downloads, std::slice::from_ref(&wanted));
        assert_eq!(found, [(0, downloads.join("mod (1).jar"))]);
        let dirs = InstanceDirs { instance: &instance, game: &game, staging: &staging };
        import_downloaded(dirs, &wanted, &found[0].1).expect("import");
        assert_eq!(fs::read(game.join("mods/mod.jar")).expect("read"), b"wanted");
        assert!(found[0].1.is_file(), "the download itself stays");
        assert_eq!(ContentIndex::new(&instance).list(ContentKind::Mod).len(), 1);
    }
}
