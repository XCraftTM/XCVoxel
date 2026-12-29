//! The description of a release.

use semver::Version;
use serde::{Deserialize, Serialize};
use xcvoxel_core::UpdateChannel;

use crate::{UpdateError, UpdateResult};

pub const FORMAT_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub format_version: u32,
    pub version: Version,
    #[serde(default)]
    pub channel: UpdateChannel,
    /// Short Git commit ID for nightly builds, e.g. `24b0a78`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Unix timestamp (seconds) when the release was described.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_at: Option<i64>,
    /// What is new, as Markdown.
    #[serde(default)]
    pub notes: String,
    /// Web page of the release.
    pub page: String,
    pub files: Vec<ReleaseFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseFile {
    pub kind: PackageKind,
    /// Systems it runs on, like `windows-x86_64`.
    pub targets: Vec<String>,
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
}

/// Files the launcher can put in place by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PackageKind {
    /// Installer for Windows.
    Installer,
    /// ZIP with the programs.
    Portable,
    AppImage,
    /// ZIP with the `.app` folder for macOS.
    MacApp,
    /// Kinds of later versions.
    #[serde(other)]
    Unknown,
}

impl Release {
    pub fn parse(raw: &[u8]) -> UpdateResult<Self> {
        let bad = |what: String| UpdateError::BadRelease(what);
        let release: Self = serde_json::from_slice(raw).map_err(|err| bad(err.to_string()))?;
        if release.format_version != FORMAT_VERSION {
            return Err(bad(format!("unknown format {}", release.format_version)));
        }
        Ok(release)
    }

    /// The file of a kind for the computer this runs on.
    pub fn file(&self, kind: PackageKind) -> Option<&ReleaseFile> {
        let target = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
        self.files.iter().find(|file| file.kind == kind && file.targets.contains(&target))
    }
}
