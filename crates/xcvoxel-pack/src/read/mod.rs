//! Reads the different pack formats into one shape.

mod curseforge;
mod modrinth;
mod packwiz;
pub(crate) mod prism;
pub(crate) mod xcvpack;

use std::path::Path;

use xcvoxel_core::{LoaderKind, StoreKind, ZipReader};
use xcvoxel_instance::LinkedPack;
use xcvoxel_net::{DownloadRequest, NetClient};
use xcvoxel_store::install::{Mirrors, download_all};
use xcvoxel_store::{FileSource, PackFile, PackSource, StoreRegistry, VersionFile};

use crate::model::{PackError, PackFormat, PackResult, PreparedPack};

pub(crate) use packwiz::meta_file;

/// Find out what kind of pack a file or folder is.
pub fn detect_format(path: &Path) -> Option<PackFormat> {
    if path.is_dir() {
        return if path.join("pack.toml").is_file() {
            Some(PackFormat::Packwiz)
        } else if path.join("instance.cfg").is_file() || path.join("mmc-pack.json").is_file() {
            Some(PackFormat::Prism)
        } else {
            None
        };
    }
    let zip = ZipReader::open(path).ok()?;
    if zip.contains("xcvpack.json") {
        Some(PackFormat::XcvPack)
    } else if zip.contains("modrinth.index.json") {
        Some(PackFormat::Modrinth)
    } else if find_shallow(&zip, "mmc-pack.json").or(find_shallow(&zip, "instance.cfg")).is_some() {
        Some(PackFormat::Prism)
    } else if zip.contains("manifest.json") {
        Some(PackFormat::CurseForge)
    } else {
        find_shallow(&zip, "pack.toml").map(|_| PackFormat::Packwiz)
    }
}

/// The folder a file lies in, either the archive's root or one level below.
fn find_shallow(zip: &ZipReader, name: &str) -> Option<String> {
    zip.files()
        .filter_map(|file| file.strip_suffix(name))
        .filter(|prefix| prefix.is_empty() || prefix.find('/') == Some(prefix.len() - 1))
        .min_by_key(|prefix| prefix.len())
        .map(str::to_string)
}

/// Read a pack from disk. CurseForge packs only contain ids, so their files are looked up in the
/// store.
pub async fn read_pack(path: &Path, registry: &StoreRegistry) -> PackResult<PreparedPack> {
    let owned = path.to_path_buf();
    let format = blocking(move || Ok(detect_format(&owned))).await?;
    let owned = path.to_path_buf();
    match format.ok_or(PackError::UnknownFormat)? {
        PackFormat::Modrinth => blocking(move || modrinth::read(&owned)).await,
        PackFormat::Prism => blocking(move || prism::read(&owned)).await,
        PackFormat::Packwiz => {
            let mut pack = blocking(move || packwiz::read(&owned)).await?;
            fill_in_links(&mut pack, registry).await?;
            Ok(pack)
        }
        PackFormat::CurseForge => curseforge::read(path, registry).await,
        PackFormat::XcvPack => xcvpack::read(path, registry).await,
    }
}

/// Read a packwiz pack that is hosted on a web server.
pub async fn read_pack_url(
    url: &str,
    net: &NetClient,
    registry: &StoreRegistry,
) -> PackResult<PreparedPack> {
    let mut pack = packwiz::read_url(url, net).await?;
    fill_in_links(&mut pack, registry).await?;
    Ok(pack)
}

/// packwiz leaves out the links of CurseForge files, so the store has to be asked for them.
async fn fill_in_links(pack: &mut PreparedPack, registry: &StoreRegistry) -> PackResult<()> {
    let without_link = |file: &PackFile| matches!(file.file.source, FileSource::Manual { .. });
    let ids: Vec<(String, String)> = pack
        .plan
        .files
        .iter()
        .filter(|file| without_link(file))
        .filter_map(|file| file.origin.clone())
        .map(|(_, project, version)| (project, version))
        .collect();
    let store =
        registry.all().iter().find(|store| store.info().kind == StoreKind::BuiltinCurseForge);
    let Some(store) = store.filter(|_| !ids.is_empty()) else { return Ok(()) };
    for (project, version) in store.versions_by_id(&ids).await? {
        let wanted = pack.plan.files.iter_mut().find(|file| {
            without_link(file) && file.origin.as_ref().is_some_and(|o| o.2 == version.id)
        });
        if let (Some(wanted), Some(file)) = (wanted, version.files.into_iter().next()) {
            wanted.file = VersionFile { file_name: wanted.file.file_name.clone(), ..file };
            wanted.title = Some(project.title);
        }
    }
    Ok(())
}

/// Load the pack of a store project.
pub async fn prepare_store_pack(
    registry: &StoreRegistry,
    net: &NetClient,
    store_id: &str,
    project_id: &str,
    version_id: &str,
) -> PackResult<PreparedPack> {
    let store = registry.get(store_id)?;
    let (details, source) =
        (store.project(project_id).await?, store.modpack(project_id, version_id).await?);
    let mut pack = match source {
        PackSource::Plan(plan) => PreparedPack { plan: *plan, ..PreparedPack::default() },
        PackSource::Archive(file) => {
            let (urls, headers) = match file.source {
                FileSource::Direct { urls, headers } => (urls, headers),
                FileSource::Manual { page_url, .. } => {
                    return Err(PackError::ManualDownload { page_url });
                }
            };
            let temp = tempfile::tempdir().map_err(PackError::io(std::env::temp_dir()))?;
            let target = temp.path().join("pack.zip");
            let request = DownloadRequest::new("", &target, &details.summary.title)
                .hash(file.hashes.best())
                .size(file.size)
                .headers(headers);
            download_all(net, vec![Mirrors { urls, request }], 1, |_| {}).await?;
            let mut pack = read_pack(&target, registry).await?;
            pack.temp = Some(temp);
            pack
        }
    };
    if pack.plan.name.is_empty() {
        pack.plan.name = details.summary.title.clone();
    }
    if pack.summary.is_empty() {
        pack.summary = details.summary.summary.clone();
    }
    if pack.icon.is_none()
        && let Some(url) = &details.summary.icon_url
    {
        pack.icon = net.get_bytes_limited(url, &Vec::new(), 8 * 1024 * 1024).await.ok();
    }
    pack.link = Some(LinkedPack {
        store_id: store_id.to_string(),
        project_id: details.summary.id,
        version_id: version_id.to_string(),
        name: details.summary.title,
        version: pack.plan.version.clone(),
    });
    Ok(pack)
}

/// Loader ids as they are written in pack files.
pub(crate) fn loader_from_id(id: &str) -> Option<LoaderKind> {
    Some(match id {
        "fabric" | "fabric-loader" => LoaderKind::Fabric,
        "quilt" | "quilt-loader" => LoaderKind::Quilt,
        "forge" => LoaderKind::Forge,
        "neoforge" => LoaderKind::NeoForge,
        "liteloader" => LoaderKind::LiteLoader,
        _ => return None,
    })
}

pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> PackResult<T> + Send + 'static,
) -> PackResult<T> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|err| Err(PackError::Invalid(err.to_string())))
}

pub(crate) fn invalid(err: impl std::fmt::Display) -> PackError {
    PackError::Invalid(err.to_string())
}
