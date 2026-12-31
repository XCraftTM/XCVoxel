use std::path::{Path, PathBuf};
use std::time::SystemTime;
use std::{fs, io};

use crate::error::{NetError, NetResult};
use crate::hash::{ExpectedHash, verify_file};

/// Content-Addressable Storage (CAS) for immutable downloaded blobs (JARs, assets, archives).
#[derive(Debug, Clone)]
pub struct CasStore {
    root: PathBuf,
}

impl CasStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn blob_path(&self, hash: &ExpectedHash) -> PathBuf {
        let prefix = if hash.hex.len() >= 2 { &hash.hex[..2] } else { "00" };
        self.root.join(hash.algorithm.dir_name()).join(prefix).join(&hash.hex)
    }

    /// Return the blob path if it already exists and passes checksum verification.
    pub fn get_verified(&self, hash: &ExpectedHash) -> NetResult<Option<PathBuf>> {
        let path = self.blob_path(hash);
        if verify_file(&path, hash)? { Ok(Some(path)) } else { Ok(None) }
    }

    /// Commit a verified temporary file into the CAS store atomically.
    pub fn commit_file(&self, source_path: &Path, hash: &ExpectedHash) -> NetResult<PathBuf> {
        let dest = self.blob_path(hash);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|source| NetError::Io { path: parent.to_path_buf(), source })?;
        }
        if dest.exists() {
            if verify_file(&dest, hash)? {
                let _ = fs::remove_file(source_path);
                return Ok(dest);
            }
            // A damaged blob (for example edited through a hardlink) is replaced.
            let _ = fs::remove_file(&dest);
        }
        if fs::rename(source_path, &dest).is_err() {
            fs::copy(source_path, &dest)
                .map_err(|source| NetError::Io { path: dest.clone(), source })?;
            let _ = fs::remove_file(source_path);
        }
        Ok(dest)
    }

    /// Whether a file can share its content with others: JARs, ZIPs and assets, which nobody
    /// writes into. A game that saves a linked configuration would change it in every instance.
    pub fn is_shareable(dest: &Path, hash: &str) -> bool {
        let name = dest.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
        let name = name.strip_suffix(".disabled").unwrap_or(&name);
        let is_archive = [".jar", ".zip", ".litemod"].iter().any(|ending| name.ends_with(ending));
        // Assets have no other name than their checksum.
        is_archive || name.eq_ignore_ascii_case(hash)
    }

    /// Materialize a CAS blob to `dest` via CoW reflink / OS hardlink when enabled,
    /// falling back transparently to a regular file copy across mount points. Files that may
    /// change later are never hardlinks.
    pub fn materialize(blob_path: &Path, dest: &Path, use_hardlinks: bool) -> NetResult<()> {
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)
                .map_err(|source| NetError::Io { path: parent.to_path_buf(), source })?;
        }
        if dest.exists() {
            let _ = fs::remove_file(dest);
        }

        if use_hardlinks {
            if reflink_copy::reflink(blob_path, dest).is_ok() {
                return Ok(());
            }
            let hash = blob_path.file_name().unwrap_or_default().to_string_lossy();
            if Self::is_shareable(dest, &hash) && fs::hard_link(blob_path, dest).is_ok() {
                return Ok(());
            }
        }

        fs::copy(blob_path, dest)
            .map_err(|source| NetError::Io { path: dest.to_path_buf(), source })?;
        Ok(())
    }

    /// Files that nothing links to any more, such as those of deleted instances, with their
    /// sizes. Files that came after `before` are left out, as somebody may be about to use them.
    pub fn unused(&self, before: SystemTime) -> Vec<(PathBuf, u64)> {
        let files = xcvoxel_core::list_files(&self.root).unwrap_or_default();
        let is_unused = |(_, path): (String, PathBuf)| {
            let meta = fs::metadata(&path).ok()?;
            let is_old = meta.modified().is_ok_and(|at| at < before);
            (is_old && link_count(&path, &meta).ok()? == 1).then_some((path, meta.len()))
        };
        files.into_iter().filter_map(is_unused).collect()
    }
}

