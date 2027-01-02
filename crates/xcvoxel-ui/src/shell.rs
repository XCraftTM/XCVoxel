use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::component::color_picker::{ColorPickerEvent, ColorPickerState};
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::{WindowExt as _, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, AsyncApp, ClickEvent, ClipboardItem, Context, Entity, ExternalPaths, FocusHandle,
    KeyDownEvent, MouseButton, MouseDownEvent, NavigationDirection, PlatformInput, ScrollEvent,
    SharedString, Subscription, Task, WeakEntity, Window, WindowVisibility, div,
};
use tokio::sync::mpsc;
use tokio::sync::watch;
use xcvoxel_app::{
    AppError, AppResult, Assistant, ConflictChoice, Deletion, DeviceSyncConfig, DroppedItem,
    DuplicateOptions, LaunchRequest, Launcher, OpenTarget, ShortcutPlace, StoreLinks, SyncConflict,
    classify_drop, generate_passphrase, in_terminals,
};
use xcvoxel_auth::{AuthError, BrowserCallbackPage};
use xcvoxel_core::{
    ContentType, DEFAULT_SYNC_PROFILE_ID, InstanceRecord, LoaderKind, LocalSyncConfig, ProxyConfig,
    ProxyKind, ScreenshotUploadConfig, ScreenshotUploadKind, SurfaceStyle, ThemeOverrides,
    ThemeRegistry, TrayMode, UpdateChannel, normalize_game_path, unix_now,
};
use xcvoxel_launch::{LaunchEvent, LaunchStage, LogStream, QuickPlay};
use xcvoxel_net::DownloadProgress;

use crate::assets::{instance_picture, reload_pictures};
use crate::backend::{self, ProgressSender};
use crate::chrome;
use crate::dialogs;
use crate::dialogs::install::Wanted;
use crate::keys::{
    FocusSearch, GoBack, GoForward, KEY_CONTEXT, NewInstance, OpenDiscover, OpenDownloads,
    OpenLibrary, OpenPalette, OpenScreenshots, OpenSettings, OpenSkins,
};
use crate::main_window::{self, Closing};
use crate::middle_scroll::MiddleScroll;
use crate::motion;
use crate::reorder::Reorder;
use crate::smooth_scroll::smooth_wheel;
use crate::state::{
    Browse, FocusTarget, InstanceRunState, InstanceTab, LauncherState, Notice, NoticeKind, Page,
    SettingsSection, TaskKind, UpdateCheck,
};
use crate::theme_bridge::{apply_theme, hsla_to_hex, parse_hsla};
use crate::views::game_options::GameOptionsView;
use crate::views::instance_actions::place_label;
use crate::views::settings::Recording;
use crate::views::{self, PageHost};
use crate::web_image;

/// Pause between two updates of the interface while something reports all the time.
const UPDATE_PAUSE: Duration = Duration::from_millis(60);
/// How often texts about the time are drawn again. They only show minutes.
const CLOCK: Duration = Duration::from_secs(20);
/// How often to look for changes other programs made.
const OTHER_PROGRAMS: Duration = Duration::from_secs(2);
/// A bit longer than dialogs take to fade out.
const DIALOG_FADES: Duration = Duration::from_millis(300);
/// Pause before writing slider-driven theme color edits or window resizes to disk.
const SAVE_COLOR_DELAY: Duration = Duration::from_millis(250);
/// Grace period while the OS completes an asynchronous initial maximize on window open.
const INITIAL_MAXIMIZE_GRACE: Duration = Duration::from_millis(500);
/// How often to look for launcher updates while the window stays open.
const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(6 * 3600);

/// Work the user started that goes on when its page is closed.
struct RunningJob {
    kind: TaskKind,
    /// Dropping it cancels the work.
    _task: Task<()>,
}

pub struct Job {
    pub kind: TaskKind,
    /// Instances whose files are changed.
    pub instances: Vec<String>,
    /// Projects that are installed, as `(store id, project id)`.
    pub projects: Vec<(String, String)>,
    /// Title of the message when it fails.
    pub error_title: SharedString,
}

