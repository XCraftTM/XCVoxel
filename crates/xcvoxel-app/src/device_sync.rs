//! Cross-device synchronization orchestration: collects portable launcher/profile/instance
//! snapshots, delegates 3-way vault sync to `xcvoxel-sync`, records automatic pre-sync rollback
//! backups, and applies changes safely without leaking secrets or machine-specific paths.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use uuid::Uuid;
use xcvoxel_core::{
    CardsConfig, DEFAULT_GROUP_NAME, DiscoverConfig, GraphicsBackend, InstanceRecord,
    InstanceSyncConfig, LauncherConfig, LibraryLayout, LoaderKind, Motion, PlaytimeConfig,
    ScreenshotsConfig, StoreConfigRecord, ThemeOverrides, UiDensity, UpdateChannel,
    normalize_game_path, safe_join, unix_now, write_file_atomic,
};
use xcvoxel_instance::{CustomPatch, InstanceSettings, LinkedPack};
use xcvoxel_sync::{
    BackupStore, BaselineState, ConflictChoice, DetectedCloudFolder, DeviceSyncConfig, FolderStore,
    LocalItem, LocalSnapshot, RemoteStore, SyncBackendConfig, SyncBackupInfo, SyncConflict,
    SyncError, SyncSummary, SyncedPlaySession, WebDavStore, detect_cloud_folders,
    open_or_init_vault, resolve_conflict, run_sync,
};

use crate::error::{AppError, AppResult, blocking};
use crate::launcher::Launcher;

const WEBDAV_PASSWORD_KEY: &str = "sync:webdav:password";
const VAULT_PASSPHRASE_KEY: &str = "sync:vault:passphrase";
const MAX_CONFIG_FILE_BYTES: u64 = 2 * 1024 * 1024;
const MAX_CUSTOM_FILE_BYTES: u64 = 50 * 1024 * 1024;
const MAX_SHARED_PACK_BYTES: u64 = 25 * 1024 * 1024;

/// Result of one cross-device sync cycle returned to the UI or CLI.
#[derive(Debug, Clone)]
pub struct DeviceSyncRun {
    pub summary: SyncSummary,
    pub conflicts: Vec<SyncConflict>,
    pub config: DeviceSyncConfig,
    pub backups: Vec<SyncBackupInfo>,
}

/// Strictly machine-independent subset of [`LauncherConfig`] synced across devices.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct PortableLauncherConfig {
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
struct PortableInstanceRecipe {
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

impl Launcher {
    pub fn device_sync_config(&self) -> DeviceSyncConfig {
        DeviceSyncConfig::load_or_default(&self.paths().device_sync_config_file())
            .unwrap_or_default()
    }

    pub fn save_device_sync_config(&self, config: &DeviceSyncConfig) -> AppResult<()> {
        Ok(config.save(&self.paths().device_sync_config_file())?)
    }

    pub fn detect_cloud_folders(&self) -> Vec<DetectedCloudFolder> {
        detect_cloud_folders()
    }

    /// Connect cross-device sync to a local/cloud-drive/Syncthing/NAS folder.
    /// Probes write access and validates (or initializes) encryption before saving.
    pub async fn connect_folder_sync(
        &self,
        path: PathBuf,
        passphrase: Option<String>,
    ) -> AppResult<DeviceSyncConfig> {
        let store = FolderStore::new(&path);
        let pass_clean = passphrase.as_deref().map(str::trim).filter(|p| !p.is_empty());
        let (header, _) = open_or_init_vault(&store, pass_clean).await?;
        self.store_sync_secret(VAULT_PASSPHRASE_KEY, pass_clean)?;

        let mut cfg = self.device_sync_config();
        cfg.enabled = true;
        cfg.backend = Some(SyncBackendConfig::Folder { path });
        cfg.encrypted = header.encrypted;
        self.save_device_sync_config(&cfg)?;
        Ok(cfg)
    }

