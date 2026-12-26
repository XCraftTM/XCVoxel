//! Space on the disk.

use std::fs;
use std::time::{Duration, SystemTime};

use tracing::info;
use xcvoxel_core::unix_now;

use crate::error::{AppResult, blocking};
use crate::launcher::Launcher;

/// Looking at every downloaded file takes a while on slow drives.
const CLEAN_EVERY: Duration = Duration::from_secs(7 * 24 * 3600);

/// Bytes that can be freed without losing anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Removable {
    /// Downloaded files that no instance uses any more.
    pub unused_files: u64,
    /// Answers of stores and pictures, which are fetched again when somebody looks at them.
    pub cache: u64,
}

impl Launcher {
    pub async fn removable(&self) -> AppResult<Removable> {
        let launcher = self.clone();
        blocking(move || {
            let unused_files =
                launcher.unused_since(Duration::ZERO).iter().map(|(_, size)| size).sum();
            let pictures = fs::read_dir(launcher.web_images_dir()).into_iter().flatten().flatten();
            let pictures: u64 = pictures.filter_map(|file| Some(file.metadata().ok()?.len())).sum();
            let answers = launcher.db().cache_size()?;
            Ok(Removable { unused_files, cache: pictures + answers })
        })
        .await
    }

    /// Delete what stores said, and pictures. Games still start without a connection after it.
    pub async fn clear_cache(&self) -> AppResult<()> {
        let launcher = self.clone();
        blocking(move || {
            for file in fs::read_dir(launcher.web_images_dir()).into_iter().flatten().flatten() {
                // One that is being written right now stays.
                let _ = fs::remove_file(file.path());
            }
            Ok(launcher.db().clear_cache()?)
        })
        .await
    }

    /// Delete unused files. Nothing should be installed at the same time.
    pub async fn delete_unused_files(&self) -> AppResult<()> {
        let launcher = self.clone();
        blocking(move || {
            launcher.delete_unused_since(Duration::ZERO);
            Ok(())
        })
        .await
    }

    /// Once a week, delete what nobody needed for a week. Call it on a worker thread.
    pub fn clean_up_downloads(&self) {
        let note = self.paths().cache_dir().join("cleaned");
        let age = fs::metadata(&note).and_then(|meta| meta.modified()).map(|at| at.elapsed());
        if age.is_ok_and(|age| age.is_ok_and(|age| age < CLEAN_EVERY))
            || fs::write(&note, []).is_err()
        {
            return;
        }
        self.delete_unused_since(CLEAN_EVERY);
        let _ = self.db().prune_cache(unix_now());
    }

    fn unused_since(&self, age: Duration) -> Vec<(std::path::PathBuf, u64)> {
        self.net().cas().map(|cas| cas.unused(SystemTime::now() - age)).unwrap_or_default()
    }

    fn delete_unused_since(&self, age: Duration) {
        let mut freed = 0;
        for (path, size) in self.unused_since(age) {
            if fs::remove_file(path).is_ok() {
                freed += size;
            }
        }
        info!(freed, "deleted downloads that nothing uses any more");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instances::tests::launcher;

    #[tokio::test]
    async fn unused_downloads_are_deleted_after_a_while() {
        let (_tmp, launcher) = launcher();
        let blob = launcher.paths().blobs_dir().join("sha1/aa/aa");
        fs::create_dir_all(blob.parent().expect("folder")).expect("dir");
        fs::write(&blob, "left over").expect("file");
        let old = SystemTime::now() - Duration::from_secs(8 * 24 * 3600);
        fs::File::options().write(true).open(&blob).expect("open").set_modified(old).expect("age");
        assert_eq!(launcher.removable().await.expect("size").unused_files, 9);
        launcher.clean_up_downloads();
        assert!(!blob.exists());

        // Not again so soon.
        fs::write(&blob, "left over").expect("file");
        fs::File::options().write(true).open(&blob).expect("open").set_modified(old).expect("age");
        launcher.clean_up_downloads();
        assert!(blob.exists());
        launcher.delete_unused_files().await.expect("delete");
        assert!(!blob.exists());
    }

    #[tokio::test]
    async fn the_cache_can_be_cleared() {
        let (_tmp, launcher) = launcher();
        let picture = launcher.web_images_dir().join("abc");
        fs::create_dir_all(launcher.web_images_dir()).expect("dir");
        fs::write(&picture, "picture").expect("file");
        assert_eq!(launcher.removable().await.expect("size").cache, 7);
        launcher.clear_cache().await.expect("clear");
        assert!(!picture.exists());
        assert_eq!(launcher.removable().await.expect("size").cache, 0);
    }
}
