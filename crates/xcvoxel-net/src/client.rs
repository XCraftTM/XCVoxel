use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use futures_util::StreamExt;
use reqwest::header::{ETAG, IF_NONE_MATCH, LAST_MODIFIED, LOCATION, RETRY_AFTER};
use reqwest::redirect::Policy;
use reqwest::{Method, NoProxy, StatusCode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use tempfile::NamedTempFile;
use tokio::io::AsyncWriteExt;
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;
use tracing::{debug, warn};
use url::Url;
use xcvoxel_core::{ProxyConfig, ProxyKind, unix_now};
use xcvoxel_db::{HttpCache, HttpCacheEntry};

use crate::cas::CasStore;
use crate::error::{NetError, NetResult};
use crate::hash::{ExpectedHash, HashAlgorithm, StreamHasher, hash_bytes, verify_file};
use crate::rate_limit::HostRateLimiter;

pub const USER_AGENT: &str =
    concat!("XCVoxel/", env!("CARGO_PKG_VERSION"), " (+", env!("CARGO_PKG_REPOSITORY"), ")");

const MAX_ATTEMPTS: u32 = 4;
const MAX_REDIRECTS: usize = 10;
/// Seconds after which answers of stores are deleted.
const KEEP_STORE_ANSWERS: i64 = 30 * 24 * 3600;

tokio::task_local! {
    static ONLY_FROM_DISK: ();
}

/// Let `work` have cached answers no matter how old they are. Nothing is sent: whatever is not
/// there fails as if there was no connection.
pub async fn from_disk<T>(work: impl Future<Output = T>) -> T {
    ONLY_FROM_DISK.scope((), work).await
}

/// Whether this is part of the work of [`from_disk`].
pub fn is_from_disk() -> bool {
    ONLY_FROM_DISK.try_with(|()| ()).is_ok()
}

/// An address no game can start without. It tells a missing connection from a server that is
/// down.
const CONNECTION_CHECK: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(6);
/// Pause before looking for a missing connection again.
const LOOK_AGAIN: Duration = Duration::from_secs(15);

/// A file that is loading reports its progress about this often, in bytes.
const REPORT_EVERY: u64 = 256 * 1024;

/// Gets how many bytes of a file have arrived. Starts over when the download does.
type OnBytes<'a> = &'a (dyn Fn(u64) + Send + Sync);

/// Extra request headers. Never sent to another host after a redirect.
///
/// A name that starts with [`SECRET_QUERY`] is part of the address instead, for servers that want
/// their key there. Like headers, it is not in errors, logs and the cache.
pub type Headers = Vec<(String, String)>;

/// See [`Headers`]. No real header can start with it.
pub const SECRET_QUERY: char = '?';

/// A manual proxy is not asked for these. It would look for them on its own computer.
const THIS_COMPUTER: &str = "localhost, 127.0.0.0/8, ::1";

#[derive(Debug, Clone, Default)]
pub struct DownloadRequest {
    pub url: String,
    pub dest: PathBuf,
    pub expected_hash: Option<ExpectedHash>,
    pub expected_size: Option<u64>,
    pub label: String,
    pub headers: Headers,
}

impl DownloadRequest {
    pub fn new(url: impl Into<String>, dest: impl Into<PathBuf>, label: impl Into<String>) -> Self {
        Self { url: url.into(), dest: dest.into(), label: label.into(), ..Self::default() }
    }

    pub fn hash(mut self, hash: Option<ExpectedHash>) -> Self {
        self.expected_hash = hash;
        self
    }

    pub fn size(mut self, size: Option<u64>) -> Self {
        self.expected_size = size;
        self
    }

    pub fn headers(mut self, headers: Headers) -> Self {
        self.headers = headers;
        self
    }
}

#[derive(Debug, Clone, Default)]
pub struct DownloadProgress {
    pub completed_files: usize,
    pub total_files: usize,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub current_label: String,
}

struct HttpClients {
    http: reqwest::Client,
    /// Used for requests with extra headers: redirects are followed by hand so credentials
    /// never leave the host they belong to.
    http_manual: reqwest::Client,
}

fn build_http_clients(proxy: &ProxyConfig, password: Option<&str>) -> NetResult<HttpClients> {
    let apply = |builder: reqwest::ClientBuilder| -> NetResult<reqwest::ClientBuilder> {
        match proxy.kind {
            ProxyKind::System => Ok(builder),
            ProxyKind::None => Ok(builder.no_proxy()),
            ProxyKind::Http | ProxyKind::Socks5 => {
                let endpoint = proxy.endpoint_url().ok_or_else(|| {
                    NetError::InvalidUrl("proxy host and port are required".to_string())
                })?;
                let mut built = reqwest::Proxy::all(&endpoint)
                    .map_err(|_| NetError::InvalidUrl(endpoint))?
                    .no_proxy(NoProxy::from_string(THIS_COMPUTER));
                let user = proxy.username.trim();
                if !user.is_empty() {
                    built = built.basic_auth(user, password.unwrap_or(""));
                }
                Ok(builder.proxy(built))
            }
        }
    };

    let base = || {
        reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(60))
            .pool_max_idle_per_host(12)
    };
    let follow = Policy::custom(|attempt| {
        if attempt.previous().last().is_some_and(|from| gives_up_encryption(from, attempt.url())) {
            return attempt.error("the next address is not encrypted");
        }
        Policy::limited(MAX_REDIRECTS).redirect(attempt)
    });
    let http = apply(base().redirect(follow))?.build().map_err(NetError::ClientInit)?;
    let http_manual =
        apply(base().redirect(Policy::none()))?.build().map_err(NetError::ClientInit)?;
    Ok(HttpClients { http, http_manual })
}

