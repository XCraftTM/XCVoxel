use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::path::PathBuf;

use gpui_kit::SharedString;
use xcvoxel_app::stores::StoreProblem;
use xcvoxel_app::{
    AppError, AppResult, Assistant, BUSY, CulpritSearch, DetectedClientConfig, DetectedCloudFolder,
    DeviceSyncConfig, IN_USE, InstanceStorage, Launcher, NewInstance, NewVersion, RUNNING,
    Removable, SEARCHING, StagedUpdate, StoreLinks, SyncBackupInfo, SyncConflict, SyncProfileStats,
    UsedElsewhere, current_build,
};
use xcvoxel_auth::{
    APP_NOT_APPROVED, AccountRecord, BROWSER_REDIRECT_UNCONFIGURED, DeviceCodePrompt, NO_LICENSE,
    NO_PLAYER_NAME, SIGN_IN_EXPIRED,
};
use xcvoxel_core::{
    ContentType, DEFAULT_GROUP_NAME, DEFAULT_SYNC_PROFILE_ID, GameOptions, GraphicsBackend,
    InstanceGroupRecord, InstanceRecord, LauncherConfig, LauncherPaths, LibrarySort, LoaderKind,
    LocalSyncConfig, LocaleRegistry, McVersion, ScreenshotUploadKind, StoreConfigRecord,
    SyncProfile, ThemeManifest, ThemeRegistry, UpdateChannel, local_time, unix_now,
};
use xcvoxel_db::DbResult;
use xcvoxel_instance::HAS_LINKS;
use xcvoxel_instance::{ContentKind, InstanceSettings};
use xcvoxel_java::JavaInstallation;
use xcvoxel_launch::{CrashHint, LaunchStage, LogStream, NEEDS_ROSETTA};
use xcvoxel_meta::VersionManifestV2;
use xcvoxel_net::{DownloadProgress, OFFLINE};
use xcvoxel_plugin::InstalledPlugin;
use xcvoxel_store::{ProjectSummary, TOO_MANY_REQUESTS};

use crate::format;
use crate::reorder::successor;
use crate::theme_bridge::XcPalette;

/// Everything the content panel can show. Each one is a step for Back and Forward.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Page {
    Library,
    Instance(String, InstanceTab),
    Discover(Browse),
    /// Project of a store, as `(store id, project id)`.
    Project(Browse, (String, String)),
    Skins,
    Screenshots,
    Playtime,
    Settings(SettingsSection),
}

impl InstanceTab {
    /// First tab shown when opening an instance.
    pub fn default_for(loader: LoaderKind) -> Self {
        match loader {
            LoaderKind::Vanilla => Self::Content(ContentKind::ResourcePack),
            _ => Self::Content(ContentKind::Mod),
        }
    }

    /// Where an instance shows content of this type.
    pub fn with(content: ContentType) -> Self {
        match ContentKind::from_content_type(content) {
            Some(kind) => Self::Content(kind),
            None if content == ContentType::World => Self::Worlds,
            None => Self::Content(ContentKind::Mod),
        }
    }
}

/// Part of a page the keyboard can get to from anywhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusTarget {
    Search,
    List,
}

/// What the user looks for in the stores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Browse {
    pub content: ContentType,
    /// Instance it is meant for.
    pub instance: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstanceTab {
    Content(ContentKind),
    Worlds,
    Screenshots,
    Log,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    Appearance,
    Keys,
    Game,
    Java,
    Advanced,
    Stores,
    Plugins,
    Assistants,
    Sync,
    Storage,
    Accounts,
    About,
}

/// Active sub-view inside Settings -> Sync.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SyncTab {
    #[default]
    Instances,
    Devices,
}

/// Selected storage backend during inline cross-device sync setup.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SyncBackendChoice {
    #[default]
    Folder,
    WebDav,
}

/// Pages of the setup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupStep {
    Language,
    Theme,
    Account,
}

/// How the last look for a new version of the launcher went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheck {
    NotYet,
    Running,
    Done,
    Failed(String),
}

/// What a background task is working on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskKind {
    /// Files needed to start an instance.
    Launch {
        id: String,
        name: String,
    },
    Java {
        major: u32,
    },
    /// Something the user started, like installing a modpack.
    Job {
        id: u64,
        title: String,
    },
    /// Something is deleted, which cannot be cancelled.
    Deletion {
        id: u64,
        name: String,
    },
    /// Downloading an update of the launcher itself.
    Update {
        version: String,
    },
}

#[derive(Debug, Clone)]
pub struct ActiveTask {
    pub kind: TaskKind,
    /// Instances the task belongs to.
    pub instances: Vec<String>,
    /// What is being installed, as `(store id, project id)`.
    pub projects: Vec<(String, String)>,
    pub progress: DownloadProgress,
}

impl ActiveTask {
    /// Progress from 0 to 100, by size when known and by file count otherwise. `None` before
    /// the amount of work is known.
    pub fn percent(&self) -> Option<f32> {
        let progress = &self.progress;
        let share = if progress.total_bytes > 0 {
            progress.downloaded_bytes as f64 / progress.total_bytes as f64
        } else if progress.total_files > 0 {
            progress.completed_files as f64 / progress.total_files as f64
        } else {
            return None;
        };
        Some((share * 100.0).clamp(0.0, 100.0) as f32)
    }
}

#[derive(Debug, Clone)]
pub struct FinishedTask {
    pub kind: TaskKind,
    pub instances: Vec<String>,
    pub finished_at: i64,
    pub error: Option<String>,
}

/// Lines of a log. Old ones are dropped once there are very many. A line keeps its number then.
#[derive(Debug, Clone, Default)]
pub struct LogBuffer {
    lines: VecDeque<(LogStream, SharedString)>,
    /// How many are gone.
    dropped: usize,
}

impl LogBuffer {
    /// Push a line while honoring a configurable maximum (`0` = unlimited).
    pub fn push_with_limit(
        &mut self,
        stream: LogStream,
        line: impl Into<SharedString>,
        max_lines: usize,
    ) {
        if max_lines > 0 && self.lines.len() >= max_lines {
            let chunk = (max_lines / 20).max(1);
            let excess = self.lines.len().saturating_sub(max_lines);
            let drop = (excess + chunk).min(self.lines.len());
            self.lines.drain(..drop);
            self.dropped += drop;
        }
        self.lines.push_back((stream, line.into()));
    }

    /// Numbers of the lines that are still there.
    pub fn numbers(&self) -> Range<usize> {
        self.dropped..self.dropped + self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn get(&self, number: usize) -> Option<&(LogStream, SharedString)> {
        self.lines.get(number.checked_sub(self.dropped)?)
    }

    pub fn iter(&self) -> impl Iterator<Item = &(LogStream, SharedString)> {
        self.lines.iter()
    }

    pub fn text(&self) -> String {
        let lines: Vec<&str> = self.lines.iter().map(|(_, line)| line.as_ref()).collect();
        lines.join("\n")
    }
}

#[derive(Debug, Clone)]
pub struct InstanceRunState {
    /// Games of the instance side by side. They share the log and count as running until the last
    /// one ended.
    pub games: usize,
    pub stage: LaunchStage,
    /// When the process of the first game started.
    pub started_at: Option<i64>,
    pub logs: LogBuffer,
    /// Lines the log keeps.
    pub log_limit: usize,
    pub exit_code: Option<i32>,
    pub crash_hint: Option<CrashHint>,
    pub error: Option<String>,
}

impl InstanceRunState {
    pub fn new(stage: LaunchStage, log_limit: usize) -> Self {
        Self {
            games: 1,
            stage,
            started_at: None,
            logs: LogBuffer::default(),
            log_limit,
            exit_code: None,
            crash_hint: None,
            error: None,
        }
    }

