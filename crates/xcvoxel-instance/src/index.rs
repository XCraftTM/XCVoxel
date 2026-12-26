//! Remembers where installed files came from (`.index/<folder>/<file>.xcv.toml`).
//!
//! The files follow the packwiz format, so other tools can read them. XCVoxel's own fields live
//! in the `[xcvoxel]` table.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use xcvoxel_core::{CoreError, safe_join, write_file_atomic};
use xcvoxel_net::FileHashes;

use crate::content::ContentKind;
use crate::error::{InstanceError, InstanceResult};

const INDEX_DIR: &str = ".index";
/// Below the index: versions that updates replaced, each next to its own entry.
const PREVIOUS_DIR: &str = "previous";
const SUFFIX: &str = ".xcv.toml";

/// One installed file and the store version it belongs to.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackedFile {
    pub name: String,
    pub file_name: String,
    pub store_id: String,
    pub project_id: String,
    pub version_id: String,
    pub version_name: String,
    pub url: Option<String>,
    pub hashes: FileHashes,
    /// Never offer updates for this file.
    pub pinned: bool,
    /// Installed because another mod needs it.
    pub dependency: bool,
    /// Version the user went back from. It is not offered as an update again.
    pub rejected: Option<String>,
}

impl TrackedFile {
    /// Whether both are versions of the same project.
    pub fn is_same_project(&self, other: &Self) -> bool {
        self.store_id == other.store_id && self.project_id == other.project_id
    }
}

#[derive(Serialize, Deserialize)]
struct IndexFile {
    name: String,
    filename: String,
    #[serde(default = "both_sides")]
    side: String,
    #[serde(default)]
    download: DownloadTable,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    update: BTreeMap<String, toml::Value>,
    #[serde(default)]
    xcvoxel: Option<XcvTable>,
}

fn both_sides() -> String {
    "both".to_string()
}

#[derive(Default, Serialize, Deserialize)]
struct DownloadTable {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(default, rename = "hash-format")]
    hash_format: String,
    #[serde(default)]
    hash: String,
}

#[derive(Default, Serialize, Deserialize)]
struct XcvTable {
    store: String,
    project: String,
    version: String,
    #[serde(default)]
    version_name: String,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    dependency: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    rejected: Option<String>,
    #[serde(default)]
    hashes: FileHashes,
}

impl From<&TrackedFile> for IndexFile {
    fn from(file: &TrackedFile) -> Self {
        let mut update = BTreeMap::new();
        let table = |pairs: [(&str, &str); 2]| {
            toml::Value::Table(
                pairs.into_iter().map(|(k, v)| (k.to_string(), v.to_string().into())).collect(),
            )
        };
        match file.store_id.as_str() {
            "modrinth" => {
                let ids = [("mod-id", &*file.project_id), ("version", &*file.version_id)];
                update.insert("modrinth".to_string(), table(ids));
            }
            "curseforge" => {
                if let (Ok(project), Ok(id)) =
                    (file.project_id.parse::<i64>(), file.version_id.parse::<i64>())
                {
                    let table = [("project-id", project), ("file-id", id)]
                        .into_iter()
                        .map(|(k, v)| (k.to_string(), v.into()))
                        .collect();
                    update.insert("curseforge".to_string(), toml::Value::Table(table));
                }
            }
            _ => {}
        }
        let hash = file.hashes.best();
        Self {
            name: file.name.clone(),
            filename: file.file_name.clone(),
            side: both_sides(),
            download: DownloadTable {
                url: file.url.clone(),
                hash_format: hash
                    .as_ref()
                    .map(|h| h.algorithm.dir_name().to_string())
                    .unwrap_or_default(),
                hash: hash.map(|h| h.hex).unwrap_or_default(),
            },
            update,
            xcvoxel: Some(XcvTable {
                store: file.store_id.clone(),
                project: file.project_id.clone(),
                version: file.version_id.clone(),
                version_name: file.version_name.clone(),
                pinned: file.pinned,
                dependency: file.dependency,
                rejected: file.rejected.clone(),
                hashes: file.hashes.clone(),
            }),
        }
    }
}

impl IndexFile {
    fn into_tracked(self) -> Option<TrackedFile> {
        let own = self.xcvoxel?;
        Some(TrackedFile {
            name: self.name,
            file_name: self.filename,
            store_id: own.store,
            project_id: own.project,
            version_id: own.version,
            version_name: own.version_name,
            url: self.download.url,
            hashes: own.hashes,
            pinned: own.pinned,
            dependency: own.dependency,
            rejected: own.rejected,
        })
    }
}

/// Access to the index of one instance.
#[derive(Debug, Clone)]
pub struct ContentIndex {
    root: PathBuf,
}

impl ContentIndex {
    pub fn new(instance_dir: &Path) -> Self {
        Self { root: instance_dir.join(INDEX_DIR) }
    }

    fn path(&self, kind: ContentKind, file_name: &str) -> InstanceResult<PathBuf> {
        let name = format!("{}{SUFFIX}", enabled_name(file_name));
        Ok(safe_join(&self.root.join(kind.dir_name()), &name)?)
    }

    pub fn get(&self, kind: ContentKind, file_name: &str) -> Option<TrackedFile> {
        read_index_file(&self.path(kind, file_name).ok()?)
    }

