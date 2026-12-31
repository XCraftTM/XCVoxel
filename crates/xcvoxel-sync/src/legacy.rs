//! Vaults of XCVoxel 0.1.1 (format 1). Their manifests become those of devices that only know
//! what they last had, and the old files stay where they are.

use std::collections::BTreeMap;

use serde::Deserialize;
use tracing::warn;

use crate::error::SyncResult;
use crate::local::{FileRef, WorldFiles, is_synced_path, world_hash};
use crate::store::RemoteStore;
use crate::vault::{DeviceManifest, ManifestEntry, Vault, Version};

pub const FORMAT_VERSION: u32 = 1;
pub const DEVICES: &str = "devices";
/// Before the ids of the devices.
pub const ID_PREFIX: &str = "v1-";

pub fn blob_key(sha256: &str) -> String {
    format!("blobs/{}/{sha256}.bin", sha256.get(..2).unwrap_or("00"))
}

#[derive(Deserialize)]
struct OldEntry {
    sha256: String,
    size: u64,
    modified_at: i64,
    #[serde(default)]
    deleted: bool,
}

#[derive(Deserialize)]
struct OldManifest {
    device_id: String,
    device_name: String,
    updated_at: i64,
    entries: BTreeMap<String, OldEntry>,
}

/// Can be repeated if it was interrupted.
pub async fn take_over(vault: &Vault, store: &dyn RemoteStore) -> SyncResult<()> {
    for key in store.list_prefix(DEVICES).await? {
        if !key.ends_with(".json") {
            continue;
        }
        let Some(raw) = store.get(&key).await? else { continue };
        let read = vault.codec.decode_unbound(&raw).and_then(|raw| {
            let manifest: OldManifest = serde_json::from_slice(&raw)?;
            Ok(manifest)
        });
        match read {
            Ok(old) => {
                let (manifest, worlds) = convert(old);
                for files in worlds {
                    vault.put_blob(&world_hash(&files), serde_json::to_vec(&files)?).await?;
                }
                vault.put_manifest(&manifest).await?;
            }
            // Its files are still on that device.
            Err(err) => warn!(%err, key, "a device of the old vault cannot be taken over"),
        }
    }
    Ok(())
}

fn convert(old: OldManifest) -> (DeviceManifest, Vec<WorldFiles>) {
    // Nobody knows who knew of whom. As before, the newest of the old versions counts.
    let version = |modified_at: i64| Version([("v1".to_string(), modified_at)].into());
    let mut entries = BTreeMap::new();
    let mut worlds: BTreeMap<String, (WorldFiles, i64)> = BTreeMap::new();
    for (key, entry) in old.entries {
        // Many of the deletions never happened.
        if entry.deleted {
            continue;
        }
        let file = FileRef { sha256: entry.sha256, size: entry.size, chunks: Vec::new() };
        if let Some((slug, path)) =
            key.strip_prefix("instances/").and_then(|rest| rest.split_once("/custom/saves/"))
            && let Some((world, rel)) = path.split_once('/')
        {
            if is_synced_path(rel) {
                let world = worlds.entry(format!("instances/{slug}/worlds/{world}")).or_default();
                world.0.insert(rel.to_string(), file);
                world.1 = world.1.max(entry.modified_at);
            }
            continue;
        }
        let (modified_at, version) = (entry.modified_at, version(entry.modified_at));
        entries.insert(key, ManifestEntry { file, modified_at, deleted: false, version });
    }
    worlds.retain(|_, (files, _)| files.contains_key("level.dat"));
    for (key, (files, modified_at)) in &worlds {
        let size = files.values().map(|file| file.size).sum();
        let file = FileRef { sha256: world_hash(files), size, chunks: Vec::new() };
        let entry = ManifestEntry {
            file,
            modified_at: *modified_at,
            deleted: false,
            version: version(*modified_at),
        };
        entries.insert(key.clone(), entry);
    }
    let manifest = DeviceManifest {
        device_id: format!("{ID_PREFIX}{}", old.device_id),
        device_name: old.device_name,
        updated_at: old.updated_at,
        entries,
        wanted: Default::default(),
    };
    (manifest, worlds.into_values().map(|(files, _)| files).collect())
}
