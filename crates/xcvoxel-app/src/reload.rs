//! Taking over what another program changed, for example the window while an AI assistant is
//! connected for days.

use std::sync::PoisonError;

use tracing::warn;
use xcvoxel_core::{LauncherConfig, StoreConfigRecord};
use xcvoxel_plugin::InstalledPlugin;

use crate::error::AppResult;
use crate::launcher::Launcher;

/// What the stores were set up from.
#[derive(PartialEq, Eq)]
pub struct StoreSources {
    /// Each with its key.
    stores: Vec<(StoreConfigRecord, Option<String>)>,
    plugins: Vec<InstalledPlugin>,
}

impl Launcher {
    pub fn store_sources(&self) -> AppResult<StoreSources> {
        let records = self.db().list_stores()?;
        let with_key = |record: StoreConfigRecord| {
            let key = if record.enabled { self.store_secret(&record) } else { None };
            (record, key)
        };
        let stores = records.into_iter().map(with_key).collect();
        Ok(StoreSources { stores, plugins: self.load_plugins() })
    }

    /// Read the settings again, and set up the stores again if they are different from `known`.
    pub fn take_over_changes(&self, known: &mut StoreSources) -> AppResult<()> {
        let file = self.paths().config_file();
        let old = self.config();
        match LauncherConfig::load_or_default(&file) {
            Ok(new) if new != old && file.is_file() => {
                if new.proxy != old.proxy {
                    let password = self.proxy_password().ok().flatten();
                    if let Err(err) = self.net().apply_proxy(&new.proxy, password.as_deref()) {
                        warn!(%err, "could not use the changed proxy");
                    }
                }
                *self.inner.config.write().unwrap_or_else(PoisonError::into_inner) = new;
            }
            Ok(_) => {}
            Err(err) => warn!(%err, "could not read the changed settings"),
        }
        let now = self.store_sources()?;
        if now != *known {
            self.reload_stores();
            *known = now;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use xcvoxel_auth::MemoryVault;
    use xcvoxel_core::{LauncherPaths, ProxyKind};

    use super::*;

    #[test]
    fn settings_and_stores_of_another_program_are_taken_over() {
        let folder = tempfile::tempdir().expect("folder");
        let vault = Arc::new(MemoryVault::default());
        let open = || {
            let paths = LauncherPaths::from_root(folder.path(), true);
            Launcher::with_vault(paths, vault.clone()).expect("launcher")
        };
        let (window, assistant) = (open(), open());
        let mut known = assistant.store_sources().expect("sources");
        let before = assistant.registry();
        assistant.take_over_changes(&mut known).expect("nothing new");
        assert!(Arc::ptr_eq(&before, &assistant.registry()), "nothing is set up again");

        let mut config = window.config();
        config.max_concurrent_downloads = 3;
        config.proxy.kind = ProxyKind::None;
        window.save_config(&config).expect("save");
        window.set_store_secret("curseforge", Some("key")).expect("key");
        window.set_store_enabled("modrinth", false).expect("off");
        assistant.take_over_changes(&mut known).expect("changes");
        assert_eq!(assistant.config(), config);
        let registry = assistant.registry();
        let ids: Vec<_> = registry.all().iter().map(|store| store.info().id.clone()).collect();
        assert_eq!(ids, ["curseforge"]);

        std::fs::write(window.paths().config_file(), "= broken").expect("write");
        assistant.take_over_changes(&mut known).expect("goes on with the old ones");
        assert_eq!(assistant.config(), config);
    }
}
