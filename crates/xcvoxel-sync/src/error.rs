//! Error types for cross-device synchronization.

use std::path::PathBuf;

use thiserror::Error;

pub type SyncResult<T> = Result<T, SyncError>;

#[derive(Debug, Error)]
pub enum SyncError {
    #[error("{0}")]
    Core(#[from] xcvoxel_core::CoreError),

    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("network request failed: {0}")]
    Http(#[from] reqwest::Error),

    #[error("invalid JSON data: {0}")]
    Json(#[from] serde_json::Error),

    #[error("invalid URL: {0}")]
    InvalidUrl(String),

    #[error("sync backend error: {0}")]
    Backend(String),

    #[error("authentication failed — check username and password")]
    Unauthorized,

    #[error("wrong encryption passphrase")]
    WrongPassphrase,

    #[error("this sync vault is encrypted and requires a passphrase")]
    EncryptionRequired,

    #[error("unsupported sync vault format version {0}")]
    UnsupportedVersion(u32),

    #[error("cryptographic operation failed: {0}")]
    Crypto(String),

    #[error("invalid sync path: {0}")]
    InvalidPath(String),
}

impl SyncError {
    pub(crate) fn io(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.into();
        move |source| Self::Io { path, source }
    }
}