    /// Preparing or running, so it must not be started a second time.
    pub fn is_active(&self) -> bool {
        self.stage != LaunchStage::Exited && self.error.is_none()
    }

    pub fn is_running(&self) -> bool {
        self.error.is_none()
            && matches!(self.stage, LaunchStage::Running | LaunchStage::StartingGame)
    }

    /// A game ended. `exit_code` is `None` if the user ended it. Returns whether it crashed.
    pub fn end_game(&mut self, exit_code: Option<i32>, crash_hint: Option<CrashHint>) -> bool {
        self.games = self.games.saturating_sub(1);
        if self.games == 0 {
            self.stage = LaunchStage::Exited;
        }
        let crashed = crash_hint.is_some() || exit_code.is_some_and(|code| code != 0);
        // A crash stays interesting when another game is closed later.
        if crashed || !self.crashed() {
            (self.exit_code, self.crash_hint) = (exit_code, crash_hint);
        }
        crashed
    }

    /// The process of a game ended with an error code.
    pub fn crashed(&self) -> bool {
        self.crash_hint.is_some() || self.exit_code.is_some_and(|code| code != 0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    Success,
    Info,
    Error,
}

/// Message for the user that the shell shows as a toast.
#[derive(Debug, Clone)]
pub struct Notice {
    pub kind: NoticeKind,
    pub title: String,
    pub detail: Option<String>,
}

/// A category with the instances that match the current search.
pub struct LibrarySection {
    pub group: InstanceGroupRecord,
    pub instances: Vec<InstanceRecord>,
}

/// Launcher state shared by all pages.
pub struct LauncherState {
    launcher: Launcher,
    pub config: LauncherConfig,
    pub themes: ThemeRegistry,
    pub locales: LocaleRegistry,
    pub palette: XcPalette,

    pub groups: Vec<InstanceGroupRecord>,
    pub instances: Vec<InstanceRecord>,
    /// Extra compatible Minecraft versions per instance id, cached from `instance.toml`.
    pub compatible_versions: HashMap<String, Vec<String>>,
    pub stores: Vec<StoreConfigRecord>,
    pub store_problems: Vec<(String, StoreProblem)>,
    /// Links on web pages that open this launcher.
    pub store_links: Vec<StoreLinks>,
    /// AI assistants on this computer.
    pub assistants: Vec<Assistant>,
    /// Whether terminals know the command line, on systems where the launcher can change that.
    pub in_terminals: Option<bool>,
    /// Space that can be freed. `None` while it is counted.
    pub removable: Option<Removable>,
    pub instance_storage: Option<Vec<InstanceStorage>>,
    /// Local cross-instance sync profiles and stats for the currently shown profile.
    pub sync_tab: SyncTab,
    pub sync_backend_choice: SyncBackendChoice,
    pub local_sync: LocalSyncConfig,
    pub active_sync_profile: String,
    pub sync_stats: SyncProfileStats,
    pub detected_client_configs: Vec<DetectedClientConfig>,
    /// Cross-device sync state, detected cloud folders, rollback snapshots, and pending conflicts.
    pub device_sync: DeviceSyncConfig,
    pub detected_cloud_folders: Vec<DetectedCloudFolder>,
    pub sync_backups: Vec<SyncBackupInfo>,
    pub sync_conflicts: Vec<SyncConflict>,
    pub device_sync_running: bool,
    pub device_sync_error: Option<String>,
    pub sync_encrypt_setup: bool,
    pub plugins: Vec<InstalledPlugin>,
    pub accounts: Vec<AccountRecord>,
    pub java_installations: Vec<JavaInstallation>,

    pub mojang_manifest: Option<VersionManifestV2>,
    pub manifest_loading: bool,

    pub device_code_prompt: Option<DeviceCodePrompt>,
    pub auth_browser_url: Option<String>,
    pub auth_suggest_code: bool,
    pub auth_in_progress: bool,
    pub auth_error: Option<String>,
    pub proxy_has_password: bool,
    pub proxy_testing: bool,
    /// The service whose settings are shown, saved or not.
    pub upload_kind: ScreenshotUploadKind,
    pub upload_has_secret: bool,
    /// Where the setup is, while it [is needed](Self::needs_setup).
    pub setup: SetupStep,

    /// New version of the launcher.
    pub update: Option<NewVersion>,
    pub update_check: UpdateCheck,
    /// Verified update package waiting on disk until the user clicks "Restart to update".
    pub staged_update: Option<StagedUpdate>,
    /// Version whose background auto-download already failed once, to avoid retry loops.
    pub failed_auto_update: Option<String>,

    pub tasks: Vec<ActiveTask>,
    pub finished_tasks: Vec<FinishedTask>,
    pub runs: HashMap<String, InstanceRunState>,
    /// Instances that other programs use at the moment.
    pub used_elsewhere: UsedElsewhere,
    /// Searches for the mod behind a problem, by instance.
    pub culprit_searches: HashMap<String, CulpritSearch>,
    /// Goes up whenever files of instances may have changed, so open pages read them again.
    pub files_revision: u64,
    /// Content sub-tab requested by a cross-tab drop; consumed by `ContentTab`.
    pub pending_content_kind: Option<ContentKind>,
    /// Where the keyboard should go on the open page, which takes this the next time it is drawn.
    pub focus_request: Option<FocusTarget>,
    /// The launcher was only opened to start a game, so it steps aside for it and ends with it.
    pub only_for_game: bool,

    /// Pages in the order they were opened, and which of them is open.
    history: Vec<Page>,
    position: usize,
    /// Names of projects that were opened, by store and project id.
    pub project_names: HashMap<(String, String), SharedString>,
    /// Projects the user marked in the stores, and the instance they were looked up for.
    picked: (Option<String>, Vec<ProjectSummary>),
    /// Instances the user marked in the library, in this order.
    pub marked: Vec<String>,
    pub search: String,
    pub library_loader_filter: Option<LoaderKind>,
    pub notices: Vec<Notice>,
}

impl LauncherState {
    pub fn new(launcher: Launcher) -> AppResult<Self> {
        let (groups, instances, stores) = {
            let db = launcher.db();
            (db.list_groups()?, db.list_instances()?, db.list_stores()?)
        };
        Ok(Self { groups, instances, stores, ..Self::empty(launcher) })
    }

    /// State without a library.
    pub fn empty(launcher: Launcher) -> Self {
        let config = launcher.config();
        let local_sync = launcher.local_sync_config();
        let active_sync_profile = local_sync.default_profile.clone();
        let device_sync = launcher.device_sync_config();
        let (themes, locales) = appearance_files(&launcher);
        let palette = XcPalette::from_manifest(
            &themes.get(&config.theme_id).with_overrides(&config.theme_colors),
        );
        let upload = config.screenshot_upload.clone();
        // Whoever only needs to sign in again has chosen the rest before.
        let is_new = config.last_version.is_empty();
        let setup = if is_new { SetupStep::Language } else { SetupStep::Account };
        Self {
            config,
            themes,
            locales,
            palette,
            groups: Vec::new(),
            instances: Vec::new(),
            compatible_versions: HashMap::new(),
            stores: Vec::new(),
            store_problems: launcher.store_problems(),
            store_links: Vec::new(),
            assistants: Vec::new(),
            in_terminals: None,
            removable: None,
            instance_storage: None,
            sync_tab: SyncTab::Instances,
            sync_backend_choice: SyncBackendChoice::Folder,
            local_sync,
            active_sync_profile,
            sync_stats: SyncProfileStats::default(),
            detected_client_configs: Vec::new(),
            device_sync,
            detected_cloud_folders: Vec::new(),
            sync_backups: Vec::new(),
            sync_conflicts: Vec::new(),
            device_sync_running: false,
            device_sync_error: None,
            sync_encrypt_setup: false,
            plugins: launcher.plugins(),
            accounts: launcher.accounts().list_accounts().unwrap_or_default(),
            java_installations: Vec::new(),
            mojang_manifest: None,
            manifest_loading: true,
            device_code_prompt: None,
            auth_browser_url: None,
            auth_suggest_code: false,
            auth_in_progress: false,
            auth_error: None,
            proxy_has_password: launcher.has_proxy_password(),
            proxy_testing: false,
            upload_kind: upload.kind,
            upload_has_secret: launcher.has_screenshot_upload_secret(&upload),
            setup,
            update: None,
            update_check: UpdateCheck::NotYet,
            staged_update: None,
            failed_auto_update: None,
            tasks: Vec::new(),
            finished_tasks: Vec::new(),
            runs: HashMap::new(),
            used_elsewhere: UsedElsewhere::default(),
            culprit_searches: HashMap::new(),
            files_revision: 0,
            pending_content_kind: None,
            focus_request: None,
            only_for_game: false,
            history: vec![Page::Library],
            position: 0,
            project_names: HashMap::new(),
            picked: (None, Vec::new()),
            marked: Vec::new(),
            search: String::new(),
            library_loader_filter: None,
            notices: Vec::new(),
            launcher,
        }
    }

    pub fn paths(&self) -> &LauncherPaths {
        self.launcher.paths()
    }

    /// Selected theme with the user's color overrides applied.
    pub fn active_theme(&self) -> ThemeManifest {
        self.themes.get(&self.config.theme_id).with_overrides(&self.config.theme_colors)
    }

    /// Reload bundled, plugin and user themes from disk.
    pub fn reload_themes(&mut self) {
        let (themes, _) = appearance_files(&self.launcher);
        self.themes = themes;
    }

    /// Display name of a local sync profile (uses localized "Default" for the built-in profile).
    pub fn sync_profile_label(&self, profile: &SyncProfile) -> SharedString {
        if profile.id == DEFAULT_SYNC_PROFILE_ID && profile.name.is_empty() {
            self.t("sync.default_profile")
        } else {
            profile.name.clone().into()
        }
    }

    /// Turn a logical cross-device vault key into a calm, readable label for the conflict dialog.
    pub fn sync_entry_label(&self, key: &str) -> SharedString {
        if key == "launcher/portable_config.json" {
            return self.t("sync.device_cat_launcher");
        }
        if key == "launcher/stores.json" {
            return self.t("sync.device_cat_stores");
        }
        if key == "launcher/playtime.json" {
            return self.t("sync.device_cat_playtime");
        }
        if let Some(name) = key.strip_prefix("launcher/themes/") {
            return format!("Theme · {name}").into();
        }
        if let Some(name) = key.strip_prefix("launcher/skins/") {
            return format!("Skin · {name}").into();
        }
        if let Some(rest) = key.strip_prefix("profiles/") {
            return format!("{} · {rest}", self.t("sync.profile")).into();
        }
        if let Some(rest) = key.strip_prefix("instances/")
            && let Some((slug, inner)) = rest.split_once('/')
        {
            let inst_name =
                self.instances.iter().find(|i| i.slug == slug).map_or(slug, |i| i.name.as_str());
            if inner == "recipe.json" {
                return inst_name.to_string().into();
            }
            let clean = inner.strip_prefix("custom/").unwrap_or(inner);
            return format!("{inst_name} · {clean}").into();
        }
        key.to_string().into()
    }

    // -------------------------------------------------------------------------
    // Text
    // -------------------------------------------------------------------------

    pub fn t(&self, key: &str) -> SharedString {
        self.locales.text(&self.config.locale, key).to_string().into()
    }

    pub fn tf(&self, key: &str, args: &[(&str, &str)]) -> SharedString {
        self.locales.text_with(&self.config.locale, key, args).into()
    }

    /// A text about `n` things. A single one has its own text, `<key>_one`.
    pub fn tn(&self, key: &str, n: usize) -> SharedString {
        match n {
            1 => self.t(&format!("{key}_one")),
            _ => self.tf(key, &[("n", &n.to_string())]),
        }
    }

    /// "Sodium", or "Sodium and 3 more".
    pub fn first_and_more<'a>(&self, names: impl IntoIterator<Item = &'a str>) -> SharedString {
        let mut names = names.into_iter();
        let first = names.next().unwrap_or_default().to_string();
        match names.count() {
            0 => first.into(),
            n => self.tf("install.and_more", &[("name", &first), ("n", &n.to_string())]),
        }
    }

    /// "23.12.2026".
    pub fn date(&self, unix: i64) -> SharedString {
        local_time(unix, &self.t("time.date")).into()
    }

    /// "23.12.2026, 16:20".
    pub fn date_time(&self, unix: i64) -> SharedString {
        local_time(unix, &self.t("time.date_time")).into()
    }

    pub fn relative_time(&self, then: i64) -> SharedString {
        format::relative_time(&self.locales, &self.config.locale, then, unix_now()).into()
    }

    pub fn duration(&self, secs: i64) -> SharedString {
        if self.config.playtime.in_hours {
            let hours = format!("{:.1}", secs as f64 / 3600.0);
            return self.tf("time.only_hours", &[("h", &hours)]);
        }
        format::duration(&self.locales, &self.config.locale, secs).into()
    }

    /// How long a game has been running, like "12 min". `None` in the first minute.
    pub fn running_time(&self, run: &InstanceRunState) -> Option<SharedString> {
        let secs = unix_now() - run.started_at?;
        (secs >= 60).then(|| format::duration(&self.locales, &self.config.locale, secs).into())
    }

    /// "Running for 12 min".
    pub fn running_label(&self, run: &InstanceRunState) -> SharedString {
        match self.running_time(run) {
            Some(time) => self.tf("instance.running_for", &[("time", &time)]),
            None => self.t("stage.running"),
        }
    }

    pub fn stage_label(&self, stage: LaunchStage) -> SharedString {
        self.t(match stage {
            LaunchStage::ResolvingMetadata => "stage.resolving",
            LaunchStage::CheckingJava => "stage.java",
            LaunchStage::DownloadingClient => "stage.client",
            LaunchStage::DownloadingLibraries => "stage.libraries",
            LaunchStage::InstallingLoader => "stage.loader",
            LaunchStage::ExtractingNatives => "stage.natives",
            LaunchStage::DownloadingAssets => "stage.assets",
            LaunchStage::StartingGame => "stage.starting",
            LaunchStage::Running => "stage.running",
            LaunchStage::Exited => "stage.exited",
        })
    }

    /// The built-in default category is stored in English and shown in the UI language.
    pub fn group_label(&self, name: &str) -> SharedString {
        if name == DEFAULT_GROUP_NAME {
            self.t("category.default")
        } else {
            name.to_string().into()
        }
    }

    pub fn notify(&mut self, kind: NoticeKind, title: impl Into<String>, detail: Option<String>) {
        self.notices.push(Notice { kind, title: title.into(), detail });
    }

    /// Show an error as "`key`: what went wrong".
    pub fn notify_error(&mut self, key: &str, err: &AppError) {
        let title = self.t(key);
        self.notify(NoticeKind::Error, title, Some(self.explain(err)));
    }

    /// An error as text for the user.
    pub fn explain(&self, err: &impl std::fmt::Display) -> String {
        let text = err.to_string();
        let known = [
            (OFFLINE, "offline.error"),
            (IN_USE, "notice.in_use"),
            (HAS_LINKS, "notice.has_links"),
            (SEARCHING, "notice.searching"),
            (TOO_MANY_REQUESTS, "stores.too_many_requests"),
            (RUNNING, "notice.running"),
            (BUSY, "notice.busy"),
            (NEEDS_ROSETTA, "notice.needs_rosetta"),
            (APP_NOT_APPROVED, "accounts.not_approved"),
            (SIGN_IN_EXPIRED, "accounts.expired"),
            (NO_LICENSE, "accounts.no_license"),
            (NO_PLAYER_NAME, "accounts.no_player_name"),
            (BROWSER_REDIRECT_UNCONFIGURED, "accounts.browser_redirect_unconfigured"),
        ];
        match known.iter().find(|(message, _)| text.ends_with(message)) {
            Some((_, key)) => self.t(key).to_string(),
            None => text,
        }
    }

    /// Whether the internet could be reached the last time.
    pub fn is_online(&self) -> bool {
        self.launcher.net().is_online()
    }

    /// Whether the game of an instance starts without the internet.
    pub fn is_loaded(&self, id: &str) -> bool {
        self.instance(id).is_some_and(|inst| self.launcher.is_loaded(inst))
    }

    /// The value, or a message for the user.
    pub fn check<T>(&mut self, result: AppResult<T>) -> Option<T> {
        result.map_err(|err| self.notify_error("notice.save_failed", &err)).ok()
    }

    fn check_db<T>(&mut self, result: DbResult<T>) -> Option<T> {
        self.check(result.map_err(AppError::from))
    }

    // -------------------------------------------------------------------------
    // Navigation
    // -------------------------------------------------------------------------

    pub fn page(&self) -> &Page {
        &self.history[self.position]
    }

    pub fn navigate(&mut self, next: Page) {
        const MAX_HISTORY: usize = 100;
        if *self.page() == next {
            return;
        }
        self.history.truncate(self.position + 1);
        self.history.push(next);
        self.history.drain(..self.history.len().saturating_sub(MAX_HISTORY));
        self.position = self.history.len() - 1;
        self.marked.clear();
        self.focus_request = None;
    }

    /// Where the open page is among those that were opened.
    pub fn position(&self) -> usize {
        self.position
    }

    /// Whether a page is about an instance that was deleted.
    fn is_gone(&self, page: &Page) -> bool {
        let id = match page {
            Page::Instance(id, _) => Some(id),
            Page::Discover(browse) | Page::Project(browse, _) => browse.instance.as_ref(),
            _ => None,
        };
        id.is_some_and(|id| self.instance(id).is_none())
    }

    /// The next page in this direction that still exists.
    fn neighbor(&self, forward: bool) -> Option<usize> {
        let exists = |ix: &usize| {
            let page = &self.history[*ix];
            page != self.page() && !self.is_gone(page)
        };
        match forward {
            true => (self.position + 1..self.history.len()).find(exists),
            false => (0..self.position).rfind(exists),
        }
    }

    pub fn can_go(&self, forward: bool) -> bool {
        self.neighbor(forward).is_some()
    }

    /// Go back or forward like a browser.
    pub fn go(&mut self, forward: bool) {
        self.position = self.neighbor(forward).unwrap_or(self.position);
        self.marked.clear();
        self.focus_request = None;
    }

    // -------------------------------------------------------------------------
    // Library
    // -------------------------------------------------------------------------

    pub fn instance(&self, id: &str) -> Option<&InstanceRecord> {
        self.instances.iter().find(|i| i.id == id)
    }

    /// Default tab to open for this instance (Mods for modded, Resource packs for Vanilla).
    pub fn default_instance_tab(&self, id: &str) -> InstanceTab {
        let loader = self.instance(id).map_or(LoaderKind::Fabric, |inst| inst.loader);
        InstanceTab::default_for(loader)
    }

    pub fn run(&self, id: &str) -> Option<&InstanceRunState> {
        self.runs.get(id)
    }

    pub fn game_dir(&self, inst: &InstanceRecord) -> PathBuf {
        self.launcher.game_dir(inst)
    }

    /// What the button to end the games of an instance says.
    pub fn stop_label(&self, id: &str) -> SharedString {
        let is_one = self.run(id).is_none_or(|run| run.games < 2);
        self.t(if is_one { "action.stop" } else { "action.stop_all" })
    }

    /// Whether the game is being prepared or running, no matter which program started it.
    pub fn is_active(&self, id: &str) -> bool {
        self.run(id).is_some_and(InstanceRunState::is_active) || self.runs_elsewhere(id)
    }

    /// Whether another program started the game, so this one cannot end it.
    pub fn runs_elsewhere(&self, id: &str) -> bool {
        self.used_elsewhere.active.contains(id)
            && !self.run(id).is_some_and(InstanceRunState::is_active)
    }

    /// Whether a job or another program works with files of the instance.
    pub fn is_changing(&self, id: &str) -> bool {
        self.used_elsewhere.changing.contains(id)
            || self.tasks.iter().any(|task| {
                !matches!(task.kind, TaskKind::Launch { .. })
                    && task.instances.iter().any(|i| i == id)
            })
    }

    pub fn pinned_instances(&self) -> impl Iterator<Item = &InstanceRecord> {
        self.instances.iter().filter(|i| i.pinned)
    }

    /// Categories in display order. While searching or filtering, only categories with a match remain.
    pub fn library_sections(&self) -> Vec<LibrarySection> {
        let query = self.search.trim().to_lowercase();
        let loader_filter = self.library_loader_filter;
        let filtering = !query.is_empty() || loader_filter.is_some();
        let matches = |inst: &InstanceRecord| {
            let text_ok = query.is_empty()
                || inst.name.to_lowercase().contains(&query)
                || inst.mc_version.to_lowercase().contains(&query)
                || inst.loader.display_name().to_lowercase().contains(&query);
            let loader_ok = loader_filter.is_none_or(|wanted| inst.loader == wanted);
            text_ok && loader_ok
        };
        let sort = self.config.library_sort;
        let reversed = self.config.library_sort_reversed;
        self.groups
            .iter()
            .map(|group| {
                let mut instances: Vec<InstanceRecord> = self
                    .instances
                    .iter()
                    .filter(|i| i.group_name == group.name && matches(i))
                    .cloned()
                    .collect();
                match sort {
                    LibrarySort::Manual => {}
                    LibrarySort::LastPlayed => instances.sort_by(|a, b| {
                        b.last_played_at
                            .cmp(&a.last_played_at)
                            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                    }),
                    LibrarySort::Playtime => instances.sort_by(|a, b| {
                        b.playtime_secs
                            .cmp(&a.playtime_secs)
                            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                    }),
                    LibrarySort::Name => instances.sort_by_key(|a| a.name.to_lowercase()),
                    LibrarySort::McVersion => instances.sort_by(|a, b| {
                        let va = a.mc_version.parse::<McVersion>().ok();
                        let vb = b.mc_version.parse::<McVersion>().ok();
                        vb.cmp(&va)
                            .then_with(|| b.mc_version.cmp(&a.mc_version))
                            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                    }),
                }
                if reversed && sort != LibrarySort::Manual {
                    instances.reverse();
                }
                LibrarySection {
                    group: InstanceGroupRecord {
                        collapsed: group.collapsed && !filtering,
                        ..group.clone()
                    },
                    instances,
                }
            })
            .filter(|section| !filtering || !section.instances.is_empty())
            .collect()
    }

    /// Mark an instance in the library, or take its mark away. With Shift, mark everything from
    /// the last one to it.
    pub fn mark_instance(&mut self, id: &str, with_shift: bool) {
        let last = self.marked.last().filter(|_| with_shift);
        let range = last.and_then(|last| {
            let shown = self.shown_instances();
            let place = |id: &str| shown.iter().position(|one| one == id);
            let (from, to) = (place(last)?, place(id)?);
            Some(shown[from.min(to)..=from.max(to)].to_vec())
        });
        let is_marked = self.marked.iter().any(|one| one == id);
        match range {
            Some(mut range) => {
                range.retain(|one| one != id);
                range.push(id.to_string());
                self.marked.retain(|one| !range.contains(one));
                self.marked.append(&mut range);
            }
            None if is_marked => self.marked.retain(|one| one != id),
            None => self.marked.push(id.to_string()),
        }
    }

    pub fn mark_all_instances(&mut self) {
        self.marked = self.shown_instances();
    }

    /// Ids of all instances the library shows, from the top to the bottom.
    fn shown_instances(&self) -> Vec<String> {
        let sections = self.library_sections().into_iter();
        let open = sections.filter(|section| !section.group.collapsed);
        open.flat_map(|section| section.instances).map(|inst| inst.id).collect()
    }

    pub fn refresh_instances(&mut self) {
        let groups = self.launcher.db().list_groups();
        let instances = self.launcher.db().list_instances();
        if let Some(groups) = self.check_db(groups)
            && let Some(instances) = self.check_db(instances)
        {
            self.groups = groups;
            self.instances = instances;
            self.compatible_versions = self
                .instances
                .iter()
                .filter_map(|inst| {
                    let extra = self.launcher.settings(inst).ok()?.compatible_mc_versions;
                    (!extra.is_empty()).then(|| (inst.id.clone(), extra))
                })
                .collect();
            self.runs.retain(|id, _| self.instances.iter().any(|inst| inst.id == *id));
            self.marked.retain(|id| self.instances.iter().any(|inst| inst.id == *id));
        }
        if self.is_gone(self.page()) {
            match self.can_go(false) {
                true => self.go(false),
                false => self.navigate(Page::Library),
            }
        }
    }

    // -------------------------------------------------------------------------
    // Categories
    // -------------------------------------------------------------------------

    /// Whether `name` is already used by another category than `except`.
    pub fn group_name_taken(&self, name: &str, except: Option<&str>) -> bool {
        let name = name.trim().to_lowercase();
        self.groups.iter().filter(|g| Some(g.name.as_str()) != except).any(|g| {
            g.name.to_lowercase() == name || self.group_label(&g.name).to_lowercase() == name
        })
    }

    pub fn create_group(&mut self, name: &str) {
        let result = self.launcher.db().ensure_group(name.trim());
        self.check_db(result);
        self.refresh_instances();
    }

    pub fn rename_group(&mut self, old: &str, new: &str) {
        let result = self.launcher.db().rename_group(old, new.trim());
        self.check_db(result);
        self.refresh_instances();
    }

    pub fn delete_group(&mut self, name: &str) {
        let result = self.launcher.db().delete_group(name);
        self.check_db(result);
        self.refresh_instances();
    }

    pub fn toggle_group_collapsed(&mut self, name: &str) {
        let collapsed = self.groups.iter().any(|g| g.name == name && g.collapsed);
        let result = self.launcher.db().set_group_collapsed(name, !collapsed);
        self.check_db(result);
        self.refresh_instances();
    }

    /// Move a category to the place of another one.
    pub fn move_group(&mut self, name: &str, target: &str) {
        let mut names: Vec<String> = self.groups.iter().map(|g| g.name.clone()).collect();
        let place = |name: &str| names.iter().position(|one| one == name);
        let (Some(from), Some(to)) = (place(name), place(target)) else {
            return;
        };
        let moved = names.remove(from);
        names.insert(to, moved);
        let result = self.launcher.db().reorder_groups(&names);
        self.check_db(result);
        self.refresh_instances();
    }

    // -------------------------------------------------------------------------
    // Instances
    // -------------------------------------------------------------------------

    pub fn create_instance(&mut self, new: NewInstance) -> Option<InstanceRecord> {
        let result = self.launcher.create_instance(new);
        let inst = self.check(result)?;
        self.refresh_instances();
        Some(inst)
    }

    pub fn edit_instance(&mut self, id: &str, edit: impl FnOnce(&mut InstanceRecord)) {
        let result = self.launcher.edit_instance(id, edit);
        self.check(result);
        self.refresh_instances();
    }

    pub fn settings(&mut self, id: &str) -> Option<InstanceSettings> {
        let inst = self.instance(id)?.clone();
        let result = self.launcher.settings(&inst);
        self.check(result)
    }

    /// What applies to the games of an instance.
    pub fn game_options(&mut self, id: &str) -> GameOptions {
        let own = self.settings(id).unwrap_or_default().game;
        own.over(&self.config.game)
    }

    /// Primary Minecraft version followed by any extra compatible versions configured for `inst`.
    pub fn accepted_mc_versions(&self, inst: &InstanceRecord) -> Vec<String> {
        let mut versions = vec![inst.mc_version.clone()];
        if let Some(extra) = self.compatible_versions.get(&inst.id) {
            for version in extra {
                let trimmed = version.trim();
                if !trimmed.is_empty() && !versions.iter().any(|v| v == trimmed) {
                    versions.push(trimmed.to_string());
                }
            }
        }
        versions
    }

    /// What `inst` needs from mods and packs, including any extra compatible Minecraft versions.
    pub fn target_of(&self, inst: &InstanceRecord) -> xcvoxel_store::Target {
        let extra = self.compatible_versions.get(&inst.id).cloned().unwrap_or_default();
        xcvoxel_store::Target::new(&inst.mc_version, inst.loader).with_extra_mc_versions(extra)
    }

    pub fn edit_settings(&mut self, id: &str, edit: impl FnOnce(&mut InstanceSettings)) {
        let Some(mut settings) = self.settings(id) else {
            return;
        };
        edit(&mut settings);
        if let Some(inst) = self.instance(id).cloned() {
            let result = self.launcher.save_settings(&inst, &settings);
            self.refresh_log_limits();
            if self.check(result).is_some() {
                if settings.compatible_mc_versions.is_empty() {
                    self.compatible_versions.remove(id);
                } else {
                    self.compatible_versions
                        .insert(id.to_string(), settings.compatible_mc_versions);
                }
            }
        }
    }

    /// Running games write many lines, so their limit is not read again for each of them.
    fn refresh_log_limits(&mut self) {
        for id in self.runs.keys().cloned().collect::<Vec<_>>() {
            let limit = self.game_options(&id).log.max_lines;
            if let Some(run) = self.runs.get_mut(&id) {
                run.log_limit = limit;
            }
        }
    }

    /// Remove play time that came from other launchers or copies.
    pub fn forget_undated_playtime(&mut self) {
        let result = self.launcher.db().forget_undated_playtime();
        if self.check_db(result).is_some() {
            self.files_revision += 1;
            self.refresh_instances();
        }
    }

    pub fn rename_instance(&mut self, id: &str, name: &str) {
        let name = name.trim().to_string();
        if !name.is_empty() {
            self.edit_instance(id, |inst| inst.name = name);
        }
    }

    pub fn set_instance_graphics(&mut self, id: &str, backend: GraphicsBackend) {
        self.edit_instance(id, |inst| inst.graphics_backend = backend);
    }

    /// Pin instances, or take all of them away if they are pinned already.
    pub fn toggle_pinned(&mut self, ids: &[String]) {
        let pinned = !self.are_pinned(ids);
        let result = ids
            .iter()
            .try_for_each(|id| self.launcher.db().set_instance_pinned(id, pinned).map(drop));
        self.check_db(result);
        self.refresh_instances();
    }

    pub fn are_pinned(&self, ids: &[String]) -> bool {
        ids.iter().all(|id| self.instance(id).is_some_and(|inst| inst.pinned))
    }

    /// Move instances to the end of a category.
    pub fn move_to_group(&mut self, ids: &[String], group: &str) {
        let result =
            ids.iter().try_for_each(|id| self.launcher.db().move_instance(id, group, None));
        self.check_db(result);
        self.refresh_instances();
    }

    /// Move an instance into `group`, in front of `before` or to the end.
    pub fn move_instance(&mut self, id: &str, group: &str, before: Option<&str>) {
        if before == Some(id) {
            return;
        }
        let result = self.launcher.db().move_instance(id, group, before);
        self.check_db(result);
        self.refresh_instances();
    }

    /// Move an instance to a category with the mouse, in front of `before` or to the end. If the
    /// library is sorted, only the category changes: the order made by hand is not visible then.
    pub fn drag_instance(&mut self, id: &str, group: &str, before: Option<&str>) {
        if self.config.library_sort == LibrarySort::Manual {
            self.move_instance(id, group, before);
        } else if self.instance(id).is_some_and(|inst| inst.group_name != group) {
            self.edit_instance(id, |inst| inst.group_name = group.to_string());
        }
    }

    /// Move an instance to the place of another one.
    pub fn take_place(&mut self, id: &str, target: &str) {
        let Some(group) = self.instance(target).map(|inst| inst.group_name.clone()) else {
            return;
        };
        let order = self.instances.iter().filter(|inst| inst.group_name == group);
        let before = successor(order.map(|inst| inst.id.as_str()), id, target);
        let before = before.map(str::to_string);
        self.drag_instance(id, &group, before.as_deref());
    }

    // -------------------------------------------------------------------------
    // Background tasks
    // -------------------------------------------------------------------------

    pub fn start_task(
        &mut self,
        kind: TaskKind,
        instances: Vec<String>,
        projects: Vec<(String, String)>,
    ) {
        let progress = DownloadProgress::default();
        self.tasks.push(ActiveTask { kind, instances, projects, progress });
    }

    /// How far all tasks together are, from 0 to 100. `None` while nobody knows.
    pub fn progress(&self) -> Option<f32> {
        let known: Vec<f32> = self.tasks.iter().filter_map(ActiveTask::percent).collect();
        (!known.is_empty()).then(|| known.iter().sum::<f32>() / known.len() as f32)
    }

    /// Projects marked while looking for something for `instance`.
    pub fn picked(&self, instance: Option<&str>) -> &[ProjectSummary] {
        match self.picked.0.as_deref() == instance {
            true => &self.picked.1,
            false => &[],
        }
    }

    pub fn is_picked(&self, instance: Option<&str>, project: &ProjectSummary) -> bool {
        self.picked(instance).iter().any(|one| one.is(project))
    }

    /// Mark a project, or take the mark away.
    pub fn toggle_picked(&mut self, instance: Option<&str>, project: ProjectSummary) {
        if self.picked.0.as_deref() != instance {
            self.picked = (instance.map(str::to_string), Vec::new());
        }
        let count = self.picked.1.len();
        self.picked.1.retain(|one| !one.is(&project));
        if self.picked.1.len() == count {
            self.picked.1.push(project);
        }
    }

    /// Take the marks away from everything `keep` says no to.
    pub fn keep_picked(&mut self, keep: impl FnMut(&ProjectSummary) -> bool) {
        self.picked.1.retain(keep);
    }

    pub fn is_installing(&self, store: &str, project: &str) -> bool {
        let mut projects = self.tasks.iter().flat_map(|task| &task.projects);
        projects.any(|(s, id)| s == store && id == project)
    }

    pub fn update_task(&mut self, kind: &TaskKind, progress: DownloadProgress) {
        if let Some(task) = self.tasks.iter_mut().find(|task| task.kind == *kind) {
            task.progress = progress;
        }
    }

    /// Drop the running task of `kind` and add it to the finished ones.
    pub fn finish_task(&mut self, kind: &TaskKind, result: Result<(), String>) {
        let Some(ix) = self.tasks.iter().position(|task| task.kind == *kind) else {
            return;
        };
        let task = self.tasks.remove(ix);
        // Starts that had nothing to download are not worth mentioning, nor is what is gone.
        let is_quiet = match kind {
            TaskKind::Launch { .. } => task.progress.total_files == 0,
            TaskKind::Deletion { .. } => result.is_ok(),
            _ => false,
        };
        if is_quiet {
            return;
        }
        self.finished_tasks.insert(
            0,
            FinishedTask {
                kind: task.kind,
                instances: task.instances,
                finished_at: unix_now(),
                error: result.err(),
            },
        );
        self.finished_tasks.truncate(20);
    }

    pub fn drop_task(&mut self, kind: &TaskKind) {
        self.tasks.retain(|task| task.kind != *kind);
    }

    pub fn launch_task(&self, id: &str) -> Option<&ActiveTask> {
        self.tasks
            .iter()
            .find(|t| matches!(&t.kind, TaskKind::Launch { id: task_id, .. } if task_id == id))
    }

    pub fn is_installing_java(&self, major: u32) -> bool {
        self.tasks.iter().any(|task| task.kind == TaskKind::Java { major })
    }

    pub fn launcher_update_task(&self) -> Option<&ActiveTask> {
        self.tasks.iter().find(|task| matches!(task.kind, TaskKind::Update { .. }))
    }

    pub fn is_downloading_update(&self) -> bool {
        self.launcher_update_task().is_some()
    }

    /// Release channel currently followed by the updater.
    pub fn active_update_channel(&self) -> UpdateChannel {
        self.config.update_channel.unwrap_or_else(|| current_build().channel)
    }

    pub fn task_title(&self, kind: &TaskKind) -> SharedString {
        match kind {
            TaskKind::Launch { name, .. } => self.tf("downloads.launch", &[("name", name)]),
            TaskKind::Java { major } => self.tf("downloads.java", &[("n", &major.to_string())]),
            TaskKind::Job { title, .. } => title.clone().into(),
            TaskKind::Deletion { name, .. } => self.tf("downloads.delete", &[("name", name)]),
            TaskKind::Update { version } => self.tf("update.job", &[("version", version)]),
        }
    }

    // -------------------------------------------------------------------------
    // Accounts, stores and settings
    // -------------------------------------------------------------------------

    /// Nobody uses the launcher without an account.
    pub fn needs_setup(&self) -> bool {
        self.accounts.is_empty()
    }

    pub fn active_account(&self) -> Option<&AccountRecord> {
        self.accounts.iter().find(|a| a.active).or_else(|| self.accounts.first())
    }

    pub fn refresh_accounts(&mut self) {
        let accounts = self.launcher.accounts().list_accounts().map_err(AppError::from);
        if let Some(accounts) = self.check(accounts) {
            self.accounts = accounts;
        }
    }

    pub fn save_config(&mut self) {
        let result = self.launcher.save_config(&self.config);
        self.check(result);
        self.refresh_log_limits();
    }

    /// Tell the user when this is another version than last time.
    pub fn notice_update(&mut self, version: &str) {
        let last = std::mem::replace(&mut self.config.last_version, version.to_string());
        if last == version {
            return;
        }
        self.save_config();
        if !last.is_empty() {
            let title = self.tf("update.done", &[("version", version)]);
            self.notify(NoticeKind::Success, title, None);
        }
    }

    /// Read stores and plugins again after something about them changed.
    pub fn refresh_stores(&mut self) {
        let stores = self.launcher.db().list_stores();
        if let Some(stores) = self.check_db(stores) {
            self.stores = stores;
        }
        self.store_problems = self.launcher.store_problems();
        self.plugins = self.launcher.plugins();
        (self.themes, self.locales) = appearance_files(&self.launcher);
    }

    pub fn store(&self, id: &str) -> Option<&StoreConfigRecord> {
        self.stores.iter().find(|store| store.id == id)
    }

    pub fn store_name(&self, id: &str) -> SharedString {
        self.store(id).map_or_else(|| id.to_string(), |store| store.name.clone()).into()
    }
}

/// Themes and languages: bundled ones, those of plugins and the user's own.
fn appearance_files(launcher: &Launcher) -> (ThemeRegistry, LocaleRegistry) {
    let (themes, locales) = launcher.plugin_data_files();
    (
        ThemeRegistry::load(Some(&launcher.paths().themes_dir()), &themes),
        LocaleRegistry::load(Some(&launcher.paths().locales_dir()), &locales),
    )
}

#[cfg(test)]
pub mod tests {
    use std::sync::Arc;

