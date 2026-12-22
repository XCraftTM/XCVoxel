use std::path::PathBuf;
use thiserror::Error;

pub type JavaResult<T> = Result<T, JavaError>;

#[derive(Debug, Error)]
pub enum JavaError {
    #[error("network error: {0}")]
    Net(#[from] xcvoxel_net::NetError),

    #[error("core path error: {0}")]
    Core(#[from] xcvoxel_core::CoreError),

    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("ZIP archive error: {0}")]
    Zip(#[from] zip::result::ZipError),

    #[error("no Java {major} runtime available for platform {platform}")]
    RuntimeUnavailable { major: u32, platform: String },

    #[error("installed runtime at {0} is missing its java executable")]
    MissingExecutable(PathBuf),
}
