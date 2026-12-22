use thiserror::Error;

pub type MetaResult<T> = Result<T, MetaError>;

#[derive(Debug, Error)]
pub enum MetaError {
    #[error("network error: {0}")]
    Net(#[from] xcvoxel_net::NetError),

    #[error("Minecraft version '{0}' not found in Mojang manifest")]
    VersionNotFound(String),

    #[error("metadata parse error: {0}")]
    Parse(String),
}
