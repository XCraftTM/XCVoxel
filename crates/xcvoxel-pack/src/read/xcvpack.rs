//! `.xcvpack`: like `.mrpack`, but every file may come from any store, external ones included.

use std::path::Path;

use serde::{Deserialize, Serialize};
use xcvoxel_core::{
    ArgumentOptions, ContentType, JvmPreset, LoaderKind, MemoryOptions, OwnOptions, ZipReader,
};
use xcvoxel_instance::{ContentKind, CustomPatch, InstanceSettings};
use xcvoxel_net::FileHashes;
use xcvoxel_store::{FileSource, PackFile, PackPlan, StoreRegistry, VersionFile};

use super::prism::INSTANCE_FOLDERS;
use super::{blocking, invalid};
use crate::model::{Overrides, PackError, PackResult, PreparedPack};

pub(crate) const FORMAT_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct XcvPack {
    pub format_version: u32,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub summary: String,
    pub mc_version: String,
    #[serde(default)]
    pub loader: LoaderKind,
    #[serde(default)]
    pub loader_version: Option<String>,
    #[serde(default)]
    pub settings: PackSettings,
    /// Stores the files refer to, so users know what they have to add.
    #[serde(default)]
    pub stores: Vec<StoreRef>,
    #[serde(default)]
    pub files: Vec<File>,
}

/// Settings that are useful on other computers.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct PackSettings {
    pub memory_mb: Option<u32>,
    pub jvm_preset: Option<JvmPreset>,
    pub lwjgl_version: Option<String>,
    pub patches: Vec<CustomPatch>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StoreRef {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct File {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub urls: Vec<String>,
    pub hashes: FileHashes,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Origin {
    pub store: String,
    pub project: String,
    pub version: String,
}

pub(super) async fn read(path: &Path, registry: &StoreRegistry) -> PackResult<PreparedPack> {
    let owned = path.to_path_buf();
    let (manifest, icon) = blocking(move || {
        let mut zip = ZipReader::open(&owned)?;
        let manifest: XcvPack =
            serde_json::from_slice(&zip.read("xcvpack.json")?).map_err(invalid)?;
        let icon = if zip.contains("icon.png") { zip.read("icon.png").ok() } else { None };
        Ok((manifest, icon))
    })
    .await?;
    if manifest.format_version != FORMAT_VERSION {
        return Err(PackError::Invalid(format!("unknown version {}", manifest.format_version)));
    }
    let mut plan = PackPlan {
        name: manifest.name,
        version: manifest.version,
        mc_version: manifest.mc_version,
        loader: manifest.loader,
        loader_version: manifest.loader_version,
        ..PackPlan::default()
    };
    for file in manifest.files {
        let urls: Vec<String> =
            file.urls.into_iter().filter(|url| url.starts_with("https://")).collect();
        let source = if urls.is_empty() {
            // Files behind a sign-in have no public link, so their store has to be asked.
            let origin = file
                .origin
                .as_ref()
                .ok_or_else(|| PackError::Invalid(format!("no download for {}", file.path)))?;
            let known = manifest.stores.iter().find(|store| store.id == origin.store);
            let store = registry.get(&origin.store).map_err(|_| {
                let name = known.map_or(origin.store.as_str(), |store| store.name.as_str());
                PackError::MissingStore(match known.and_then(|store| store.url.as_deref()) {
                    Some(url) => format!("{name} ({url})"),
                    None => name.to_string(),
                })
            })?;
            let mut kinds = ContentKind::ALL.into_iter();
            let kind = kinds.find(|kind| file.path.starts_with(kind.dir_name()));
            let content = kind.map_or(ContentType::Mod, ContentKind::content_type);
            let version = store.version(&origin.project, content, &origin.version).await?;
            let name = file.path.rsplit('/').next().unwrap_or_default();
            let mut files = version.files;
            let index = files.iter().position(|file| file.file_name == name).unwrap_or(0);
            if files.is_empty() {
                return Err(PackError::Invalid(format!("no download for {}", file.path)));
            }
            files.swap_remove(index).source
        } else {
            FileSource::Direct { urls, headers: Vec::new() }
        };
        if file.hashes.best().is_none() {
            return Err(PackError::Invalid(format!("no checksum for {}", file.path)));
        }
        plan.files.push(PackFile {
            file: VersionFile {
                file_name: file.path.rsplit('/').next().unwrap_or(&file.path).to_string(),
                source,
                size: file.size,
                hashes: file.hashes,
                fingerprint: None,
            },
            path: file.path,
            optional: file.optional,
            enabled: true,
            title: file.title,
            origin: file.origin.map(|origin| (origin.store, origin.project, origin.version)),
        });
    }
    let settings = InstanceSettings {
        game: OwnOptions {
            memory: manifest.settings.memory_mb.map(MemoryOptions::up_to),
            arguments: manifest
                .settings
                .jvm_preset
                .map(|preset| ArgumentOptions { preset, ..ArgumentOptions::default() }),
            ..OwnOptions::default()
        },
        lwjgl_version: manifest.settings.lwjgl_version,
        patches: manifest.settings.patches,
        ..InstanceSettings::default()
    };
    // Nothing else may come into the instance's folder, where the launcher keeps its own files.
    let parts =
        INSTANCE_FOLDERS.map(|folder| Overrides::instance_folder(path, "instance/", folder));
    Ok(PreparedPack {
        plan,
        summary: manifest.summary,
        overrides: [Overrides::new(path, "overrides/")].into_iter().chain(parts).collect(),
        settings,
        icon,
        ..PreparedPack::default()
    })
}