/// Nobody may read or change on the way what was asked for with encryption.
fn gives_up_encryption(from: &Url, to: &Url) -> bool {
    from.scheme() == "https" && to.scheme() != "https"
}

/// Shared async HTTP/2 client with retries, rate limiting, SQLite cache, and CAS blob caching.
#[derive(Clone)]
pub struct NetClient {
    clients: Arc<RwLock<HttpClients>>,
    rate_limiter: Arc<HostRateLimiter>,
    cas: Option<CasStore>,
    cache_db_path: Option<PathBuf>,
    cache_db: Arc<Mutex<Option<HttpCache>>>,
    use_hardlinks: bool,
    online: Arc<watch::Sender<bool>>,
    connection_check: String,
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
        let clients = build_http_clients(&ProxyConfig::default(), None)?;

        Ok(Self {
            clients: Arc::new(RwLock::new(clients)),
            rate_limiter: Arc::new(HostRateLimiter::new()),
            cas: cas_dir.map(CasStore::new),
            cache_db_path,
            cache_db: Arc::new(Mutex::new(None)),
            use_hardlinks,
            online: Arc::new(watch::Sender::new(true)),
            connection_check: CONNECTION_CHECK.to_string(),
        })
    }

    /// Build a lightweight client configured with `proxy`, useful for connectivity tests without
    /// altering the active launcher client.
    pub fn for_proxy_test(proxy: &ProxyConfig, password: Option<&str>) -> NetResult<Self> {
        let clients = build_http_clients(proxy, password)?;
        Ok(Self {
            clients: Arc::new(RwLock::new(clients)),
            rate_limiter: Arc::new(HostRateLimiter::new()),
            cas: None,
            cache_db_path: None,
            cache_db: Arc::new(Mutex::new(None)),
            use_hardlinks: false,
            online: Arc::new(watch::Sender::new(true)),
            connection_check: CONNECTION_CHECK.to_string(),
        })
    }

    /// The same client, but downloads leave no copy in the blob store.
    pub fn without_blobs(&self) -> Self {
        Self { cas: None, ..self.clone() }
    }

    /// Rebuild the underlying HTTP clients with updated proxy settings. Takes effect immediately
    /// for all subsequent requests without restarting the launcher.
    pub fn apply_proxy(&self, proxy: &ProxyConfig, password: Option<&str>) -> NetResult<()> {
        let updated = build_http_clients(proxy, password)?;
        *self.clients.write().unwrap_or_else(PoisonError::into_inner) = updated;
        Ok(())
    }

    /// Use another address to find out whether there is a connection.
    pub fn with_connection_check(mut self, address: impl Into<String>) -> Self {
        self.connection_check = address.into();
        self
    }

    /// Whether the internet could be reached the last time.
    pub fn is_online(&self) -> bool {
        *self.online.borrow()
    }

    fn set_online(&self, is_online: bool) {
        self.online.send_if_modified(|known| std::mem::replace(known, is_online) != is_online);
    }

    /// Find out whether the internet can be reached.
    pub async fn check_connection(&self) -> bool {
        let http = self.raw_client();
        let request = http.head(&self.connection_check).timeout(CONNECTION_TIMEOUT);
        let is_online = request.send().await.is_ok();
        self.set_online(is_online);
        is_online
    }

    /// Wait until the connection is no longer as it was, and return how it is now. Looks for a
    /// missing one again and again.
    pub async fn connection_changed(&self, was_online: bool) -> bool {
        let mut online = self.online.subscribe();
        loop {
            let is_online = *online.borrow_and_update();
            if is_online != was_online {
                return is_online;
            }
            if is_online {
                let _ = online.changed().await;
            } else if tokio::time::timeout(LOOK_AGAIN, online.changed()).await.is_err() {
                self.check_connection().await;
            }
        }
    }

    pub fn raw_client(&self) -> reqwest::Client {
        self.clients.read().unwrap_or_else(PoisonError::into_inner).http.clone()
    }

    fn manual_client(&self) -> reqwest::Client {
        self.clients.read().unwrap_or_else(PoisonError::into_inner).http_manual.clone()
    }

    /// Content-addressable blob store shared by all downloads.
    pub fn cas(&self) -> Option<&CasStore> {
        self.cas.as_ref()
    }

    pub async fn get_bytes(&self, url: &str) -> NetResult<Vec<u8>> {
        self.get_bytes_with(url, &Headers::new()).await
    }

    pub async fn get_bytes_with(&self, url: &str, headers: &Headers) -> NetResult<Vec<u8>> {
        let resp = self.send_with_retries(Method::GET, url, None, headers, None).await?;
        read_body(url, resp).await
    }

    /// Fetch at most `limit` bytes. Larger answers are rejected instead of being buffered.
    pub async fn get_bytes_limited(
        &self,
        url: &str,
        headers: &Headers,
        limit: usize,
    ) -> NetResult<Vec<u8>> {
        let resp = self.send_with_retries(Method::GET, url, None, headers, None).await?;
        read_limited(url, resp, limit).await
    }

    pub async fn get_json<T: DeserializeOwned>(&self, url: &str) -> NetResult<T> {
        let bytes = self.get_bytes(url).await?;
        parse_json(url, &bytes)
    }

    /// Send a JSON body and decode the JSON answer.
    pub async fn post_json<B: Serialize + ?Sized, T: DeserializeOwned>(
        &self,
        url: &str,
        headers: &Headers,
        body: &B,
    ) -> NetResult<T> {
        let encoded = serde_json::to_vec(body)
            .map_err(|source| NetError::Json { url: url.to_string(), source })?;
        let mut headers = headers.clone();
        headers.push(("content-type".into(), "application/json".into()));
        let resp = self.send_with_retries(Method::POST, url, None, &headers, Some(encoded)).await?;
        let bytes = read_body(url, resp).await?;
        parse_json(url, &bytes)
    }

    /// Send any request and return status and body without treating HTTP errors as failures.
    /// `limit` caps the size of the answer. Used by sandboxed plugins.
    pub async fn request_raw(
        &self,
        method: &str,
        url: &str,
        headers: &Headers,
        body: Option<Vec<u8>>,
        limit: usize,
        allow_redirect: &(dyn Fn(&Url) -> bool + Send + Sync),
    ) -> NetResult<(u16, Headers, Vec<u8>)> {
        let method = Method::from_bytes(method.as_bytes())
            .map_err(|_| NetError::InvalidUrl(format!("{method} {url}")))?;
        let resp = self
            .send_following_redirects(method, url, None, headers, body, Some(allow_redirect))
            .await
            .map_err(|err| err.into_net_error(url))?;
        let status = resp.status().as_u16();
        let resp_headers = resp
            .headers()
            .iter()
            .filter_map(|(name, value)| {
                Some((name.as_str().to_string(), value.to_str().ok()?.to_string()))
            })
            .collect();
        let bytes = read_limited(url, resp, limit).await?;
        Ok((status, resp_headers, bytes))
    }

    /// Fetch something that is needed to play. For `ttl_secs` it comes from the disk, and after
    /// that still whenever the server cannot be reached.
    pub async fn get_bytes_cached(
        &self,
        url: &str,
        ttl_secs: i64,
        expected_sha1: Option<&str>,
    ) -> NetResult<Vec<u8>> {
        self.fetch_cached(url, &Headers::new(), ttl_secs, expected_sha1, None).await
    }

    /// Fetch something of a store. Works like [`Self::get_bytes_cached`], but the answer is
    /// deleted if nobody asks for it for a while. Answers are cached per header set, so two
    /// accounts never see each other's data.
    pub async fn get_bytes_cached_with(
        &self,
        url: &str,
        headers: &Headers,
        ttl_secs: i64,
    ) -> NetResult<Vec<u8>> {
        self.fetch_cached(url, headers, ttl_secs, None, Some(KEEP_STORE_ANSWERS)).await
    }

    async fn fetch_cached(
        &self,
        url: &str,
        headers: &Headers,
        ttl_secs: i64,
        expected_sha1: Option<&str>,
        keep_secs: Option<i64>,
    ) -> NetResult<Vec<u8>> {
        let now = unix_now();
        let cache_key = cache_key(url, headers);
        let cached = self.read_cache(&cache_key).await?;

        if let Some(entry) = &cached
            && entry.expires_at > now
            && verify_optional_sha1(&entry.body, expected_sha1)
        {
            return Ok(entry.body.clone());
        }

        let etag = cached.as_ref().and_then(|c| c.etag.as_deref());
        // With a usable copy at hand, being offline must not cost several rounds of retries.
        let attempts = if cached.is_some() { 1 } else { MAX_ATTEMPTS };
        match self.send_with_attempts(attempts, Method::GET, url, etag, headers, None).await {
            Ok(resp) => {
                if resp.status() == StatusCode::NOT_MODIFIED
                    && let Some(mut entry) = cached
                    && verify_optional_sha1(&entry.body, expected_sha1)
                {
                    entry.fetched_at = now;
                    entry.expires_at = now + ttl_secs;
                    entry.delete_after = keep_secs.map(|keep| now + keep);
                    let body = entry.body.clone();
                    let _ = self.write_cache(entry).await;
                    return Ok(body);
                }

                let header = |name| {
                    resp.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string)
                };
                let new_etag = header(ETAG);
                let new_lm = header(LAST_MODIFIED);
                let body = read_body(url, resp).await?;

                if let Some(expected) = expected_sha1 {
                    let actual = hash_bytes(&body, HashAlgorithm::Sha1);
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
                        url: cache_key,
                        etag: new_etag,
                        last_modified: new_lm,
                        body: body.clone(),
                        fetched_at: now,
                        expires_at: now + ttl_secs,
                        delete_after: keep_secs.map(|keep| now + keep),
                    })
                    .await;
                Ok(body)
            }
            Err(err) => {
                // A definite "not there" or "not allowed" must not be papered over by old data.
                let definite =
                    matches!(err, NetError::HttpStatus { status: 401 | 403 | 404 | 410, .. });
                match cached {
                    Some(entry)
                        if !definite && verify_optional_sha1(&entry.body, expected_sha1) =>
                    {
                        if !is_from_disk() {
                            warn!(url, %err, "network request failed; serving stale metadata");
                        }
                        Ok(entry.body)
                    }
                    _ => Err(err),
                }
            }
        }
    }

    /// Like [`Self::get_bytes_cached`], for JSON.
    pub async fn get_json_cached<T: DeserializeOwned>(
        &self,
        url: &str,
        ttl_secs: i64,
        expected_sha1: Option<&str>,
    ) -> NetResult<T> {
        let body = self.get_bytes_cached(url, ttl_secs, expected_sha1).await?;
        parse_json(url, &body)
    }

    /// Like [`Self::get_bytes_cached_with`], for JSON.
    pub async fn get_json_cached_with<T: DeserializeOwned>(
        &self,
        url: &str,
        headers: &Headers,
        ttl_secs: i64,
    ) -> NetResult<T> {
        let body = self.get_bytes_cached_with(url, headers, ttl_secs).await?;
        parse_json(url, &body)
    }

    /// Run `action` on the shared cache database, opening it on first use.
    async fn with_db<T: Send + 'static>(
        &self,
        action: impl FnOnce(&HttpCache) -> xcvoxel_db::DbResult<T> + Send + 'static,
    ) -> NetResult<Option<T>> {
        let Some(db_path) = self.cache_db_path.clone() else {
            return Ok(None);
        };
        let shared = self.cache_db.clone();
        tokio::task::spawn_blocking(move || {
            let mut guard = shared.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if guard.is_none() {
                *guard = Some(HttpCache::open(&db_path)?);
            }
            match guard.as_ref() {
                Some(db) => action(db).map(Some).map_err(NetError::from),
                None => Ok(None),
            }
        })
        .await
        .unwrap_or(Ok(None))
    }

    async fn read_cache(&self, key: &str) -> NetResult<Option<HttpCacheEntry>> {
        let key = key.to_string();
        Ok(self.with_db(move |db| db.get(&key)).await?.flatten())
    }

    async fn write_cache(&self, entry: HttpCacheEntry) -> NetResult<()> {
        self.with_db(move |db| db.put(&entry)).await.map(|_| ())
    }

    /// Download a single file with checksum validation, CAS blob deduplication, and retries.
    pub async fn download_file(&self, req: &DownloadRequest) -> NetResult<u64> {
        self.download_reporting(req, &|_| {}).await
    }

    async fn download_reporting(
        &self,
        req: &DownloadRequest,
        on_bytes: OnBytes<'_>,
    ) -> NetResult<u64> {
        if self.reuse_existing(req).await? {
            return Ok(file_len(&req.dest).await);
        }

        let mut attempt = 1;
        loop {
            match self.download_once(req, on_bytes).await {
                Ok(written) => return Ok(written),
                // Interrupted transfers and damaged files are worth another try.
                Err(err @ (NetError::ChecksumMismatch { .. } | NetError::Http { .. }))
                    if attempt < MAX_ATTEMPTS =>
                {
                    let wait = backoff(attempt);
                    debug!(url = req.url, %err, attempt, ?wait, "retrying download");
                    tokio::time::sleep(wait).await;
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        }
    }

    /// True when `dest` is already correct or could be filled from the blob store.
    async fn reuse_existing(&self, req: &DownloadRequest) -> NetResult<bool> {
        let Some(expected) = req.expected_hash.clone() else {
            return Ok(match (req.expected_size, tokio::fs::metadata(&req.dest).await) {
                (Some(size), Ok(meta)) => meta.is_file() && meta.len() == size,
                _ => false,
            });
        };
        let dest = req.dest.clone();
        let cas = self.cas.clone();
        let hardlinks = self.use_hardlinks;
        blocking(&req.dest, move || {
            if verify_file(&dest, &expected)? {
                return Ok(true);
            }
            if let Some(cas) = cas
                && let Some(blob) = cas.get_verified(&expected)?
            {
                CasStore::materialize(&blob, &dest, hardlinks)?;
                return Ok(true);
            }
            Ok(false)
        })
        .await
    }

    async fn download_once(&self, req: &DownloadRequest, on_bytes: OnBytes<'_>) -> NetResult<u64> {
        let io_err = |path: &Path| {
            let path = path.to_path_buf();
            move |source| NetError::Io { path, source }
        };
        let resp = self.send_with_retries(Method::GET, &req.url, None, &req.headers, None).await?;
        let parent = req.dest.parent().unwrap_or_else(|| Path::new(".")).to_path_buf();
        tokio::fs::create_dir_all(&parent).await.map_err(io_err(&parent))?;

        let temp_path = NamedTempFile::new_in(&parent).map_err(io_err(&parent))?.into_temp_path();
        let mut out_file = tokio::fs::File::create(&temp_path).await.map_err(io_err(&req.dest))?;

        let mut hasher = req.expected_hash.as_ref().map(|h| StreamHasher::new(h.algorithm));
        let (mut downloaded, mut reported) = (0_u64, 0_u64);
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|source| http_error(&req.url, source))?;
            downloaded += chunk.len() as u64;
            if let Some(hasher) = &mut hasher {
                hasher.update(&chunk);
            }
            out_file.write_all(&chunk).await.map_err(io_err(&req.dest))?;
            if downloaded - reported >= REPORT_EVERY {
                reported = downloaded;
                on_bytes(downloaded);
            }
        }
        out_file.flush().await.map_err(io_err(&req.dest))?;
        drop(out_file);

        if let (Some(expected), Some(hasher)) = (&req.expected_hash, hasher) {
            let actual = hasher.finish();
            if !actual.eq_ignore_ascii_case(&expected.hex) {
                return Err(NetError::ChecksumMismatch {
                    path: req.dest.clone(),
                    expected: expected.hex.clone(),
                    actual,
                });
            }

            // A second copy of anything else would only take space.
            let cas = self.cas.clone();
            if let Some(cas) = cas.filter(|_| CasStore::is_shareable(&req.dest, &expected.hex)) {
                let staged = temp_path
                    .keep()
                    .map_err(|e| NetError::Io { path: req.dest.clone(), source: e.error })?;
                let expected = expected.clone();
                let dest = req.dest.clone();
                let hardlinks = self.use_hardlinks;
                blocking(&req.dest, move || {
                    let blob = cas.commit_file(&staged, &expected)?;
                    CasStore::materialize(&blob, &dest, hardlinks)
                })
                .await?;
                return Ok(downloaded);
            }
        }

        temp_path
            .persist(&req.dest)
            .map_err(|e| NetError::Io { path: req.dest.clone(), source: e.error })?;
        Ok(downloaded)
    }

    /// Download many files concurrently up to `max_concurrency`, emitting live progress.
    /// The first error stops all remaining downloads.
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

        // Without the size of every file, only the number of files says how much is left.
        let total_bytes: Option<u64> = requests.iter().map(|r| r.expected_size).sum();
        let completed_files = Arc::new(AtomicUsize::new(0));
        let downloaded_bytes = Arc::new(AtomicU64::new(0));
        let semaphore = Arc::new(Semaphore::new(max_concurrency.max(1)));
        let on_progress = Arc::new(on_progress);

        let mut tasks = JoinSet::new();
        for req in requests {
            let client = self.clone();
            let semaphore = semaphore.clone();
            let completed_files = completed_files.clone();
            let downloaded_bytes = downloaded_bytes.clone();
            let on_progress = on_progress.clone();

            tasks.spawn(async move {
                let Ok(_permit) = semaphore.acquire_owned().await else {
                    return Ok(());
                };
                let of_this_file = AtomicU64::new(0);
                let report = |arrived: u64| {
                    let before = of_this_file.swap(arrived, Ordering::Relaxed);
                    let downloaded = if arrived >= before {
                        let more = arrived - before;
                        downloaded_bytes.fetch_add(more, Ordering::Relaxed) + more
                    } else {
                        let less = before - arrived;
                        downloaded_bytes.fetch_sub(less, Ordering::Relaxed) - less
                    };
                    on_progress(DownloadProgress {
                        completed_files: completed_files.load(Ordering::Relaxed),
                        total_files,
                        downloaded_bytes: downloaded,
                        total_bytes: total_bytes.map_or(0, |total| total.max(downloaded)),
                        current_label: req.label.clone(),
                    });
                };
                let written = client.download_reporting(&req, &report).await?;
                completed_files.fetch_add(1, Ordering::Relaxed);
                report(written);
                Ok::<(), NetError>(())
            });
        }

        // Dropping the set on an early return aborts everything that is still running.
        while let Some(joined) = tasks.join_next().await {
            joined.unwrap_or_else(|join_err| {
                Err(NetError::Io {
                    path: PathBuf::from("batch"),
                    source: std::io::Error::other(join_err),
                })
            })?;
        }
        Ok(())
    }

    async fn send_with_retries(
        &self,
        method: Method,
        url: &str,
        etag: Option<&str>,
        headers: &Headers,
        body: Option<Vec<u8>>,
    ) -> NetResult<reqwest::Response> {
        self.send_with_attempts(MAX_ATTEMPTS, method, url, etag, headers, body).await
    }

    async fn send_with_attempts(
        &self,
        max_attempts: u32,
        method: Method,
        url: &str,
        etag: Option<&str>,
        headers: &Headers,
        body: Option<Vec<u8>>,
    ) -> NetResult<reqwest::Response> {
        if is_from_disk() {
            return Err(NetError::Offline);
        }
        let max_attempts = if self.is_online() { max_attempts } else { 1 };
        for attempt in 1..=max_attempts {
            let sent = self
                .send_following_redirects(method.clone(), url, etag, headers, body.clone(), None)
                .await;
            match sent {
                Ok(resp) => {
                    self.set_online(true);
                    let status = resp.status();
                    if status.is_success() || status == StatusCode::NOT_MODIFIED {
                        return Ok(resp);
                    }
                    let retryable =
                        status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error();
                    if retryable && attempt < max_attempts {
                        let wait = resp
                            .headers()
                            .get(RETRY_AFTER)
                            .and_then(|v| v.to_str().ok())
                            .and_then(|s| s.parse::<u64>().ok())
                            .map_or_else(|| backoff(attempt), |s| Duration::from_secs(s.min(60)));
                        debug!(url, status = status.as_u16(), attempt, ?wait, "retrying request");
                        tokio::time::sleep(wait).await;
                        continue;
                    }
                    return Err(NetError::HttpStatus {
                        url: url.to_string(),
                        status: if is_limit(&resp) { 429 } else { status.as_u16() },
                    });
                }
                Err(SendError::Request(source))
                    if attempt < max_attempts && (source.is_timeout() || source.is_connect()) =>
                {
                    let wait = backoff(attempt);
                    debug!(url, attempt, ?wait, %source, "retrying after transient network error");
                    tokio::time::sleep(wait).await;
                }
                Err(SendError::Request(source))
                    if (source.is_timeout() || source.is_connect())
                        && !self.check_connection().await =>
                {
                    return Err(NetError::Offline);
                }
                Err(err) => return Err(err.into_net_error(url)),
            }
        }

        unreachable!("retry loop always returns on final attempt")
    }

    async fn send_following_redirects(
        &self,
        method: Method,
        url: &str,
        etag: Option<&str>,
        headers: &Headers,
        body: Option<Vec<u8>>,
        allow_redirect: Option<&(dyn Fn(&Url) -> bool + Send + Sync)>,
    ) -> Result<reqwest::Response, SendError> {
        let mut current = Url::parse(url).map_err(|_| SendError::InvalidUrl)?;
        let origin = current.origin();
        // Only requests without credentials and rules may follow redirects on their own.
        let plain = headers.is_empty()
            && body.is_none()
            && method == Method::GET
            && allow_redirect.is_none();
        let client = if plain { self.raw_client() } else { self.manual_client() };

        for _ in 0..=MAX_REDIRECTS {
            self.rate_limiter.acquire(current.host_str().unwrap_or_default()).await;
            let mut req = client.request(method.clone(), current.clone());
            if let Some(tag) = etag {
                req = req.header(IF_NONE_MATCH, tag);
            }
            if current.origin() == origin {
                for (name, value) in headers {
                    req = match name.strip_prefix(SECRET_QUERY) {
                        Some(name) => req.query(&[(name, value)]),
                        None => req.header(name, value),
                    };
                }
            }
            if let Some(body) = &body {
                req = req.body(body.clone());
            }
            // The address may have a secret in it, which must not get into logs.
            let sent = req.send().await.map_err(reqwest::Error::without_url);
            let resp = sent.map_err(SendError::Request)?;
            if !resp.status().is_redirection() || resp.status() == StatusCode::NOT_MODIFIED {
                return Ok(resp);
            }
            let next = resp
                .headers()
                .get(LOCATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|target| current.join(target).ok())
                .filter(|next| matches!(next.scheme(), "http" | "https"))
                .ok_or(SendError::BadRedirect)?;
            if gives_up_encryption(&current, &next)
                || allow_redirect.is_some_and(|allowed| !allowed(&next))
            {
                return Err(SendError::BadRedirect);
            }
            current = next;
        }
        Err(SendError::BadRedirect)
    }
}

