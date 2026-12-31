use std::path::{Path, PathBuf};

use thiserror::Error;

/// How the error says that a world cannot be copied because of links.
pub const HAS_LINKS: &str = "a part of this world is only linked and would be missing in a copy";

pub type InstanceResult<T> = Result<T, InstanceError>;

#[derive(Debug, Error)]
pub enum InstanceError {
    #[error("{0}")]
    Core(#[from] xcvoxel_core::CoreError),

    #[error("network error: {0}")]
    Net(#[from] xcvoxel_net::NetError),

    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("cannot read game data in {path}: {message}")]
    Nbt { path: PathBuf, message: String },

    #[error("cannot process image {path}: {message}")]
    Image { path: PathBuf, message: String },

    #[error("'{0}' already exists")]
    AlreadyExists(String),

    #[error("{0}: {HAS_LINKS}")]
    HasLinks(PathBuf),

    #[error("server did not answer: {0}")]
    Ping(String),
}

impl InstanceError {
    pub(crate) fn io(path: &Path) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.to_path_buf();
        move |source| Self::Io { path, source }
    }
}
