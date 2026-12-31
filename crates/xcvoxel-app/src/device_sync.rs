//! Cross-device synchronization: connecting a vault, running a sync, answering its questions, and
//! the backups made before something is replaced. `sync_files.rs` knows what takes part.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use xcvoxel_core::unix_now;
use xcvoxel_sync::{
    BackupStore, ConflictChoice, DetectedCloudFolder, DeviceSyncConfig, FolderStore, RemoteStore,
    SyncBackendConfig, SyncBackupInfo, SyncConflict, SyncError, SyncOutcome, SyncProblem,
    SyncState, SyncSummary, Vault, WebDavStore, detect_cloud_folders, resolve_conflicts, run_sync,
};

use crate::deletion::Deletion;
use crate::error::{AppError, AppResult, blocking};
use crate::launcher::Launcher;
use crate::sync_files::ThisComputer;

const WEBDAV_PASSWORD_KEY: &str = "sync:webdav:password";
const VAULT_PASSPHRASE_KEY: &str = "sync:vault:passphrase";

/// Result of one cross-device sync cycle returned to the UI or CLI.
#[derive(Debug, Clone)]
pub struct DeviceSyncRun {
    pub summary: SyncSummary,
    pub conflicts: Vec<SyncConflict>,
    /// What could not be synced. Everything else was.
    pub problems: Vec<SyncProblem>,
    pub config: DeviceSyncConfig,
    pub backups: Vec<SyncBackupInfo>,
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
        let store = Box::new(FolderStore::new(&path));
        self.connect(store, SyncBackendConfig::Folder { path }, passphrase, None).await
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
        let store = WebDavStore::new(self.net().raw_client(), &url, &username, &password)?;
        let backend = SyncBackendConfig::WebDav { url, username };
        self.connect(Box::new(store), backend, passphrase, Some(password)).await
    }

    async fn connect(
        &self,
        store: Box<dyn RemoteStore>,
        backend: SyncBackendConfig,
        passphrase: Option<String>,
        password: Option<String>,
    ) -> AppResult<DeviceSyncConfig> {
        let _turn = self.inner.device_sync.lock().await;
        let passphrase = passphrase.as_deref().map(str::trim).filter(|p| !p.is_empty());
        let vault = Vault::connect(store, passphrase).await?;
        if let Some(password) = password {
            self.store_sync_secret(WEBDAV_PASSWORD_KEY, Some(&password))?;
        }
        self.store_sync_secret(VAULT_PASSPHRASE_KEY, passphrase)?;
        let state_file = self.paths().device_sync_state_file();
        if SyncState::load(&state_file).vault_id.as_deref() != Some(vault.id()) {
            // What was agreed on in another vault says nothing about this one.
            let id = Some(vault.id().to_string());
            SyncState { vault_id: id, ..SyncState::default() }.save(&state_file)?;
        }

        let mut cfg = self.device_sync_config();
        cfg.enabled = true;
        cfg.backend = Some(backend);
        cfg.encrypted = vault.is_encrypted();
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

    /// Run a complete synchronization cycle across devices. Instances whose game runs are left
    /// out until the next time.
    pub async fn run_device_sync(&self) -> AppResult<DeviceSyncRun> {
        let _turn = self.inner.device_sync.lock().await;
        let cfg = self.device_sync_config();
        let vault = self.open_vault(&cfg).await?;
        let (computer, local, mut problems) = self.look_around(&cfg, "before-sync").await?;
        let mut state = SyncState::load(&self.paths().device_sync_state_file());
        let done = run_sync(&vault, &cfg, &mut state, local, computer).await;
        let outcome = self.finish_sync(&vault, &cfg, &mut state, done).await?;
        problems.extend(outcome.problems);

        // The user may have changed the settings meanwhile, or disconnected.
        let mut now = self.device_sync_config();
        if now.backend == cfg.backend {
            now.last_synced_at = Some(unix_now());
            now.known_devices = outcome.known_devices;
            self.save_device_sync_config(&now)?;
        }
        Ok(DeviceSyncRun {
            summary: outcome.summary,
            conflicts: outcome.conflicts,
            problems,
            config: now,
            backups: self.list_sync_backups()?,
        })
    }

    /// Resolve reported conflicts by keeping either this device's versions or the remote ones.
    /// What is replaced is backed up first.
    pub async fn resolve_device_conflicts(
        &self,
        conflicts: Vec<SyncConflict>,
        choice: ConflictChoice,
    ) -> AppResult<()> {
        let _turn = self.inner.device_sync.lock().await;
        let (deleted, conflicts): (Vec<_>, Vec<_>) =
            conflicts.into_iter().partition(|conflict| conflict.is_deletion);
        for conflict in deleted {
            self.answer_deletion(&conflict, choice).await?;
        }
        if conflicts.is_empty() {
            return Ok(());
        }
        let cfg = self.device_sync_config();
        let vault = self.open_vault(&cfg).await?;
        let (computer, local, _) = self.look_around(&cfg, "conflict").await?;
        let mut state = SyncState::load(&self.paths().device_sync_state_file());
        let done =
            resolve_conflicts(&vault, &cfg, &mut state, local, computer, &conflicts, choice).await;
        let outcome = self.finish_sync(&vault, &cfg, &mut state, done).await?;
        match outcome.problems.first() {
            Some(problem) => Err(AppError::Other(format!("{}: {}", problem.key, problem.message))),
            None => Ok(()),
        }
    }

    /// Another device deleted an instance. Here, it either goes too, or no longer takes part.
    async fn answer_deletion(
        &self,
        conflict: &SyncConflict,
        choice: ConflictChoice,
    ) -> AppResult<()> {
        let slug = conflict.key.split('/').nth(1).unwrap_or_default();
        let Some(inst) = self.instances()?.into_iter().find(|inst| inst.slug == slug) else {
            return Ok(());
        };
        if choice == ConflictChoice::KeepRemote {
            return self.delete_instance(&inst.id, Some(Deletion::Recycle)).await;
        }
        let _guard = self.hold(&inst.id)?;
        let mut settings = self.settings(&inst)?;
        settings.sync.device_sync = false;
        self.save_settings(&inst, &settings)
    }

    async fn look_around(
        &self,
        cfg: &DeviceSyncConfig,
        reason: &'static str,
    ) -> AppResult<(Arc<ThisComputer>, xcvoxel_sync::LocalSnapshot, Vec<SyncProblem>)> {
        let (launcher, cfg) = (self.clone(), cfg.clone());
        blocking(move || {
            let computer = Arc::new(ThisComputer::new(launcher, &cfg, reason)?);
            let (local, problems) = computer.snapshot()?;
            Ok((computer, local, problems))
        })
        .await
    }

    /// Save what was done, even if the rest failed, and then tell the others.
    async fn finish_sync(
        &self,
        vault: &Vault,
        cfg: &DeviceSyncConfig,
        state: &mut SyncState,
        done: Result<SyncOutcome, SyncError>,
    ) -> AppResult<SyncOutcome> {
        let file = self.paths().device_sync_state_file();
        if !matches!(done, Err(SyncError::OtherVault)) {
            state.save(&file)?;
        }
        let outcome = done?;
        outcome.publish(vault, cfg, state).await?;
        state.save(&file)?;
        Ok(outcome)
    }

    pub fn list_sync_backups(&self) -> AppResult<Vec<SyncBackupInfo>> {
        Ok(BackupStore::new(self.paths().sync_backups_dir()).list()?)
    }

    /// Restore a previously recorded automatic pre-sync rollback backup. What it replaces becomes
    /// a backup itself.
    pub fn restore_sync_backup(&self, backup_id: &str) -> AppResult<usize> {
        let _turn = self.inner.device_sync.try_lock().map_err(|_| AppError::Busy)?;
        let entries = BackupStore::new(self.paths().sync_backups_dir()).load(backup_id)?;
        let count = entries.len();
        let computer =
            ThisComputer::new(self.clone(), &self.device_sync_config(), "before-restore")?;
        let mut failed = None;
        for (key, copy) in entries {
            if let Err(err) = computer.restore(&key, &copy) {
                failed.get_or_insert(err);
            }
        }
        failed.map_or(Ok(count), Err)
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

    async fn open_vault(&self, cfg: &DeviceSyncConfig) -> AppResult<Vault> {
        let store: Box<dyn RemoteStore> = match &cfg.backend {
            None => {
                let message = "cross-device sync is not configured";
                return Err(SyncError::Backend(message.into()).into());
            }
            Some(SyncBackendConfig::Folder { path }) => Box::new(FolderStore::new(path)),
            Some(SyncBackendConfig::WebDav { url, username }) => {
                let password = self.inner.vault.get_secret(WEBDAV_PASSWORD_KEY)?;
                let http = self.net().raw_client();
                Box::new(WebDavStore::new(http, url, username, password.unwrap_or_default())?)
            }
        };
        let passphrase = self.inner.vault.get_secret(VAULT_PASSPHRASE_KEY)?;
        Ok(Vault::open(store, passphrase.as_deref(), cfg.encrypted).await?)
    }
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;
    use xcvoxel_core::InstanceRecord;
    use xcvoxel_instance::{ContentIndex, ContentKind, TrackedFile};
    use xcvoxel_net::{FileHashes, HashAlgorithm, hash_bytes};

    use super::*;
    use crate::instances::tests::{fabric, launcher};

    /// Two computers that are connected to the same empty folder.
    struct Home {
        _folders: [TempDir; 3],
        vault: PathBuf,
        a: Launcher,
        b: Launcher,
    }

    impl Home {
        async fn new() -> Self {
            let shared = TempDir::new().unwrap();
            let vault = shared.path().join("vault");
            let ((one, a), (two, b)) = (launcher(), launcher());
            for launcher in [&a, &b] {
                launcher.connect_folder_sync(vault.clone(), None).await.unwrap();
            }
            Self { _folders: [shared, one, two], vault, a, b }
        }

        async fn sync(&self) {
            for launcher in [&self.a, &self.b] {
                let run = launcher.run_device_sync().await.unwrap();
                assert_eq!((run.conflicts, run.problems), (vec![], vec![]));
            }
        }

        /// The same instance on both, with a world and a folder that take part.
        async fn with_instance() -> (Self, [InstanceRecord; 2]) {
            let home = Self::new().await;
            let inst = home.a.create_instance(fabric("Survival")).unwrap();
            let game = home.a.game_dir(&inst);
            for (file, content) in [
                ("config/a.json", "config"),
                ("schematics/base.litematic", "blocks"),
                ("saves/World/level.dat", "level"),
                ("saves/World/region/r.0.0.mca", "region"),
            ] {
                write(&game.join(file), content);
            }
            let mut settings = home.a.settings(&inst).unwrap();
            settings.sync.set_device_custom_path("saves/World", true);
            settings.sync.set_device_custom_path("schematics", true);
            home.a.save_settings(&inst, &settings).unwrap();
            home.sync().await;
            let arrived = home.b.instances().unwrap().remove(0);
            (home, [inst, arrived])
        }
    }

    fn write(file: &std::path::Path, content: &str) {
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, content).unwrap();
    }

    #[tokio::test]
    async fn settings_and_instances_arrive_without_what_belongs_to_the_machine() {
        let shared = TempDir::new().unwrap();
        let vault = shared.path().join("vault");
        let ((_one, a), (_two, b)) = (launcher(), launcher());
        let pass = || Some("secret-voxel-pass".to_string());
        let mut cfg = a.config();
        cfg.locale = "de".into();
        cfg.theme_colors.accent = Some("#FF6B6B".into());
        cfg.game.memory.max_mb = 12288;
        a.save_config(&cfg).unwrap();
        let inst = a.create_instance(fabric("Survival")).unwrap();
        write(&a.game_dir(&inst).join("schematics/base.litematic"), "blocks");
        let mut cfg = a.connect_folder_sync(vault.clone(), pass()).await.unwrap();
        assert!(cfg.encrypted);
        cfg.set_custom_path("schematics", true);
        a.save_device_sync_config(&cfg).unwrap();
        assert!(a.run_device_sync().await.unwrap().summary.uploaded > 0);

        let mut cfg = b.config();
        cfg.game.memory.max_mb = 4096;
        b.save_config(&cfg).unwrap();
        b.connect_folder_sync(vault, pass()).await.unwrap();
        let run = b.run_device_sync().await.unwrap();
        assert_eq!((run.conflicts, run.problems), (vec![], vec![]));
        assert_eq!(b.config().locale, "de");
        assert_eq!(b.config().theme_colors.accent.as_deref(), Some("#FF6B6B"));
        assert_eq!(b.config().game.memory.max_mb, 4096);
        assert_eq!(run.backups.len(), 1, "the settings before are saved");
        // The folder was only chosen on the other computer.
        let arrived = b.instances().unwrap().remove(0);
        assert_eq!(arrived.name, "Survival");
        assert!(!b.game_dir(&arrived).join("schematics").exists());
        for _ in 0..2 {
            for launcher in [&a, &b] {
                let run = launcher.run_device_sync().await.unwrap();
                assert!(!run.summary.any_change(), "{:?}", run.summary);
            }
        }
        assert!(a.game_dir(&inst).join("schematics/base.litematic").is_file());
        assert_eq!(b.list_sync_backups().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn stores_and_games_settle() {
        let (home, [inst, arrived]) = Home::with_instance().await;
        home.a.set_store_enabled("curseforge", false).unwrap();
        home.a.db().record_play_session(&inst.id, 1000, 4600, Some(0)).unwrap();
        home.b.db().record_play_session(&arrived.id, 90_000, 90_060, Some(0)).unwrap();
        home.sync().await;
        home.sync().await;
        let is_on = |launcher: &Launcher| {
            let stores = launcher.db().list_stores().unwrap();
            stores.iter().find(|store| store.id == "curseforge").unwrap().enabled
        };
        assert!(!is_on(&home.b));
        for (launcher, id) in [(&home.a, &inst.id), (&home.b, &arrived.id)] {
            let inst = launcher.instance(id).unwrap();
            assert_eq!((inst.playtime_secs, inst.last_played_at), (3660, Some(90_060)));
        }
        home.b.set_store_enabled("curseforge", true).unwrap();
        home.b.run_device_sync().await.unwrap();
        home.sync().await;
        assert!(is_on(&home.a) && is_on(&home.b));
        for launcher in [&home.a, &home.b] {
            let run = launcher.run_device_sync().await.unwrap();
            assert!(!run.summary.any_change(), "{:?}", run.summary);
        }
    }

    #[tokio::test]
    async fn worlds_are_replaced_as_a_whole_and_only_while_no_game_runs() {
        let (home, [inst, arrived]) = Home::with_instance().await;
        let (one, two) = (home.a.game_dir(&inst), home.b.game_dir(&arrived));
        write(&one.join("saves/World/region/r.0.0.mca"), "played");
        write(&one.join("config/a.json"), "changed");
        fs::remove_file(one.join("schematics/base.litematic")).unwrap();
        {
            let _game = home.b.take_mark(&arrived.id).unwrap();
            home.sync().await;
            assert_eq!(fs::read(two.join("saves/World/region/r.0.0.mca")).unwrap(), b"region");
            assert!(two.join("schematics/base.litematic").is_file());
        }
        {
            // What a running game writes stays here, too.
            let _game = home.a.take_mark(&inst.id).unwrap();
            write(&one.join("saves/World/level.dat"), "half");
            home.sync().await;
            write(&one.join("saves/World/level.dat"), "level");
        }
        assert_eq!(fs::read(two.join("saves/World/region/r.0.0.mca")).unwrap(), b"played");
        assert_eq!(fs::read(two.join("saves/World/level.dat")).unwrap(), b"level");
        assert_eq!(fs::read(two.join("config/a.json")).unwrap(), b"changed");
        assert!(!two.join("schematics").exists());
        let backups = fs::read_dir(two.join("backups/World")).unwrap();
        assert_eq!(backups.count(), 1, "the world before is saved");

        // The deleted file comes back from the backup.
        let backup = home.b.list_sync_backups().unwrap().remove(0);
        home.b.restore_sync_backup(&backup.id).unwrap();
        assert_eq!(fs::read(two.join("schematics/base.litematic")).unwrap(), b"blocks");
        assert_eq!(fs::read(two.join("config/a.json")).unwrap(), b"config");
    }

    #[tokio::test]
    async fn deleted_instances_only_go_elsewhere_after_a_yes() {
        let (home, [inst, arrived]) = Home::with_instance().await;
        home.a.delete_instance(&inst.id, Some(Deletion::Final)).await.unwrap();
        home.a.run_device_sync().await.unwrap();
        let conflicts = home.b.run_device_sync().await.unwrap().conflicts;
        assert!(conflicts.len() == 1 && conflicts[0].is_deletion);
        assert!(home.b.game_dir(&arrived).join("saves/World/level.dat").is_file());
        home.b.resolve_device_conflicts(conflicts, ConflictChoice::KeepLocal).await.unwrap();
        home.sync().await;
        home.sync().await;
        assert_eq!(home.a.instances().unwrap(), []);
        assert!(home.b.game_dir(&arrived).join("saves/World/level.dat").is_file());
        assert!(!home.b.settings(&arrived).unwrap().sync.device_sync);
    }

    #[tokio::test]
    async fn removed_mods_go_together_with_what_is_known_about_them() {
        let (home, [inst, arrived]) = Home::with_instance().await;
        let entry = |name: &str, content: &str| TrackedFile {
            name: name.into(),
            file_name: name.into(),
            store_id: "modrinth".into(),
            hashes: FileHashes {
                sha1: Some(hash_bytes(content.as_bytes(), HashAlgorithm::Sha1)),
                ..FileHashes::default()
            },
            ..TrackedFile::default()
        };
        let index = ContentIndex::new(&home.a.instance_dir(&inst));
        for name in ["sodium.jar", "own.jar"] {
            index.put(ContentKind::Mod, &entry(name, "jar")).unwrap();
        }
        home.sync().await;
        let mods = home.b.game_dir(&arrived).join("mods");
        let known = |launcher: &Launcher| {
            ContentIndex::new(&launcher.instance_dir(&arrived)).list(ContentKind::Mod).len()
        };
        assert_eq!(known(&home.b), 2);
        write(&mods.join("sodium.jar.disabled"), "jar");
        write(&mods.join("own.jar"), "built by the user");
        for name in ["sodium.jar", "own.jar"] {
            index.remove(ContentKind::Mod, name).unwrap();
        }
        home.sync().await;
        assert_eq!(known(&home.b), 0);
        assert!(!mods.join("sodium.jar.disabled").exists());
        assert!(mods.join("own.jar").is_file(), "not the file from the store");
    }

    #[tokio::test]
    async fn settings_that_cannot_be_read_stay() {
        let (home, [inst, arrived]) = Home::with_instance().await;
        let file = home.b.instance_dir(&arrived).join("instance.toml");
        fs::write(&file, "not = [ toml").unwrap();
        write(&home.a.game_dir(&inst).join("config/a.json"), "changed");
        home.a.edit_instance(&inst.id, |inst| inst.name = "Renamed".into()).unwrap();
        home.a.run_device_sync().await.unwrap();
        let run = home.b.run_device_sync().await.unwrap();
        assert_eq!(run.problems.len(), 1);
        assert_eq!(fs::read_to_string(&file).unwrap(), "not = [ toml");
        home.a.run_device_sync().await.unwrap();
        assert!(home.a.game_dir(&inst).join("saves/World/level.dat").is_file());
    }

    #[tokio::test]
    async fn a_missing_folder_is_no_new_vault() {
        let home = Home::new().await;
        fs::remove_dir_all(&home.vault).unwrap();
        let run = home.a.run_device_sync().await;
        assert!(matches!(run, Err(AppError::Sync(SyncError::VaultMissing))));
        assert!(!home.vault.exists());

        // Another one at the same place is a decision of the user.
        home.b.connect_folder_sync(home.vault.clone(), None).await.unwrap();
        let run = home.a.run_device_sync().await;
        assert!(matches!(run, Err(AppError::Sync(SyncError::OtherVault))));
        home.a.connect_folder_sync(home.vault.clone(), None).await.unwrap();
        home.sync().await;
    }
}
