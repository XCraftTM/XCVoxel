//! Guarded access to ZIP archives (JARs, modpacks, worlds, plugins).
//!
//! Every path from an archive goes through [`safe_join`], symbolic links are never created, and
//! reads are limited, so an archive can neither write outside its target nor fill the memory.

use std::fs::{self, File};
use std::io::{self, BufReader, Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};

use tempfile::NamedTempFile;
use zip::write::SimpleFileOptions;

use crate::error::{CoreError, CoreResult};
use crate::paths::safe_join;

/// Largest single entry that is unpacked to disk (8 GiB).
const MAX_ENTRY_BYTES: u64 = 8 * 1024 * 1024 * 1024;
/// Default limit for entries read into memory (manifests, icons).
pub const MAX_READ_BYTES: u64 = 64 * 1024 * 1024;

pub struct ZipReader<R: Read + Seek = BufReader<File>> {
    archive: zip::ZipArchive<R>,
    source: PathBuf,
    names: Vec<String>,
}

impl ZipReader {
    pub fn open(path: &Path) -> CoreResult<Self> {
        let file = File::open(path)
            .map_err(|source| CoreError::Io { path: path.to_path_buf(), source })?;
        Self::from_reader(BufReader::new(file), path)
    }
}

impl ZipReader<Cursor<Vec<u8>>> {
    /// Read an archive that is nested inside another one.
    pub fn from_bytes(bytes: Vec<u8>, label: &Path) -> CoreResult<Self> {
        Self::from_reader(Cursor::new(bytes), label)
    }
}

impl<R: Read + Seek> ZipReader<R> {
    fn from_reader(reader: R, source: &Path) -> CoreResult<Self> {
        let archive = zip::ZipArchive::new(reader).map_err(|err| archive_error(source, err))?;
        let names = archive
            .file_names()
            .map(|name| name.map(|name| name.replace('\\', "/")).unwrap_or_default())
            .collect();
        Ok(Self { archive, source: source.to_path_buf(), names })
    }

    /// All file names with forward slashes, without folders.
    pub fn files(&self) -> impl Iterator<Item = &str> {
        self.names
            .iter()
            .map(String::as_str)
            .filter(|name| !name.is_empty() && !name.ends_with('/'))
    }

    pub fn contains(&self, name: &str) -> bool {
        self.index_of(name).is_ok()
    }

    fn index_of(&self, name: &str) -> CoreResult<usize> {
        // Only archives with backslashes in their names have to be searched.
        let index = self.archive.index_for_name(name);
        index.or_else(|| self.names.iter().position(|existing| existing == name)).ok_or_else(|| {
            CoreError::Archive {
                path: self.source.clone(),
                message: format!("'{name}' is missing"),
            }
        })
    }

    /// Read a small entry into memory.
    pub fn read(&mut self, name: &str) -> CoreResult<Vec<u8>> {
        self.read_limited(name, MAX_READ_BYTES)
    }

    pub fn read_limited(&mut self, name: &str, limit: u64) -> CoreResult<Vec<u8>> {
        let index = self.index_of(name)?;
        let source = self.source.clone();
        let entry = self.archive.by_index(index).map_err(|err| archive_error(&source, err))?;
        let mut bytes = Vec::new();
        entry
            .take(limit + 1)
            .read_to_end(&mut bytes)
            .map_err(|err| CoreError::Io { path: source.clone(), source: err })?;
        if bytes.len() as u64 > limit {
            return Err(CoreError::Archive {
                path: source,
                message: format!("'{name}' is larger than {limit} bytes"),
            });
        }
        Ok(bytes)
    }

    /// Read an entry as text. Invalid UTF-8 is replaced, a byte order mark removed.
    pub fn read_text(&mut self, name: &str) -> CoreResult<String> {
        let bytes = self.read(name)?;
        Ok(String::from_utf8_lossy(&bytes).trim_start_matches('\u{feff}').to_string())
    }

