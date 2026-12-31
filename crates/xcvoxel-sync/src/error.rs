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

    #[error("a passphrase was given, but this sync vault is not encrypted")]
    NotEncrypted,

    #[error("the sync vault says that it is not encrypted, but it was when it was connected")]
    EncryptionGone,

    #[error("the sync vault is not there")]
    VaultMissing,

    #[error("there is another sync vault than the one that was connected")]
    OtherVault,

    #[error("unsupported sync vault format version {0}")]
    UnsupportedVersion(u32),

    #[error("cryptographic operation failed: {0}")]
    Crypto(String),

    #[error("invalid sync path: {0}")]
    InvalidPath(String),

    /// Files are in use or changed a moment ago. The next sync looks at them again.
    #[error("not possible right now: {0}")]
    NotNow(String),

    /// The other device did not finish its upload, or the cloud drive its download.
    #[error("content {0} has not arrived yet")]
    BlobMissing(String),

    #[error("content {0} is damaged")]
    BlobBroken(String),

    /// What the launcher says about its own files.
    #[error("{0}")]
    Local(String),
}

impl SyncError {
    /// Whether nothing else will work either.
    pub(crate) fn stops_everything(&self) -> bool {
        matches!(self, Self::Http(_) | Self::Unauthorized | Self::VaultMissing)
    }

    pub(crate) fn io(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.into();
        move |source| Self::Io { path, source }
    }
}