/// Root view of the launcher window. It stays the same as long as the launcher runs, so jobs go on
/// while the window is closed. What belongs to a window is made again in [`Self::move_to`].
pub struct XcVoxelShell {
    pub state: LauncherState,
    pub search_input: Entity<InputState>,
    /// Custom color pickers for appearance settings.
    pub accent_picker: Entity<ColorPickerState>,
    pub surface_picker: Entity<ColorPickerState>,
    /// Inline inputs for zero-dialog cross-device sync setup.
    pub sync_webdav_url: Entity<InputState>,
    pub sync_webdav_user: Entity<InputState>,
    pub sync_webdav_pass: Entity<InputState>,
    pub sync_passphrase: Entity<InputState>,
    /// Inputs for global network proxy settings, which only apply once they are saved.
    pub proxy_kind: ProxyKind,
    pub proxy_host: Entity<InputState>,
    pub proxy_port: Entity<InputState>,
    pub proxy_user: Entity<InputState>,
    pub proxy_pass: Entity<InputState>,
    pub upload_endpoint: Entity<InputState>,
    pub upload_field: Entity<InputState>,
    pub upload_json_path: Entity<InputState>,
    pub upload_header: Entity<InputState>,
    pub upload_secret: Entity<InputState>,
    /// Options that apply to all games.
    pub game_options: Entity<GameOptionsView>,
    /// Page that was drawn last, where it is among all that were opened, and the side it came from.
    drawn: Option<(Page, usize, f32)>,
    /// Side from which the open page of the setup came.
    pub setup_side: f32,
    pub downloads_open: bool,
    /// Where the library page started in the window when it was drawn last.
    pub library_top: Rc<Cell<f32>>,
    pub instance_order: Reorder,
    pub group_order: Reorder,
    pub store_order: Reorder,
    /// Set while the next keys are meant for a shortcut.
    pub recording: Option<Recording>,
    pages: Entity<PageHost>,
    middle_scroll: Entity<MiddleScroll>,
    jobs: Vec<RunningJob>,
    next_job: u64,
    login: Option<Task<()>>,
    save_config_soon: Option<Task<()>>,
    awaiting_initial_maximize: Option<Instant>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl XcVoxelShell {
    pub fn new(state: LauncherState, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(state.t("library.search"))
                .default_value(state.search.clone())
        });
        let active = state.active_theme();
        let accent_color = parse_hsla(&active.colors.accent_aqua);
        let surface_color = parse_hsla(&active.colors.bg_base);
        let accent_picker =
            cx.new(|cx| ColorPickerState::new(window, cx).default_value(accent_color));
        let surface_picker =
            cx.new(|cx| ColorPickerState::new(window, cx).default_value(surface_color));
        let sync_webdav_url =
            cx.new(|cx| InputState::new(window, cx).placeholder("https://cloud.example.org/dav"));
        let sync_webdav_user =
            cx.new(|cx| InputState::new(window, cx).placeholder(state.t("sync.webdav_user")));
        let sync_webdav_pass = cx.new(|cx| {
            InputState::new(window, cx).placeholder(state.t("sync.webdav_pass")).masked(true)
        });
        let sync_passphrase = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(state.t("sync.passphrase_placeholder"))
                .masked(true)
        });
        let proxy_host = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(state.t("proxy.host_placeholder"))
                .default_value(state.config.proxy.host.clone())
        });
        let proxy_port = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("8080")
                .default_value(state.config.proxy.port.to_string())
        });
        let proxy_user = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(state.t("proxy.username"))
                .default_value(state.config.proxy.username.clone())
        });
        let proxy_pass = cx.new(|cx| {
            InputState::new(window, cx).placeholder(state.t("proxy.password")).masked(true)
        });
        let upload_cfg = &state.config.screenshot_upload;
        let upload_endpoint = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://upload.example.org/api/upload")
                .default_value(upload_cfg.endpoint_url.clone())
        });
        let upload_field = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("file")
                .default_value(upload_cfg.field_name.clone())
        });
        let upload_json_path = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("url")
                .default_value(upload_cfg.response_json_path.clone())
        });
        let upload_header = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Authorization")
                .default_value(upload_cfg.auth_header_name.clone())
        });
        let upload_secret = cx.new(|cx| {
            InputState::new(window, cx).placeholder(state.t("upload.secret")).masked(true)
        });
        let (shell, automatic) = (cx.entity(), state.t("settings.window_auto"));
        let game_options = cx.new(|cx| GameOptionsView::new(shell, automatic, None, window, cx));

        let subscriptions = vec![
            cx.subscribe(&search_input, |this, input, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.state.search = input.read(cx).value().to_string();
                    cx.notify();
                }
            }),
            cx.subscribe_in(
                &accent_picker,
                window,
                |this, _, event: &ColorPickerEvent, window, cx| {
                    let ColorPickerEvent::Change(Some(color)) = event else {
                        return;
                    };
                    let hex = hsla_to_hex(*color);
                    let base_accent =
                        &this.state.themes.get(&this.state.config.theme_id).colors.accent_aqua;
                    this.state.config.theme_colors.accent =
                        (!hex.eq_ignore_ascii_case(base_accent)).then_some(hex);
                    this.preview_appearance(window, cx);
                },
            ),
            cx.subscribe_in(
                &surface_picker,
                window,
                |this, _, event: &ColorPickerEvent, window, cx| {
                    let ColorPickerEvent::Change(Some(color)) = event else {
                        return;
                    };
                    this.state.config.theme_colors.surface_style = SurfaceStyle::Custom;
                    this.state.config.theme_colors.surface = Some(hsla_to_hex(*color));
                    this.preview_appearance(window, cx);
                },
            ),
            cx.on_focus_lost(window, Self::take_focus),
            // Files and instances may have been changed by other programs meanwhile.
            cx.observe_window_activation(window, |this, window, cx| {
                if window.is_window_active() {
                    this.refresh(cx);
                }
            }),
            cx.observe_window_bounds(window, |this, window, cx| {
                this.remember_window_bounds(window, cx);
            }),
        ];
        let entity = cx.entity();
        let this = entity.downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |shell, cx| shell.may_close(Closing::Closed, window, cx))
                .unwrap_or(true)
        });
        let awaiting_initial_maximize =
            (state.config.window.maximized && !window.is_maximized()).then(Instant::now);
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            proxy_kind: state.config.proxy.kind,
            state,
            search_input,
            accent_picker,
            surface_picker,
            sync_webdav_url,
            sync_webdav_user,
            sync_webdav_pass,
            sync_passphrase,
            proxy_host,
            proxy_port,
            proxy_user,
            proxy_pass,
            upload_endpoint,
            upload_field,
            upload_json_path,
            upload_header,
            upload_secret,
            game_options,
            drawn: None,
            setup_side: 1.0,
            downloads_open: false,
            library_top: Rc::default(),
            instance_order: Reorder::new("instances"),
            group_order: Reorder::new("groups"),
            store_order: Reorder::new("stores"),
            recording: None,
            pages: cx.new(|_| PageHost::new(entity)),
            middle_scroll: cx.new(|cx| MiddleScroll::new(window, cx)),
            jobs: Vec::new(),
            next_job: 0,
            login: None,
            save_config_soon: None,
            awaiting_initial_maximize,
            focus,
            _subscriptions: subscriptions,
        }
    }

    /// Belong to a new window from now on. The old one may be gone already.
    pub fn move_to(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.flush_pending_config();
        let empty = LauncherState::empty(backend::launcher(cx));
        let state = std::mem::replace(&mut self.state, empty);
        *self = Self {
            jobs: std::mem::take(&mut self.jobs),
            next_job: self.next_job,
            login: self.login.take(),
            ..Self::new(state, window, cx)
        };
    }

    /// Everything that happens once when the launcher starts.
    pub fn start(&mut self, cx: &mut Context<Self>) {
        self.watch_connection(cx);
        self.watch_clock(cx);
        self.watch_other_programs(cx);
        self.watch_updates(cx);
        self.load_minecraft_versions(cx);
        self.scan_java(cx);
        let clean_up = |launcher: Launcher| {
            launcher.clean_web_images();
            launcher.clean_up_updates();
            launcher.clean_up_unfinished();
            launcher.clean_up_downloads();
        };
        backend::run_blocking(cx, clean_up, |shell, (), cx| {
            if shell.state.config.look_for_updates
                && shell.state.update_check == UpdateCheck::NotYet
            {
                shell.look_for_update(cx);
            }
            if shell.state.device_sync.is_configured() && shell.state.device_sync.auto_sync {
                shell.run_device_sync(false, cx);
            }
        })
        .detach();
        self.read_store_links(cx);
        self.draw_missing_pictures(cx);
    }

    /// Icons made of the game's pictures can only be drawn once its file is there.
    pub fn draw_missing_pictures(&mut self, cx: &mut Context<Self>) {
        let draw = |launcher: Launcher| launcher.draw_missing_pictures();
        backend::run_blocking(cx, draw, |_, drawn, cx| reload_pictures(&drawn, cx)).detach();
    }

    /// Record whether the window is maximized and (only when not maximized) its current size.
    pub fn remember_window_bounds(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !main_window::is_main(window, cx)
            || window.visibility() == WindowVisibility::Hidden
            || window.is_fullscreen()
        {
            return;
        }
        let maximized = window.is_maximized();
        if let Some(started) = self.awaiting_initial_maximize {
            if maximized {
                self.awaiting_initial_maximize = None;
            } else if started.elapsed() < INITIAL_MAXIMIZE_GRACE {
                return;
            } else {
                self.awaiting_initial_maximize = None;
            }
        }
        let size = window.viewport_size();
        let width = size.width.as_f32().round().max(0.0) as u32;
        let height = size.height.as_f32().round().max(0.0) as u32;
        if self.state.config.window.record(maximized, width, height) {
            self.schedule_config_save(cx);
        }
    }

    /// Immediately write any debounced configuration changes to disk.
    pub fn flush_pending_config(&mut self) {
        if self.save_config_soon.take().is_some() {
            self.state.save_config();
        }
    }

    fn schedule_config_save(&mut self, cx: &mut Context<Self>) {
        self.save_config_soon = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_COLOR_DELAY).await;
            let _ = this.update(cx, |shell, _| {
                shell.save_config_soon = None;
                shell.state.save_config();
            });
        }));
    }

    /// Whether the window may close now. If the launcher ends with it and unfinished work would be
    /// lost, ask first.
    pub fn may_close(
        &mut self,
        closing: Closing,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.remember_window_bounds(window, cx);
        self.flush_pending_config();
        let ends = main_window::ends_with_window(closing, self.state.config.tray_mode);
        if !ends || !self.has_jobs() {
            main_window::set_closing(closing, cx);
            return true;
        }
        let texts = ["close.title", "close.body", "close.confirm", "close.keep"];
        let [title, body, ok, cancel] = texts.map(|key| self.state.t(key));
        let shell = cx.entity();
        window.defer(cx, move |window, cx| {
            let close = move |window: &mut Window, cx: &mut App| {
                // The launcher may still stay for a game.
                shell.update(cx, |shell, _| {
                    for job in shell.jobs.drain(..) {
                        shell.state.drop_task(&job.kind);
                    }
                });
                main_window::set_closing(closing, cx);
                window.remove_window();
            };
            dialogs::confirm(title, body, ok, cancel, close, window, cx);
        });
        false
    }

    /// Open what the command line, a link or a file asks for.
    pub fn open_targets(
        &mut self,
        targets: Vec<OpenTarget>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for target in targets {
            let shell = cx.entity();
            match target {
                OpenTarget::Pack(source) => window.defer(cx, move |window, cx| {
                    dialogs::modpack::open_file(&shell, source, window, cx);
                }),
                OpenTarget::Plugin(path) => window.defer(cx, move |window, cx| {
                    dialogs::plugin::open_file(&shell, &path, window, cx);
                }),
                OpenTarget::Store(address) => {
                    self.open_page(Page::Settings(SettingsSection::Stores), cx);
                    window.defer(cx, move |window, cx| {
                        dialogs::store::open(&shell, &address, window, cx);
                    });
                }
                OpenTarget::Project { store_id, project_id, version_id } => {
                    self.open_project((store_id.clone(), project_id.clone()), cx);
                    let is_set_up = backend::launcher(cx).registry().get(&store_id).is_ok();
                    if let Some(version_id) = version_id.filter(|_| is_set_up) {
                        self.offer_version([store_id, project_id, version_id], window, cx);
                    }
                }
            }
        }
    }

    /// Start a game from outside of the window. Returns its instance, or `None` if the window has
    /// to show why it does not start.
    pub fn start_game(
        &mut self,
        name: &str,
        quick_play: Option<QuickPlay>,
        cx: &mut Context<Self>,
    ) -> Option<InstanceRecord> {
        cx.notify();
        let inst = match backend::launcher(cx).find_instance(name) {
            Ok(inst) => inst,
            Err(err) => {
                self.state.notify_error("notice.launch_impossible", &err);
                return None;
            }
        };
        if self.state.is_active(&inst.id) || self.state.is_changing(&inst.id) {
            self.open_instance_default(&inst.id, cx);
            return None;
        }
        let request = LaunchRequest { quick_play, ..LaunchRequest::new(&inst.id) };
        self.play(request, cx).then_some(inst)
    }

    /// Ask where to install a version whose link was opened.
    fn offer_version(
        &mut self,
        [store, project, version]: [String; 3],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let launcher = backend::launcher(cx);
        let work = async move {
            let registry = launcher.registry();
            let store = registry.get(&store)?;
            let project = store.project(&project).await?.summary;
            let version = store.version(&project.id, project.content_type, &version).await?;
            AppResult::Ok(Wanted::version(project, version))
        };
        backend::run_in(window, cx, work, |shell: &mut Self, wanted, window, cx| match wanted {
            Ok(wanted) => {
                let shell = cx.entity();
                window.defer(cx, move |window, cx| {
                    dialogs::install::start(&shell, wanted, None, window, cx);
                });
            }
            Err(err) => shell.state.notify_error("project.failed", &err),
        })
        .detach();
    }

    // -------------------------------------------------------------------------
    // Navigation
    // -------------------------------------------------------------------------

    pub fn open_page(&mut self, page: Page, cx: &mut Context<Self>) {
        if page == Page::Settings(SettingsSection::Storage) {
            self.free_space(async { Ok(()) }, cx);
        }
        if page == Page::Settings(SettingsSection::Assistants) {
            self.read_assistants(cx);
        }
        if page == Page::Settings(SettingsSection::Sync) {
            self.refresh_sync(cx);
        }
        self.recording = None;
        self.state.navigate(page);
        cx.notify();
    }

    pub fn show_downloads(&mut self, open: bool, cx: &mut Context<Self>) {
        self.downloads_open = open;
        cx.notify();
    }

    /// Go back or forward like a browser.
    pub fn go(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.state.go(forward);
        cx.notify();
    }

    /// Show a project that was not found by searching for it.
    pub fn open_project(&mut self, project: (String, String), cx: &mut Context<Self>) {
        let browse = match self.state.page() {
            Page::Discover(browse) | Page::Project(browse, _) => browse.clone(),
            _ => Browse { content: ContentType::Mod, instance: None },
        };
        self.open_page(Page::Project(browse, project), cx);
    }

    pub fn delete_unused_files(&mut self, cx: &mut Context<Self>) {
        let launcher = backend::launcher(cx);
        self.free_space(async move { launcher.delete_unused_files().await }, cx);
    }

    pub fn clear_cache(&mut self, cx: &mut Context<Self>) {
        let launcher = backend::launcher(cx);
        self.free_space(async move { launcher.clear_cache().await }, cx);
    }

    /// Do this and count again what can be deleted.
    fn free_space(
        &mut self,
        work: impl Future<Output = AppResult<()>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.state.removable = None;
        self.state.instance_storage = None;
        let launcher = backend::launcher(cx);
        let work = async move {
            let done = work.await;
            let (removable, instances) =
                tokio::join!(launcher.removable(), launcher.all_instances_storage());
            (done, removable, instances)
        };
        backend::run(cx, work, |shell, (done, removable, instances), _| {
            // Nobody would know what is left, or the pages would count forever.
            shell.state.removable = Some(removable.unwrap_or_default());
            shell.state.instance_storage = Some(instances.unwrap_or_default());
            if let Err(err) = done {
                shell.state.notify_error("notice.delete_failed", &err);
            }
        })
        .detach();
        cx.notify();
    }

    pub fn open_instance(&mut self, id: &str, tab: InstanceTab, cx: &mut Context<Self>) {
        self.open_page(Page::Instance(id.to_string(), tab), cx);
    }

    pub fn open_instance_default(&mut self, id: &str, cx: &mut Context<Self>) {
        let tab = self.state.default_instance_tab(id);
        self.open_instance(id, tab, cx);
    }

    /// Browse the stores, for example for mods that fit an instance.
    pub fn open_discover(
        &mut self,
        content: ContentType,
        instance: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.open_page(Page::Discover(Browse { content, instance }), cx);
    }

    // -------------------------------------------------------------------------
    // Jobs
    // -------------------------------------------------------------------------

    pub fn new_job(&mut self, title: impl Into<String>, instance: Option<&str>) -> Job {
        self.next_job += 1;
        Job {
            kind: TaskKind::Job { id: self.next_job, title: title.into() },
            instances: instance.map(str::to_string).into_iter().collect(),
            projects: Vec::new(),
            error_title: self.state.t("notice.job_failed"),
        }
    }

    /// Whether the user started something that would be lost if the launcher ended now.
    pub fn has_jobs(&self) -> bool {
        self.jobs.iter().any(|job| !matches!(job.kind, TaskKind::Update { .. }))
    }

    /// Run a job that shows up in the downloads and goes on when its page or the window is closed.
    /// `done` gets the next window then.
    pub fn start_job<T: Send + 'static, F>(
        &mut self,
        job: Job,
        work: impl FnOnce(Launcher, ProgressSender) -> F,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) where
        F: Future<Output = AppResult<T>> + Send + 'static,
    {
        let Job { kind, instances, projects, error_title } = job;
        self.state.start_task(kind.clone(), instances, projects);
        let (progress, updates) = ProgressSender::new();
        let work = backend::start(cx, work(backend::launcher(cx), progress));
        cx.spawn({
            let kind = kind.clone();
            async move |this, cx| show_progress(this, cx, kind, updates).await
        })
        .detach();
        let task = cx.spawn({
            let kind = kind.clone();
            async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |shell, cx| {
                    shell.jobs.retain(|job| job.kind != kind);
                    shell.state.files_revision += 1;
                    let error = result.as_ref().err().map(|err| shell.state.explain(err));
                    shell.state.finish_task(&kind, error.clone().map_or(Ok(()), Err));
                    shell.state.refresh_instances();
                    match result {
                        Ok(value) => main_window::in_window(cx, move |shell, window, cx| {
                            done(shell, value, window, cx);
                        }),
                        Err(_) => shell.state.notify(NoticeKind::Error, error_title, error),
                    }
                    // Without a window, the launcher may have waited only for this.
                    cx.defer(main_window::quit_if_idle);
                    cx.notify();
                });
            }
        });
        self.jobs.push(RunningJob { kind, _task: task });
        cx.notify();
    }

    pub fn cancel_task(&mut self, kind: &TaskKind, cx: &mut Context<Self>) {
        if let TaskKind::Launch { id, .. } = kind {
            self.stop_instance(id, cx);
            return;
        }
        self.jobs.retain(|job| job.kind != *kind);
        self.state.drop_task(kind);
        self.state.files_revision += 1;
        cx.notify();
    }

    // -------------------------------------------------------------------------
    // Instances
    // -------------------------------------------------------------------------

    pub fn play_instance(&mut self, id: &str, cx: &mut Context<Self>) {
        self.play(LaunchRequest::new(id), cx);
    }

    /// Play with a certain account, also if the instance runs already.
    pub fn play_as(&mut self, id: &str, account_id: String, cx: &mut Context<Self>) {
        let beside = self.state.run(id).is_some_and(|run| run.stage == LaunchStage::Running);
        let account_id = Some(account_id);
        self.play(LaunchRequest { account_id, beside, ..LaunchRequest::new(id) }, cx);
    }

    /// Start the game and join a world or server right away.
    pub fn quick_play(&mut self, id: &str, target: QuickPlay, cx: &mut Context<Self>) {
        self.play(LaunchRequest { quick_play: Some(target), ..LaunchRequest::new(id) }, cx);
    }

    /// Returns whether the game is being started.
    fn play(&mut self, request: LaunchRequest, cx: &mut Context<Self>) -> bool {
        let id = request.instance_id.clone();
        let Some(name) = self.state.instance(&id).map(|inst| inst.name.clone()) else {
            return false;
        };
        if (self.state.is_active(&id) && !request.beside) || self.state.is_changing(&id) {
            return false;
        }
        if self.state.active_account().is_none() {
            let title = self.state.t("notice.account_needed");
            self.state.notify(NoticeKind::Info, title, None);
            self.open_page(Page::Settings(SettingsSection::Accounts), cx);
            return false;
        }

        if !self.state.is_online() && !self.state.is_loaded(&id) {
            let title = self.state.t("offline.first_start");
            let detail = self.state.t("offline.first_start_body");
            self.state.notify(NoticeKind::Info, title, Some(detail.to_string()));
            return false;
        }

        let options = self.state.game_options(&id);
        let memory = &options.memory;
        let free = backend::launcher(cx).free_memory_mb();
        if let Some(free) = free.filter(|free| memory.warn && *free < u64::from(memory.max_mb)) {
            let gigabytes = |megabytes: u64| format!("{:.1}", megabytes as f64 / 1024.0);
            let (free, max) = (gigabytes(free), gigabytes(memory.max_mb.into()));
            let title = self.state.t("notice.low_memory");
            let detail = self.state.tf("notice.low_memory_body", &[("free", &free), ("max", &max)]);
            self.state.notify(NoticeKind::Info, title, Some(detail.to_string()));
        }
        let kind = TaskKind::Launch { id: id.clone(), name: name.clone() };
        let running = self.state.runs.get_mut(&id).filter(|_| request.beside);
        if let Some(run) = running {
            // Nothing has to be prepared, and its window takes a moment.
            run.games += 1;
            let title = self.state.tf("notice.starting_again", &[("name", &name)]);
            self.state.notify(NoticeKind::Info, title, None);
        } else {
            let run = InstanceRunState::new(LaunchStage::ResolvingMetadata, options.log.max_lines);
            self.state.runs.insert(id.clone(), run);
            self.state.start_task(kind.clone(), vec![id.clone()], Vec::new());
        }
        let (tx, mut events) = mpsc::unbounded_channel();
        let launcher = backend::launcher(cx);
        let game = backend::start(cx, async move {
            launcher
                .launch(request, move |event| {
                    let _ = tx.send(event);
                })
                .await
        });
        cx.spawn(async move |_, cx| {
            let mut batch = Vec::new();
            while events.recv_many(&mut batch, 5000).await > 0 {
                let batch = std::mem::take(&mut batch);
                main_window::update_shell(cx, |shell, cx| {
                    for event in batch {
                        shell.on_launch_event(&id, &kind, event, cx);
                    }
                    cx.notify();
                });
                cx.background_executor().timer(UPDATE_PAUSE).await;
            }
            if let Err(err) = game.await {
                main_window::update_shell(cx, |shell, cx| {
                    shell.on_launch_failed(&id, &kind, &err, cx);
                });
            }
            cx.update(main_window::quit_if_idle);
        })
        .detach();
        cx.notify();
        true
    }

    /// Show whether there is a connection to the internet.
    fn watch_connection(&self, cx: &mut Context<Self>) {
        let net = backend::launcher(cx).net().clone();
        cx.spawn(async move |this, cx| {
            let first = net.clone();
            let check =
                cx.update(|cx| backend::start(cx, async move { first.check_connection().await }));
            check.await;
            let mut is_online = true;
            loop {
                let net = net.clone();
                let change = cx.update(|cx| {
                    backend::start(cx, async move { net.connection_changed(is_online).await })
                });
                is_online = change.await;
                if this
                    .update(cx, |shell, cx| {
                        if is_online {
                            web_image::ask_again(cx);
                        }
                        if is_online
                            && shell.state.config.look_for_updates
                            && matches!(
                                shell.state.update_check,
                                UpdateCheck::NotYet | UpdateCheck::Failed(_)
                            )
                        {
                            shell.look_for_update(cx);
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        })
        .detach();
    }

    /// Keep texts such as "3 min ago" and "Running for 12 min" right.
    fn watch_clock(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(CLOCK).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Show what the command line, an AI assistant or another program changes, and which instances
    /// they use at the moment.
    fn watch_other_programs(&self, cx: &mut Context<Self>) {
        let launcher = backend::launcher(cx);
        cx.spawn(async move |this, cx| {
            let mut seen = None;
            loop {
                let look = {
                    let launcher = launcher.clone();
                    async move { launcher.used_elsewhere().await }
                };
                let used = cx.update(|cx| backend::start(cx, look)).await;
                let checked = this.update(cx, |this, cx| {
                    if let Ok(used) = used
                        && this.state.used_elsewhere != used
                    {
                        this.state.used_elsewhere = used;
                        cx.defer(crate::tray::sync);
                        cx.notify();
                    }
                    let changes = launcher.db().changes_elsewhere().ok();
                    if seen.is_some() && seen != changes {
                        this.refresh(cx);
                    }
                    changes
                });
                let Ok(changes) = checked else {
                    return;
                };
                seen = changes;
                cx.background_executor().timer(OTHER_PROGRAMS).await;
            }
        })
        .detach();
    }

    /// Read files and instances again, which other programs may have changed.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.state.files_revision += 1;
        self.state.refresh_instances();
        cx.notify();
    }

    pub fn check_connection(&self, cx: &mut Context<Self>) {
        let net = backend::launcher(cx).net().clone();
        let check = async move { net.check_connection().await };
        backend::run(cx, check, |_, _, _| {}).detach();
    }

    pub fn stop_instance(&mut self, id: &str, cx: &mut Context<Self>) {
        backend::launcher(cx).stop(id);
        cx.notify();
    }

    pub fn duplicate_instance_with(
        &mut self,
        id: &str,
        options: DuplicateOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let job = self.new_job(options.name.clone(), Some(id));
        let id = id.to_string();
        self.start_job(
            job,
            |launcher, _| async move { launcher.duplicate_instance_with(&id, options).await },
            |_, _, _, _| {},
            window,
            cx,
        );
    }

    pub fn repair_instance(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(inst) = self.state.instance(id).cloned() else {
            return;
        };
        let title = self.state.tf("instance.repair_job", &[("name", &inst.name)]);
        let done_title = self.state.tf("instance.repaired", &[("name", &inst.name)]);
        let job = self.new_job(title, Some(&inst.id));
        self.start_job(
            job,
            |launcher, progress| async move {
                launcher.repair_instance(&inst, progress.callback()).await
            },
            move |shell, (), _, _| {
                shell.state.notify(NoticeKind::Success, done_title, None);
            },
            window,
            cx,
        );
    }

    pub fn unlink_modpack(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.state.check(backend::launcher(cx).unlink_pack(id)).is_some() {
            let title = self.state.t("pack.unlinked");
            self.state.notify(NoticeKind::Success, title, None);
            self.files_changed(cx);
        }
    }

    /// Tell open pages to read the files of instances again.
    pub fn files_changed(&mut self, cx: &mut Context<Self>) {
        self.state.files_revision += 1;
        cx.notify();
    }

    /// Change Minecraft or the mod loader of an instance.
    pub fn change_version(
        &mut self,
        id: &str,
        mc_version: &str,
        loader: LoaderKind,
        build: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let before = self.state.instance(id).map(|inst| (inst.mc_version.clone(), inst.loader));
        let launcher = backend::launcher(cx);
        let result = launcher.change_version(id, mc_version, loader, build);
        let updated = self.state.check(result).map(|(inst, switched_off)| {
            if !switched_off.is_empty() {
                let title = self.state.t("parts.switched_off");
                let names = switched_off.join(", ");
                self.state.notify(NoticeKind::Info, title, Some(names));
            }
            inst
        });
        self.state.refresh_instances();
        self.files_changed(cx);
        if let (Some((old_mc, old_loader)), Some(inst)) = (before, updated)
            && (old_mc != inst.mc_version || old_loader != inst.loader)
            && inst.loader != LoaderKind::Vanilla
        {
            let mods_dir =
                launcher.game_dir(&inst).join(xcvoxel_instance::ContentKind::Mod.dir_name());
            let has_mods = std::fs::read_dir(&mods_dir).ok().is_some_and(|entries| {
                entries.flatten().any(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
            });
            if has_mods {
                self.open_instance(
                    &inst.id,
                    InstanceTab::Content(xcvoxel_instance::ContentKind::Mod),
                    cx,
                );
            }
        }
    }

    pub fn delete_files(
        &mut self,
        name: String,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let delete = move |launcher: Launcher, deletion| {
            let paths = paths.clone();
            async move { launcher.delete_files(paths, deletion).await }
        };
        self.delete(name, delete, window, cx);
    }

    /// Delete something with that name. If the recycle bin cannot take it, ask whether it may be
    /// gone for good.
    pub fn delete<F>(
        &mut self,
        name: String,
        delete: impl Fn(Launcher, Deletion) -> F + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) where
        F: Future<Output = AppResult<()>> + Send + 'static,
    {
        let work = delete(backend::launcher(cx), Deletion::Recycle);
        backend::run_in(window, cx, work, |shell, result, window, cx| {
            match result {
                Ok(()) => {}
                Err(AppError::NoRecycleBin) => {
                    shell.ask_for_final(name, window, cx, move |shell, name, window, cx| {
                        let job = shell.deletion_job(name, Vec::new());
                        let work = |launcher, _| delete(launcher, Deletion::Final);
                        shell.start_job(job, work, |_, (), _, _| {}, window, cx);
                    });
                }
                Err(err) => shell.state.notify_error("notice.delete_failed", &err),
            }
            // Some of several may be gone in any case.
            shell.files_changed(cx);
        })
        .detach();
    }

    fn deletion_job(&mut self, name: String, instances: Vec<String>) -> Job {
        self.next_job += 1;
        Job {
            kind: TaskKind::Deletion { id: self.next_job, name },
            instances,
            projects: Vec::new(),
            error_title: self.state.t("notice.delete_failed"),
        }
    }

    fn ask_for_final(
        &self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        delete: impl Fn(&mut Self, String, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let title = self.state.tf("delete.final_title", &[("name", &name)]);
        let texts = ["delete.final_body", "action.delete", "action.cancel"];
        let [body, ok, cancel] = texts.map(|key| self.state.t(key));
        let shell = cx.entity();
        window.defer(cx, move |window, cx| {
            let on_confirm = move |window: &mut Window, cx: &mut App| {
                shell.update(cx, |shell, cx| delete(shell, name.clone(), window, cx));
            };
            dialogs::confirm(title, body, ok, cancel, on_confirm, window, cx);
        });
    }

    pub fn read_store_links(&mut self, cx: &mut Context<Self>) {
        let read = |_| StoreLinks::ALL.into_iter().filter(|links| links.open_here()).collect();
        backend::run_blocking(cx, read, |shell, links, _| shell.state.store_links = links).detach();
    }

    /// Look which AI assistants there are, and whether they and terminals know the launcher.
    pub fn read_assistants(&mut self, cx: &mut Context<Self>) {
        let read = |_| (Assistant::all(), in_terminals());
        backend::run_blocking(cx, read, |shell, (assistants, in_terminals), _| {
            shell.state.assistants = assistants;
            shell.state.in_terminals = in_terminals;
        })
        .detach();
    }

    /// Show the result of a change to stores or plugins.
    pub fn stores_changed(&mut self, result: AppResult<()>, cx: &mut Context<Self>) {
        self.state.check(result);
        self.state.refresh_stores();
        cx.notify();
    }

    /// Create a shortcut with a name that starts an instance, or leads right into a world or onto
    /// a server of it.
    pub fn create_shortcut(
        &mut self,
        id: &str,
        goal: Option<QuickPlay>,
        name: String,
        place: ShortcutPlace,
        cx: &mut Context<Self>,
    ) {
        let Some(inst) = self.state.instance(id) else {
            return;
        };
        let picture = instance_picture(inst, cx);
        let place_name = match place {
            ShortcutPlace::Folder(_) => None,
            _ => Some(self.state.t(place_label(&place))),
        };
        let (launcher, id) = (backend::launcher(cx), id.to_string());
        backend::run(
            cx,
            async move { launcher.create_shortcut(&id, goal, &name, picture, place).await },
            |shell, result, _| match result {
                Ok(file) => {
                    let title = shell.state.t("shortcut.created");
                    let place = place_name.map_or(file.display().to_string(), String::from);
                    shell.state.notify(NoticeKind::Success, title, Some(place));
                }
                Err(err) => shell.state.notify_error("shortcut.failed", &err),
            },
        )
        .detach();
    }

    /// "Sodium", or "Sodium and 3 more" for several instances.
    pub fn names_of(&self, ids: &[String]) -> SharedString {
        let names = ids.iter().filter_map(|id| self.state.instance(id));
        self.state.first_and_more(names.map(|inst| inst.name.as_str()))
    }

    /// Take instances out of the library. `files` tells how to delete their folders, if at all.
    pub fn delete_instances(
        &mut self,
        ids: Vec<String>,
        files: Option<Deletion>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let job = self.deletion_job(self.names_of(&ids).into(), ids.clone());
        self.start_job(
            job,
            |launcher, _| async move {
                // Those the recycle bin cannot take, and what else went wrong with one of them.
                let (mut left, mut failed) = (Vec::new(), None);
                for id in ids {
                    match launcher.delete_instance(&id, files).await {
                        Ok(()) => {}
                        Err(AppError::NoRecycleBin) => left.push(id),
                        Err(err) => failed = Some(err),
                    }
                }
                failed.map_or(Ok(left), Err)
            },
            |shell, left, window, cx| {
                if !left.is_empty() {
                    let names = shell.names_of(&left).into();
                    shell.ask_for_final(names, window, cx, move |shell, _, window, cx| {
                        shell.delete_instances(left.clone(), Some(Deletion::Final), window, cx);
                    });
                }
            },
            window,
            cx,
        );
    }

    /// A click opens an instance of the library. With Ctrl or Shift, or while others are marked,
    /// it marks the instance.
    pub fn click_instance(&mut self, id: &str, click: &ClickEvent, cx: &mut Context<Self>) {
        let held = click.modifiers();
        if self.state.marked.is_empty() && !held.shift && !held.secondary(cx) {
            self.open_instance_default(id, cx);
        } else {
            self.state.mark_instance(id, held.shift);
            cx.notify();
        }
    }

    // -------------------------------------------------------------------------
    // Updates of the launcher
    // -------------------------------------------------------------------------

    /// Look for launcher updates periodically while the window stays open.
    fn watch_updates(&self, cx: &mut Context<Self>) {
        if !backend::launcher(cx).knows_releases() {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(UPDATE_CHECK_INTERVAL).await;
                let alive = this.update(cx, |shell, cx| {
                    if shell.state.config.look_for_updates
                        && shell.state.is_online()
                        && !shell.state.is_downloading_update()
                    {
                        shell.look_for_update(cx);
                    }
                });
                if alive.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    /// Look for a newer release on the selected channel, and download it in the background when
    /// automatic downloads are enabled.
    pub fn look_for_update(&mut self, cx: &mut Context<Self>) {
        let launcher = backend::launcher(cx);
        if !launcher.knows_releases() || self.state.update_check == UpdateCheck::Running {
            return;
        }
        let channel = self.state.active_update_channel();
        self.state.update_check = UpdateCheck::Running;
        backend::run(
            cx,
            async move { launcher.look_for_update(channel).await },
            move |shell, result, cx| {
                if shell.state.active_update_channel() != channel {
                    return;
                }
                shell.state.update_check = match result {
                    Ok(Some(new)) => {
                        let version = new.release.version.to_string();
                        if shell
                            .state
                            .staged_update
                            .as_ref()
                            .is_some_and(|staged| staged.release.version != new.release.version)
                        {
                            shell.state.staged_update = None;
                        }
                        let should_auto = new.can_install
                            && shell.state.config.look_for_updates
                            && shell.state.config.auto_download_updates
                            && shell.state.staged_update.is_none()
                            && !shell.state.is_downloading_update()
                            && shell.state.failed_auto_update.as_deref() != Some(version.as_str());
                        shell.state.update = Some(new);
                        if should_auto {
                            shell.download_update(false, cx);
                        }
                        UpdateCheck::Done
                    }
                    Ok(None) => {
                        shell.state.update = None;
                        shell.state.staged_update = None;
                        UpdateCheck::Done
                    }
                    Err(err) => UpdateCheck::Failed(shell.state.explain(&err)),
                };
            },
        )
        .detach();
        cx.notify();
    }

    /// Switch between Stable and Nightly releases and immediately check the new channel.
    pub fn set_update_channel(&mut self, channel: UpdateChannel, cx: &mut Context<Self>) {
        if self.state.active_update_channel() == channel {
            return;
        }
        self.jobs.retain(|job| !matches!(job.kind, TaskKind::Update { .. }));
        self.state.tasks.retain(|task| !matches!(task.kind, TaskKind::Update { .. }));
        self.state.config.update_channel = Some(channel);
        self.state.save_config();
        self.state.update = None;
        self.state.staged_update = None;
        self.state.failed_auto_update = None;
        self.state.update_check = UpdateCheck::NotYet;
        self.look_for_update(cx);
    }

    /// Toggle background update downloads. Turning it on immediately downloads a known update.
    pub fn set_auto_download_updates(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.state.config.auto_download_updates = enabled;
        self.state.save_config();
        if enabled
            && self.state.update.as_ref().is_some_and(|new| new.can_install)
            && self.state.staged_update.is_none()
            && !self.state.is_downloading_update()
        {
            self.state.failed_auto_update = None;
            self.download_update(false, cx);
        }
        cx.notify();
    }

    /// Whether games or user-started jobs would be interrupted if the launcher ended now.
    pub fn is_busy(&self, cx: &App) -> bool {
        self.has_jobs() || backend::launcher(cx).has_games()
    }

    /// Download and verify the available update into the staging directory.
    ///
    /// When `restart_when_done` is `false` (background auto-download), the launcher stays open and
    /// offers a one-click "Restart to update" pill once the download completes.
    pub fn download_update(&mut self, restart_when_done: bool, cx: &mut Context<Self>) {
        let Some(new) = self.state.update.clone().filter(|new| new.can_install) else {
            return;
        };
        if let Some(staged) = &self.state.staged_update
            && staged.release.version == new.release.version
        {
            if restart_when_done {
                self.apply_staged_update(cx);
            }
            return;
        }
        if self.state.is_downloading_update() {
            return;
        }

        let version = new.release.version.to_string();
        let kind = TaskKind::Update { version: version.clone() };
        self.state.start_task(kind.clone(), Vec::new(), Vec::new());
        let (progress, updates) = ProgressSender::new();
        let launcher = backend::launcher(cx);
        let release = new.release;
        let work = backend::start(cx, async move {
            launcher.download_update(&release, progress.callback()).await
        });
        cx.spawn({
            let kind = kind.clone();
            async move |this, cx| show_progress(this, cx, kind, updates).await
        })
        .detach();
        let task = cx.spawn({
            let kind = kind.clone();
            async move |this, cx| {
                let result = work.await;
                let _ = this.update(cx, |shell, cx| {
                    shell.jobs.retain(|job| job.kind != kind);
                    let error = result.as_ref().err().map(|err| shell.state.explain(err));
                    shell.state.finish_task(&kind, error.clone().map_or(Ok(()), Err));
                    match result {
                        Ok(staged) => {
                            let still_current =
                                shell.state.update.as_ref().is_some_and(|new| {
                                    new.release.version == staged.release.version
                                });
                            if still_current {
                                shell.state.failed_auto_update = None;
                                shell.state.staged_update = Some(staged);
                                if restart_when_done {
                                    shell.apply_staged_update(cx);
                                }
                            }
                        }
                        Err(_) => {
                            if restart_when_done {
                                let title = shell.state.t("update.failed");
                                shell.state.notify(NoticeKind::Error, title, error);
                            } else {
                                shell.state.failed_auto_update = Some(version);
                            }
                        }
                    }
                    cx.notify();
                });
            }
        });
        self.jobs.push(RunningJob { kind, _task: task });
        cx.notify();
    }

    /// Apply a verified staged update and restart the launcher, unless games or jobs are running,
    /// here or in other programs.
    pub fn apply_staged_update(&mut self, cx: &mut Context<Self>) {
        if self.is_busy(cx) {
            self.say_update_waits();
            cx.notify();
            return;
        }
        let Some(staged) = self.state.staged_update.take() else {
            return;
        };
        let (launcher, update) = (backend::launcher(cx), staged.clone());
        backend::run(
            cx,
            async move { launcher.apply_update(update).await },
            move |shell, res, cx| match res {
                Ok(restart) => main_window::restart(restart, cx),
                Err(AppError::Busy) => {
                    shell.state.staged_update = Some(staged);
                    shell.say_update_waits();
                }
                Err(err) => shell.state.notify_error("update.failed", &err),
            },
        )
        .detach();
        cx.notify();
    }

    fn say_update_waits(&mut self) {
        let [title, body] = ["update.ready", "update.ready_body"].map(|key| self.state.t(key));
        self.state.notify(NoticeKind::Info, title, Some(body.to_string()));
    }

    // -------------------------------------------------------------------------
    // Versions, Java, accounts and settings
    // -------------------------------------------------------------------------

    pub fn load_minecraft_versions(&mut self, cx: &mut Context<Self>) {
        self.state.manifest_loading = true;
        let launcher = backend::launcher(cx);
        let question = move || {
            let launcher = launcher.clone();
            async move { launcher.minecraft_versions().await }
        };
        backend::ask(cx, Duration::ZERO, question, |shell, result, is_new, _| {
            if is_new {
                shell.state.manifest_loading = false;
            }
            match result {
                Ok(manifest) => shell.state.mojang_manifest = Some(manifest),
                Err(err) if is_new => tracing::warn!(%err, "could not load the version list"),
                Err(_) => {}
            }
        })
        .detach();
    }

    pub fn scan_java(&mut self, cx: &mut Context<Self>) {
        let launcher = backend::launcher(cx);
        backend::run(cx, async move { launcher.java_installations().await }, |shell, result, _| {
            shell.state.java_installations = result.unwrap_or_default();
        })
        .detach();
    }

    pub fn install_java(&mut self, major: u32, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.is_installing_java(major) {
            return;
        }
        let n = major.to_string();
        let job = Job {
            kind: TaskKind::Java { major },
            instances: Vec::new(),
            projects: Vec::new(),
            error_title: self.state.tf("notice.java_failed", &[("n", &n)]),
        };
        self.start_job(
            job,
            move |launcher, progress| async move {
                launcher.install_java(major, progress.callback()).await
            },
            move |shell, _, _, cx| {
                let title = shell.state.tf("notice.java_installed", &[("n", &n)]);
                shell.state.notify(NoticeKind::Success, title, None);
                shell.scan_java(cx);
            },
            window,
            cx,
        );
    }

    pub fn accounts_changed(&mut self, cx: &mut Context<Self>) {
        self.state.refresh_accounts();
        cx.notify();
    }

    pub fn start_browser_microsoft_login(&mut self, cx: &mut Context<Self>) {
        self.cancel_microsoft_login(cx);
        self.state.auth_in_progress = true;
        self.state.auth_error = None;
        self.state.auth_suggest_code = false;
        self.state.auth_browser_url = None;
        self.state.device_code_prompt = None;
        let page = BrowserCallbackPage {
            ok_title: self.state.t("accounts.callback_ok_title").to_string(),
            ok_body: self.state.t("accounts.callback_ok_body").to_string(),
            err_title: self.state.t("accounts.callback_err_title").to_string(),
            err_body: self.state.t("accounts.callback_err_body").to_string(),
        };
        let launcher = backend::launcher(cx);
        let (tx, url_rx) = tokio::sync::oneshot::channel();
        let login = backend::start(cx, async move {
            launcher
                .sign_in_browser(page, move |url| {
                    let _ = tx.send(url);
                })
                .await
        });
        self.login = Some(cx.spawn(async move |this, cx| {
            if let Ok(url) = url_rx.await {
                let _ = this.update(cx, |shell, cx| {
                    shell.state.auth_browser_url = Some(url.clone());
                    cx.open_url(&url);
                    cx.notify();
                });
            }
            let result = login.await;
            let _ = this.update(cx, |shell, cx| {
                shell.cancel_microsoft_login(cx);
                match result {
                    Ok(account) => {
                        shell.accounts_changed(cx);
                        cx.defer(main_window::hand_out);
                        let name = [("name", account.username.as_str())];
                        let title = shell.state.tf("notice.signed_in", &name);
                        shell.state.notify(NoticeKind::Success, title, None);
                    }
                    Err(err) => {
                        shell.state.auth_suggest_code = matches!(
                            err,
                            AppError::Auth(
                                AuthError::BrowserRedirectNotConfigured
                                    | AuthError::BrowserSignInTimeout
                                    | AuthError::BrowserSignInFailed(_)
                            )
                        );
                        shell.state.auth_error = Some(shell.state.explain(&err));
                    }
                }
            });
        }));
        cx.notify();
    }

    pub fn start_microsoft_login(&mut self, cx: &mut Context<Self>) {
        self.cancel_microsoft_login(cx);
        self.state.auth_in_progress = true;
        self.state.auth_error = None;
        self.state.auth_suggest_code = false;
        self.state.auth_browser_url = None;
        self.state.device_code_prompt = None;
        let launcher = backend::launcher(cx);
        let (tx, code) = tokio::sync::oneshot::channel();
        let login = backend::start(cx, async move {
            launcher
                .sign_in(move |prompt| {
                    let _ = tx.send(prompt);
                })
                .await
        });
        self.login = Some(cx.spawn(async move |this, cx| {
            if let Ok(prompt) = code.await {
                let _ = this.update(cx, |shell, cx| {
                    shell.state.device_code_prompt = Some(prompt);
                    cx.notify();
                });
            }
            let result = login.await;
            let _ = this.update(cx, |shell, cx| {
                shell.cancel_microsoft_login(cx);
                match result {
                    Ok(account) => {
                        shell.accounts_changed(cx);
                        cx.defer(main_window::hand_out);
                        let name = [("name", account.username.as_str())];
                        let title = shell.state.tf("notice.signed_in", &name);
                        shell.state.notify(NoticeKind::Success, title, None);
                    }
                    Err(err) => {
                        shell.state.auth_error = Some(shell.state.explain(&err));
                    }
                }
            });
        }));
        cx.notify();
    }

    pub fn cancel_microsoft_login(&mut self, cx: &mut Context<Self>) {
        self.state.auth_in_progress = false;
        self.state.auth_browser_url = None;
        self.state.device_code_prompt = None;
        // Not dropped right away, because this may be running inside of that task.
        if let Some(login) = self.login.take() {
            cx.defer(move |_| drop(login));
        }
        cx.notify();
    }

    // -------------------------------------------------------------------------
    // Screenshot upload
    // -------------------------------------------------------------------------

    /// Show the settings of a service. It is used once they are saved.
    pub fn set_upload_kind(
        &mut self,
        kind: ScreenshotUploadKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.upload_kind = kind;
        // What was typed is the key for another service.
        self.upload_secret.update(cx, |input, cx| input.set_value("", window, cx));
        let cfg = self.shown_upload();
        let launcher = backend::launcher(cx);
        self.state.upload_has_secret = launcher.has_screenshot_upload_secret(&cfg);
        if kind == ScreenshotUploadKind::None
            && self.state.check(launcher.set_screenshot_upload(cfg.clone(), None)).is_some()
        {
            self.state.config.screenshot_upload = cfg;
        }
        cx.notify();
    }

    /// The saved settings, but for the service that is shown.
    fn shown_upload(&self) -> ScreenshotUploadConfig {
        let kind = self.state.upload_kind;
        ScreenshotUploadConfig { kind, ..self.state.config.screenshot_upload.clone() }
    }

    pub fn save_screenshot_upload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kind = self.state.upload_kind;
        let endpoint_url = self.upload_endpoint.read(cx).value().trim().to_string();
        let field_name = match self.upload_field.read(cx).value().trim() {
            "" => "file".to_string(),
            other => other.to_string(),
        };
        let response_json_path = self.upload_json_path.read(cx).value().trim().to_string();
        let auth_header_name = match self.upload_header.read(cx).value().trim() {
            "" => "Authorization".to_string(),
            other => other.to_string(),
        };
        let typed_secret = self.upload_secret.read(cx).value().trim().to_string();
        let secret = (!typed_secret.is_empty()).then_some(typed_secret);

        let cfg = ScreenshotUploadConfig {
            kind,
            endpoint_url,
            field_name,
            response_json_path,
            auth_header_name,
        };
        let launcher = backend::launcher(cx);
        if self
            .state
            .check(launcher.set_screenshot_upload(cfg.clone(), secret.as_deref()))
            .is_some()
        {
            self.state.upload_has_secret = launcher.has_screenshot_upload_secret(&cfg);
            self.state.config.screenshot_upload = cfg;
            if secret.is_some() {
                self.upload_secret.update(cx, |input, cx| input.set_value("", window, cx));
            }
            let title = self.state.t("upload.saved");
            self.state.notify(NoticeKind::Success, title, None);
        }
        cx.notify();
    }

    pub fn clear_upload_secret(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cfg = self.shown_upload();
        let launcher = backend::launcher(cx);
        if self.state.check(launcher.forget_screenshot_upload_secret(&cfg)).is_some() {
            self.state.upload_has_secret = false;
            self.upload_secret.update(cx, |input, cx| input.set_value("", window, cx));
        }
        cx.notify();
    }

    pub fn upload_screenshot(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.state.config.screenshot_upload.kind == ScreenshotUploadKind::None {
            let title = self.state.t("upload.not_configured");
            let detail = self.state.t("upload.not_configured_hint");
            self.state.notify(NoticeKind::Info, title, Some(detail.to_string()));
            self.open_page(Page::Settings(SettingsSection::Storage), cx);
            return;
        }
        let launcher = backend::launcher(cx);
        let work = async move { launcher.upload_screenshot(&path).await };
        backend::run_in(window, cx, work, |shell, result, window, cx| match result {
            Ok(url) => {
                cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                let note = Notification::success(url.clone())
                    .title(shell.state.t("upload.done"))
                    .on_click(move |_, _, cx| cx.open_url(&url));
                window.push_notification(note, cx);
            }
            Err(err) => shell.state.notify_error("upload.failed", &err),
        })
        .detach();
    }

    // -------------------------------------------------------------------------
    // Network proxy
    // -------------------------------------------------------------------------

    fn read_proxy_form(&self, cx: &Context<Self>) -> Result<(ProxyConfig, Option<String>), String> {
        let kind = self.proxy_kind;
        let host = self.proxy_host.read(cx).value().trim().to_string();
        let port_raw = self.proxy_port.read(cx).value().trim().to_string();
        let port = if matches!(kind, ProxyKind::Http | ProxyKind::Socks5) {
            port_raw
                .parse::<u16>()
                .ok()
                .filter(|p| *p > 0)
                .ok_or_else(|| self.state.t("proxy.invalid_port").to_string())?
        } else {
            port_raw.parse::<u16>().unwrap_or(self.state.config.proxy.port.max(1))
        };
        let username = self.proxy_user.read(cx).value().trim().to_string();
        let typed_pass = self.proxy_pass.read(cx).value().to_string();
        let password = (!typed_pass.is_empty()).then_some(typed_pass);
        let cfg = ProxyConfig {
            kind,
            host,
            port,
            username,
            apply_to_minecraft: self.state.config.proxy.apply_to_minecraft,
        };
        Ok((cfg, password))
    }

    pub fn set_proxy_kind(&mut self, kind: ProxyKind, cx: &mut Context<Self>) {
        self.proxy_kind = kind;
        // The others need an address first.
        if !matches!(kind, ProxyKind::Http | ProxyKind::Socks5) {
            let proxy = ProxyConfig { kind, ..self.state.config.proxy.clone() };
            if self.state.check(backend::launcher(cx).set_proxy(proxy.clone(), None)).is_some() {
                self.state.config.proxy = proxy;
            }
        }
        cx.notify();
    }

    pub fn set_proxy_apply_to_minecraft(&mut self, on: bool, cx: &mut Context<Self>) {
        self.state.config.proxy.apply_to_minecraft = on;
        self.state.save_config();
        cx.notify();
    }

    pub fn save_proxy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (proxy, password) = match self.read_proxy_form(cx) {
            Ok(v) => v,
            Err(msg) => {
                let title = self.state.t("notice.save_failed");
                self.state.notify(NoticeKind::Error, title, Some(msg));
                cx.notify();
                return;
            }
        };
        let launcher = backend::launcher(cx);
        if self.state.check(launcher.set_proxy(proxy.clone(), password.as_deref())).is_some() {
            self.state.config.proxy = proxy;
            self.state.proxy_has_password = launcher.has_proxy_password();
            if password.is_some() {
                self.proxy_pass.update(cx, |input, cx| input.set_value("", window, cx));
            }
            let title = self.state.t("proxy.saved");
            self.state.notify(NoticeKind::Success, title, None);
        }
        cx.notify();
    }

    pub fn clear_proxy_password(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let launcher = backend::launcher(cx);
        let proxy = self.state.config.proxy.clone();
        if self.state.check(launcher.set_proxy(proxy, Some(""))).is_some() {
            self.state.proxy_has_password = false;
            self.proxy_pass.update(cx, |input, cx| input.set_value("", window, cx));
        }
        cx.notify();
    }

    pub fn test_proxy(&mut self, cx: &mut Context<Self>) {
        if self.state.proxy_testing {
            return;
        }
        let (proxy, password) = match self.read_proxy_form(cx) {
            Ok(v) => v,
            Err(msg) => {
                let title = self.state.t("proxy.test_failed");
                self.state.notify(NoticeKind::Error, title, Some(msg));
                cx.notify();
                return;
            }
        };
        self.state.proxy_testing = true;
        let launcher = backend::launcher(cx);
        backend::run(
            cx,
            async move { launcher.test_proxy(proxy, password.as_deref()).await },
            |shell: &mut Self, result, cx| {
                shell.state.proxy_testing = false;
                match result {
                    Ok(()) => {
                        let title = shell.state.t("proxy.test_ok");
                        shell.state.notify(NoticeKind::Success, title, None);
                    }
                    Err(err) => {
                        shell.state.notify_error("proxy.test_failed", &err);
                    }
                }
                cx.notify();
            },
        )
        .detach();
        cx.notify();
    }

    pub fn use_account(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Err(err) = backend::launcher(cx).accounts().set_active_account(id) {
            self.state.auth_error = Some(err.to_string());
        }
        self.accounts_changed(cx);
    }

    pub fn remove_account(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Err(err) = backend::launcher(cx).accounts().remove_account(id) {
            self.state.auth_error = Some(err.to_string());
        }
        self.accounts_changed(cx);
    }

    // -------------------------------------------------------------------------
    // Local cross-instance sync
    // -------------------------------------------------------------------------

    pub fn refresh_sync(&mut self, cx: &mut Context<Self>) {
        let selected = self.state.active_sync_profile.clone();
        backend::run_blocking(
            cx,
            move |launcher| {
                let config = launcher.local_sync_config();
                let active = if config.profile(&selected).is_some() {
                    selected
                } else {
                    config.default_profile.clone()
                };
                let stats = launcher.sync_profile_stats(&active);
                let detected = launcher.detect_client_configs();
                let device = launcher.device_sync_config();
                let clouds = launcher.detect_cloud_folders();
                let backups = launcher.list_sync_backups().unwrap_or_default();
                (config, active, stats, detected, device, clouds, backups)
            },
            |shell, (config, active, stats, detected, device, clouds, backups), _| {
                shell.state.local_sync = config;
                shell.state.active_sync_profile = active;
                shell.state.sync_stats = stats;
                shell.state.detected_client_configs = detected;
                shell.state.device_sync = device;
                shell.state.detected_cloud_folders = clouds;
                shell.state.sync_backups = backups;
            },
        )
        .detach();
    }

    pub fn edit_local_sync(
        &mut self,
        edit: impl FnOnce(&mut LocalSyncConfig),
        cx: &mut Context<Self>,
    ) {
        edit(&mut self.state.local_sync);
        self.state.local_sync.ensure_valid();
        if self.state.local_sync.profile(&self.state.active_sync_profile).is_none() {
            self.state.active_sync_profile = self.state.local_sync.default_profile.clone();
        }
        if let Err(err) = backend::launcher(cx).save_local_sync_config(&self.state.local_sync) {
            self.state.notify_error("sync.save_failed", &err);
        }
        self.refresh_sync(cx);
        cx.notify();
    }

    pub fn select_sync_profile(&mut self, profile_id: String, cx: &mut Context<Self>) {
        if self.state.active_sync_profile == profile_id {
            return;
        }
        self.state.active_sync_profile = profile_id;
        self.refresh_sync(cx);
        cx.notify();
    }

    pub fn create_sync_profile(&mut self, name: &str, cx: &mut Context<Self>) {
        let id = self.state.local_sync.add_profile(name).id.clone();
        self.state.active_sync_profile = id;
        if let Err(err) = backend::launcher(cx).save_local_sync_config(&self.state.local_sync) {
            self.state.notify_error("sync.save_failed", &err);
        }
        self.refresh_sync(cx);
        cx.notify();
    }

    pub fn delete_sync_profile(&mut self, profile_id: String, cx: &mut Context<Self>) {
        backend::run_blocking(
            cx,
            move |launcher| launcher.delete_sync_profile(&profile_id),
            |shell, result, cx| {
                if let Err(err) = result {
                    shell.state.notify_error("sync.save_failed", &err);
                    return;
                }
                shell.state.active_sync_profile = DEFAULT_SYNC_PROFILE_ID.to_string();
                shell.state.files_revision += 1;
                shell.refresh_sync(cx);
            },
        )
        .detach();
    }

    pub fn seed_sync_profile(
        &mut self,
        profile_id: String,
        instance_id: String,
        include_packs: bool,
        cx: &mut Context<Self>,
    ) {
        backend::run_blocking(
            cx,
            move |launcher| launcher.seed_sync_profile(&profile_id, &instance_id, include_packs),
            |shell, result, cx| match result {
                Ok(_) => {
                    let title = shell.state.t("sync.seeded");
                    shell.state.notify(NoticeKind::Success, title, None);
                    shell.refresh_sync(cx);
                }
                Err(err) => shell.state.notify_error("sync.failed", &err),
            },
        )
        .detach();
    }

    pub fn apply_sync_profile(&mut self, profile_id: String, cx: &mut Context<Self>) {
        backend::run_blocking(
            cx,
            move |launcher| launcher.sync_profile_to_instances(&profile_id),
            |shell, result, cx| match result {
                Ok(0) => {
                    let title = shell.state.t("sync.applied_none");
                    shell.state.notify(NoticeKind::Info, title, None);
                }
                Ok(count) => {
                    let title = shell.state.tn("sync.applied", count);
                    shell.state.notify(NoticeKind::Success, title, None);
                    shell.state.files_revision += 1;
                    shell.refresh_sync(cx);
                }
                Err(err) => shell.state.notify_error("sync.failed", &err),
            },
        )
        .detach();
    }

    pub fn sync_instance_now(&mut self, instance_id: String, cx: &mut Context<Self>) {
        backend::run_blocking(
            cx,
            move |launcher| launcher.sync_instance_now(&instance_id),
            |shell, result, _| match result {
                Ok(_) => {
                    let title = shell.state.t("sync.instance_done");
                    shell.state.notify(NoticeKind::Success, title, None);
                    shell.state.files_revision += 1;
                }
                Err(err) => shell.state.notify_error("sync.failed", &err),
            },
        )
        .detach();
    }

    pub fn open_shared_packs(&mut self, profile_id: String, shaders: bool, cx: &mut Context<Self>) {
        match backend::launcher(cx).shared_packs_dir(&profile_id, shaders) {
            Ok(dir) => crate::views::instance_actions::open_folder(&dir, cx),
            Err(err) => self.state.notify_error("sync.failed", &err),
        }
    }

    /// Resolve a file or folder picked in the OS dialog into a clean relative path inside
    /// `minecraft/`. Returns `None` if the picked path is outside every instance's game folder.
    pub fn relative_game_path_from_picker(
        &self,
        picked: &Path,
        allow_saves: bool,
        only_instance: Option<&str>,
    ) -> Option<String> {
        let picked_canon = std::fs::canonicalize(picked).unwrap_or_else(|_| picked.to_path_buf());
        for inst in &self.state.instances {
            if only_instance.is_some_and(|id| inst.id != id) {
                continue;
            }
            let game_dir = self.state.game_dir(inst);
            let game_canon = std::fs::canonicalize(&game_dir).unwrap_or(game_dir);
            if let Ok(rel) = picked_canon.strip_prefix(&game_canon)
                && let Some(rel_str) = rel.to_str()
            {
                return normalize_game_path(rel_str, allow_saves);
            }
        }
        None
    }

    // -------------------------------------------------------------------------
    // Cross-device sync
    // -------------------------------------------------------------------------

    pub fn edit_device_sync(
        &mut self,
        edit: impl FnOnce(&mut DeviceSyncConfig),
        cx: &mut Context<Self>,
    ) {
        edit(&mut self.state.device_sync);
        if let Err(err) = backend::launcher(cx).save_device_sync_config(&self.state.device_sync) {
            self.state.notify_error("sync.save_failed", &err);
        }
        cx.notify();
    }

    pub fn fill_generated_passphrase(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let generated = match generate_passphrase() {
            Ok(generated) => generated,
            Err(err) => return self.state.notify_error("sync.failed", &err.into()),
        };
        cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(generated.clone()));
        self.sync_passphrase.update(cx, |input, cx| {
            input.set_value(generated, window, cx);
        });
        let title = self.state.t("card.copied");
        self.state.notify(NoticeKind::Success, title, None);
        cx.notify();
    }

    /// The passphrase for the vault to connect, if it is meant to be encrypted. `None` if the user
    /// still has to enter it.
    fn setup_passphrase(&mut self, cx: &mut Context<Self>) -> Option<Option<String>> {
        if !self.state.sync_encrypt_setup {
            return Some(None);
        }
        let passphrase = self.sync_passphrase.read(cx).value().trim().to_string();
        if passphrase.is_empty() {
            self.state.device_sync_error =
                Some(self.state.t("sync.passphrase_missing").to_string());
            cx.notify();
            return None;
        }
        Some(Some(passphrase))
    }

    pub fn connect_folder_sync(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if self.state.device_sync_running {
            return;
        }
        let Some(passphrase) = self.setup_passphrase(cx) else { return };
        self.state.device_sync_running = true;
        self.state.device_sync_error = None;
        let launcher = backend::launcher(cx);
        backend::run(
            cx,
            async move { launcher.connect_folder_sync(path, passphrase).await },
            |shell, result, cx| {
                shell.state.device_sync_running = false;
                match result {
                    Ok(cfg) => {
                        shell.state.device_sync = cfg;
                        shell.state.device_sync_error = None;
                        shell.run_device_sync(true, cx);
                    }
                    Err(err) => shell.handle_device_sync_error(&err),
                }
            },
        )
        .detach();
        cx.notify();
    }

    pub fn connect_webdav_sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.device_sync_running {
            return;
        }
        let url = self.sync_webdav_url.read(cx).value().trim().to_string();
        let user = self.sync_webdav_user.read(cx).value().trim().to_string();
        let pass = self.sync_webdav_pass.read(cx).value().to_string();
        if url.is_empty() {
            self.state.device_sync_error =
                Some(self.state.t("sync.webdav_url_missing").to_string());
            cx.notify();
            return;
        }
        let Some(passphrase) = self.setup_passphrase(cx) else { return };
        self.sync_webdav_pass.update(cx, |input, cx| input.set_value("", window, cx));
        self.state.device_sync_running = true;
        self.state.device_sync_error = None;
        let launcher = backend::launcher(cx);
        backend::run(
            cx,
            async move { launcher.connect_webdav_sync(url, user, pass, passphrase).await },
            |shell, result, cx| {
                shell.state.device_sync_running = false;
                match result {
                    Ok(cfg) => {
                        shell.state.device_sync = cfg;
                        shell.state.device_sync_error = None;
                        shell.run_device_sync(true, cx);
                    }
                    Err(err) => shell.handle_device_sync_error(&err),
                }
            },
        )
        .detach();
        cx.notify();
    }

    pub fn disconnect_device_sync(&mut self, cx: &mut Context<Self>) {
        if let Err(err) = backend::launcher(cx).disconnect_device_sync() {
            self.state.notify_error("sync.save_failed", &err);
            return;
        }
        self.state.device_sync = backend::launcher(cx).device_sync_config();
        self.state.sync_conflicts.clear();
        self.state.device_sync_error = None;
        self.state.sync_encrypt_setup = false;
        self.refresh_sync(cx);
        cx.notify();
    }

    pub fn run_device_sync(&mut self, show_toast: bool, cx: &mut Context<Self>) {
        if self.state.device_sync_running || !self.state.device_sync.is_configured() {
            return;
        }
        self.flush_pending_config();
        self.state.device_sync_running = true;
        self.state.device_sync_error = None;
        let launcher = backend::launcher(cx);
        backend::run(
            cx,
            async move { launcher.run_device_sync().await },
            move |shell, result, cx| {
                shell.state.device_sync_running = false;
                match result {
                    Ok(run) => {
                        shell.state.device_sync = run.config;
                        shell.state.sync_conflicts = run.conflicts;
                        shell.state.sync_backups = run.backups;
                        shell.state.device_sync_error = run.problems.first().map(|first| {
                            let title = shell.state.tn("sync.problems", run.problems.len());
                            let label = shell.state.sync_entry_label(&first.key);
                            format!("{title} {label}: {}", first.message)
                        });
                        if run.summary.changed_local() {
                            shell.reload_after_device_sync(cx);
                        }
                        if show_toast {
                            let title = if run.summary.conflicts > 0 {
                                shell.state.tn("sync.conflict_pill", run.summary.conflicts)
                            } else if run.summary.any_change() {
                                shell.state.t("sync.device_done")
                            } else {
                                shell.state.t("sync.device_up_to_date")
                            };
                            let kind = if run.summary.conflicts > 0 {
                                NoticeKind::Info
                            } else {
                                NoticeKind::Success
                            };
                            shell.state.notify(kind, title, None);
                        }
                    }
                    Err(err) => {
                        // Some of it may be done.
                        shell.reload_after_device_sync(cx);
                        shell.handle_device_sync_error(&err);
                        if show_toast {
                            let title = shell.state.t("sync.failed");
                            let text = shell.state.device_sync_error.clone();
                            shell.state.notify(NoticeKind::Error, title, text);
                        }
                    }
                }
            },
        )
        .detach();
        cx.notify();
    }

    pub fn resolve_sync_conflicts(
        &mut self,
        conflicts: Vec<SyncConflict>,
        choice: ConflictChoice,
        cx: &mut Context<Self>,
    ) {
        let keys: Vec<String> = conflicts.iter().map(|conflict| conflict.key.clone()).collect();
        let launcher = backend::launcher(cx);
        backend::run(
            cx,
            async move { launcher.resolve_device_conflicts(conflicts, choice).await },
            move |shell, result, cx| match result {
                Ok(()) => {
                    shell.state.sync_conflicts.retain(|c| !keys.contains(&c.key));
                    shell.reload_after_device_sync(cx);
                    let title = shell.state.t("sync.conflict_resolved");
                    shell.state.notify(NoticeKind::Success, title, None);
                }
                Err(err) => shell.state.notify_error("sync.failed", &err),
            },
        )
        .detach();
        cx.notify();
    }

    pub fn restore_sync_backup(&mut self, backup_id: String, cx: &mut Context<Self>) {
        backend::run_blocking(
            cx,
            move |launcher| launcher.restore_sync_backup(&backup_id),
            |shell, result, cx| match result {
                Ok(count) => {
                    shell.reload_after_device_sync(cx);
                    let title = shell.state.tn("sync.backup_restored", count);
                    shell.state.notify(NoticeKind::Success, title, None);
                }
                Err(err) => shell.state.notify_error("sync.failed", &err),
            },
        )
        .detach();
    }

    fn handle_device_sync_error(&mut self, err: &AppError) {
        let msg = match err {
            AppError::Sync(sync_err) => {
                if matches!(
                    sync_err,
                    xcvoxel_app::SyncError::EncryptionRequired
                        | xcvoxel_app::SyncError::WrongPassphrase
                ) {
                    self.state.sync_encrypt_setup = true;
                }
                use xcvoxel_app::SyncError;
                let key = match sync_err {
                    SyncError::EncryptionRequired => "sync.err_encryption_required",
                    SyncError::WrongPassphrase => "sync.err_wrong_passphrase",
                    SyncError::NotEncrypted => "sync.err_not_encrypted",
                    SyncError::EncryptionGone => "sync.err_encryption_gone",
                    SyncError::Unauthorized => "sync.err_unauthorized",
                    SyncError::VaultMissing => "sync.err_vault_missing",
                    SyncError::OtherVault => "sync.err_other_vault",
                    SyncError::UnsupportedVersion(_) => "sync.err_newer_version",
                    _ => "",
                };
                if key.is_empty() { self.state.explain(err) } else { self.state.t(key).to_string() }
            }
            _ => self.state.explain(err),
        };
        self.state.device_sync_error = Some(msg);
    }

    fn reload_after_device_sync(&mut self, cx: &mut Context<Self>) {
        self.apply_config(cx);
        self.state.refresh_instances();
        self.state.refresh_stores();
        self.state.files_revision += 1;
        self.refresh_sync(cx);
    }

    /// Use the saved settings after something else than this window changed them.
    fn apply_config(&mut self, cx: &mut Context<Self>) {
        self.save_config_soon = None;
        let config = backend::launcher(cx).config();
        let old = std::mem::replace(&mut self.state.config, config);
        self.state.reload_themes();
        let manifest = self.state.active_theme();
        self.state.palette = apply_theme(&manifest, self.state.config.density, cx);
        motion::set(self.state.config.motion, cx);
        crate::keys::bind(&self.state.config, cx);
        // Inputs do not follow by themselves. Without a window, the next one has new ones.
        let (shell, locale) = (cx.entity(), self.state.config.locale.clone());
        cx.defer(move |cx| {
            for window in cx.windows() {
                let _ = window.update(cx, |_, window, cx| {
                    window.refresh();
                    if !main_window::is_main(window, cx) {
                        return;
                    }
                    shell.update(cx, |shell, cx| {
                        shell.sync_color_pickers(window, cx);
                        if locale != old.locale {
                            shell.set_locale(&locale, window, cx);
                        }
                    });
                });
            }
        });
    }

    /// Switch to another base theme. Switching among the bundled XC themes keeps the chosen
    /// accent and surface tint; switching to a custom/user theme applies that theme's full palette.
    pub fn select_theme(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let current_is_bundled = ThemeRegistry::is_bundled(&self.state.config.theme_id);
        let next_is_bundled = ThemeRegistry::is_bundled(id);
        self.state.config.theme_id = id.to_string();
        if current_is_bundled && next_is_bundled {
            if self.state.config.theme_colors.surface_style == SurfaceStyle::Custom {
                self.state.config.theme_colors.surface_style = SurfaceStyle::Theme;
            }
        } else {
            self.state.config.theme_colors = ThemeOverrides::default();
        }
        self.apply_appearance(window, cx);
        self.sync_color_pickers(window, cx);
    }

    pub fn set_accent_color(
        &mut self,
        hex: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let base_accent = &self.state.themes.get(&self.state.config.theme_id).colors.accent_aqua;
        self.state.config.theme_colors.accent =
            hex.filter(|color| !color.eq_ignore_ascii_case(base_accent));
        self.apply_appearance(window, cx);
        self.sync_color_pickers(window, cx);
    }

    pub fn set_surface_style(
        &mut self,
        style: SurfaceStyle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if style == SurfaceStyle::Custom && self.state.config.theme_colors.surface.is_none() {
            let current_bg = self.state.active_theme().colors.bg_base;
            self.state.config.theme_colors.surface = Some(current_bg);
        }
        self.state.config.theme_colors.surface_style = style;
        self.apply_appearance(window, cx);
        self.sync_color_pickers(window, cx);
    }

    pub fn set_surface_color(&mut self, hex: String, window: &mut Window, cx: &mut Context<Self>) {
        self.state.config.theme_colors.surface_style = SurfaceStyle::Custom;
        self.state.config.theme_colors.surface = Some(hex);
        self.apply_appearance(window, cx);
        self.sync_color_pickers(window, cx);
    }

    pub fn reset_theme_colors(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.config.theme_colors = ThemeOverrides::default();
        self.apply_appearance(window, cx);
        self.sync_color_pickers(window, cx);
    }

    /// Save the currently customized colors as a reusable `.toml` theme in `themes/`.
    pub fn save_custom_theme(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), SharedString> {
        let mut manifest = self.state.active_theme();
        manifest.id = self.state.themes.free_id(name);
        manifest.name = name.trim().to_string();
        manifest.description = String::new();
        if let Err(err) = backend::launcher(cx).save_user_theme(&manifest) {
            return Err(self.state.explain(&err).into());
        }
        self.state.reload_themes();
        self.state.config.theme_id = manifest.id;
        self.state.config.theme_colors = ThemeOverrides::default();
        self.apply_appearance(window, cx);
        self.sync_color_pickers(window, cx);
        Ok(())
    }

    /// Delete a user-saved `.toml` theme from `themes/`.
    pub fn delete_user_theme(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.state.themes.user_path(id).map(PathBuf::from) else {
            return;
        };
        let result = backend::launcher(cx).delete_user_theme(&path);
        if self.state.check(result).is_none() {
            cx.notify();
            return;
        }
        self.state.reload_themes();
        if self.state.config.theme_id == id {
            self.state.config.theme_id = "midnight-aqua".to_string();
            self.state.config.theme_colors = ThemeOverrides::default();
        }
        self.apply_appearance(window, cx);
        self.sync_color_pickers(window, cx);
    }

    /// Keep the two color pickers in step with external changes (presets, resets, theme switches).
    fn sync_color_pickers(&self, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.state.active_theme();
        let accent = parse_hsla(&active.colors.accent_aqua);
        let surface = parse_hsla(&active.colors.bg_base);
        self.accent_picker.update(cx, |picker, cx| picker.set_value(accent, window, cx));
        self.surface_picker.update(cx, |picker, cx| picker.set_value(surface, window, cx));
    }

    /// Apply live color changes immediately and write `config.toml` once dragging settles.
    fn preview_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let manifest = self.state.active_theme();
        self.state.palette = apply_theme(&manifest, self.state.config.density, cx);
        self.schedule_config_save(cx);
        window.refresh();
        cx.notify();
    }

    /// Re-apply theme and interface size after either changed.
    pub fn apply_appearance(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.save_config_soon = None;
        let manifest = self.state.active_theme();
        self.state.palette = apply_theme(&manifest, self.state.config.density, cx);
        self.state.save_config();
        window.refresh();
        cx.notify();
    }

    /// Update system tray visibility and close-to-tray behavior immediately.
    pub fn set_tray_mode(&mut self, mode: TrayMode, cx: &mut Context<Self>) {
        self.state.config.tray_mode = mode;
        self.state.save_config();
        cx.defer(crate::tray::sync);
        cx.notify();
    }

    /// Text inside inputs does not re-render with the page, so they are all made again.
    pub fn set_locale(&mut self, code: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.state.config.locale = code.to_string();
        self.state.save_config();
        self.move_to(window, cx);
        cx.defer(crate::tray::sync);
        cx.notify();
    }

    // -------------------------------------------------------------------------
    // Running games
    // -------------------------------------------------------------------------

    fn log(&mut self, id: &str, stream: LogStream, line: impl Into<SharedString>) {
        if let Some(run) = self.state.runs.get_mut(id) {
            run.logs.push_with_limit(stream, line, run.log_limit);
        }
    }

    fn on_launch_event(
        &mut self,
        id: &str,
        task: &TaskKind,
        event: LaunchEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            LaunchEvent::StageChanged(stage) => {
                self.log(id, LogStream::Launcher, stage.label());
                // Not for another game beside one that runs.
                if let Some(run) =
                    self.state.runs.get_mut(id).filter(|run| run.started_at.is_none())
                {
                    run.stage = stage;
                }
            }
            LaunchEvent::DownloadProgress(progress) => self.state.update_task(task, progress),
            LaunchEvent::Started { pid, command_preview } => {
                self.state.finish_task(task, Ok(()));
                if let Some(run) = self.state.runs.get_mut(id) {
                    run.stage = LaunchStage::Running;
                    run.started_at.get_or_insert_with(unix_now);
                }
                if let Some(pid) = pid {
                    self.log(id, LogStream::Launcher, format!("Process {pid}"));
                }
                self.log(id, LogStream::Launcher, command_preview);
                self.draw_missing_pictures(cx);
                cx.defer(crate::tray::sync);
                if self.state.game_options(id).log.open_on_start {
                    self.open_instance(id, InstanceTab::Log, cx);
                }
            }
            LaunchEvent::WindowOpened => {
                if let Some(run) = self.state.runs.get_mut(id) {
                    run.has_window = true;
                }
                if self.state.game_options(id).window.hide_launcher && main_window::is_open(cx) {
                    cx.defer(|cx| main_window::hide(Closing::Hidden, cx));
                }
            }
            LaunchEvent::LogLine { stream, line } => self.log(id, stream, line),
            LaunchEvent::Exited { exit_code, duration_secs, killed, crash_hint, .. } => {
                let closed = match exit_code {
                    Some(code) => format!("Closed after {duration_secs} s with exit code {code}"),
                    None => format!("Closed after {duration_secs} s"),
                };
                self.log(id, LogStream::Launcher, closed);
                self.state.refresh_instances();
                self.state.files_revision += 1;
                cx.defer(crate::tray::sync);
                if self.state.device_sync.is_configured() && self.state.device_sync.auto_sync {
                    self.run_device_sync(false, cx);
                }
                let Some(run) = self.state.runs.get_mut(id) else {
                    return;
                };
                let crashed =
                    run.end_game(exit_code.filter(|_| !killed), crash_hint.filter(|_| !killed));
                let goes_on = run.is_active();
                let options = self.state.game_options(id);
                if crashed {
                    self.report_failure("notice.crashed", id, None, options.log.open_on_crash, cx);
                    return;
                }
                if goes_on {
                    return;
                }
                let log = Page::Instance(id.to_string(), InstanceTab::Log);
                if options.log.close_on_quit && *self.state.page() == log {
                    self.open_instance_default(id, cx);
                }
                if options.window.quit_launcher && !self.has_jobs() {
                    cx.defer(main_window::quit_after_game);
                } else if options.window.hide_launcher && main_window::comes_back(cx) {
                    cx.defer(main_window::show);
                }
            }
        }
    }

    fn on_launch_failed(
        &mut self,
        id: &str,
        task: &TaskKind,
        err: &AppError,
        cx: &mut Context<Self>,
    ) {
        let run = self.state.runs.get_mut(id);
        let goes_on = run.is_some_and(|run| {
            run.end_game(None, None);
            run.is_active()
        });
        self.state.files_revision += 1;
        cx.defer(crate::tray::sync);
        if matches!(err, AppError::Cancelled) {
            self.state.drop_task(task);
            self.log(id, LogStream::Launcher, "Cancelled");
        } else {
            let text = self.state.explain(err);
            self.state.finish_task(task, Err(text.clone()));
            for line in text.lines() {
                self.log(id, LogStream::Stderr, line.to_string());
            }
            if let Some(run) = self.state.runs.get_mut(id).filter(|_| !goes_on) {
                run.error = Some(text.clone());
            }
            let must_sign_in = matches!(err, AppError::Auth(AuthError::ReauthRequired));
            self.report_failure("notice.launch_failed", id, Some(text), !must_sign_in, cx);
            if must_sign_in {
                self.open_page(Page::Settings(SettingsSection::Accounts), cx);
            }
        }
        cx.notify();
    }

    /// Show the log of an instance that failed, next to a message.
    fn report_failure(
        &mut self,
        key: &str,
        id: &str,
        detail: Option<String>,
        open_log: bool,
        cx: &mut Context<Self>,
    ) {
        let name = self.state.instance(id).map(|inst| inst.name.clone()).unwrap_or_default();
        let title = self.state.tf(key, &[("name", &name)]);
        self.state.notify(NoticeKind::Error, title, detail);
        if open_log {
            self.open_instance(id, InstanceTab::Log, cx);
        }
        cx.defer(main_window::show);
    }

    fn show_notices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for Notice { kind, title, detail } in std::mem::take(&mut self.state.notices) {
            window.defer(cx, move |window, cx| {
                let (title, message) = match detail {
                    Some(detail) => (Some(title), detail),
                    None => (None, title),
                };
                let note = match kind {
                    NoticeKind::Success => Notification::success(message),
                    NoticeKind::Info => Notification::info(message),
                    NoticeKind::Error => Notification::error(message),
                };
                let note = match title {
                    Some(title) => note.title(title),
                    None => note,
                };
                window.push_notification(note, cx);
            });
        }
    }

    /// Take the focus when what had it is gone, for example with the page it was on. Without a
    /// focus, no key would reach the window any more.
    fn take_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            // Dialogs that fade out give it back themselves.
            cx.background_executor().timer(DIALOG_FADES).await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !window.focused(cx).is_some_and(|focused| focused.is_rendered(window)) {
                    this.focus.focus(window, cx);
                }
            });
        })
        .detach();
    }

    /// Keys that nothing else has a use for: arrows lead into the list of the open page, and
    /// others are for the marked instances of the library.
    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        let is_library = *self.state.page() == Page::Library;
        match stroke.key.as_str() {
            "up" | "down" if !stroke.modifiers.modified() => {
                self.state.focus_request = Some(FocusTarget::List);
            }
            "a" if is_library && stroke.modifiers.secondary(cx) => self.state.mark_all_instances(),
            "escape" => self.state.marked.clear(),
            "delete" if !self.state.marked.is_empty() => {
                let (shell, marked) = (cx.entity(), self.state.marked.clone());
                window.defer(cx, move |window, cx| {
                    dialogs::confirm_delete_instances(&shell, marked, window, cx);
                });
            }
            _ => return,
        }
        cx.notify();
    }

    /// Notice when another page is open. The way back leads to the left.
    fn side_of_page(&mut self, cx: &mut Context<Self>) -> f32 {
        let (page, position) = (self.state.page(), self.state.position());
        match &mut self.drawn {
            Some((drawn, at, side)) if views::share_a_view(drawn, page) => {
                *at = position;
                *side
            }
            drawn => {
                let is_back = drawn.as_ref().is_some_and(|(_, at, _)| position < *at);
                let side = if is_back { -1.0 } else { 1.0 };
                *drawn = Some((page.clone(), position, side));
                motion::page_opened(cx);
                side
            }
        }
    }

    /// Handle files or folders dropped outside an instance page (modpacks & plugins).
    pub fn handle_global_drop(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        backend::run_in(
            window,
            cx,
            async move {
                tokio::task::spawn_blocking(move || {
                    let mut packs = Vec::new();
                    let mut plugins = Vec::new();
                    let mut needs_instance = false;
                    for path in paths {
                        match classify_drop(&path) {
                            Some(DroppedItem::Pack(p)) => packs.push(p),
                            Some(DroppedItem::Plugin(p)) => plugins.push(p),
                            Some(DroppedItem::World(_) | DroppedItem::Content(..)) => {
                                needs_instance = true;
                            }
                            None => {}
                        }
                    }
                    (packs, plugins, needs_instance)
                })
                .await
                .unwrap_or_default()
            },
            |shell, (packs, plugins, needs_instance), window, cx| {
                if packs.is_empty() && plugins.is_empty() {
                    let key = if needs_instance {
                        "drop.open_instance_first"
                    } else {
                        "drop.unrecognized"
                    };
                    let title = shell.state.t(key);
                    shell.state.notify(NoticeKind::Info, title, None);
                }
                Self::open_dropped(packs, plugins, window, cx);
            },
        )
        .detach();
    }

    /// Ask about each pack and plugin that was dropped, the first one on top.
    fn open_dropped(
        packs: Vec<PathBuf>,
        plugins: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shell = cx.entity();
        window.defer(cx, move |window, cx| {
            for plugin in plugins.iter().rev() {
                dialogs::plugin::open_file(&shell, plugin, window, cx);
            }
            for pack in packs.iter().rev() {
                dialogs::modpack::open_file(&shell, pack.display().to_string(), window, cx);
            }
        });
    }

    /// Handle files or folders dropped anywhere inside an instance page: mods, packs, worlds,
    /// unzipped folders, modpacks, and plugins.
    pub fn handle_instance_drop(
        &mut self,
        id: String,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        let Some(inst) = self.state.instance(&id).cloned() else {
            return;
        };
        let launcher = backend::launcher(cx);
        backend::run_in(
            window,
            cx,
            async move { launcher.import_dropped(&inst, paths).await },
            move |shell, result, window, cx| {
                let report = match result {
                    Ok(report) => report,
                    Err(err) => {
                        shell.state.notify_error("content.add_failed", &err);
                        return;
                    }
                };
                let added_total = report.content.len() + report.worlds;
                if added_total > 0 {
                    shell.files_changed(cx);
                    let title = shell.state.tn("drop.imported", added_total);
                    shell.state.notify(NoticeKind::Success, title, None);
                    if report.worlds > 0 && report.content.is_empty() {
                        shell.open_instance(&id, InstanceTab::Worlds, cx);
                    } else if let Some(&kind) = report.content.first() {
                        shell.state.pending_content_kind = Some(kind);
                        shell.open_instance(&id, InstanceTab::Content(kind), cx);
                    }
                }
                let found_nothing = report.packs.is_empty() && report.plugins.is_empty();
                if found_nothing && added_total == 0 && !report.skipped.is_empty() {
                    let title = shell.state.t("drop.unrecognized");
                    shell.state.notify(NoticeKind::Info, title, None);
                }
                Self::open_dropped(report.packs, report.plugins, window, cx);
            },
        )
        .detach();
    }

    fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        use InstanceTab::{Content, Log, Screenshots};
        let has_search = matches!(
            self.state.page(),
            Page::Discover(_)
                | Page::Screenshots
                | Page::Instance(_, Content(_) | Log | Screenshots)
        );
        if has_search {
            self.state.focus_request = Some(FocusTarget::Search);
            cx.notify();
        } else {
            self.open_page(Page::Library, cx);
            self.search_input.update(cx, |input, cx| input.focus(window, cx));
        }
    }
}