enum SendError {
    InvalidUrl,
    BadRedirect,
    Request(reqwest::Error),
}

impl SendError {
    fn into_net_error(self, url: &str) -> NetError {
        match self {
            Self::InvalidUrl => NetError::InvalidUrl(url.to_string()),
            Self::BadRedirect => NetError::BlockedRedirect(url.to_string()),
            Self::Request(source) if source.is_redirect() => {
                NetError::BlockedRedirect(url.to_string())
            }
            Self::Request(source) => http_error(url, source),
        }
    }
}

/// Errors of `reqwest` name the address themselves, with secrets that are not in `url`.
fn http_error(url: &str, source: reqwest::Error) -> NetError {
    NetError::Http { url: url.to_string(), source: source.without_url() }
}

/// GitHub says "forbidden" when somebody asked too often. Refused keys look different.
fn is_limit(resp: &reqwest::Response) -> bool {
    let left = resp.headers().get("x-ratelimit-remaining").map(|left| left.as_bytes());
    resp.status() == StatusCode::FORBIDDEN
        && (left == Some(b"0") || resp.headers().contains_key(RETRY_AFTER))
}

fn backoff(attempt: u32) -> Duration {
    Duration::from_millis(400 * u64::from(1_u32 << attempt.min(6)))
}

async fn blocking<T: Send + 'static>(
    path: &Path,
    action: impl FnOnce() -> NetResult<T> + Send + 'static,
) -> NetResult<T> {
    tokio::task::spawn_blocking(action).await.unwrap_or_else(|err| {
        Err(NetError::Io { path: path.to_path_buf(), source: std::io::Error::other(err) })
    })
}

