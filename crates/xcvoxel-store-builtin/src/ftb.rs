//! Modpacks from Feed The Beast.

use futures_util::{StreamExt, stream};
use serde::Deserialize;
use xcvoxel_core::{ContentType, LoaderKind, StoreConfigRecord};
use xcvoxel_net::{FileHashes, NetClient};
use xcvoxel_store::{
    FileSource, FormattedText, GalleryImage, LinkKind, ManualReason, PackFile, PackPlan,
    PackSource, ProjectDetails, ProjectSummary, ReleaseChannel, SearchPage, SearchQuery, SortBy,
    StoreCapabilities, StoreError, StoreInfo, StoreProvider, StoreResult, Target, Version,
    VersionFile, async_trait,
};

use crate::api::{Api, LONG, SHORT, info_from, or_default, parse_loader, segment};

const API: &str = "https://api.feed-the-beast.com/v1/modpacks/public/modpack";
/// The list endpoints only return ids, so every pack costs a request.
const PARALLEL: usize = 8;

pub(crate) struct Ftb {
    info: StoreInfo,
    api: Api,
}

#[derive(Deserialize)]
struct Ids {
    #[serde(default, deserialize_with = "or_default")]
    packs: Vec<u32>,
}

#[derive(Deserialize)]
struct Pack {
    #[serde(default, deserialize_with = "or_default")]
    status: String,
    #[serde(default, deserialize_with = "or_default")]
    id: u32,
    #[serde(default, deserialize_with = "or_default")]
    name: String,
    #[serde(default, deserialize_with = "or_default")]
    slug: String,
    #[serde(default, deserialize_with = "or_default")]
    description: String,
    #[serde(default, deserialize_with = "or_default")]
    synopsis: String,
    #[serde(default)]
    installs: Option<u64>,
    #[serde(default, deserialize_with = "or_default")]
    tags: Vec<Named>,
    #[serde(default, deserialize_with = "or_default")]
    authors: Vec<Named>,
    #[serde(default, deserialize_with = "or_default")]
    links: Vec<Link>,
    #[serde(default, deserialize_with = "or_default")]
    art: Vec<Art>,
    #[serde(default, deserialize_with = "or_default")]
    versions: Vec<PackVersion>,
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

#[derive(Deserialize)]
struct Link {
    name: String,
    link: String,
}

#[derive(Deserialize)]
struct Art {
    url: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct PackVersion {
    id: u32,
    name: String,
    #[serde(default, rename = "type", deserialize_with = "or_default")]
    channel: String,
    #[serde(default)]
    updated: Option<i64>,
    #[serde(default, deserialize_with = "or_default")]
    targets: Vec<PackTarget>,
}

#[derive(Deserialize)]
struct PackTarget {
    name: String,
    version: String,
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct Manifest {
    #[serde(default, deserialize_with = "or_default")]
    name: String,
    #[serde(default, deserialize_with = "or_default")]
    targets: Vec<PackTarget>,
    #[serde(default, deserialize_with = "or_default")]
    specs: Specs,
    #[serde(default, deserialize_with = "or_default")]
    files: Vec<File>,
}

#[derive(Default, Deserialize)]
struct Specs {
    #[serde(default)]
    recommended: Option<u32>,
}

#[derive(Deserialize)]
struct File {
    name: String,
    #[serde(default, deserialize_with = "or_default")]
    path: String,
    #[serde(default, deserialize_with = "or_default")]
    url: String,
    #[serde(default, deserialize_with = "or_default")]
    mirrors: Vec<String>,
    #[serde(default, deserialize_with = "or_default")]
    sha1: String,
    #[serde(default, deserialize_with = "or_default")]
    hashes: Hashes,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default, deserialize_with = "or_default")]
    serveronly: bool,
    #[serde(default, deserialize_with = "or_default")]
    optional: bool,
    #[serde(default)]
    curseforge: Option<CurseFile>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Hashes {
    #[serde(default)]
    sha512: Option<String>,
    #[serde(default)]
    cf_murmur: Option<u32>,
}

#[derive(Deserialize)]
struct CurseFile {
    project: String,
    file: String,
}

#[derive(Deserialize)]
struct Changelog {
    #[serde(default, deserialize_with = "or_default")]
    content: String,
}

fn mc_version(targets: &[PackTarget]) -> Option<String> {
    targets.iter().find(|target| target.kind == "game").map(|target| target.version.clone())
}

fn loader(targets: &[PackTarget]) -> Option<(LoaderKind, String)> {
    let target = targets.iter().find(|target| target.kind == "modloader")?;
    Some((parse_loader(&target.name)?, target.version.clone()))
}

impl Ftb {
    pub fn new(net: &NetClient, record: &StoreConfigRecord) -> Self {
        let base = record.base_url.as_deref().unwrap_or(API);
        Self {
            info: info_from(record, vec![ContentType::Modpack], StoreCapabilities::default()),
            api: Api::new(net, base, Vec::new()),
        }
    }

