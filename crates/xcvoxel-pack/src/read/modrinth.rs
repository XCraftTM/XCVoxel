//! `.mrpack`

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;
use xcvoxel_core::{LoaderKind, ZipReader};
use xcvoxel_net::FileHashes;
use xcvoxel_store::{FileSource, PackFile, PackPlan, VersionFile};

use super::{invalid, loader_from_id};
use crate::model::{Overrides, PackError, PackResult, PreparedPack};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Index {
    format_version: u32,
    #[serde(default)]
    version_id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    files: Vec<File>,
    dependencies: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct File {
    path: String,
    hashes: Hashes,
    #[serde(default)]
    env: Option<Env>,
    downloads: Vec<String>,
    #[serde(default)]
    file_size: Option<u64>,
}

#[derive(Deserialize)]
struct Hashes {
    #[serde(default)]
    sha1: Option<String>,
    #[serde(default)]
    sha512: Option<String>,
}

#[derive(Deserialize)]
struct Env {
    client: String,
}

/// `(store, project, version)` out of a Modrinth download link.
fn origin_of(url: &str) -> Option<(String, String, String)> {
    let mut parts = url.strip_prefix("https://cdn.modrinth.com/data/")?.split('/');
    let (project, kind, version) = (parts.next()?, parts.next()?, parts.next()?);
    (kind == "versions" && parts.next().is_some())
        .then(|| ("modrinth".to_string(), project.to_string(), version.to_string()))
}

pub(super) fn read(path: &Path) -> PackResult<PreparedPack> {
    let mut zip = ZipReader::open(path)?;
    let index: Index =
        serde_json::from_slice(&zip.read("modrinth.index.json")?).map_err(invalid)?;
    if index.format_version != 1 {
        return Err(PackError::Invalid(format!("unknown version {}", index.format_version)));
    }
    let mut plan = PackPlan { name: index.name, version: index.version_id, ..PackPlan::default() };
    for (id, version) in index.dependencies {
        if id == "minecraft" {
            plan.mc_version = version;
        } else {
            plan.loader = loader_from_id(&id)
                .ok_or_else(|| PackError::Invalid(format!("unknown mod loader '{id}'")))?;
            plan.loader_version = Some(version);
        }
    }
    if plan.mc_version.is_empty() {
        return Err(PackError::Invalid("no Minecraft version".into()));
    }
    debug_assert!(plan.loader != LoaderKind::Vanilla || plan.loader_version.is_none());
    for file in index.files {
        let client = file.env.map_or_else(|| "required".to_string(), |env| env.client);
        if client == "unsupported" {
            continue;
        }
        let urls: Vec<String> =
            file.downloads.into_iter().filter(|url| url.starts_with("https://")).collect();
        if urls.is_empty() {
            return Err(PackError::Invalid(format!("no download for {}", file.path)));
        }
        let name = file.path.rsplit('/').next().unwrap_or(&file.path).to_string();
        plan.files.push(PackFile {
            origin: urls.iter().find_map(|url| origin_of(url)),
            path: file.path,
            file: VersionFile {
                file_name: name,
                source: FileSource::Direct { urls, headers: Vec::new() },
                size: file.file_size,
                hashes: FileHashes {
                    sha1: file.hashes.sha1,
                    sha512: file.hashes.sha512,
                    ..FileHashes::default()
                },
                fingerprint: None,
            },
            optional: client == "optional",
            enabled: true,
            title: None,
        });
    }
    let icon = ["icon.png", "overrides/icon.png"]
        .into_iter()
        .find(|name| zip.contains(name))
        .and_then(|name| zip.read(name).ok());
    Ok(PreparedPack {
        plan,
        summary: index.summary.unwrap_or_default(),
        overrides: vec![
            Overrides::new(path, "overrides/"),
            Overrides::new(path, "client-overrides/"),
        ],
        icon,
        ..PreparedPack::default()
    })
}
