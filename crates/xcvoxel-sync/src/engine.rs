//! Core 3-way synchronization engine operating over any [`RemoteStore`].

use std::collections::{BTreeMap, BTreeSet};

use uuid::Uuid;
use xcvoxel_core::unix_now;
use xcvoxel_net::{HashAlgorithm, hash_bytes};

use crate::config::{DeviceSyncConfig, KnownDevice};
use crate::crypto::{VaultCodec, generate_salt_b64};
use crate::error::{SyncError, SyncResult};
use crate::store::RemoteStore;
use crate::vault::{
    BaselineState, ConflictChoice, DeviceManifest, ManifestEntry, SyncConflict, SyncSummary,
    VAULT_FORMAT_VERSION, VaultHeader, blob_key, device_manifest_key, merge_json_3way,
    merge_options_3way, merge_playtime_bytes, merge_servers_bytes, merge_stores_bytes,
    text_preview,
};

const VAULT_HEADER_KEY: &str = "vault.json";
const MAX_TEXT_BASE_BYTES: usize = 128 * 1024;

/// Local view of one logical synced item prepared by the caller (`xcvoxel-app`).
#[derive(Debug, Clone)]
pub struct LocalItem {
    pub bytes: Vec<u8>,
    pub modified_at: i64,
}

/// Complete local snapshot of all logical keys currently participating in sync.
pub type LocalSnapshot = BTreeMap<String, LocalItem>;

/// Computed remote changes ready to be applied locally (after backing up affected local files).
#[derive(Debug, Clone)]
pub struct SyncPlan {
    pub vault_id: String,
    pub encrypted: bool,
    /// Logical key -> new plaintext bytes to write locally.
    pub to_write: BTreeMap<String, Vec<u8>>,
    /// Logical keys deleted remotely that should be deleted locally.
    pub to_delete: Vec<String>,
    /// Unmergeable divergences awaiting user resolution (local files stay untouched).
    pub conflicts: Vec<SyncConflict>,
    pub updated_baseline: BaselineState,
    pub known_devices: Vec<KnownDevice>,
    pub summary: SyncSummary,
}

/// Open an existing vault (verifying encryption / passphrase) or initialize a new one.
pub async fn open_or_init_vault(
    store: &dyn RemoteStore,
    passphrase: Option<&str>,
) -> SyncResult<(VaultHeader, VaultCodec)> {
    store.probe().await?;
    if let Some(raw) = store.get(VAULT_HEADER_KEY).await? {
        let header: VaultHeader = serde_json::from_slice(&raw)?;
        if header.format_version != VAULT_FORMAT_VERSION {
            return Err(SyncError::UnsupportedVersion(header.format_version));
        }
        if header.encrypted {
            let pass = passphrase.filter(|p| !p.is_empty()).ok_or(SyncError::EncryptionRequired)?;
            let salt = header
                .kdf_salt
                .as_deref()
                .ok_or_else(|| SyncError::Crypto("missing salt in vault.json".into()))?;
            let verifier = header
                .verifier
                .as_deref()
                .ok_or_else(|| SyncError::Crypto("missing verifier in vault.json".into()))?;
            let codec = VaultCodec::from_passphrase(pass, salt)?;
            codec.verify_token(verifier)?;
            return Ok((header, codec));
        }
        return Ok((header, VaultCodec::plain()));
    }

    let (header, codec) = match passphrase.filter(|p| !p.is_empty()) {
        Some(pass) => {
            let salt = generate_salt_b64()?;
            let codec = VaultCodec::from_passphrase(pass, &salt)?;
            let verifier = codec.create_verifier_b64()?;
            let header = VaultHeader {
                format_version: VAULT_FORMAT_VERSION,
                vault_id: Uuid::new_v4().to_string(),
                encrypted: true,
                kdf_salt: Some(salt),
                verifier: Some(verifier),
            };
            (header, codec)
        }
        None => (
            VaultHeader {
                format_version: VAULT_FORMAT_VERSION,
                vault_id: Uuid::new_v4().to_string(),
                encrypted: false,
                kdf_salt: None,
                verifier: None,
            },
            VaultCodec::plain(),
        ),
    };
    let encoded = serde_json::to_vec_pretty(&header)?;
    store.put(VAULT_HEADER_KEY, &encoded).await?;
    Ok((header, codec))
}

