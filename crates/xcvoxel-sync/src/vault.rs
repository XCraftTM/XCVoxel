//! Vault format, per-device manifests, 3-way baseline state, conflict types, and structured
//! 3-way merge helpers that avoid conflicts for configs, options, servers, and playtime.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use xcvoxel_core::write_file_atomic;
use xcvoxel_instance::ServerList;

use crate::error::{SyncError, SyncResult};

/// Current on-disk vault format version.
pub const VAULT_FORMAT_VERSION: u32 = 1;

/// Top-level vault descriptor stored unencrypted at `vault.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VaultHeader {
    pub format_version: u32,
    pub vault_id: String,
    pub encrypted: bool,
    /// Base64 16-byte Argon2id salt when `encrypted == true`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kdf_salt: Option<String>,
    /// Base64 encrypted verification token so any device detects a wrong passphrase immediately.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verifier: Option<String>,
}

/// One logical synced file entry inside a device's manifest (`devices/<device-id>.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestEntry {
    /// Hex SHA-256 of the plaintext bytes (and address of the immutable blob under `blobs/`).
    pub sha256: String,
    pub size: u64,
    pub modified_at: i64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub deleted: bool,
}

/// Published state of one participating computer (`devices/<device-id>.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceManifest {
    pub device_id: String,
    pub device_name: String,
    pub updated_at: i64,
    pub entries: BTreeMap<String, ManifestEntry>,
}

/// Local 3-way sync baseline persisted in `sync/device_state.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BaselineState {
    pub vault_id: Option<String>,
    /// Logical key -> SHA-256 of the last mutually agreed content (or `None` if deleted).
    pub synced_hashes: BTreeMap<String, Option<String>>,
    /// Small structured base snapshots (e.g. `portable_config.json`, `options.txt`) kept so true
    /// field-level 3-way merge works even offline without downloading old blobs.
    pub text_bases: BTreeMap<String, String>,
}

impl BaselineState {
    pub fn load(path: &Path) -> SyncResult<Self> {
        if !path.is_file() {
            return Ok(Self::default());
        }
        let raw = fs::read(path).map_err(SyncError::io(path))?;
        Ok(serde_json::from_slice(&raw)?)
    }

    pub fn save(&self, path: &Path) -> SyncResult<()> {
        let bytes = serde_json::to_vec_pretty(self)?;
        write_file_atomic(path, &bytes)?;
        Ok(())
    }
}

/// How the user chooses to resolve an unmergeable sync conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictChoice {
    KeepLocal,
    KeepRemote,
}

/// An unmergeable divergence detected between this computer and another device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncConflict {
    pub key: String,
    pub local_device: String,
    pub local_time: i64,
    pub local_size: u64,
    pub remote_device: String,
    pub remote_time: i64,
    pub remote_size: u64,
    pub remote_sha256: String,
    /// Optional short UTF-8 excerpt for human inspection when the file is text.
    pub local_preview: Option<String>,
    pub remote_preview: Option<String>,
}

/// Compact summary returned after a sync cycle finishes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncSummary {
    pub uploaded: usize,
    pub downloaded: usize,
    pub deleted_local: usize,
    pub merged: usize,
    pub conflicts: usize,
}

impl SyncSummary {
    pub fn any_change(&self) -> bool {
        self.uploaded > 0 || self.downloaded > 0 || self.deleted_local > 0 || self.merged > 0
    }
}

/// Compute the immutable blob storage key for a hex SHA-256 digest (`blobs/<2-hex>/<sha256>`).
pub fn blob_key(sha256: &str) -> String {
    let prefix = sha256.get(..2).unwrap_or("00");
    format!("blobs/{prefix}/{sha256}.bin")
}

/// Compute the per-device manifest key (`devices/<device-id>.json`).
pub fn device_manifest_key(device_id: &str) -> String {
    format!("devices/{device_id}.json")
}

