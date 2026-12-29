//! Device-local cross-device sync configuration (`sync/device.toml`) and cloud folder detection.

use std::fs;
use std::path::{Path, PathBuf};

use directories::UserDirs;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use xcvoxel_core::{CoreError, normalize_game_path, write_file_atomic};

use crate::error::{SyncError, SyncResult};

/// Default subfolder created inside a detected cloud drive folder.
pub const DEFAULT_SYNC_FOLDER_NAME: &str = "XCVoxel Sync";

/// Configured remote backend (contains no secrets — passwords live only in the OS keyring).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SyncBackendConfig {
    /// Local folder, NAS mount, Syncthing folder, or cloud-drive folder (OneDrive/Dropbox/etc.).
    Folder { path: PathBuf },
    /// Standard WebDAV endpoint (Nextcloud, ownCloud, Koofr, Storage Box, NAS).
    WebDav { url: String, username: String },
}

/// Which categories participate in cross-device synchronization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceSyncCategories {
    /// Portable launcher config (theme, accent, shortcuts, language, discover, skins).
    /// Machine-specific settings (Java paths, RAM, window size, Linux options) stay local.
    pub launcher: bool,
    /// Configured stores and plugin list (never API keys or tokens).
    pub stores_and_plugins: bool,
    /// Local cross-instance sync profiles (`sync/profiles.toml` and shared profile files).
    pub profiles: bool,
    /// Lightweight instance recipes (metadata, `instance.toml`, mod index, patches, configs).
    pub instances: bool,
    /// Playtime sessions (combined across all devices without conflicts).
    pub playtime: bool,
}

impl Default for DeviceSyncCategories {
    fn default() -> Self {
        Self {
            launcher: true,
            stores_and_plugins: true,
            profiles: true,
            instances: true,
            playtime: true,
        }
    }
}

/// Summary of another device seen in the shared sync vault.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KnownDevice {
    pub id: String,
    pub name: String,
    pub last_seen_at: i64,
}

/// Device-local sync settings persisted in `sync/device.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceSyncConfig {
    pub enabled: bool,
    pub device_id: String,
    pub device_name: String,
    pub backend: Option<SyncBackendConfig>,
    /// Whether vault blobs and manifests are end-to-end encrypted (passphrase is in OS keyring).
    pub encrypted: bool,
    /// Automatically sync quietly on startup and after games exit.
    pub auto_sync: bool,
    pub categories: DeviceSyncCategories,
    /// Extra files or folders inside synced instances' `minecraft/` folders (e.g. `schematics`,
    /// `XaeroWaypoints`, `screenshots`, `saves/MyWorld`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub custom_paths: Vec<String>,
    pub last_synced_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub known_devices: Vec<KnownDevice>,
}

impl Default for DeviceSyncConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            device_id: Uuid::new_v4().to_string(),
            device_name: default_device_name(),
            backend: None,
            encrypted: false,
            auto_sync: true,
            categories: DeviceSyncCategories::default(),
            custom_paths: Vec::new(),
            last_synced_at: None,
            known_devices: Vec::new(),
        }
    }
}

impl DeviceSyncConfig {
    pub fn load_or_default(path: &Path) -> SyncResult<Self> {
        if !path.is_file() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(path).map_err(SyncError::io(path))?;
        let mut cfg: Self = toml::from_str(&raw).map_err(CoreError::toml(path))?;
        if cfg.device_id.trim().is_empty() {
            cfg.device_id = Uuid::new_v4().to_string();
        }
        if cfg.device_name.trim().is_empty() {
            cfg.device_name = default_device_name();
        }
        Ok(cfg)
    }

    pub fn save(&self, path: &Path) -> SyncResult<()> {
        let encoded = toml::to_string_pretty(self).map_err(CoreError::from)?;
        write_file_atomic(path, encoded.as_bytes())?;
        Ok(())
    }

    pub fn is_configured(&self) -> bool {
        self.enabled && self.backend.is_some()
    }

    pub fn set_custom_path(&mut self, raw_path: &str, enabled: bool) -> bool {
        let Some(norm) = normalize_game_path(raw_path, true) else {
            return false;
        };
        if enabled {
            if !self.custom_paths.iter().any(|p| p.eq_ignore_ascii_case(&norm)) {
                self.custom_paths.push(norm);
                self.custom_paths.sort();
            }
        } else {
            self.custom_paths.retain(|p| !p.eq_ignore_ascii_case(&norm));
        }
        true
    }
}

/// Human-friendly default name for this computer.
pub fn default_device_name() -> String {
    for var in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(name) = std::env::var(var) {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    if let Ok(raw) = fs::read_to_string("/etc/hostname") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    "My Computer".to_string()
}

/// An existing cloud-drive folder detected on this computer for 1-click setup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedCloudFolder {
    pub label: String,
    pub target: PathBuf,
}

/// Look for common local cloud-drive folders (OneDrive, Google Drive, Dropbox, iCloud, Nextcloud)
/// that already exist on this computer.
pub fn detect_cloud_folders() -> Vec<DetectedCloudFolder> {
    let mut candidates: Vec<(&str, PathBuf)> = Vec::new();
    for var in ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"] {
        if let Ok(val) = std::env::var(var)
            && !val.trim().is_empty()
        {
            candidates.push(("OneDrive", PathBuf::from(val)));
        }
    }
    if let Some(user) = UserDirs::new() {
        let home = user.home_dir();
        candidates.push(("OneDrive", home.join("OneDrive")));
        candidates.push(("Google Drive", home.join("Google Drive")));
        candidates.push(("Google Drive", home.join("My Drive")));
        candidates.push(("Dropbox", home.join("Dropbox")));
        candidates.push(("Nextcloud", home.join("Nextcloud")));
        candidates
            .push(("iCloud Drive", home.join("Library/Mobile Documents/com~apple~CloudDocs")));
        candidates.push(("iCloud Drive", home.join("iCloudDrive")));
    }

    let mut seen_labels = Vec::new();
    let mut found = Vec::new();
    for (label, root) in candidates {
        if !root.is_dir() || seen_labels.contains(&label) {
            continue;
        }
        seen_labels.push(label);
        found.push(DetectedCloudFolder {
            label: label.to_string(),
            target: root.join(DEFAULT_SYNC_FOLDER_NAME),
        });
    }
    found
}
