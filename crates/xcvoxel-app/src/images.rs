//! Pictures from the web, kept on disk in the size they are shown in.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use xcvoxel_core::write_file_atomic;
use xcvoxel_instance::content::write_thumbnail;
use xcvoxel_instance::screenshots;
use xcvoxel_net::{HashAlgorithm, Headers, hash_bytes};

use crate::error::{AppResult, blocking};
use crate::launcher::Launcher;

const MAX_DOWNLOAD: usize = 24 * 1024 * 1024;
/// Pictures nobody looked at for this long are deleted.
const KEEP: Duration = Duration::from_secs(30 * 24 * 60 * 60);

impl Launcher {
    pub(crate) fn web_images_dir(&self) -> PathBuf {
        self.paths().image_cache_dir().join("web")
    }

    /// Download a picture, scale it down to at most `size` pixels per side and return its file.
    pub async fn web_image(&self, url: &str, size: u32) -> AppResult<PathBuf> {
        let key = hash_bytes(format!("{size}:{url}").as_bytes(), HashAlgorithm::Sha1);
        let path = self.web_images_dir().join(key);
        if path.is_file() {
            return Ok(path);
        }
        let bytes = self.net().get_bytes_limited(url, &Headers::new(), MAX_DOWNLOAD).await?;
        blocking(move || {
            if is_svg(&bytes) {
                write_file_atomic(&path, &bytes)?;
            } else {
                write_thumbnail(&bytes, &path, size)?;
            }
            Ok(path)
        })
        .await
    }

    /// Small version of a screenshot.
    pub async fn screenshot_thumbnail(&self, image: PathBuf) -> AppResult<PathBuf> {
        let dir = self.web_images_dir();
        blocking(move || Ok(screenshots::thumbnail(&image, &dir)?)).await
    }

    /// Delete old pictures. Reads the whole folder, so call it on a worker thread.
    pub fn clean_web_images(&self) {
        remove_older_than(&self.web_images_dir(), SystemTime::now() - KEEP);
    }
}

fn is_svg(bytes: &[u8]) -> bool {
    let start = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]);
    start.contains("<svg")
}

fn remove_older_than(dir: &Path, limit: SystemTime) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let old = entry.metadata().and_then(|meta| meta.modified()).is_ok_and(|at| at < limit);
        if old {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_old_pictures_are_deleted() {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let file = tmp.path().join("a");
        fs::write(&file, "x").expect("file");
        remove_older_than(tmp.path(), SystemTime::now() - Duration::from_secs(60));
        assert!(file.is_file());
        remove_older_than(tmp.path(), SystemTime::now() + Duration::from_secs(60));
        assert!(!file.is_file());
    }

    #[test]
    fn badges_are_kept_as_vector_graphics() {
        assert!(is_svg(b"<?xml version='1.0'?>\n<svg width='20'>"));
        assert!(!is_svg(b"\x89PNG\r\n"));
    }
}