/// Perform a recursive JSON object 3-way merge. Returns `None` if an identical leaf key was
/// modified to two different values on both devices (true conflict).
pub fn merge_json_3way(base: Option<&[u8]>, local: &[u8], remote: &[u8]) -> Option<Vec<u8>> {
    let local_val: Value = serde_json::from_slice(local).ok()?;
    let remote_val: Value = serde_json::from_slice(remote).ok()?;
    let base_val = base.and_then(|raw| serde_json::from_slice::<Value>(raw).ok());
    let merged = merge_value(base_val.as_ref(), &local_val, &remote_val)?;
    serde_json::to_vec_pretty(&merged).ok()
}

fn merge_value(base: Option<&Value>, local: &Value, remote: &Value) -> Option<Value> {
    if local == remote {
        return Some(local.clone());
    }
    if let Some(base) = base {
        if local == base {
            return Some(remote.clone());
        }
        if remote == base {
            return Some(local.clone());
        }
    }
    let (Value::Object(l_map), Value::Object(r_map)) = (local, remote) else {
        return None;
    };
    let b_map = base.and_then(Value::as_object);
    let mut keys: BTreeSet<&String> = l_map.keys().chain(r_map.keys()).collect();
    if let Some(b) = b_map {
        keys.extend(b.keys());
    }
    let mut out = Map::new();
    for key in keys {
        let b = b_map.and_then(|m| m.get(key));
        match (l_map.get(key), r_map.get(key)) {
            (Some(l), Some(r)) => {
                out.insert(key.clone(), merge_value(b, l, r)?);
            }
            (Some(l), None) => {
                if b != Some(l) {
                    out.insert(key.clone(), l.clone());
                }
            }
            (None, Some(r)) => {
                if b != Some(r) {
                    out.insert(key.clone(), r.clone());
                }
            }
            (None, None) => {}
        }
    }
    Some(Value::Object(out))
}

/// Key-level 3-way merge for Minecraft `options.txt`. Returns `Some(merged)` whenever different
/// keys were edited on each device, or `None` if the same key changed to conflicting values.
pub fn merge_options_3way(base: Option<&[u8]>, local: &[u8], remote: &[u8]) -> Option<Vec<u8>> {
    let parse = |raw: &[u8]| -> Option<BTreeMap<String, String>> {
        let text = std::str::from_utf8(raw).ok()?;
        let mut map = BTreeMap::new();
        for line in text.lines() {
            if let Some((k, v)) = line.split_once(':') {
                map.insert(k.to_string(), v.to_string());
            }
        }
        Some(map)
    };
    let l_map = parse(local)?;
    let r_map = parse(remote)?;
    let b_map = base.and_then(parse).unwrap_or_default();

    let mut keys: BTreeSet<&String> =
        l_map.keys().chain(r_map.keys()).chain(b_map.keys()).collect();
    let mut merged = BTreeMap::new();
    for key in keys.iter().copied() {
        let b = b_map.get(key);
        let l = l_map.get(key);
        let r = r_map.get(key);
        let chosen = if l == r {
            l.cloned()
        } else if l == b {
            r.cloned()
        } else if r == b {
            l.cloned()
        } else {
            return None;
        };
        if let Some(val) = chosen {
            merged.insert(key.clone(), val);
        }
    }
    let _ = &mut keys;
    let out: String = merged.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    Some(out.into_bytes())
}

/// Additive CRDT union merge for exported playtime sessions (`launcher/playtime.json`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SyncedPlaySession {
    pub instance_slug: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub exit_code: Option<i32>,
}

pub fn merge_playtime_bytes(local: &[u8], remote: &[u8]) -> Option<Vec<u8>> {
    let mut a: Vec<SyncedPlaySession> = serde_json::from_slice(local).ok()?;
    let b: Vec<SyncedPlaySession> = serde_json::from_slice(remote).ok()?;
    let set: BTreeSet<SyncedPlaySession> = a.drain(..).chain(b).collect();
    let merged: Vec<SyncedPlaySession> = set.into_iter().collect();
    serde_json::to_vec_pretty(&merged).ok()
}