/// Run a complete 3-way synchronization cycle against `store`.
pub async fn run_sync(
    store: &dyn RemoteStore,
    config: &DeviceSyncConfig,
    passphrase: Option<&str>,
    baseline: &BaselineState,
    local: &LocalSnapshot,
) -> SyncResult<SyncPlan> {
    let (header, codec) = open_or_init_vault(store, passphrase).await?;

    // Reset baseline if the user connected to a brand-new vault.
    let is_first_join = baseline.vault_id.as_deref() != Some(header.vault_id.as_str());
    let mut next_baseline = if !is_first_join {
        baseline.clone()
    } else {
        BaselineState { vault_id: Some(header.vault_id.clone()), ..BaselineState::default() }
    };

    // Load all other devices' manifests.
    let manifest_keys = store.list_prefix("devices").await?;
    let mut remote_manifests = Vec::new();
    let mut known_devices = Vec::new();
    let my_key = device_manifest_key(&config.device_id);
    for key in manifest_keys {
        if !key.ends_with(".json") {
            continue;
        }
        let Some(raw) = store.get(&key).await? else { continue };
        let plain = codec.decode(&raw)?;
        let manifest: DeviceManifest = serde_json::from_slice(&plain)?;
        if key != my_key && manifest.device_id != config.device_id {
            known_devices.push(KnownDevice {
                id: manifest.device_id.clone(),
                name: manifest.device_name.clone(),
                last_seen_at: manifest.updated_at,
            });
            remote_manifests.push(manifest);
        }
    }
    known_devices.sort_by_key(|a| std::cmp::Reverse(a.last_seen_at));

    // For each logical key, pick the newest remote entry across all other devices.
    let mut newest_remote: BTreeMap<String, (String, ManifestEntry)> = BTreeMap::new();
    for manifest in &remote_manifests {
        for (key, entry) in &manifest.entries {
            let replace = newest_remote
                .get(key)
                .is_none_or(|(_, existing)| entry.modified_at > existing.modified_at);
            if replace {
                newest_remote.insert(key.clone(), (manifest.device_name.clone(), entry.clone()));
            }
        }
    }

    let mut all_keys: BTreeSet<String> = BTreeSet::new();
    all_keys.extend(local.keys().cloned());
    all_keys.extend(newest_remote.keys().cloned());
    all_keys.extend(next_baseline.synced_hashes.keys().cloned());

    let mut to_write: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut to_delete: Vec<String> = Vec::new();
    let mut conflicts: Vec<SyncConflict> = Vec::new();
    let mut my_entries: BTreeMap<String, ManifestEntry> = BTreeMap::new();
    let mut summary = SyncSummary::default();
    let now = unix_now();

    for key in all_keys {
        let base_hash: Option<&str> =
            next_baseline.synced_hashes.get(&key).and_then(|opt| opt.as_deref());
        let local_item = local.get(&key);
        let local_hash = local_item.map(|item| hash_bytes(&item.bytes, HashAlgorithm::Sha256));
        let remote = newest_remote.get(&key);
        let remote_hash: Option<&str> =
            remote.and_then(|(_, e)| (!e.deleted).then_some(e.sha256.as_str()));

        // Case 1: Identical state on both sides (either both same hash or both absent/deleted).
        if local_hash.as_deref() == remote_hash {
            if let (Some(item), Some(hash)) = (local_item, local_hash) {
                let modified_at =
                    remote.map_or(item.modified_at, |(_, e)| e.modified_at.max(item.modified_at));
                ensure_blob_uploaded(store, &codec, &hash, &item.bytes).await?;
                my_entries.insert(
                    key.clone(),
                    ManifestEntry {
                        sha256: hash.clone(),
                        size: item.bytes.len() as u64,
                        modified_at,
                        deleted: false,
                    },
                );
                record_baseline(&mut next_baseline, &key, Some(hash), Some(&item.bytes));
            } else {
                if let Some((_, e)) = remote
                    && e.deleted
                {
                    my_entries.insert(key.clone(), e.clone());
                }
                record_baseline(&mut next_baseline, &key, None, None);
            }
            continue;
        }

        let local_changed = local_hash.as_deref() != base_hash;
        let remote_changed = remote_hash != base_hash;

        // Case 2: Only local changed (or brand-new local file) -> upload.
        if local_changed && !remote_changed {
            if let (Some(item), Some(hash)) = (local_item, local_hash) {
                if ensure_blob_uploaded(store, &codec, &hash, &item.bytes).await? {
                    summary.uploaded += 1;
                }
                my_entries.insert(
                    key.clone(),
                    ManifestEntry {
                        sha256: hash.clone(),
                        size: item.bytes.len() as u64,
                        modified_at: item.modified_at.max(now),
                        deleted: false,
                    },
                );
                record_baseline(&mut next_baseline, &key, Some(hash), Some(&item.bytes));
            } else {
                // Locally deleted.
                my_entries.insert(
                    key.clone(),
                    ManifestEntry {
                        sha256: String::new(),
                        size: 0,
                        modified_at: now,
                        deleted: true,
                    },
                );
                record_baseline(&mut next_baseline, &key, None, None);
                summary.uploaded += 1;
            }
            continue;
        }

        // Case 3: Only remote changed (or brand-new remote file) -> download or delete locally.
        if !local_changed && remote_changed {
            if let Some((_, entry)) = remote
                && !entry.deleted
            {
                if let Some(bytes) = fetch_blob(store, &codec, &entry.sha256).await? {
                    to_write.insert(key.clone(), bytes.clone());
                    my_entries.insert(key.clone(), entry.clone());
                    record_baseline(
                        &mut next_baseline,
                        &key,
                        Some(entry.sha256.clone()),
                        Some(&bytes),
                    );
                    summary.downloaded += 1;
                }
            } else {
                to_delete.push(key.clone());
                if let Some((_, entry)) = remote {
                    my_entries.insert(key.clone(), entry.clone());
                }
                record_baseline(&mut next_baseline, &key, None, None);
                summary.deleted_local += 1;
            }
            continue;
        }

        // Case 4: Both local and remote changed differently -> try smart structured merge first!
        if let (Some(item), Some(l_hash), Some((remote_device, r_entry))) =
            (local_item, local_hash.as_ref(), remote)
            && !r_entry.deleted
            && let Some(remote_bytes) = fetch_blob(store, &codec, &r_entry.sha256).await?
        {
            // On a brand-new device joining an existing vault for the first time, adopt the
            // vault's launcher/profile defaults cleanly (local defaults are still auto-backed up!).
            if is_first_join
                && base_hash.is_none()
                && matches!(
                    key.as_str(),
                    "launcher/portable_config.json" | "profiles/profiles.toml"
                )
            {
                to_write.insert(key.clone(), remote_bytes.clone());
                my_entries.insert(key.clone(), r_entry.clone());
                record_baseline(
                    &mut next_baseline,
                    &key,
                    Some(r_entry.sha256.clone()),
                    Some(&remote_bytes),
                );
                summary.downloaded += 1;
                continue;
            }
            let base_bytes = next_baseline.text_bases.get(&key).map(String::as_bytes);
            if let Some(merged) = try_auto_merge(&key, base_bytes, &item.bytes, &remote_bytes) {
                let merged_hash = hash_bytes(&merged, HashAlgorithm::Sha256);
                ensure_blob_uploaded(store, &codec, &merged_hash, &merged).await?;
                if merged_hash != *l_hash {
                    to_write.insert(key.clone(), merged.clone());
                }
                my_entries.insert(
                    key.clone(),
                    ManifestEntry {
                        sha256: merged_hash.clone(),
                        size: merged.len() as u64,
                        modified_at: now.max(r_entry.modified_at).max(item.modified_at),
                        deleted: false,
                    },
                );
                record_baseline(&mut next_baseline, &key, Some(merged_hash), Some(&merged));
                summary.merged += 1;
                continue;
            }

            // Genuine conflict: leave local untouched and report calmly for user resolution.
            ensure_blob_uploaded(store, &codec, l_hash, &item.bytes).await?;
            my_entries.insert(
                key.clone(),
                ManifestEntry {
                    sha256: l_hash.clone(),
                    size: item.bytes.len() as u64,
                    modified_at: item.modified_at,
                    deleted: false,
                },
            );
            conflicts.push(SyncConflict {
                key: key.clone(),
                local_device: config.device_name.clone(),
                local_time: item.modified_at,
                local_size: item.bytes.len() as u64,
                remote_device: remote_device.clone(),
                remote_time: r_entry.modified_at,
                remote_size: r_entry.size,
                remote_sha256: r_entry.sha256.clone(),
                local_preview: text_preview(&item.bytes),
                remote_preview: text_preview(&remote_bytes),
            });
            summary.conflicts += 1;
            continue;
        }

        // Fallback for delete-vs-edit conflicts: keep whichever non-deleted side exists (no loss!).
        if let (Some(item), Some(l_hash)) = (local_item, local_hash) {
            ensure_blob_uploaded(store, &codec, &l_hash, &item.bytes).await?;
            my_entries.insert(
                key.clone(),
                ManifestEntry {
                    sha256: l_hash.clone(),
                    size: item.bytes.len() as u64,
                    modified_at: now,
                    deleted: false,
                },
            );
            record_baseline(&mut next_baseline, &key, Some(l_hash), Some(&item.bytes));
            summary.uploaded += 1;
        } else if let Some((_, r_entry)) = remote
            && !r_entry.deleted
            && let Some(bytes) = fetch_blob(store, &codec, &r_entry.sha256).await?
        {
            to_write.insert(key.clone(), bytes.clone());
            my_entries.insert(key.clone(), r_entry.clone());
            record_baseline(&mut next_baseline, &key, Some(r_entry.sha256.clone()), Some(&bytes));
            summary.downloaded += 1;
        }
    }

    // Publish this device's manifest atomically to its own exclusive file.
    let manifest = DeviceManifest {
        device_id: config.device_id.clone(),
        device_name: config.device_name.clone(),
        updated_at: now,
        entries: my_entries,
    };
    let manifest_json = serde_json::to_vec_pretty(&manifest)?;
    let encoded_manifest = codec.encode(&manifest_json)?;
    store.put(&my_key, &encoded_manifest).await?;

    Ok(SyncPlan {
        vault_id: header.vault_id,
        encrypted: header.encrypted,
        to_write,
        to_delete,
        conflicts,
        updated_baseline: next_baseline,
        known_devices,
        summary,
    })
}

