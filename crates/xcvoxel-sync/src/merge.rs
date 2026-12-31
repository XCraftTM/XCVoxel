//! Structured merges that avoid conflicts for settings, options, servers, and playtime.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use xcvoxel_instance::ServerList;

/// Lines of the command history Minecraft keeps.
const MAX_COMMANDS: usize = 50;

/// How two versions of an entry come together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Merge {
    Json,
    Records(&'static str),
    Options,
    Servers,
    Playtime,
    Commands,
    ServerTombstones,
}

fn merge_for(key: &str) -> Option<Merge> {
    let name = key.rsplit('/').next().unwrap_or(key);
    Some(match key {
        "launcher/portable_config.json" => Merge::Json,
        "launcher/stores.json" => Merge::Records("id"),
        "launcher/skins/library.json" => Merge::Records("file"),
        "launcher/playtime.json" => Merge::Playtime,
        _ if key.starts_with("instances/") && name == "recipe.json" => Merge::Json,
        _ => match name {
            "options.txt" => Merge::Options,
            "servers.dat" => Merge::Servers,
            "command_history.txt" => Merge::Commands,
            "servers_tombstones.json" => Merge::ServerTombstones,
            _ => return None,
        },
    })
}

/// Whether two versions of this entry can always be merged, even if nobody knows what they were
/// before.
pub fn only_grows(key: &str) -> bool {
    use Merge::{Commands, Playtime, ServerTombstones, Servers};
    matches!(merge_for(key), Some(Servers | Playtime | Commands | ServerTombstones))
}

/// Merge two versions of an entry. `base` is the version both came from, if it is known. Returns
/// `None` if both changed the same thing, or if such an entry cannot be merged at all.
pub fn merge(key: &str, base: Option<&[u8]>, local: &[u8], remote: &[u8]) -> Option<Vec<u8>> {
    match merge_for(key)? {
        Merge::Json => merge_json_3way(base, local, remote),
        Merge::Records(id) => merge_records(id, base, local, remote),
        Merge::Options => merge_options_3way(base, local, remote),
        Merge::Servers => merge_servers(base, local, remote),
        Merge::Playtime => merge_playtime(local, remote),
        Merge::Commands => {
            let lines = |raw: &[u8]| -> Option<Vec<String>> {
                Some(std::str::from_utf8(raw).ok()?.lines().map(str::to_string).collect())
            };
            // The newest are at the end, and one that was used again is not old.
            let (mut merged, local) = (lines(remote)?, lines(local)?);
            merged.retain(|line| !local.contains(line));
            merged.extend(local);
            merged.drain(..merged.len().saturating_sub(MAX_COMMANDS));
            Some(merged.iter().map(|line| format!("{line}\n")).collect::<String>().into_bytes())
        }
        Merge::ServerTombstones => {
            let list = |raw: &[u8]| serde_json::from_slice::<BTreeSet<String>>(raw).ok();
            let (local, remote) = (list(local)?, list(remote)?);
            // A server that was added again is no longer in the list of one side.
            let base = base.and_then(list).unwrap_or_default();
            let is_wanted = |address: &&String| {
                (local.contains(*address) && remote.contains(*address)) || !base.contains(*address)
            };
            let merged: Vec<&String> = local.union(&remote).filter(is_wanted).collect();
            serde_json::to_vec_pretty(&merged).ok()
        }
    }
}

/// Perform a recursive JSON object 3-way merge. Returns `None` if an identical leaf key was
/// modified to two different values on both devices (true conflict).
fn merge_json_3way(base: Option<&[u8]>, local: &[u8], remote: &[u8]) -> Option<Vec<u8>> {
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
fn merge_options_3way(base: Option<&[u8]>, local: &[u8], remote: &[u8]) -> Option<Vec<u8>> {
    let parse = |raw: &[u8]| -> Option<BTreeMap<String, String>> {
        let text = std::str::from_utf8(raw).ok()?;
        let options = text.lines().filter_map(|line| line.split_once(':'));
        Some(options.map(|(k, v)| (k.to_string(), v.to_string())).collect())
    };
    let l_map = parse(local)?;
    let r_map = parse(remote)?;
    let b_map = base.and_then(parse).unwrap_or_default();

    let keys: BTreeSet<&String> = l_map.keys().chain(r_map.keys()).chain(b_map.keys()).collect();
    let mut out = String::new();
    for key in keys {
        let (b, l, r) = (b_map.get(key), l_map.get(key), r_map.get(key));
        let chosen = if key == "version" {
            // Minecraft converts older options by it, so the newest one that wrote them counts.
            [l, r].into_iter().flatten().max_by_key(|value| value.parse::<u32>().unwrap_or(0))
        } else if l == r || r == b {
            l
        } else if l == b {
            r
        } else {
            return None;
        };
        if let Some(value) = chosen {
            out.push_str(&format!("{key}:{value}\n"));
        }
    }
    Some(out.into_bytes())
}

/// A game that was played, on whichever device (`launcher/playtime.json`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SyncedPlaySession {
    pub instance_slug: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub exit_code: Option<i32>,
}

