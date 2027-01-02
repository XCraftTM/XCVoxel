//! Only one program works with the files of an instance at a time, and none while its game runs.
//!
//! There are two locks per instance, which end with the program that holds them: `<id>.change`
//! while files change, `<id>` while a game is being prepared or runs. A game goes on when the
//! program that started it ends, so `<id>.game` also says which processes there are. Only the
//! program that runs a game can start another one of the same instance.

use std::collections::HashSet;
use std::fs::{self, File, TryLockError};
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use xcvoxel_core::write_file_atomic;

use crate::error::{AppError, AppResult, blocking, blocking_while_wanted};
use crate::launcher::{Launcher, lock};

/// Keeps others from changing or starting an instance. Work on other threads goes on after it was
/// cancelled, so it keeps a clone.
#[derive(Clone)]
pub struct InstanceGuard {
    _held: Arc<Held>,
}

struct Held {
    launcher: Launcher,
    id: String,
    /// `None` on drives without locks, where only this program knows.
    file: Option<Locked>,
}

/// A file that is locked until this is dropped. Closing it would not be enough: a program that is
/// being started has all open files of this one for a moment, and their locks with them.
pub(crate) struct Locked(File);

impl Drop for Locked {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        // First for other programs, then for this one, which would find the file locked.
        self.file = None;
        lock(&self.launcher.inner.changing).remove(&self.id);
    }
}

/// Ids of the instances that other programs use at the moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsedElsewhere {
    /// Their games are being prepared or running.
    pub active: HashSet<String>,
    /// Their files are being changed.
    pub changing: HashSet<String>,
}

/// The process of a game. Numbers of processes are used again, so its start counts too.
#[derive(Serialize, Deserialize)]
struct GameProcess {
    pid: u32,
    start: String,
}

impl Launcher {
    /// Hold an instance while its files change. Fails if its game runs or something else changes
    /// it, in this program or another one. Whoever holds it must not call this again.
    pub fn hold(&self, instance_id: &str) -> AppResult<InstanceGuard> {
        let guard = self.hold_for_start(instance_id)?;
        if self.is_active(instance_id) {
            return Err(AppError::AlreadyRunning);
        }
        Ok(guard)
    }

    /// Hold several instances, or none of them.
    pub fn hold_all<'a>(
        &self,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> AppResult<Vec<InstanceGuard>> {
        ids.into_iter().map(|id| self.hold(id)).collect()
    }