/// Resolve one conflict by either keeping the local bytes (publishing them with a newer timestamp)
/// or adopting the remote blob bytes.
pub async fn resolve_conflict(
    store: &dyn RemoteStore,
    config: &DeviceSyncConfig,
    passphrase: Option<&str>,
    baseline: &mut BaselineState,
    conflict: &SyncConflict,
    choice: ConflictChoice,
    local_bytes: Option<&[u8]>,
) -> SyncResult<Option<Vec<u8>>> {
    let (_, codec) = open_or_init_vault(store, passphrase).await?;
    let now = unix_now().max(conflict.remote_time + 1).max(conflict.local_time + 1);
    let my_key = device_manifest_key(&config.device_id);
    let mut manifest = match store.get(&my_key).await? {
        Some(raw) => serde_json::from_slice::<DeviceManifest>(&codec.decode(&raw)?)?,
        None => DeviceManifest {
            device_id: config.device_id.clone(),
            device_name: config.device_name.clone(),
            updated_at: now,
            entries: BTreeMap::new(),
        },
    };

    let (winning_bytes, write_locally) = match choice {
        ConflictChoice::KeepLocal => {
            let bytes = local_bytes
                .ok_or_else(|| SyncError::Backend("local file no longer exists".into()))?
                .to_vec();
            (bytes, None)
        }
        ConflictChoice::KeepRemote => {
            let bytes = fetch_blob(store, &codec, &conflict.remote_sha256)
                .await?
                .ok_or_else(|| SyncError::Backend("remote blob is missing".into()))?;
            (bytes.clone(), Some(bytes))
        }
    };

    let hash = hash_bytes(&winning_bytes, HashAlgorithm::Sha256);
    ensure_blob_uploaded(store, &codec, &hash, &winning_bytes).await?;
    manifest.updated_at = now;
    manifest.entries.insert(
        conflict.key.clone(),
        ManifestEntry {
            sha256: hash.clone(),
            size: winning_bytes.len() as u64,
            modified_at: now,
            deleted: false,
        },
    );
    let encoded = codec.encode(&serde_json::to_vec_pretty(&manifest)?)?;
    store.put(&my_key, &encoded).await?;
    record_baseline(baseline, &conflict.key, Some(hash), Some(&winning_bytes));
    Ok(write_locally)
}

