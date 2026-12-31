//! Pluggable remote storage backends (`RemoteStore`): local/cloud Sync Folder and WebDAV.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use reqwest::{Client, Method, RequestBuilder, Response, StatusCode};
use url::{Host, Url};
use xcvoxel_core::{safe_join, write_file_atomic};

use crate::error::{SyncError, SyncResult};

/// For questions and answers without content.
const SHORT: Duration = Duration::from_secs(30);
/// For content. The client already gives up when nothing arrives for a while.
const LONG: Duration = Duration::from_secs(10 * 60);

/// Minimal key-value abstraction implemented by every sync storage backend.
#[async_trait]
pub trait RemoteStore: Send + Sync {
    /// Make the place if it does not exist, and verify that it is reachable and writable.
    async fn probe(&self) -> SyncResult<()>;

    /// Fetch bytes for `key`, or `Ok(None)` when the key does not exist.
    async fn get(&self, key: &str) -> SyncResult<Option<Vec<u8>>>;

    async fn exists(&self, key: &str) -> SyncResult<bool>;

    /// Write bytes atomically to `key`, creating parent directories/collections as needed.
    async fn put(&self, key: &str, data: &[u8]) -> SyncResult<()>;

    /// Remove `key` if it exists.
    async fn delete(&self, key: &str) -> SyncResult<()>;

    /// List direct child keys under `prefix` (e.g. `"devices"` -> `["devices/pc.json"]`).
    async fn list_prefix(&self, prefix: &str) -> SyncResult<Vec<String>>;
}

// -----------------------------------------------------------------------------
// Local / Cloud-Drive / Syncthing / NAS Folder Backend
// -----------------------------------------------------------------------------

pub struct FolderStore {
    root: PathBuf,
}

impl FolderStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
}

#[async_trait]
impl RemoteStore for FolderStore {
    async fn probe(&self) -> SyncResult<()> {
        let root = self.root.clone();
        tokio::task::spawn_blocking(move || {
            fs::create_dir_all(&root).map_err(SyncError::io(&root))?;
            // Verify write permissions with a temporary file.
            let probe = root.join(".xcvoxel-probe");
            write_file_atomic(&probe, b"ok")?;
            let _ = fs::remove_file(&probe);
            Ok(())
        })
        .await
        .map_err(|err| SyncError::Backend(err.to_string()))?
    }

    async fn get(&self, key: &str) -> SyncResult<Option<Vec<u8>>> {
        let path = safe_join(&self.root, key)?;
        tokio::task::spawn_blocking(move || {
            if !path.is_file() {
                return Ok(None);
            }
            Ok(Some(fs::read(&path).map_err(SyncError::io(&path))?))
        })
        .await
        .map_err(|err| SyncError::Backend(err.to_string()))?
    }

    async fn exists(&self, key: &str) -> SyncResult<bool> {
        Ok(tokio::fs::try_exists(safe_join(&self.root, key)?).await.unwrap_or(false))
    }

    async fn put(&self, key: &str, data: &[u8]) -> SyncResult<()> {
        let (root, path) = (self.root.clone(), safe_join(&self.root, key)?);
        let bytes = data.to_vec();
        tokio::task::spawn_blocking(move || {
            // Without its drive, the folder would be made somewhere else.
            if !root.is_dir() {
                return Err(SyncError::VaultMissing);
            }
            write_file_atomic(&path, &bytes)?;
            Ok(())
        })
        .await
        .map_err(|err| SyncError::Backend(err.to_string()))?
    }

    async fn delete(&self, key: &str) -> SyncResult<()> {
        let path = safe_join(&self.root, key)?;
        tokio::task::spawn_blocking(move || {
            if path.is_file() {
                fs::remove_file(&path).map_err(SyncError::io(&path))?;
            }
            Ok(())
        })
        .await
        .map_err(|err| SyncError::Backend(err.to_string()))?
    }

    async fn list_prefix(&self, prefix: &str) -> SyncResult<Vec<String>> {
        let clean = prefix.trim_matches('/');
        let dir = if clean.is_empty() { self.root.clone() } else { safe_join(&self.root, clean)? };
        let prefix_str = clean.to_string();
        tokio::task::spawn_blocking(move || {
            if !dir.is_dir() {
                return Ok(Vec::new());
            }
            let mut keys = Vec::new();
            for entry in fs::read_dir(&dir).map_err(SyncError::io(&dir))?.flatten() {
                if !entry.path().is_file() {
                    continue;
                }
                let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                    continue;
                };
                if name.starts_with('.') {
                    continue;
                }
                let key = if prefix_str.is_empty() { name } else { format!("{prefix_str}/{name}") };
                keys.push(key);
            }
            keys.sort();
            Ok(keys)
        })
        .await
        .map_err(|err| SyncError::Backend(err.to_string()))?
    }
}

// -----------------------------------------------------------------------------
// WebDAV Backend (Nextcloud, ownCloud, Koofr, Storage Box, NAS)
// -----------------------------------------------------------------------------

pub struct WebDavStore {
    client: Client,
    base_url: Url,
    username: String,
    password: String,
}

