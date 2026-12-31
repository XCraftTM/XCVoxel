//! Starting and stopping games.

use std::fs::File;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use futures_util::future::join_all;
use serde_json::json;
use tokio::sync::{mpsc, oneshot};
use tracing::warn;
use xcvoxel_auth::AuthError;
use xcvoxel_core::{InstanceRecord, LoaderKind};
use xcvoxel_launch::{
    LaunchEvent, LogStream, PrepareConfig, PreparedLaunch, QuickPlay, RunningInstanceHandle,
    client_file, install_dev_build, prepare_instance, pull_profile, push_profile,
    start_prepared_instance,
};
use xcvoxel_net::DownloadProgress;

use crate::error::{AppError, AppResult, blocking};
use crate::launcher::{Launcher, lock};

/// How long plugins may work on the end of a game before the launcher goes on.
const PLUGINS_WORK: Duration = Duration::from_secs(3);

/// Tells one start of an instance from the next.
static NEXT_START: AtomicU64 = AtomicU64::new(0);

pub(crate) struct Game {
    start: u64,
    state: GameState,
    /// Keeps other programs from starting the same instance.
    _mark: Option<File>,
}

enum GameState {
    Preparing(Option<oneshot::Sender<()>>),
    Running(RunningInstanceHandle),
}

#[derive(Debug, Clone)]
pub struct LaunchRequest {
    pub instance_id: String,
    pub quick_play: Option<QuickPlay>,
    /// `None` for the active account.
    pub account_id: Option<String>,
}

impl LaunchRequest {
    pub fn new(instance_id: impl Into<String>) -> Self {
        Self { instance_id: instance_id.into(), quick_play: None, account_id: None }
    }
}

/// Frees the instance when the launch ends in any way.
struct Slot<'a> {
    launcher: &'a Launcher,
    id: &'a str,
    start: u64,
}

impl Slot<'_> {
    fn free(&self) {
        let mut games = lock(&self.launcher.inner.games);
        // The instance may have been started again already.
        if games.get(self.id).is_some_and(|game| game.start == self.start) {
            games.remove(self.id);
        }
    }
}

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.free();
    }
}

impl Launcher {
    /// Whether any game is being prepared or running.
    pub fn has_games(&self) -> bool {
        !lock(&self.inner.games).is_empty()
    }

    /// Cancel the preparation, or end the running game. Returns whether this program started it.
    pub fn stop(&self, instance_id: &str) -> bool {
        let mut games = lock(&self.inner.games);
        let Some(game) = games.get_mut(instance_id) else {
            return false;
        };
        match &mut game.state {
            GameState::Preparing(cancel) => {
                if let Some(cancel) = cancel.take() {
                    let _ = cancel.send(());
                }
            }
            GameState::Running(handle) => handle.kill(),
        }
        true
    }

