//! The user's stores and plugins, ready to use.

use std::sync::{Arc, PoisonError};

use tracing::warn;
use xcvoxel_core::{StoreConfigRecord, StoreKind, StoreTrustTier};
use xcvoxel_plugin::{InstalledPlugin, PluginHost, PluginKind, plugin_store};
use xcvoxel_store::StoreRegistry;
use xcvoxel_store_builtin::{
    AuthMethod, SecretNeed, build_store, built_in_key, probe_store, secret_need,
};

use crate::error::{AppError, AppResult};
use crate::launcher::Launcher;

#[derive(Default)]
pub(crate) struct StoreSet {
    pub registry: Arc<StoreRegistry>,
    pub plugins: Vec<InstalledPlugin>,
    pub event_hosts: Vec<Arc<PluginHost>>,
    /// Stores that are switched on but cannot be used, with the reason.
    pub problems: Vec<(String, StoreProblem)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreProblem {
    /// The store does not work without a key or token.
    NeedsSecret,
    Failed(String),
}

fn secret_key(store_id: &str) -> String {
    format!("store:{store_id}")
}

pub(crate) fn plugin_secret_key(plugin_id: &str, key: &str) -> String {
    format!("plugin:{plugin_id}:{key}")
}

impl Launcher {
    pub fn registry(&self) -> Arc<StoreRegistry> {
        self.stores().registry.clone()
    }

    pub fn plugins(&self) -> Vec<InstalledPlugin> {
        self.stores().plugins.clone()
    }

    pub fn store_problems(&self) -> Vec<(String, StoreProblem)> {
        self.stores().problems.clone()
    }

    pub(crate) fn stores(&self) -> std::sync::RwLockReadGuard<'_, StoreSet> {
        self.inner.stores.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Read a secret. A keyring that does not answer counts as empty.
    pub(crate) fn secret(&self, key: &str) -> Option<String> {
        match self.inner.vault.get_secret(key) {
            Ok(secret) => secret.filter(|secret| !secret.is_empty()),
            Err(err) => {
                warn!(%err, "could not read from the keyring");
                None
            }
        }
    }

    /// The user's own key or token, otherwise the one of this build.
    fn store_secret(&self, record: &StoreConfigRecord) -> Option<String> {
        let own = self.secret(&secret_key(&record.id));
        own.or_else(|| built_in_key(record.kind).map(str::to_string))
    }

    /// Whether the user saved a key or token for a store.
    pub fn has_store_secret(&self, record: &StoreConfigRecord) -> bool {
        self.secret(&secret_key(&record.id)).is_some()
    }

    /// Set up all stores and plugins again after something about them changed.
    pub fn reload_stores(&self) {
        let mut set = StoreSet { plugins: self.load_plugins(), ..StoreSet::default() };
        let mut hosts: Vec<(String, Arc<PluginHost>)> = Vec::new();
        for plugin in set.plugins.iter().filter(|p| p.may_run() && p.manifest.entry.is_some()) {
            match self.plugin_host(plugin) {
                Ok(host) => hosts.push((plugin.manifest.id.clone(), Arc::new(host))),
                Err(err) => {
                    let id = plugin.manifest.store_id();
                    set.problems.push((id, StoreProblem::Failed(err.to_string())));
                }
            }
        }
        let host_of =
            |id: &str| hosts.iter().find(|(known, _)| known == id).map(|(_, h)| h.clone());
        set.event_hosts = set
            .plugins
            .iter()
            .filter(|plugin| plugin.manifest.is(PluginKind::Events))
            .filter_map(|plugin| host_of(&plugin.manifest.id))
            .collect();

        let records = match self.db().list_stores() {
            Ok(records) => records,
            Err(err) => {
                warn!(%err, "could not read the list of stores");
                Vec::new()
            }
        };
        let mut stores = Vec::new();
        for record in records.iter().filter(|record| record.enabled) {
            if record.kind == StoreKind::PluginQuickJs {
                let plugin =
                    set.plugins.iter().find(|plugin| plugin.manifest.store_id() == record.id);
                if let Some((plugin, host)) =
                    plugin.and_then(|p| Some((p, host_of(&p.manifest.id)?)))
                {
                    stores.push(plugin_store(self.net(), record, &plugin.manifest, host));
                }
                continue;
            }
            let secret = self.store_secret(record);
            if secret.is_none() && secret_need(record) == SecretNeed::Required {
                set.problems.push((record.id.clone(), StoreProblem::NeedsSecret));
                continue;
            }
            match build_store(self.net(), record, secret) {
                Ok(store) => stores.push(store),
                Err(err) => {
                    set.problems.push((record.id.clone(), StoreProblem::Failed(err.to_string())));
                }
            }
        }
        set.registry = Arc::new(StoreRegistry::new(stores));
        *self.inner.stores.write().unwrap_or_else(PoisonError::into_inner) = set;
    }