fn try_auto_merge(key: &str, base: Option<&[u8]>, local: &[u8], remote: &[u8]) -> Option<Vec<u8>> {
    if key == "launcher/playtime.json" {
        return merge_playtime_bytes(local, remote);
    }
    if key == "launcher/stores.json" {
        return merge_stores_bytes(local, remote);
    }
    if key == "launcher/portable_config.json" || key.ends_with("/recipe.json") {
        return merge_json_3way(base, local, remote);
    }
    if key.ends_with("/options.txt") {
        return merge_options_3way(base, local, remote);
    }
    if key.ends_with("/servers.dat") {
        return merge_servers_bytes(local, remote);
    }
    None
}

fn record_baseline(
    baseline: &mut BaselineState,
    key: &str,
    hash: Option<String>,
    bytes: Option<&[u8]>,
) {
    baseline.synced_hashes.insert(key.to_string(), hash);
    let keep_text_base = key == "launcher/portable_config.json"
        || key.ends_with("/recipe.json")
        || key.ends_with("/options.txt");
    if keep_text_base
        && let Some(raw) = bytes
        && raw.len() <= MAX_TEXT_BASE_BYTES
        && let Ok(text) = std::str::from_utf8(raw)
    {
        baseline.text_bases.insert(key.to_string(), text.to_string());
    } else if bytes.is_none() {
        baseline.text_bases.remove(key);
    }
}