    pub fn list(&self, kind: ContentKind) -> Vec<TrackedFile> {
        let Ok(entries) = fs::read_dir(self.root.join(kind.dir_name())) else {
            return Vec::new();
        };
        let mut files: Vec<TrackedFile> = entries
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().ends_with(SUFFIX))
            .filter_map(|entry| read_index_file(&entry.path()))
            .collect();
        files.sort_by(|a, b| a.file_name.cmp(&b.file_name));
        files
    }

    pub fn put(&self, kind: ContentKind, file: &TrackedFile) -> InstanceResult<()> {
        let encoded = toml::to_string_pretty(&IndexFile::from(file)).map_err(CoreError::from)?;
        Ok(write_file_atomic(&self.path(kind, &file.file_name)?, encoded.as_bytes())?)
    }

    pub fn remove(&self, kind: ContentKind, file_name: &str) -> InstanceResult<()> {
        let path = self.path(kind, file_name)?;
        match fs::remove_file(&path) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                Err(InstanceError::Io { path, source: err })
            }
            _ => Ok(()),
        }
    }

    // ---- Versions that were replaced --------------------------------------------------------

    fn previous(&self) -> Self {
        Self { root: self.root.join(PREVIOUS_DIR) }
    }

    /// The versions that updates replaced, at most one of each project, and their files.
    pub fn previous_versions(&self, kind: ContentKind) -> Vec<(TrackedFile, PathBuf)> {
        let previous = self.previous();
        let with_file = |entry: TrackedFile| {
            let file = safe_join(&previous.root.join(kind.dir_name()), &entry.file_name).ok()?;
            file.is_file().then_some((entry, file))
        };
        previous.list(kind).into_iter().filter_map(with_file).collect()
    }

    /// Put the file of a replaced version aside instead of deleting it.
    pub fn keep_previous(
        &self,
        kind: ContentKind,
        file: &Path,
        entry: &TrackedFile,
    ) -> InstanceResult<()> {
        let previous = self.previous();
        let folder = previous.root.join(kind.dir_name());
        let target = safe_join(&folder, &entry.file_name)?;
        fs::create_dir_all(&folder).map_err(InstanceError::io(&folder))?;
        if fs::rename(file, &target).is_err() {
            // On another drive, there is no way back. Files in use cannot be deleted either.
            return fs::remove_file(file).map_err(InstanceError::io(file));
        }
        self.forget_previous(kind, entry, Some(&target))?;
        previous.put(kind, entry)
    }

    /// Delete what is kept of a project, except for one file.
    pub fn forget_previous(
        &self,
        kind: ContentKind,
        project: &TrackedFile,
        except: Option<&Path>,
    ) -> InstanceResult<()> {
        let previous = self.previous();
        for entry in previous.list(kind).iter().filter(|entry| entry.is_same_project(project)) {
            let file = safe_join(&previous.root.join(kind.dir_name()), &entry.file_name)?;
            if except != Some(&file) && file.is_file() {
                fs::remove_file(&file).map_err(InstanceError::io(&file))?;
            }
            previous.remove(kind, &entry.file_name)?;
        }
        Ok(())
    }
}

fn read_index_file(path: &Path) -> Option<TrackedFile> {
    toml::from_str::<IndexFile>(&fs::read_to_string(path).ok()?).ok()?.into_tracked()
}

/// File name without the `.disabled` suffix.
pub fn enabled_name(file_name: &str) -> &str {
    file_name.strip_suffix(crate::content::DISABLED_SUFFIX).unwrap_or(file_name)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    fn sample() -> TrackedFile {
        TrackedFile {
            name: "Sodium".into(),
            file_name: "sodium.jar".into(),
            store_id: "modrinth".into(),
            project_id: "AANobbMI".into(),
            version_id: "abc".into(),
            version_name: "0.6".into(),
            url: Some("https://cdn.example.org/sodium.jar".into()),
            hashes: FileHashes { sha512: Some("aa".into()), ..Default::default() },
            pinned: true,
            dependency: false,
            rejected: Some("abd".into()),
        }
    }

    #[test]
    fn entries_survive_disabling_and_can_be_removed() {
        let tmp = TempDir::new().expect("temp dir");
        let index = ContentIndex::new(tmp.path());
        index.put(ContentKind::Mod, &sample()).expect("put");
        assert_eq!(index.get(ContentKind::Mod, "sodium.jar"), Some(sample()));
        assert_eq!(index.get(ContentKind::Mod, "sodium.jar.disabled"), Some(sample()));
        assert_eq!(index.get(ContentKind::Shader, "sodium.jar"), None);
        assert_eq!(index.list(ContentKind::Mod).len(), 1);
        index.remove(ContentKind::Mod, "sodium.jar").expect("remove");
        index.remove(ContentKind::Mod, "sodium.jar").expect("removing twice is fine");
        assert!(index.list(ContentKind::Mod).is_empty());
    }

    #[test]
    fn files_are_readable_as_packwiz_metadata() {
        let encoded = toml::to_string_pretty(&IndexFile::from(&sample())).expect("encode");
        let value: toml::Value = toml::from_str(&encoded).expect("decode");
        assert_eq!(value["download"]["hash-format"].as_str(), Some("sha512"));
        assert_eq!(value["update"]["modrinth"]["mod-id"].as_str(), Some("AANobbMI"));
    }

    #[test]
    fn names_cannot_leave_the_index() {
        let index = ContentIndex::new(Path::new("instance"));
        assert!(index.path(ContentKind::Mod, "../../x").is_err());
    }
}
