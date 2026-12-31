//! Updates of the launcher itself.

use std::time::Duration;

use xcvoxel_core::UpdateChannel;
use xcvoxel_net::DownloadProgress;
use xcvoxel_update::{
    CurrentBuild, Installation, Release, Restart, StagedUpdate, UpdateError, UpdateSource,
};

use crate::error::AppResult;
use crate::launcher::Launcher;

/// Package version from `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Identity of this compiled launcher binary (Stable or Nightly with commit ID).
pub fn current_build() -> CurrentBuild {
    CurrentBuild::built_in(VERSION)
}

/// Full display version of this binary (e.g. `0.1.0` or `0.1.0-nightly.20261229+24b0a78`).
pub fn display_version() -> String {
    current_build().display_version()
}

/// A release that is newer than this launcher (or on a different chosen channel).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewVersion {
    pub release: Release,
    /// Whether the launcher can install it. A package manager does that for copies it installed.
    pub can_install: bool,
}

impl Launcher {
    /// Whether this build knows where new versions appear. Only official builds do.
    pub fn knows_releases(&self) -> bool {
        UpdateSource::built_in().is_some()
    }

    /// Whether the given release channel is configured for this build.
    pub fn has_update_channel(&self, channel: UpdateChannel) -> bool {
        UpdateSource::built_in().is_some_and(|source| source.has_channel(channel))
    }

    pub async fn look_for_update(&self, channel: UpdateChannel) -> AppResult<Option<NewVersion>> {
        let Some(source) = UpdateSource::built_in() else {
            return Ok(None);
        };
        let current = current_build();
        let release = source.check(self.net(), &current, channel).await?;
        Ok(release.map(|release| NewVersion {
            can_install: Installation::detect().can_install(&release),
            release,
        }))
    }

    /// Download and verify a new version without touching the running installation yet.
    pub async fn download_update<P>(
        &self,
        release: &Release,
        on_progress: P,
    ) -> AppResult<StagedUpdate>
    where
        P: Fn(DownloadProgress) + Send + Sync + 'static,
    {
        let folder = self.paths().update_dir();
        Ok(Installation::detect().download(self.net(), release, &folder, on_progress).await?)
    }

    /// Put a verified staged update into place and return how to restart into it.
    pub async fn apply_update(&self, staged: StagedUpdate) -> AppResult<Restart> {
        let restart = tokio::task::spawn_blocking(move || staged.apply())
            .await
            .unwrap_or_else(|err| Err(UpdateError::BadRelease(err.to_string())))?;
        Ok(restart)
    }

    /// Remove what the last update left behind.
    ///
    /// On Windows, an NSIS installer may still be exiting for a moment right after it launches the
    /// updated executable, so retry briefly before giving up.
    pub fn clean_up_updates(&self) {
        let dir = self.paths().update_dir();
        for attempt in 0..5 {
            if !dir.exists() || std::fs::remove_dir_all(&dir).is_ok() {
                break;
            }
            if attempt < 4 {
                std::thread::sleep(Duration::from_millis(400));
            }
        }
        xcvoxel_update::clean_up();
    }
}