    /// Work out what kind of store an address is. Nothing is saved.
    pub async fn probe_store(
        &self,
        address: &str,
        auth: Option<(AuthMethod, String)>,
    ) -> AppResult<StoreConfigRecord> {
        Ok(probe_store(self.net(), address, auth).await?)
    }

    /// Add a store found with [`Self::probe_store`]. Adding it again updates it.
    pub fn add_store(&self, record: &StoreConfigRecord, secret: Option<&str>) -> AppResult<()> {
        if let Some(secret) = secret.map(str::trim).filter(|secret| !secret.is_empty()) {
            self.inner.vault.set_secret(&secret_key(&record.id), secret)?;
        }
        self.db().upsert_store(record)?;
        self.reload_stores();
        Ok(())
    }

    pub fn set_store_enabled(&self, id: &str, enabled: bool) -> AppResult<()> {
        self.db().set_store_enabled(id, enabled)?;
        self.reload_stores();
        Ok(())
    }

    /// Save or remove the key of a store.
    pub fn set_store_secret(&self, id: &str, secret: Option<&str>) -> AppResult<()> {
        match secret.map(str::trim).filter(|secret| !secret.is_empty()) {
            Some(secret) => self.inner.vault.set_secret(&secret_key(id), secret)?,
            None => self.inner.vault.delete_secret(&secret_key(id))?,
        }
        self.reload_stores();
        Ok(())
    }

    /// Put the stores into this order. The first one is asked first for dependencies.
    pub fn reorder_stores(&self, ids: &[String]) -> AppResult<()> {
        let records = self.db().list_stores()?;
        for mut record in records {
            if let Some(place) = ids.iter().position(|id| *id == record.id) {
                record.priority = i32::try_from(place).unwrap_or(i32::MAX).saturating_mul(10);
                self.db().upsert_store(&record)?;
            }
        }
        self.reload_stores();
        Ok(())
    }

    /// Remove a store the user added. Built-in ones can only be switched off.
    pub fn delete_store(&self, id: &str) -> AppResult<()> {
        let record = self.db().list_stores()?.into_iter().find(|record| record.id == id);
        if record.is_some_and(|record| record.trust_tier != StoreTrustTier::UserAdded) {
            return Err(AppError::Other("this store belongs to the launcher or a plugin".into()));
        }
        self.db().delete_store(id)?;
        if let Err(err) = self.inner.vault.delete_secret(&secret_key(id)) {
            warn!(%err, "could not remove the store's key");
        }
        self.reload_stores();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::instances::tests::launcher;

    use super::*;

    #[test]
    fn stores_without_their_key_are_left_out() {
        let (_tmp, launcher) = launcher();
        let ids = |launcher: &Launcher| -> Vec<String> {
            launcher.registry().all().iter().map(|store| store.info().id.clone()).collect()
        };
        if built_in_key(StoreKind::BuiltinCurseForge).is_none() {
            assert_eq!(ids(&launcher), ["modrinth"]);
            let problem = ("curseforge".to_string(), StoreProblem::NeedsSecret);
            assert_eq!(launcher.store_problems(), [problem]);
        }
        launcher.set_store_secret("curseforge", Some(" key ")).expect("secret");
        assert_eq!(ids(&launcher), ["modrinth", "curseforge"]);
        launcher.reorder_stores(&["curseforge".into(), "modrinth".into()]).expect("order");
        assert_eq!(ids(&launcher), ["curseforge", "modrinth"]);
        launcher.set_store_enabled("modrinth", false).expect("off");
        assert_eq!(ids(&launcher), ["curseforge"]);
        assert!(launcher.delete_store("modrinth").is_err());
    }
}
