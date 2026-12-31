//! Updates of the launcher itself.
//!
//! Every release describes its files in `update.json`. That description is signed as a whole, so
//! nobody can mix versions, addresses and checksums, not even with access to the server.

mod installation;
mod process;
mod release;

use std::path::PathBuf;

use semver::Version;
use thiserror::Error;
use url::{Host, Url};
use xcvoxel_core::{CoreError, UpdateChannel, utc_time};
use xcvoxel_net::{NetClient, NetError, verify_signature};

pub use installation::{Installation, Restart, StagedUpdate, app_image, clean_up};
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

const STABLE_GH_SUFFIX: &str = "/releases/latest/download/update.json";
const NIGHTLY_GH_SUFFIX: &str = "/releases/download/nightly/update.json";

/// Identity of the currently running launcher build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentBuild {
    pub version: Version,
    pub channel: UpdateChannel,
    pub commit: Option<String>,
    pub published_at: Option<i64>,
}

impl CurrentBuild {
    /// Build metadata baked in at compile time (used by official Stable and Nightly builds).
    pub fn built_in(fallback_version: &str) -> Self {
        let env_str = |value: Option<&'static str>| {
            value.map(str::trim).filter(|v| !v.is_empty()).map(str::to_string)
        };
        let version = env_str(option_env!("XCVOXEL_BUILD_VERSION"))
            .and_then(|v| v.parse::<Version>().ok())
            .or_else(|| fallback_version.parse::<Version>().ok())
            .unwrap_or_else(|| Version::new(0, 0, 0));
        let channel = match option_env!("XCVOXEL_BUILD_CHANNEL").map(str::trim) {
            Some(v) if v.eq_ignore_ascii_case("nightly") => UpdateChannel::Nightly,
            _ if version.pre.as_str().starts_with("nightly") => UpdateChannel::Nightly,
            _ => UpdateChannel::Stable,
        };
        let commit = env_str(option_env!("XCVOXEL_BUILD_COMMIT")).map(|c| short_commit(&c));
        let published_at =
            env_str(option_env!("XCVOXEL_BUILD_TIMESTAMP")).and_then(|v| v.parse::<i64>().ok());
        Self { version, channel, commit, published_at }
    }

    pub fn display_version(&self) -> String {
        self.version.to_string()
    }

    /// Whether `candidate` should be offered as an update when following `target_channel`.
    pub fn should_update_to(&self, candidate: &Release, target_channel: UpdateChannel) -> bool {
        if self.channel != target_channel {
            // Switching channels (Stable <-> Nightly) offers the target channel's release.
            return candidate.channel == target_channel;
        }
        match target_channel {
            UpdateChannel::Stable => candidate.version > self.version,
            UpdateChannel::Nightly => {
                if let (Some(ours), Some(theirs)) = (&self.commit, &candidate.commit) {
                    if ours.eq_ignore_ascii_case(theirs) {
                        return false;
                    }
                    if let (Some(ours_at), Some(theirs_at)) =
                        (self.published_at, candidate.published_at)
                    {
                        return theirs_at > ours_at || candidate.version > self.version;
                    }
                    return true;
                }
                candidate.version > self.version
            }
        }
    }
}

/// Format a SemVer-valid Nightly version string with UTC date and short commit ID, e.g.
/// `0.1.0-nightly.20261229+24b0a78`.
pub fn nightly_version(base: &str, unix_secs: i64, commit: &str) -> UpdateResult<Version> {
    let base = base.split(['-', '+']).next().unwrap_or(base).trim();
    let short = short_commit(commit);
    if short.is_empty() {
        return Err(UpdateError::BadRelease("commit ID is empty".into()));
    }
    let date = utc_time(unix_secs, "%Y%m%d");
    let raw = format!("{base}-nightly.{date}+{short}");
    raw.parse().map_err(|_| UpdateError::BadRelease(raw))
}

/// Normalized short lowercase commit ID (7 alphanumeric characters).
pub fn short_commit(commit: &str) -> String {
    commit
        .trim()
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(7)
        .collect::<String>()
        .to_lowercase()
}

