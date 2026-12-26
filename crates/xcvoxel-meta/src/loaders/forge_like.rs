//! Forge, NeoForge and Cleanroom: version lists from their Maven servers.

use std::cmp::Ordering;
use std::collections::HashMap;

use serde::Deserialize;
use xcvoxel_core::{LoaderKind, McVersion};
use xcvoxel_net::NetClient;

use super::{LIST_TTL_SECS, LoaderVersion};
use crate::error::{MetaError, MetaResult};

pub(super) const CLEANROOM_MC_VERSION: &str = "1.12.2";

const FORGE_FILES: &str = "https://files.minecraftforge.net/net/minecraftforge/forge";
const FORGE_MAVEN: &str = "https://maven.minecraftforge.net/net/minecraftforge/forge";
const NEOFORGE_API: &str = "https://maven.neoforged.net/api/maven/versions/releases/net/neoforged";
const NEOFORGE_MAVEN: &str = "https://maven.neoforged.net/releases/net/neoforged";
const CLEANROOM_MAVEN: &str = "https://repo.cleanroommc.com/releases/com/cleanroommc/cleanroom";

/// NeoForge for 1.20.1 was still published under Forge's artifact name.
const NEOFORGE_FORK_MC: &str = "1.20.1";

type ForgeIndex = HashMap<String, Vec<String>>;

async fn forge_index(net: &NetClient) -> MetaResult<ForgeIndex> {
    let url = format!("{FORGE_FILES}/maven-metadata.json");
    Ok(net.get_json_cached(&url, LIST_TTL_SECS, None).await?)
}

pub(super) async fn forge_game_versions(net: &NetClient) -> MetaResult<Vec<String>> {
    let mut versions: Vec<String> = forge_index(net)
        .await?
        .into_keys()
        // The site writes pre-releases as `1.7.10_pre4`.
        .map(|v| v.replace("_pre", "-pre"))
        .collect();
    sort_mc_versions(&mut versions);
    Ok(versions)
}

pub(super) async fn forge_versions(
    net: &NetClient,
    mc_version: &str,
) -> MetaResult<Vec<LoaderVersion>> {
    #[derive(Deserialize)]
    struct Promotions {
        promos: HashMap<String, String>,
    }

    let key = mc_version.replace("-pre", "_pre");
    let mut index = forge_index(net).await?;
    let builds = index.remove(&key).unwrap_or_default();
    // Promotions only add a badge, so the list also works without them.
    let promotions: Option<Promotions> = net
        .get_json_cached(&format!("{FORGE_FILES}/promotions_slim.json"), LIST_TTL_SECS, None)
        .await
        .ok();
    let recommended = promotions.and_then(|mut p| p.promos.remove(&format!("{key}-recommended")));

    let mut versions: Vec<LoaderVersion> = builds
        .iter()
        .map(|full| forge_build_number(full, &key))
        .map(|version| LoaderVersion {
            recommended: recommended.as_deref() == Some(version),
            stable: true,
            version: version.to_string(),
        })
        .collect();
    versions.sort_by(|a, b| compare_versions(&b.version, &a.version));
    versions.dedup_by(|a, b| a.version == b.version);
    Ok(versions)
}

/// `1.7.10-10.13.4.1614-1.7.10` -> `10.13.4.1614`.
fn forge_build_number<'a>(full: &'a str, mc_version: &str) -> &'a str {
    let rest = full.strip_prefix(mc_version).and_then(|r| r.strip_prefix('-')).unwrap_or(full);
    rest.split('-').next().unwrap_or(rest)
}

/// Before Minecraft 1.6 Forge had no usable installer: it is merged into the client JAR.
pub(super) fn forge_needs_component(mc_version: &str) -> bool {
    match (mc_version.parse::<McVersion>(), "1.6".parse::<McVersion>()) {
        (Ok(version), Ok(first)) => version < first,
        _ => false,
    }
}

#[derive(Deserialize)]
struct MavenVersions {
    versions: Vec<String>,
}

async fn neoforge_list(net: &NetClient, artifact: &str) -> MetaResult<Vec<String>> {
    let url = format!("{NEOFORGE_API}/{artifact}");
    let list: MavenVersions = net.get_json_cached(&url, LIST_TTL_SECS, None).await?;
    Ok(list.versions)
}