    use super::*;
    use tempfile::TempDir;
    use xcvoxel_auth::{CompletedMinecraftAuth, MemoryVault};

    pub fn state() -> (TempDir, LauncherState) {
        let tmp = TempDir::new().expect("temp dir");
        let paths = LauncherPaths::from_root(tmp.path(), true);
        let launcher = Launcher::with_vault(paths, Arc::new(MemoryVault::default()));
        let state = LauncherState::new(launcher.expect("launcher")).expect("state");
        (tmp, state)
    }

    fn create(state: &mut LauncherState, name: &str, mc_version: &str, group: &str) -> String {
        let new = NewInstance {
            name: name.into(),
            mc_version: mc_version.into(),
            group: group.into(),
            ..NewInstance::default()
        };
        state.create_instance(new).expect("create").id
    }

    fn names(state: &LauncherState) -> Vec<String> {
        state
            .library_sections()
            .into_iter()
            .flat_map(|s| s.instances.into_iter().map(|i| i.name))
            .collect()
    }

    #[test]
    fn the_setup_stays_until_somebody_signs_in() {
        let (_tmp, mut state) = state();
        assert!(state.needs_setup());
        assert_eq!(state.setup, SetupStep::Language);
        state.notice_update("1.0.0");
        let mut again = LauncherState::new(state.launcher.clone()).expect("state");
        assert!(again.needs_setup());
        assert_eq!(again.setup, SetupStep::Account, "language and theme are chosen already");

        let player = CompletedMinecraftAuth {
            username: "Steve".into(),
            uuid: "1".into(),
            mc_access_token: "token".into(),
            mc_expires_in: 86400,
            skin_url: None,
        };
        let accounts = again.launcher.accounts().clone();
        let account = accounts.save_microsoft_account(&player, None).expect("save");
        again.refresh_accounts();
        assert!(!again.needs_setup());
        accounts.remove_account(&account.id).expect("remove");
        again.refresh_accounts();
        assert!(again.needs_setup());
    }

