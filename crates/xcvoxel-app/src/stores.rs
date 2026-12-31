//! The user's stores and plugins, ready to use.

use std::sync::{Arc, PoisonError};

use tracing::warn;
use xcvoxel_core::{StoreConfigRecord, StoreKind, StoreTrustTier};
use xcvoxel_net::{HashAlgorithm, hash_bytes};
use xcvoxel_plugin::{InstalledPlugin, PluginHost, PluginKind, plugin_store};
use xcvoxel_store::StoreRegistry;
use xcvoxel_store_builtin::{AuthMethod, SecretNeed, build_store, probe_store, secret_need};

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

/// The id for a store the user adds. Its server chose the one in `record`, and only gets what
/// belongs to it if the user already added the same address.
fn store_id(record: &StoreConfigRecord, known: &[StoreConfigRecord]) -> String {
    let is_same = |store: &&StoreConfigRecord| {
        store.trust_tier == StoreTrustTier::UserAdded && store.base_url == record.base_url
    };
    if let Some(store) = known.iter().find(is_same) {
        return store.id.clone();
    }
    if known.iter().all(|store| store.id != record.id) {
        return record.id.clone();
    }
    let address = record.base_url.as_deref().unwrap_or_default();
    let hash = hash_bytes(address.as_bytes(), HashAlgorithm::Sha256);
    format!("{}-{}", record.id, &hash[..16])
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

    /// The user's key or token for a store.
    pub(crate) fn store_secret(&self, record: &StoreConfigRecord) -> Option<String> {
        self.secret(&secret_key(&record.id))
    }

    /// Whether the user saved a key or token for a store.
    pub fn has_store_secret(&self, record: &StoreConfigRecord) -> bool {
        self.store_secret(record).is_some()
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
        let known = self.db().list_stores()?;
        let id = store_id(record, &known);
        if known.iter().all(|store| store.id != id) {
            // Left behind if it could not be removed together with an older store.
            let _ = self.inner.vault.delete_secret(&secret_key(&id));
        }
        let record = &StoreConfigRecord { id, ..record.clone() };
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
    fn a_new_store_never_takes_the_place_of_another() {
        let (_tmp, launcher) = launcher();
        let add = |address: &str, name: &str, secret: Option<&str>| {
            let store = StoreConfigRecord {
                id: "ext.team".into(),
                name: name.into(),
                kind: StoreKind::ModrinthCompat,
                base_url: Some(address.into()),
                enabled: true,
                priority: 100,
                trust_tier: StoreTrustTier::UserAdded,
                accent_color: String::new(),
                config_json: "{}".into(),
                created_at: 0,
            };
            launcher.add_store(&store, secret).expect("add");
        };
        let added = || -> Vec<StoreConfigRecord> {
            let stores = launcher.db().list_stores().expect("stores").into_iter();
            stores.filter(|store| store.trust_tier == StoreTrustTier::UserAdded).collect()
        };
        add("https://a.example.org/v2", "A", Some("key"));
        add("https://b.example.org/v2", "B", None);
        let stores = added();
        assert_eq!(stores.len(), 2);
        let [a, b] = ["A", "B"].map(|name| stores.iter().find(|s| s.name == name).expect(name));
        assert_eq!(a.id, "ext.team");
        assert!(launcher.has_store_secret(a) && !launcher.has_store_secret(b));

        // Each of them is still found by its address, also without the other one.
        launcher.delete_store("ext.team").expect("delete");
        add("https://b.example.org/v2", "B again", None);
        let stores = added();
        assert_eq!((stores.len(), stores[0].name.as_str()), (1, "B again"));
        assert_eq!(stores[0].id, b.id);
    }

    #[test]
    fn stores_without_their_key_are_left_out() {
        let (_tmp, launcher) = launcher();
        let ids = |launcher: &Launcher| -> Vec<String> {
            launcher.registry().all().iter().map(|store| store.info().id.clone()).collect()
        };
        assert_eq!(ids(&launcher), ["modrinth"]);
        let problem = ("curseforge".to_string(), StoreProblem::NeedsSecret);
        assert_eq!(launcher.store_problems(), [problem]);
        launcher.set_store_secret("curseforge", Some(" key ")).expect("secret");
        assert_eq!(ids(&launcher), ["modrinth", "curseforge"]);
        launcher.reorder_stores(&["curseforge".into(), "modrinth".into()]).expect("order");
        assert_eq!(ids(&launcher), ["curseforge", "modrinth"]);
        launcher.set_store_enabled("modrinth", false).expect("off");
        assert_eq!(ids(&launcher), ["curseforge"]);
        assert!(launcher.delete_store("modrinth").is_err());
    }
}
