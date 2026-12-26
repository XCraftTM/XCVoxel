use std::path::PathBuf;
use thiserror::Error;

pub type NetResult<T> = Result<T, NetError>;

/// How every error ends that comes from a missing connection.
pub const OFFLINE: &str = "there is no connection to the internet";

#[derive(Debug, Error)]
pub enum NetError {
    #[error("{OFFLINE}")]
    Offline,

    #[error("HTTP request failed for {url}: {source}")]
    Http {
        url: String,
        #[source]
        source: reqwest::Error,
    },

    #[error("HTTP {status} returned from {url}")]
    HttpStatus { url: String, status: u16 },

    #[error("failed to decode JSON from {url}: {source}")]
    Json {
        url: String,
        #[source]
        source: serde_json::Error,
    },

    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("checksum mismatch for {path}: expected {expected}, got {actual}")]
    ChecksumMismatch { path: PathBuf, expected: String, actual: String },

    #[error("the signature is not valid")]
    BadSignature,

    #[error("invalid URL '{0}'")]
    InvalidUrl(String),

    #[error("refused to follow a redirect from {0}")]
    BlockedRedirect(String),

    #[error("answer from {url} is larger than {limit} bytes")]
    TooLarge { url: String, limit: usize },

    #[error("cache error: {0}")]
    Cache(#[from] xcvoxel_db::DbError),

    #[error("HTTP client initialization failed: {0}")]
    ClientInit(#[source] reqwest::Error),
}