    #[test]
    fn new_instances_get_free_names_and_folders() {
        let (_tmp, mut state) = state();
        let first = create(&mut state, "", "26.3", "");
        create(&mut state, "", "26.3", "");
        assert_eq!(names(&state), ["Minecraft 26.3", "Minecraft 26.3 2"]);
        let inst = state.instance(&first).expect("instance").clone();
        assert_eq!(inst.group_name, DEFAULT_GROUP_NAME);
        assert!(state.game_dir(&inst).is_dir());
    }

    #[test]
    fn search_matches_name_version_and_loader_and_opens_collapsed_categories() {
        let (_tmp, mut state) = state();
        create(&mut state, "Survival", "26.3", "Games");
        create(&mut state, "Creative", "1.21.11", "Testing");
        state.toggle_group_collapsed("Games");

        state.search = "SURV".into();
        let sections = state.library_sections();
        assert_eq!(sections.len(), 1);
        assert!(!sections[0].group.collapsed);
        assert_eq!(names(&state), ["Survival"]);

        state.search = "1.21".into();
        assert_eq!(names(&state), ["Creative"]);
        state.search = "vanilla".into();
        assert_eq!(names(&state).len(), 2);
        state.search = "nothing".into();
        assert!(state.library_sections().is_empty());
    }

