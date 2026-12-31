//! What of this computer takes part in the sync between devices, and how it is replaced.
//!
//! Every thing has a key, such as `instances/<folder>/config/<file>`. Keys that arrive are checked
//! by the same rules as those that are sent, so nobody can put a file where none belongs.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;
use xcvoxel_core::{
    CardsConfig, DEFAULT_GROUP_NAME, DiscoverConfig, GraphicsBackend, InstanceRecord,
    InstanceSyncConfig, LauncherConfig, LibraryLayout, LoaderKind, LocalSyncConfig, Motion,
    PlaytimeConfig, ScreenshotsConfig, StoreConfigRecord, StoreTrustTier, ThemeOverrides,
    UiDensity, UpdateChannel, copy_game_dir, is_portable_name, normalize_game_path, profile_slug,
    safe_join, unix_now, write_file_atomic,
};
use xcvoxel_db::Database;
use xcvoxel_instance::{
    ContentIndex, ContentKind, CustomPatch, InstanceSettings, LinkedPack, worlds,
};
use xcvoxel_net::verify_file;
use xcvoxel_sync::local::{is_synced_path, list_synced, modified_at};
use xcvoxel_sync::{
    BackupStore, BackupWriter, DeviceSyncCategories, DeviceSyncConfig, HashCache, LocalItem,
    LocalSide, LocalSnapshot, Scope, SyncError, SyncProblem, SyncResult, SyncedPlaySession,
};

use crate::busy::InstanceGuard;
use crate::error::{AppError, AppResult};
use crate::launcher::{Launcher, lock};
use crate::unfinished::Unfinished;

/// Mods keep whole databases in `config`.
const MAX_CONFIG_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_SHARED_PACK_BYTES: u64 = 25 * 1024 * 1024;
/// Ending of the files that say where a mod came from.
const INDEX_SUFFIX: &str = ".xcv.toml";

