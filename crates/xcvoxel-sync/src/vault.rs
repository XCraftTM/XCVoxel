//! The vault in the shared folder or on the server: a header, one manifest per device that only
//! this device writes, and blobs that never change.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use tracing::warn;
use uuid::Uuid;
use xcvoxel_core::write_file_atomic;

use crate::crypto::{VaultCodec, generate_salt_b64};
use crate::error::{SyncError, SyncResult};
use crate::legacy;
use crate::local::{FileRef, WorldFiles, world_hash};
use crate::store::RemoteStore;

/// XCVoxel 0.1.1 wrote format 1, whose manifests cannot say who changed something after whom. It
/// refuses this one, so it cannot take files away from devices with a newer version.
pub const VAULT_FORMAT_VERSION: u32 = 2;

const VAULT_HEADER_KEY: &str = "vault.json";
const DEVICES: &str = "v2/devices";

/// Top-level vault descriptor stored unencrypted at `vault.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct VaultHeader {
    format_version: u32,
    vault_id: String,
    encrypted: bool,
    /// Base64 16-byte Argon2id salt when `encrypted == true`.
    #[serde(skip_serializing_if = "Option::is_none")]
    kdf_salt: Option<String>,
    /// Base64 encrypted verification token so any device detects a wrong passphrase immediately.
    #[serde(skip_serializing_if = "Option::is_none")]
    verifier: Option<String>,
}

/// Which changes something contains: for each device, the number of its last one. If one version
/// contains all changes of another, it came after it. If neither does, two devices changed the
/// same thing without knowing of each other.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Version(pub(crate) BTreeMap<String, i64>);

impl Version {
    /// Whether it contains all changes of `other`.
    pub fn contains(&self, other: &Self) -> bool {
        other.0.iter().all(|(device, change)| self.0.get(device).is_some_and(|own| own >= change))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn add(&mut self, other: &Self) {
        for (device, change) in &other.0 {
            let own = self.0.entry(device.clone()).or_default();
            *own = (*own).max(*change);
        }
    }

    /// With one more change. Times as numbers stay in order even if a device forgets its state.
    pub fn changed_by(mut self, device: &str, now: i64) -> Self {
        let last = self.0.values().max().copied().unwrap_or_default();
        self.0.insert(device.to_string(), now.max(last + 1));
        self
    }
}

/// What a device has under one key.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestEntry {
    #[serde(flatten)]
    pub file: FileRef,
    pub modified_at: i64,
    /// The user deleted it. A key that is missing says nothing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
    #[serde(default)]
    pub version: Version,
}

impl ManifestEntry {
    /// Hash of its content, unless it was deleted.
    pub fn sha256(&self) -> Option<&str> {
        (!self.deleted).then_some(&self.file.sha256)
    }
}

/// Published state of one participating computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceManifest {
    pub device_id: String,
    pub device_name: String,
    pub updated_at: i64,
    pub entries: BTreeMap<String, ManifestEntry>,
    /// Blobs the device could not read. Whoever has their content uploads them again.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub wanted: BTreeSet<String>,
}

/// What this device and the vault agreed on, kept in `sync/device_state.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SyncState {
    pub vault_id: Option<String>,
    /// The entries of the own manifest. A local file that differs was changed here.
    pub entries: BTreeMap<String, ManifestEntry>,
    /// How this version writes entries that contain more than it knows, such as games of
    /// instances that are not here. Only what differs from that was changed here.
    pub rendered: BTreeMap<String, String>,
    /// Instances the user took out of the sync. They do not come back once they are deleted.
    pub left_out: BTreeSet<String>,
    /// Blobs this device no longer needs, and since when.
    pub retired: BTreeMap<String, i64>,
    /// What XCVoxel 0.1.1 agreed on. Only good for finding files that did not change since then.
    #[serde(skip_serializing)]
    pub synced_hashes: BTreeMap<String, Option<String>>,
}

impl SyncState {
    /// Without a state, nothing is deleted or replaced, only asked about.
    pub fn load(path: &Path) -> Self {
        let Ok(raw) = fs::read(path) else { return Self::default() };
        serde_json::from_slice(&raw).unwrap_or_else(|err| {
            warn!(%err, "the state of the sync cannot be read");
            Self::default()
        })
    }