    #[test]
    fn categories_can_be_reordered_renamed_and_deleted() {
        let (_tmp, mut state) = state();
        for name in ["A", "B", "C"] {
            state.create_group(name);
        }
        create(&mut state, "One", "26.3", "C");
        let order = |state: &LauncherState| -> Vec<String> {
            state.groups.iter().map(|g| g.name.clone()).collect()
        };
        state.move_group("C", "A");
        assert_eq!(order(&state), ["C", "A", "B"]);
        state.move_group("C", "B");
        assert_eq!(order(&state), ["A", "B", "C"]);

        assert!(state.group_name_taken(" a ", None));
        assert!(!state.group_name_taken("a", Some("A")));
        state.rename_group("C", "Worlds");
        assert_eq!(state.instances[0].group_name, "Worlds");
        state.delete_group("Worlds");
        assert_eq!(state.instances[0].group_name, DEFAULT_GROUP_NAME);
    }

    #[test]
    fn several_instances_can_be_marked() {
        let (_tmp, mut state) = state();
        let ids: Vec<String> = [("One", "A"), ("Two", "A"), ("Three", "B"), ("Four", "C")]
            .map(|(name, group)| create(&mut state, name, "26.3", group))
            .into();
        state.mark_instance(&ids[1], false);
        state.mark_instance(&ids[3], true);
        assert_eq!(state.marked, ids[1..]);
        state.mark_instance(&ids[2], false);
        assert_eq!(state.marked, [ids[1].clone(), ids[3].clone()]);

        let marked = state.marked.clone();
        state.toggle_pinned(&marked[..1]);
        // One of them is not pinned yet.
        state.toggle_pinned(&marked);
        assert!(state.are_pinned(&marked) && state.pinned_instances().count() == 2);
        state.toggle_pinned(&marked);
        assert_eq!(state.pinned_instances().count(), 0);
        state.move_to_group(&marked, "B");
        assert_eq!(names(&state), ["One", "Three", "Two", "Four"]);

        // Closed categories are not part of it, and nothing that is gone.
        state.toggle_group_collapsed("A");
        state.mark_all_instances();
        assert_eq!(state.marked.len(), 3);
        state.launcher.db().delete_instance(&ids[2]).expect("delete");
        state.refresh_instances();
        assert_eq!(state.marked, marked);
        state.navigate(Page::Skins);
        assert!(state.marked.is_empty());
    }