    /// Connect cross-device sync to a WebDAV endpoint. Password and optional E2EE passphrase are
    /// stored exclusively in the OS keyring.
    pub async fn connect_webdav_sync(
        &self,
        url: String,
        username: String,
        password: String,
        passphrase: Option<String>,
    ) -> AppResult<DeviceSyncConfig> {
        let url = url.trim().to_string();
        let username = username.trim().to_string();
        let store = WebDavStore::new(&url, &username, &password)?;
        let pass_clean = passphrase.as_deref().map(str::trim).filter(|p| !p.is_empty());
        let (header, _) = open_or_init_vault(&store, pass_clean).await?;

        self.store_sync_secret(WEBDAV_PASSWORD_KEY, Some(password.as_str()))?;
        self.store_sync_secret(VAULT_PASSPHRASE_KEY, pass_clean)?;

        let mut cfg = self.device_sync_config();
        cfg.enabled = true;
        cfg.backend = Some(SyncBackendConfig::WebDav { url, username });
        cfg.encrypted = header.encrypted;
        self.save_device_sync_config(&cfg)?;
        Ok(cfg)
    }

    /// Disconnect cross-device sync on this computer without touching local or remote files.
    pub fn disconnect_device_sync(&self) -> AppResult<()> {
        let mut cfg = self.device_sync_config();
        cfg.enabled = false;
        cfg.backend = None;
        cfg.encrypted = false;
        cfg.known_devices.clear();
        self.save_device_sync_config(&cfg)?;
        let _ = self.inner.vault.delete_secret(WEBDAV_PASSWORD_KEY);
        let _ = self.inner.vault.delete_secret(VAULT_PASSPHRASE_KEY);
        Ok(())
    }

    /// Run a complete 3-way synchronization cycle across devices.
    pub async fn run_device_sync(&self) -> AppResult<DeviceSyncRun> {
        let mut cfg = self.device_sync_config();
        let Some(backend) = cfg.backend.clone() else {
            return Err(SyncError::Backend("cross-device sync is not configured".into()).into());
        };
        let store = self.build_remote_store(&backend)?;
        let passphrase = self.read_sync_secret(VAULT_PASSPHRASE_KEY)?;
        let launcher_for_snap = self.clone();
        let cfg_for_snap = cfg.clone();
        let (baseline, local) = blocking(move || {
            let baseline =
                BaselineState::load(&launcher_for_snap.paths().device_sync_state_file())?;
            let local = launcher_for_snap.build_local_snapshot(&cfg_for_snap)?;
            Ok((baseline, local))
        })
        .await?;

        let plan = run_sync(store.as_ref(), &cfg, passphrase.as_deref(), &baseline, &local).await?;

        let launcher_for_apply = self.clone();
        let plan_for_apply = plan.clone();
        let backups = blocking(move || {
            launcher_for_apply.apply_sync_plan(&local, &plan_for_apply)?;
            plan_for_apply
                .updated_baseline
                .save(&launcher_for_apply.paths().device_sync_state_file())?;
            Ok(BackupStore::new(launcher_for_apply.paths().sync_backups_dir()).list()?)
        })
        .await?;

        cfg.encrypted = plan.encrypted;
        cfg.last_synced_at = Some(unix_now());
        cfg.known_devices = plan.known_devices;
        self.save_device_sync_config(&cfg)?;

        Ok(DeviceSyncRun { summary: plan.summary, conflicts: plan.conflicts, config: cfg, backups })
    }

