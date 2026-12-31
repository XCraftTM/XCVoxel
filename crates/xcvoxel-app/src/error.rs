use std::path::PathBuf;
use std::sync::Arc;

use thiserror::Error;

pub type AppResult<T> = Result<T, AppError>;

/// How the error says that files could not be deleted because of another program.
pub const IN_USE: &str = "another program still uses some of these files";
/// How the error says that an instance cannot be changed because of its game.
pub const RUNNING: &str = "the instance is running";
/// How the error says that something else changes the instance already.
pub const BUSY: &str = "something else is changing this instance";
/// How the error says that mods have to stay as they are.
pub const SEARCHING: &str = "end the search for the mod behind a problem first";

#[derive(Debug, Error)]
pub enum AppError {
    #[error("{0}")]
    Core(#[from] xcvoxel_core::CoreError),
    #[error("{0}")]
    Db(#[from] xcvoxel_db::DbError),
    #[error("{0}")]
    Instance(#[from] xcvoxel_instance::InstanceError),
    #[error("{0}")]
    Net(#[from] xcvoxel_net::NetError),
    #[error("{0}")]
    Meta(#[from] xcvoxel_meta::MetaError),
    #[error("{0}")]
    Java(#[from] xcvoxel_java::JavaError),
    #[error("{0}")]
    Auth(#[from] xcvoxel_auth::AuthError),
    #[error("{0}")]
    Launch(#[from] xcvoxel_launch::LaunchError),
    #[error("{0}")]
    Store(#[from] xcvoxel_store::StoreError),
    #[error("{0}")]
    Pack(#[from] xcvoxel_pack::PackError),
    #[error("{0}")]
    Plugin(#[from] xcvoxel_plugin::PluginError),
    #[error("{0}")]
    Sync(#[from] xcvoxel_sync::SyncError),
    #[error("{0}")]
    Update(#[from] xcvoxel_update::UpdateError),
    #[error("{0}")]
    Json(#[from] serde_json::Error),
    #[error("could not access {path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
    #[error("there is no instance '{0}'")]
    NoInstance(String),
    #[error("there is no version of {project} for {target}")]
    NoVersion { project: String, target: String },
    #[error("OptiFine {found} is not made for Minecraft {needed}")]
    WrongOptiFine { found: String, needed: String },
    #[error("{IN_USE}")]
    InUse,
    #[error("the recycle bin cannot take these files")]
    NoRecycleBin,
    #[error("{RUNNING}")]
    AlreadyRunning,
    #[error("{BUSY}")]
    Busy,
    #[error("{SEARCHING}")]
    Searching,
    #[error("cancelled")]
    Cancelled,
    #[error("Minecraft's pictures could not be loaded")]
    NoGameFile,
    #[error("this is not a Minecraft skin")]
    NotASkin,
    #[error("{0}")]
    Other(String),
}

impl AppError {
    pub(crate) fn io(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.into();
        move |source| Self::Io { path, source }
    }
}

/// Run blocking work on a worker thread.
pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|err| Err(AppError::Other(err.to_string())))
}

/// Like [`blocking`], but `work` can ask whether somebody still waits for its result.
pub(crate) async fn blocking_while_wanted<T: Send + 'static>(
    work: impl FnOnce(&dyn Fn() -> bool) -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    // Goes away together with this future when it is cancelled.
    let caller = Arc::new(());
    let waiting = Arc::downgrade(&caller);
    let result = blocking(move || work(&|| waiting.strong_count() > 0)).await;
    drop(caller);
    result
}