async fn file_len(path: &Path) -> u64 {
    tokio::fs::metadata(path).await.map(|m| m.len()).unwrap_or(0)
}

async fn read_body(url: &str, resp: reqwest::Response) -> NetResult<Vec<u8>> {
    resp.bytes().await.map(|b| b.to_vec()).map_err(|source| http_error(url, source))
}

async fn read_limited(url: &str, resp: reqwest::Response, limit: usize) -> NetResult<Vec<u8>> {
    let too_large = || NetError::TooLarge { url: url.to_string(), limit };
    if resp.content_length().is_some_and(|len| len > limit as u64) {
        return Err(too_large());
    }
    let mut out = Vec::new();
    let mut stream = resp.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|source| http_error(url, source))?;
        if out.len() + chunk.len() > limit {
            return Err(too_large());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

fn parse_json<T: DeserializeOwned>(url: &str, bytes: &[u8]) -> NetResult<T> {
    serde_json::from_slice(bytes).map_err(|source| NetError::Json { url: url.to_string(), source })
}

fn cache_key(url: &str, headers: &Headers) -> String {
    if headers.is_empty() {
        return url.to_string();
    }
    let joined: String = headers.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    format!("{url}#{}", hash_bytes(joined.as_bytes(), HashAlgorithm::Sha256))
}

fn verify_optional_sha1(body: &[u8], expected_sha1: Option<&str>) -> bool {
    expected_sha1
        .is_none_or(|expected| hash_bytes(body, HashAlgorithm::Sha1).eq_ignore_ascii_case(expected))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirects_never_lose_encryption() {
        let url = |raw: &str| Url::parse(raw).expect("address");
        let [safe, plain] = ["https://a.example/x", "http://a.example/x"].map(url);
        assert!(gives_up_encryption(&safe, &plain));
        assert!(!gives_up_encryption(&plain, &safe));
        assert!(!gives_up_encryption(&plain, &plain));
        assert!(!gives_up_encryption(&safe, &safe));
    }
}