/// What a key stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place<'a> {
    Config,
    Stores,
    Playtime,
    Profiles,
    Theme(&'a str),
    Skin(&'a str),
    /// A file of a sync profile.
    Profile(&'a str, &'a str),
    /// Something of the instance in this folder.
    Instance(&'a str, Part<'a>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part<'a> {
    /// That it exists, and what it is.
    Recipe,
    Index(ContentKind, &'a str),
    Patch(&'a str),
    Config(&'a str),
    /// A file below a folder the user chose.
    Custom(&'a str),
    World(&'a str),
}

/// Reads a key. `None` for everything this version does not know or allow.
fn place(key: &str) -> Option<Place<'_>> {
    let below = |start: &str| key.strip_prefix(start).filter(|rel| is_synced_path(rel));
    match key {
        "launcher/portable_config.json" => return Some(Place::Config),
        "launcher/stores.json" => return Some(Place::Stores),
        "launcher/playtime.json" => return Some(Place::Playtime),
        "profiles/profiles.toml" => return Some(Place::Profiles),
        _ => {}
    }
    if let Some(rel) = below("launcher/themes/") {
        return rel.ends_with(".toml").then_some(Place::Theme(rel));
    }
    if let Some(rel) = below("launcher/skins/") {
        return Some(Place::Skin(rel));
    }
    if let Some(rest) = below("profiles/") {
        let (id, rel) = rest.split_once('/')?;
        return (profile_slug(id) == id).then_some(Place::Profile(id, rel));
    }
    let (slug, inner) = key.strip_prefix("instances/")?.split_once('/')?;
    let (folder, rel) = inner.split_once('/').unwrap_or((inner, ""));
    let part = match folder {
        "recipe.json" if rel.is_empty() => Part::Recipe,
        _ if !is_synced_path(rel) => return None,
        ".index" => {
            let (kind, file) = rel.split_once('/')?;
            let kind = ContentKind::ALL.into_iter().find(|known| known.dir_name() == kind)?;
            Part::Index(kind, file.strip_suffix(INDEX_SUFFIX).filter(|name| !name.contains('/'))?)
        }
        "patches" => Part::Patch(rel),
        "config" => Part::Config(rel),
        "custom" => Part::Custom(rel).filter_allowed()?,
        "worlds" if !rel.contains('/') => Part::World(rel),
        _ => return None,
    };
    (is_portable_name(slug) && !slug.starts_with('.')).then_some(Place::Instance(slug, part))
}

impl Part<'_> {
    /// Files somebody may choose: not in the folder of mods, and not what is synced anyway.
    fn filter_allowed(self) -> Option<Self> {
        let Self::Custom(rel) = self else { return Some(self) };
        let first = rel.split('/').next().unwrap_or(rel);
        let is_own_kind = first.eq_ignore_ascii_case("config")
            // Whole worlds have their own keys.
            || (first.eq_ignore_ascii_case("saves") && rel.split('/').count() < 3);
        (normalize_game_path(rel, true).as_deref() == Some(rel) && !is_own_kind).then_some(self)
    }
}

/// Files and worlds the user chose in an instance.
#[derive(Debug, Default)]
struct Chosen {
    all_worlds: bool,
    worlds: BTreeSet<String>,
    /// Other files and folders of the game's folder. Those of `config` are always synced, but
    /// large ones only if they are chosen.
    paths: BTreeSet<String>,
}

impl Chosen {
    fn new<'a>(paths: impl Iterator<Item = &'a String>) -> Self {
        let mut chosen = Self::default();
        for path in paths.filter_map(|path| normalize_game_path(path, true)) {
            let parts: Vec<&str> = path.split('/').collect();
            match parts.as_slice() {
                ["saves"] => chosen.all_worlds = true,
                ["saves", world] => drop(chosen.worlds.insert((*world).to_string())),
                _ => drop(chosen.paths.insert(path)),
            }
        }
        chosen
    }

    fn has_world(&self, name: &str) -> bool {
        self.all_worlds || self.worlds.contains(name)
    }

    fn has_file(&self, rel: &str) -> bool {
        self.paths.iter().any(|path| {
            rel.strip_prefix(path.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
    }
}

/// What is known about an instance with a certain folder.
#[derive(Clone)]
enum Presence {
    Missing,
    Unreadable,
    /// The user took it out of the sync.
    Declined,
    Synced(Arc<Chosen>),
}

/// Strictly machine-independent subset of [`LauncherConfig`] synced across devices.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PortableLauncherConfig {
    theme_id: String,
    theme_colors: ThemeOverrides,
    locale: String,
    density: UiDensity,
    motion: Motion,
    library_layout: LibraryLayout,
    discover: DiscoverConfig,
    project_cards: CardsConfig,
    screenshots: ScreenshotsConfig,
    wrap_logs: bool,
    playtime: PlaytimeConfig,
    look_for_updates: bool,
    auto_download_updates: bool,
    update_channel: Option<UpdateChannel>,
    keys: BTreeMap<String, String>,
}

impl Default for PortableLauncherConfig {
    fn default() -> Self {
        Self::from_launcher(&LauncherConfig::default())
    }
}

impl PortableLauncherConfig {
    fn from_launcher(cfg: &LauncherConfig) -> Self {
        Self {
            theme_id: cfg.theme_id.clone(),
            theme_colors: cfg.theme_colors.clone(),
            locale: cfg.locale.clone(),
            density: cfg.density,
            motion: cfg.motion,
            library_layout: cfg.library_layout,
            discover: cfg.discover.clone(),
            project_cards: cfg.project_cards.clone(),
            screenshots: cfg.screenshots,
            wrap_logs: cfg.wrap_logs,
            playtime: cfg.playtime.clone(),
            look_for_updates: cfg.look_for_updates,
            auto_download_updates: cfg.auto_download_updates,
            update_channel: cfg.update_channel,
            keys: cfg.keys.clone(),
        }
    }

    fn apply_to(&self, cfg: &mut LauncherConfig) {
        cfg.theme_id = self.theme_id.clone();
        cfg.theme_colors = self.theme_colors.clone();
        cfg.locale = self.locale.clone();
        cfg.density = self.density;
        cfg.motion = self.motion;
        cfg.library_layout = self.library_layout;
        cfg.discover = self.discover.clone();
        cfg.project_cards = self.project_cards.clone();
        cfg.screenshots = self.screenshots;
        cfg.wrap_logs = self.wrap_logs;
        cfg.playtime = self.playtime.clone();
        cfg.look_for_updates = self.look_for_updates;
        cfg.auto_download_updates = self.auto_download_updates;
        cfg.update_channel = self.update_channel;
        cfg.keys = self.keys.clone();
    }
}

/// Portable instance recipe synced across devices (no local paths, RAM, or Java paths).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct PortableInstanceRecipe {
    slug: String,
    name: String,
    group_name: String,
    mc_version: String,
    loader: LoaderKind,
    loader_version: Option<String>,
    icon_key: String,
    plate: String,
    banner: String,
    pinned: bool,
    sort_order: i32,
    notes: String,
    lwjgl_version: Option<String>,
    pack: Option<LinkedPack>,
    patches: Vec<CustomPatch>,
    sync: InstanceSyncConfig,
}

impl Default for PortableInstanceRecipe {
    fn default() -> Self {
        Self {
            slug: String::new(),
            name: String::new(),
            group_name: DEFAULT_GROUP_NAME.to_string(),
            mc_version: String::new(),
            loader: LoaderKind::Vanilla,
            loader_version: None,
            icon_key: String::new(),
            plate: String::new(),
            banner: String::new(),
            pinned: false,
            sort_order: 0,
            notes: String::new(),
            lwjgl_version: None,
            pack: None,
            patches: Vec::new(),
            sync: InstanceSyncConfig::default(),
        }
    }
}

/// This computer during one sync.
pub(crate) struct ThisComputer {
    launcher: Launcher,
    categories: DeviceSyncCategories,
    custom_paths: Vec<String>,
    staging: Unfinished,
    known: Mutex<HashMap<String, Presence>>,
    hashes: Mutex<HashCache>,
    reason: &'static str,
    backup: Mutex<Option<BackupWriter>>,
}

/// Collects a snapshot and what is wrong with it.
struct Look<'a> {
    computer: &'a ThisComputer,
    local: LocalSnapshot,
    problems: Vec<SyncProblem>,
}

impl Look<'_> {
    /// Nothing can be said about something, or about everything below it.
    fn later(&mut self, key: &str, err: &dyn std::fmt::Display) {
        self.local.later.insert(key.to_string());
        self.problems.push(SyncProblem { key: key.to_string(), message: err.to_string() });
    }

    fn add(&mut self, key: String, item: SyncResult<LocalItem>) {
        match item {
            Ok(item) => drop(self.local.items.insert(key, item)),
            Err(SyncError::NotNow(_)) => drop(self.local.later.insert(key)),
            Err(err) => self.later(&key, &err),
        }
    }

    fn add_file(&mut self, key: String, path: &Path) {
        let item = lock(&self.computer.hashes).item(path);
        self.add(key, item);
    }

    /// All files below a folder whose keys are allowed.
    fn add_folder(&mut self, start: &str, folder: &Path, limit: u64) {
        if !folder.exists() {
            // A link that leads nowhere right now, for example to another drive.
            if folder.symlink_metadata().is_ok() {
                self.local.later.insert(start.to_string());
            }
            return;
        }
        let files = match list_synced(folder) {
            Ok(files) => files,
            Err(err) => return self.later(start, &err),
        };
        for (rel, path) in files {
            let key = format!("{start}{rel}");
            if place(&key).is_none() || self.local.items.contains_key(&key) {
                continue;
            }
            if fs::metadata(&path).is_ok_and(|meta| meta.len() > limit) {
                self.local.later.insert(key);
            } else {
                self.add_file(key, &path);
            }
        }
    }
}

impl ThisComputer {
    /// `reason` is the name of the backups.
    pub fn new(
        launcher: Launcher,
        cfg: &DeviceSyncConfig,
        reason: &'static str,
    ) -> AppResult<Self> {
        Ok(Self {
            categories: cfg.categories.clone(),
            custom_paths: cfg.custom_paths.clone(),
            staging: launcher.staging()?,
            known: Mutex::default(),
            hashes: Mutex::new(HashCache::load(&hashes_file(&launcher))),
            reason,
            backup: Mutex::default(),
            launcher,
        })
    }

    fn instance(&self, slug: &str) -> AppResult<Option<InstanceRecord>> {
        Ok(self.launcher.instances()?.into_iter().find(|inst| inst.slug == slug))
    }

    fn presence(&self, slug: &str) -> Presence {
        if let Some(known) = lock(&self.known).get(slug) {
            return known.clone();
        }
        let presence = match self.instance(slug) {
            Err(_) => Presence::Unreadable,
            Ok(None) => Presence::Missing,
            Ok(Some(inst)) => match self.launcher.settings(&inst) {
                Err(_) => Presence::Unreadable,
                Ok(settings) if !settings.sync.device_sync => Presence::Declined,
                Ok(settings) => {
                    let own = &settings.sync.device_custom_paths;
                    Presence::Synced(Arc::new(Chosen::new(self.custom_paths.iter().chain(own))))
                }
            },
        };
        lock(&self.known).insert(slug.to_string(), presence.clone());
        presence
    }

    // ---- What is there ----------------------------------------------------------------------

    pub fn snapshot(&self) -> AppResult<(LocalSnapshot, Vec<SyncProblem>)> {
        let mut look =
            Look { computer: self, local: LocalSnapshot::default(), problems: Vec::new() };
        let (launcher, paths) = (&self.launcher, self.launcher.paths());
        let mut documents = Vec::new();
        if self.categories.launcher {
            documents.push(("launcher/portable_config.json", Place::Config));
            look.add_folder("launcher/themes/", &paths.themes_dir(), MAX_CONFIG_FILE_BYTES);
            look.add_folder("launcher/skins/", &paths.skins_dir(), MAX_CONFIG_FILE_BYTES);
        }
        if self.categories.stores_and_plugins {
            documents.push(("launcher/stores.json", Place::Stores));
        }
        if self.categories.playtime {
            documents.push(("launcher/playtime.json", Place::Playtime));
        }
        if self.categories.profiles {
            documents.push(("profiles/profiles.toml", Place::Profiles));
            for profile in &launcher.local_sync_config().profiles {
                let start = format!("profiles/{}/", profile.id);
                look.add_folder(
                    &start,
                    &launcher.sync_profile_dir(&profile.id)?,
                    MAX_SHARED_PACK_BYTES,
                );
            }
        }
        for (key, place) in documents {
            match self.document(place) {
                Ok(item) => look.add(key.to_string(), Ok(item)),
                Err(err) => look.later(key, &err),
            }
        }
        if self.categories.instances {
            for inst in launcher.instances()? {
                self.look_at_instance(&inst, &mut look);
            }
        }
        // Without them, the next sync only takes longer.
        let _ = lock(&self.hashes).save(&hashes_file(launcher));
        Ok((look.local, look.problems))
    }

    fn look_at_instance(&self, inst: &InstanceRecord, look: &mut Look<'_>) {
        let start = format!("instances/{}/", inst.slug);
        // Files of a running game are only half written.
        let _guard = match self.launcher.hold(&inst.id) {
            Ok(guard) => guard,
            Err(AppError::Busy | AppError::AlreadyRunning) => {
                look.local.later.insert(start);
                return;
            }
            Err(err) => return look.later(&start, &err),
        };
        let chosen = match self.presence(&inst.slug) {
            Presence::Synced(chosen) => chosen,
            Presence::Missing | Presence::Declined => return,
            Presence::Unreadable => {
                let name = &inst.name;
                return look.later(&start, &format!("the settings of {name} cannot be read"));
            }
        };
        let (dir, game_dir) = (self.launcher.instance_dir(inst), self.launcher.game_dir(inst));
        if !game_dir.is_dir() {
            look.local.later.insert(start);
            return;
        }
        match self.recipe(inst) {
            Ok(recipe) => look.add(format!("{start}recipe.json"), Ok(recipe)),
            Err(err) => return look.later(&start, &err),
        }
        // The names of folders for content are part of the keys.
        look.add_folder(&format!("{start}.index/"), &dir.join(".index"), MAX_CONFIG_FILE_BYTES);
        look.add_folder(&format!("{start}patches/"), &dir.join("patches"), MAX_CONFIG_FILE_BYTES);
        for rel in &chosen.paths {
            let Ok(path) = safe_join(&game_dir, rel) else { continue };
            let is_config = rel == "config" || rel.starts_with("config/");
            let key = format!("{start}{}{rel}", if is_config { "" } else { "custom/" });
            if path.is_file() {
                if place(&key).is_some() {
                    look.add_file(key, &path);
                }
            } else {
                look.add_folder(&format!("{key}/"), &path, u64::MAX);
            }
        }
        let config = game_dir.join("config");
        look.add_folder(&format!("{start}config/"), &config, MAX_CONFIG_FILE_BYTES);
        for name in self.worlds(&game_dir, &chosen) {
            let (key, world) = (format!("{start}worlds/{name}"), game_dir.join("saves").join(name));
            if place(&key).is_none() || world.symlink_metadata().is_err() {
                continue;
            }
            if world.join("level.dat").is_file() {
                let item = lock(&self.hashes).world(&world);
                look.add(key, item);
            } else {
                look.local.later.insert(key);
            }
        }
    }

    fn worlds(&self, game_dir: &Path, chosen: &Chosen) -> BTreeSet<String> {
        let mut names = chosen.worlds.clone();
        if chosen.all_worlds {
            let folders = fs::read_dir(game_dir.join("saves")).into_iter().flatten().flatten();
            let folders = folders.filter(|entry| entry.path().join("level.dat").is_file());
            names.extend(folders.filter_map(|entry| entry.file_name().into_string().ok()));
        }
        names
    }

    /// Things the launcher keeps in another form than the vault.
    fn document(&self, place: Place<'_>) -> AppResult<LocalItem> {
        let launcher = &self.launcher;
        let database = launcher.paths().database_file();
        match place {
            Place::Config => {
                let own = PortableLauncherConfig::from_launcher(&launcher.config());
                let bytes = serde_json::to_vec_pretty(&own)?;
                // The language comes from the system at first.
                let default = PortableLauncherConfig {
                    locale: own.locale.clone(),
                    ..PortableLauncherConfig::default()
                };
                let untouched = serde_json::to_vec_pretty(&default)? == bytes;
                let time = modified_at(&launcher.paths().config_file());
                Ok(LocalItem { untouched, ..LocalItem::bytes(bytes, time) })
            }
            Place::Stores => {
                let bytes = stores_as_json(launcher.db().list_stores()?)?;
                let untouched =
                    stores_as_json(Database::open_in_memory()?.list_stores()?)? == bytes;
                Ok(LocalItem { untouched, ..LocalItem::bytes(bytes, modified_at(&database)) })
            }
            Place::Playtime => {
                let slugs: HashMap<String, String> =
                    launcher.instances()?.into_iter().map(|inst| (inst.id, inst.slug)).collect();
                let games = launcher.db().play_sessions(0)?.into_iter().filter_map(|game| {
                    Some(SyncedPlaySession {
                        instance_slug: slugs.get(&game.instance_id)?.clone(),
                        started_at: game.started_at,
                        ended_at: Some(game.ended_at),
                        exit_code: None,
                    })
                });
                let games: BTreeSet<SyncedPlaySession> = games.collect();
                Ok(LocalItem::bytes(serde_json::to_vec_pretty(&games)?, modified_at(&database)))
            }
            Place::Profiles => {
                let file = launcher.paths().sync_config_file();
                // Without the file, there is only the default profile.
                let bytes = match fs::read(&file) {
                    Ok(bytes) => bytes,
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                    Err(err) => return Err(AppError::io(file)(err)),
                };
                let untouched =
                    LocalSyncConfig::load_or_default(&file)? == LocalSyncConfig::default();
                Ok(LocalItem { untouched, ..LocalItem::bytes(bytes, modified_at(&file)) })
            }
            Place::Instance(slug, Part::Recipe) => match self.instance(slug)? {
                Some(inst) => self.recipe(&inst),
                None => Err(AppError::NoInstance(slug.to_string())),
            },
            _ => Err(AppError::Other("this is a file".into())),
        }
    }

    fn recipe(&self, inst: &InstanceRecord) -> AppResult<LocalItem> {
        let settings = self.launcher.settings(inst)?;
        let sync = settings.effective_sync();
        let recipe = PortableInstanceRecipe {
            slug: inst.slug.clone(),
            name: inst.name.clone(),
            group_name: inst.group_name.clone(),
            mc_version: inst.mc_version.clone(),
            loader: inst.loader,
            loader_version: inst.loader_version.clone(),
            icon_key: inst.icon_key.clone(),
            plate: inst.plate.clone(),
            banner: inst.banner.clone(),
            pinned: inst.pinned,
            sort_order: inst.sort_order,
            notes: settings.notes,
            lwjgl_version: settings.lwjgl_version,
            pack: settings.pack,
            patches: settings.patches,
            sync,
        };
        let file = self.launcher.instance_dir(inst).join("instance.toml");
        let changed = inst.updated_at.max(if file.is_file() { modified_at(&file) } else { 0 });
        Ok(LocalItem::bytes(serde_json::to_vec_pretty(&recipe)?, changed))
    }

    // ---- Replacing it -----------------------------------------------------------------------

    /// Where the file or folder of a key is. `None` for what is not kept as a file.
    fn path(&self, place: Place<'_>) -> AppResult<Option<PathBuf>> {
        let paths = self.launcher.paths();
        let (folder, rel) = match place {
            Place::Config | Place::Stores | Place::Playtime | Place::Profiles => return Ok(None),
            Place::Theme(rel) => (paths.themes_dir(), rel),
            Place::Skin(rel) => (paths.skins_dir(), rel),
            Place::Profile(id, rel) => (self.launcher.sync_profile_dir(id)?, rel),
            Place::Instance(slug, part) => {
                let dir = safe_join(&paths.instances_dir(), slug)?;
                match part {
                    Part::Recipe => return Ok(None),
                    Part::Index(kind, name) => {
                        let index = dir.join(".index").join(kind.dir_name());
                        return Ok(Some(safe_join(&index, &format!("{name}{INDEX_SUFFIX}"))?));
                    }
                    Part::Patch(rel) => (dir.join("patches"), rel),
                    Part::Config(rel) => (dir.join("minecraft/config"), rel),
                    Part::Custom(rel) => (dir.join("minecraft"), rel),
                    Part::World(name) => (dir.join("minecraft/saves"), name),
                }
            }
        };
        Ok(Some(safe_join(&folder, rel)?))
    }

    /// Hash of what is there now.
    fn current(&self, place: Place<'_>) -> AppResult<Option<String>> {
        let item = match (self.path(place)?, place) {
            (None, Place::Instance(slug, Part::Recipe)) if self.instance(slug)?.is_none() => {
                return Ok(None);
            }
            (None, _) => self.document(place)?,
            (Some(path), _) if path.symlink_metadata().is_err() => return Ok(None),
            (Some(path), Place::Instance(_, Part::World(_))) => lock(&self.hashes).world(&path)?,
            (Some(path), _) => lock(&self.hashes).item(&path)?,
        };
        Ok(Some(item.file.sha256))
    }

    /// Keep the game of an instance from starting while its files change.
    fn hold(&self, place: Place<'_>) -> AppResult<Option<InstanceGuard>> {
        let Place::Instance(slug, part) = place else { return Ok(None) };
        match self.instance(slug)? {
            Some(inst) => Ok(Some(self.launcher.hold(&inst.id)?)),
            None if part == Part::Recipe => Ok(None),
            None => Err(AppError::NoInstance(slug.to_string())),
        }
    }

    fn save_copy(&self, key: &str, place: Place<'_>) -> AppResult<()> {
        let path = self.path(place)?;
        if let (Place::Instance(slug, Part::World(_)), Some(world)) = (place, &path) {
            // Next to the other backups of the world, where the user finds it.
            let dir = safe_join(&self.launcher.paths().instances_dir(), slug)?;
            worlds::create_managed_backup(world, &dir.join("minecraft"), Some(self.reason))?;
            return Ok(());
        }
        let mut backup = lock(&self.backup);
        let backup = match &mut *backup {
            Some(backup) => backup,
            none => {
                let store = BackupStore::new(self.launcher.paths().sync_backups_dir());
                none.insert(store.start(self.reason)?)
            }
        };
        match path {
            Some(path) => backup.add_file(key, &path)?,
            None => {
                let content = self.document(place)?.content;
                if let xcvoxel_sync::Content::Bytes(bytes) = content {
                    backup.add_bytes(key, &bytes)?;
                }
            }
        }
        Ok(())
    }

    /// Put something downloaded into its place. `expected` is what was there when it was
    /// compared, or `None` to replace whatever is there.
    fn replace(
        &self,
        key: &str,
        staged: &Path,
        expected: Option<Option<&str>>,
    ) -> AppResult<Option<Vec<u8>>> {
        let place = place(key).ok_or_else(|| AppError::Other(format!("{key} is not allowed")))?;
        let _guard = self.hold(place)?;
        let current = self.current(place)?;
        if expected.is_some_and(|expected| expected != current.as_deref()) {
            return Err(SyncError::NotNow(format!("{key} was changed meanwhile")).into());
        }
        // Games are only added.
        if current.is_some() && place != Place::Playtime {
            self.save_copy(key, place)?;
        }
        let Some(target) = self.path(place)? else {
            self.apply_document(place, &fs::read(staged).map_err(AppError::io(staged))?)?;
            return Ok(match self.document(place)?.content {
                xcvoxel_sync::Content::Bytes(bytes) => Some(bytes),
                _ => None,
            });
        };
        let outdated = self.tracked_file(place);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(AppError::io(parent))?;
        }
        if matches!(place, Place::Instance(_, Part::World(_))) {
            self.swap_folder(staged, &target)?;
        } else if fs::rename(staged, &target).is_err() {
            // On another drive.
            write_file_atomic(&target, &fs::read(staged).map_err(AppError::io(staged))?)?;
        }
        // The file of the version before would count as the new one.
        if let Some(outdated) =
            outdated.filter(|file| self.tracked_file(place).as_ref() != Some(file))
        {
            fs::remove_file(&outdated).map_err(AppError::io(outdated))?;
        }
        Ok(None)
    }

    fn remove(&self, key: &str, expected: &str) -> AppResult<()> {
        let place = place(key).ok_or_else(|| AppError::Other(format!("{key} is not allowed")))?;
        let _guard = self.hold(place)?;
        let Some(target) = self.path(place)? else {
            return Err(AppError::Other(format!("{key} cannot be deleted")));
        };
        if self.current(place)?.as_deref() != Some(expected) {
            return Err(SyncError::NotNow(format!("{key} was changed meanwhile")).into());
        }
        self.save_copy(key, place)?;
        if target.is_dir() {
            let aside = self.staging.path().join(Uuid::new_v4().to_string());
            if fs::rename(&target, aside).is_err() {
                fs::remove_dir_all(&target).map_err(AppError::io(&target))?;
            }
            return Ok(());
        }
        // Without it, the launcher would no longer know where the mod came from.
        if let Some(file) = self.tracked_file(place) {
            fs::remove_file(&file).map_err(AppError::io(file))?;
        }
        fs::remove_file(&target).map_err(AppError::io(&target))?;
        // Only works while they are empty.
        let folders = key.split('/').count().saturating_sub(4);
        for folder in target.ancestors().skip(1).take(folders) {
            if fs::remove_dir(folder).is_err() {
                break;
            }
        }
        Ok(())
    }

    /// The mod or pack an entry of the index is about, if it is really the store's file.
    fn tracked_file(&self, place: Place<'_>) -> Option<PathBuf> {
        let Place::Instance(slug, Part::Index(kind, name)) = place else { return None };
        let dir = safe_join(&self.launcher.paths().instances_dir(), slug).ok()?;
        let entry = ContentIndex::new(&dir).get(kind, name)?;
        let hash = entry.hashes.best()?;
        let folder = dir.join("minecraft").join(kind.dir_name());
        ["", ".disabled"]
            .iter()
            .filter_map(|ending| safe_join(&folder, &format!("{name}{ending}")).ok())
            .find(|file| file.is_file() && verify_file(file, &hash).unwrap_or(false))
    }

    /// Exchange the folder of a world. If the new one cannot be put there, the old one comes back.
    fn swap_folder(&self, staged: &Path, target: &Path) -> AppResult<()> {
        let aside = self.staging.path().join(Uuid::new_v4().to_string());
        let is_there = target.exists();
        if is_there {
            move_folder(target, &aside)?;
        }
        let moved = move_folder(staged, target);
        if moved.is_err() && is_there {
            let _ = fs::remove_dir_all(target);
            move_folder(&aside, target)?;
        }
        moved
    }

    fn apply_document(&self, place: Place<'_>, bytes: &[u8]) -> AppResult<()> {
        let launcher = &self.launcher;
        match place {
            Place::Config => {
                let portable: PortableLauncherConfig = serde_json::from_slice(bytes)?;
                let mut cfg = launcher.config();
                portable.apply_to(&mut cfg);
                launcher.save_config(&cfg)
            }
            Place::Stores => launcher.apply_stores(bytes),
            Place::Playtime => launcher.add_games(serde_json::from_slice(bytes)?),
            Place::Profiles => Ok(write_file_atomic(&launcher.paths().sync_config_file(), bytes)?),
            Place::Instance(slug, Part::Recipe) => {
                launcher.apply_instance_recipe(slug, serde_json::from_slice(bytes)?)?;
                lock(&self.known).remove(slug);
                Ok(())
            }
            _ => Err(AppError::Other("this is a file".into())),
        }
    }

    /// Put back a copy of a backup.
    pub fn restore(&self, key: &str, copy: &Path) -> AppResult<()> {
        // XCVoxel 0.1.1 had two keys for some files.
        let key = key.replacen("/custom/config/", "/config/", 1);
        let staged = self.staging.path().join(Uuid::new_v4().to_string());
        fs::copy(copy, &staged).map_err(AppError::io(copy))?;
        self.replace(&key, &staged, None).map(drop)
    }
}

impl LocalSide for ThisComputer {
    fn scope(&self, key: &str) -> Scope {
        let is_chosen = |chosen: bool| if chosen { Scope::In } else { Scope::Out };
        match place(key) {
            None => Scope::Out,
            Some(Place::Config | Place::Theme(_) | Place::Skin(_)) => {
                is_chosen(self.categories.launcher)
            }
            Some(Place::Stores) => is_chosen(self.categories.stores_and_plugins),
            Some(Place::Playtime) => is_chosen(self.categories.playtime),
            Some(Place::Profiles) => is_chosen(self.categories.profiles),
            Some(Place::Profile(id, _)) => is_chosen(
                self.categories.profiles && self.launcher.local_sync_config().profile(id).is_some(),
            ),
            Some(Place::Instance(..)) if !self.categories.instances => Scope::Out,
            Some(Place::Instance(slug, part)) => match (self.presence(slug), part) {
                (Presence::Unreadable, _) => Scope::Later,
                (Presence::Declined, _) => Scope::Declined,
                (Presence::Missing, part) => is_chosen(part == Part::Recipe),
                (Presence::Synced(chosen), Part::World(name)) => is_chosen(chosen.has_world(name)),
                (Presence::Synced(chosen), Part::Custom(rel)) => is_chosen(chosen.has_file(rel)),
                (Presence::Synced(_), _) => Scope::In,
            },
        }
    }

    fn staging(&self) -> &Path {
        self.staging.path()
    }

    fn write(
        &self,
        key: &str,
        staged: &Path,
        expected: Option<&str>,
    ) -> SyncResult<Option<Vec<u8>>> {
        self.replace(key, staged, Some(expected)).map_err(for_sync)
    }

    fn delete(&self, key: &str, expected: &str) -> SyncResult<()> {
        self.remove(key, expected).map_err(for_sync)
    }
}

fn for_sync(err: AppError) -> SyncError {
    match err {
        AppError::Sync(err) => err,
        AppError::Busy | AppError::AlreadyRunning => SyncError::NotNow(err.to_string()),
        err => SyncError::Local(err.to_string()),
    }
}

fn hashes_file(launcher: &Launcher) -> PathBuf {
    launcher.paths().cache_dir().join("sync-hashes.json")
}

fn move_folder(from: &Path, to: &Path) -> AppResult<()> {
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    copy_game_dir(from, to)?;
    fs::remove_dir_all(from).map_err(AppError::io(from))
}

/// Stores in the order of their ids. When one was added is only of interest here.
fn stores_as_json(stores: Vec<StoreConfigRecord>) -> AppResult<Vec<u8>> {
    let mut by_id = BTreeMap::new();
    for store in stores {
        let id = store.id.clone();
        let mut store = serde_json::to_value(store)?;
        if let Value::Object(fields) = &mut store {
            fields.remove("created_at");
        }
        by_id.insert(id, store);
    }
    Ok(serde_json::to_vec_pretty(&by_id.into_values().collect::<Vec<_>>())?)
}

impl Launcher {
    fn apply_stores(&self, bytes: &[u8]) -> AppResult<()> {
        let mut stores: Vec<StoreConfigRecord> = Vec::new();
        for mut store in serde_json::from_slice::<Vec<Value>>(bytes)? {
            if let Value::Object(fields) = &mut store {
                fields.insert("created_at".into(), unix_now().into());
            }
            stores.push(serde_json::from_value(store)?);
        }
        for known in self.db().list_stores()? {
            let is_gone = stores.iter().all(|store| store.id != known.id);
            if is_gone && known.trust_tier == StoreTrustTier::UserAdded {
                self.delete_store(&known.id)?;
            }
        }
        for store in &stores {
            self.db().upsert_store(store)?;
        }
        self.reload_stores();
        Ok(())
    }

    /// Add games that were played on other devices.
    fn add_games(&self, games: Vec<SyncedPlaySession>) -> AppResult<()> {
        let known = self.db().play_sessions(0)?;
        for inst in self.instances()? {
            let is_new = |game: &&SyncedPlaySession| {
                game.instance_slug == inst.slug
                    && known.iter().all(|other| {
                        other.instance_id != inst.id || other.started_at != game.started_at
                    })
            };
            let new: Vec<&SyncedPlaySession> = games.iter().filter(is_new).collect();
            if new.is_empty() {
                continue;
            }
            let db = self.db();
            for game in new {
                let ended_at = game.ended_at.unwrap_or(game.started_at);
                db.record_play_session(&inst.id, game.started_at, ended_at, game.exit_code)?;
            }
            // An older game does not become the last one.
            if let Some(mut now) = db.get_instance(&inst.id)? {
                now.last_played_at = now.last_played_at.max(inst.last_played_at);
                now.updated_at = inst.updated_at;
                db.upsert_instance(&now)?;
            }
        }
        Ok(())
    }

    pub(crate) fn apply_instance_recipe(
        &self,
        slug: &str,
        recipe: PortableInstanceRecipe,
    ) -> AppResult<()> {
        if recipe.mc_version.trim().is_empty() {
            return Err(AppError::Other("the instance has no Minecraft version".into()));
        }
        let existing = self.instances()?.into_iter().find(|i| i.slug == slug);
        let now = unix_now();
        let record = match existing {
            Some(mut inst) => {
                inst.name = recipe.name;
                inst.group_name = recipe.group_name;
                inst.mc_version = recipe.mc_version;
                inst.loader = recipe.loader;
                inst.loader_version = recipe.loader_version;
                inst.icon_key = recipe.icon_key;
                inst.plate = recipe.plate;
                inst.banner = recipe.banner;
                inst.pinned = recipe.pinned;
                inst.sort_order = recipe.sort_order;
                inst.updated_at = now;
                inst
            }
            None => InstanceRecord {
                id: Uuid::new_v4().to_string(),
                slug: slug.to_string(),
                name: recipe.name,
                group_name: if recipe.group_name.trim().is_empty() {
                    DEFAULT_GROUP_NAME.to_string()
                } else {
                    recipe.group_name
                },
                mc_version: recipe.mc_version,
                loader: recipe.loader,
                loader_version: recipe.loader_version,
                graphics_backend: GraphicsBackend::Auto,
                icon_key: recipe.icon_key,
                plate: recipe.plate,
                banner: recipe.banner,
                playtime_secs: 0,
                last_played_at: None,
                created_at: now,
                updated_at: now,
                pinned: recipe.pinned,
                sort_order: recipe.sort_order,
            },
        };
        let inst_dir = safe_join(&self.paths().instances_dir(), slug)?;
        let game_dir = inst_dir.join("minecraft");
        fs::create_dir_all(&game_dir).map_err(AppError::io(&game_dir))?;
        // Settings that cannot be read stay as they are.
        let mut settings = InstanceSettings::load(&inst_dir)?;
        settings.notes = recipe.notes;
        settings.lwjgl_version = recipe.lwjgl_version;
        settings.pack = recipe.pack;
        settings.patches = recipe.patches;
        settings.sync = recipe.sync;
        settings.sync_group = None;
        settings.sync.device_sync = true;
        settings.save(&inst_dir)?;
        let db = self.db();
        let _ = db.ensure_group(&record.group_name);
        Ok(db.upsert_instance(&record)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_only_lead_to_places_that_are_synced() {
        for key in [
            "launcher/themes/mine.toml",
            "launcher/skins/library.json",
            "profiles/default/files/schematics/a.litematic",
            "instances/a-1234/recipe.json",
            "instances/a-1234/.index/mods/sodium.jar.xcv.toml",
            "instances/a-1234/patches/x.json",
            "instances/a-1234/config/sodium-options.json",
            "instances/a-1234/custom/schematics/house.litematic",
            "instances/a-1234/custom/options.txt",
            "instances/a-1234/custom/saves/World/icon.png",
            "instances/a-1234/worlds/Neue Welt",
        ] {
            assert!(place(key).is_some(), "{key}");
        }
        for key in [
            "launcher/config.toml",
            "launcher/themes/../config.toml",
            "launcher/skins/a:b",
            "profiles/device.toml",
            "profiles/../accounts.json",
            "profiles/Default/options.txt",
            "instances/a-1234/recipe.json/x",
            "instances/../recipe.json",
            "instances/.unfinished/recipe.json",
            "instances/a:b/recipe.json",
            "instances/a-1234/instance.toml",
            "instances/a-1234/.index/mods/x.jar",
            "instances/a-1234/.index/previous/mods/x.jar.xcv.toml",
            "instances/a-1234/.index/culprit.json",
            "instances/a-1234/patches/../instance.toml",
            "instances/a-1234/config/../mods/x.jar",
            "instances/a-1234/custom/mods/x.jar",
            "instances/a-1234/custom/Mods/x.jar",
            "instances/a-1234/custom/mods./x.jar",
            "instances/a-1234/custom/./mods/x.jar",
            "instances/a-1234/custom/minecraft/mods/x.jar",
            "instances/a-1234/custom/config/a.json",
            "instances/a-1234/custom/C:/x.jar",
            "instances/a-1234/custom/a\\..\\mods\\x.jar",
            "instances/a-1234/custom/saves/World",
            "instances/a-1234/worlds/World/level.dat",
            "instances/a-1234/worlds/..",
        ] {
            assert_eq!(place(key), None, "{key}");
        }
    }

    #[test]
    fn worlds_are_not_chosen_as_files() {
        let paths = ["saves/World", "saves/Other/datapacks", "schematics", "config/x", "mods"];
        let paths = paths.map(String::from);
        let chosen = Chosen::new(paths.iter());
        assert!(chosen.has_world("World") && !chosen.has_world("Other"));
        assert!(chosen.has_file("saves/Other/datapacks/x.zip"));
        assert!(!chosen.has_file("saves/World/level.dat"));
        assert!(chosen.has_file("schematics/a/b") && !chosen.has_file("schematics2/a"));
        assert!(!chosen.has_file("mods/x.jar"));
    }
}