    pub fn save(&self, path: &Path) -> SyncResult<()> {
        Ok(write_file_atomic(path, &serde_json::to_vec_pretty(self)?)?)
    }

    pub(crate) fn forget(&mut self, key: &str) {
        self.entries.remove(key);
        self.rendered.remove(key);
    }
}

/// An open vault.
pub struct Vault {
    store: Box<dyn RemoteStore>,
    id: String,
    pub(crate) codec: VaultCodec,
}

impl Vault {
    /// Open the vault the user chose, or make one.
    pub async fn connect(
        store: Box<dyn RemoteStore>,
        passphrase: Option<&str>,
    ) -> SyncResult<Self> {
        store.probe().await?;
        let passphrase = passphrase.filter(|p| !p.is_empty());
        if let Some(header) = read_header(store.as_ref()).await? {
            if passphrase.is_some() && !header.encrypted {
                return Err(SyncError::NotEncrypted);
            }
            return Self::unlock(store, header, passphrase).await;
        }
        for folder in [DEVICES, legacy::DEVICES] {
            if !store.list_prefix(folder).await?.is_empty() {
                // A cloud drive that is still loading.
                return Err(SyncError::VaultMissing);
            }
        }
        let mut header = VaultHeader {
            format_version: VAULT_FORMAT_VERSION,
            vault_id: Uuid::new_v4().to_string(),
            encrypted: passphrase.is_some(),
            kdf_salt: None,
            verifier: None,
        };
        let mut codec = VaultCodec::plain();
        if let Some(passphrase) = passphrase {
            let salt = generate_salt_b64()?;
            codec = VaultCodec::from_passphrase(passphrase, &salt)?;
            header.verifier = Some(codec.create_verifier_b64()?);
            header.kdf_salt = Some(salt);
        }
        store.put(VAULT_HEADER_KEY, &serde_json::to_vec_pretty(&header)?).await?;
        Ok(Self { store, id: header.vault_id, codec })
    }

    /// Open a vault that was connected before. `is_encrypted` is what was true then: whoever can
    /// write to the storage must not be able to switch the encryption off.
    pub async fn open(
        store: Box<dyn RemoteStore>,
        passphrase: Option<&str>,
        is_encrypted: bool,
    ) -> SyncResult<Self> {
        let header = read_header(store.as_ref()).await?.ok_or(SyncError::VaultMissing)?;
        if is_encrypted && !header.encrypted {
            return Err(SyncError::EncryptionGone);
        }
        Self::unlock(store, header, passphrase).await
    }

