//! Plugins: small JavaScript programs that add stores or react to games, plus themes and
//! translations.
//!
//! Plugins run in QuickJS without access to files, processes or the network. The only way out is
//! [`host::PluginHost`], which checks every request against the permissions the user accepted.
//! See `docs/specs/plugin-api.md`.

pub mod host;
pub mod manifest;
pub mod package;
pub mod store;

pub use host::{PluginHost, SecretSource};
pub use manifest::{Permissions, PluginKind, PluginManifest, Setting, SettingKind};
pub use package::{
    InstalledPlugin, PluginError, PluginPackage, PluginResult, PluginState, installed_plugins,
    uninstall_plugin,
};
pub use store::{plugin_store, store_record};