    /// Run blocking work that changes an instance. `work` can ask whether somebody still waits
    /// for it; the instance is held until it really ended.
    pub async fn change<T: Send + 'static>(
        &self,
        instance_id: &str,
        work: impl FnOnce(&Self, &dyn Fn() -> bool) -> AppResult<T> + Send + 'static,
    ) -> AppResult<T> {
        self.change_held(self.hold(instance_id)?, work).await
    }

    /// Like [`Self::change`], for an instance that is held already.
    pub(crate) async fn change_held<T: Send + 'static>(
        &self,
        guard: InstanceGuard,
        work: impl FnOnce(&Self, &dyn Fn() -> bool) -> AppResult<T> + Send + 'static,
    ) -> AppResult<T> {
        let launcher = self.clone();
        blocking_while_wanted(move |is_wanted| {
            let _guard = guard;
            work(&launcher, is_wanted)
        })
        .await
    }

    /// Whether files of the instance are being changed, by any program.
    pub fn is_held(&self, instance_id: &str) -> bool {
        lock(&self.inner.changing).contains(instance_id)
            || is_locked(self.busy_file(instance_id, ".change"))
    }

    /// Whether a game is being prepared or running, no matter which program started it and
    /// whether that program still exists.
    pub fn is_active(&self, instance_id: &str) -> bool {
        self.is_own_game(instance_id)
            || is_locked(self.busy_file(instance_id, ""))
            || !self.processes(instance_id).is_empty()
    }

    /// Whether this program prepares or runs a game of the instance.
    fn is_own_game(&self, instance_id: &str) -> bool {
        lock(&self.inner.games).iter().any(|game| game.instance_id == instance_id)
    }

    /// Whether any program works with any instance.
    pub fn is_any_busy(&self) -> bool {
        // There is a file for each instance that was ever used, also for those not saved yet.
        let files = fs::read_dir(self.paths().cache_dir().join("running")).into_iter().flatten();
        let names = files.flatten().map(|file| file.file_name().to_string_lossy().into_owned());
        let mut ids = names.map(|name| name.split('.').next().unwrap_or_default().to_string());
        ids.any(|id| self.is_active(&id) || self.is_held(&id))
    }

    /// Instances that are used, but not by this program.
    pub async fn used_elsewhere(&self) -> AppResult<UsedElsewhere> {
        let launcher = self.clone();
        blocking(move || {
            let mut used = UsedElsewhere::default();
            for inst in launcher.instances()? {
                if launcher.is_active(&inst.id) && !launcher.is_own_game(&inst.id) {
                    used.active.insert(inst.id.clone());
                }
                if launcher.is_held(&inst.id) && !lock(&launcher.inner.changing).contains(&inst.id)
                {
                    used.changing.insert(inst.id);
                }
            }
            Ok(used)
        })
        .await
    }

    /// Like [`Self::hold`], but does not look for a running game.
    pub(crate) fn hold_for_start(&self, instance_id: &str) -> AppResult<InstanceGuard> {
        if !lock(&self.inner.changing).insert(instance_id.to_string()) {
            return Err(AppError::Busy);
        }
        // From here on, dropping it makes the place free again.
        let mut held = Held { launcher: self.clone(), id: instance_id.to_string(), file: None };
        held.file = self.lock_file(instance_id, ".change", AppError::Busy)?;
        Ok(InstanceGuard { _held: Arc::new(held) })
    }

    /// Mark the instance as active as long as the file is locked.
    pub(crate) fn take_mark(&self, instance_id: &str) -> AppResult<Option<Locked>> {
        self.lock_file(instance_id, "", AppError::AlreadyRunning)
    }

    /// Remember the process of a game for the case that this program ends before it.
    pub(crate) fn remember_process(&self, instance_id: &str, pid: u32) {
        let Some(start) = process_start(pid) else { return };
        // Games side by side write the same file.
        let _games = lock(&self.inner.games);
        let mut processes = self.processes(instance_id);
        processes.push(GameProcess { pid, start });
        self.save_processes(instance_id, &processes);
    }

    pub(crate) fn forget_process(&self, instance_id: &str, pid: u32) {
        let _games = lock(&self.inner.games);
        let mut processes = self.processes(instance_id);
        processes.retain(|game| game.pid != pid);
        self.save_processes(instance_id, &processes);
    }

    fn save_processes(&self, instance_id: &str, processes: &[GameProcess]) {
        let file = self.busy_file(instance_id, ".game");
        let lines: String =
            processes.iter().filter_map(|game| serde_json::to_string(game).ok()).collect();
        let _ = match lines.is_empty() {
            true => fs::remove_file(file).is_ok(),
            false => write_file_atomic(&file, lines.as_bytes()).is_ok(),
        };
    }

    /// Games that still run, also those that outlived the program that started them.
    fn processes(&self, instance_id: &str) -> Vec<GameProcess> {
        let raw = fs::read(self.busy_file(instance_id, ".game")).unwrap_or_default();
        let games = serde_json::Deserializer::from_slice(&raw).into_iter::<GameProcess>();
        games
            .map_while(Result::ok)
            .filter(|game| process_start(game.pid).is_some_and(|start| start == game.start))
            .collect()
    }

    fn busy_file(&self, instance_id: &str, ending: &str) -> PathBuf {
        self.paths().cache_dir().join("running").join(format!("{instance_id}{ending}"))
    }

    fn lock_file(&self, id: &str, ending: &str, taken: AppError) -> AppResult<Option<Locked>> {
        let path = self.busy_file(id, ending);
        let open = || {
            fs::create_dir_all(path.parent()?).ok()?;
            File::options().write(true).create(true).truncate(false).open(&path).ok()
        };
        let Some(file) = open() else {
            return Ok(None);
        };
        match file.try_lock() {
            Ok(()) => Ok(Some(Locked(file))),
            Err(TryLockError::WouldBlock) => Err(taken),
            // Some network drives have no locks.
            Err(TryLockError::Error(_)) => Ok(None),
        }
    }
}

fn is_locked(path: PathBuf) -> bool {
    let Ok(file) = File::open(path).map(Locked) else { return false };
    matches!(file.0.try_lock(), Err(TryLockError::WouldBlock))
}

/// Windows' exit code of processes that did not end yet.
#[cfg(windows)]
const STILL_ACTIVE: u32 = 259;

/// When a process started, in the words of the system. `None` if it does not run.
#[cfg(windows)]
fn process_start(pid: u32) -> Option<String> {
    use winsafe::{HPROCESS, co};

    let process = HPROCESS::OpenProcess(co::PROCESS::QUERY_LIMITED_INFORMATION, false, pid).ok()?;
    // Processes that ended can still be opened as long as somebody else holds them.
    if process.GetExitCodeProcess().ok()? != STILL_ACTIVE {
        return None;
    }
    let (start, ..) = process.GetProcessTimes().ok()?;
    Some(format!("{}-{}", start.dwHighDateTime, start.dwLowDateTime))
}

#[cfg(target_os = "linux")]
fn process_start(pid: u32) -> Option<String> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name in brackets may contain anything. After it come the state and other numbers.
    let mut fields = stat.rsplit_once(')')?.1.split_whitespace();
    let is_dead = matches!(fields.next()?, "Z" | "X");
    fields.nth(18).filter(|_| !is_dead).map(str::to_string)
}

