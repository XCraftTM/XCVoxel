//! Modpacks from ATLauncher. The whole catalog is one file, so searching happens here.

use serde::Deserialize;
use xcvoxel_core::{ContentType, LoaderKind, StoreConfigRecord};
use xcvoxel_net::{FileHashes, NetClient};
use xcvoxel_store::{
    FileSource, FormattedText, LinkKind, ManualReason, PackArchive, PackFile, PackPlan, PackSource,
    ProjectDetails, ProjectSummary, SearchPage, SearchQuery, SortBy, StoreCapabilities, StoreError,
    StoreInfo, StoreProvider, StoreResult, Target, Version, VersionFile, async_trait,
};

use crate::api::{Api, LONG, SHORT, info_from, matches_text, or_default, parse_loader, segment};

const API: &str = "https://api.atlauncher.com/v1";
const FILES: &str = "https://download.nodecdn.net/containers/atl";
const IMAGES: &str = "https://cdn.atlcdn.net/images/packs";
const CATALOG_TTL: i64 = 60 * 60;

pub(crate) struct AtLauncher {
    info: StoreInfo,
    api: Api,
    files: Api,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogPack {
    id: u32,
    name: String,
    #[serde(default, deserialize_with = "or_default")]
    position: i64,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default, deserialize_with = "or_default")]
    description: String,
    #[serde(default, deserialize_with = "or_default")]
    versions: Vec<CatalogVersion>,
    #[serde(default, rename = "discordInviteURL")]
    discord: Option<String>,
    #[serde(default, rename = "supportURL")]
    support: Option<String>,
    #[serde(default, rename = "websiteURL")]
    website: Option<String>,
}

#[derive(Deserialize)]
struct CatalogVersion {
    minecraft: String,
}

#[derive(Deserialize)]
struct Answer<T> {
    data: Option<T>,
}

#[derive(Deserialize)]
struct Pack {
    versions: Vec<PackVersion>,
}

#[derive(Deserialize)]
struct PackVersion {
    version: String,
    minecraft: String,
    #[serde(default)]
    published: Option<i64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    version: String,
    minecraft: String,
    #[serde(default)]
    memory: Option<u32>,
    #[serde(default)]
    loader: Option<Loader>,
    #[serde(default, deserialize_with = "or_default")]
    mods: Vec<Mod>,
    #[serde(default)]
    configs: Option<Configs>,
}

#[derive(Deserialize)]
struct Loader {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default, deserialize_with = "or_default")]
    metadata: LoaderMetadata,
}

