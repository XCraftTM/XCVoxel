//! Fabric and the loaders that share its metadata API.

use serde::Deserialize;
use xcvoxel_core::LoaderKind;
use xcvoxel_net::NetClient;

use super::{LIST_TTL_SECS, LoaderVersion, PROFILE_TTL_SECS};
use crate::error::{MetaError, MetaResult};
use crate::profile::ComponentPatch;

/// Endpoint layout of one Fabric-style metadata server.
pub(super) struct FabricApi {
    loader: LoaderKind,
    /// Base URL including the API version.
    base: &'static str,
    /// Path segment listing loader builds.
    loader_path: &'static str,
}

pub(super) fn api(loader: LoaderKind) -> Option<FabricApi> {
    let (base, loader_path) = match loader {
        LoaderKind::Fabric => ("https://meta.fabricmc.net/v2", "loader"),
        LoaderKind::Quilt => ("https://meta.quiltmc.org/v3", "loader"),
        LoaderKind::LegacyFabric => ("https://meta.legacyfabric.net/v2", "loader"),
        LoaderKind::Babric => ("https://meta.babric.glass-launcher.net/v2", "loader"),
        LoaderKind::Ornithe => ("https://meta.ornithemc.net/v3", "fabric-loader"),
        _ => return None,
    };
    Some(FabricApi { loader, base, loader_path })
}

#[derive(Deserialize)]
struct GameVersion {
    version: String,
}

#[derive(Deserialize)]
struct LoaderEntry {
    loader: LoaderBuild,
}

#[derive(Deserialize)]
struct LoaderBuild {
    version: String,
    /// Quilt does not say; its pre-releases carry a suffix instead.
    stable: Option<bool>,
}

impl FabricApi {
    pub async fn game_versions(&self, net: &NetClient) -> MetaResult<Vec<String>> {
        let url = format!("{}/versions/game", self.base);
        let versions: Vec<GameVersion> = net.get_json_cached(&url, LIST_TTL_SECS, None).await?;
        Ok(versions.into_iter().map(|v| v.version).collect())
    }

    pub async fn loader_versions(
        &self,
        net: &NetClient,
        mc_version: &str,
    ) -> MetaResult<Vec<LoaderVersion>> {
        let url = format!("{}/versions/{}/{mc_version}", self.base, self.loader_path);
        let entries: Vec<LoaderEntry> =
            net.get_json_cached(&url, LIST_TTL_SECS, None).await.map_err(|err| match err {
                xcvoxel_net::NetError::HttpStatus { status: 400 | 404, .. } => {
                    MetaError::LoaderUnavailable {
                        loader: self.loader.display_name().to_string(),
                        mc_version: mc_version.to_string(),
                    }
                }
                other => other.into(),
            })?;
        Ok(sorted_builds(entries))
    }

    pub async fn profile(
        &self,
        net: &NetClient,
        mc_version: &str,
        version: &str,
    ) -> MetaResult<ComponentPatch> {
        let url = format!(
            "{}/versions/{}/{mc_version}/{version}/profile/json",
            self.base, self.loader_path
        );
        let mut patch: ComponentPatch = net.get_json_cached(&url, PROFILE_TTL_SECS, None).await?;
        patch.version = Some(version.to_string());
        patch.name = Some(self.loader.display_name().to_string());
        Ok(patch)
    }
}

/// Newest first. Quilt lists builds in upload order, which mixes betas between releases.
fn sorted_builds(entries: Vec<LoaderEntry>) -> Vec<LoaderVersion> {
    let mut builds: Vec<LoaderVersion> = entries
        .into_iter()
        .map(|entry| LoaderVersion {
            stable: entry.loader.stable.unwrap_or_else(|| !entry.loader.version.contains('-')),
            recommended: false,
            version: entry.loader.version,
        })
        .collect();
    builds.sort_by(|a, b| super::forge_like::compare_versions(&b.version, &a.version));
    // Fabric marks only the newest build as stable; older releases are just as finished.
    for build in &mut builds {
        build.stable |= !build.version.contains('-') && !build.version.contains("+build");
    }
    builds
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_are_sorted_and_betas_marked() {
        let entries: Vec<LoaderEntry> = serde_json::from_str(
            r#"[{"loader": {"version": "0.20.0-beta.9"}}, {"loader": {"version": "0.29.2"}},
                {"loader": {"version": "0.29.10"}}, {"loader": {"version": "0.30.0-beta.1"}}]"#,
        )
        .expect("entries");
        let builds = sorted_builds(entries);
        let names: Vec<&str> = builds.iter().map(|b| b.version.as_str()).collect();
        assert_eq!(names, ["0.30.0-beta.1", "0.29.10", "0.29.2", "0.20.0-beta.9"]);
        assert_eq!(builds.iter().map(|b| b.stable).collect::<Vec<_>>(), [false, true, true, false]);
    }
}
