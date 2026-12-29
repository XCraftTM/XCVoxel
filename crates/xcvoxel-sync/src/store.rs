//! Pluggable remote storage backends (`RemoteStore`): local/cloud Sync Folder and WebDAV.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use reqwest::{Client, Method, StatusCode};
use url::{Host, Url};
use xcvoxel_core::{safe_join, write_file_atomic};

use crate::error::{SyncError, SyncResult};

/// Minimal key-value abstraction implemented by every sync storage backend.
#[async_trait]
pub trait RemoteStore: Send + Sync {
    /// Verify the backend is reachable and writable.
    async fn probe(&self) -> SyncResult<()>;

    /// Fetch bytes for `key`, or `Ok(None)` when the key does not exist.
    async fn get(&self, key: &str) -> SyncResult<Option<Vec<u8>>>;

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

    pub fn root(&self) -> &Path {
        &self.root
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

    async fn put(&self, key: &str, data: &[u8]) -> SyncResult<()> {
        let path = safe_join(&self.root, key)?;
        let bytes = data.to_vec();
        tokio::task::spawn_blocking(move || {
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
    pub fn new(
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
        let client =
            Client::builder().user_agent(concat!("XCVoxel/", env!("CARGO_PKG_VERSION"))).build()?;
        Ok(Self { client, base_url: parsed, username: username.into(), password: password.into() })
    }

    fn url_for(&self, key: &str) -> SyncResult<Url> {
        let clean = key.trim_start_matches('/');
        if clean.split('/').any(|part| part == ".." || part.is_empty()) {
            return Err(SyncError::InvalidPath(key.to_string()));
        }
        self.base_url.join(clean).map_err(|err| SyncError::InvalidUrl(err.to_string()))
    }

    fn auth(&self, builder: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        if self.username.is_empty() && self.password.is_empty() {
            builder
        } else {
            builder.basic_auth(&self.username, Some(&self.password))
        }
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
            let mkcol = Method::from_bytes(b"MKCOL").expect("valid method");
            let resp = self.auth(self.client.request(mkcol, url)).send().await?;
            match resp.status() {
                StatusCode::CREATED
                | StatusCode::OK
                | StatusCode::NO_CONTENT
                | StatusCode::METHOD_NOT_ALLOWED
                | StatusCode::CONFLICT => {}
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                    return Err(SyncError::Unauthorized);
                }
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
        let propfind = Method::from_bytes(b"PROPFIND").expect("valid method");
        let resp = self
            .auth(self.client.request(propfind, self.base_url.clone()).header("Depth", "0"))
            .send()
            .await?;
        match resp.status() {
            s if s.is_success() || s == StatusCode::MULTI_STATUS => Ok(()),
            StatusCode::NOT_FOUND => {
                // Attempt to create the target collection when the user entered a fresh subfolder.
                let mkcol = Method::from_bytes(b"MKCOL").expect("valid method");
                let created =
                    self.auth(self.client.request(mkcol, self.base_url.clone())).send().await?;
                if created.status().is_success()
                    || created.status() == StatusCode::METHOD_NOT_ALLOWED
                {
                    Ok(())
                } else if matches!(
                    created.status(),
                    StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
                ) {
                    Err(SyncError::Unauthorized)
                } else {
                    Err(SyncError::Backend(format!(
                        "WebDAV endpoint returned {}",
                        created.status()
                    )))
                }
            }
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(SyncError::Unauthorized),
            status => Err(SyncError::Backend(format!("WebDAV endpoint returned {status}"))),
        }
    }

    async fn get(&self, key: &str) -> SyncResult<Option<Vec<u8>>> {
        let url = self.url_for(key)?;
        let resp = self.auth(self.client.get(url)).send().await?;
        match resp.status() {
            StatusCode::NOT_FOUND => Ok(None),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(SyncError::Unauthorized),
            s if s.is_success() => Ok(Some(resp.bytes().await?.to_vec())),
            status => Err(SyncError::Backend(format!("WebDAV GET {key} returned {status}"))),
        }
    }

    async fn put(&self, key: &str, data: &[u8]) -> SyncResult<()> {
        let url = self.url_for(key)?;
        let send = || self.auth(self.client.put(url.clone()).body(data.to_vec())).send();
        let resp = send().await?;
        if matches!(resp.status(), StatusCode::CONFLICT | StatusCode::NOT_FOUND)
            && let Some((parent, _)) = key.rsplit_once('/')
        {
            self.ensure_collection(parent).await?;
            let retry = send().await?;
            return match retry.status() {
                s if s.is_success() => Ok(()),
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(SyncError::Unauthorized),
                status => Err(SyncError::Backend(format!("WebDAV PUT {key} returned {status}"))),
            };
        }
        match resp.status() {
            s if s.is_success() => Ok(()),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(SyncError::Unauthorized),
            status => Err(SyncError::Backend(format!("WebDAV PUT {key} returned {status}"))),
        }
    }

    async fn delete(&self, key: &str) -> SyncResult<()> {
        let url = self.url_for(key)?;
        let resp = self.auth(self.client.delete(url)).send().await?;
        match resp.status() {
            s if s.is_success() || s == StatusCode::NOT_FOUND => Ok(()),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(SyncError::Unauthorized),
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
        let propfind = Method::from_bytes(b"PROPFIND").expect("valid method");
        let resp =
            self.auth(self.client.request(propfind, url).header("Depth", "1")).send().await?;
        match resp.status() {
            StatusCode::NOT_FOUND => return Ok(Vec::new()),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                return Err(SyncError::Unauthorized);
            }
            s if s.is_success() || s == StatusCode::MULTI_STATUS => {}
            status => {
                return Err(SyncError::Backend(format!("WebDAV PROPFIND returned {status}")));
            }
        }
        let xml = resp.text().await?;
        Ok(extract_webdav_children(&xml, clean))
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

        store.delete("devices/pc.json").await.unwrap();
        assert_eq!(store.get("devices/pc.json").await.unwrap(), None);
    }

    #[tokio::test]
    async fn webdav_store_lists_puts_and_rejects_insecure_remote_urls() {
        assert!(WebDavStore::new("http://example.com/dav", "u", "p").is_err());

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

        let store = WebDavStore::new(&format!("{}/dav", server.uri()), "user", "pass").unwrap();
        store.probe().await.unwrap();
        store.put("vault.json", b"{}").await.unwrap();
        assert_eq!(
            store.list_prefix("devices").await.unwrap(),
            vec!["devices/laptop-2.json", "devices/pc-1.json"]
        );
    }
}
