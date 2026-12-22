use std::path::PathBuf;
use thiserror::Error;

pub type LaunchResult<T> = Result<T, LaunchError>;

#[derive(Debug, Error)]
pub enum LaunchError {
    #[error("core error: {0}")]
    Core(#[from] Box<xcvoxel_core::CoreError>),

    #[error("network error: {0}")]
    Net(#[from] Box<xcvoxel_net::NetError>),

    #[error("metadata error: {0}")]
    Meta(#[from] Box<xcvoxel_meta::MetaError>),

    #[error("Java runtime error: {0}")]
    Java(#[from] Box<xcvoxel_java::JavaError>),

    #[error("authentication error: {0}")]
    Auth(#[from] Box<xcvoxel_auth::AuthError>),

    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("native archive extraction error: {0}")]
    Zip(#[from] zip::result::ZipError),

    #[error("invalid custom Java executable at {0}")]
    InvalidCustomJava(PathBuf),

    #[error(
        "loader '{0}' installation is not yet implemented in Phase 1 (Vanilla is ready; loaders arrive in Phase 2)"
    )]
    UnsupportedLoader(String),

    #[error("failed to serialize asset index: {0}")]
    Json(#[from] serde_json::Error),
}

impl From<xcvoxel_core::CoreError> for LaunchError {
    fn from(err: xcvoxel_core::CoreError) -> Self {
        Self::Core(Box::new(err))
    }
}

impl From<xcvoxel_net::NetError> for LaunchError {
    fn from(err: xcvoxel_net::NetError) -> Self {
        Self::Net(Box::new(err))
    }
}

impl From<xcvoxel_meta::MetaError> for LaunchError {
    fn from(err: xcvoxel_meta::MetaError) -> Self {
        Self::Meta(Box::new(err))
    }
}

impl From<xcvoxel_java::JavaError> for LaunchError {
    fn from(err: xcvoxel_java::JavaError) -> Self {
        Self::Java(Box::new(err))
    }
}

impl From<xcvoxel_auth::AuthError> for LaunchError {
    fn from(err: xcvoxel_auth::AuthError) -> Self {
        Self::Auth(Box::new(err))
    }
}
