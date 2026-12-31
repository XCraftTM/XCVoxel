use thiserror::Error;

pub type StoreResult<T> = Result<T, StoreError>;

/// How the error says that a store wants no more questions for a while.
pub const TOO_MANY_REQUESTS: &str = "the store got too many requests, try again later";

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("network error: {0}")]
    Net(#[from] xcvoxel_net::NetError),

    #[error("instance error: {0}")]
    Instance(#[from] xcvoxel_instance::InstanceError),

    #[error("{0}")]
    Core(#[from] xcvoxel_core::CoreError),

    #[error("the store does not support this: {0}")]
    Unsupported(&'static str),

    #[error("this store needs a key or sign-in")]
    AuthRequired,

    #[error("the store refused the key or sign-in")]
    AuthRejected,

    #[error("{TOO_MANY_REQUESTS}")]
    TooManyRequests,

    #[error("not found: {0}")]
    NotFound(String),

    #[error("the store took too long to answer")]
    Timeout,

    #[error("the store sent an unusable answer: {0}")]
    InvalidAnswer(String),

    #[error("the store's address is not allowed: {0}")]
    ForbiddenUrl(String),

    #[error("the signature of the store does not match")]
    BadSignature,

    #[error("the author only allows downloads in the browser: {0}")]
    BrowserOnly(String),

    #[error("{0}")]
    Other(String),
}

impl StoreError {
    /// Turn status codes of a store's API into errors with a meaning.
    pub fn from_net(err: xcvoxel_net::NetError) -> Self {
        match err {
            xcvoxel_net::NetError::HttpStatus { status: 401 | 403, .. } => Self::AuthRejected,
            xcvoxel_net::NetError::HttpStatus { status: 429, .. } => Self::TooManyRequests,
            xcvoxel_net::NetError::HttpStatus { status: 404 | 410, url } => Self::NotFound(url),
            other => Self::Net(other),
        }
    }
}
