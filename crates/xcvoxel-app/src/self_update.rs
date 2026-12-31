//! Updates of the launcher itself.

use std::time::Duration;

use xcvoxel_core::UpdateChannel;
use xcvoxel_net::DownloadProgress;
use xcvoxel_update::{CurrentBuild, Installation, Release, Restart, StagedUpdate, UpdateSource};

use crate::error::{AppError, AppResult, blocking};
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

    /// Put a verified staged update into place and return how to restart into it. This ends the
    /// command line and MCP, so it fails with [`AppError::Busy`] while they or games still need
    /// the files of an instance.
    pub async fn apply_update(&self, staged: StagedUpdate) -> AppResult<Restart> {
        let launcher = self.clone();
        blocking(move || {
            if launcher.is_any_busy()? {
                return Err(AppError::Busy);
            }
            Ok(staged.apply()?)
        })
        .await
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

#[cfg(test)]
mod tests {
    use serde_json::json;
    use xcvoxel_core::ZipBuilder;
    use xcvoxel_net::{HashAlgorithm, hash_file};

    use super::*;
    use crate::instances::tests::{fabric, launcher};

    #[tokio::test]
    async fn an_update_waits_for_work_of_other_programs() {
        let (tmp, launcher) = launcher();
        let inst = launcher.create_instance(fabric("Test")).expect("create");
        let program = format!("xcvoxel{}", std::env::consts::EXE_SUFFIX);
        let folder = tmp.path().join("program");
        std::fs::create_dir(&folder).expect("dir");
        // It is there already, so nothing is downloaded.
        let downloads = launcher.paths().update_dir();
        std::fs::create_dir_all(&downloads).expect("dirs");
        let package = downloads.join("new.zip");
        let mut zip = ZipBuilder::create(&package).expect("create");
        zip.add_bytes(&program, b"new").expect("add");
        zip.finish().expect("finish");
        let release = json!({
            "formatVersion": 1, "version": "9.0.0", "page": "",
            "files": [{
                "kind": "portable", "name": "new.zip", "url": "", "size": 1,
                "targets": [format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)],
                "sha256": hash_file(&package, HashAlgorithm::Sha256).expect("hash"),
            }],
        });
        let release = Release::parse(release.to_string().as_bytes()).expect("release");
        let installation = Installation::Portable(folder.clone());
        let staged = installation.download(launcher.net(), &release, &downloads, |_| {});
        let staged = staged.await.expect("staged");

        let work = launcher.hold(&inst.id).expect("free");
        let refused = launcher.apply_update(staged.clone()).await;
        assert!(matches!(refused, Err(AppError::Busy)), "{refused:?}");
        assert!(!folder.join(&program).exists());
        drop(work);
        launcher.apply_update(staged).await.expect("applied");
        assert!(folder.join(&program).exists());
    }
}
