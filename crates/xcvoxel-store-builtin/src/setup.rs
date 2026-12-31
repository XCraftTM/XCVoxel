//! Turns saved store settings into clients, and finds out what kind of store an address is.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use url::Url;
use xcvoxel_core::{StoreConfigRecord, StoreKind, StoreTrustTier, unix_now};
use xcvoxel_net::{Headers, NetClient, NetError};
use xcvoxel_store::{EXTERNAL, StoreError, StoreProvider, StoreResult};

use crate::atlauncher::AtLauncher;
use crate::curseforge::CurseForge;
use crate::ftb::Ftb;
use crate::github::GitHub;
use crate::modrinth::Modrinth;
use crate::technic::{SolderStore, Technic};
use crate::xcstore::{Manifest, XcStore, check_signature, check_url};

const DEFAULT_ACCENT: &str = "#00E5FF";
const ANSWER_LIMIT: usize = 4 * 1024 * 1024;

/// How a store wants to receive its token. The token itself is only in the system's keyring.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AuthMethod {
    #[default]
    None,
    Bearer {
        #[serde(default)]
        optional: bool,
    },
    Header {
        name: String,
        #[serde(default)]
        optional: bool,
    },
}

impl AuthMethod {
    fn headers(&self, secret: Option<&str>) -> Headers {
        match (self, secret) {
            (Self::Bearer { .. }, Some(secret)) => {
                vec![("authorization".to_string(), format!("Bearer {secret}"))]
            }
            (Self::Header { name, .. }, Some(secret)) => {
                vec![(name.to_ascii_lowercase(), secret.to_string())]
            }
            _ => Vec::new(),
        }
    }
}

/// What is saved in a store's `config_json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StoreOptions {
    pub auth: AuthMethod,
    /// Page where users get their token.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub login_url: Option<String>,
    /// Plain HTTP in the local network is fine for this store.
    pub allow_lan: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest: Option<Manifest>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretNeed {
    None,
    Optional,
    Required,
}

pub fn store_options(record: &StoreConfigRecord) -> StoreOptions {
    serde_json::from_str(&record.config_json).unwrap_or_default()
}

/// The icon of a store on its own website. These are trademarks, and some of their owners do not let
/// others pass them on. So none of them is part of the launcher, which loads them like a browser.
pub fn icon_url(record: &StoreConfigRecord) -> Option<String> {
    let url = match record.kind {
        StoreKind::BuiltinModrinth => "https://cdn.modrinth.com/modrinth-new.png",
        StoreKind::BuiltinCurseForge => "https://static-beta.curseforge.com/images/favicon.ico",
        StoreKind::BuiltinFtb => "https://www.feed-the-beast.com/fav/android-icon-192x192.png",
        StoreKind::BuiltinAtLauncher => "https://atlauncher.com/favicon.ico",
        StoreKind::BuiltinTechnic => "https://www.technicpack.net/favicon.ico",
        StoreKind::BuiltinGitHub => "https://github.githubassets.com/favicons/favicon-dark.svg",
        StoreKind::XcStoreV1 => return store_options(record).manifest?.icon_url,
        StoreKind::ModrinthCompat | StoreKind::Solder | StoreKind::PluginQuickJs => return None,
    };
    Some(url.to_string())
}

/// Whether the user has to give a key or token to a store.
pub fn secret_need(record: &StoreConfigRecord) -> SecretNeed {
    let from = |optional| if optional { SecretNeed::Optional } else { SecretNeed::Required };
    match record.kind {
        StoreKind::BuiltinCurseForge => SecretNeed::Required,
        StoreKind::BuiltinGitHub | StoreKind::Solder => SecretNeed::Optional,
        StoreKind::XcStoreV1 | StoreKind::ModrinthCompat => match store_options(record).auth {
            AuthMethod::None => SecretNeed::None,
            AuthMethod::Bearer { optional } | AuthMethod::Header { optional, .. } => from(optional),
        },
        _ => SecretNeed::None,
    }
}