    async fn pack(&self, id: &str) -> StoreResult<Pack> {
        let pack: Pack = self.api.get(&format!("/{}", segment(id)), &[], SHORT).await?;
        if pack.id == 0 || pack.status == "error" {
            return Err(StoreError::NotFound(id.to_string()));
        }
        Ok(pack)
    }

    fn summary(&self, pack: &Pack) -> ProjectSummary {
        ProjectSummary {
            slug: pack.slug.clone(),
            summary: pack.synopsis.clone(),
            author: pack.authors.first().map(|author| author.name.clone()).unwrap_or_default(),
            icon_url: pack.art.iter().find(|art| art.kind == "square").map(|art| art.url.clone()),
            picture_url: pack.art.iter().find(|art| art.kind == "splash").map(|a| a.url.clone()),
            downloads: pack.installs,
            updated: pack.versions.iter().filter_map(|version| version.updated).max(),
            categories: pack.tags.iter().map(|tag| tag.name.clone()).collect(),
            page_url: Some(format!(
                "https://www.feed-the-beast.com/modpacks/{}-{}",
                pack.id,
                segment(&pack.slug)
            )),
            ..ProjectSummary::new(
                &self.info.id,
                pack.id.to_string(),
                &pack.name,
                ContentType::Modpack,
            )
        }
    }

    fn version_from(&self, pack_id: u32, version: &PackVersion) -> Version {
        Version {
            store_id: self.info.id.clone(),
            project_id: pack_id.to_string(),
            id: version.id.to_string(),
            name: version.name.clone(),
            channel: match version.channel.to_lowercase().as_str() {
                "alpha" => ReleaseChannel::Alpha,
                "beta" => ReleaseChannel::Beta,
                _ => ReleaseChannel::Release,
            },
            mc_versions: mc_version(&version.targets).into_iter().collect(),
            loaders: loader(&version.targets).map(|(loader, _)| loader).into_iter().collect(),
            published: version.updated,
            downloads: None,
            changelog: None,
            files: Vec::new(),
            dependencies: Vec::new(),
        }
    }
}

fn fits(query: &SearchQuery, pack: &Pack) -> bool {
    pack.versions.iter().any(|version| {
        let mc: Vec<String> = mc_version(&version.targets).into_iter().collect();
        let loader: Vec<LoaderKind> =
            loader(&version.targets).map(|(loader, _)| loader).into_iter().collect();
        query.accepts(&mc, &loader)
    })
}

fn pack_file(file: File) -> StoreResult<PackFile> {
    let folder = file.path.trim_start_matches("./").trim_matches('/');
    let path =
        if folder.is_empty() { file.name.clone() } else { format!("{folder}/{}", file.name) };
    let source = if file.url.is_empty() {
        let page = file
            .curseforge
            .as_ref()
            .ok_or_else(|| StoreError::InvalidAnswer(format!("no download for {}", file.name)))?;
        FileSource::Manual {
            page_url: format!("https://www.curseforge.com/projects/{}", page.project),
            reason: ManualReason::AuthorOptOut,
        }
    } else {
        let mut urls = vec![file.url];
        urls.extend(file.mirrors);
        FileSource::Direct { urls, headers: Vec::new() }
    };
    Ok(PackFile {
        path,
        file: VersionFile {
            file_name: file.name,
            source,
            size: file.size,
            hashes: FileHashes {
                sha1: Some(file.sha1).filter(|hash| !hash.is_empty()),
                sha512: file.hashes.sha512,
                ..FileHashes::default()
            },
            fingerprint: file.hashes.cf_murmur,
        },
        optional: file.optional,
        enabled: !file.optional,
        title: None,
        origin: file.curseforge.map(|cf| ("curseforge".to_string(), cf.project, cf.file)),
    })
}

#[async_trait]
impl StoreProvider for Ftb {
    fn info(&self) -> &StoreInfo {
        &self.info
    }

