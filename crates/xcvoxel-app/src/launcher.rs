//! The launcher's shared state.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};

use tracing::warn;
use xcvoxel_auth::{AccountManager, OsKeyringVault, SecretVault};
use xcvoxel_core::{
    CoreError, LauncherConfig, LauncherPaths, LocaleRegistry, ProxyConfig, ThemeManifest,
    clean_file_name, safe_join,
};
use xcvoxel_db::Database;
use xcvoxel_instance::ContentScanner;
use xcvoxel_net::NetClient;

use crate::error::{AppError, AppResult};
use crate::games::Game;
use crate::stores::StoreSet;

const PROXY_PASSWORD_KEY: &str = "proxy_password";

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
    pub config_was_unreadable: bool,
    pub db: Mutex<Database>,
    pub stores: RwLock<StoreSet>,
    pub games: Mutex<HashMap<String, Game>>,
    /// Instances whose files change right now, see `busy.rs`.
    pub changing: Mutex<HashSet<String>>,
    /// Two syncs between devices at the same time would write over each other's state.
    pub device_sync: tokio::sync::Mutex<()>,
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Language of the system, if the launcher speaks it.
pub fn system_language() -> Option<String> {
    let full = sys_locale::get_locale()?;
    let code = full.split(['-', '_']).next()?.to_lowercase();
    let is_known = LocaleRegistry::load(None, &[]).list().iter().any(|l| l.code == code);
    is_known.then_some(code)
}

/// The settings, and whether they had to start over because nobody can read the file. It stays next
/// to the new one.
fn read_config(file: &Path) -> AppResult<(LauncherConfig, bool)> {
    match LauncherConfig::load_or_default(file) {
        Err(CoreError::TomlParse { source, .. }) => {
            warn!(%source, "the settings cannot be read and start over");
            let aside = file.with_extension("toml.broken");
            fs::rename(file, &aside).map_err(AppError::io(&aside))?;
            Ok((LauncherConfig::default(), true))
        }
        config => Ok((config?, false)),
    }
}

impl Launcher {
    /// Open the launcher's data folder. Secrets are kept in the system's keyring.
    pub fn open(paths: LauncherPaths) -> AppResult<Self> {
        let is_first_start = !paths.config_file().exists();
        let launcher = Self::with_vault(paths, Arc::new(OsKeyringVault::new()))?;
        if (is_first_start || launcher.config_was_unreadable())
            && let Some(locale) = system_language()
        {
            launcher.inner.config.write().unwrap_or_else(PoisonError::into_inner).locale = locale;
        }
        Ok(launcher)
    }

