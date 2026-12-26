//! Small helpers all clients share.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use url::Url;
use xcvoxel_core::{LoaderKind, StoreConfigRecord};
use xcvoxel_net::{Headers, NetClient};
use xcvoxel_store::{FileSource, StoreError, StoreInfo, StoreResult};

/// How long lists and project pages may come from the cache.
pub(crate) const SHORT: i64 = 5 * 60;
/// For things that hardly ever change.
pub(crate) const LONG: i64 = 24 * 60 * 60;

const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

/// Encode something as a single path segment, so an id can never change the path.
pub(crate) fn segment(raw: &str) -> String {
    match raw {
        "." | ".." => String::new(),
        _ => utf8_percent_encode(raw, SEGMENT).to_string(),
    }
}

#[derive(Clone)]
pub(crate) struct Api {
    net: NetClient,
    base: String,
    headers: Headers,
}

impl Api {
    pub fn new(net: &NetClient, base: &str, headers: Headers) -> Self {
        Self { net: net.clone(), base: base.trim_end_matches('/').to_string(), headers }
    }

    pub fn url(&self, path: &str, query: &[(&str, String)]) -> StoreResult<String> {
        let raw = format!("{}{path}", self.base);
        let mut url = Url::parse(&raw).map_err(|_| StoreError::ForbiddenUrl(raw))?;
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        Ok(url.into())
    }

    pub async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
        ttl: i64,
    ) -> StoreResult<T> {
        let url = self.url(path, query)?;
        self.net.get_json_cached_with(&url, &self.headers, ttl).await.map_err(StoreError::from_net)
    }

    /// Like [`Self::get`], without a copy on the disk.
    pub async fn get_uncached<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> StoreResult<T> {
        let url = self.url(path, query)?;
        let answer = self.net.get_bytes_with(&url, &self.headers).await;
        let bytes = answer.map_err(StoreError::from_net)?;
        serde_json::from_slice(&bytes).map_err(|err| StoreError::InvalidAnswer(err.to_string()))
    }

    pub async fn get_bytes(&self, path: &str, ttl: i64) -> StoreResult<Vec<u8>> {
        let url = self.url(path, &[])?;
        self.net.get_bytes_cached_with(&url, &self.headers, ttl).await.map_err(StoreError::from_net)
    }

    pub async fn post<B: Serialize + Sync, T: DeserializeOwned>(
        &self,
        path: &str,
        body: &B,
    ) -> StoreResult<T> {
        let url = self.url(path, &[])?;
        self.net.post_json(&url, &self.headers, body).await.map_err(StoreError::from_net)
    }

    /// A file on the store's own server gets the sign-in, others must never see it.
    pub fn file_source(&self, url: &str) -> FileSource {
        let headers = if same_origin(&self.base, url) { self.headers.clone() } else { Vec::new() };
        FileSource::Direct { urls: vec![url.to_string()], headers }
    }
}

pub(crate) fn same_origin(a: &str, b: &str) -> bool {
    match (Url::parse(a), Url::parse(b)) {
        (Ok(a), Ok(b)) => a.origin() == b.origin() && a.origin().is_tuple(),
        _ => false,
    }
}

/// Several services send `null` where a list or text is empty.
pub(crate) fn or_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::deserialize(deserializer)?.unwrap_or_default())
}

/// Loader names as the different stores write them.
pub(crate) fn parse_loader(name: &str) -> Option<LoaderKind> {
    let name: String =
        name.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
    Some(match name.as_str() {
        "fabric" | "fabricloader" => LoaderKind::Fabric,
        "quilt" | "quiltloader" => LoaderKind::Quilt,
        "neoforge" => LoaderKind::NeoForge,
        "forge" | "minecraftforge" => LoaderKind::Forge,
        "liteloader" => LoaderKind::LiteLoader,
        "cleanroom" => LoaderKind::Cleanroom,
        "legacyfabric" => LoaderKind::LegacyFabric,
        "babric" => LoaderKind::Babric,
        "ornithe" => LoaderKind::Ornithe,
        _ => return None,
    })
}

pub(crate) fn info_from(
    record: &StoreConfigRecord,
    content_types: Vec<xcvoxel_core::ContentType>,
    capabilities: xcvoxel_store::StoreCapabilities,
) -> StoreInfo {
    StoreInfo {
        id: record.id.clone(),
        name: record.name.clone(),
        kind: record.kind,
        trust: record.trust_tier,
        accent_color: record.accent_color.clone(),
        content_types,
        capabilities,
    }
}

/// Every word of the search has to appear somewhere.
pub(crate) fn matches_text(query: &str, fields: &[&str]) -> bool {
    let haystack = fields.join(" ").to_lowercase();
    query.to_lowercase().split_whitespace().all(|word| haystack.contains(word))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_cannot_change_the_path() {
        assert_eq!(segment("a/../b?x=1"), "a%2F..%2Fb%3Fx%3D1");
        assert_eq!(segment(".."), "");
        assert_eq!(segment("fabric-api"), "fabric-api");
    }

    #[test]
    fn sign_ins_stay_on_their_own_server() {
        let net = NetClient::new(None, false).expect("client");
        let token = vec![("authorization".to_string(), "secret".to_string())];
        let api = Api::new(&net, "https://mods.example.org/v2", token);
        let headers = |url: &str| match api.file_source(url) {
            FileSource::Direct { headers, .. } => headers.len(),
            FileSource::Manual { .. } => 0,
        };
        assert_eq!(headers("https://mods.example.org/files/a.jar"), 1);
        assert_eq!(headers("https://cdn.example.org/files/a.jar"), 0);
        assert_eq!(headers("http://mods.example.org/files/a.jar"), 0);
    }
}