pub(super) async fn neoforge_game_versions(net: &NetClient) -> MetaResult<Vec<String>> {
    let mut versions: Vec<String> = neoforge_list(net, "neoforge")
        .await?
        .iter()
        .filter_map(|version| neoforge_mc_version(version))
        .collect();
    versions.push(NEOFORGE_FORK_MC.to_string());
    sort_mc_versions(&mut versions);
    Ok(versions)
}

pub(super) async fn neoforge_versions(
    net: &NetClient,
    mc_version: &str,
) -> MetaResult<Vec<LoaderVersion>> {
    let list: Vec<String> = if mc_version == NEOFORGE_FORK_MC {
        neoforge_list(net, "forge")
            .await?
            .iter()
            .filter_map(|full| full.strip_prefix("1.20.1-"))
            .map(str::to_string)
            .collect()
    } else {
        let mut all = neoforge_list(net, "neoforge").await?;
        all.retain(|version| neoforge_mc_version(version).as_deref() == Some(mc_version));
        all
    };
    let mut versions: Vec<LoaderVersion> = list
        .into_iter()
        .map(|version| LoaderVersion {
            stable: !version.contains('-'),
            recommended: false,
            version,
        })
        .collect();
    versions.sort_by(|a, b| compare_versions(&b.version, &a.version));
    Ok(versions)
}

/// NeoForge versions start with the Minecraft version they are made for.
///
/// `21.1.200` -> `1.21.1`, `21.0.5-beta` -> `1.21`, `26.4.1.5-beta` -> `26.4.1`,
/// `26.4.0.3` -> `26.4`, `26.1.0.0-alpha.10+snapshot-6` -> `26.1-snapshot-6`.
fn neoforge_mc_version(version: &str) -> Option<String> {
    let (version, snapshot) = match version.split_once('+') {
        Some((version, snapshot)) => (version, Some(snapshot)),
        None => (version, None),
    };
    let numbers = version.split('-').next()?;
    let parts: Vec<&str> = numbers.split('.').collect();
    // Joke releases such as `0.25w14craftmine.3-beta`.
    if parts.first() == Some(&"0") {
        return parts.get(1).map(|name| name.to_string());
    }
    let major: u32 = parts.first()?.parse().ok()?;
    let mc = if major >= 26 {
        match parts.get(2)? {
            &"0" => format!("{major}.{}", parts.get(1)?),
            patch => format!("{major}.{}.{patch}", parts.get(1)?),
        }
    } else {
        match parts.get(1)? {
            &"0" => format!("1.{major}"),
            patch => format!("1.{major}.{patch}"),
        }
    };
    Some(match snapshot {
        Some(snapshot) => format!("{mc}-{snapshot}"),
        None => mc,
    })
}

pub(super) async fn cleanroom_versions(
    net: &NetClient,
    mc_version: &str,
) -> MetaResult<Vec<LoaderVersion>> {
    if mc_version != CLEANROOM_MC_VERSION {
        return Ok(Vec::new());
    }
    let xml = net
        .get_bytes_cached(&format!("{CLEANROOM_MAVEN}/maven-metadata.xml"), LIST_TTL_SECS, None)
        .await?;
    let mut versions: Vec<LoaderVersion> = maven_metadata_versions(&String::from_utf8_lossy(&xml))
        .into_iter()
        // Every Cleanroom build is still called alpha, so that says nothing about quality.
        .map(|version| LoaderVersion { version, stable: true, recommended: false })
        .collect();
    versions.sort_by(|a, b| compare_versions(&b.version, &a.version));
    Ok(versions)
}

/// The `<version>` entries of a `maven-metadata.xml`.
fn maven_metadata_versions(xml: &str) -> Vec<String> {
    xml.split("<version>")
        .skip(1)
        .filter_map(|rest| rest.split_once("</version>"))
        .map(|(version, _)| version.trim().to_string())
        .collect()
}