    /// Resolve one reported conflict by keeping either this device's version or the remote version.
    /// When adopting the remote version, the local version is backed up automatically first.
    pub async fn resolve_device_conflict(
        &self,
        conflict: SyncConflict,
        choice: ConflictChoice,
    ) -> AppResult<()> {
        let cfg = self.device_sync_config();
        let Some(backend) = cfg.backend.clone() else {
            return Err(SyncError::Backend("cross-device sync is not configured".into()).into());
        };
        let store = self.build_remote_store(&backend)?;
        let passphrase = self.read_sync_secret(VAULT_PASSPHRASE_KEY)?;

        let launcher_snap = self.clone();
        let cfg_snap = cfg.clone();
        let key = conflict.key.clone();
        let (mut baseline, local_bytes) = blocking(move || {
            let baseline = BaselineState::load(&launcher_snap.paths().device_sync_state_file())?;
            let snapshot = launcher_snap.build_local_snapshot(&cfg_snap)?;
            let bytes = snapshot.get(&key).map(|item| item.bytes.clone());
            Ok((baseline, bytes))
        })
        .await?;

        let remote_bytes = resolve_conflict(
            store.as_ref(),
            &cfg,
            passphrase.as_deref(),
            &mut baseline,
            &conflict,
            choice,
            local_bytes.as_deref(),
        )
        .await?;

        let launcher_apply = self.clone();
        blocking(move || {
            if let Some(new_bytes) = remote_bytes {
                if let Some(old_bytes) = local_bytes {
                    let mut originals = BTreeMap::new();
                    originals.insert(conflict.key.clone(), old_bytes);
                    BackupStore::new(launcher_apply.paths().sync_backups_dir())
                        .record(format!("conflict: {}", conflict.key), &originals)?;
                }
                launcher_apply.apply_single_entry(&conflict.key, &new_bytes)?;
            }
            baseline.save(&launcher_apply.paths().device_sync_state_file())?;
            Ok(())
        })
        .await
    }

    pub fn list_sync_backups(&self) -> AppResult<Vec<SyncBackupInfo>> {
        Ok(BackupStore::new(self.paths().sync_backups_dir()).list()?)
    }

    /// Restore a previously recorded automatic pre-sync rollback backup.
    pub fn restore_sync_backup(&self, backup_id: &str) -> AppResult<usize> {
        let entries = BackupStore::new(self.paths().sync_backups_dir()).load(backup_id)?;
        let count = entries.len();
        for (key, bytes) in entries {
            self.apply_single_entry(&key, &bytes)?;
        }
        Ok(count)
    }

    /// List world save folders inside an instance as relative paths (`saves/<world>`) for 1-click
    /// selection in Instance → Settings → Sync.
    pub fn instance_world_paths(&self, instance_id: &str) -> Vec<String> {
        let Ok(inst) = self.instance(instance_id) else {
            return Vec::new();
        };
        let saves = self.game_dir(&inst).join("saves");
        let mut out = Vec::new();
        for entry in fs::read_dir(&saves).into_iter().flatten().flatten() {
            if entry.path().is_dir()
                && let Some(name) = entry.file_name().to_str()
                && !name.starts_with('.')
            {
                out.push(format!("saves/{name}"));
            }
        }
        out.sort();
        out
    }

    // ---- Internal helpers ---------------------------------------------------

    fn store_sync_secret(&self, key: &str, value: Option<&str>) -> AppResult<()> {
        match value.filter(|v| !v.is_empty()) {
            Some(secret) => self.inner.vault.set_secret(key, secret)?,
            None => self.inner.vault.delete_secret(key)?,
        }
        Ok(())
    }

    fn read_sync_secret(&self, key: &str) -> AppResult<Option<String>> {
        Ok(self.inner.vault.get_secret(key)?)
    }

    fn build_remote_store(&self, backend: &SyncBackendConfig) -> AppResult<Box<dyn RemoteStore>> {
        match backend {
            SyncBackendConfig::Folder { path } => Ok(Box::new(FolderStore::new(path))),
            SyncBackendConfig::WebDav { url, username } => {
                let password = self.read_sync_secret(WEBDAV_PASSWORD_KEY)?.unwrap_or_default();
                Ok(Box::new(WebDavStore::new(url, username, password)?))
            }
        }
    }