/// Sessions are only ever added.
fn merge_playtime(local: &[u8], remote: &[u8]) -> Option<Vec<u8>> {
    let mut a: Vec<SyncedPlaySession> = serde_json::from_slice(local).ok()?;
    let b: Vec<SyncedPlaySession> = serde_json::from_slice(remote).ok()?;
    let set: BTreeSet<SyncedPlaySession> = a.drain(..).chain(b).collect();
    let merged: Vec<SyncedPlaySession> = set.into_iter().collect();
    serde_json::to_vec_pretty(&merged).ok()
}

/// Merge two JSON arrays whose entries are known by a field, such as stores by their `"id"`.
fn merge_records(id: &str, base: Option<&[u8]>, local: &[u8], remote: &[u8]) -> Option<Vec<u8>> {
    let parse = |raw: &[u8]| -> Option<Vec<(String, Value)>> {
        let mut records = Vec::new();
        for mut record in serde_json::from_slice::<Vec<Value>>(raw).ok()? {
            // When a store was added differs between devices and means nothing. XCVoxel 0.1.1
            // still wrote it down.
            record.as_object_mut()?.remove("created_at");
            records.push((record.get(id)?.as_str()?.to_string(), record));
        }
        Some(records)
    };
    let (local, remote) = (parse(local)?, parse(remote)?);
    let as_object = |records: &[(String, Value)]| Value::Object(records.iter().cloned().collect());
    let base = base.and_then(parse).map(|records| as_object(&records));
    let merged = merge_value(base.as_ref(), &as_object(&local), &as_object(&remote))?;
    let mut merged: Map<String, Value> = merged.as_object()?.clone();
    // In the order of this device, then what is new.
    let order = local.iter().chain(&remote).filter_map(|(id, _)| merged.remove(id));
    serde_json::to_vec_pretty(&order.collect::<Vec<_>>()).ok()
}

/// Merge the entries of two `servers.dat` by their address.
fn merge_servers(base: Option<&[u8]>, local: &[u8], remote: &[u8]) -> Option<Vec<u8>> {
    let folder = tempfile::tempdir().ok()?;
    let load = |name: &str, raw: &[u8]| {
        let dir = folder.path().join(name);
        fs::create_dir_all(&dir).ok()?;
        fs::write(dir.join("servers.dat"), raw).ok()?;
        ServerList::load(&dir).ok()
    };
    let mut merged = load("local", local)?;
    let remote = load("remote", remote)?;
    let mut deleted =
        base.and_then(|raw| load("base", raw)).map_or(Vec::new(), |list| list.visible_addresses());
    let (here, there) = (merged.visible_addresses(), remote.visible_addresses());
    deleted.retain(|address| !here.contains(address) || !there.contains(address));
    merged.merge_from(&remote, &deleted);
    merged.save().ok()?;
    fs::read(folder.path().join("local/servers.dat")).ok()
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
    use xcvoxel_instance::ServerEntry;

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

    #[test]
    fn stores_settle_and_stay_deleted() {
        let key = "launcher/stores.json";
        let base = br#"[{"id":"a","on":true,"created_at":1},{"id":"b","on":true,"created_at":1}]"#;
        let local = br#"[{"id":"a","on":false}]"#;
        let remote = br#"[{"id":"a","on":true},{"id":"b","on":true},{"id":"c","on":true}]"#;
        let merged = merge(key, Some(base), local, remote).expect("merge");
        let merged: Value = serde_json::from_slice(&merged).expect("json");
        let expected = serde_json::json!([{"id":"a","on":false},{"id":"c","on":true}]);
        assert_eq!(merged, expected, "b was deleted here, a switched off, c is new");
        assert!(merge(key, None, local, remote).is_none(), "nobody knows who switched a off");
    }

    #[test]
    fn servers_deleted_on_one_side_do_not_come_back() {
        let list = |addresses: &[&str]| {
            let folder = tempfile::tempdir().expect("folder");
            let mut list = ServerList::load(folder.path()).expect("empty");
            list.entries =
                addresses.iter().map(|address| ServerEntry::new("S", *address)).collect();
            list.save().expect("save");
            fs::read(folder.path().join("servers.dat")).expect("read")
        };
        let (base, local, remote) = (list(&["a", "b"]), list(&["a", "c"]), list(&["a", "b", "d"]));
        let merged = merge("profiles/default/servers.dat", Some(&base), &local, &remote);
        let folder = tempfile::tempdir().expect("folder");
        fs::write(folder.path().join("servers.dat"), merged.expect("merge")).expect("write");
        let merged = ServerList::load(folder.path()).expect("load");
        assert_eq!(merged.visible_addresses(), ["a", "c", "d"]);
    }

    #[test]
    fn what_only_grows_needs_no_base() {
        let commands = "profiles/default/command_history.txt";
        let merged = merge(commands, None, b"/say a\n/say b\n", b"/say b\n/say c\n");
        assert_eq!(merged.expect("merge"), b"/say c\n/say a\n/say b\n");
        let gone = "profiles/default/servers_tombstones.json";
        let merged = merge(gone, Some(br#"["a","b"]"#), br#"["b"]"#, br#"["a","b","c"]"#);
        let merged: Vec<String> = serde_json::from_slice(&merged.expect("merge")).expect("json");
        assert_eq!(merged, ["b", "c"]);
        assert!(merge("instances/x/config/a.json", None, b"{}", b"{}").is_none());
    }
}
