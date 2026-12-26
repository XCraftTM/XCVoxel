//! Updates of the launcher itself.

use xcvoxel_net::DownloadProgress;
use xcvoxel_update::{Installation, Release, Restart, UpdateError, UpdateSource};

use crate::error::AppResult;
use crate::launcher::Launcher;

/// Version of this launcher.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// A release that is newer than this launcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewVersion {
    pub release: Release,
    /// Whether the launcher can install it. A package manager does that for copies it installed.
    pub can_install: bool,
}

impl Launcher {
    /// Whether this build knows where new versions appear. Only official releases do.
    pub fn knows_releases(&self) -> bool {
        UpdateSource::built_in().is_some()
    }

    pub async fn look_for_update(&self) -> AppResult<Option<NewVersion>> {
        let Some(source) = UpdateSource::built_in() else {
            return Ok(None);
        };
        let current = VERSION.parse().map_err(|_| UpdateError::BadRelease(VERSION.into()))?;
        let release = source.newer_release(self.net(), &current).await?;
        Ok(release.map(|release| NewVersion {
            can_install: Installation::detect().can_install(&release),
            release,
        }))
    }

    /// Download a new version and put it in place. It runs once the launcher was restarted.
    pub async fn install_update<P>(&self, release: &Release, on_progress: P) -> AppResult<Restart>
    where
        P: Fn(DownloadProgress) + Send + Sync + 'static,
    {
        let folder = self.paths().update_dir();
        Ok(Installation::detect().install(release, &folder, on_progress).await?)
    }

    /// Remove what the last update left behind.
    pub fn clean_up_updates(&self) {
        let _ = std::fs::remove_dir_all(self.paths().update_dir());
        xcvoxel_update::clean_up();
    }
}
