//! Installing and configuring plugins.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use tokio::task::JoinHandle;
use tracing::warn;
use xcvoxel_core::InstanceRecord;
use xcvoxel_plugin::{
    InstalledPlugin, PluginError, PluginHost, PluginKind, PluginPackage, SettingKind,
    installed_plugins, store_record, uninstall_plugin,
};

use crate::error::{AppError, AppResult};
use crate::launcher::Launcher;
use crate::stores::plugin_secret_key;

impl Launcher {
    pub(crate) fn load_plugins(&self) -> Vec<InstalledPlugin> {
        installed_plugins(&self.paths().plugins_dir())
    }

    pub(crate) fn plugin_host(&self, plugin: &InstalledPlugin) -> Result<PluginHost, PluginError> {
        let vault = self.inner.vault.clone();
        let id = plugin.manifest.id.clone();
        let secrets = Arc::new(move |key: &str| {
            let secret = vault.get_secret(&plugin_secret_key(&id, key)).ok().flatten();
            secret.filter(|secret| !secret.is_empty())
        });
        PluginHost::new(plugin, self.net(), secrets)
    }

    fn plugin(&self, id: &str) -> AppResult<InstalledPlugin> {
        self.load_plugins()
            .into_iter()
            .find(|plugin| plugin.manifest.id == id)
            .ok_or_else(|| AppError::Other(format!("there is no plugin '{id}'")))
    }

    /// Install or update a plugin after the user agreed to its permissions.
    pub fn install_plugin(&self, package: &PluginPackage) -> AppResult<()> {
        let plugin = package.install(&self.paths().plugins_dir())?;
        let record = store_record(&plugin.manifest);
        if plugin.manifest.is(PluginKind::Store) {
            let known = self.db().list_stores()?.into_iter().find(|store| store.id == record.id);
            // Keep the place the user gave the store.
            let record = match known {
                Some(known) => xcvoxel_core::StoreConfigRecord {
                    enabled: true,
                    priority: known.priority,
                    created_at: known.created_at,
                    ..record
                },
                None => record,
            };
            self.db().upsert_store(&record)?;
        } else {
            self.db().delete_store(&record.id)?;
        }
        self.reload_stores();
        Ok(())
    }

    pub fn remove_plugin(&self, id: &str) -> AppResult<()> {
        let plugin = self.plugin(id)?;
        uninstall_plugin(&plugin)?;
        self.db().delete_store(&plugin.manifest.store_id())?;
        for setting in &plugin.manifest.settings {
            if setting.kind == SettingKind::Secret {
                let _ = self.inner.vault.delete_secret(&plugin_secret_key(id, &setting.key));
            }
        }
        self.reload_stores();
        Ok(())
    }

    pub fn set_plugin_enabled(&self, id: &str, enabled: bool) -> AppResult<()> {
        self.plugin(id)?.set_enabled(enabled)?;
        self.reload_stores();
        Ok(())
    }

    /// Accept permissions a plugin asks for since its files changed.
    pub fn approve_plugin(&self, id: &str) -> AppResult<()> {
        self.plugin(id)?.approve()?;
        self.reload_stores();
        Ok(())
    }

    pub fn set_plugin_setting(&self, id: &str, key: &str, value: &str) -> AppResult<()> {
        let mut plugin = self.plugin(id)?;
        let is_secret =
            plugin.manifest.settings.iter().any(|s| s.key == key && s.kind == SettingKind::Secret);
        if !is_secret {
            plugin.set_setting(key, value)?;
        } else if value.trim().is_empty() {
            self.inner.vault.delete_secret(&plugin_secret_key(id, key))?;
        } else {
            self.inner.vault.set_secret(&plugin_secret_key(id, key), value.trim())?;
        }
        self.reload_stores();
        Ok(())
    }

    pub fn has_plugin_secret(&self, id: &str, key: &str) -> bool {
        self.secret(&plugin_secret_key(id, key)).is_some()
    }

    /// Themes and translations of all plugins that are switched on, as `(themes, locales)`.
    pub fn plugin_data_files(&self) -> (Vec<PathBuf>, Vec<PathBuf>) {
        let plugins = self.plugins();
        let files = |kind: PluginKind, folder: &str| {
            let active = plugins.iter().filter(|p| p.may_run() && p.manifest.is(kind));
            active.flat_map(|plugin| plugin.data_files(folder)).collect()
        };
        (files(PluginKind::Theme, "themes"), files(PluginKind::Locale, "locales"))
    }

    /// Tell event plugins about a game. They work in the background.
    pub(crate) fn tell_plugins(
        &self,
        function: &'static str,
        inst: &InstanceRecord,
        more: Value,
    ) -> Vec<JoinHandle<()>> {
        let mut game = json!({
            "instanceName": inst.name,
            "mcVersion": inst.mc_version,
            "loader": inst.loader.as_str(),
        });
        if let (Some(game), Some(more)) = (game.as_object_mut(), more.as_object()) {
            game.extend(more.clone());
        }
        let hosts = self.stores().event_hosts.clone();
        let tell = |host: Arc<PluginHost>| {
            let game = game.clone();
            tokio::spawn(async move {
                match host.call(function, vec![game]).await {
                    Ok(_) | Err(PluginError::MissingFunction(_)) => {}
                    Err(err) => warn!(function, %err, "plugin failed"),
                }
            })
        };
        hosts.into_iter().map(tell).collect()
    }
}

/// Read a plugin the user picked, without running anything.
pub fn read_plugin(path: &Path) -> AppResult<PluginPackage> {
    Ok(PluginPackage::read(path)?)
}