    /// Unpack one entry to an exact target path. A file that is there is replaced, not written
    /// into: it may be a link to a file others use as well.
    pub fn extract(&mut self, name: &str, target: &Path) -> CoreResult<()> {
        let index = self.index_of(name)?;
        let source = self.source.clone();
        let io_error = |err| CoreError::Io { path: target.to_path_buf(), source: err };
        let entry = self.archive.by_index(index).map_err(|err| archive_error(&source, err))?;
        if entry.is_symlink() {
            return Err(CoreError::UnsafePath(name.to_string()));
        }
        let folder = target.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(folder).map_err(io_error)?;
        let copy = |out: &mut File| {
            let written = io::copy(&mut entry.take(MAX_ENTRY_BYTES + 1), out).map_err(io_error)?;
            if written > MAX_ENTRY_BYTES {
                let message = format!("'{name}' is too large");
                return Err(CoreError::Archive { path: source, message });
            }
            Ok(())
        };
        match File::create_new(target) {
            Ok(mut file) => copy(&mut file).inspect_err(|_| {
                let _ = fs::remove_file(target);
            }),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
                let mut file = new_file_in(folder).map_err(io_error)?;
                copy(file.as_file_mut())?;
                file.persist(target).map(drop).map_err(|err| io_error(err.error))
            }
            Err(err) => Err(io_error(err)),
        }
    }

    /// Unpack everything below `prefix` into `target_dir` and return the relative paths.
    /// `wanted` can skip files; it sees the path relative to the prefix.
    pub fn extract_tree(
        &mut self,
        prefix: &str,
        target_dir: &Path,
        wanted: impl Fn(&str) -> bool,
    ) -> CoreResult<Vec<String>> {
        let entries: Vec<(String, String)> = self
            .files()
            .filter_map(|name| Some((name.to_string(), name.strip_prefix(prefix)?.to_string())))
            .filter(|(_, relative)| !relative.is_empty() && wanted(relative))
            .collect();
        // Check all paths before the first file is written.
        for (_, relative) in &entries {
            safe_join(target_dir, relative)?;
        }
        let mut written = Vec::with_capacity(entries.len());
        for (name, relative) in entries {
            self.extract(&name, &safe_join(target_dir, &relative)?)?;
            written.push(relative);
        }
        Ok(written)
    }
}

/// Creates ZIP archives with forward-slash paths.
///
/// The file only appears, or replaces an older one, once it is finished.
pub struct ZipBuilder {
    writer: zip::ZipWriter<NamedTempFile>,
    path: PathBuf,
}

impl ZipBuilder {
    pub fn create(path: &Path) -> CoreResult<Self> {
        let folder = path.parent().unwrap_or_else(|| Path::new("."));
        let io_error = |source| CoreError::Io { path: folder.to_path_buf(), source };
        fs::create_dir_all(folder).map_err(io_error)?;
        let writer = zip::ZipWriter::new(new_file_in(folder).map_err(io_error)?);
        Ok(Self { writer, path: path.to_path_buf() })
    }

    pub fn add_bytes(&mut self, name: &str, bytes: &[u8]) -> CoreResult<()> {
        self.start(name)?;
        self.writer
            .write_all(bytes)
            .map_err(|source| CoreError::Io { path: self.path.clone(), source })
    }

    pub fn add_file(&mut self, name: &str, source_path: &Path) -> CoreResult<()> {
        let mut file = File::open(source_path)
            .map_err(|source| CoreError::Io { path: source_path.to_path_buf(), source })?;
        self.start(name)?;
        io::copy(&mut file, &mut self.writer)
            .map(|_| ())
            .map_err(|source| CoreError::Io { path: source_path.to_path_buf(), source })
    }

    /// Add a folder with everything in it. Symbolic links are left out.
    pub fn add_dir(&mut self, prefix: &str, dir: &Path) -> CoreResult<()> {
        for (relative, path) in list_files(dir)? {
            self.add_file(&format!("{prefix}{relative}"), &path)?;
        }
        Ok(())
    }

    fn start(&mut self, name: &str) -> CoreResult<()> {
        let options = SimpleFileOptions::default().large_file(true);
        self.writer.start_file(name, options).map_err(|err| archive_error(&self.path, err))
    }

    pub fn finish(self) -> CoreResult<()> {
        let path = self.path;
        let file = self.writer.finish().map_err(|err| archive_error(&path, err))?;
        match file.persist(&path) {
            Ok(_) => Ok(()),
            Err(err) => Err(CoreError::Io { path, source: err.error }),
        }
    }
}

