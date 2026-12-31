//! What a sync sees and changes on this computer.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use xcvoxel_core::{is_portable_name, unix_now, write_file_atomic};
use xcvoxel_net::{HashAlgorithm, StreamHasher, hash_bytes};

use crate::error::{SyncError, SyncResult};

/// Larger files are uploaded in parts of this size, so that none has to fit into the memory, and
/// a slow connection has enough time for each.
pub const CHUNK: usize = 8 * 1024 * 1024;
/// Files that were changed a moment ago may change again without a new time.
const SETTLED: Duration = Duration::from_secs(3);

/// The content of a file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileRef {
    pub sha256: String,
    pub size: u64,
    /// Hashes of the parts of a large file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chunks: Vec<String>,
}

impl FileRef {
    pub fn of(bytes: &[u8]) -> Self {
        let sha256 = hash_bytes(bytes, HashAlgorithm::Sha256);
        Self { sha256, size: bytes.len() as u64, chunks: Vec::new() }
    }

    /// The blobs it is made of.
    pub fn blobs(&self) -> &[String] {
        if self.chunks.is_empty() { std::slice::from_ref(&self.sha256) } else { &self.chunks }
    }
}

/// All files of a world. It is compared and replaced as a whole: regions of two different games
/// do not fit together.
pub type WorldFiles = BTreeMap<String, FileRef>;

/// Hash of a world, which does not depend on how its files are cut into parts.
pub fn world_hash(files: &WorldFiles) -> String {
    let lines: String = files.iter().map(|(rel, f)| format!("{rel}\n{}\n", f.sha256)).collect();
    hash_bytes(lines.as_bytes(), HashAlgorithm::Sha256)
}

#[derive(Debug, Clone)]
pub enum Content {
    /// Something the launcher keeps in another form, such as its settings.
    Bytes(Vec<u8>),
    File(PathBuf),
    World(PathBuf, WorldFiles),
}

/// One thing that is kept in sync, as it is on this computer.
#[derive(Debug, Clone)]
pub struct LocalItem {
    pub content: Content,
    pub file: FileRef,
    pub modified_at: i64,
    /// Nobody changed the defaults yet, so the vault's version may replace it without a question.
    pub untouched: bool,
}

impl LocalItem {
    pub fn bytes(bytes: Vec<u8>, modified_at: i64) -> Self {
        let file = FileRef::of(&bytes);
        Self { content: Content::Bytes(bytes), file, modified_at, untouched: false }
    }

    /// Read the content of a file, or of the largest part of one.
    pub(crate) fn read(&self) -> SyncResult<Vec<u8>> {
        match &self.content {
            Content::Bytes(bytes) => Ok(bytes.clone()),
            Content::File(path) => fs::read(path).map_err(SyncError::io(path)),
            Content::World(..) => Err(SyncError::NotNow("a world is not one file".into())),
        }
    }
}

/// Everything on this computer that takes part.
#[derive(Debug, Clone, Default)]
pub struct LocalSnapshot {
    pub items: BTreeMap<String, LocalItem>,
    /// Keys, or beginnings of keys, nothing can be said about now: a game runs, or a file cannot
    /// be read. They stay as they are, here and in the vault.
    pub later: BTreeSet<String>,
}

impl LocalSnapshot {
    pub(crate) fn is_later(&self, key: &str) -> bool {
        self.later.iter().any(|start| key.starts_with(start.as_str()))
    }
}

/// Whether a key takes part on this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    In,
    /// Not chosen here, or nothing this version knows. That says nothing to other devices.
    Out,
    /// Belongs to an instance the user took out of the sync.
    Declined,
    Later,
}

/// The files and settings of this computer. `expected` is always the hash of what was there when
/// it was compared: whatever changed since then stays, and [`SyncError::NotNow`] says so.
pub trait LocalSide: Send + Sync {
    fn scope(&self, key: &str) -> Scope;

    /// An empty folder for downloads.
    fn staging(&self) -> &Path;

    /// Take over what was downloaded: a file, or the folder of a world. Returns how the launcher
    /// writes it, if it keeps it in another form.
    fn write(
        &self,
        key: &str,
        staged: &Path,
        expected: Option<&str>,
    ) -> SyncResult<Option<Vec<u8>>>;

    fn delete(&self, key: &str, expected: &str) -> SyncResult<()>;
}

pub type Side = Arc<dyn LocalSide>;

