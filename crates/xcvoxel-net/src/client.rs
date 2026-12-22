use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use reqwest::header::{ETAG, IF_NONE_MATCH, LAST_MODIFIED, RETRY_AFTER};
use serde::de::DeserializeOwned;
use sha1::{Digest, Sha1};
use sha2::{Sha256, Sha512};
use tempfile::NamedTempFile;
use tokio::io::AsyncWriteExt;
use tokio::sync::Semaphore;
use tracing::{debug, warn};
use url::Url;
use xcvoxel_db::{Database, HttpCacheEntry, repo::unix_now};

use crate::cas::CasStore;
use crate::error::{NetError, NetResult};
use crate::hash::{ExpectedHash, HashAlgorithm, hex_encode, verify_file};
use crate::rate_limit::HostRateLimiter;

pub const USER_AGENT: &str = "XCVoxel/0.1.0 (+https://github.com/XCraftTM/XCVoxel)";

#[derive(Debug, Clone)]
pub struct DownloadRequest {
    pub url: String,
    pub dest: PathBuf,
    pub expected_hash: Option<ExpectedHash>,
    pub expected_size: Option<u64>,
    pub label: String,
}

#[derive(Debug, Clone)]
pub struct DownloadProgress {
    pub completed_files: usize,
    pub total_files: usize,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub current_label: String,
}

/// Shared async HTTP/2 client with retries, rate limiting, SQLite cache, and CAS blob caching.
#[derive(Clone)]
pub struct NetClient {
    http: reqwest::Client,
    rate_limiter: Arc<HostRateLimiter>,
    cas: Option<CasStore>,
    cache_db_path: Option<PathBuf>,
    use_hardlinks: bool,
}

impl NetClient {
    pub fn new(cas_dir: Option<PathBuf>, use_hardlinks: bool) -> NetResult<Self> {
        Self::with_cache_db(cas_dir, None, use_hardlinks)
    }

    pub fn with_cache_db(
        cas_dir: Option<PathBuf>,
        cache_db_path: Option<PathBuf>,
        use_hardlinks: bool,
    ) -> NetResult<Self> {
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(60))
            .pool_max_idle_per_host(12)
            .build()
            .map_err(NetError::ClientInit)?;

