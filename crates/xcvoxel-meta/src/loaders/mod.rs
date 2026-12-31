//! Version lists and launch profiles of every supported mod loader.

mod fabric_like;
mod forge_like;
mod prism;

use std::path::Path;

use xcvoxel_core::LoaderKind;
use xcvoxel_net::NetClient;

pub use prism::{
    LWJGL2_UID, LWJGL3_UID, MINECRAFT_UID, PrismVersion, fetch_component, lwjgl_uid, lwjgl_version,
    prism_versions,
};

use crate::error::MetaResult;
use crate::installer::LoaderInstaller;
use crate::profile::ComponentPatch;

/// Lists change a few times per day at most.
const LIST_TTL_SECS: i64 = 30 * 60;
/// Published loader builds never change.
const PROFILE_TTL_SECS: i64 = 30 * 24 * 60 * 60;

/// One selectable loader build for a Minecraft version, newest first in lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoaderVersion {
    pub version: String,
    pub stable: bool,
    /// The build the loader's own site recommends, if it names one.
    pub recommended: bool,
}

/// The loader's launch profile, plus its installer when files have to be built locally.
#[derive(Debug, Clone)]
pub struct LoaderBundle {
    pub patch: ComponentPatch,
    pub installer: Option<LoaderInstaller>,
}

impl From<ComponentPatch> for LoaderBundle {
    fn from(patch: ComponentPatch) -> Self {
        Self { patch, installer: None }
    }
}

/// Minecraft versions a loader supports. `None` means every version (Vanilla).
pub async fn supported_versions(
    net: &NetClient,
    loader: LoaderKind,
) -> MetaResult<Option<Vec<String>>> {
    if let Some(api) = fabric_like::api(loader) {
        return api.game_versions(net).await.map(Some);
    }
    match loader {
        LoaderKind::Forge => forge_like::forge_game_versions(net).await.map(Some),
        LoaderKind::NeoForge => forge_like::neoforge_game_versions(net).await.map(Some),
        LoaderKind::Cleanroom => Ok(Some(vec![forge_like::CLEANROOM_MC_VERSION.to_string()])),
        LoaderKind::LiteLoader => {
            let versions = prism_versions(net, prism::LITELOADER_UID).await?;
            let mut games: Vec<String> =
                versions.into_iter().filter_map(|version| version.mc_version).collect();
            games.dedup();
            Ok(Some(games))
        }
        _ => Ok(None),
    }
}

/// Builds of `loader` for `mc_version`, newest first.
pub async fn loader_versions(
    net: &NetClient,
    loader: LoaderKind,
    mc_version: &str,
) -> MetaResult<Vec<LoaderVersion>> {
    if let Some(api) = fabric_like::api(loader) {
        return api.loader_versions(net, mc_version).await;
    }
    match loader {
        LoaderKind::Forge => forge_like::forge_versions(net, mc_version).await,
        LoaderKind::NeoForge => forge_like::neoforge_versions(net, mc_version).await,
        LoaderKind::Cleanroom => forge_like::cleanroom_versions(net, mc_version).await,
        LoaderKind::LiteLoader => Ok(prism_versions(net, prism::LITELOADER_UID)
            .await?
            .into_iter()
            .filter(|version| version.mc_version.as_deref() == Some(mc_version))
            .map(|version| LoaderVersion {
                stable: !version.version.ends_with("-SNAPSHOT"),
                recommended: version.recommended,
                version: version.version,
            })
            .collect()),
        _ => Ok(Vec::new()),
    }
}

/// The version to use when the user did not pick one: recommended, then stable, then newest.
pub fn preferred_version(versions: &[LoaderVersion]) -> Option<&LoaderVersion> {
    versions
        .iter()
        .find(|v| v.recommended)
        .or_else(|| versions.iter().find(|v| v.stable))
        .or_else(|| versions.first())
}

/// Load the launch profile of a loader build. `cache_dir` keeps installers and their profiles,
/// so a prepared instance also starts offline. `repair` does not trust what is there.
pub async fn fetch_loader(
    net: &NetClient,
    loader: LoaderKind,
    mc_version: &str,
    version: &str,
    cache_dir: &Path,
    repair: bool,
) -> MetaResult<Option<LoaderBundle>> {
    if let Some(api) = fabric_like::api(loader) {
        return api.profile(net, mc_version, version).await.map(|patch| Some(patch.into()));
    }
    match loader {
        LoaderKind::Forge if forge_like::forge_needs_component(mc_version) => {
            fetch_component(net, prism::FORGE_UID, version).await.map(|patch| Some(patch.into()))
        }
        LoaderKind::Forge | LoaderKind::NeoForge | LoaderKind::Cleanroom => {
            let url = forge_like::installer_url(net, loader, mc_version, version).await?;
            LoaderInstaller::fetch(net, &url, cache_dir, repair).await.map(Some)
        }
        LoaderKind::LiteLoader => {
            prism::fetch_liteloader(net, version).await.map(|patch| Some(patch.into()))
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(name: &str, stable: bool, recommended: bool) -> LoaderVersion {
        LoaderVersion { version: name.into(), stable, recommended }
    }

    #[test]
    fn prefers_recommended_then_stable_then_newest() {
        let list =
            [version("3", false, false), version("2", true, false), version("1", true, true)];
        assert_eq!(preferred_version(&list).expect("some").version, "1");
        assert_eq!(preferred_version(&list[..2]).expect("some").version, "2");
        assert_eq!(preferred_version(&list[..1]).expect("some").version, "3");
        assert!(preferred_version(&[]).is_none());
    }
}