impl WebDavStore {
    /// `client` is the launcher's own, which knows the proxy.
    pub fn new(
        client: Client,
        base_url: &str,
        username: impl Into<String>,
        password: impl Into<String>,
    ) -> SyncResult<Self> {
        let trimmed = base_url.trim().trim_end_matches('/');
        let parsed = Url::parse(&format!("{trimmed}/"))
            .map_err(|err| SyncError::InvalidUrl(err.to_string()))?;
        let is_local = matches!(parsed.host(), Some(Host::Ipv4(ip)) if ip.is_loopback())
            || matches!(parsed.host(), Some(Host::Domain("localhost")));
        if parsed.scheme() != "https" && !(parsed.scheme() == "http" && is_local) {
            return Err(SyncError::InvalidUrl(
                "WebDAV address must use https:// (or http://localhost for local testing)".into(),
            ));
        }
        Ok(Self { client, base_url: parsed, username: username.into(), password: password.into() })
    }

    fn url_for(&self, key: &str) -> SyncResult<Url> {
        let clean = key.trim_start_matches('/');
        if clean.split('/').any(|part| part == ".." || part.is_empty()) {
            return Err(SyncError::InvalidPath(key.to_string()));
        }
        self.base_url.join(clean).map_err(|err| SyncError::InvalidUrl(err.to_string()))
    }

    async fn send(&self, request: RequestBuilder, limit: Duration) -> SyncResult<Response> {
        let request = if self.username.is_empty() && self.password.is_empty() {
            request
        } else {
            request.basic_auth(&self.username, Some(&self.password))
        };
        let answer = request.timeout(limit).send().await?;
        match answer.status() {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(SyncError::Unauthorized),
            _ => Ok(answer),
        }
    }

    async fn make_collection(&self, url: Url) -> SyncResult<StatusCode> {
        let mkcol = Method::from_bytes(b"MKCOL").expect("valid method");
        Ok(self.send(self.client.request(mkcol, url), SHORT).await?.status())
    }

    async fn find(&self, url: Url, depth: &str) -> SyncResult<Response> {
        let propfind = Method::from_bytes(b"PROPFIND").expect("valid method");
        self.send(self.client.request(propfind, url).header("Depth", depth), LONG).await
    }

    async fn ensure_collection(&self, dir_key: &str) -> SyncResult<()> {
        let parts: Vec<&str> = dir_key.split('/').filter(|p| !p.is_empty()).collect();
        let mut current = String::new();
        for part in parts {
            if !current.is_empty() {
                current.push('/');
            }
            current.push_str(part);
            let url = self
                .base_url
                .join(&format!("{current}/"))
                .map_err(|err| SyncError::InvalidUrl(err.to_string()))?;
            match self.make_collection(url).await? {
                StatusCode::CREATED
                | StatusCode::OK
                | StatusCode::NO_CONTENT
                | StatusCode::METHOD_NOT_ALLOWED
                | StatusCode::CONFLICT => {}
                status => {
                    return Err(SyncError::Backend(format!("WebDAV MKCOL returned {status}")));
                }
            }
        }
        Ok(())
    }
}

#[async_trait]
impl RemoteStore for WebDavStore {
    async fn probe(&self) -> SyncResult<()> {
        match self.find(self.base_url.clone(), "0").await?.status() {
            s if s.is_success() => Ok(()),
            StatusCode::NOT_FOUND => {
                // Attempt to create the target collection when the user entered a fresh subfolder.
                match self.make_collection(self.base_url.clone()).await? {
                    s if s.is_success() || s == StatusCode::METHOD_NOT_ALLOWED => Ok(()),
                    s => Err(SyncError::Backend(format!("WebDAV endpoint returned {s}"))),
                }
            }
            status => Err(SyncError::Backend(format!("WebDAV endpoint returned {status}"))),
        }
    }

    async fn get(&self, key: &str) -> SyncResult<Option<Vec<u8>>> {
        let resp = self.send(self.client.get(self.url_for(key)?), LONG).await?;
        match resp.status() {
            StatusCode::NOT_FOUND => Ok(None),
            s if s.is_success() => Ok(Some(resp.bytes().await?.to_vec())),
            status => Err(SyncError::Backend(format!("WebDAV GET {key} returned {status}"))),
        }
    }

    async fn exists(&self, key: &str) -> SyncResult<bool> {
        match self.send(self.client.head(self.url_for(key)?), SHORT).await?.status() {
            StatusCode::NOT_FOUND => Ok(false),
            s if s.is_success() => Ok(true),
            status => Err(SyncError::Backend(format!("WebDAV HEAD {key} returned {status}"))),
        }
    }

    async fn put(&self, key: &str, data: &[u8]) -> SyncResult<()> {
        let url = self.url_for(key)?;
        let put = || self.send(self.client.put(url.clone()).body(data.to_vec()), LONG);
        let mut status = put().await?.status();
        if matches!(status, StatusCode::CONFLICT | StatusCode::NOT_FOUND)
            && let Some((parent, _)) = key.rsplit_once('/')
        {
            self.ensure_collection(parent).await?;
            status = put().await?.status();
        }
        if status.is_success() {
            Ok(())
        } else {
            Err(SyncError::Backend(format!("WebDAV PUT {key} returned {status}")))
        }
    }