/// Merge two JSON arrays of store configurations by their `"id"` field, preferring remote entries
/// on matching IDs while keeping any extra user-added stores from either device.
pub fn merge_stores_bytes(local: &[u8], remote: &[u8]) -> Option<Vec<u8>> {
    let local_arr: Vec<Value> = serde_json::from_slice(local).ok()?;
    let remote_arr: Vec<Value> = serde_json::from_slice(remote).ok()?;
    let mut by_id: BTreeMap<String, Value> = BTreeMap::new();
    for item in local_arr {
        if let Some(id) = item.get("id").and_then(Value::as_str) {
            by_id.insert(id.to_string(), item);
        }
    }
    for item in remote_arr {
        if let Some(id) = item.get("id").and_then(Value::as_str) {
            by_id.insert(id.to_string(), item);
        }
    }
    let merged: Vec<Value> = by_id.into_values().collect();
    serde_json::to_vec_pretty(&merged).ok()
}

/// Address-level NBT merge for `servers.dat` bytes.
pub fn merge_servers_bytes(local: &[u8], remote: &[u8]) -> Option<Vec<u8>> {
    let tmp = tempfile::tempdir().ok()?;
    let dir_l = tmp.path().join("l");
    let dir_r = tmp.path().join("r");
    fs::create_dir_all(&dir_l).ok()?;
    fs::create_dir_all(&dir_r).ok()?;
    fs::write(dir_l.join("servers.dat"), local).ok()?;
    fs::write(dir_r.join("servers.dat"), remote).ok()?;

    let mut list_l = ServerList::load(&dir_l).ok()?;
    let list_r = ServerList::load(&dir_r).ok()?;
    list_l.merge_from(&list_r, &[]);
    list_l.save().ok()?;
    fs::read(dir_l.join("servers.dat")).ok()
}

/// Short human-readable preview for small UTF-8 text files shown in a conflict dialog.
pub fn text_preview(bytes: &[u8]) -> Option<String> {
    if bytes.len() > 64 * 1024 {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    if text.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) {
        return None;
    }
    let lines: Vec<&str> = text.lines().take(12).collect();
    let mut preview = lines.join("\n");
    if text.lines().count() > 12 {
        preview.push_str("\n…");
    }
    Some(preview)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_3way_merges_non_overlapping_changes_and_flags_true_conflicts() {
        let base = br#"{"theme":"aqua","locale":"en","nested":{"a":1,"b":2}}"#;
        let local = br#"{"theme":"obsidian","locale":"en","nested":{"a":10,"b":2}}"#;
        let remote = br#"{"theme":"aqua","locale":"de","nested":{"a":1,"b":20}}"#;

        let merged = merge_json_3way(Some(base), local, remote).expect("clean merge");
        let val: Value = serde_json::from_slice(&merged).unwrap();
        assert_eq!(val["theme"], "obsidian");
        assert_eq!(val["locale"], "de");
        assert_eq!(val["nested"]["a"], 10);
        assert_eq!(val["nested"]["b"], 20);

        let conflict_remote = br#"{"theme":"midnight","locale":"en","nested":{"a":1,"b":2}}"#;
        assert!(merge_json_3way(Some(base), local, conflict_remote).is_none());
    }

    #[test]
    fn options_3way_merges_distinct_keys() {
        let base = b"fov:0.0\nmouseSensitivity:0.5\n";
        let local = b"fov:0.5\nmouseSensitivity:0.5\n";
        let remote = b"fov:0.0\nmouseSensitivity:0.8\n";
        let merged = merge_options_3way(Some(base), local, remote).expect("merged");
        let text = String::from_utf8(merged).unwrap();
        assert!(text.contains("fov:0.5\n") && text.contains("mouseSensitivity:0.8\n"));
    }
}
