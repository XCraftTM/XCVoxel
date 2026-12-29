//! Read-only overview of an instance's `minecraft` folder for the instance page.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::error::{CoreError, CoreResult};
use crate::paths::safe_join;
use crate::time::parse_local_time;

/// Well-known content folders inside a Minecraft game directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContentFolder {
    Mods,
    ResourcePacks,
    ShaderPacks,
    Saves,
    Screenshots,
    Config,
}

impl ContentFolder {
    pub const ALL: [Self; 6] = [
        Self::Mods,
        Self::ResourcePacks,
        Self::ShaderPacks,
        Self::Saves,
        Self::Screenshots,
        Self::Config,
    ];

    /// Folder name relative to the game directory.
    pub fn dir_name(self) -> &'static str {
        match self {
            Self::Mods => "mods",
            Self::ResourcePacks => "resourcepacks",
            Self::ShaderPacks => "shaderpacks",
            Self::Saves => "saves",
            Self::Screenshots => "screenshots",
            Self::Config => "config",
        }
    }
}

/// A picture the player took.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screenshot {
    pub path: PathBuf,
    pub taken_at: i64,
    pub size: u64,
}

impl Screenshot {
    /// `None` for files that are no pictures.
    fn read(path: PathBuf) -> Option<Self> {
        if !has_extension(&path, &["png", "jpg", "jpeg"]) {
            return None;
        }
        let info = fs::metadata(&path).ok()?;
        // The game writes the time into the name. The file may be a newer copy.
        let from_name = |name: String| parse_local_time(name.get(..19)?, "%Y-%m-%d_%H.%M.%S");
        let taken_at = from_name(file_name(&path)).or_else(|| {
            Some(info.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs() as i64)
        });
        Some(Self { taken_at: taken_at.unwrap_or_default(), size: info.len(), path })
    }

    /// Name of the file.
    pub fn name(&self) -> String {
        file_name(&self.path)
    }
}

/// Snapshot of what the instance page shows about a game directory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstanceOverview {
    /// Newest first.
    pub screenshots: Vec<Screenshot>,
    counts: Vec<(ContentFolder, usize)>,
}

impl InstanceOverview {
    /// Scan `game_dir`. Missing folders count as empty; nothing is created or changed.
    pub fn scan(game_dir: &Path) -> Self {
        let files = |folder: ContentFolder| visible_entries(&game_dir.join(folder.dir_name()));
        let mut screenshots: Vec<Screenshot> =
            files(ContentFolder::Screenshots).into_iter().filter_map(Screenshot::read).collect();
        screenshots.sort_by(|a, b| (b.taken_at, &b.path).cmp(&(a.taken_at, &a.path)));

        let count = |folder| {
            let is_content = |path: &&PathBuf| match folder {
                ContentFolder::Saves => path.join("level.dat").is_file(),
                ContentFolder::Mods => has_extension(path, &["jar", "disabled"]),
                _ => true,
            };
            match folder {
                ContentFolder::Screenshots => screenshots.len(),
                _ => files(folder).iter().filter(is_content).count(),
            }
        };
        let counts = ContentFolder::ALL.map(|folder| (folder, count(folder))).to_vec();
        Self { screenshots, counts }
    }

    pub fn count(&self, folder: ContentFolder) -> usize {
        self.counts.iter().find(|(f, _)| *f == folder).map_or(0, |(_, count)| *count)
    }
}

/// Copy a game directory for a duplicated instance.
///
/// Symbolic links are skipped, so the copy never reaches outside the source folder.
pub fn copy_game_dir(source: &Path, target: &Path) -> CoreResult<()> {
    copy_game_dir_filtered(source, target, &[])
}

/// Copy a game directory while skipping top-level entries whose names appear in `skip_top`.
///
/// Symbolic links are skipped, so the copy never reaches outside the source folder.
pub fn copy_game_dir_filtered(source: &Path, target: &Path, skip_top: &[&str]) -> CoreResult<()> {
    let io_error = |path: &Path| {
        let path = path.to_path_buf();
        move |source| CoreError::Io { path, source }
    };
    fs::create_dir_all(target).map_err(io_error(target))?;
    if !source.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(source).map_err(io_error(source))? {
        let entry = entry.map_err(io_error(source))?;
        let name = entry.file_name();
        if skip_top.iter().any(|skip| name.to_string_lossy().eq_ignore_ascii_case(skip)) {
            continue;
        }
        let (from, to) = (entry.path(), target.join(&name));
        let kind = entry.file_type().map_err(io_error(&from))?;
        if kind.is_dir() {
            copy_game_dir_filtered(&from, &to, &[])?;
        } else if kind.is_file() {
            fs::copy(&from, &to).map_err(io_error(&from))?;
        }
    }
    Ok(())
}