/// Create the client for a store. Plugins are not handled here.
pub fn build_store(
    net: &NetClient,
    record: &StoreConfigRecord,
    secret: Option<String>,
) -> StoreResult<Arc<dyn StoreProvider>> {
    let secret = secret.filter(|secret| !secret.trim().is_empty());
    let options = store_options(record);
    let headers = options.auth.headers(secret.as_deref());
    Ok(match record.kind {
        StoreKind::BuiltinModrinth => Arc::new(Modrinth::new(net, record, Headers::new())),
        StoreKind::BuiltinCurseForge => Arc::new(CurseForge::new(net, record, secret)),
        StoreKind::BuiltinFtb => Arc::new(Ftb::new(net, record)),
        StoreKind::BuiltinAtLauncher => Arc::new(AtLauncher::new(net, record)),
        StoreKind::BuiltinTechnic => Arc::new(Technic::new(net, record)),
        StoreKind::BuiltinGitHub => Arc::new(GitHub::new(net, record, secret)),
        StoreKind::ModrinthCompat => {
            let base = record.base_url.as_deref().unwrap_or_default();
            check_url(base, options.allow_lan)?;
            Arc::new(Modrinth::new(net, record, headers))
        }
        StoreKind::Solder => {
            let base = record.base_url.as_deref().unwrap_or_default();
            check_url(base, options.allow_lan)?;
            Arc::new(SolderStore::new(net, record, secret)?)
        }
        StoreKind::XcStoreV1 => {
            let manifest = options.manifest.as_ref().ok_or_else(|| {
                StoreError::InvalidAnswer("the store's manifest is missing".to_string())
            })?;
            Arc::new(XcStore::new(net, record, manifest, headers)?)
        }
        StoreKind::PluginQuickJs => return Err(StoreError::Unsupported("plugin stores")),
    })
}

/// Look at an address the user pasted and work out how to talk to the store behind it. Nothing
/// is saved; the caller shows the result first.
pub async fn probe_store(
    net: &NetClient,
    address: &str,
    auth: Option<(AuthMethod, String)>,
) -> StoreResult<StoreConfigRecord> {
    let address = address.trim();
    let address = if address.contains("://") {
        address.to_string()
    } else if address.starts_with("localhost") || address.starts_with("127.") {
        format!("http://{address}")
    } else {
        format!("https://{address}")
    };
    // Typing `http://` for a local address is the user's permission to use it.
    let allow_lan = address.starts_with("http://");
    let url = check_url(&address, allow_lan)?;
    let probe = Probe { net, allow_lan, auth };

    let mut last_error = None;
    for candidate in manifest_addresses(&url) {
        match probe.manifest(&candidate).await {
            Ok(record) => return Ok(record),
            // A manifest is there, but something is wrong with it: say so.
            Err(err @ (StoreError::BadSignature | StoreError::ForbiddenUrl(_))) => return Err(err),
            Err(err @ StoreError::InvalidAnswer(_)) if url.path().ends_with(".json") => {
                return Err(err);
            }
            Err(err) => last_error = Some(err),
        }
    }
    let base = address.trim_end_matches('/');
    for candidate in [base.to_string(), format!("{base}/v2"), format!("{base}/api/v2")] {
        match probe.modrinth(&candidate).await {
            Ok(record) => return Ok(record),
            Err(err @ (StoreError::AuthRejected | StoreError::AuthRequired)) => {
                last_error = Some(err);
            }
            Err(_) => {}
        }
    }
    for candidate in [base.to_string(), format!("{base}/api")] {
        if let Ok(record) = probe.solder(&candidate).await {
            return Ok(record);
        }
    }
    Err(match last_error {
        Some(StoreError::AuthRejected) => StoreError::AuthRequired,
        Some(err @ StoreError::Net(NetError::Http { .. })) => err,
        _ => StoreError::NotFound(address),
    })
}

fn manifest_addresses(url: &Url) -> Vec<String> {
    if url.path().ends_with(".json") {
        return vec![url.to_string()];
    }
    let base = url.as_str().trim_end_matches('/');
    let mut addresses = vec![format!("{base}/xcstore.json")];
    if let Ok(root) = url.join("/xcstore.json")
        && root.as_str() != addresses[0]
    {
        addresses.push(root.into());
    }
    addresses
}

