//! Automatic local pre-sync rollback backups (`cache/sync-backups/`).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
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

    /// Save a snapshot of `(logical_key -> original_bytes)` before applying remote changes.
    /// Returns `Ok(None)` if `originals` is empty.
    pub fn record(
        &self,
        reason: impl Into<String>,
        originals: &BTreeMap<String, Vec<u8>>,
    ) -> SyncResult<Option<SyncBackupInfo>> {
        if originals.is_empty() {
            return Ok(None);
        }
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

        let mut files = BTreeMap::new();
        let mut total_bytes = 0u64;
        for (ix, (key, bytes)) in originals.iter().enumerate() {
            let stored = format!("{ix:04}.bin");
            write_file_atomic(&files_dir.join(&stored), bytes)?;
            total_bytes += bytes.len() as u64;
            files.insert(key.clone(), stored);
        }

        let manifest = BackupManifest {
            id: id.clone(),
            created_at: now,
            reason: reason.into(),
            files,
            total_bytes,
        };
        let info = SyncBackupInfo {
            id,
            created_at: manifest.created_at,
            reason: manifest.reason.clone(),
            file_count: manifest.files.len(),
            total_bytes: manifest.total_bytes,
        };
        let encoded = serde_json::to_vec_pretty(&manifest)?;
        write_file_atomic(&dir.join(MANIFEST_NAME), &encoded)?;
        self.prune()?;
        Ok(Some(info))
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

    /// Load the backed-up `(logical_key -> bytes)` map for `id`.
    pub fn load(&self, id: &str) -> SyncResult<BTreeMap<String, Vec<u8>>> {
        let dir = safe_join(&self.root, id)?;
        let manifest_path = dir.join(MANIFEST_NAME);
        let raw = fs::read(&manifest_path).map_err(SyncError::io(&manifest_path))?;
        let manifest: BackupManifest = serde_json::from_slice(&raw)?;
        let files_dir = dir.join("files");
        let mut out = BTreeMap::new();
        for (key, stored) in manifest.files {
            let path = safe_join(&files_dir, &stored)?;
            let bytes = fs::read(&path).map_err(SyncError::io(&path))?;
            out.insert(key, bytes);
        }
        Ok(out)
    }

    fn prune(&self) -> SyncResult<()> {
        let items = self.list()?;
        for stale in items.into_iter().skip(MAX_BACKUPS) {
            if let Ok(dir) = safe_join(&self.root, &stale.id) {
                let _ = fs::remove_dir_all(dir);
            }
        }
        Ok(())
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
        for i in 0..12 {
            let mut files = BTreeMap::new();
            files.insert("launcher/portable_config.json".into(), format!("v{i}").into_bytes());
            store.record(format!("sync-{i}"), &files).unwrap();
        }
        let list = store.list().unwrap();
        assert_eq!(list.len(), MAX_BACKUPS);
        let restored = store.load(&list[0].id).unwrap();
        assert!(restored.contains_key("launcher/portable_config.json"));
    }
}
