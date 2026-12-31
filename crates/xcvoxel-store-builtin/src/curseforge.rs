//! CurseForge Core API. Needs a key, and respects authors who only allow downloads on the website.

use std::collections::{HashMap, HashSet};

use futures_util::future::try_join_all;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use xcvoxel_core::{ContentType, LoaderKind, StoreConfigRecord, parse_rfc3339};
use xcvoxel_net::{FileHashes, NetClient};
use xcvoxel_store::{
    Category, Creator, DependencyKind, FileSource, FilterGroup, FormattedText, GalleryImage,
    LinkKind, LocalFile, ManualReason, ProjectDetails, ProjectSummary, ReleaseChannel, SearchPage,
    SearchQuery, SortBy, StoreCapabilities, StoreError, StoreInfo, StoreProvider, StoreResult,
    Target, Version, VersionDependency, VersionFile, async_trait,
};

use crate::api::{Api, info_from, or_default, parse_loader, segment};

pub(crate) const API: &str = "https://api.curseforge.com/v1";
/// Minecraft on CurseForge.
pub const GAME_ID: u32 = 432;
/// The API refuses to look further than this.
const MAX_RESULTS: usize = 10_000;
/// CurseForge sends at most this many entries at once.
const PAGE: usize = 50;
/// Files of a project that are loaded, the newest ones.
const MAX_FILES: usize = 500;

pub(crate) struct CurseForge {
    info: StoreInfo,
    api: Api,
    has_key: bool,
}