struct Probe<'a> {
    net: &'a NetClient,
    allow_lan: bool,
    auth: Option<(AuthMethod, String)>,
}

impl Probe<'_> {
    fn headers(&self) -> Headers {
        self.auth.as_ref().map(|(auth, secret)| auth.headers(Some(secret))).unwrap_or_default()
    }

    async fn fetch(&self, url: &str) -> StoreResult<Vec<u8>> {
        let (status, _, body) = self
            .net
            .request_raw("GET", url, &self.headers(), None, ANSWER_LIMIT, &|target| {
                check_url(target.as_str(), self.allow_lan).is_ok()
            })
            .await?;
        match status {
            200..=299 => Ok(body),
            401 | 403 => Err(StoreError::AuthRejected),
            _ => Err(StoreError::NotFound(url.to_string())),
        }
    }

    fn record(
        &self,
        kind: StoreKind,
        id: &str,
        name: String,
        base_url: String,
        options: &StoreOptions,
    ) -> StoreConfigRecord {
        StoreConfigRecord {
            id: format!("{EXTERNAL}{}", id.to_ascii_lowercase()),
            name,
            kind,
            base_url: Some(base_url),
            enabled: true,
            priority: 100,
            trust_tier: StoreTrustTier::UserAdded,
            accent_color: DEFAULT_ACCENT.to_string(),
            config_json: serde_json::to_string(options).unwrap_or_default(),
            created_at: unix_now(),
        }
    }

    async fn manifest(&self, url: &str) -> StoreResult<StoreConfigRecord> {
        let bytes = self.fetch(url).await?;
        let manifest = Manifest::parse(url, &bytes, self.allow_lan)?;
        if let Some(key) = &manifest.public_key_ed25519 {
            let signature =
                self.fetch(&format!("{url}.sig")).await.map_err(|_| StoreError::BadSignature)?;
            check_signature(key, &signature, &bytes)?;
        }
        let auth = manifest.auth.as_ref();
        let optional = auth.is_some_and(|auth| auth.kind.ends_with("_optional"));
        let method = match auth.map(|auth| auth.kind.trim_end_matches("_optional")) {
            Some("bearer") => AuthMethod::Bearer { optional },
            Some("header") => AuthMethod::Header {
                name: auth.and_then(|a| a.header.clone()).unwrap_or_else(|| "X-Api-Key".into()),
                optional,
            },
            None | Some("none") => AuthMethod::None,
            Some(other) => {
                return Err(StoreError::InvalidAnswer(format!("unknown auth type '{other}'")));
            }
        };
        let options = StoreOptions {
            auth: method,
            login_url: auth
                .and_then(|auth| auth.login_url.clone())
                .filter(|url| check_url(url, self.allow_lan).is_ok()),
            allow_lan: self.allow_lan,
            manifest: Some(manifest.clone()),
        };
        let mut record = self.record(
            StoreKind::XcStoreV1,
            &manifest.id,
            manifest.name.trim().to_string(),
            url.to_string(),
            &options,
        );
        if let Some(color) = manifest.accent_color.filter(|color| is_color(color)) {
            record.accent_color = color;
        }
        Ok(record)
    }

    async fn modrinth(&self, base: &str) -> StoreResult<StoreConfigRecord> {
        #[derive(Deserialize)]
        struct Shape {
            #[serde(rename = "hits")]
            _hits: Vec<serde::de::IgnoredAny>,
            #[serde(rename = "total_hits")]
            _total: u64,
        }
        let bytes = self.fetch(&format!("{base}/search?limit=1")).await?;
        serde_json::from_slice::<Shape>(&bytes)
            .map_err(|err| StoreError::InvalidAnswer(err.to_string()))?;
        Ok(self.by_host(StoreKind::ModrinthCompat, base))
    }

    async fn solder(&self, base: &str) -> StoreResult<StoreConfigRecord> {
        #[derive(Deserialize)]
        struct Shape {
            #[serde(rename = "modpacks")]
            _modpacks: serde_json::Map<String, serde_json::Value>,
        }
        let bytes = self.fetch(&format!("{base}/modpack")).await?;
        serde_json::from_slice::<Shape>(&bytes)
            .map_err(|err| StoreError::InvalidAnswer(err.to_string()))?;
        Ok(self.by_host(StoreKind::Solder, base))
    }

    fn by_host(&self, kind: StoreKind, base: &str) -> StoreConfigRecord {
        let host = Url::parse(base)
            .ok()
            .and_then(|url| url.host_str().map(str::to_string))
            .unwrap_or_else(|| "store".to_string());
        let id: String =
            host.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
        let options = StoreOptions {
            auth: self.auth.as_ref().map(|(auth, _)| auth.clone()).unwrap_or_default(),
            allow_lan: self.allow_lan,
            ..StoreOptions::default()
        };
        self.record(kind, &id, host, base.to_string(), &options)
    }
}

