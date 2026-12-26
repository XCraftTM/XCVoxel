//! The launcher's shared state.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};

use xcvoxel_auth::{AccountManager, OsKeyringVault, SecretVault};
use xcvoxel_core::{LauncherConfig, LauncherPaths, LocaleRegistry};
use xcvoxel_db::Database;
use xcvoxel_instance::ContentScanner;
use xcvoxel_net::NetClient;

use crate::error::AppResult;
use crate::games::Game;
use crate::stores::StoreSet;

/// Cheap to clone; all clones share the same state.
#[derive(Clone)]
pub struct Launcher {
    pub(crate) inner: Arc<Inner>,
}

pub(crate) struct Inner {
    pub paths: LauncherPaths,
    pub net: NetClient,
    pub accounts: AccountManager,
    pub vault: Arc<dyn SecretVault>,
    pub scanner: ContentScanner,
    pub config: RwLock<LauncherConfig>,
    pub db: Mutex<Database>,
    pub stores: RwLock<StoreSet>,
    pub games: Mutex<HashMap<String, Game>>,
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Language of the system, if the launcher speaks it.
fn system_language() -> Option<String> {
    let full = sys_locale::get_locale()?;
    let code = full.split(['-', '_']).next()?.to_lowercase();
    let is_known = LocaleRegistry::load(None, &[]).list().iter().any(|l| l.code == code);
    is_known.then_some(code)
}

impl Launcher {
    /// Open the launcher's data folder. Secrets are kept in the system's keyring.
    pub fn open(paths: LauncherPaths) -> AppResult<Self> {
        let is_first_start = !paths.config_file().exists();
        let launcher = Self::with_vault(paths, Arc::new(OsKeyringVault::new()))?;
        if is_first_start && let Some(locale) = system_language() {
            launcher.inner.config.write().unwrap_or_else(PoisonError::into_inner).locale = locale;
        }
        Ok(launcher)
    }

    pub fn with_vault(paths: LauncherPaths, vault: Arc<dyn SecretVault>) -> AppResult<Self> {
        paths.ensure_dirs()?;
        let config = LauncherConfig::load_or_default(&paths.config_file())?;
        let db = Database::open(&paths.database_file())?;
        let net = NetClient::with_cache_db(
            Some(paths.blobs_dir()),
            Some(paths.database_file()),
            config.use_hardlinks,
        )?;
        let launcher = Self {
            inner: Arc::new(Inner {
                accounts: AccountManager::with_vault(paths.accounts_file(), vault.clone()),
                scanner: ContentScanner::new(paths.image_cache_dir()),
                vault,
                net,
                config: RwLock::new(config),
                db: Mutex::new(db),
                stores: RwLock::default(),
                games: Mutex::default(),
                paths,
            }),
        };
        launcher.reload_stores();
        Ok(launcher)
    }

    pub fn paths(&self) -> &LauncherPaths {
        &self.inner.paths
    }

    pub fn net(&self) -> &NetClient {
        &self.inner.net
    }

    pub fn accounts(&self) -> &AccountManager {
        &self.inner.accounts
    }

    /// The database. Do not keep the guard longer than for one operation.
    pub fn db(&self) -> MutexGuard<'_, Database> {
        lock(&self.inner.db)
    }

    pub fn config(&self) -> LauncherConfig {
        self.inner.config.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn save_config(&self, config: &LauncherConfig) -> AppResult<()> {
        *self.inner.config.write().unwrap_or_else(PoisonError::into_inner) = config.clone();
        Ok(config.save(&self.inner.paths.config_file())?)
    }

    pub(crate) fn concurrency(&self) -> usize {
        usize::from(self.config().max_concurrent_downloads).max(1)
    }
}
