//! Updates of the launcher itself.
//!
//! Every release describes its files in `update.json`. That description is signed as a whole, so
//! nobody can mix versions, addresses and checksums, not even with access to the server.

mod installation;
mod release;

use std::path::PathBuf;

use semver::Version;
use thiserror::Error;
use url::{Host, Url};
use xcvoxel_core::CoreError;
use xcvoxel_net::{NetClient, NetError, verify_signature};

pub use installation::{Installation, Restart, clean_up};
pub use release::{FORMAT_VERSION, PackageKind, Release, ReleaseFile};

pub type UpdateResult<T> = Result<T, UpdateError>;

#[derive(Debug, Error)]
pub enum UpdateError {
    #[error("{0}")]
    Net(#[from] NetError),
    #[error("{0}")]
    Core(#[from] CoreError),
    #[error("could not replace {path}: {source}")]
    Replace { path: PathBuf, source: std::io::Error },
    #[error("the description of the release is not usable: {0}")]
    BadRelease(String),
    #[error("the release has no file for this computer")]
    NoFile,
}

/// A description is a few kilobytes, with long release notes maybe a hundred.
const MAX_DESCRIPTION: usize = 1024 * 1024;

/// Where releases are announced and whose signature they have to carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateSource {
    url: String,
    public_key: String,
}

impl UpdateSource {
    /// Both values are set while an official release is built. Other builds, for example those
    /// of a distribution, leave updates to whoever made them.
    pub fn built_in() -> Option<Self> {
        let set = |value: Option<&'static str>| value.map(str::trim).filter(|v| !v.is_empty());
        let url = set(option_env!("XCVOXEL_UPDATE_URL"))?;
        let public_key = set(option_env!("XCVOXEL_UPDATE_KEY"))?;
        Self::new(url, public_key)
    }

    /// `None` unless the address is encrypted or on this computer.
    pub fn new(url: &str, public_key: &str) -> Option<Self> {
        let parsed = Url::parse(url).ok()?;
        let is_local = matches!(parsed.host()?, Host::Ipv4(ip) if ip.is_loopback());
        let is_allowed = parsed.scheme() == "https" || (parsed.scheme() == "http" && is_local);
        is_allowed.then(|| Self { url: url.to_string(), public_key: public_key.to_string() })
    }

    /// The latest release, if it is newer than `current`.
    pub async fn newer_release(
        &self,
        net: &NetClient,
        current: &Version,
    ) -> UpdateResult<Option<Release>> {
        let get = async |url: &str| net.get_bytes_limited(url, &Vec::new(), MAX_DESCRIPTION).await;
        let raw = get(&self.url).await?;
        let signature = get(&format!("{}.sig", self.url)).await?;
        verify_signature(&self.public_key, &String::from_utf8_lossy(&signature), &raw)?;
        let release = Release::parse(&raw)?;
        Ok((release.version > *current).then_some(release))
    }
}
