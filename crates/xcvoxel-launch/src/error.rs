use std::path::{Path, PathBuf};
use thiserror::Error;

pub type LaunchResult<T> = Result<T, LaunchError>;

pub const NEEDS_ROSETTA: &str =
    "this version needs Rosetta, which `softwareupdate --install-rosetta` installs";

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

    #[error("invalid custom Java executable at {0}")]
    InvalidCustomJava(PathBuf),

    #[error("Java {found} was chosen, but this Minecraft needs Java {needed}")]
    UnfitJava { found: u32, needed: u32 },

    #[error("{loader} has no build for Minecraft {mc_version}")]
    NoLoaderBuild { loader: String, mc_version: String },

    #[error("the component file {file} cannot be used: {message}")]
    InvalidPatch { file: String, message: String },

    #[error("a file of this instance is missing: {0}")]
    MissingFile(PathBuf),

    #[error("the command before the start failed: {0}")]
    PreLaunchCommand(String),

    #[error("{NEEDS_ROSETTA}")]
    NeedsRosetta,

    #[error("the log service answered: {0}")]
    LogUpload(String),

    #[error("instance error: {0}")]
    Instance(#[from] Box<xcvoxel_instance::InstanceError>),

    #[error("failed to encode JSON: {0}")]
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

impl From<xcvoxel_instance::InstanceError> for LaunchError {
    fn from(err: xcvoxel_instance::InstanceError) -> Self {
        Self::Instance(Box::new(err))
    }
}

impl From<xcvoxel_auth::AuthError> for LaunchError {
    fn from(err: xcvoxel_auth::AuthError) -> Self {
        Self::Auth(Box::new(err))
    }
}

impl LaunchError {
    pub(crate) fn io(path: &Path) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.to_path_buf();
        move |source| Self::Io { path, source }
    }
}