    #[test]
    fn dragging_in_a_sorted_library_only_changes_the_category() {
        let (_tmp, mut state) = state();
        let ids: Vec<String> = [("B", "One"), ("A", "One"), ("C", "One"), ("D", "Two")]
            .map(|(name, group)| create(&mut state, name, "26.3", group))
            .into();
        state.config.library_sort = LibrarySort::Name;
        state.take_place(&ids[0], &ids[2]);
        state.take_place(&ids[0], &ids[3]);
        assert_eq!(names(&state), ["A", "C", "B", "D"]);
        // Over another category and back.
        state.drag_instance(&ids[0], "One", None);
        state.config.library_sort = LibrarySort::Manual;
        assert_eq!(names(&state), ["B", "A", "C", "D"]);
        state.take_place(&ids[0], &ids[2]);
        assert_eq!(names(&state), ["A", "C", "B", "D"]);
    }

    #[test]
    fn instances_other_programs_use_are_busy() {
        let (_tmp, mut state) = state();
        let id = create(&mut state, "One", "26.3", "");
        state.used_elsewhere.active.insert(id.clone());
        assert!(state.is_active(&id) && state.runs_elsewhere(&id) && !state.is_changing(&id));
        // The own start counts first.
        state.runs.insert(id.clone(), InstanceRunState::new(LaunchStage::Running, 0));
        assert!(state.is_active(&id) && !state.runs_elsewhere(&id));
        state.runs.clear();
        state.used_elsewhere = UsedElsewhere::default();
        assert!(!state.is_active(&id));
        state.used_elsewhere.changing.insert(id.clone());
        assert!(state.is_changing(&id) && !state.is_active(&id));
        assert_eq!(state.explain(&AppError::Busy), state.t("notice.busy").as_ref());
        assert_eq!(state.explain(&AppError::AlreadyRunning), state.t("notice.running").as_ref());
    }