/// The folder of a world is one item.
pub fn is_world(key: &str) -> bool {
    let mut parts = key.split('/');
    parts.next() == Some("instances") && parts.nth(1) == Some("worlds")
}

/// Says whether an instance exists.
pub fn is_recipe(key: &str) -> bool {
    key.starts_with("instances/") && key.ends_with("/recipe.json") && key.split('/').count() == 3
}

/// Whether files with this name are only of use to the program that has them open.
pub fn is_volatile(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    ["session.lock", "thumbs.db"].contains(&lower.as_str())
        || lower.ends_with(".tmp")
        || lower.ends_with(".lock")
}

/// Whether a path below something that is kept in sync takes part as well. The same rule counts
/// for what is sent and for what arrives.
pub fn is_synced_path(rel: &str) -> bool {
    let is_fine = |part: &str| is_portable_name(part) && !part.starts_with('.');
    rel.split('/').all(is_fine) && !is_volatile(rel.rsplit('/').next().unwrap_or(rel))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Known {
    size: u64,
    /// Nanoseconds since 1970.
    modified: u64,
    file: FileRef,
}

/// Remembers the hashes of files, so that only those that changed are read.
#[derive(Debug, Default)]
pub struct HashCache {
    known: HashMap<PathBuf, Known>,
    is_changed: bool,
}

impl HashCache {
    pub fn load(path: &Path) -> Self {
        let raw = fs::read(path).ok();
        let known = raw.and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        Self { known, is_changed: false }
    }

    pub fn save(&mut self, path: &Path) -> SyncResult<()> {
        if !std::mem::take(&mut self.is_changed) {
            return Ok(());
        }
        self.known.retain(|file, _| file.exists());
        Ok(write_file_atomic(path, &serde_json::to_vec(&self.known)?)?)
    }

    pub fn file(&mut self, path: &Path) -> SyncResult<FileRef> {
        let before = stat(path)?;
        if let Some(known) = self.known.get(path)
            && (known.size, known.modified) == before
        {
            return Ok(known.file.clone());
        }
        let file = describe(path)?;
        if stat(path)? != before || file.size != before.0 {
            return Err(changed(path));
        }
        let (size, modified) = before;
        let age = Duration::from_nanos(modified);
        if SystemTime::now().duration_since(UNIX_EPOCH + age).is_ok_and(|age| age > SETTLED) {
            let known = Known { size, modified, file: file.clone() };
            self.known.insert(path.to_path_buf(), known);
            self.is_changed = true;
        }
        Ok(file)
    }

    pub fn item(&mut self, path: &Path) -> SyncResult<LocalItem> {
        let file = self.file(path)?;
        let content = Content::File(path.to_path_buf());
        Ok(LocalItem { content, file, modified_at: modified_at(path), untouched: false })
    }

    /// All files of a world. If one cannot be read, there is no world.
    pub fn world(&mut self, folder: &Path) -> SyncResult<LocalItem> {
        let mut files = WorldFiles::new();
        for (rel, path) in list_synced(folder)? {
            files.insert(rel, self.file(&path)?);
        }
        let size = files.values().map(|file| file.size).sum();
        let file = FileRef { sha256: world_hash(&files), size, chunks: Vec::new() };
        let modified_at = modified_at(&folder.join("level.dat"));
        let content = Content::World(folder.to_path_buf(), files);
        Ok(LocalItem { content, file, modified_at, untouched: false })
    }
}

/// The files below a folder that take part, with their path from there.
pub fn list_synced(folder: &Path) -> SyncResult<Vec<(String, PathBuf)>> {
    fn collect(dir: &Path, start: &str, out: &mut Vec<(String, PathBuf)>) -> SyncResult<()> {
        for entry in fs::read_dir(dir).map_err(SyncError::io(dir))? {
            let path = entry.map_err(SyncError::io(dir))?.path();
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else { continue };
            let rel = format!("{start}{name}");
            if is_synced_path(name) && path.is_dir() {
                collect(&path, &format!("{rel}/"), out)?;
            } else if is_synced_path(name) {
                out.push((rel, path));
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    collect(folder, "", &mut files)?;
    Ok(files)
}

pub fn modified_at(path: &Path) -> i64 {
    stat(path).map_or_else(|_| unix_now(), |(_, modified)| (modified / 1_000_000_000) as i64)
}

/// Read one part of a file.
pub(crate) fn read_chunk(path: &Path, number: usize) -> SyncResult<Vec<u8>> {
    let mut file = File::open(path).map_err(SyncError::io(path))?;
    file.seek(SeekFrom::Start((number * CHUNK) as u64)).map_err(SyncError::io(path))?;
    let mut bytes = Vec::new();
    file.take(CHUNK as u64).read_to_end(&mut bytes).map_err(SyncError::io(path))?;
    Ok(bytes)
}

pub(crate) fn changed(path: &Path) -> SyncError {
    SyncError::NotNow(format!("{} changes right now", path.display()))
}

fn stat(path: &Path) -> SyncResult<(u64, u64)> {
    let meta = fs::metadata(path).map_err(SyncError::io(path))?;
    let modified = meta.modified().map_err(SyncError::io(path))?;
    let since = modified.duration_since(UNIX_EPOCH).unwrap_or_default();
    Ok((meta.len(), since.as_nanos() as u64))
}

fn describe(path: &Path) -> SyncResult<FileRef> {
    let mut file = File::open(path).map_err(SyncError::io(path))?;
    let mut whole = StreamHasher::new(HashAlgorithm::Sha256);
    let (mut size, mut chunks) = (0, Vec::new());
    loop {
        let mut bytes = Vec::new();
        let part = file.by_ref().take(CHUNK as u64);
        let read = { part }.read_to_end(&mut bytes).map_err(SyncError::io(path))?;
        if read > 0 {
            whole.update(&bytes);
            size += read as u64;
            chunks.push(hash_bytes(&bytes, HashAlgorithm::Sha256));
        }
        if read < CHUNK {
            break;
        }
    }
    if chunks.len() < 2 {
        chunks.clear();
    }
    Ok(FileRef { sha256: whole.finish(), size, chunks })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_files_are_cut_into_parts() {
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join("r.0.0.mca");
        let bytes: Vec<u8> = (0..CHUNK + 10).map(|i| (i % 251) as u8).collect();
        fs::write(&path, &bytes).expect("write");
        let file = HashCache::default().file(&path).expect("hash");
        assert_eq!((file.size, file.blobs().len()), (bytes.len() as u64, 2));
        assert_eq!(file.sha256, FileRef::of(&bytes).sha256);
        for (number, sha256) in file.chunks.iter().enumerate() {
            assert_eq!(FileRef::of(&read_chunk(&path, number).expect("part")).sha256, *sha256);
        }
        fs::write(&path, []).expect("write");
        assert_eq!(HashCache::default().file(&path).expect("hash"), FileRef::of(&[]));
    }

    #[test]
    fn hashes_are_only_remembered_for_files_at_rest() {
        let folder = tempfile::tempdir().expect("folder");
        let [path, saved] = ["a.txt", "hashes.json"].map(|name| folder.path().join(name));
        fs::write(&path, "one").expect("write");
        let mut cache = HashCache::default();
        assert_eq!(cache.file(&path).expect("hash"), FileRef::of(b"one"));
        assert!(cache.known.is_empty(), "it may change again within the same moment");

        let long_ago = SystemTime::now() - Duration::from_secs(60);
        let set_time = || File::options().write(true).open(&path)?.set_modified(long_ago);
        set_time().expect("time");
        cache.file(&path).expect("hash");
        cache.save(&saved).expect("save");
        let mut cache = HashCache::load(&saved);
        fs::write(&path, "two").expect("write");
        set_time().expect("time");
        assert_eq!(cache.file(&path).expect("known"), FileRef::of(b"one"));
        fs::write(&path, "three").expect("write");
        assert_eq!(cache.file(&path).expect("new"), FileRef::of(b"three"));
    }

    #[test]
    fn worlds_leave_out_what_belongs_to_the_running_game() {
        let folder = tempfile::tempdir().expect("folder");
        fs::create_dir_all(folder.path().join("region")).expect("folder");
        for name in ["level.dat", "region/r.0.0.mca", "session.lock", ".hidden"] {
            fs::write(folder.path().join(name), name).expect("write");
        }
        let world = HashCache::default().world(folder.path()).expect("world");
        let Content::World(_, files) = world.content else { panic!("a world") };
        assert_eq!(files.keys().collect::<Vec<_>>(), ["level.dat", "region/r.0.0.mca"]);
        assert!(!is_synced_path("region/../../x") && !is_synced_path("a//b"));
    }

    #[test]
    fn keys_say_what_they_are() {
        assert!(is_world("instances/a/worlds/World") && !is_world("instances/worlds/a/x"));
        assert!(is_recipe("instances/a/recipe.json"));
        assert!(!is_recipe("instances/a/config/recipe.json"));
    }
}