#[cfg(not(any(windows, target_os = "linux")))]
fn process_start(pid: u32) -> Option<String> {
    let args = ["-o", "stat=,lstart=", "-p", &pid.to_string()];
    let output = std::process::Command::new("/bin/ps").args(args).output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let (state, start) = text.trim().split_once(char::is_whitespace)?;
    (!state.starts_with('Z')).then(|| start.trim().to_string())
}

#[cfg(test)]
mod tests {
    use xcvoxel_core::LauncherPaths;

    use super::*;

    fn two_programs() -> (tempfile::TempDir, [Launcher; 2]) {
        let folder = tempfile::tempdir().expect("folder");
        let open = || Launcher::open(LauncherPaths::from_root(folder.path(), false));
        let programs = [open().expect("open"), open().expect("open twice")];
        (folder, programs)
    }

    #[test]
    fn an_instance_runs_only_once_across_programs() {
        let (_folder, [window, assistant]) = two_programs();
        let mark = window.take_mark("one").expect("free");
        assert!(mark.is_some());
        assert!(assistant.is_active("one"));
        assert!(!assistant.is_active("two"));
        assert!(matches!(assistant.take_mark("one"), Err(AppError::AlreadyRunning)));
        assert!(matches!(assistant.hold("one"), Err(AppError::AlreadyRunning)));
        assert!(!assistant.is_held("one"), "a refused change leaves nothing behind");
        assert!(!assistant.stop("one"), "only the program that started it can end it");
        drop(mark);
        assert!(!assistant.is_active("one"));
        assert!(assistant.take_mark("one").expect("free again").is_some());
    }

    #[test]
    fn only_one_change_at_a_time() {
        let (_folder, [window, assistant]) = two_programs();
        let guard = window.hold("one").expect("free");
        let clone = guard.clone();
        for program in [&window, &assistant] {
            assert!(matches!(program.hold("one"), Err(AppError::Busy)));
            assert!(program.is_held("one") && !program.is_active("one"));
        }
        assert!(assistant.is_any_busy(), "although `one` is not in the library");
        assert!(assistant.hold_all(["two", "one"]).is_err());
        drop(assistant.hold("two").expect("not held by the attempt before"));
        drop(guard);
        assert!(assistant.is_held("one"), "a thread still works");
        drop(clone);
        assistant.hold("one").expect("free again");
    }

    #[test]
    fn a_program_that_starts_meanwhile_keeps_nothing_locked() {
        let (_folder, [window, _]) = two_programs();
        let guard = window.hold("one").expect("free");
        let mark = window.take_mark("two").expect("free");
        let inherit = |locked: &Locked| locked.0.try_clone().expect("another handle");
        let inherited = [&guard._held.file, &mark].map(|file| file.as_ref().map(inherit));
        drop((guard, mark));
        window.hold_all(["one", "two"]).expect("free again");
        drop(inherited);
    }

    #[tokio::test]
    async fn only_what_others_use_counts_as_used_elsewhere() {
        let (_folder, [window, assistant]) = two_programs();
        let new = || crate::instances::tests::fabric("Test");
        let [one, two] = [(); 2].map(|()| window.create_instance(new()).expect("create").id);
        let _guard = window.hold(&one).expect("free");
        let _mark = window.take_mark(&two).expect("free");
        let used = assistant.used_elsewhere().await.expect("look");
        assert_eq!(used.changing, HashSet::from([one.clone()]));
        assert_eq!(used.active, HashSet::from([two]));
        let used = window.used_elsewhere().await.expect("look");
        assert!(used.changing.is_empty(), "this program does it itself");
    }

    #[test]
    fn games_stay_active_without_the_program_that_started_them() {
        let (_folder, [window, assistant]) = two_programs();
        window.remember_process("one", std::process::id());
        assert!(assistant.is_active("one"));
        assert!(matches!(assistant.hold("one"), Err(AppError::AlreadyRunning)));

        let other = GameProcess { pid: std::process::id(), start: "earlier".into() };
        let raw = serde_json::to_vec(&other).expect("json");
        fs::write(window.busy_file("one", ".game"), raw).expect("write");
        assert!(!assistant.is_active("one"), "another process has the number now");
        window.forget_process("one", other.pid);
    }

    #[test]
    fn an_instance_is_active_until_its_last_game_ended() {
        let (_folder, [window, assistant]) = two_programs();
        let mut sleeper = std::process::Command::new(if cfg!(windows) { "ping" } else { "sleep" })
            .args(if cfg!(windows) { &["-n", "60", "127.0.0.1"][..] } else { &["60"] })
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("start");
        window.remember_process("one", std::process::id());
        window.remember_process("one", sleeper.id());
        window.forget_process("one", std::process::id());
        assert!(assistant.is_active("one"), "the second game goes on");
        window.forget_process("one", sleeper.id());
        assert!(!assistant.is_active("one"));
        sleeper.kill().expect("end");
        sleeper.wait().expect("ended");
    }
}