    fn build_local_snapshot(&self, cfg: &DeviceSyncConfig) -> AppResult<LocalSnapshot> {
        let mut snap = LocalSnapshot::new();

        if cfg.categories.launcher {
            let portable = PortableLauncherConfig::from_launcher(&self.config());
            let bytes = serde_json::to_vec_pretty(&portable)?;
            let mtime = file_mtime(&self.paths().config_file());
            snap.insert(
                "launcher/portable_config.json".into(),
                LocalItem { bytes, modified_at: mtime },
            );

            collect_dir_snapshot(
                &self.paths().themes_dir(),
                "launcher/themes",
                MAX_CONFIG_FILE_BYTES,
                |name| name.ends_with(".toml"),
                &mut snap,
            )?;
            collect_dir_snapshot(
                &self.paths().skins_dir(),
                "launcher/skins",
                MAX_CONFIG_FILE_BYTES,
                |_| true,
                &mut snap,
            )?;
        }

        if cfg.categories.stores_and_plugins {
            let stores = self.db().list_stores()?;
            let bytes = serde_json::to_vec_pretty(&stores)?;
            snap.insert(
                "launcher/stores.json".into(),
                LocalItem { bytes, modified_at: file_mtime(&self.paths().database_file()) },
            );
        }

        if cfg.categories.profiles {
            let profiles_file = self.paths().sync_config_file();
            if profiles_file.is_file() {
                insert_file(&profiles_file, "profiles/profiles.toml", &mut snap)?;
            }
            let local_sync = self.local_sync_config();
            for profile in &local_sync.profiles {
                if let Ok(dir) = self.sync_profile_dir(&profile.id)
                    && dir.is_dir()
                {
                    collect_dir_snapshot(
                        &dir,
                        &format!("profiles/{}", profile.id),
                        MAX_SHARED_PACK_BYTES,
                        |name| !is_volatile_file(name),
                        &mut snap,
                    )?;
                }
            }
        }

        let instances = self.instances()?;
        let id_to_slug: BTreeMap<String, String> =
            instances.iter().map(|i| (i.id.clone(), i.slug.clone())).collect();

        if cfg.categories.playtime {
            let sessions: Vec<SyncedPlaySession> = self
                .db()
                .play_sessions(0)?
                .into_iter()
                .filter_map(|s| {
                    let slug = id_to_slug.get(&s.instance_id)?.clone();
                    Some(SyncedPlaySession {
                        instance_slug: slug,
                        started_at: s.started_at,
                        ended_at: Some(s.ended_at),
                        exit_code: None,
                    })
                })
                .collect();
            let bytes = serde_json::to_vec_pretty(&sessions)?;
            snap.insert(
                "launcher/playtime.json".into(),
                LocalItem { bytes, modified_at: file_mtime(&self.paths().database_file()) },
            );
        }

        if cfg.categories.instances {
            for inst in &instances {
                let settings = self.settings(inst).unwrap_or_default();
                let eff_sync = settings.effective_sync();
                if !eff_sync.device_sync {
                    continue;
                }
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
                    notes: settings.notes.clone(),
                    lwjgl_version: settings.lwjgl_version.clone(),
                    pack: settings.pack.clone(),
                    patches: settings.patches.clone(),
                    sync: eff_sync.clone(),
                };
                let inst_dir = self.instance_dir(inst);
                let game_dir = self.game_dir(inst);
                let mtime = inst.updated_at.max(file_mtime(&inst_dir.join("instance.toml")));
                snap.insert(
                    format!("instances/{}/recipe.json", inst.slug),
                    LocalItem { bytes: serde_json::to_vec_pretty(&recipe)?, modified_at: mtime },
                );

                collect_dir_snapshot(
                    &inst_dir.join(".index"),
                    &format!("instances/{}/.index", inst.slug),
                    MAX_CONFIG_FILE_BYTES,
                    |name| !is_volatile_file(name),
                    &mut snap,
                )?;
                collect_dir_snapshot(
                    &inst_dir.join("patches"),
                    &format!("instances/{}/patches", inst.slug),
                    MAX_CONFIG_FILE_BYTES,
                    |name| !is_volatile_file(name),
                    &mut snap,
                )?;
                collect_dir_snapshot(
                    &game_dir.join("config"),
                    &format!("instances/{}/config", inst.slug),
                    MAX_CONFIG_FILE_BYTES,
                    |name| !is_volatile_file(name),
                    &mut snap,
                )?;

                // Union of global custom paths and per-instance custom paths (e.g. worlds, schematics).
                let mut custom: BTreeSet<String> = BTreeSet::new();
                for path in cfg.custom_paths.iter().chain(eff_sync.device_custom_paths.iter()) {
                    if let Some(norm) = normalize_game_path(path, true) {
                        custom.insert(norm);
                    }
                }
                for rel in custom {
                    let Ok(target) = safe_join(&game_dir, &rel) else { continue };
                    let prefix = format!("instances/{}/custom/{rel}", inst.slug);
                    if target.is_file() {
                        if file_len(&target) <= MAX_CUSTOM_FILE_BYTES {
                            insert_file(&target, &prefix, &mut snap)?;
                        }
                    } else if target.is_dir() {
                        collect_dir_snapshot(
                            &target,
                            &prefix,
                            MAX_CUSTOM_FILE_BYTES,
                            |name| !is_volatile_file(name),
                            &mut snap,
                        )?;
                    }
                }
            }
        }

