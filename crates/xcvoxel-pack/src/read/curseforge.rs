//! CurseForge modpack ZIPs. They only list project and file ids.

use std::collections::HashMap;
use std::path::Path;

use serde::Deserialize;
use xcvoxel_core::{ContentType, StoreKind, ZipReader};
use xcvoxel_store::{PackArchive, PackFile, PackPlan, StoreRegistry};

use super::{blocking, invalid, loader_from_id};
use crate::model::{Notice, Overrides, PackError, PackResult, PreparedPack};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    minecraft: Minecraft,
    #[serde(default)]
    manifest_type: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    files: Vec<File>,
    #[serde(default)]
    overrides: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Minecraft {
    version: String,
    #[serde(default)]
    mod_loaders: Vec<Loader>,
    #[serde(default)]
    recommended_ram: Option<u32>,
}

#[derive(Deserialize)]
struct Loader {
    id: String,
    #[serde(default)]
    primary: bool,
}

#[derive(Deserialize)]
struct File {
    #[serde(rename = "projectID")]
    project: u32,
    #[serde(rename = "fileID")]
    file: u32,
    #[serde(default = "yes")]
    required: bool,
}

fn yes() -> bool {
    true
}

fn read_manifest(path: &Path) -> PackResult<(PackPlan, Vec<File>, String)> {
    let mut zip = ZipReader::open(path)?;
    let manifest: Manifest =
        serde_json::from_slice(&zip.read("manifest.json")?).map_err(invalid)?;
    if !manifest.manifest_type.is_empty() && manifest.manifest_type != "minecraftModpack" {
        return Err(PackError::UnknownFormat);
    }
    let mut plan = PackPlan {
        name: manifest.name,
        version: manifest.version.unwrap_or_default(),
        mc_version: manifest.minecraft.version,
        memory_mb: manifest.minecraft.recommended_ram.filter(|memory| *memory > 0),
        ..PackPlan::default()
    };
    let loaders = &manifest.minecraft.mod_loaders;
    if let Some(loader) = loaders.iter().find(|loader| loader.primary).or(loaders.first()) {
        let (id, version) = loader.id.split_once('-').unwrap_or((&loader.id, ""));
        plan.loader = loader_from_id(id)
            .ok_or_else(|| PackError::Invalid(format!("unknown mod loader '{}'", loader.id)))?;
        // Old manifests repeat the Minecraft version: `neoforge-1.20.1-47.1.79`.
        let prefix = format!("{}-", plan.mc_version);
        let version = version.strip_prefix(&prefix).unwrap_or(version);
        plan.loader_version = Some(version.to_string())
            .filter(|version| !version.is_empty() && version != "recommended");
    }
    let overrides = manifest.overrides.unwrap_or_else(|| "overrides".to_string());
    Ok((plan, manifest.files, format!("{}/", overrides.trim_matches('/'))))
}

pub(super) async fn read(path: &Path, registry: &StoreRegistry) -> PackResult<PreparedPack> {
    let owned = path.to_path_buf();
    let (mut plan, files, overrides) = blocking(move || read_manifest(&owned)).await?;
    let mut notices = Vec::new();
    if !files.is_empty() {
        let store = registry
            .all()
            .iter()
            .find(|store| store.info().kind == StoreKind::BuiltinCurseForge)
            .ok_or_else(|| PackError::MissingStore("CurseForge".to_string()))?;
        let ids: Vec<(String, String)> =
            files.iter().map(|f| (f.project.to_string(), f.file.to_string())).collect();
        let optional: HashMap<String, bool> =
            files.iter().map(|f| (f.file.to_string(), !f.required)).collect();
        let found = store.versions_by_id(&ids).await?;
        let missing: Vec<String> = ids
            .iter()
            .filter(|(_, file)| !found.iter().any(|(_, version)| version.id == *file))
            .map(|(project, file)| format!("{project}/{file}"))
            .collect();
        if !missing.is_empty() {
            notices.push(Notice::MissingFiles(missing));
        }
        for (project, version) in found {
            let Some(file) = version.files.into_iter().next() else { continue };
            let folder = match project.content_type {
                ContentType::ResourcePack => "resourcepacks",
                ContentType::Shader => "shaderpacks",
                ContentType::DataPack => "datapacks",
                ContentType::World => {
                    plan.archives.push(PackArchive {
                        file,
                        prefix: String::new(),
                        target: "saves".to_string(),
                    });
                    continue;
                }
                _ => "mods",
            };
            let optional = optional.get(&version.id).copied().unwrap_or_default();
            plan.files.push(PackFile {
                path: format!("{folder}/{}", file.file_name),
                file,
                optional,
                enabled: !optional,
                title: Some(project.title),
                origin: Some((project.store_id, version.project_id, version.id)),
            });
        }
    }
    Ok(PreparedPack {
        plan,
        overrides: vec![Overrides::new(path, overrides)],
        notices,
        ..PreparedPack::default()
    })
}
