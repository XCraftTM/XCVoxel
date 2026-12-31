//! Stores that live in a plugin.

use std::sync::Arc;

use serde_json::Value;
use url::Url;
use xcvoxel_core::{StoreConfigRecord, StoreKind, StoreTrustTier, unix_now};
use xcvoxel_net::NetClient;
use xcvoxel_store::{StoreCapabilities, StoreError, StoreProvider, StoreResult, async_trait};
use xcvoxel_store_builtin::xcstore::{StoreScript, XcStore};

use crate::host::PluginHost;
use crate::manifest::PluginManifest;
use crate::package::PluginError;

#[async_trait]
impl StoreScript for PluginHost {
    async fn call(&self, function: &'static str, args: Vec<Value>) -> StoreResult<Value> {
        Self::call(self, function, args).await.map_err(|err| match err {
            PluginError::Timeout => StoreError::Timeout,
            PluginError::MissingFunction(name) => StoreError::Unsupported(name),
            other => StoreError::Other(other.to_string()),
        })
    }

    fn may_use(&self, url: &Url) -> bool {
        self.permissions().allows(url)
    }

    fn fill_secrets(&self, text: &str) -> String {
        Self::fill_secrets(self, text)
    }
}

/// How the plugin's store appears next to the other stores.
pub fn store_record(manifest: &PluginManifest) -> StoreConfigRecord {
    StoreConfigRecord {
        id: manifest.store_id(),
        name: manifest.store.name.clone().unwrap_or_else(|| manifest.name.clone()),
        kind: StoreKind::PluginQuickJs,
        base_url: None,
        enabled: true,
        priority: 200,
        trust_tier: StoreTrustTier::Plugin,
        accent_color: manifest.store.accent_color.clone().unwrap_or_else(|| "#8FA8C8".into()),
        config_json: "{}".into(),
        created_at: unix_now(),
    }
}

/// The client for a plugin's store.
pub fn plugin_store(
    net: &NetClient,
    record: &StoreConfigRecord,
    manifest: &PluginManifest,
    host: Arc<PluginHost>,
) -> Arc<dyn StoreProvider> {
    let can = |name: &str| manifest.store.capabilities.iter().any(|known| known == name);
    let capabilities = StoreCapabilities {
        identify: can("identify"),
        batch_updates: can("updates"),
        lookup_by_slug: can("lookup_by_slug"),
        ..StoreCapabilities::default()
    };
    let content_types = manifest.store.content_types();
    Arc::new(XcStore::from_script(net, record, content_types, capabilities, host))
}
