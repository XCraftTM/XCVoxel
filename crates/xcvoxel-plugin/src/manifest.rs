//! `plugin.toml`: what a plugin is and what it wants to do.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use url::Url;
use xcvoxel_core::ContentType;
use xcvoxel_store_builtin::xcstore::parse_content_type;

pub const API_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PluginKind {
    /// Adds a store.
    Store,
    /// Is told when games start and stop.
    Events,
    /// Brings themes in `themes/*.toml`.
    Theme,
    /// Brings translations in `locales/*.toml`.
    Locale,
}

/// Everything a plugin may do beyond calculating. Shown to the user before it runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Permissions {
    /// Servers the plugin may talk to: `api.example.org` or `*.example.org`.
    pub net_hosts: BTreeSet<String>,
    /// Settings of the kind `secret` the plugin may send to those servers.
    pub secrets: BTreeSet<String>,
}

impl Permissions {
    /// Whether everything in `self` was already accepted with `granted`.
    pub fn is_covered_by(&self, granted: &Self) -> bool {
        self.net_hosts.is_subset(&granted.net_hosts) && self.secrets.is_subset(&granted.secrets)
    }

    /// HTTPS to the listed servers. Plain HTTP only to this computer, if listed.
    pub fn allows(&self, url: &Url) -> bool {
        let Some(host) = url.host_str() else { return false };
        let host = host.to_ascii_lowercase();
        let secure = match url.scheme() {
            "https" => true,
            "http" => matches!(host.as_str(), "localhost" | "127.0.0.1"),
            _ => false,
        };
        secure
            && url.username().is_empty()
            && url.password().is_none()
            && self.net_hosts.iter().any(|pattern| match pattern.strip_prefix("*.") {
                Some(domain) => host.strip_suffix(domain).is_some_and(|rest| rest.ends_with('.')),
                None => *pattern == host,
            })
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SettingKind {
    #[default]
    Text,
    /// Saved in the system's keyring. The plugin only gets a placeholder.
    Secret,
    Toggle,
    Choice,
}

/// A setting the launcher shows for the plugin.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Setting {
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub kind: SettingKind,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub default: String,
    /// Only for `choice`.
    #[serde(default)]
    pub options: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StoreSection {
    /// Name of the store, if it differs from the plugin's.
    pub name: Option<String>,
    pub accent_color: Option<String>,
    pub content_types: Vec<String>,
    /// `identify` and `updates`.
    pub capabilities: Vec<String>,
}

impl StoreSection {
    pub fn content_types(&self) -> Vec<ContentType> {
        self.content_types.iter().filter_map(|name| parse_content_type(name)).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub api_version: u32,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    /// The program. Not needed for plugins that only bring themes or translations.
    #[serde(default)]
    pub entry: Option<String>,
    pub kind: BTreeSet<PluginKind>,
    #[serde(default)]
    pub permissions: Permissions,
    #[serde(default)]
    pub store: StoreSection,
    #[serde(default)]
    pub settings: Vec<Setting>,
}

fn is_host(text: &str) -> bool {
    let name = text.strip_prefix("*.").unwrap_or(text);
    let labels = name.split('.').collect::<Vec<_>>();
    // `*.org` would allow half of the internet.
    let enough = !text.starts_with("*.") || labels.len() >= 2;
    enough
        && labels.iter().all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && label.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        })
}

fn is_key(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

impl PluginManifest {
    /// Read and check a manifest. The error is meant for the plugin's author.
    pub fn parse(raw: &str) -> Result<Self, String> {
        let manifest: Self = toml::from_str(raw).map_err(|err| err.message().to_string())?;
        manifest.check()?;
        Ok(manifest)
    }

    fn check(&self) -> Result<(), String> {
        let id_fits = (3..=64).contains(&self.id.len())
            && self.id.starts_with(|c: char| c.is_ascii_alphanumeric())
            && !self.id.ends_with('.')
            && !self.id.contains("..")
            && self.id.chars().all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.')
            });
        if !id_fits {
            return Err("the id may only contain a-z, 0-9, dots, dashes and underscores".into());
        }
        if self.name.trim().is_empty() || self.version.trim().is_empty() {
            return Err("the plugin needs a name and a version".into());
        }
        if self.api_version != API_VERSION {
            return Err(format!("api_version {} is not supported", self.api_version));
        }
        if self.kind.is_empty() {
            return Err("kind must not be empty".into());
        }
        let has_program =
            self.kind.contains(&PluginKind::Store) || self.kind.contains(&PluginKind::Events);
        match &self.entry {
            Some(entry) if !entry.ends_with(".js") => {
                return Err("entry has to be a .js file".into());
            }
            None if has_program => return Err("entry is missing".into()),
            _ => {}
        }
        if self.kind.contains(&PluginKind::Store) && self.store.content_types().is_empty() {
            return Err("store.content_types is missing".into());
        }
        if let Some(host) = self.permissions.net_hosts.iter().find(|host| !is_host(host)) {
            return Err(format!("'{host}' is not a valid host name"));
        }
        for setting in &self.settings {
            if !is_key(&setting.key) {
                return Err(format!("'{}' is not a valid setting name", setting.key));
            }
            if setting.kind == SettingKind::Choice && setting.options.is_empty() {
                return Err(format!("the setting '{}' has no options", setting.key));
            }
        }
        let is_secret = |key: &String| {
            self.settings.iter().any(|s| s.key == *key && s.kind == SettingKind::Secret)
        };
        if let Some(key) = self.permissions.secrets.iter().find(|key| !is_secret(key)) {
            return Err(format!("the secret '{key}' needs a setting of the kind 'secret'"));
        }
        Ok(())
    }