async fn ensure_blob_uploaded(
    store: &dyn RemoteStore,
    codec: &VaultCodec,
    sha256: &str,
    plaintext: &[u8],
) -> SyncResult<bool> {
    let key = blob_key(sha256);
    if store.get(&key).await?.is_some() {
        return Ok(false);
    }
    let encoded = codec.encode(plaintext)?;
    store.put(&key, &encoded).await?;
    Ok(true)
}

async fn fetch_blob(
    store: &dyn RemoteStore,
    codec: &VaultCodec,
    sha256: &str,
) -> SyncResult<Option<Vec<u8>>> {
    let Some(raw) = store.get(&blob_key(sha256)).await? else {
        return Ok(None);
    };
    let plain = codec.decode(&raw)?;
    if hash_bytes(&plain, HashAlgorithm::Sha256) != sha256 {
        return Err(SyncError::Crypto(format!("blob {sha256} checksum mismatch")));
    }
    Ok(Some(plain))
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::store::FolderStore;

    fn device(id: &str, name: &str) -> DeviceSyncConfig {
        DeviceSyncConfig {
            enabled: true,
            device_id: id.into(),
            device_name: name.into(),
            encrypted: true,
            ..DeviceSyncConfig::default()
        }
    }

    fn item(bytes: &[u8], modified_at: i64) -> LocalItem {
        LocalItem { bytes: bytes.to_vec(), modified_at }
    }

    #[tokio::test]
    async fn two_devices_sync_encrypted_auto_merge_and_resolve_conflicts() {
        let tmp = TempDir::new().unwrap();
        let store = FolderStore::new(tmp.path().join("vault"));
        let pass = Some("voxel-aqua-bridge-comet-pine");

        let pc = device("pc-1", "Desktop PC");
        let laptop = device("laptop-2", "Laptop");
        let mut pc_base = BaselineState::default();
        let mut laptop_base = BaselineState::default();

        // 1. PC uploads initial portable config + custom schematic.
        let mut pc_files = LocalSnapshot::new();
        pc_files.insert(
            "launcher/portable_config.json".into(),
            item(br#"{"theme":"aqua","locale":"en"}"#, 100),
        );
        pc_files.insert(
            "instances/main/custom/schematics/house.litematic".into(),
            item(b"v1-blocks", 100),
        );
        let plan = run_sync(&store, &pc, pass, &pc_base, &pc_files).await.unwrap();
        assert_eq!(plan.summary.uploaded, 2);
        assert!(plan.encrypted);
        pc_base = plan.updated_baseline;

        // Wrong passphrase on laptop fails fast.
        assert!(matches!(
            run_sync(&store, &laptop, Some("wrong"), &laptop_base, &LocalSnapshot::new()).await,
            Err(SyncError::WrongPassphrase)
        ));

        // 2. Laptop joins vault and downloads both files cleanly.
        let mut laptop_files = LocalSnapshot::new();
        let plan = run_sync(&store, &laptop, pass, &laptop_base, &laptop_files).await.unwrap();
        assert_eq!(plan.summary.downloaded, 2);
        assert_eq!(plan.known_devices.len(), 1);
        assert_eq!(plan.known_devices[0].name, "Desktop PC");
        for (k, bytes) in plan.to_write {
            laptop_files.insert(k, item(&bytes, 100));
        }
        laptop_base = plan.updated_baseline;

        // 3. Both devices edit different fields of portable_config.json AND both edit house.litematic!
        pc_files.insert(
            "launcher/portable_config.json".into(),
            item(br#"{"theme":"obsidian","locale":"en"}"#, 200),
        );
        pc_files.insert(
            "instances/main/custom/schematics/house.litematic".into(),
            item(b"pc-edit", 200),
        );
        let _ = run_sync(&store, &pc, pass, &pc_base, &pc_files).await.unwrap();

        laptop_files.insert(
            "launcher/portable_config.json".into(),
            item(br#"{"theme":"aqua","locale":"de"}"#, 210),
        );
        laptop_files.insert(
            "instances/main/custom/schematics/house.litematic".into(),
            item(b"laptop-edit", 210),
        );
        let plan = run_sync(&store, &laptop, pass, &laptop_base, &laptop_files).await.unwrap();
        // portable_config.json auto-merged cleanly; house.litematic reported as conflict!
        assert_eq!(plan.summary.merged, 1);
        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.conflicts[0].remote_device, "Desktop PC");
        let merged_cfg: serde_json::Value =
            serde_json::from_slice(&plan.to_write["launcher/portable_config.json"]).unwrap();
        assert_eq!(merged_cfg["theme"], "obsidian");
        assert_eq!(merged_cfg["locale"], "de");

        // Resolve conflict by choosing remote (Desktop PC).
        laptop_base = plan.updated_baseline;
        let resolved = resolve_conflict(
            &store,
            &laptop,
            pass,
            &mut laptop_base,
            &plan.conflicts[0],
            ConflictChoice::KeepRemote,
            None,
        )
        .await
        .unwrap()
        .expect("remote bytes");
        assert_eq!(resolved, b"pc-edit");
    }
}
