//! The multiplayer server list (`servers.dat`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use fastnbt::Value;

use crate::error::InstanceResult;
use crate::nbt;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ServerEntry {
    pub name: String,
    pub address: String,
    /// Base64 PNG that the game saved after the last ping.
    pub icon: Option<String>,
    /// `Some(true)` accepts the server's resource pack, `Some(false)` refuses, `None` asks.
    pub accept_textures: Option<bool>,
    /// Entries the game created for "direct connect". They stay invisible.
    pub hidden: bool,
    /// Fields XCVoxel does not know; written back unchanged.
    extra: HashMap<String, Value>,
}

impl ServerEntry {
    pub fn new(name: impl Into<String>, address: impl Into<String>) -> Self {
        Self { name: name.into(), address: address.into(), ..Self::default() }
    }

    /// The saved icon as PNG.
    pub fn icon_png(&self) -> Option<Vec<u8>> {
        BASE64_STANDARD.decode(self.icon.as_ref()?).ok()
    }

    fn from_nbt(value: Value) -> Option<Self> {
        let Value::Compound(mut map) = value else { return None };
        let mut text = |key: &str| match map.remove(key) {
            Some(Value::String(text)) => Some(text),
            _ => None,
        };
        let (name, address, icon) = (text("name"), text("ip"), text("icon"));
        let flag = |value: Option<Value>| value.and_then(|v| v.as_i64()).map(|v| v != 0);
        Some(Self {
            name: name.unwrap_or_default(),
            address: address?,
            icon,
            accept_textures: flag(map.remove("acceptTextures")),
            hidden: flag(map.remove("hidden")).unwrap_or(false),
            extra: map,
        })
    }

    fn to_nbt(&self) -> Value {
        let mut map = self.extra.clone();
        map.insert("name".to_string(), Value::String(self.name.clone()));
        map.insert("ip".to_string(), Value::String(self.address.clone()));
        map.insert("hidden".to_string(), Value::Byte(self.hidden.into()));
        if let Some(icon) = &self.icon {
            map.insert("icon".to_string(), Value::String(icon.clone()));
        }
        if let Some(accept) = self.accept_textures {
            map.insert("acceptTextures".to_string(), Value::Byte(accept.into()));
        }
        Value::Compound(map)
    }
}

/// The server list of one instance.
#[derive(Debug, Clone, PartialEq)]
pub struct ServerList {
    path: PathBuf,
    pub entries: Vec<ServerEntry>,
}

impl ServerList {
    /// Load the list. A missing file is an empty list; a damaged one is an error, so that saving
    /// never replaces it by accident.
    pub fn load(game_dir: &Path) -> InstanceResult<Self> {
        let path = game_dir.join("servers.dat");
        let entries = if path.is_file() {
            match nbt::read_file(&path)? {
                Value::Compound(mut map) => match map.remove("servers") {
                    Some(Value::List(list)) => {
                        list.into_iter().filter_map(ServerEntry::from_nbt).collect()
                    }
                    _ => Vec::new(),
                },
                _ => Vec::new(),
            }
        } else {
            Vec::new()
        };
        Ok(Self { path, entries })
    }

    pub fn save(&self) -> InstanceResult<()> {
        let list = self.entries.iter().map(ServerEntry::to_nbt).collect();
        let root = Value::Compound(HashMap::from([("servers".to_string(), Value::List(list))]));
        nbt::write_file(&self.path, &root, false)
    }

    /// Indexes of the entries the game shows.
    pub fn visible(&self) -> impl Iterator<Item = (usize, &ServerEntry)> {
        self.entries.iter().enumerate().filter(|(_, entry)| !entry.hidden)
    }

    /// Move an entry so that it ends up at position `to`.
    pub fn move_entry(&mut self, from: usize, to: usize) {
        if from < self.entries.len() {
            let entry = self.entries.remove(from);
            self.entries.insert(to.min(self.entries.len()), entry);
        }
    }

    /// Normalized lowercase addresses of all visible server entries.
    pub fn visible_addresses(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .entries
            .iter()
            .filter(|entry| !entry.hidden)
            .map(|entry| entry.address.trim().to_ascii_lowercase())
            .filter(|addr| !addr.is_empty())
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// Merge entries from `incoming` by server address while removing any address listed in
    /// `tombstones`. Hidden direct-connect entries on `self` are left untouched.
    ///
    /// Returns `true` if `self.entries` changed.
    pub fn merge_from(&mut self, incoming: &ServerList, tombstones: &[String]) -> bool {
        let is_deleted = |address: &str| {
            let key = address.trim().to_ascii_lowercase();
            tombstones.iter().any(|t| t.eq_ignore_ascii_case(&key))
        };
        let before = self.entries.clone();
        self.entries.retain(|entry| entry.hidden || !is_deleted(&entry.address));

        for entry in &incoming.entries {
            if entry.hidden || is_deleted(&entry.address) {
                continue;
            }
            let key = entry.address.trim().to_ascii_lowercase();
            if key.is_empty() {
                continue;
            }
            if let Some(existing) = self
                .entries
                .iter_mut()
                .find(|e| !e.hidden && e.address.trim().eq_ignore_ascii_case(&key))
            {
                existing.name = entry.name.clone();
                if entry.icon.is_some() {
                    existing.icon = entry.icon.clone();
                }
                existing.accept_textures = entry.accept_textures;
            } else {
                self.entries.push(entry.clone());
            }
        }
        self.entries != before
    }
}

#[cfg(test)]
mod tests {
    use fastnbt::nbt;
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn edits_keep_unknown_fields_and_hidden_entries() {
        let tmp = TempDir::new().expect("temp dir");
        nbt::write_file(
            &tmp.path().join("servers.dat"),
            &nbt!({"servers": [
                {"name": "One", "ip": "one.example.org", "future": 7},
                {"name": "Direct", "ip": "x", "hidden": 1i8},
            ]}),
            false,
        )
        .expect("write");
        let mut list = ServerList::load(tmp.path()).expect("load");
        assert_eq!(list.visible().count(), 1);
        list.entries[0].name = "First".into();
        list.entries.push(ServerEntry::new("Two", "two.example.org:25566"));
        list.move_entry(2, 0);
        list.save().expect("save");

        let again = ServerList::load(tmp.path()).expect("reload");
        assert_eq!(again, list);
        assert_eq!(again.entries[0].name, "Two");
        assert_eq!(again.entries[1].extra.get("future"), Some(&Value::Int(7)));
        assert!(again.entries[2].hidden);
    }

    #[test]
    fn damaged_lists_are_not_treated_as_empty() {
        let tmp = TempDir::new().expect("temp dir");
        std::fs::write(tmp.path().join("servers.dat"), b"\x0a\x00").expect("write");
        assert!(ServerList::load(tmp.path()).is_err());
        assert!(ServerList::load(&tmp.path().join("new")).expect("empty").entries.is_empty());
    }
}
