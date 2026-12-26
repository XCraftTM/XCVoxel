//! Work on files that may be cut off half way: cancelled by the user, or by a power failure.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};
use std::{fs, io, thread};

use xcvoxel_core::InstanceRecord;

use crate::error::{AppError, AppResult};
use crate::launcher::Launcher;

/// Another program with the same data folder, such as the command line tool, may still work on
/// what is younger than this.
const ABANDONED_AFTER: Duration = Duration::from_secs(24 * 3600);

/// A folder that is deleted once nobody works in it any more, unless its work was finished.
///
/// Whoever writes into the folder keeps a clone, because work on other threads goes on for a
/// moment after it was cancelled.
#[derive(Debug, Clone)]
pub(crate) struct Unfinished(Arc<Folder>);

#[derive(Debug)]
struct Folder {
    path: PathBuf,
    /// Reminds the next start of the launcher to delete the folder.
    note: Option<PathBuf>,
    /// Where notes and folders for staging are. It goes with the last of them.
    shared: PathBuf,
    is_finished: AtomicBool,
}

impl Unfinished {
    pub fn path(&self) -> &Path {
        &self.0.path
    }

    /// Keep the folder.
    pub fn finish(&self) {
        self.0.is_finished.store(true, Ordering::Relaxed);
        remove_note(self.0.note.as_deref(), &self.0.shared);
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        if *self.is_finished.get_mut() {
            return;
        }
        let [path, shared] = [&mut self.path, &mut self.shared].map(std::mem::take);
        let note = self.note.take();
        let clean_up = move || {
            if delete(&path) {
                remove_note(note.as_deref(), &shared);
            }
        };
        clean_up();
        // Cancelled downloads let go of their files a little later, or even start one more.
        thread::spawn(move || {
            for wait in [300, 1000, 3000] {
                thread::sleep(Duration::from_millis(wait));
                clean_up();
            }
        });
    }
}

fn remove_note(note: Option<&Path>, shared: &Path) {
    if let Some(note) = note {
        let _ = fs::remove_file(note);
    }
    // Only works while nothing else is in it.
    let _ = fs::remove_dir(shared);
}

/// Returns whether the folder is gone.
fn delete(folder: &Path) -> bool {
    fs::remove_dir_all(folder).is_ok() || !folder.exists()
}

impl Launcher {
    /// Kept with the instances, so finished files only have to be renamed.
    fn unfinished_dir(&self) -> PathBuf {
        self.paths().instances_dir().join(".unfinished")
    }

    /// Make a note or a folder for staging.
    fn make_unfinished(
        &self,
        name: &str,
        make: impl Fn(&Path) -> io::Result<()>,
    ) -> AppResult<PathBuf> {
        let shared = self.unfinished_dir();
        let path = shared.join(name);
        let make = || fs::create_dir_all(&shared).and_then(|()| make(&path));
        // Work that ends at this very moment may take the folder away in between.
        make().or_else(|_| make()).map_err(AppError::io(&path))?;
        Ok(path)
    }

    /// A folder for files that are not where they belong yet.
    pub(crate) fn staging(&self) -> AppResult<Unfinished> {
        let name = uuid::Uuid::new_v4().to_string();
        let path = self.make_unfinished(&name, |path| fs::create_dir(path))?;
        Ok(self.unfinished(path, None))
    }

    /// Make the folder of a new instance, which has to be finished once the instance is saved.
    pub(crate) fn new_instance_dir(&self, record: &InstanceRecord) -> AppResult<Unfinished> {
        let note = self.make_unfinished(&record.slug, |path| fs::write(path, []))?;
        let folder = self.unfinished(self.instance_dir(record), Some(note));
        fs::create_dir_all(folder.path()).map_err(AppError::io(folder.path()))?;
        Ok(folder)
    }

    fn unfinished(&self, path: PathBuf, note: Option<PathBuf>) -> Unfinished {
        let (shared, is_finished) = (self.unfinished_dir(), AtomicBool::new(false));
        Unfinished(Arc::new(Folder { path, note, shared, is_finished }))
    }

    /// Delete what is left of work that was cut off. Call it on a worker thread.
    pub fn clean_up_unfinished(&self) {
        self.clean_up_older_than(SystemTime::now() - ABANDONED_AFTER);
    }

    fn clean_up_older_than(&self, limit: SystemTime) {
        let Ok(instances) = self.instances() else { return };
        let known: HashSet<OsString> =
            instances.into_iter().map(|instance| instance.slug.into()).collect();
        for entry in fs::read_dir(self.unfinished_dir()).into_iter().flatten().flatten() {
            let Ok(meta) = entry.metadata() else { continue };
            if meta.modified().is_ok_and(|at| at > limit) {
                continue;
            }
            if meta.is_dir() {
                delete(&entry.path());
                continue;
            }
            let name = entry.file_name();
            let folder = self.paths().instances_dir().join(&name);
            if known.contains(&name) || delete(&folder) {
                let _ = fs::remove_file(entry.path());
            }
        }
        let _ = fs::remove_dir(self.unfinished_dir());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instances::tests::{fabric, launcher};

    #[test]
    fn folders_go_with_the_last_one_who_uses_them() {
        let (_tmp, launcher) = launcher();
        let staging = launcher.staging().expect("staging");
        let (path, worker) = (staging.path().to_path_buf(), staging.clone());
        drop(staging);
        assert!(path.is_dir());
        drop(worker);
        assert!(!path.exists() && !launcher.unfinished_dir().exists());

        let record = launcher.new_record(fabric("A")).expect("record");
        let folder = launcher.new_instance_dir(&record).expect("folder");
        folder.finish();
        drop(folder);
        assert!(launcher.instance_dir(&record).is_dir());
        assert!(!launcher.unfinished_dir().exists());
    }

    #[test]
    fn only_folders_without_an_instance_are_cleaned_up() {
        let (_tmp, launcher) = launcher();
        let saved = launcher.create_instance(fabric("Saved")).expect("create");
        let lost = launcher.new_record(fabric("Lost")).expect("record");
        fs::create_dir_all(launcher.instance_dir(&lost)).expect("folder");
        fs::create_dir_all(launcher.unfinished_dir().join("staging")).expect("staging");
        for inst in [&saved, &lost] {
            fs::write(launcher.unfinished_dir().join(&inst.slug), []).expect("note");
        }

        launcher.clean_up_unfinished();
        assert!(launcher.instance_dir(&lost).is_dir());
        launcher.clean_up_older_than(SystemTime::now() + Duration::from_secs(60));
        assert!(launcher.instance_dir(&saved).is_dir());
        assert!(!launcher.instance_dir(&lost).exists());
        assert!(!launcher.unfinished_dir().exists());
    }
}