pub(super) async fn installer_url(
    net: &NetClient,
    loader: LoaderKind,
    mc_version: &str,
    version: &str,
) -> MetaResult<String> {
    let unavailable = || MetaError::LoaderUnavailable {
        loader: format!("{} {version}", loader.display_name()),
        mc_version: mc_version.to_string(),
    };
    let (base, artifact, full) = match loader {
        LoaderKind::NeoForge if mc_version == NEOFORGE_FORK_MC => {
            (format!("{NEOFORGE_MAVEN}/forge"), "forge", format!("{mc_version}-{version}"))
        }
        LoaderKind::NeoForge => {
            (format!("{NEOFORGE_MAVEN}/neoforge"), "neoforge", version.to_string())
        }
        LoaderKind::Cleanroom => (CLEANROOM_MAVEN.to_string(), "cleanroom", version.to_string()),
        _ => {
            // Some releases repeat the Minecraft version at the end, so look the name up.
            let key = mc_version.replace("-pre", "_pre");
            let full = forge_index(net)
                .await?
                .remove(&key)
                .unwrap_or_default()
                .into_iter()
                .find(|full| forge_build_number(full, &key) == version)
                .ok_or_else(unavailable)?;
            (FORGE_MAVEN.to_string(), "forge", full)
        }
    };
    Ok(format!("{base}/{full}/{artifact}-{full}-installer.jar"))
}

fn sort_mc_versions(versions: &mut Vec<String>) {
    versions.sort_by(|a, b| match (a.parse::<McVersion>(), b.parse::<McVersion>()) {
        (Ok(a), Ok(b)) => b.cmp(&a),
        _ => b.cmp(a),
    });
    versions.dedup();
}

/// Compare dotted versions number by number. A pre-release suffix sorts before the release.
pub(crate) fn compare_versions(a: &str, b: &str) -> Ordering {
    let split = |v: &str| -> (Vec<u64>, Option<Vec<u64>>) {
        let (numbers, suffix) = match v.split_once('-') {
            Some((numbers, suffix)) => (numbers, Some(suffix)),
            None => (v, None),
        };
        let digits = |text: &str| {
            text.split(|c: char| !c.is_ascii_digit()).filter_map(|p| p.parse().ok()).collect()
        };
        (digits(numbers), suffix.map(digits))
    };
    let ((a_main, a_pre), (b_main, b_pre)) = (split(a), split(b));
    a_main.cmp(&b_main).then_with(|| match (a_pre, b_pre) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => a.cmp(&b),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neoforge_versions_name_their_minecraft_version() {
        for (neoforge, minecraft) in [
            ("20.2.93", "1.20.2"),
            ("21.0.167", "1.21"),
            ("21.1.268", "1.21.1"),
            ("21.11.0-beta", "1.21.11"),
            ("26.4.0.34-beta", "26.4"),
            ("26.4.1.5-beta", "26.4.1"),
            ("26.1.0.0-alpha.10+snapshot-6", "26.1-snapshot-6"),
            ("0.25w14craftmine.3-beta", "25w14craftmine"),
        ] {
            assert_eq!(neoforge_mc_version(neoforge).as_deref(), Some(minecraft), "{neoforge}");
        }
    }

    #[test]
    fn forge_build_numbers_lose_both_minecraft_versions() {
        assert_eq!(forge_build_number("1.20.1-47.4.0", "1.20.1"), "47.4.0");
        assert_eq!(forge_build_number("1.7.10-10.13.4.1614-1.7.10", "1.7.10"), "10.13.4.1614");
    }

    #[test]
    fn only_very_old_forge_skips_the_installer() {
        assert!(forge_needs_component("1.5.2"));
        assert!(!forge_needs_component("1.6.4"));
        assert!(!forge_needs_component("1.12.2"));
        assert!(!forge_needs_component("26.4.1"));
    }

    #[test]
    fn compares_numbers_not_text() {
        assert_eq!(compare_versions("47.10.0", "47.4.2"), Ordering::Greater);
        assert_eq!(compare_versions("21.1.0", "21.1.0-beta"), Ordering::Greater);
        assert_eq!(compare_versions("0.7.21-alpha", "0.7.3-alpha"), Ordering::Greater);
    }

    #[test]
    fn reads_versions_from_maven_metadata() {
        let xml = "<metadata><versioning><latest>2</latest><versions><version>1</version>\n\
                   <version>2</version></versions></versioning></metadata>";
        assert_eq!(maven_metadata_versions(xml), ["1", "2"]);
    }
}