#[derive(Default, Deserialize)]
struct LoaderMetadata {
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    loader: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct Configs {
    #[serde(default)]
    filesize: Option<u64>,
    #[serde(default)]
    sha1: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Mod {
    name: String,
    #[serde(default, deserialize_with = "or_default")]
    version: String,
    url: String,
    file: String,
    #[serde(default)]
    md5: Option<String>,
    #[serde(default)]
    filesize: Option<u64>,
    download: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    extract_to: Option<String>,
    #[serde(default)]
    extract_folder: Option<String>,
    #[serde(default = "yes")]
    client: bool,
    #[serde(default, deserialize_with = "or_default")]
    optional: bool,
    #[serde(default, deserialize_with = "or_default")]
    selected: bool,
    #[serde(default)]
    curse_forge_project_id: Option<u32>,
    #[serde(default)]
    curse_forge_file_id: Option<u32>,
}

fn yes() -> bool {
    true
}

/// ATLauncher's folder name of a pack.
fn safe_name(name: &str) -> String {
    name.chars().filter(char::is_ascii_alphanumeric).collect()
}

impl AtLauncher {
    pub fn new(net: &NetClient, record: &StoreConfigRecord) -> Self {
        let base = record.base_url.as_deref().unwrap_or(API);
        Self {
            info: info_from(record, vec![ContentType::Modpack], StoreCapabilities::default()),
            api: Api::new(net, base, Vec::new()),
            files: Api::new(net, FILES, Vec::new()),
        }
    }

    async fn catalog(&self) -> StoreResult<Vec<CatalogPack>> {
        let mut packs: Vec<CatalogPack> =
            self.files.get("/launcher/json/packsnew.json", &[], CATALOG_TTL).await?;
        packs.retain(|pack| pack.kind == "public" && !pack.versions.is_empty());
        Ok(packs)
    }

    async fn find(&self, id: &str) -> StoreResult<CatalogPack> {
        let packs = self.catalog().await?;
        packs
            .into_iter()
            .find(|pack| pack.id.to_string() == id || safe_name(&pack.name) == id)
            .ok_or_else(|| StoreError::NotFound(id.to_string()))
    }

    fn summary(&self, pack: &CatalogPack) -> ProjectSummary {
        let slug = safe_name(&pack.name);
        ProjectSummary {
            summary: pack.description.lines().next().unwrap_or_default().trim().to_string(),
            icon_url: Some(format!("{IMAGES}/{}.png", slug.to_lowercase())),
            page_url: Some(format!("https://atlauncher.com/pack/{slug}")),
            slug,
            ..ProjectSummary::new(
                &self.info.id,
                pack.id.to_string(),
                &pack.name,
                ContentType::Modpack,
            )
        }
    }
}

/// Some packs have several hundred versions for the same few Minecraft versions.
fn mc_versions(pack: &CatalogPack) -> Vec<String> {
    let mut versions: Vec<String> = Vec::new();
    for version in &pack.versions {
        if !versions.contains(&version.minecraft) {
            versions.push(version.minecraft.clone());
        }
    }
    versions
}

fn file_of(entry: &Mod) -> VersionFile {
    let source = match entry.download.as_str() {
        "browser" => {
            FileSource::Manual { page_url: entry.url.clone(), reason: ManualReason::AuthorOptOut }
        }
        "server" => FileSource::url(format!("{FILES}/{}", entry.url.trim_start_matches('/'))),
        _ => FileSource::url(entry.url.clone()),
    };
    VersionFile {
        file_name: entry.file.clone(),
        source,
        size: entry.filesize,
        hashes: FileHashes {
            md5: entry.md5.clone().filter(|hash| !hash.is_empty()),
            ..FileHashes::default()
        },
        fingerprint: None,
    }
}

fn plan_from(name: String, configs_url: String, manifest: Manifest) -> StoreResult<PackPlan> {
    let mut plan = PackPlan {
        name,
        version: manifest.version,
        mc_version: manifest.minecraft,
        memory_mb: manifest.memory.filter(|memory| *memory > 0),
        ..PackPlan::default()
    };
    if let Some(loader) = manifest.loader {
        plan.loader = parse_loader(&loader.kind).ok_or_else(|| {
            StoreError::InvalidAnswer(format!("unknown mod loader '{}'", loader.kind))
        })?;
        // Fabric and Quilt packs name the version inside `loader`.
        let nested = loader.metadata.loader.as_ref().and_then(|value| {
            value.as_str().or_else(|| value.get("version")?.as_str()).map(str::to_string)
        });
        plan.loader_version = nested.or(loader.metadata.version);
    }
    for entry in manifest.mods.iter().filter(|entry| entry.client) {
        let file = file_of(entry);
        let folder = match entry.kind.as_str() {
            // Old packs bring Forge as a file. The launcher installs it on its own.
            "forge" => {
                plan.loader = LoaderKind::Forge;
                let version = entry.version.rsplit('-').next().unwrap_or(&entry.version);
                plan.loader_version = Some(version.to_string());
                continue;
            }
            "jar" | "mcpc" => {
                plan.jar_mods.push(PackFile {
                    path: entry.file.clone(),
                    file,
                    optional: entry.optional,
                    enabled: !entry.optional || entry.selected,
                    title: Some(entry.name.clone()),
                    origin: None,
                });
                continue;
            }
            "extract" | "resourcepackextract" | "texturepackextract" => {
                let target = match entry.extract_to.as_deref() {
                    Some("mods") => "mods",
                    Some("coremods") => "coremods",
                    _ if entry.kind == "resourcepackextract" => "resourcepacks/extracted",
                    _ if entry.kind == "texturepackextract" => "texturepacks/extracted",
                    _ => "",
                };
                let prefix = entry.extract_folder.as_deref().unwrap_or("").replace("%s%", "/");
                plan.archives.push(PackArchive {
                    file,
                    prefix: prefix.trim_matches('/').to_string(),
                    target: target.to_string(),
                });
                continue;
            }
            "decomp" | "millenaire" => {
                plan.archives.push(PackArchive {
                    file,
                    prefix: String::new(),
                    target: if entry.kind == "decomp" { "" } else { "mods" }.to_string(),
                });
                continue;
            }
            "resourcepack" => "resourcepacks",
            "shaderpack" => "shaderpacks",
            "texturepack" => "texturepacks",
            "plugins" => "plugins",
            "coremods" => "coremods",
            "ic2lib" => "mods/ic2",
            "flan" => "Flan",
            "denlib" => "mods/denlib",
            "dependency" | "depandency" => &format!("mods/{}", plan.mc_version),
            _ => "mods",
        };
        let origin = entry.curse_forge_project_id.zip(entry.curse_forge_file_id);
        plan.files.push(PackFile {
            path: format!("{folder}/{}", entry.file),
            file,
            optional: entry.optional,
            enabled: !entry.optional || entry.selected,
            title: Some(entry.name.clone()),
            origin: origin.map(|(p, f)| ("curseforge".into(), p.to_string(), f.to_string())),
        });
    }
    if let Some(configs) = manifest.configs.filter(|configs| configs.filesize != Some(0)) {
        plan.archives.push(PackArchive {
            file: VersionFile {
                file_name: "Configs.zip".into(),
                source: FileSource::url(configs_url),
                size: configs.filesize,
                hashes: FileHashes { sha1: configs.sha1, ..FileHashes::default() },
                fingerprint: None,
            },
            prefix: String::new(),
            target: String::new(),
        });
    }
    Ok(plan)
}

#[async_trait]
impl StoreProvider for AtLauncher {
    fn info(&self) -> &StoreInfo {
        &self.info
    }

    async fn search(&self, query: &SearchQuery) -> StoreResult<SearchPage> {
        let mut packs = self.catalog().await?;
        packs.retain(|pack| {
            matches_text(&query.text, &[&pack.name, &pack.description])
                && (query.mc_versions.is_empty()
                    || pack.versions.iter().any(|v| query.mc_versions.contains(&v.minecraft)))
        });
        match query.sort {
            SortBy::Newest | SortBy::Updated => {
                packs.sort_by_key(|pack| std::cmp::Reverse(pack.id));
            }
            SortBy::Relevance | SortBy::Downloads | SortBy::Follows => {
                let text = query.text.trim().to_lowercase();
                packs.sort_by_key(|pack| {
                    (!pack.name.to_lowercase().starts_with(&text), pack.position)
                });
            }
        }
        Ok(SearchPage {
            total: packs.len(),
            items: query.page_of(packs).iter().map(|pack| self.summary(pack)).collect(),
        })
    }

    async fn project(&self, id: &str) -> StoreResult<ProjectDetails> {
        let pack = self.find(id).await?;
        let summary = self.summary(&pack);
        let mut links: Vec<(LinkKind, String)> =
            summary.page_url.iter().map(|url| (LinkKind::Page, url.clone())).collect();
        for (kind, url) in [
            (LinkKind::Wiki, &pack.website),
            (LinkKind::Issues, &pack.support),
            (LinkKind::Discord, &pack.discord),
        ] {
            links.extend(url.clone().filter(|url| !url.is_empty()).map(|url| (kind, url)));
        }
        Ok(ProjectDetails {
            mc_versions: mc_versions(&pack),
            links,
            ..ProjectDetails::new(summary, FormattedText::Markdown(pack.description))
        })
    }

    async fn versions(
        &self,
        project_id: &str,
        content_type: ContentType,
        target: &Target,
    ) -> StoreResult<Vec<Version>> {
        let pack = self.find(project_id).await?;
        let path = format!("/pack/{}", safe_name(&pack.name));
        let answer: Answer<Pack> = self.api.get(&path, &[], SHORT).await?;
        let versions = answer.data.ok_or_else(|| StoreError::NotFound(project_id.into()))?.versions;
        Ok(versions
            .into_iter()
            .map(|version| Version {
                store_id: self.info.id.clone(),
                project_id: pack.id.to_string(),
                id: version.version.clone(),
                name: version.version,
                channel: Default::default(),
                mc_versions: vec![version.minecraft],
                loaders: Vec::new(),
                published: version.published,
                downloads: None,
                changelog: None,
                files: Vec::new(),
                dependencies: Vec::new(),
            })
            .filter(|version| target.accepts(version, content_type))
            .collect())
    }

    async fn modpack(&self, project_id: &str, version_id: &str) -> StoreResult<PackSource> {
        let pack = self.find(project_id).await?;
        let folder = format!("/packs/{}/versions/{}", safe_name(&pack.name), segment(version_id));
        let manifest: Manifest =
            self.files.get(&format!("{folder}/Configs.json"), &[], LONG).await?;
        let plan = plan_from(pack.name, format!("{FILES}{folder}/Configs.zip"), manifest)?;
        Ok(PackSource::Plan(Box::new(plan)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_packs_become_plans() {
        let manifest = r#"{"version":"1","minecraft":"1.6.4","memory":2048,
            "configs":{"filesize":10,"sha1":"aa"},"mods":[
            {"name":"Forge","version":"1.6.4-9.11.1.953","url":"packs/x/forge.jar","file":"forge.jar",
             "download":"server","type":"forge","client":true},
            {"name":"Options","version":"1","url":"packs/x/o.zip","file":"o.zip","download":"server",
             "type":"extract","extractTo":"root","extractFolder":"/","client":true},
            {"name":"Map","version":"1","url":"https://e.org/m.jar","file":"m.jar","download":"browser",
             "md5":"bb","type":"mods","optional":true,"client":true},
            {"name":"Server","version":"1","url":"https://e.org/s.jar","file":"s.jar",
             "download":"direct","type":"mods","client":false}]}"#;
        let manifest: Manifest = serde_json::from_str(manifest).expect("manifest");
        let plan = plan_from("X".into(), "https://e.org/c.zip".into(), manifest).expect("plan");
        assert_eq!(plan.loader, LoaderKind::Forge);
        assert_eq!(plan.loader_version.as_deref(), Some("9.11.1.953"));
        assert_eq!(plan.archives.len(), 2);
        assert_eq!(plan.files.len(), 1);
        assert_eq!(plan.files[0].path, "mods/m.jar");
        assert!(plan.files[0].optional && !plan.files[0].enabled);
        assert!(matches!(plan.files[0].file.source, FileSource::Manual { .. }));
    }
}