/// A file that gets its name once it is complete, with the usual permissions: temporary files are
/// private otherwise.
fn new_file_in(folder: &Path) -> io::Result<NamedTempFile> {
    let builder = &mut tempfile::Builder::new();
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));
    builder.tempfile_in(folder)
}

/// All regular files below `dir` as `(relative path with forward slashes, full path)`, sorted.
pub fn list_files(dir: &Path) -> CoreResult<Vec<(String, PathBuf)>> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<(String, PathBuf)>) -> CoreResult<()> {
        let io_error = |source| CoreError::Io { path: dir.to_path_buf(), source };
        for entry in fs::read_dir(dir).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            let kind = entry.file_type().map_err(io_error)?;
            let relative = format!("{prefix}{}", entry.file_name().to_string_lossy());
            if kind.is_dir() {
                walk(&entry.path(), &format!("{relative}/"), out)?;
            } else if kind.is_file() {
                out.push((relative, entry.path()));
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    if dir.is_dir() {
        walk(dir, "", &mut files)?;
    }
    files.sort();
    Ok(files)
}

fn archive_error(path: &Path, err: zip::result::ZipError) -> CoreError {
    CoreError::Archive { path: path.to_path_buf(), message: err.to_string() }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn folders_survive_a_round_trip() {
        let tmp = TempDir::new().expect("temp dir");
        let world = tmp.path().join("world");
        fs::create_dir_all(world.join("region")).expect("dirs");
        fs::write(world.join("level.dat"), b"level").expect("write");
        fs::write(world.join("region/r.0.0.mca"), b"chunk").expect("write");

        let zip = tmp.path().join("out/world.zip");
        let mut builder = ZipBuilder::create(&zip).expect("create");
        builder.add_dir("world/", &world).expect("add dir");
        builder.add_bytes("note.txt", b"hi").expect("add bytes");
        builder.finish().expect("finish");

        let mut reader = ZipReader::open(&zip).expect("open");
        assert_eq!(reader.read_text("note.txt").expect("text"), "hi");
        assert!(reader.read("missing").is_err());
        assert!(reader.read_limited("note.txt", 1).is_err());
        let target = tmp.path().join("copy");
        let mut files = reader.extract_tree("world/", &target, |_| true).expect("extract");
        files.sort();
        assert_eq!(files, ["level.dat", "region/r.0.0.mca"]);
        assert_eq!(fs::read(target.join("region/r.0.0.mca")).expect("read"), b"chunk");
    }

    #[test]
    fn unpacking_replaces_links_instead_of_writing_through_them() {
        let tmp = TempDir::new().expect("temp dir");
        let (shared, target) = (tmp.path().join("shared.jar"), tmp.path().join("copy/mod.jar"));
        fs::write(&shared, b"genuine").expect("write");
        fs::create_dir_all(tmp.path().join("copy")).expect("dir");
        fs::hard_link(&shared, &target).expect("link");
        let zip = tmp.path().join("a.zip");
        let mut builder = ZipBuilder::create(&zip).expect("create");
        builder.add_bytes("mod.jar", b"other").expect("add");
        builder.finish().expect("finish");
        ZipReader::open(&zip).expect("open").extract("mod.jar", &target).expect("extract");
        assert_eq!(fs::read(&target).expect("read"), b"other");
        assert_eq!(fs::read(&shared).expect("read"), b"genuine");
        assert_eq!(fs::read_dir(tmp.path().join("copy")).expect("dir").count(), 1);
    }

    #[test]
    fn nothing_is_written_when_any_path_escapes() {
        let tmp = TempDir::new().expect("temp dir");
        for evil in ["../evil.txt", "a/../../evil.txt", "/evil.txt", "..\\evil.txt"] {
            let zip = tmp.path().join("evil.zip");
            let mut builder = ZipBuilder::create(&zip).expect("create");
            builder.add_bytes("fine.txt", b"x").expect("add");
            builder.add_bytes(evil, b"x").expect("add");
            builder.finish().expect("finish");
            let target = tmp.path().join("target");
            let result = ZipReader::open(&zip).expect("open").extract_tree("", &target, |_| true);
            assert!(result.is_err(), "{evil} must be rejected");
            assert!(!target.exists());
            assert!(!tmp.path().join("evil.txt").exists());
        }
    }
}