/// Where releases are announced and whose signature they have to carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateSource {
    stable_url: String,
    nightly_url: Option<String>,
    public_key: String,
}

impl UpdateSource {
    /// Values are set while an official release or nightly is built. Other builds, for example
    /// those of a distribution, leave updates to whoever made them.
    pub fn built_in() -> Option<Self> {
        let set = |value: Option<&'static str>| value.map(str::trim).filter(|v| !v.is_empty());
        let url = set(option_env!("XCVOXEL_UPDATE_URL"))?;
        let public_key = set(option_env!("XCVOXEL_UPDATE_KEY"))?;
        let mut source = Self::new(url, public_key)?;
        if let Some(nightly) = set(option_env!("XCVOXEL_NIGHTLY_UPDATE_URL")) {
            source = source.with_nightly(nightly)?;
        }
        Some(source)
    }

    /// `None` unless the address is encrypted or on this computer.
    ///
    /// For standard GitHub Releases URLs (`.../releases/latest/download/update.json`), the
    /// Nightly channel URL (`.../releases/download/nightly/update.json`) is derived automatically.
    pub fn new(url: &str, public_key: &str) -> Option<Self> {
        if !is_allowed_url(url) {
            return None;
        }
        let nightly_url =
            url.strip_suffix(STABLE_GH_SUFFIX).map(|prefix| format!("{prefix}{NIGHTLY_GH_SUFFIX}"));
        Some(Self { stable_url: url.to_string(), nightly_url, public_key: public_key.to_string() })
    }

    /// Set or replace the Nightly manifest URL.
    pub fn with_nightly(mut self, url: &str) -> Option<Self> {
        if !is_allowed_url(url) {
            return None;
        }
        self.nightly_url = Some(url.to_string());
        Some(self)
    }

    pub fn url_for(&self, channel: UpdateChannel) -> Option<&str> {
        match channel {
            UpdateChannel::Stable => Some(&self.stable_url),
            UpdateChannel::Nightly => self.nightly_url.as_deref(),
        }
    }

    pub fn has_channel(&self, channel: UpdateChannel) -> bool {
        self.url_for(channel).is_some()
    }

    /// Check `channel` for an update relative to `current`.
    ///
    /// Returns `Ok(None)` when the channel has no published release yet (HTTP 404) or when
    /// `current` is already up to date.
    pub async fn check(
        &self,
        net: &NetClient,
        current: &CurrentBuild,
        channel: UpdateChannel,
    ) -> UpdateResult<Option<Release>> {
        let Some(url) = self.url_for(channel) else {
            return Ok(None);
        };
        let get =
            async |addr: &str| net.get_bytes_limited(addr, &Vec::new(), MAX_DESCRIPTION).await;
        let raw = match get(url).await {
            Ok(bytes) => bytes,
            Err(NetError::HttpStatus { status: 404, .. }) => return Ok(None),
            Err(err) => return Err(err.into()),
        };
        let signature = get(&format!("{url}.sig")).await?;
        verify_signature(&self.public_key, &String::from_utf8_lossy(&signature), &raw)?;
        let release = Release::parse(&raw)?;
        Ok(current.should_update_to(&release, channel).then_some(release))
    }

    /// The latest stable release, if it is newer than `current`.
    pub async fn newer_release(
        &self,
        net: &NetClient,
        current: &Version,
    ) -> UpdateResult<Option<Release>> {
        let build = CurrentBuild {
            version: current.clone(),
            channel: UpdateChannel::Stable,
            commit: None,
            published_at: None,
        };
        self.check(net, &build, UpdateChannel::Stable).await
    }
}

fn is_allowed_url(url: &str) -> bool {
    let Some(parsed) = Url::parse(url).ok() else {
        return false;
    };
    let Some(host) = parsed.host() else {
        return false;
    };
    let is_local = matches!(host, Host::Ipv4(ip) if ip.is_loopback());
    parsed.scheme() == "https" || (parsed.scheme() == "http" && is_local)
}
