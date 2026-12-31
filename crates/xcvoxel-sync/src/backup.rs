//! Automatic local pre-sync rollback backups (`cache/sync-backups/`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tracing::warn;
use xcvoxel_core::{safe_join, unix_now, write_file_atomic};

use crate::error::{SyncError, SyncResult};

const MAX_BACKUPS: usize = 10;
const MANIFEST_NAME: &str = "backup.json";

/// Metadata of one automatic pre-sync rollback snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncBackupInfo {
    pub id: String,
    pub created_at: i64,
    pub reason: String,
    pub file_count: usize,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BackupManifest {
    id: String,
    created_at: i64,
    reason: String,
    /// Relative logical key -> relative path under `files/` inside this backup folder.
    files: BTreeMap<String, String>,
    total_bytes: u64,
}

/// Manages local rollback snapshots taken right before sync overwrites or deletes files.
pub struct BackupStore {
    root: PathBuf,
}

impl BackupStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Start a backup, and delete the oldest ones.
    pub fn start(&self, reason: impl Into<String>) -> SyncResult<BackupWriter> {
        self.prune(MAX_BACKUPS - 1)?;
        let now = unix_now();
        let mut id = format!("backup-{now}");
        let mut suffix = 1u32;
        while self.root.join(&id).exists() {
            id = format!("backup-{now}-{suffix}");
            suffix += 1;
        }
        let dir = self.root.join(&id);
        let files_dir = dir.join("files");
        fs::create_dir_all(&files_dir).map_err(SyncError::io(&files_dir))?;
        let manifest = BackupManifest {
            id,
            created_at: now,
            reason: reason.into(),
            files: BTreeMap::new(),
            total_bytes: 0,
        };
        Ok(BackupWriter { dir, manifest })
    }

    /// List available rollback snapshots, newest first.
    pub fn list(&self) -> SyncResult<Vec<SyncBackupInfo>> {
        if !self.root.is_dir() {
            return Ok(Vec::new());
        }
        let mut items = Vec::new();
        for entry in fs::read_dir(&self.root).map_err(SyncError::io(&self.root))?.flatten() {
            let manifest_path = entry.path().join(MANIFEST_NAME);
            if !manifest_path.is_file() {
                continue;
            }
            if let Ok(raw) = fs::read(&manifest_path)
                && let Ok(manifest) = serde_json::from_slice::<BackupManifest>(&raw)
            {
                items.push(SyncBackupInfo {
                    id: manifest.id,
                    created_at: manifest.created_at,
                    reason: manifest.reason,
                    file_count: manifest.files.len(),
                    total_bytes: manifest.total_bytes,
                });
            }
        }
        items.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| b.id.cmp(&a.id)));
        Ok(items)
    }

    /// The saved copies of backup `id` by their logical key.
    pub fn load(&self, id: &str) -> SyncResult<BTreeMap<String, PathBuf>> {
        let dir = safe_join(&self.root, id)?;
        let manifest_path = dir.join(MANIFEST_NAME);
        let raw = fs::read(&manifest_path).map_err(SyncError::io(&manifest_path))?;
        let manifest: BackupManifest = serde_json::from_slice(&raw)?;
        let files_dir = dir.join("files");
        let copy = |(key, stored): (String, String)| Ok((key, safe_join(&files_dir, &stored)?));
        manifest.files.into_iter().map(copy).collect()
    }

    fn prune(&self, keep: usize) -> SyncResult<()> {
        for stale in self.list()?.into_iter().skip(keep) {
            if let Ok(dir) = safe_join(&self.root, &stale.id) {
                let _ = fs::remove_dir_all(dir);
            }
        }
        Ok(())
    }
}

/// A backup that is being made. It counts even if the sync ends early.
pub struct BackupWriter {
    dir: PathBuf,
    manifest: BackupManifest,
}

impl BackupWriter {
    pub fn add_file(&mut self, key: &str, file: &Path) -> SyncResult<()> {
        self.add(key, |target| fs::copy(file, target).map_err(SyncError::io(file)))
    }

    pub fn add_bytes(&mut self, key: &str, bytes: &[u8]) -> SyncResult<()> {
        let write = |target: &Path| fs::write(target, bytes).map_err(SyncError::io(target));
        self.add(key, |target| write(target).map(|()| bytes.len() as u64))
    }

    fn add(&mut self, key: &str, save: impl FnOnce(&Path) -> SyncResult<u64>) -> SyncResult<()> {
        // The first copy is what was there before.
        if self.manifest.files.contains_key(key) {
            return Ok(());
        }
        let stored = format!("{:04}.bin", self.manifest.files.len());
        self.manifest.total_bytes += save(&self.dir.join("files").join(&stored))?;
        self.manifest.files.insert(key.to_string(), stored);
        Ok(())
    }
}

impl Drop for BackupWriter {
    fn drop(&mut self) {
        let saved = serde_json::to_vec_pretty(&self.manifest)
            .map_err(SyncError::from)
            .and_then(|raw| Ok(write_file_atomic(&self.dir.join(MANIFEST_NAME), &raw)?));
        if let Err(err) = saved {
            warn!(%err, "a backup has no list of its files");
        }
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn backups_record_restore_and_prune_oldest() {
        let tmp = TempDir::new().unwrap();
        let store = BackupStore::new(tmp.path().join("backups"));
        let file = tmp.path().join("house.litematic");
        for i in 0..12 {
            let mut backup = store.start(format!("sync-{i}")).unwrap();
            backup.add_bytes("launcher/portable_config.json", b"settings").unwrap();
            fs::write(&file, format!("v{i:02}")).unwrap();
            backup.add_file("instances/a/custom/house.litematic", &file).unwrap();
        }
        let list = store.list().unwrap();
        assert_eq!(list.len(), MAX_BACKUPS);
        assert_eq!((list[0].file_count, list[0].total_bytes), (2, 11));
        let restored = store.load(&list[0].id).unwrap();
        assert_eq!(fs::read(&restored["launcher/portable_config.json"]).unwrap(), b"settings");
        assert!(
            fs::read(&restored["instances/a/custom/house.litematic"]).unwrap().starts_with(b"v")
        );
    }
}