        Ok(Self {
            http,
            rate_limiter: Arc::new(HostRateLimiter::new()),
            cas: cas_dir.map(CasStore::new),
            cache_db_path,
            use_hardlinks,
        })
    }

    pub fn raw_client(&self) -> &reqwest::Client {
        &self.http
    }

    pub async fn get_bytes(&self, url: &str) -> NetResult<Vec<u8>> {
        let resp = self.send_with_retries(url, None).await?;
        resp.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|source| NetError::Http { url: url.to_string(), source })
    }

    pub async fn get_json<T: DeserializeOwned>(&self, url: &str) -> NetResult<T> {
        let bytes = self.get_bytes(url).await?;
        serde_json::from_slice(&bytes)
            .map_err(|source| NetError::Json { url: url.to_string(), source })
    }

    /// Fetch raw bytes with optional SQLite ETag/TTL caching, optional SHA-1 verification,
    /// and graceful offline fallback when cached.
    pub async fn get_bytes_cached(
        &self,
        url: &str,
        ttl_secs: i64,
        expected_sha1: Option<&str>,
    ) -> NetResult<Vec<u8>> {
        let now = unix_now();
        let cached = self.read_cache(url).await?;

        if let Some(entry) = &cached
            && entry.expires_at > now
            && verify_optional_sha1(&entry.body, expected_sha1)
        {
            return Ok(entry.body.clone());
        }

        let etag = cached.as_ref().and_then(|c| c.etag.as_deref());
        match self.send_with_retries(url, etag).await {
            Ok(resp) => {
                if resp.status() == reqwest::StatusCode::NOT_MODIFIED
                    && let Some(mut entry) = cached
                    && verify_optional_sha1(&entry.body, expected_sha1)
                {
                    entry.fetched_at = now;
                    entry.expires_at = now + ttl_secs;
                    let body = entry.body.clone();
                    let _ = self.write_cache(entry).await;
                    return Ok(body);
                }

                let new_etag =
                    resp.headers().get(ETAG).and_then(|v| v.to_str().ok()).map(str::to_string);
                let new_lm = resp
                    .headers()
                    .get(LAST_MODIFIED)
                    .and_then(|v| v.to_str().ok())
                    .map(str::to_string);
                let body = resp
                    .bytes()
                    .await
                    .map(|b| b.to_vec())
                    .map_err(|source| NetError::Http { url: url.to_string(), source })?;

                if let Some(expected) = expected_sha1 {
                    let actual = crate::hash::hash_bytes(&body, HashAlgorithm::Sha1);
                    if !actual.eq_ignore_ascii_case(expected) {
                        return Err(NetError::ChecksumMismatch {
                            path: PathBuf::from(url),
                            expected: expected.to_string(),
                            actual,
                        });
                    }
                }

                let _ = self
                    .write_cache(HttpCacheEntry {
                        url: url.to_string(),
                        etag: new_etag,
                        last_modified: new_lm,
                        body: body.clone(),
                        fetched_at: now,
                        expires_at: now + ttl_secs,
                    })
                    .await;
                Ok(body)
            }
            Err(err) => {
                if let Some(entry) = cached
                    && verify_optional_sha1(&entry.body, expected_sha1)
                {
                    warn!(url, %err, "network request failed; serving stale cached metadata");
                    Ok(entry.body)
                } else {
                    Err(err)
                }
            }
        }
    }

    /// Fetch JSON with SQLite ETag/TTL caching and graceful offline fallback.
    pub async fn get_json_cached<T: DeserializeOwned>(
        &self,
        url: &str,
        ttl_secs: i64,
        expected_sha1: Option<&str>,
    ) -> NetResult<T> {
        let body = self.get_bytes_cached(url, ttl_secs, expected_sha1).await?;
        serde_json::from_slice(&body)
            .map_err(|source| NetError::Json { url: url.to_string(), source })
    }

    async fn read_cache(&self, url: &str) -> NetResult<Option<HttpCacheEntry>> {
        let Some(db_path) = self.cache_db_path.clone() else {
            return Ok(None);
        };
        let url_owned = url.to_string();
        tokio::task::spawn_blocking(move || {
            let db = Database::open(&db_path)?;
            db.get_cache(&url_owned).map_err(NetError::from)
        })
        .await
        .unwrap_or(Ok(None))
    }

    async fn write_cache(&self, entry: HttpCacheEntry) -> NetResult<()> {
        let Some(db_path) = self.cache_db_path.clone() else {
            return Ok(());
        };
        tokio::task::spawn_blocking(move || {
            let db = Database::open(&db_path)?;
            db.put_cache(&entry).map_err(NetError::from)
        })
        .await
        .unwrap_or(Ok(()))
    }

    /// Download a single file with checksum validation, CAS blob deduplication, and retries.
    pub async fn download_file(&self, req: &DownloadRequest) -> NetResult<u64> {
        if let Some(expected) = &req.expected_hash {
            let dest_clone = req.dest.clone();
            let expected_clone = expected.clone();
            let already_valid =
                tokio::task::spawn_blocking(move || verify_file(&dest_clone, &expected_clone))
                    .await
                    .unwrap_or(Ok(false))?;
            if already_valid {
                let len = tokio::fs::metadata(&req.dest).await.map(|m| m.len()).unwrap_or(0);
                return Ok(len);
            }

            if let Some(cas) = &self.cas {
                let cas_clone = cas.clone();
                let expected_clone = expected.clone();
                let hit =
                    tokio::task::spawn_blocking(move || cas_clone.get_verified(&expected_clone))
                        .await
                        .unwrap_or(Ok(None))?;
                if let Some(blob) = hit {
                    let dest = req.dest.clone();
                    let hardlinks = self.use_hardlinks;
                    tokio::task::spawn_blocking(move || {
                        CasStore::materialize(&blob, &dest, hardlinks)
                    })
                    .await
                    .unwrap_or_else(|e| {
                        Err(NetError::Io {
                            path: req.dest.clone(),
                            source: std::io::Error::other(e),
                        })
                    })?;
                    let len = tokio::fs::metadata(&req.dest).await.map(|m| m.len()).unwrap_or(0);
                    return Ok(len);
                }
            }
        } else if req.dest.is_file()
            && let Some(expected_size) = req.expected_size
            && let Ok(meta) = tokio::fs::metadata(&req.dest).await
            && meta.len() == expected_size
        {
            return Ok(expected_size);
        }

        let resp = self.send_with_retries(&req.url, None).await?;
        let parent = req.dest.parent().unwrap_or_else(|| std::path::Path::new(".")).to_path_buf();
        tokio::fs::create_dir_all(&parent)
            .await
            .map_err(|source| NetError::Io { path: parent.clone(), source })?;

        let temp = NamedTempFile::new_in(&parent)
            .map_err(|source| NetError::Io { path: parent.clone(), source })?;
        let temp_path = temp.into_temp_path();
        let mut out_file = tokio::fs::File::create(&temp_path)
            .await
            .map_err(|source| NetError::Io { path: req.dest.clone(), source })?;

        let algo = req.expected_hash.as_ref().map(|h| h.algorithm);
        let mut sha1_h = matches!(algo, Some(HashAlgorithm::Sha1)).then(Sha1::new);
        let mut sha256_h = matches!(algo, Some(HashAlgorithm::Sha256)).then(Sha256::new);
        let mut sha512_h = matches!(algo, Some(HashAlgorithm::Sha512)).then(Sha512::new);
        let mut md5_h = matches!(algo, Some(HashAlgorithm::Md5)).then(md5::Md5::new);

        let mut downloaded = 0_u64;
        let mut stream = resp.bytes_stream();
        while let Some(chunk_res) = stream.next().await {
            let chunk =
                chunk_res.map_err(|source| NetError::Http { url: req.url.clone(), source })?;
            downloaded += chunk.len() as u64;
            if let Some(h) = &mut sha1_h {
                h.update(&chunk);
            }
            if let Some(h) = &mut sha256_h {
                h.update(&chunk);
            }
            if let Some(h) = &mut sha512_h {
                h.update(&chunk);
            }
            if let Some(h) = &mut md5_h {
                h.update(&chunk);
            }
            out_file
                .write_all(&chunk)
                .await
                .map_err(|source| NetError::Io { path: req.dest.clone(), source })?;
        }
        out_file.flush().await.map_err(|source| NetError::Io { path: req.dest.clone(), source })?;
        drop(out_file);

        if let Some(expected) = &req.expected_hash {
            let actual = match expected.algorithm {
                HashAlgorithm::Sha1 => hex_encode(&sha1_h.unwrap().finalize()),
                HashAlgorithm::Sha256 => hex_encode(&sha256_h.unwrap().finalize()),
                HashAlgorithm::Sha512 => hex_encode(&sha512_h.unwrap().finalize()),
                HashAlgorithm::Md5 => hex_encode(&md5_h.unwrap().finalize()),
            };
            if !actual.eq_ignore_ascii_case(&expected.hex) {
                return Err(NetError::ChecksumMismatch {
                    path: req.dest.clone(),
                    expected: expected.hex.clone(),
                    actual,
                });
            }

            if let Some(cas) = &self.cas {
                let staged = temp_path
                    .keep()
                    .map_err(|e| NetError::Io { path: req.dest.clone(), source: e.error })?;
                let cas_clone = cas.clone();
                let exp_clone = expected.clone();
                let dest = req.dest.clone();
                let hardlinks = self.use_hardlinks;
                tokio::task::spawn_blocking(move || -> NetResult<()> {
                    let blob = cas_clone.commit_file(&staged, &exp_clone)?;
                    CasStore::materialize(&blob, &dest, hardlinks)
                })
                .await
                .unwrap_or_else(|e| {
                    Err(NetError::Io { path: req.dest.clone(), source: std::io::Error::other(e) })
                })?;
                return Ok(downloaded);
            }
        }

        temp_path
            .persist(&req.dest)
            .map_err(|e| NetError::Io { path: req.dest.clone(), source: e.error })?;
        Ok(downloaded)
    }

    /// Download many files concurrently up to `max_concurrency`, emitting live progress.
    pub async fn download_batch<F>(
        &self,
        requests: Vec<DownloadRequest>,
        max_concurrency: usize,
        on_progress: F,
    ) -> NetResult<()>
    where
        F: Fn(DownloadProgress) + Send + Sync + 'static,
    {
        let total_files = requests.len();
        if total_files == 0 {
            return Ok(());
        }

        let total_bytes: u64 = requests.iter().filter_map(|r| r.expected_size).sum();
        let completed_files = Arc::new(AtomicUsize::new(0));
        let downloaded_bytes = Arc::new(AtomicU64::new(0));
        let semaphore = Arc::new(Semaphore::new(max_concurrency.max(1)));
        let cb = Arc::new(on_progress);

        let mut tasks = FuturesUnordered::new();
        for req in requests {
            let client = self.clone();
            let sem = semaphore.clone();
            let comp = completed_files.clone();
            let bytes = downloaded_bytes.clone();
            let cb_clone = cb.clone();

            tasks.push(tokio::spawn(async move {
                let _permit = sem.acquire_owned().await.expect("semaphore closed");
                let written = client.download_file(&req).await?;
                let done = comp.fetch_add(1, Ordering::Relaxed) + 1;
                let total_dl = bytes.fetch_add(written, Ordering::Relaxed) + written;
                cb_clone(DownloadProgress {
                    completed_files: done,
                    total_files,
                    downloaded_bytes: total_dl,
                    total_bytes: total_bytes.max(total_dl),
                    current_label: req.label,
                });
                Ok::<(), NetError>(())
            }));
        }

        while let Some(joined) = tasks.next().await {
            match joined {
                Ok(Ok(())) => {}
                Ok(Err(err)) => return Err(err),
                Err(join_err) => {
                    return Err(NetError::Io {
                        path: PathBuf::from("batch"),
                        source: std::io::Error::other(join_err),
                    });
                }
            }
        }
        Ok(())
    }

    async fn send_with_retries(
        &self,
        url: &str,
        etag: Option<&str>,
    ) -> NetResult<reqwest::Response> {
        let parsed = Url::parse(url).map_err(|_| NetError::InvalidUrl(url.to_string()))?;
        let host = parsed.host_str().unwrap_or_default().to_string();

        let max_attempts = 4_u32;
        for attempt in 1..=max_attempts {
            self.rate_limiter.acquire(&host).await;
            let mut req = self.http.get(url);
            if let Some(tag) = etag {
                req = req.header(IF_NONE_MATCH, tag);
            }

            match req.send().await {
                Ok(resp) => {
                    let status = resp.status();
                    if status.is_success() || status == reqwest::StatusCode::NOT_MODIFIED {
                        return Ok(resp);
                    }
                    let retryable = status == reqwest::StatusCode::TOO_MANY_REQUESTS
                        || status.is_server_error();
                    if retryable && attempt < max_attempts {
                        let wait = resp
                            .headers()
                            .get(RETRY_AFTER)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|s| s.parse::<u64>().ok())
                            .map(Duration::from_secs)
                            .unwrap_or_else(|| {
                                Duration::from_millis(400 * u64::from(1_u32 << attempt))
                            });
                        debug!(
                            url,
                            status = status.as_u16(),
                            attempt,
                            ?wait,
                            "retrying HTTP request"
                        );
                        tokio::time::sleep(wait).await;
                        continue;
                    }
                    return Err(NetError::HttpStatus {
                        url: url.to_string(),
                        status: status.as_u16(),
                    });
                }
                Err(source) => {
                    if attempt < max_attempts && (source.is_timeout() || source.is_connect()) {
                        let wait = Duration::from_millis(400 * u64::from(1_u32 << attempt));
                        debug!(url, attempt, ?wait, %source, "retrying after transient network error");
                        tokio::time::sleep(wait).await;
                        continue;
                    }
                    return Err(NetError::Http { url: url.to_string(), source });
                }
            }
        }

        unreachable!("retry loop always returns on final attempt")
    }
}

fn verify_optional_sha1(body: &[u8], expected_sha1: Option<&str>) -> bool {
    match expected_sha1 {
        Some(expected) => {
            crate::hash::hash_bytes(body, HashAlgorithm::Sha1).eq_ignore_ascii_case(expected)
        }
        None => true,
    }
}