    async fn search(&self, query: &SearchQuery) -> StoreResult<SearchPage> {
        // Pack codes and links of the FTB app contain the id.
        if let Ok(id) = query.text.trim().parse::<u32>() {
            let items: Vec<_> =
                self.pack(&id.to_string()).await.iter().map(|pack| self.summary(pack)).collect();
            return Ok(SearchPage { total: items.len(), items });
        }
        // The other end of a list is only known with all of it.
        let wanted = if query.reversed { 1000 } else { query.offset + query.limit };
        let ids: Ids = if query.text.trim().is_empty() {
            let list = match query.sort {
                SortBy::Updated | SortBy::Newest => "updated",
                SortBy::Downloads | SortBy::Follows => "popular/installs",
                SortBy::Relevance => "popular/plays",
            };
            self.api.get(&format!("/{list}/{}", wanted + 1), &[], SHORT).await?
        } else {
            let term = [("term", query.text.clone())];
            self.api.get(&format!("/search/{}", (wanted + 1).max(8)), &term, SHORT).await?
        };
        let total = ids.packs.len();
        let packs: Vec<StoreResult<Pack>> = stream::iter(query.page_of(ids.packs))
            .map(|id| async move { self.pack(&id.to_string()).await })
            .buffered(PARALLEL)
            .collect()
            .await;
        let items = packs
            .into_iter()
            .flatten()
            .filter(|pack| fits(query, pack))
            .map(|pack| self.summary(&pack))
            .collect();
        Ok(SearchPage { items, total })
    }

    async fn project(&self, id: &str) -> StoreResult<ProjectDetails> {
        let pack = self.pack(id).await?;
        let mut mc_versions: Vec<String> = Vec::new();
        let mut loaders: Vec<LoaderKind> = Vec::new();
        for version in pack.versions.iter().rev() {
            if let Some(mc) = mc_version(&version.targets)
                && !mc_versions.contains(&mc)
            {
                mc_versions.push(mc);
            }
            if let Some((kind, _)) = loader(&version.targets)
                && !loaders.contains(&kind)
            {
                loaders.push(kind);
            }
        }
        let summary = self.summary(&pack);
        let mut links: Vec<(LinkKind, String)> =
            summary.page_url.iter().map(|url| (LinkKind::Page, url.clone())).collect();
        links.extend(pack.links.into_iter().filter_map(|link| {
            let name = link.name.to_lowercase();
            let kind = if name.contains("wiki") {
                LinkKind::Wiki
            } else if name.contains("issue") {
                LinkKind::Issues
            } else if name.contains("discord") {
                LinkKind::Discord
            } else {
                return None;
            };
            Some((kind, link.link))
        }));
        Ok(ProjectDetails {
            gallery: pack
                .art
                .iter()
                .filter(|art| art.kind == "splash")
                .map(|art| GalleryImage {
                    thumbnail_url: art.url.clone(),
                    url: art.url.clone(),
                    title: None,
                })
                .collect(),
            links,
            mc_versions,
            loaders,
            ..ProjectDetails::new(summary, FormattedText::Markdown(pack.description))
        })
    }

    async fn versions(
        &self,
        project_id: &str,
        content_type: ContentType,
        target: &Target,
    ) -> StoreResult<Vec<Version>> {
        let pack = self.pack(project_id).await?;
        let mut versions: Vec<Version> = pack
            .versions
            .iter()
            .map(|version| self.version_from(pack.id, version))
            .filter(|version| target.accepts(version, content_type))
            .collect();
        versions.sort_by_key(|version| std::cmp::Reverse(version.published));
        Ok(versions)
    }

    async fn changelog(
        &self,
        project_id: &str,
        version_id: &str,
    ) -> StoreResult<Option<FormattedText>> {
        let path = format!("/{}/{}/changelog", segment(project_id), segment(version_id));
        let changelog: Changelog = self.api.get(&path, &[], LONG).await?;
        let text = Some(changelog.content).filter(|text| !text.trim().is_empty());
        Ok(text.map(FormattedText::Markdown))
    }

    async fn modpack(&self, project_id: &str, version_id: &str) -> StoreResult<PackSource> {
        let pack = self.pack(project_id).await?;
        let path = format!("/{}/{}", segment(project_id), segment(version_id));
        let manifest: Manifest = self.api.get(&path, &[], SHORT).await?;
        let mc_version = mc_version(&manifest.targets).ok_or_else(|| {
            StoreError::InvalidAnswer("the pack names no Minecraft version".into())
        })?;
        let (loader, loader_version) = match loader(&manifest.targets) {
            Some((loader, version)) => (loader, Some(version)),
            None => (LoaderKind::Vanilla, None),
        };
        let files = manifest
            .files
            .into_iter()
            .filter(|file| !file.serveronly)
            .map(pack_file)
            .collect::<StoreResult<_>>()?;
        Ok(PackSource::Plan(Box::new(PackPlan {
            name: pack.name,
            version: manifest.name,
            mc_version,
            loader,
            loader_version,
            files,
            memory_mb: manifest.specs.recommended.filter(|memory| *memory > 0),
            ..PackPlan::default()
        })))
    }
}
