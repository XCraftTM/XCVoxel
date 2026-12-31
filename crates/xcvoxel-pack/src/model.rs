use std::collections::HashSet;
use std::path::PathBuf;

use thiserror::Error;
use xcvoxel_instance::{InstanceSettings, LinkedPack};
use xcvoxel_store::{PackPlan, StoreError};

pub type PackResult<T> = Result<T, PackError>;

#[derive(Debug, Error)]
pub enum PackError {
    #[error("{0}")]
    Core(#[from] xcvoxel_core::CoreError),

    #[error("{0}")]
    Instance(#[from] xcvoxel_instance::InstanceError),

    #[error("{0}")]
    Store(#[from] StoreError),

    #[error("network error: {0}")]
    Net(#[from] xcvoxel_net::NetError),

    #[error("I/O error at {path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },

    #[error("this file is not a modpack XCVoxel knows")]
    UnknownFormat,

    #[error("the pack is damaged: {0}")]
    Invalid(String),

    /// The pack itself may only be downloaded in the browser.
    #[error("the pack has to be downloaded in the browser: {page_url}")]
    ManualDownload { page_url: String },

    /// The pack needs content of a store that is not set up.
    #[error("the pack needs the store '{0}'")]
    MissingStore(String),

    #[error("the installation was cancelled")]
    Cancelled,
}

impl PackError {
    pub(crate) fn io(path: impl Into<PathBuf>) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.into();
        move |source| Self::Io { path, source }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackFormat {
    Modrinth,
    CurseForge,
    /// Prism Launcher, MultiMC and their relatives.
    Prism,
    Packwiz,
    /// XCVoxel's own format, which remembers every store.
    XcvPack,
}

/// Something the user should know before installing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// The pack wanted to run commands around the game. They were left out.
    CommandsRemoved,
    /// Files whose store does not know them any more.
    MissingFiles(Vec<String>),
}

/// Files that come along with the pack instead of being downloaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Overrides {
    /// ZIP archive or folder.
    pub source: PathBuf,
    /// Only files below this path, with a slash at the end. Empty for everything.
    pub prefix: String,
    /// Folder below the target the files go to, with a slash at the end. Empty for the target.
    pub target: String,
    /// Paths relative to `prefix` that are not wanted.
    pub skip: HashSet<String>,
    /// Copy into the instance's folder instead of the game folder.
    pub into_instance: bool,
}

impl Overrides {
    pub(crate) fn new(source: impl Into<PathBuf>, prefix: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            prefix: prefix.into(),
            target: String::new(),
            skip: HashSet::new(),
            into_instance: false,
        }
    }

    /// A folder like `patches`, which keeps its name inside the instance's folder.
    pub(crate) fn instance_folder(source: impl Into<PathBuf>, root: &str, folder: &str) -> Self {
        Self {
            target: format!("{folder}/"),
            into_instance: true,
            ..Self::new(source, format!("{root}{folder}/"))
        }
    }
}

/// A pack that was read and only has to be installed.
#[derive(Debug, Default)]
pub struct PreparedPack {
    pub plan: PackPlan,
    pub summary: String,
    pub overrides: Vec<Overrides>,
    pub settings: InstanceSettings,
    /// PNG, JPEG or WebP.
    pub icon: Option<Vec<u8>>,
    pub link: Option<LinkedPack>,
    pub notices: Vec<Notice>,
    /// It contains a whole instance, with files its user added. Nobody knows which are the pack's.
    pub is_instance: bool,
    /// Keeps a downloaded archive alive until the pack is installed.
    pub(crate) temp: Option<tempfile::TempDir>,
}

impl PreparedPack {
    /// Paths of the optional files the pack itself leaves off.
    pub fn declined_by_default(&self) -> HashSet<String> {
        let off = self.plan.files.iter().filter(|file| file.optional && !file.enabled);
        off.map(|file| file.path.clone()).collect()
    }
}
