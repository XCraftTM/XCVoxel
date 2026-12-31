//! Deleting files and folders of instances.

use std::path::{Path, PathBuf};
use std::{fs, slice};

use xcvoxel_core::InstanceRecord;

use crate::error::{AppError, AppResult, blocking};
use crate::launcher::Launcher;

/// Windows' answer when another program shows or watches a folder inside of the one to move, as
/// file managers do. Nothing is locked then. For a file it means that rights are missing.
const SHOWN_ELSEWHERE: i32 = 0x8027_0021_u32 as i32;
/// Windows' answers when another program needs something, or a file inside of it.
const IN_USE: i32 = 0x8027_0027_u32 as i32;
const IN_USE_INSIDE: i32 = 0x8027_0028_u32 as i32;
/// Windows' answers when a drive has no recycle bin, or something is too large or too deep for it.
const NOT_RECYCLABLE: std::ops::RangeInclusive<i32> =
    0x8027_0036_u32 as i32..=0x8027_003A_u32 as i32;

/// Where files go when they are deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deletion {
    /// Into the recycle bin. Fails with [`AppError::NoRecycleBin`] if it cannot take them.
    Recycle,
    /// Nowhere. They are gone for good.
    Final,
}

impl Launcher {
    /// Delete files or folders. Those of worlds only while no game uses them.
    pub async fn delete_files(&self, paths: Vec<PathBuf>, deletion: Deletion) -> AppResult<()> {
        let instances = self.instances()?;
        let has_world = |inst: &&InstanceRecord| {
            let saves = self.game_dir(inst).join("saves");
            paths.iter().any(|path| path.starts_with(&saves))
        };
        let ids = instances.iter().filter(has_world).map(|inst| inst.id.as_str());
        let guards = self.hold_all(ids)?;
        blocking(move || {
            let _guards = guards;
            delete(&paths, deletion)
        })
        .await
    }
}

/// Those that are gone already do no harm.
pub(crate) fn delete(paths: &[PathBuf], deletion: Deletion) -> AppResult<()> {
    let left: Vec<_> = paths.iter().filter(|path| path.symlink_metadata().is_ok()).collect();
    if left.is_empty() {
        return Ok(());
    }
    if deletion == Deletion::Final {
        return left.iter().try_for_each(|path| {
            // Of a link, both only delete the link.
            let deleted =
                if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
            deleted.map_err(AppError::io(*path))
        });
    }
    let (code, description) = match trash::delete_all(&left) {
        Ok(()) => return Ok(()),
        Err(trash::Error::Os { code, description }) => (code, description),
        Err(err) => return Err(AppError::Other(err.to_string())),
    };
    match (code, left.as_slice()) {
        (IN_USE | IN_USE_INSIDE, _) => Err(AppError::InUse),
        (code, _) if NOT_RECYCLABLE.contains(&code) => Err(AppError::NoRecycleBin),
        // What a link leads to is not part of the folder.
        (SHOWN_ELSEWHERE, [one]) if one.symlink_metadata().is_ok_and(|info| info.is_dir()) => {
            recycle_entries(one)
        }
        // The answer is only about the first that could not be moved.
        (SHOWN_ELSEWHERE, [_, _, ..]) => {
            left.iter().try_for_each(|path| delete(slice::from_ref(*path), deletion))
        }
        _ => Err(AppError::Other(description)),
    }
}

/// Move a folder that Windows does not move as a whole: first what is in it, one by one.
fn recycle_entries(folder: &Path) -> AppResult<()> {
    let entries: Result<Vec<PathBuf>, _> =
        fs::read_dir(folder).and_then(|entries| entries.map(|entry| Ok(entry?.path())).collect());
    delete(&entries.map_err(AppError::io(folder))?, Deletion::Recycle)?;
    fs::remove_dir(folder).map_err(AppError::io(folder))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_can_be_gone_for_good() {
        let tmp = tempfile::tempdir().expect("temp dir");
        let [world, pack, other] = ["world", "pack.zip", "other"].map(|name| tmp.path().join(name));
        fs::create_dir_all(world.join("region")).expect("folder");
        for file in [&world.join("region/r.0.0.mca"), &pack, &other] {
            fs::write(file, "content").expect("write");
        }
        let paths = [world, tmp.path().join("gone.zip"), pack];
        delete(&paths, Deletion::Final).expect("delete");
        let left: Vec<_> = fs::read_dir(tmp.path()).expect("read").flatten().collect();
        assert!(left.len() == 1 && other.is_file());
    }

    /// Some players share their worlds between instances with links.
    #[test]
    fn what_a_link_leads_to_stays() {
        let tmp = tempfile::tempdir().expect("temp dir");
        let [worlds, instance] = ["worlds", "instance"].map(|name| tmp.path().join(name));
        for folder in [&worlds, &instance] {
            fs::create_dir(folder).expect("folder");
        }
        let (world, link) = (worlds.join("level.dat"), instance.join("saves"));
        fs::write(&world, "world").expect("write");
        for deleted in [&link, &instance] {
            #[cfg(windows)]
            junction::create(&worlds, &link).expect("link");
            #[cfg(unix)]
            std::os::unix::fs::symlink(&worlds, &link).expect("link");
            assert!(link.join("level.dat").is_file());
            delete(slice::from_ref(deleted), Deletion::Final).expect("delete");
            assert!(deleted.symlink_metadata().is_err() && world.is_file());
        }
    }
}