#[cfg(unix)]
fn link_count(_: &Path, meta: &fs::Metadata) -> io::Result<u64> {
    Ok(std::os::unix::fs::MetadataExt::nlink(meta))
}

#[cfg(windows)]
fn link_count(path: &Path, _: &fs::Metadata) -> io::Result<u64> {
    let file = winapi_util::Handle::from_path(path)?;
    Ok(winapi_util::file::information(&file)?.number_of_links())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hash::{HashAlgorithm, hash_bytes};
    use tempfile::TempDir;

    #[test]
    fn cas_commits_verifies_and_materializes_hardlinks() {
        let tmp = TempDir::new().unwrap();
        let cas = CasStore::new(tmp.path().join("blobs"));

        let data = b"xcvoxel-cas-test-payload";
        let expected = ExpectedHash::sha1(hash_bytes(data, HashAlgorithm::Sha1));
        let staging = tmp.path().join("staging.tmp");
        fs::write(&staging, data).unwrap();

        let blob = cas.commit_file(&staging, &expected).unwrap();
        assert!(cas.get_verified(&expected).unwrap().is_some());

        let dest = tmp.path().join("out/library.jar");
        CasStore::materialize(&blob, &dest, true).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), data);
    }

    #[test]
    fn only_files_that_never_change_are_shared() {
        let tmp = TempDir::new().unwrap();
        let cas = CasStore::new(tmp.path().join("blobs"));
        let expected = ExpectedHash::sha1(hash_bytes(b"a = 1", HashAlgorithm::Sha1));
        let staging = tmp.path().join("staging.tmp");
        fs::write(&staging, b"a = 1").unwrap();
        let blob = cas.commit_file(&staging, &expected).unwrap();

        let configs = ["a/mod.toml", "b/mod.toml"].map(|name| tmp.path().join(name));
        for config in &configs {
            CasStore::materialize(&blob, config, true).unwrap();
        }
        fs::write(&configs[0], b"a = 2").unwrap();
        assert_eq!(fs::read(&configs[1]).unwrap(), b"a = 1");
        assert_eq!(fs::read(&blob).unwrap(), b"a = 1");

        let is_shareable = |name: &str| CasStore::is_shareable(Path::new(name), "ab12");
        assert!(
            ["mods/A.JAR", "mods/a.jar.disabled", "p.zip", "ab/ab12"].map(is_shareable)[..]
                .iter()
                .all(|shared| *shared)
        );
        assert!(!["config/a.json", "mods/jar", "a.disabled"].map(is_shareable).contains(&true));
    }

    #[test]
    fn only_old_files_without_other_links_are_unused() {
        let tmp = TempDir::new().unwrap();
        let cas = CasStore::new(tmp.path().join("blobs"));
        let blobs = [b"used", b"free"].map(|data| {
            let expected = ExpectedHash::sha1(hash_bytes(data, HashAlgorithm::Sha1));
            let staging = tmp.path().join("staging.tmp");
            fs::write(&staging, data).unwrap();
            cas.commit_file(&staging, &expected).unwrap()
        });
        fs::hard_link(&blobs[0], tmp.path().join("mod.jar")).unwrap();
        let minute = std::time::Duration::from_secs(60);
        assert_eq!(cas.unused(SystemTime::now() - minute), []);
        assert_eq!(cas.unused(SystemTime::now() + minute), [(blobs[1].clone(), 4)]);
    }

    #[test]
    fn a_damaged_blob_is_replaced() {
        let tmp = TempDir::new().unwrap();
        let cas = CasStore::new(tmp.path().join("blobs"));
        let expected = ExpectedHash::sha1(hash_bytes(b"good", HashAlgorithm::Sha1));
        let blob = cas.blob_path(&expected);
        fs::create_dir_all(blob.parent().unwrap()).unwrap();
        fs::write(&blob, b"bad").unwrap();

        let staging = tmp.path().join("staging.tmp");
        fs::write(&staging, b"good").unwrap();
        cas.commit_file(&staging, &expected).unwrap();
        assert_eq!(fs::read(&blob).unwrap(), b"good");
    }
}