fn is_color(text: &str) -> bool {
    text.len() == 7 && text.starts_with('#') && text.chars().skip(1).all(|c| c.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    async fn answer(server: &MockServer, at: &str, body: serde_json::Value) {
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn addresses_are_recognized() {
        let net = NetClient::new(None, false).expect("client");
        let server = MockServer::start().await;
        answer(
            &server,
            "/shop/xcstore.json",
            json!({ "specVersion": 1, "id": "Shop", "name": "My Shop", "mode": "static",
                "staticCatalogUrl": "catalog.json", "accentColor": "#112233",
                "auth": { "type": "bearer_optional" } }),
        )
        .await;
        answer(&server, "/labrinth/v2/search", json!({ "hits": [], "total_hits": 0 })).await;
        answer(&server, "/solder/api/modpack", json!({ "modpacks": { "a": "A" } })).await;

        let shop = probe_store(&net, &format!("{}/shop/", server.uri()), None).await.expect("shop");
        assert_eq!((shop.id.as_str(), shop.kind), ("ext.shop", StoreKind::XcStoreV1));
        assert_eq!(shop.accent_color, "#112233");
        assert_eq!(secret_need(&shop), SecretNeed::Optional);
        assert!(build_store(&net, &shop, None).is_ok());

        let compat =
            probe_store(&net, &format!("{}/labrinth", server.uri()), None).await.expect("compat");
        assert_eq!(compat.kind, StoreKind::ModrinthCompat);
        assert_eq!(compat.base_url, Some(format!("{}/labrinth/v2", server.uri())));

        let solder =
            probe_store(&net, &format!("{}/solder", server.uri()), None).await.expect("solder");
        assert_eq!(solder.kind, StoreKind::Solder);

        let nothing = probe_store(&net, &format!("{}/nothing", server.uri()), None).await;
        assert!(matches!(nothing, Err(StoreError::NotFound(_))));
        let public = probe_store(&net, "http://example.org", None).await;
        assert!(matches!(public, Err(StoreError::ForbiddenUrl(_))));
    }

    #[tokio::test]
    async fn protected_stores_ask_for_a_token() {
        let net = NetClient::new(None, false).expect("client");
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v2/search"))
            .and(header("x-api-key", "right"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({ "hits": [], "total_hits": 0 })),
            )
            .mount(&server)
            .await;
        Mock::given(path("/v2/search"))
            .respond_with(ResponseTemplate::new(401))
            .with_priority(9)
            .mount(&server)
            .await;
        let without = probe_store(&net, &server.uri(), None).await;
        assert!(matches!(without, Err(StoreError::AuthRequired)));
        let method = AuthMethod::Header { name: "X-Api-Key".into(), optional: false };
        let record = probe_store(&net, &server.uri(), Some((method.clone(), "right".into())))
            .await
            .expect("record");
        assert_eq!(store_options(&record).auth, method);
        assert!(!record.config_json.contains("right"), "tokens are never part of the settings");
    }
}