    #[test]
    fn games_side_by_side_count_as_running_until_the_last_one_ended() {
        let mut run = InstanceRunState::new(LaunchStage::Running, 0);
        run.games = 2;
        assert!(run.end_game(Some(1), None));
        assert!(run.is_running() && run.crashed());
        assert!(!run.end_game(Some(0), None), "this one was closed");
        assert!(!run.is_active() && run.crashed(), "the crash can still be looked at");
    }

    #[test]
    fn running_games_hear_of_a_new_limit_for_their_log() {
        let (_tmp, mut state) = state();
        let id = create(&mut state, "One", "26.3", "");
        state.runs.insert(id.clone(), InstanceRunState::new(LaunchStage::Running, 0));
        state.config.game.log.max_lines = 5000;
        state.save_config();
        assert_eq!(state.runs[&id].log_limit, 5000);
        let log = xcvoxel_core::LogOptions { max_lines: 700, ..Default::default() };
        state.edit_settings(&id, |settings| settings.game.log = Some(log));
        assert_eq!(state.runs[&id].log_limit, 700);
    }

    #[test]
    fn deleting_the_open_instance_leaves_its_page() {
        let (_tmp, mut state) = state();
        let id = create(&mut state, "One", "26.3", "");
        state.navigate(Page::Skins);
        state.navigate(Page::Instance(id.clone(), InstanceTab::Content(ContentKind::Mod)));
        let browse = Browse { content: ContentType::Mod, instance: Some(id.clone()) };
        state.navigate(Page::Discover(browse));
        state.launcher.db().delete_instance(&id).expect("delete");
        state.refresh_instances();
        assert_eq!(*state.page(), Page::Skins);
        assert!(state.instances.is_empty() && !state.can_go(true));
    }