/// Copy only explicitly selected relative files and folders from `source` into `target`.
///
/// Guards against path traversal (`..`, absolute paths) and skips symbolic links at any depth.
pub fn copy_game_dir_selected(source: &Path, target: &Path, selected: &[String]) -> CoreResult<()> {
    let io_error = |path: &Path| {
        let path = path.to_path_buf();
        move |source| CoreError::Io { path, source }
    };
    fs::create_dir_all(target).map_err(io_error(target))?;
    if !source.is_dir() {
        return Ok(());
    }
    for rel in selected {
        let from = safe_join(source, rel)?;
        let to = safe_join(target, rel)?;
        // Reject symbolic links anywhere along the relative path inside `source`.
        if has_symlink_component(source, &from)? {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&from) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            copy_game_dir(&from, &to)?;
        } else if meta.is_file() {
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent).map_err(io_error(parent))?;
            }
            fs::copy(&from, &to).map_err(io_error(&from))?;
        }
    }
    Ok(())
}

fn has_symlink_component(root: &Path, full: &Path) -> CoreResult<bool> {
    let Ok(rel) = full.strip_prefix(root) else {
        return Ok(true);
    };
    let mut cursor = root.to_path_buf();
    for part in rel.components() {
        cursor.push(part);
        let Ok(meta) = fs::symlink_metadata(&cursor) else {
            return Ok(false);
        };
        if meta.file_type().is_symlink() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn visible_entries(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .map(|entry| entry.path())
        .collect()
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

fn has_extension(path: &Path, allowed: &[&str]) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| allowed.iter().any(|allowed| ext.eq_ignore_ascii_case(allowed)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn touch(path: &Path) {
        fs::create_dir_all(path.parent().expect("parent")).expect("create dir");
        fs::write(path, b"x").expect("write file");
    }

    #[test]
    fn missing_game_dir_is_empty_and_not_created() {
        let tmp = TempDir::new().expect("temp dir");
        let game_dir = tmp.path().join("minecraft");
        let overview = InstanceOverview::scan(&game_dir);
        assert!(overview.screenshots.is_empty());
        assert_eq!(overview.count(ContentFolder::Mods), 0);
        assert!(!game_dir.exists());
    }

    #[test]
    fn scan_counts_only_real_content() {
        let tmp = TempDir::new().expect("temp dir");
        let game = tmp.path();
        touch(&game.join("saves/Home/level.dat"));
        touch(&game.join("saves/not-a-world/readme.txt"));
        touch(&game.join("mods/sodium.jar"));
        touch(&game.join("mods/lithium.jar.disabled"));
        touch(&game.join("mods/notes.txt"));
        touch(&game.join("mods/.index/sodium.toml"));
        touch(&game.join("screenshots/a.txt"));
        touch(&game.join("screenshots/2020-01-02_03.04.05_1.png"));
        touch(&game.join("screenshots/a.png"));
        touch(&game.join("resourcepacks/pack.zip"));

        let overview = InstanceOverview::scan(game);
        assert_eq!(overview.count(ContentFolder::Saves), 1);
        assert_eq!(overview.count(ContentFolder::Mods), 2);
        assert_eq!(overview.count(ContentFolder::Screenshots), 2);
        // The time in the name counts, not when the file was written.
        assert_eq!(overview.screenshots[0].name(), "a.png");
        let taken = parse_local_time("2020-01-02 03:04:05", "%Y-%m-%d %H:%M:%S");
        assert_eq!(Some(overview.screenshots[1].taken_at), taken);
        assert_eq!(overview.count(ContentFolder::ResourcePacks), 1);
        assert_eq!(overview.count(ContentFolder::Config), 0);
    }

    #[test]
    fn copy_keeps_nested_files_and_accepts_a_missing_source() {
        let tmp = TempDir::new().expect("temp dir");
        let (source, target) = (tmp.path().join("a"), tmp.path().join("b"));
        touch(&source.join("saves/Home/level.dat"));
        touch(&source.join("options.txt"));
        copy_game_dir(&source, &target).expect("copy");
        assert!(target.join("saves/Home/level.dat").is_file());
        assert!(target.join("options.txt").is_file());

        let empty = tmp.path().join("c");
        copy_game_dir(&tmp.path().join("missing"), &empty).expect("copy nothing");
        assert!(empty.is_dir());
    }

    #[test]
    fn copy_selected_copies_only_requested_files_and_blocks_traversal() {
        let tmp = TempDir::new().expect("temp dir");
        let (source, target) = (tmp.path().join("src"), tmp.path().join("dst"));
        touch(&source.join("saves/Keep/level.dat"));
        touch(&source.join("saves/Skip/level.dat"));
        touch(&source.join("mods/sodium.jar"));
        touch(&source.join("options.txt"));
        touch(&source.join("logs/latest.log"));

        copy_game_dir_selected(&source, &target, &["saves/Keep".into(), "options.txt".into()])
            .expect("selected copy");

        assert!(target.join("saves/Keep/level.dat").is_file());
        assert!(target.join("options.txt").is_file());
        assert!(!target.join("saves/Skip").exists());
        assert!(!target.join("mods").exists());
        assert!(!target.join("logs").exists());

        let err = copy_game_dir_selected(&source, &target, &["../escape.txt".into()]);
        assert!(matches!(err, Err(CoreError::UnsafePath(_))));
    }
}