    pub fn with_vault(paths: LauncherPaths, vault: Arc<dyn SecretVault>) -> AppResult<Self> {
        paths.ensure_dirs()?;
        let (config, config_was_unreadable) = read_config(&paths.config_file())?;
        let db = Database::open(&paths.database_file())?;
        if let Err(err) = db.move_cache(&paths.http_cache_file()) {
            warn!(%err, "could not move the cache out of the database");
        }
        let net = NetClient::with_cache_db(
            Some(paths.blobs_dir()),
            Some(paths.http_cache_file()),
            config.use_hardlinks,
        )?;
        let proxy_password = vault.get_secret(PROXY_PASSWORD_KEY).ok().flatten();
        if let Err(err) = net.apply_proxy(&config.proxy, proxy_password.as_deref()) {
            warn!(%err, "saved proxy configuration could not be applied; falling back to system proxy");
        }
        let launcher = Self {
            inner: Arc::new(Inner {
                accounts: AccountManager::with_vault(paths.accounts_file(), vault.clone()),
                scanner: ContentScanner::new(paths.image_cache_dir()),
                vault,
                net,
                config: RwLock::new(config),
                config_was_unreadable,
                db: Mutex::new(db),
                stores: RwLock::default(),
                games: Mutex::default(),
                changing: Mutex::default(),
                device_sync: tokio::sync::Mutex::default(),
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

    /// Whether the settings started over, because their file could not be read.
    pub fn config_was_unreadable(&self) -> bool {
        self.inner.config_was_unreadable
    }

    pub fn save_config(&self, config: &LauncherConfig) -> AppResult<()> {
        *self.inner.config.write().unwrap_or_else(PoisonError::into_inner) = config.clone();
        Ok(config.save(&self.inner.paths.config_file())?)
    }

    /// Read the optional proxy password stored in the OS keyring.
    pub fn proxy_password(&self) -> AppResult<Option<String>> {
        Ok(self.inner.vault.get_secret(PROXY_PASSWORD_KEY)?)
    }

    /// Whether a proxy password is saved in the OS keyring.
    pub fn has_proxy_password(&self) -> bool {
        self.inner
            .vault
            .get_secret(PROXY_PASSWORD_KEY)
            .ok()
            .flatten()
            .is_some_and(|s| !s.is_empty())
    }

    /// Save and immediately apply updated network proxy settings.
    ///
    /// Pass `password = Some("")` to remove any stored password, `Some(secret)` to save a new one
    /// into the OS keyring, or `None` to keep whatever password is currently stored.
    pub fn set_proxy(&self, proxy: ProxyConfig, password: Option<&str>) -> AppResult<()> {
        let effective_password = match password {
            Some("") => {
                let _ = self.inner.vault.delete_secret(PROXY_PASSWORD_KEY);
                None
            }
            Some(raw) => Some(raw.to_string()),
            None => self.proxy_password()?,
        };
        // Validate & rebuild live HTTP clients BEFORE persisting config/keyring.
        self.inner.net.apply_proxy(&proxy, effective_password.as_deref())?;
        if let Some(raw) = password
            && !raw.is_empty()
        {
            self.inner.vault.set_secret(PROXY_PASSWORD_KEY, raw)?;
        }
        let mut config = self.config();
        config.proxy = proxy;
        self.save_config(&config)
    }

    /// Test connectivity through `proxy` without modifying the launcher's active settings.
    pub async fn test_proxy(&self, proxy: ProxyConfig, password: Option<&str>) -> AppResult<()> {
        let effective_password = match password {
            Some("") => None,
            Some(raw) => Some(raw.to_string()),
            None => self.proxy_password()?,
        };
        let probe = NetClient::for_proxy_test(&proxy, effective_password.as_deref())?;
        if probe.check_connection().await {
            Ok(())
        } else {
            Err(crate::AppError::Net(xcvoxel_net::NetError::Offline))
        }
    }

    /// Save a custom theme manifest into the user's `themes/` directory.
    pub fn save_user_theme(&self, theme: &ThemeManifest) -> AppResult<PathBuf> {
        let dir = self.inner.paths.themes_dir();
        fs::create_dir_all(&dir)
            .map_err(|source| crate::AppError::Io { path: dir.clone(), source })?;
        let file = format!("{}.toml", clean_file_name(&theme.id));
        let path = safe_join(&dir, &file)?;
        theme.save(&path)?;
        Ok(path)
    }

    /// Delete a user-created `.toml` theme from `themes/`.
    pub fn delete_user_theme(&self, path: &Path) -> AppResult<()> {
        let dir = self.inner.paths.themes_dir();
        if path.parent() != Some(dir.as_path())
            || path.extension().and_then(|e| e.to_str()) != Some("toml")
        {
            return Err(crate::AppError::Other("not a user theme file".into()));
        }
        if path.exists() {
            fs::remove_file(path)
                .map_err(|source| crate::AppError::Io { path: path.to_path_buf(), source })?;
        }
        Ok(())
    }

    pub(crate) fn concurrency(&self) -> usize {
        usize::from(self.config().max_concurrent_downloads).max(1)
    }
}

#[cfg(test)]
mod tests {
    use xcvoxel_auth::MemoryVault;

    use super::*;

    #[test]
    fn unreadable_settings_are_put_aside() {
        let tmp = tempfile::TempDir::new().expect("temp dir");
        let paths = LauncherPaths::from_root(tmp.path(), true);
        let open = || Launcher::with_vault(paths.clone(), Arc::new(MemoryVault::default()));
        for broken in ["theme_id = ", "\0\0\0"] {
            fs::write(paths.config_file(), broken).expect("write");
            let launcher = open().expect("starts anyway");
            assert!(launcher.config_was_unreadable());
            assert_eq!(launcher.config(), LauncherConfig::default());
            let aside = fs::read_to_string(tmp.path().join("config.toml.broken")).expect("aside");
            assert_eq!(aside, broken);
            launcher.save_config(&launcher.config()).expect("save");
            assert!(!open().expect("open").config_was_unreadable());
        }
    }
}