    /// Prepare and start a game. Returns after it was closed.
    pub async fn launch<E>(&self, request: LaunchRequest, on_event: E) -> AppResult<()>
    where
        E: Fn(LaunchEvent) + Send + Sync + Clone + 'static,
    {
        let inst = self.instance(&request.instance_id)?;
        let (cancel_tx, mut cancelled) = oneshot::channel();
        let start = NEXT_START.fetch_add(1, Ordering::Relaxed);
        {
            // Only until the mark is set: whoever wants to change files later finds that.
            let _guard = self.hold(&inst.id)?;
            let mark = self.take_mark(&inst.id)?;
            let state = GameState::Preparing(Some(cancel_tx));
            let game = Game { start, state, _mark: mark };
            lock(&self.inner.games).insert(inst.id.clone(), game);
        }
        let slot = Slot { launcher: self, id: &inst.id, start };
        // The sign-in is checked right before the start, but nothing is downloaded without one.
        if self.accounts().active_account()?.is_none() {
            return Err(AuthError::NoActiveAccount.into());
        }

        let settings = self.settings(&inst)?;
        let sync_target = self.resolve_instance_sync(&settings)?;
        let mut started = false;
        let config = self.config();
        let (tx, mut events) = mpsc::unbounded_channel();
        let starting = async {
            let target = sync_target.clone();
            let prepared =
                self.prepare(&inst, &request, &settings, target, false, &on_event).await?;
            let http = self.net().raw_client();
            let accounts = self.accounts();
            let preferred_account = request.account_id.as_deref().or_else(|| {
                let bound = settings.account_id.as_deref()?;
                let known = accounts.list_accounts().ok()?;
                known.iter().any(|acc| acc.id == bound).then_some(bound)
            });
            let auth = accounts.resolve_launch_auth(&http, preferred_account).await?;
            AppResult::Ok(start_prepared_instance(prepared, auth, tx).await?)
        };
        let mut handle = tokio::select! {
            // First, so that nothing starts once the user cancelled it.
            biased;
            _ = &mut cancelled => return Err(AppError::Cancelled),
            handle = starting => handle?,
        };
        if let Some(game) = lock(&self.inner.games).get_mut(&inst.id) {
            // Cancelled at the very moment the game started.
            if matches!(game.state, GameState::Preparing(None)) {
                handle.kill();
            }
            game.state = GameState::Running(handle);
        }

        while let Some(event) = events.recv().await {
            match &event {
                LaunchEvent::Started { pid, .. } => {
                    started = true;
                    if let Some(pid) = pid {
                        self.remember_process(&inst.id, *pid);
                    }
                    self.tell_plugins("gameStarted", &inst, json!({}));
                }
                LaunchEvent::Exited {
                    exit_code,
                    started_at,
                    ended_at,
                    duration_secs,
                    crash_hint,
                    killed,
                } => {
                    self.forget_process(&inst.id);
                    // Without a record, a game still counts as played last.
                    let since = if config.playtime.record { *started_at } else { *ended_at };
                    let saved =
                        self.db().record_play_session(&inst.id, since, *ended_at, *exit_code);
                    if let Err(err) = saved {
                        warn!(%err, "could not save the play time");
                    }
                    if let Some((profile_dir, profile)) = sync_target.clone().filter(|_| started) {
                        let instance_dir = self.instance_dir(&inst);
                        let game_dir = self.game_dir(&inst);
                        let pushed = blocking(move || {
                            Ok(push_profile(&profile_dir, &instance_dir, &game_dir, &profile)?)
                        })
                        .await;
                        match pushed {
                            Ok(report) if report.problems.is_empty() => {}
                            Ok(report) => {
                                warn!(problems = ?report.problems, "could not share all settings");
                            }
                            Err(err) => warn!(%err, "could not share the game's settings"),
                        }
                    }
                    let crashed =
                        !killed && (crash_hint.is_some() || exit_code.is_some_and(|c| c != 0));
                    if !crashed && !killed {
                        let (launcher, inst, secs) = (self.clone(), inst.clone(), *duration_secs);
                        let remember = move || {
                            launcher.remember_good_mods(&inst, secs);
                            Ok(())
                        };
                        let _ = blocking(remember).await;
                    }
                    let more = json!({ "seconds": duration_secs, "crashed": crashed });
                    let told = join_all(self.tell_plugins("gameStopped", &inst, more));
                    // The launcher may end with the game, and their work with it.
                    let _ = tokio::time::timeout(PLUGINS_WORK, told).await;
                    // Free the instance first: whoever hears of the end may start it again.
                    slot.free();
                }
                _ => {}
            }
            on_event(event);
        }
        Ok(())
    }

    /// Whether the game of an instance was loaded before, so it starts without the internet.
    pub fn is_loaded(&self, inst: &InstanceRecord) -> bool {
        client_file(self.paths(), &inst.mc_version).is_ok_and(|file| file.is_file())
    }