#[derive(Deserialize)]
struct Answer<T> {
    data: T,
    #[serde(default)]
    pagination: Option<Pagination>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pagination {
    total_count: usize,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Mod {
    id: u32,
    name: String,
    slug: String,
    #[serde(default, deserialize_with = "or_default")]
    summary: String,
    #[serde(default)]
    class_id: Option<u32>,
    #[serde(default, deserialize_with = "or_default")]
    links: Links,
    #[serde(default)]
    download_count: Option<f64>,
    #[serde(default, deserialize_with = "or_default")]
    categories: Vec<RawCategory>,
    #[serde(default, deserialize_with = "or_default")]
    authors: Vec<Author>,
    #[serde(default)]
    logo: Option<Asset>,
    #[serde(default, deserialize_with = "or_default")]
    screenshots: Vec<Asset>,
    #[serde(default)]
    thumbs_up_count: Option<u64>,
    #[serde(default)]
    date_created: Option<String>,
    #[serde(default)]
    date_modified: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    latest_files_indexes: Vec<FileIndex>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Links {
    #[serde(default)]
    website_url: Option<String>,
    #[serde(default)]
    wiki_url: Option<String>,
    #[serde(default)]
    issues_url: Option<String>,
    #[serde(default)]
    source_url: Option<String>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCategory {
    id: u32,
    name: String,
    #[serde(default)]
    is_class: Option<bool>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Author {
    name: String,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    avatar_url: Option<String>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Asset {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    thumbnail_url: Option<String>,
    #[serde(default)]
    url: Option<String>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileIndex {
    game_version: String,
    #[serde(default)]
    mod_loader: Option<u32>,
    #[serde(default)]
    release_type: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct File {
    id: u32,
    mod_id: u32,
    display_name: String,
    file_name: String,
    #[serde(default, deserialize_with = "or_default")]
    release_type: u32,
    #[serde(default, deserialize_with = "or_default")]
    hashes: Vec<Hash>,
    #[serde(default)]
    file_date: Option<String>,
    #[serde(default)]
    file_length: Option<u64>,
    #[serde(default)]
    download_count: Option<f64>,
    #[serde(default)]
    download_url: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    game_versions: Vec<String>,
    #[serde(default, deserialize_with = "or_default")]
    dependencies: Vec<Dependency>,
    #[serde(default)]
    file_fingerprint: Option<u32>,
}

#[derive(Deserialize)]
struct Hash {
    value: String,
    algo: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Dependency {
    mod_id: u32,
    relation_type: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fingerprints {
    #[serde(default, deserialize_with = "or_default")]
    exact_matches: Vec<Match>,
}

#[derive(Deserialize)]
struct Match {
    file: File,
}

impl CurseForge {
    pub fn new(net: &NetClient, record: &StoreConfigRecord, key: Option<String>) -> Self {
        let base = record.base_url.as_deref().unwrap_or(API);
        let has_key = key.is_some();
        let headers = key.map(|key| ("x-api-key".to_string(), key)).into_iter().collect();
        let content_types = vec![
            ContentType::Modpack,
            ContentType::Mod,
            ContentType::ResourcePack,
            ContentType::Shader,
            ContentType::DataPack,
            ContentType::World,
        ];
        let capabilities = StoreCapabilities {
            identify: true,
            lookup_by_slug: true,
            release_types: true,
            ..StoreCapabilities::default()
        };
        Self {
            info: info_from(record, content_types, capabilities),
            api: Api::new(net, base, headers),
            has_key,
        }
    }

    /// The terms of the CurseForge API do not allow to store its answers.
    async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> StoreResult<Answer<T>> {
        if !self.has_key {
            return Err(StoreError::AuthRequired);
        }
        self.api.get_uncached(path, query).await
    }

    async fn mods(&self, ids: &HashSet<u32>) -> StoreResult<HashMap<u32, Mod>> {
        let mut found = HashMap::new();
        let ids: Vec<u32> = ids.iter().copied().collect();
        for chunk in ids.chunks(500) {
            let answer: Answer<Vec<Mod>> =
                self.api.post("/mods", &json!({ "modIds": chunk })).await?;
            found.extend(answer.data.into_iter().map(|project| (project.id, project)));
        }
        Ok(found)
    }

    fn summary(&self, project: &Mod) -> ProjectSummary {
        let mut loaders: Vec<LoaderKind> = Vec::new();
        for id in project.latest_files_indexes.iter().filter_map(|index| index.mod_loader) {
            loaders.extend(loader_from_id(id).filter(|loader| !loaders.contains(loader)));
        }
        let picture = |asset: &Asset| {
            asset.thumbnail_url.clone().or(asset.url.clone()).filter(|url| !url.is_empty())
        };
        ProjectSummary {
            slug: project.slug.clone(),
            summary: project.summary.clone(),
            author: project.authors.first().map(|a| a.name.clone()).unwrap_or_default(),
            icon_url: project.logo.as_ref().and_then(picture),
            picture_url: project.screenshots.first().and_then(picture),
            downloads: project.download_count.map(|count| count.max(0.0) as u64),
            follows: project.thumbs_up_count.filter(|count| *count > 0),
            updated: project.date_modified.as_deref().and_then(parse_rfc3339),
            categories: project
                .categories
                .iter()
                .filter(|category| category.is_class != Some(true))
                .map(|category| category.name.clone())
                .collect(),
            loaders,
            page_url: project.links.website_url.clone(),
            ..ProjectSummary::new(
                &self.info.id,
                project.id.to_string(),
                &project.name,
                class_content(project.class_id),
            )
        }
    }

    /// `project` is needed for files that may only be downloaded on the website.
    fn version_from(&self, file: File, project: Option<&Mod>) -> Version {
        let hash = |algo: u32| {
            file.hashes.iter().find(|hash| hash.algo == algo).map(|hash| hash.value.to_lowercase())
        };
        let source = match file.download_url.filter(|url| !url.is_empty()) {
            Some(url) => FileSource::url(url),
            None => {
                let site = project.and_then(|project| project.links.website_url.clone());
                let page_url = match site {
                    Some(site) => format!("{}/download/{}", site.trim_end_matches('/'), file.id),
                    None => format!("https://www.curseforge.com/projects/{}", file.mod_id),
                };
                FileSource::Manual { page_url, reason: ManualReason::AuthorOptOut }
            }
        };
        Version {
            store_id: self.info.id.clone(),
            project_id: file.mod_id.to_string(),
            id: file.id.to_string(),
            name: file.display_name,
            channel: match file.release_type {
                2 => ReleaseChannel::Beta,
                3 => ReleaseChannel::Alpha,
                _ => ReleaseChannel::Release,
            },
            loaders: file.game_versions.iter().filter_map(|name| parse_loader(name)).collect(),
            mc_versions: file
                .game_versions
                .iter()
                .filter(|name| name.starts_with(|c: char| c.is_ascii_digit()))
                .cloned()
                .collect(),
            published: file.file_date.as_deref().and_then(parse_rfc3339),
            downloads: file.download_count.map(|count| count.max(0.0) as u64),
            changelog: None,
            files: vec![VersionFile {
                source,
                size: file.file_length,
                hashes: FileHashes { sha1: hash(1), md5: hash(2), ..FileHashes::default() },
                fingerprint: file.file_fingerprint,
                file_name: file.file_name,
            }],
            dependencies: file
                .dependencies
                .iter()
                .filter_map(|dep| {
                    Some(VersionDependency {
                        store_id: None,
                        project_id: Some(dep.mod_id.to_string()),
                        version_id: None,
                        kind: match dep.relation_type {
                            1 | 6 => DependencyKind::Embedded,
                            2 => DependencyKind::Optional,
                            3 => DependencyKind::Required,
                            5 => DependencyKind::Incompatible,
                            _ => return None,
                        },
                    })
                })
                .collect(),
        }
    }

    /// Convert files and look up the pages of those that have no direct link.
    async fn versions_from(&self, files: Vec<File>) -> StoreResult<Vec<Version>> {
        let blocked: HashSet<u32> =
            files.iter().filter(|f| f.download_url.is_none()).map(|f| f.mod_id).collect();
        let projects = self.mods(&blocked).await?;
        Ok(files
            .into_iter()
            .map(|file| {
                let project = projects.get(&file.mod_id);
                self.version_from(file, project)
            })
            .collect())
    }

    /// The newest files of a project, for a Minecraft version if there is one. Many old files do
    /// not say which loader they are for, and CurseForge would leave them out if it was asked for
    /// one.
    async fn files(&self, project_id: &str, mc_version: Option<&str>) -> StoreResult<Vec<File>> {
        let path = format!("/mods/{}/files", segment(project_id));
        let page = async |index: usize| {
            let mut params = vec![("index", index.to_string()), ("pageSize", PAGE.to_string())];
            params.extend(mc_version.map(|version| ("gameVersion", version.to_string())));
            self.get::<Vec<File>>(&path, &params).await
        };
        let first = page(0).await?;
        let count = first.pagination.map_or(0, |page| page.total_count).min(MAX_FILES);
        let rest = try_join_all((PAGE..count).step_by(PAGE).map(page)).await?;
        let rest = rest.into_iter().flat_map(|answer| answer.data);
        Ok(first.data.into_iter().chain(rest).collect())
    }

    async fn find(&self, id_or_slug: &str) -> StoreResult<Mod> {
        if id_or_slug.parse::<u32>().is_ok() {
            let path = format!("/mods/{id_or_slug}");
            return Ok(self.get(&path, &[]).await?.data);
        }
        let query = [("gameId", GAME_ID.to_string()), ("slug", id_or_slug.to_string())];
        let found: Vec<Mod> = self.get("/mods/search", &query).await?.data;
        // Slugs are only unique within a class. Mods are what others ask for by name.
        let index = found.iter().position(|m| class_content(m.class_id) == ContentType::Mod);
        found
            .into_iter()
            .nth(index.unwrap_or(0))
            .ok_or_else(|| StoreError::NotFound(id_or_slug.to_string()))
    }
}

fn class_id(content: ContentType) -> u32 {
    match content {
        ContentType::Mod => 6,
        ContentType::ResourcePack => 12,
        ContentType::World => 17,
        ContentType::Modpack => 4471,
        ContentType::Shader => 6552,
        ContentType::DataPack => 6945,
    }
}

fn class_content(class: Option<u32>) -> ContentType {
    match class {
        Some(12) => ContentType::ResourcePack,
        Some(17) => ContentType::World,
        Some(4471) => ContentType::Modpack,
        Some(6552) => ContentType::Shader,
        Some(6945) => ContentType::DataPack,
        _ => ContentType::Mod,
    }
}

fn loader_id(loader: LoaderKind) -> Option<u32> {
    match loader {
        LoaderKind::Forge => Some(1),
        LoaderKind::LiteLoader => Some(3),
        LoaderKind::Fabric => Some(4),
        LoaderKind::Quilt => Some(5),
        LoaderKind::NeoForge => Some(6),
        _ => None,
    }
}

fn loader_from_id(id: u32) -> Option<LoaderKind> {
    LoaderKind::ALL.into_iter().find(|loader| loader_id(*loader) == Some(id))
}

#[async_trait]
impl StoreProvider for CurseForge {
    fn info(&self) -> &StoreInfo {
        &self.info
    }

    async fn search(&self, query: &SearchQuery) -> StoreResult<SearchPage> {
        let sort = match query.sort {
            SortBy::Relevance if query.text.is_empty() => 2,
            SortBy::Relevance => 1,
            SortBy::Downloads => 6,
            SortBy::Follows => 12,
            SortBy::Updated => 3,
            SortBy::Newest => 11,
        };
        let order = if query.reversed { "asc" } else { "desc" };
        let list = |ids: Vec<u32>, most: usize| json!(ids[..ids.len().min(most)]).to_string();
        let mut params = vec![
            ("gameId", GAME_ID.to_string()),
            ("classId", class_id(query.content_type).to_string()),
            ("sortField", sort.to_string()),
            ("sortOrder", order.to_string()),
        ];
        if !query.text.is_empty() {
            params.push(("searchFilter", query.text.clone()));
        }
        if !query.mc_versions.is_empty() {
            let versions: Vec<_> = query.mc_versions.iter().take(4).collect();
            params.push(("gameVersions", json!(versions).to_string()));
        }
        let loaders: Vec<u32> = query.loaders.iter().filter_map(|l| loader_id(*l)).collect();
        if matches!(query.content_type, ContentType::Mod | ContentType::Modpack) {
            if !query.loaders.is_empty() && loaders.is_empty() {
                // CurseForge does not know this loader at all.
                return Ok(SearchPage::default());
            }
            if !loaders.is_empty() {
                params.push(("modLoaderTypes", list(loaders, 5)));
            }
        }
        if !query.filters.is_empty() {
            let ids = query.filters.iter().filter_map(|id| id.parse().ok()).collect();
            params.push(("categoryIds", list(ids, 10)));
        }
        let mut found = SearchPage::default();
        // Some projects may be left out below. The next page still goes on behind this one.
        let mut fetched = 0;
        while fetched < query.limit {
            let offset = query.offset + fetched;
            let limit =
                (query.limit - fetched).min(PAGE).min(MAX_RESULTS - offset.min(MAX_RESULTS));
            if limit == 0 {
                break;
            }
            let mut params = params.clone();
            params.extend([("index", offset.to_string()), ("pageSize", limit.to_string())]);
            let answer: Answer<Vec<Mod>> = self.get("/mods/search", &params).await?;
            found.total = answer.pagination.map_or(answer.data.len(), |page| page.total_count);
            for project in &answer.data {
                if !query.release_types.is_empty() && !project.latest_files_indexes.is_empty() {
                    let matches_channel = project.latest_files_indexes.iter().any(|idx| {
                        let ch = match idx.release_type.unwrap_or(1) {
                            1 => ReleaseChannel::Release,
                            2 => ReleaseChannel::Beta,
                            _ => ReleaseChannel::Alpha,
                        };
                        query.release_types.contains(&ch)
                    });
                    if !matches_channel {
                        continue;
                    }
                }
                found.items.push(self.summary(project));
            }
            fetched += answer.data.len();
            if answer.data.len() < limit {
                break;
            }
        }
        found.total = found.total.min(MAX_RESULTS);
        Ok(found)
    }

    async fn project(&self, id: &str) -> StoreResult<ProjectDetails> {
        let project = self.find(id).await?;
        let body: Answer<String> =
            self.get(&format!("/mods/{}/description", project.id), &[]).await?;
        let links = &project.links;
        let mut mc_versions: Vec<String> = Vec::new();
        let mut loaders: Vec<LoaderKind> = Vec::new();
        for index in &project.latest_files_indexes {
            if !mc_versions.contains(&index.game_version) {
                mc_versions.push(index.game_version.clone());
            }
            if let Some(loader) = index.mod_loader.and_then(loader_from_id)
                && !loaders.contains(&loader)
            {
                loaders.push(loader);
            }
        }
        let creator = |author: &Author| Creator {
            name: author.name.clone(),
            role: String::new(),
            picture_url: author.avatar_url.clone().filter(|url| !url.is_empty()),
            page_url: author.url.clone().filter(|url| !url.is_empty()),
        };
        Ok(ProjectDetails {
            gallery: project
                .screenshots
                .iter()
                .filter_map(|image| {
                    let url = image.url.clone()?;
                    Some(GalleryImage {
                        thumbnail_url: image.thumbnail_url.clone().unwrap_or_else(|| url.clone()),
                        url,
                        title: image.title.clone().filter(|title| !title.is_empty()),
                    })
                })
                .collect(),
            links: [
                (LinkKind::Page, &links.website_url),
                (LinkKind::Source, &links.source_url),
                (LinkKind::Issues, &links.issues_url),
                (LinkKind::Wiki, &links.wiki_url),
            ]
            .into_iter()
            .filter_map(|(kind, url)| Some((kind, url.clone().filter(|url| !url.is_empty())?)))
            .collect(),
            mc_versions,
            loaders,
            published: project.date_created.as_deref().and_then(parse_rfc3339),
            creators: project.authors.iter().map(creator).collect(),
            ..ProjectDetails::new(self.summary(&project), FormattedText::Html(body.data))
        })
    }

    async fn versions(
        &self,
        project_id: &str,
        content_type: ContentType,
        target: &Target,
    ) -> StoreResult<Vec<Version>> {
        let mut mc_versions: Vec<_> = target.all_mc_versions().into_iter().map(Some).collect();
        if mc_versions.is_empty() {
            mc_versions.push(None);
        }
        let fetches = mc_versions.into_iter().map(|version| self.files(project_id, version));
        let mut files: Vec<File> = try_join_all(fetches).await?.into_iter().flatten().collect();
        let mut seen = HashSet::new();
        files.retain(|file| seen.insert(file.id));
        let mut versions = self.versions_from(files).await?;
        versions.retain(|version| target.accepts(version, content_type));
        versions.sort_by_key(|version| std::cmp::Reverse(version.published));
        Ok(versions)
    }

    async fn version(
        &self,
        project_id: &str,
        _content_type: ContentType,
        version_id: &str,
    ) -> StoreResult<Version> {
        let ids = [(project_id.to_string(), version_id.to_string())];
        let found = self.versions_by_id(&ids).await?;
        found
            .into_iter()
            .next()
            .map(|(_, version)| version)
            .ok_or_else(|| StoreError::NotFound(version_id.to_string()))
    }

    async fn versions_by_id(
        &self,
        ids: &[(String, String)],
    ) -> StoreResult<Vec<(ProjectSummary, Version)>> {
        if !self.has_key {
            return Err(StoreError::AuthRequired);
        }
        let file_ids: Vec<u32> = ids.iter().filter_map(|(_, id)| id.parse().ok()).collect();
        let mut files = Vec::with_capacity(file_ids.len());
        for chunk in file_ids.chunks(500) {
            let answer: Answer<Vec<File>> =
                self.api.post("/mods/files", &json!({ "fileIds": chunk })).await?;
            files.extend(answer.data);
        }
        let projects = self.mods(&files.iter().map(|file| file.mod_id).collect()).await?;
        Ok(files
            .into_iter()
            .filter_map(|file| {
                let project = projects.get(&file.mod_id)?;
                Some((self.summary(project), self.version_from(file, Some(project))))
            })
            .collect())
    }

    async fn filters(&self, content_type: ContentType) -> StoreResult<Vec<FilterGroup>> {
        let params =
            [("gameId", GAME_ID.to_string()), ("classId", class_id(content_type).to_string())];
        let answer: Answer<Vec<RawCategory>> = self.get("/categories", &params).await?;
        let mut categories: Vec<Category> = answer
            .data
            .into_iter()
            .filter(|category| category.is_class != Some(true))
            .map(|category| Category { id: category.id.to_string(), name: category.name })
            .collect();
        categories.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(FilterGroup::categories(categories))
    }

    async fn changelog(
        &self,
        project_id: &str,
        version_id: &str,
    ) -> StoreResult<Option<FormattedText>> {
        let path = format!("/mods/{}/files/{}/changelog", segment(project_id), segment(version_id));
        let answer: Answer<String> = self.get(&path, &[]).await?;
        Ok(Some(answer.data).filter(|text| !text.trim().is_empty()).map(FormattedText::Html))
    }

    async fn identify(&self, files: &[LocalFile]) -> StoreResult<HashMap<usize, Version>> {
        if !self.has_key {
            return Err(StoreError::AuthRequired);
        }
        let prints: Vec<u32> = files.iter().map(|file| file.fingerprint).collect();
        let answer: Answer<Fingerprints> = self
            .api
            .post(&format!("/fingerprints/{GAME_ID}"), &json!({ "fingerprints": prints }))
            .await?;
        let matched = answer.data.exact_matches.into_iter().map(|found| found.file).collect();
        let mut by_print: HashMap<u32, Version> = self
            .versions_from(matched)
            .await?
            .into_iter()
            .filter_map(|version| Some((version.files.first()?.fingerprint?, version)))
            .collect();
        Ok(files
            .iter()
            .enumerate()
            .filter_map(|(index, file)| Some((index, by_print.remove(&file.fingerprint)?)))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{body_json, header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    use xcvoxel_core::{StoreKind, StoreTrustTier};

    use super::*;

    fn store(server: &MockServer, key: Option<&str>) -> CurseForge {
        let record = StoreConfigRecord {
            id: "curseforge".into(),
            name: "CurseForge".into(),
            kind: StoreKind::BuiltinCurseForge,
            base_url: Some(server.uri()),
            enabled: true,
            priority: 1,
            trust_tier: StoreTrustTier::BuiltIn,
            accent_color: String::new(),
            config_json: String::new(),
            created_at: 0,
        };
        let net = NetClient::new(None, false).expect("client");
        CurseForge::new(&net, &record, key.map(str::to_string))
    }

    fn project() -> serde_json::Value {
        json!({ "id": 238222, "name": "JEI", "slug": "jei", "classId": 6, "downloadCount": 5.0,
            "links": { "websiteUrl": "https://www.curseforge.com/minecraft/mc-mods/jei",
                "wikiUrl": null, "issuesUrl": "", "sourceUrl": null },
            "authors": [{ "id": 1, "name": "mezz" }], "logo": null,
            "categories": [{ "id": 423, "name": "Map and Information", "isClass": false }] })
    }

    fn file(id: u32, url: Option<&str>, loader: &str) -> serde_json::Value {
        json!({ "id": id, "modId": 238222, "displayName": format!("jei {id}"),
            "fileName": format!("jei-{id}.jar"), "releaseType": 1, "fileLength": 10,
            "fileDate": format!("2026-01-01T00:00:{:02}.5Z", id % 60), "downloadUrl": url,
            "hashes": [{ "value": "AB", "algo": 1 }, { "value": "CD", "algo": 2 }],
            "gameVersions": ["1.21.1", loader, "Client"], "fileFingerprint": 77,
            "dependencies": [{ "modId": 9, "relationType": 3 }, { "modId": 8, "relationType": 4 }] })
    }

    #[tokio::test]
    async fn files_without_link_lead_to_the_website() {
        let server = MockServer::start().await;
        let files = json!({ "data": [file(1, Some("https://e.org/a.jar"), "Forge"),
            file(2, None, "Forge"), file(3, None, "Fabric")] });
        Mock::given(method("GET"))
            .and(path("/mods/238222/files"))
            .and(header("x-api-key", "k"))
            .and(query_param("gameVersion", "1.21.1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(files))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/mods"))
            .and(body_json(json!({ "modIds": [238222] })))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": [project()] })))
            .mount(&server)
            .await;
        let store = store(&server, Some("k"));
        let target = Target::new("1.21.1", LoaderKind::Forge);
        let versions = store.versions("238222", ContentType::Mod, &target).await.expect("versions");
        let ids: Vec<&str> = versions.iter().map(|version| version.id.as_str()).collect();
        assert_eq!(ids, ["2", "1"], "newest first, without other loaders");
        assert_eq!(
            versions[0].files[0].source,
            FileSource::Manual {
                page_url: "https://www.curseforge.com/minecraft/mc-mods/jei/download/2".into(),
                reason: ManualReason::AuthorOptOut,
            }
        );
        assert_eq!(versions[1].files[0].source, FileSource::url("https://e.org/a.jar"));
        assert_eq!(versions[1].files[0].hashes.sha1.as_deref(), Some("ab"));
        assert_eq!(versions[1].dependencies.len(), 1);
        assert_eq!(versions[1].mc_versions, ["1.21.1"]);
    }

    #[tokio::test]
    async fn all_pages_of_files_are_loaded() {
        let server = MockServer::start().await;
        for index in [0, 50, 100] {
            let files: Vec<_> = (index..(index + 50).min(120))
                .map(|id| file(id, Some("https://e.org/a.jar"), "Forge"))
                .collect();
            let answer = json!({ "data": files, "pagination": { "totalCount": 120 } });
            Mock::given(path("/mods/238222/files"))
                .and(query_param("index", index.to_string()))
                .respond_with(ResponseTemplate::new(200).set_body_json(answer))
                .mount(&server)
                .await;
        }
        Mock::given(path("/mods"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": [] })))
            .mount(&server)
            .await;
        let versions = store(&server, Some("k"))
            .versions("238222", ContentType::Mod, &Target::default())
            .await
            .expect("versions");
        assert_eq!(versions.len(), 120);
    }

    #[tokio::test]
    async fn release_types_do_not_repeat_the_same_page() {
        let server = MockServer::start().await;
        let project = |id: u32| {
            let mut project = project();
            project["id"] = json!(id);
            // Every tenth has a release, the others only betas.
            let release_type = if id.is_multiple_of(10) { 1 } else { 2 };
            project["latestFilesIndexes"] =
                json!([{ "gameVersion": "1.21.1", "releaseType": release_type }]);
            project
        };
        for (index, count) in [(100, 50), (150, 10)] {
            let page: Vec<_> = (index..index + count).map(project).collect();
            let answer = json!({ "data": page, "pagination": { "totalCount": 5000 } });
            Mock::given(path("/mods/search"))
                .and(query_param("index", index.to_string()))
                .and(query_param("pageSize", count.to_string()))
                .respond_with(ResponseTemplate::new(200).set_body_json(answer))
                .expect(1)
                .mount(&server)
                .await;
        }
        let query = SearchQuery {
            release_types: vec![ReleaseChannel::Release],
            offset: 100,
            limit: 60,
            ..SearchQuery::new(ContentType::Mod)
        };
        let page = store(&server, Some("k")).search(&query).await.expect("search");
        let ids: Vec<&str> = page.items.iter().map(|project| project.id.as_str()).collect();
        assert_eq!(ids, ["100", "110", "120", "130", "140", "150"]);
    }

    #[tokio::test]
    async fn searches_with_filters_and_identifies_files() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/mods/search"))
            .and(query_param("classId", "6"))
            .and(query_param("modLoaderTypes", "[5,4]"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({ "data": [project()], "pagination": { "totalCount": 99999 } }),
            ))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/fingerprints/432"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "data": {
                "exactMatches": [{ "id": 1, "file": file(1, Some("https://e.org/a.jar"), "Forge") }] } })))
            .mount(&server)
            .await;
        let with_key = store(&server, Some("k"));
        let query = SearchQuery {
            loaders: LoaderKind::Quilt.compatible_mod_loaders().to_vec(),
            ..SearchQuery::new(ContentType::Mod)
        };
        let page = with_key.search(&query).await.expect("search");
        assert_eq!((page.total, page.items[0].author.as_str()), (MAX_RESULTS, "mezz"));
        let unknown = SearchQuery { loaders: vec![LoaderKind::Babric], ..query.clone() };
        assert_eq!(with_key.search(&unknown).await.expect("search").total, 0);

        let local = |fingerprint| LocalFile {
            path: "a.jar".into(),
            sha1: String::new(),
            sha256: String::new(),
            sha512: String::new(),
            fingerprint,
        };
        let found = with_key.identify(&[local(1), local(77)]).await.expect("identify");
        assert_eq!(found.len(), 1);
        assert_eq!(found[&1].id, "1");

        let without = store(&server, None).search(&query).await;
        assert!(matches!(without, Err(StoreError::AuthRequired)));
    }
}