/// Pass the progress of a job on to the state until the job is over.
async fn show_progress(
    shell: WeakEntity<XcVoxelShell>,
    cx: &mut AsyncApp,
    kind: TaskKind,
    mut updates: watch::Receiver<DownloadProgress>,
) {
    while updates.changed().await.is_ok() {
        let progress = updates.borrow_and_update().clone();
        let updated = shell.update(cx, |shell, cx| {
            shell.state.update_task(&kind, progress);
            cx.notify();
        });
        if updated.is_err() {
            break;
        }
        cx.background_executor().timer(UPDATE_PAUSE).await;
    }
}

/// Tooltips that are about to show up would cover what a click opens. The library only gives them
/// up when something scrolls.
fn give_up_tooltips(event: &MouseDownEvent, window: &mut Window, cx: &mut App) {
    let scroll = ScrollEvent { position: event.position, ..ScrollEvent::default() };
    window.defer(cx, |window, cx| {
        window.dispatch_event(PlatformInput::Scroll(scroll), cx);
    });
}

impl Render for XcVoxelShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.show_notices(window, cx);
        cx.defer(crate::tray::sync);
        let p = self.state.palette;
        if self.state.needs_setup() {
            self.drawn = None;
            return v_flex()
                .track_focus(&self.focus)
                .size_full()
                .bg(p.bg_void)
                .text_color(p.text_primary)
                .text_sm()
                .child(smooth_wheel())
                .child(chrome::bare_title_bar(self, cx))
                .child(views::setup::render(self, cx))
                .into_any_element();
        }

        let side = self.side_of_page(cx);
        let page = match self.state.page() {
            Page::Library => views::library::render(self, window, cx),
            Page::Settings(section) => views::settings::render(self, *section, cx),
            Page::Discover(_)
            | Page::Project(..)
            | Page::Instance(..)
            | Page::Skins
            | Page::Screenshots
            | Page::Playtime => self.pages.clone().into_any_element(),
        };
        let page = motion::enter(
            div().size_full().child(page),
            ("page", motion::page(cx)),
            (side * 18.0, 0.0),
            cx,
        );
        let [back, forward] =
            [NavigationDirection::Back, NavigationDirection::Forward].map(MouseButton::Navigate);

        let global_drop = !matches!(self.state.page(), Page::Instance(..) | Page::Skins);
        let page_container = div()
            .id("page-drop-area")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(p.bg_base)
            .border_t_1()
            .border_l_1()
            .border_color(p.border_subtle)
            .rounded_tl(p.radius_lg)
            .overflow_hidden()
            .when(global_drop, |el| {
                el.drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(p.accent_aqua_soft)).on_drop(
                    cx.listener(|this, dropped: &ExternalPaths, window, cx| {
                        this.handle_global_drop(dropped.paths().to_vec(), window, cx);
                    }),
                )
            })
            .child(page);

        v_flex()
            .id("shell")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.focus_search(window, cx);
            }))
            .on_action(cx.listener(|_, _: &NewInstance, window, cx| {
                let shell = cx.entity();
                window.defer(cx, move |window, cx| {
                    dialogs::new_instance::open(&shell, None, window, cx);
                });
            }))
            .on_action(cx.listener(|_, _: &OpenPalette, window, cx| {
                let shell = cx.entity();
                window.defer(cx, move |window, cx| dialogs::palette::open(&shell, window, cx));
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| {
                this.open_page(Page::Settings(SettingsSection::Appearance), cx);
            }))
            .on_action(cx.listener(|this, _: &OpenLibrary, _, cx| {
                this.open_page(Page::Library, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenDiscover, _, cx| {
                this.open_discover(ContentType::Modpack, None, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenSkins, _, cx| this.open_page(Page::Skins, cx)))
            .on_action(cx.listener(|this, _: &OpenScreenshots, _, cx| {
                this.open_page(Page::Screenshots, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenDownloads, _, cx| {
                this.show_downloads(!this.downloads_open, cx);
            }))
            .on_action(cx.listener(|this, _: &GoBack, _, cx| this.go(false, cx)))
            .on_action(cx.listener(|this, _: &GoForward, _, cx| this.go(true, cx)))
            .on_key_down(cx.listener(Self::on_key))
            .capture_any_mouse_down(cx.listener(|this, event, window, cx| {
                give_up_tooltips(event, window, cx);
                // A click somewhere else means that no new keys are wanted after all.
                if this.recording.take().is_some() {
                    cx.notify();
                }
            }))
            .on_mouse_down(back, cx.listener(|this, _, _, cx| this.go(false, cx)))
            .on_mouse_down(forward, cx.listener(|this, _, _, cx| this.go(true, cx)))
            .size_full()
            .bg(p.bg_void)
            .text_color(p.text_primary)
            .text_sm()
            .child(smooth_wheel())
            .child(self.middle_scroll.clone())
            .child(chrome::title_bar(self, window, cx))
            .child(
                div().flex().flex_1().min_h_0().child(chrome::rail(self, cx)).child(page_container),
            )
            .into_any_element()
    }
}