    async fn delete(&self, key: &str) -> SyncResult<()> {
        match self.send(self.client.delete(self.url_for(key)?), SHORT).await?.status() {
            s if s.is_success() || s == StatusCode::NOT_FOUND => Ok(()),
            status => Err(SyncError::Backend(format!("WebDAV DELETE {key} returned {status}"))),
        }
    }

    async fn list_prefix(&self, prefix: &str) -> SyncResult<Vec<String>> {
        let clean = prefix.trim_matches('/');
        let url = if clean.is_empty() {
            self.base_url.clone()
        } else {
            self.base_url
                .join(&format!("{clean}/"))
                .map_err(|err| SyncError::InvalidUrl(err.to_string()))?
        };
        let resp = self.find(url, "1").await?;
        match resp.status() {
            StatusCode::NOT_FOUND => Ok(Vec::new()),
            s if s.is_success() => Ok(extract_webdav_children(&resp.text().await?, clean)),
            status => Err(SyncError::Backend(format!("WebDAV PROPFIND returned {status}"))),
        }
    }
}

/// Extract direct child file names from a WebDAV `PROPFIND` XML response.
fn extract_webdav_children(xml: &str, prefix: &str) -> Vec<String> {
    let mut keys = BTreeSet::new();
    let lower = xml.to_ascii_lowercase();
    let mut pos = 0usize;
    while let Some(open) = lower[pos..].find("href>") {
        let start = pos + open + "href>".len();
        let Some(end_rel) = lower[start..].find("</") else {
            break;
        };
        let href = xml[start..start + end_rel].trim();
        pos = start + end_rel + 2;
        if href.ends_with('/') {
            continue;
        }
        let path_part =
            Url::parse(href).map_or_else(|_| href.to_string(), |u| u.path().to_string());
        let Some(file) = path_part.rsplit('/').next().filter(|f| !f.is_empty()) else {
            continue;
        };
        if file == prefix || file.starts_with('.') {
            continue;
        }
        let key = if prefix.is_empty() { file.to_string() } else { format!("{prefix}/{file}") };
        keys.insert(key);
    }
    keys.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    #[tokio::test]
    async fn folder_store_round_trip() {
        let tmp = TempDir::new().unwrap();
        let store = FolderStore::new(tmp.path().join("vault"));
        store.probe().await.unwrap();
        assert_eq!(store.get("vault.json").await.unwrap(), None);
        assert!(!store.exists("devices/pc.json").await.unwrap());

        store.put("devices/pc.json", b"hello").await.unwrap();
        store.put("devices/laptop.json", b"world").await.unwrap();
        assert_eq!(
            store.get("devices/pc.json").await.unwrap().as_deref(),
            Some(b"hello".as_slice())
        );
        assert_eq!(
            store.list_prefix("devices").await.unwrap(),
            vec!["devices/laptop.json", "devices/pc.json"]
        );

        assert!(store.exists("devices/pc.json").await.unwrap());
        store.delete("devices/pc.json").await.unwrap();
        assert_eq!(store.get("devices/pc.json").await.unwrap(), None);

        // The drive is gone.
        std::fs::remove_dir_all(tmp.path().join("vault")).unwrap();
        assert!(matches!(store.put("a", b"x").await, Err(SyncError::VaultMissing)));
        assert!(!tmp.path().join("vault").exists());
    }

    #[tokio::test]
    async fn webdav_store_lists_puts_and_rejects_insecure_remote_urls() {
        assert!(WebDavStore::new(Client::new(), "http://example.com/dav", "u", "p").is_err());

        let server = MockServer::start().await;
        Mock::given(method("PROPFIND"))
            .and(path("/dav/"))
            .respond_with(ResponseTemplate::new(207).set_body_string("<d:multistatus/>"))
            .mount(&server)
            .await;
        Mock::given(method("PROPFIND"))
            .and(path("/dav/devices/"))
            .respond_with(ResponseTemplate::new(207).set_body_string(
                r#"<d:multistatus xmlns:d="DAV:">
                    <d:response><d:href>/dav/devices/</d:href></d:response>
                    <d:response><d:href>/dav/devices/pc-1.json</d:href></d:response>
                    <d:response><d:href>/dav/devices/laptop-2.json</d:href></d:response>
                </d:multistatus>"#,
            ))
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path("/dav/vault.json"))
            .respond_with(ResponseTemplate::new(201))
            .mount(&server)
            .await;

        let store =
            WebDavStore::new(Client::new(), &format!("{}/dav", server.uri()), "user", "pass")
                .unwrap();
        store.probe().await.unwrap();
        store.put("vault.json", b"{}").await.unwrap();
        assert!(!store.exists("vault.json").await.unwrap());
        assert_eq!(
            store.list_prefix("devices").await.unwrap(),
            vec!["devices/laptop-2.json", "devices/pc-1.json"]
        );
    }
}
