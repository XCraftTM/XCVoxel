use std::path::PathBuf;

use thiserror::Error;

pub type MetaResult<T> = Result<T, MetaError>;

#[derive(Debug, Error)]
pub enum MetaError {
    #[error("network error: {0}")]
    Net(#[from] xcvoxel_net::NetError),

    #[error("Minecraft version '{0}' not found in Mojang manifest")]
    VersionNotFound(String),

    #[error("{loader} is not available for Minecraft {mc_version}")]
    LoaderUnavailable { loader: String, mc_version: String },

    #[error("metadata parse error: {0}")]
    Parse(String),

    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("{0}")]
    Core(#[from] xcvoxel_core::CoreError),

    #[error("installer step '{step}' failed ({status}):\n{output}")]
    Processor { step: String, status: String, output: String },
}
