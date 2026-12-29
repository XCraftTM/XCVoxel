//! Cross-device synchronization engine: conflict-free content-addressed vault, pluggable
//! backends (Sync Folder, WebDAV), optional Argon2id + XChaCha20-Poly1305 encryption,
//! structured 3-way merging, and automatic local rollback backups.

#![forbid(unsafe_code)]

pub mod backup;
pub mod config;
pub mod crypto;
pub mod engine;
pub mod error;
pub mod store;
pub mod vault;

pub use backup::{BackupStore, SyncBackupInfo};
pub use config::{
    DEFAULT_SYNC_FOLDER_NAME, DetectedCloudFolder, DeviceSyncCategories, DeviceSyncConfig,
    KnownDevice, SyncBackendConfig, default_device_name, detect_cloud_folders,
};
pub use crypto::{VaultCodec, generate_passphrase};
pub use engine::{
    LocalItem, LocalSnapshot, SyncPlan, open_or_init_vault, resolve_conflict, run_sync,
};
pub use error::{SyncError, SyncResult};
pub use store::{FolderStore, RemoteStore, WebDavStore};
pub use vault::{
    BaselineState, ConflictChoice, SyncConflict, SyncSummary, SyncedPlaySession, VaultHeader,
};