    #[test]
    fn pages_go_back_and_forward_like_in_a_browser() {
        let (_tmp, mut state) = state();
        let id = create(&mut state, "One", "26.3", "");
        let [content, log] = [InstanceTab::Content(ContentKind::Mod), InstanceTab::Log]
            .map(|tab| Page::Instance(id.clone(), tab));
        state.navigate(content.clone());
        state.navigate(log.clone());
        state.navigate(log);
        state.go(false);
        assert_eq!(*state.page(), content);
        assert!(state.can_go(true));
        // Another page takes the place of everything that was ahead.
        state.navigate(Page::Skins);
        assert!(!state.can_go(true));

        // Pages of instances that are gone are skipped.
        state.launcher.db().delete_instance(&id).expect("delete");
        state.refresh_instances();
        state.go(false);
        assert_eq!(*state.page(), Page::Library);
        assert!(!state.can_go(false));
        state.go(true);
        assert_eq!(*state.page(), Page::Skins);
    }

    #[test]
    fn finished_tasks_skip_starts_without_a_download() {
        let (_tmp, mut state) = state();
        let launch = TaskKind::Launch { id: "a".into(), name: "A".into() };
        state.start_task(launch.clone(), vec!["a".into()], Vec::new());
        assert!(!state.is_changing("a"));
        state.finish_task(&launch, Ok(()));
        assert!(state.tasks.is_empty() && state.finished_tasks.is_empty());

        let job = TaskKind::Job { id: 1, title: "Pack".into() };
        state.start_task(job.clone(), vec!["a".into()], Vec::new());
        assert!(state.is_changing("a"));
        let progress =
            DownloadProgress { downloaded_bytes: 50, total_bytes: 100, ..Default::default() };
        state.update_task(&job, progress);
        assert_eq!(state.tasks[0].percent(), Some(50.0));
        state.finish_task(&job, Err("no network".into()));
        assert_eq!(state.finished_tasks[0].error.as_deref(), Some("no network"));
    }

    #[test]
    fn log_buffer_honors_custom_and_unlimited_limits() {
        let mut buf = LogBuffer::default();
        for i in 0..25 {
            buf.push_with_limit(LogStream::Stdout, format!("line {i}"), 10);
        }
        assert!(buf.numbers().len() <= 10);
        assert_eq!(buf.numbers().end, 25);
        for number in buf.numbers() {
            let line = buf.get(number).map(|(_, line)| line.to_string());
            assert_eq!(line, Some(format!("line {number}")));
        }
        assert!(buf.get(0).is_none(), "dropped");

        let mut unlimited = LogBuffer::default();
        for i in 0..50 {
            unlimited.push_with_limit(LogStream::Stdout, format!("u {i}"), 0);
        }
        assert_eq!(unlimited.numbers(), 0..50);
    }
}