    /// Load everything an instance needs, so it also starts without the internet.
    pub async fn load_files<P>(&self, inst: &InstanceRecord, on_progress: P) -> AppResult<()>
    where
        P: Fn(DownloadProgress) + Send + Sync + Clone + 'static,
    {
        let on_event = move |event| {
            if let LaunchEvent::DownloadProgress(progress) = event {
                on_progress(progress);
            }
        };
        let (request, settings) = (LaunchRequest::new(&inst.id), self.settings(inst)?);
        self.prepare(inst, &request, &settings, None, false, &on_event).await.map(drop)
    }

    /// Re-verify and re-download any missing or corrupted Minecraft, library, native, loader,
    /// and asset files for `inst`.
    pub async fn repair_instance<P>(&self, inst: &InstanceRecord, on_progress: P) -> AppResult<()>
    where
        P: Fn(DownloadProgress) + Send + Sync + Clone + 'static,
    {
        let _guard = self.hold(&inst.id)?;
        let on_event = move |event| {
            if let LaunchEvent::DownloadProgress(progress) = event {
                on_progress(progress);
            }
        };
        let (request, settings) = (LaunchRequest::new(&inst.id), self.settings(inst)?);
        self.prepare(inst, &request, &settings, None, true, &on_event).await.map(drop)
    }

    async fn prepare<E>(
        &self,
        inst: &InstanceRecord,
        request: &LaunchRequest,
        settings: &xcvoxel_instance::InstanceSettings,
        sync_target: Option<(PathBuf, xcvoxel_core::SyncProfile)>,
        repair: bool,
        on_event: &E,
    ) -> AppResult<PreparedLaunch>
    where
        E: Fn(LaunchEvent) + Send + Sync + Clone + 'static,
    {
        let instance_dir = self.instance_dir(inst);
        let game_dir = self.game_dir(inst);
        let is_modded = inst.loader != LoaderKind::Vanilla;
        let use_hardlinks = self.config().use_hardlinks;
        let project = settings.dev_project.clone();
        let tell = on_event.clone();
        blocking(move || {
            if let Some((profile_dir, profile)) = sync_target {
                let pulled = pull_profile(
                    &profile_dir,
                    &instance_dir,
                    &game_dir,
                    &profile,
                    is_modded,
                    use_hardlinks,
                );
                // The game is worth more than its shared settings.
                let problems =
                    pulled.map_or_else(|err| vec![err.to_string()], |report| report.problems);
                for problem in problems {
                    warn!(problem, "could not take over shared settings");
                    let line = format!("Some shared settings could not be used: {problem}");
                    tell(LaunchEvent::LogLine { stream: LogStream::Launcher, line });
                }
            }
            if let Some(project) = project {
                install_dev_build(&project, &game_dir)?;
            }
            Ok(())
        })
        .await?;
        let launcher_cfg = self.config();
        let proxy_password = if launcher_cfg.proxy.apply_to_minecraft {
            self.proxy_password().ok().flatten()
        } else {
            None
        };
        let config = PrepareConfig {
            instance: inst.clone(),
            settings: settings.clone(),
            launcher: launcher_cfg,
            paths: self.paths().clone(),
            quick_play: request.quick_play.clone(),
            proxy_password,
            repair,
        };
        let progress = on_event.clone();
        let prepared = prepare_instance(
            self.net(),
            &config,
            |stage| on_event(LaunchEvent::StageChanged(stage)),
            move |done| progress(LaunchEvent::DownloadProgress(done)),
        )
        .await?;
        Ok(prepared)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instances;

    #[tokio::test]
    async fn nothing_starts_without_an_account() {
        let (_tmp, launcher) = instances::tests::launcher();
        let inst = launcher.create_instance(instances::tests::fabric("Test")).expect("create");
        let started = launcher.launch(LaunchRequest::new(&inst.id), |event| panic!("{event:?}"));
        let refused = started.await;
        assert!(matches!(refused, Err(AppError::Auth(AuthError::NoActiveAccount))), "{refused:?}");
        assert!(!launcher.is_active(&inst.id));
    }
}