        Ok(snap)
    }

    fn apply_sync_plan(
        &self,
        local: &LocalSnapshot,
        plan: &xcvoxel_sync::SyncPlan,
    ) -> AppResult<()> {
        // Record automatic rollback backup for any existing local entry about to be overwritten or removed.
        let mut originals = BTreeMap::new();
        for key in plan.to_write.keys().chain(plan.to_delete.iter()) {
            if let Some(item) = local.get(key) {
                originals.insert(key.clone(), item.bytes.clone());
            }
        }
        if !originals.is_empty() {
            BackupStore::new(self.paths().sync_backups_dir()).record("before-sync", &originals)?;
        }

        // Apply recipes first so any newly arrived instance exists before its files/playtime.
        for (key, bytes) in &plan.to_write {
            if key.starts_with("instances/") && key.ends_with("/recipe.json") {
                self.apply_single_entry(key, bytes)?;
            }
        }
        for (key, bytes) in &plan.to_write {
            if !(key.starts_with("instances/") && key.ends_with("/recipe.json")) {
                self.apply_single_entry(key, bytes)?;
            }
        }
        for key in &plan.to_delete {
            self.delete_single_entry(key)?;
        }
        Ok(())
    }

    fn apply_single_entry(&self, key: &str, bytes: &[u8]) -> AppResult<()> {
        if key == "launcher/portable_config.json" {
            let portable: PortableLauncherConfig = serde_json::from_slice(bytes)?;
            let mut cfg = self.config();
            portable.apply_to(&mut cfg);
            self.save_config(&cfg)?;
            return Ok(());
        }
        if key == "launcher/stores.json" {
            let stores: Vec<StoreConfigRecord> = serde_json::from_slice(bytes)?;
            {
                let db = self.db();
                for store in stores {
                    let _ = db.upsert_store(&store);
                }
            }
            self.reload_stores();
            return Ok(());
        }
        if key == "launcher/playtime.json" {
            let incoming: Vec<SyncedPlaySession> = serde_json::from_slice(bytes)?;
            let instances = self.instances()?;
            let slug_to_id: BTreeMap<String, String> =
                instances.into_iter().map(|i| (i.slug, i.id)).collect();
            let db = self.db();
            let existing: BTreeSet<(String, i64)> =
                db.play_sessions(0)?.into_iter().map(|s| (s.instance_id, s.started_at)).collect();
            for session in incoming {
                let Some(inst_id) = slug_to_id.get(&session.instance_slug) else { continue };
                if existing.contains(&(inst_id.clone(), session.started_at)) {
                    continue;
                }
                let ended = session.ended_at.unwrap_or(session.started_at);
                let _ =
                    db.record_play_session(inst_id, session.started_at, ended, session.exit_code);
            }
            return Ok(());
        }
        if let Some(rel) = key.strip_prefix("launcher/themes/") {
            let target = safe_join(&self.paths().themes_dir(), rel)?;
            write_file_atomic(&target, bytes)?;
            return Ok(());
        }
        if let Some(rel) = key.strip_prefix("launcher/skins/") {
            let target = safe_join(&self.paths().skins_dir(), rel)?;
            write_file_atomic(&target, bytes)?;
            return Ok(());
        }
        if key == "profiles/profiles.toml" {
            write_file_atomic(&self.paths().sync_config_file(), bytes)?;
            return Ok(());
        }
        if let Some(rel) = key.strip_prefix("profiles/") {
            let target = safe_join(&self.paths().sync_dir(), rel)?;
            write_file_atomic(&target, bytes)?;
            return Ok(());
        }
        if let Some(rest) = key.strip_prefix("instances/")
            && let Some((slug, inner)) = rest.split_once('/')
        {
            if inner == "recipe.json" {
                let recipe: PortableInstanceRecipe = serde_json::from_slice(bytes)?;
                self.apply_instance_recipe(slug, recipe)?;
                return Ok(());
            }
            let inst_dir = safe_join(&self.paths().instances_dir(), slug)?;
            if let Some(rel) = inner.strip_prefix(".index/") {
                let target = safe_join(&inst_dir.join(".index"), rel)?;
                write_file_atomic(&target, bytes)?;
            } else if let Some(rel) = inner.strip_prefix("patches/") {
                let target = safe_join(&inst_dir.join("patches"), rel)?;
                write_file_atomic(&target, bytes)?;
            } else if let Some(rel) = inner.strip_prefix("config/") {
                let target = safe_join(&inst_dir.join("minecraft/config"), rel)?;
                write_file_atomic(&target, bytes)?;
            } else if let Some(rel) = inner.strip_prefix("custom/") {
                let target = safe_join(&inst_dir.join("minecraft"), rel)?;
                write_file_atomic(&target, bytes)?;
            }
        }
        Ok(())
    }

