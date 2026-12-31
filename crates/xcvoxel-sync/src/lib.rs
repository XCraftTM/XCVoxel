//! Cross-device synchronization engine: content-addressed vault with one manifest per device,
//! pluggable backends (Sync Folder, WebDAV), optional Argon2id + XChaCha20-Poly1305 encryption,
//! structured 3-way merging, and automatic local rollback backups.

#![forbid(unsafe_code)]

pub mod backup;
pub mod config;
pub mod crypto;
pub mod engine;
pub mod error;
mod legacy;
pub mod local;
mod merge;
pub mod store;
pub mod vault;

pub use backup::{BackupStore, BackupWriter, SyncBackupInfo};
pub use config::{
    DEFAULT_SYNC_FOLDER_NAME, DetectedCloudFolder, DeviceSyncCategories, DeviceSyncConfig,
    KnownDevice, SyncBackendConfig, default_device_name, detect_cloud_folders,
};
pub use crypto::generate_passphrase;
pub use engine::{
    ConflictChoice, SyncConflict, SyncOutcome, SyncProblem, SyncSummary, resolve_conflicts,
    run_sync,
};
pub use error::{SyncError, SyncResult};
pub use local::{Content, HashCache, LocalItem, LocalSide, LocalSnapshot, Scope};
pub use merge::SyncedPlaySession;
pub use store::{FolderStore, RemoteStore, WebDavStore};
pub use vault::{SyncState, Vault};
