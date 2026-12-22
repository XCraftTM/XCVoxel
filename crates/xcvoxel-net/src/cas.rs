use std::fs;
use std::path::{Path, PathBuf};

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
            let _ = fs::remove_file(source_path);
            return Ok(dest);
        }
        if fs::rename(source_path, &dest).is_err() {
            fs::copy(source_path, &dest)
                .map_err(|source| NetError::Io { path: dest.clone(), source })?;
            let _ = fs::remove_file(source_path);
        }
        Ok(dest)
    }

    /// Materialize a CAS blob to `dest` via CoW reflink / OS hardlink when enabled,
    /// falling back transparently to a regular file copy across mount points.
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
            if fs::hard_link(blob_path, dest).is_ok() {
                return Ok(());
            }
        }

        fs::copy(blob_path, dest)
            .map_err(|source| NetError::Io { path: dest.to_path_buf(), source })?;
        Ok(())
    }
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
}