    fn apply_instance_recipe(&self, slug: &str, recipe: PortableInstanceRecipe) -> AppResult<()> {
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
        {
            let db = self.db();
            let _ = db.ensure_group(&record.group_name);
            db.upsert_instance(&record)?;
        }
        let mut settings = InstanceSettings::load(&inst_dir).unwrap_or_default();
        settings.notes = recipe.notes;
        settings.lwjgl_version = recipe.lwjgl_version;
        settings.pack = recipe.pack;
        settings.patches = recipe.patches;
        settings.sync = recipe.sync;
        settings.sync_group = None;
        settings.save(&inst_dir)?;
        Ok(())
    }

    fn delete_single_entry(&self, key: &str) -> AppResult<()> {
        let target = if let Some(rel) = key.strip_prefix("launcher/themes/") {
            Some(safe_join(&self.paths().themes_dir(), rel)?)
        } else if let Some(rel) = key.strip_prefix("launcher/skins/") {
            Some(safe_join(&self.paths().skins_dir(), rel)?)
        } else if let Some(rel) = key.strip_prefix("profiles/")
            && rel != "profiles.toml"
        {
            Some(safe_join(&self.paths().sync_dir(), rel)?)
        } else if let Some(rest) = key.strip_prefix("instances/")
            && let Some((slug, inner)) = rest.split_once('/')
        {
            let inst_dir = safe_join(&self.paths().instances_dir(), slug)?;
            if let Some(rel) = inner.strip_prefix("config/") {
                Some(safe_join(&inst_dir.join("minecraft/config"), rel)?)
            } else if let Some(rel) = inner.strip_prefix("custom/") {
                Some(safe_join(&inst_dir.join("minecraft"), rel)?)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(path) = target
            && path.is_file()
        {
            let _ = fs::remove_file(path);
        }
        Ok(())
    }
}

fn is_volatile_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "session.lock"
        || lower == ".ds_store"
        || lower == "thumbs.db"
        || lower.ends_with(".tmp")
        || lower.ends_with(".lock")
}

fn file_mtime(path: &Path) -> i64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or_else(unix_now, |d| d.as_secs() as i64)
}

fn file_len(path: &Path) -> u64 {
    fs::metadata(path).map_or(0, |m| m.len())
}

fn insert_file(path: &Path, key: &str, snap: &mut LocalSnapshot) -> AppResult<()> {
    let bytes = fs::read(path).map_err(AppError::io(path))?;
    snap.insert(key.to_string(), LocalItem { bytes, modified_at: file_mtime(path) });
    Ok(())
}