    pub fn is(&self, kind: PluginKind) -> bool {
        self.kind.contains(&kind)
    }

    /// Id of the store this plugin adds.
    pub fn store_id(&self) -> String {
        format!("plugin.{}", self.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VALID: &str = r#"
id = "community.example"
name = "Example"
version = "1.0.0"
api_version = 1
entry = "index.js"
kind = ["store"]
[permissions]
net_hosts = ["api.example.net", "*.cdn.example.net"]
secrets = ["token"]
[store]
content_types = ["mod", "resourcepack"]
[[settings]]
key = "token"
label = "API token"
kind = "secret"
"#;

    #[test]
    fn mistakes_are_named() {
        let manifest = PluginManifest::parse(VALID).expect("valid");
        assert_eq!(manifest.store.content_types().len(), 2);
        assert_eq!(manifest.store_id(), "plugin.community.example");
        for (from, to, reason) in [
            ("community.example", "../evil", "id"),
            ("api_version = 1", "api_version = 9", "api_version"),
            ("index.js", "index.exe", "entry"),
            ("api.example.net", "*.net", "host"),
            ("api.example.net", "api.example.net/path", "host"),
            ("kind = \"secret\"", "kind = \"text\"", "secret"),
            ("net_hosts", "files", "files"),
            ("[\"mod\", \"resourcepack\"]", "[\"car\"]", "content_types"),
        ] {
            let error = PluginManifest::parse(&VALID.replacen(from, to, 1)).expect_err(to);
            assert!(error.contains(reason), "{to}: {error}");
        }
    }

    #[test]
    fn only_accepted_servers_can_be_reached() {
        let permissions = PluginManifest::parse(VALID).expect("valid").permissions;
        let allows = |url: &str| permissions.allows(&Url::parse(url).expect("url"));
        assert!(allows("https://api.example.net/x"));
        assert!(allows("https://API.example.net/x"));
        assert!(allows("https://a.cdn.example.net/x"));
        assert!(!allows("https://cdn.example.net/x"));
        assert!(!allows("https://evilcdn.example.net/x"));
        assert!(!allows("http://api.example.net/x"));
        assert!(!allows("https://api.example.net.evil.org/x"));
        assert!(!allows("https://api.example.net@evil.org/x"));
        assert!(!allows("https://user:pw@api.example.net/x"));
        assert!(!allows("file:///etc/passwd"));

        let mut more = permissions.clone();
        assert!(more.is_covered_by(&permissions));
        more.net_hosts.insert("evil.org".into());
        assert!(!more.is_covered_by(&permissions));
    }
}