    async fn unlock(
        store: Box<dyn RemoteStore>,
        mut header: VaultHeader,
        passphrase: Option<&str>,
    ) -> SyncResult<Self> {
        let codec = if header.encrypted {
            let pass = passphrase.filter(|p| !p.is_empty()).ok_or(SyncError::EncryptionRequired)?;
            let missing = || SyncError::Crypto("vault.json is incomplete".into());
            let codec =
                VaultCodec::from_passphrase(pass, header.kdf_salt.as_deref().ok_or_else(missing)?)?;
            codec.verify_token(header.verifier.as_deref().ok_or_else(missing)?)?;
            codec
        } else {
            VaultCodec::plain()
        };
        let vault = Self { store, id: header.vault_id.clone(), codec };
        if header.format_version == legacy::FORMAT_VERSION {
            legacy::take_over(&vault, vault.store.as_ref()).await?;
            header.format_version = VAULT_FORMAT_VERSION;
            let raw = serde_json::to_vec_pretty(&header)?;
            vault.store.put(VAULT_HEADER_KEY, &raw).await?;
        }
        Ok(vault)
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn is_encrypted(&self) -> bool {
        self.codec.is_encrypted()
    }

    /// The manifests of all devices, this one included. One that cannot be read is left out: what
    /// is unknown changes nothing.
    pub(crate) async fn manifests(&self) -> SyncResult<Vec<DeviceManifest>> {
        let mut manifests = Vec::new();
        for key in self.store.list_prefix(DEVICES).await? {
            let read = self.manifest(&key).await;
            match read {
                Ok(Some(manifest)) if device_key(&manifest.device_id) == key => {
                    manifests.push(manifest);
                }
                Ok(_) => {}
                Err(err) if err.stops_everything() => return Err(err),
                Err(err) => warn!(%err, key, "the manifest of a device cannot be read"),
            }
        }
        Ok(manifests)
    }

    async fn manifest(&self, key: &str) -> SyncResult<Option<DeviceManifest>> {
        let Some(raw) = self.store.get(key).await? else { return Ok(None) };
        Ok(Some(serde_json::from_slice(&self.codec.decode(key, &raw)?)?))
    }

    pub(crate) async fn put_manifest(&self, manifest: &DeviceManifest) -> SyncResult<()> {
        let key = device_key(&manifest.device_id);
        let encoded = self.codec.encode(&key, &serde_json::to_vec(manifest)?)?;
        self.store.put(&key, &encoded).await
    }

    fn blob_key(&self, id: &str) -> String {
        let name = self.codec.blob_name(id);
        format!("v2/blobs/{}/{name}.bin", name.get(..2).unwrap_or("00"))
    }

    pub(crate) async fn has_blob(&self, id: &str) -> SyncResult<bool> {
        self.store.exists(&self.blob_key(id)).await
    }

    pub(crate) async fn put_blob(&self, id: &str, content: Vec<u8>) -> SyncResult<()> {
        let (codec, name) = (self.codec.clone(), id.to_string());
        let encoded = tokio::task::spawn_blocking(move || codec.encode(&name, &content)).await;
        let encoded = encoded.map_err(|err| SyncError::Backend(err.to_string()))??;
        self.store.put(&self.blob_key(id), &encoded).await
    }

    pub(crate) async fn delete_blob(&self, id: &str) -> SyncResult<()> {
        self.store.delete(&self.blob_key(id)).await?;
        self.store.delete(&legacy::blob_key(id)).await
    }

    /// A part of a file, or a whole one.
    pub(crate) async fn blob(&self, sha256: &str) -> SyncResult<Vec<u8>> {
        let content = self.unverified_blob(sha256).await?;
        if FileRef::of(&content).sha256 == sha256 {
            Ok(content)
        } else {
            Err(SyncError::BlobBroken(sha256.to_string()))
        }
    }

    /// The files of a world.
    pub(crate) async fn world(&self, sha256: &str) -> SyncResult<WorldFiles> {
        let broken = || SyncError::BlobBroken(sha256.to_string());
        let content = self.unverified_blob(sha256).await?;
        let files: WorldFiles = serde_json::from_slice(&content).map_err(|_| broken())?;
        if world_hash(&files) == sha256 { Ok(files) } else { Err(broken()) }
    }

    async fn unverified_blob(&self, id: &str) -> SyncResult<Vec<u8>> {
        let opened = if let Some(raw) = self.store.get(&self.blob_key(id)).await? {
            self.codec.decode(id, &raw)
        } else if let Some(raw) = self.store.get(&legacy::blob_key(id)).await? {
            self.codec.decode_unbound(&raw)
        } else {
            return Err(SyncError::BlobMissing(id.to_string()));
        };
        opened.map_err(|_| SyncError::BlobBroken(id.to_string()))
    }
}

async fn read_header(store: &dyn RemoteStore) -> SyncResult<Option<VaultHeader>> {
    let Some(raw) = store.get(VAULT_HEADER_KEY).await? else { return Ok(None) };
    let header: VaultHeader = serde_json::from_slice(&raw)?;
    match header.format_version {
        legacy::FORMAT_VERSION | VAULT_FORMAT_VERSION => Ok(Some(header)),
        other => Err(SyncError::UnsupportedVersion(other)),
    }
}

fn device_key(device_id: &str) -> String {
    format!("{DEVICES}/{device_id}.bin")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_know_what_came_after_what() {
        let first = Version::default().changed_by("a", 10);
        let second = first.clone().changed_by("b", 5);
        assert!(second.contains(&first) && !first.contains(&second));
        assert_eq!(second.0["b"], 11, "a slow clock does not matter");
        let other = first.clone().changed_by("a", 20);
        assert!(!second.contains(&other) && !other.contains(&second), "neither knew of the other");
        let mut both = second.clone();
        both.add(&other);
        assert!(both.contains(&second) && both.contains(&other));
    }
}