fn collect_dir_snapshot(
    root: &Path,
    key_prefix: &str,
    max_file_bytes: u64,
    allow: fn(&str) -> bool,
    snap: &mut LocalSnapshot,
) -> AppResult<()> {
    if !root.is_dir() {
        return Ok(());
    }
    for entry in fs::read_dir(root).map_err(AppError::io(root))?.flatten() {
        let Some(name) = entry.file_name().to_str().map(str::to_string) else { continue };
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let next_key = format!("{key_prefix}/{name}");
        if path.is_dir() {
            collect_dir_snapshot(&path, &next_key, max_file_bytes, allow, snap)?;
        } else if path.is_file() && allow(&name) && file_len(&path) <= max_file_bytes {
            insert_file(&path, &next_key, snap)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::instances;

    #[tokio::test]
    async fn two_launchers_sync_settings_instances_custom_folders_and_backups() {
        let vault_tmp = TempDir::new().unwrap();
        let vault_dir = vault_tmp.path().join("shared-vault");
        let (_tmp_a, pc_a) = instances::tests::launcher();
        let (_tmp_b, pc_b) = instances::tests::launcher();

        // Set up PC A with custom theme accent, a Fabric instance, a schematic folder and a world.
        let mut launch_cfg_a = pc_a.config();
        launch_cfg_a.locale = "de".into();
        launch_cfg_a.theme_colors.accent = Some("#FF6B6B".into());
        launch_cfg_a.game.memory.max_mb = 12288; // machine-specific -> must NOT overwrite PC B!
        pc_a.save_config(&launch_cfg_a).unwrap();
        let inst_a = pc_a.create_instance(instances::tests::fabric("Survival")).unwrap();
        let game_a = pc_a.game_dir(&inst_a);
        fs::create_dir_all(game_a.join("schematics")).unwrap();
        fs::create_dir_all(game_a.join("saves/MyWorld")).unwrap();
        fs::write(game_a.join("schematics/base.litematic"), b"schem-v1").unwrap();
        fs::write(game_a.join("saves/MyWorld/level.dat"), b"world-v1").unwrap();

        let mut settings_a = pc_a.settings(&inst_a).unwrap();
        settings_a.sync.set_device_custom_path("saves/MyWorld", true);
        pc_a.save_settings(&inst_a, &settings_a).unwrap();

        let mut cfg_a = pc_a
            .connect_folder_sync(vault_dir.clone(), Some("secret-voxel-pass".into()))
            .await
            .unwrap();
        cfg_a.set_custom_path("schematics", true);
        pc_a.save_device_sync_config(&cfg_a).unwrap();

        let run_a = pc_a.run_device_sync().await.unwrap();
        assert!(run_a.summary.uploaded > 0);
        assert!(run_a.conflicts.is_empty());

        // PC B keeps its own machine RAM (4096 MB) and joins the encrypted vault.
        let mut launch_cfg_b = pc_b.config();
        launch_cfg_b.game.memory.max_mb = 4096;
        pc_b.save_config(&launch_cfg_b).unwrap();
        pc_b.connect_folder_sync(vault_dir, Some("secret-voxel-pass".into())).await.unwrap();
        let run_b = pc_b.run_device_sync().await.unwrap();
        assert!(run_b.summary.downloaded > 0);
        assert!(run_b.conflicts.is_empty());

        // Portable settings arrived; machine-specific RAM stayed 4096!
        assert_eq!(pc_b.config().locale, "de");
        assert_eq!(pc_b.config().theme_colors.accent.as_deref(), Some("#FF6B6B"));
        assert_eq!(pc_b.config().game.memory.max_mb, 4096);

        // Instance + schematic + world arrived on PC B!
        let instances_b = pc_b.instances().unwrap();
        assert_eq!(instances_b.len(), 1);
        let game_b = pc_b.game_dir(&instances_b[0]);
        assert_eq!(fs::read(game_b.join("schematics/base.litematic")).unwrap(), b"schem-v1");
        assert_eq!(fs::read(game_b.join("saves/MyWorld/level.dat")).unwrap(), b"world-v1");

        // Automatic backup was created before PC B's config was overwritten.
        let backups = pc_b.list_sync_backups().unwrap();
        assert!(!backups.is_empty());
    }
}
