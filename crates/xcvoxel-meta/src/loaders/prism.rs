//! Prism Launcher's metadata server: LWJGL builds, LiteLoader and Forge before Minecraft 1.6.

use serde::Deserialize;
use xcvoxel_net::NetClient;

use super::{LIST_TTL_SECS, PROFILE_TTL_SECS};
use crate::error::MetaResult;
use crate::maven::MavenCoord;
use crate::mojang::Library;
use crate::profile::ComponentPatch;
use crate::rules::RuleContext;

const PRISM_META: &str = "https://meta.prismlauncher.org/v1";

pub const MINECRAFT_UID: &str = "net.minecraft";
pub const LWJGL2_UID: &str = "org.lwjgl";
pub const LWJGL3_UID: &str = "org.lwjgl3";
pub(super) const LITELOADER_UID: &str = "com.mumfrey.liteloader";
pub(super) const FORGE_UID: &str = "net.minecraftforge";

/// A published build of a component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrismVersion {
    pub version: String,
    pub recommended: bool,
    /// Minecraft version this build is made for, if it depends on one.
    pub mc_version: Option<String>,
}

#[derive(Deserialize)]
struct PackageIndex {
    versions: Vec<PackageVersion>,
}

#[derive(Deserialize)]
struct PackageVersion {
    version: String,
    #[serde(default)]
    recommended: bool,
    #[serde(default)]
    requires: Vec<Requirement>,
}

#[derive(Deserialize)]
struct Requirement {
    uid: String,
    equals: Option<String>,
}

pub async fn prism_versions(net: &NetClient, uid: &str) -> MetaResult<Vec<PrismVersion>> {
    let url = format!("{PRISM_META}/{uid}/index.json");
    let index: PackageIndex = net.get_json_cached(&url, LIST_TTL_SECS, None).await?;
    Ok(index
        .versions
        .into_iter()
        .map(|version| PrismVersion {
            mc_version: version
                .requires
                .into_iter()
                .find(|req| req.uid == MINECRAFT_UID)
                .and_then(|req| req.equals),
            version: version.version,
            recommended: version.recommended,
        })
        .collect())
}

pub async fn fetch_component(
    net: &NetClient,
    uid: &str,
    version: &str,
) -> MetaResult<ComponentPatch> {
    let url = format!("{PRISM_META}/{uid}/{version}.json");
    Ok(net.get_json_cached(&url, PROFILE_TTL_SECS, None).await?)
}

/// LiteLoader's own download server no longer answers, but its author's Maven repository still
/// has the builds from Minecraft 1.8 on. The production files there end in `-release`.
pub(super) async fn fetch_liteloader(net: &NetClient, version: &str) -> MetaResult<ComponentPatch> {
    const REPOSITORY: &str = "https://repo.mumfrey.com/content/repositories";
    let mut patch = fetch_component(net, LITELOADER_UID, version).await?;
    let file = match version.strip_suffix("-SNAPSHOT") {
        Some(base) => {
            let folder = format!("{REPOSITORY}/snapshots/com/mumfrey/liteloader/{version}");
            let metadata = format!("{folder}/maven-metadata.xml");
            let xml = net.get_bytes_cached(&metadata, PROFILE_TTL_SECS, None).await.ok();
            xml.and_then(|xml| snapshot_build(&String::from_utf8_lossy(&xml)))
                .map(|build| format!("{folder}/liteloader-{base}-{build}-release.jar"))
        }
        None if matches!(version, "1.9.4" | "1.10.2") => Some(format!(
            "{REPOSITORY}/liteloader/com/mumfrey/liteloader/{version}/liteloader-{version}-release.jar"
        )),
        None => None,
    };
    if let Some(url) = file {
        let own =
            patch.libraries.iter_mut().find(|l| l.name.starts_with("com.mumfrey:liteloader:"));
        if let Some(library) = own {
            library.absolute_url = Some(url);
        }
    }
    Ok(patch)
}

/// `20171128.144431-4` from a snapshot's `maven-metadata.xml`.
fn snapshot_build(xml: &str) -> Option<String> {
    let text = |tag: &str| {
        let start = xml.find(&format!("<{tag}>"))? + tag.len() + 2;
        let value = xml[start..].split('<').next()?.trim();
        value.chars().all(|c| c.is_ascii_digit() || c == '.').then_some(value)
    };
    Some(format!("{}-{}", text("timestamp")?, text("buildNumber")?))
}

/// Which LWJGL component family a list of libraries uses.
pub fn lwjgl_uid(libraries: &[Library]) -> &'static str {
    if libraries.iter().any(|lib| lib.name.starts_with("org.lwjgl.lwjgl:")) {
        LWJGL2_UID
    } else {
        LWJGL3_UID
    }
}

/// The version of LWJGL in a list of libraries. Some list another one for macOS.
pub fn lwjgl_version(libraries: &[Library], system: &RuleContext) -> Option<String> {
    let allowed = libraries.iter().filter(|library| library.is_allowed(system));
    let mut names = allowed.filter_map(|library| MavenCoord::parse(&library.name));
    let is_lwjgl =
        |name: &MavenCoord| name.group.starts_with("org.lwjgl") && name.artifact == "lwjgl";
    names.find(is_lwjgl).map(|name| name.version)
}

#[cfg(test)]
mod tests {
    use super::snapshot_build;

    #[test]
    fn reads_the_newest_snapshot_build() {
        let xml = "<snapshot>\n<timestamp>20171128.144431</timestamp><buildNumber>4</buildNumber>";
        assert_eq!(snapshot_build(xml).as_deref(), Some("20171128.144431-4"));
        assert_eq!(snapshot_build("<timestamp>../x</timestamp><buildNumber>4<"), None);
        assert_eq!(snapshot_build(""), None);
    }
}
