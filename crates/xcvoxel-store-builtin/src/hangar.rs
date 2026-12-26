//! Server plugins from PaperMC's Hangar.

use std::collections::BTreeMap;

use serde::Deserialize;
use xcvoxel_core::{ContentType, StoreConfigRecord, parse_rfc3339};
use xcvoxel_net::{FileHashes, NetClient};
use xcvoxel_store::{
    Category, FileSource, FilterGroup, FormattedText, LinkKind, ProjectDetails, ProjectSummary,
    ReleaseChannel, SearchPage, SearchQuery, SortBy, StoreCapabilities, StoreInfo, StoreProvider,
    StoreResult, Target, Version, VersionFile, async_trait,
};

use crate::api::{Api, SHORT, info_from, or_default, segment};
use crate::modrinth::title_case;

const API: &str = "https://hangar.papermc.io/api/v1";
const SITE: &str = "https://hangar.papermc.io";
const PLATFORM: &str = "PAPER";
const CATEGORIES: [&str; 10] = [
    "admin_tools",
    "chat",
    "dev_tools",
    "economy",
    "gameplay",
    "games",
    "misc",
    "protection",
    "role_playing",
    "world_management",
];

pub(crate) struct Hangar {
    info: StoreInfo,
    api: Api,
}

#[derive(Deserialize)]
struct Page<T> {
    pagination: Pagination,
    result: Vec<T>,
}

#[derive(Deserialize)]
struct Pagination {
    count: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Project {
    name: String,
    namespace: Namespace,
    #[serde(default, deserialize_with = "or_default")]
    description: String,
    #[serde(default, deserialize_with = "or_default")]
    category: String,
    #[serde(default)]
    avatar_url: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    last_updated: Option<String>,
    stats: Stats,
    #[serde(default, deserialize_with = "or_default")]
    settings: Settings,
    #[serde(default, deserialize_with = "or_default")]
    supported_platforms: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize)]
struct Namespace {
    owner: String,
    slug: String,
}

#[derive(Deserialize)]
struct Stats {
    downloads: u64,
}

#[derive(Default, Deserialize)]
struct Settings {
    #[serde(default, deserialize_with = "or_default")]
    links: Vec<LinkGroup>,
    #[serde(default)]
    license: Option<License>,
}

#[derive(Deserialize)]
struct LinkGroup {
    #[serde(default, deserialize_with = "or_default")]
    links: Vec<Link>,
}

#[derive(Deserialize)]
struct Link {
    name: String,
    #[serde(default)]
    url: Option<String>,
}

#[derive(Deserialize)]
struct License {
    #[serde(default)]
    name: Option<String>,
    #[serde(default, rename = "type")]
    kind: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawVersion {
    name: String,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    description: Option<String>,
    channel: Channel,
    #[serde(default)]
    stats: Option<VersionStats>,
    #[serde(default, deserialize_with = "or_default")]
    downloads: BTreeMap<String, Download>,
    #[serde(default, deserialize_with = "or_default")]
    platform_dependencies: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VersionStats {
    total_downloads: u64,
}

#[derive(Deserialize)]
struct Channel {
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Download {
    #[serde(default)]
    file_info: Option<FileInfo>,
    #[serde(default)]
    external_url: Option<String>,
    #[serde(default)]
    download_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileInfo {
    name: String,
    size_bytes: u64,
    sha256_hash: String,
}

impl Hangar {
    pub fn new(net: &NetClient, record: &StoreConfigRecord) -> Self {
        let base = record.base_url.as_deref().unwrap_or(API);
        Self {
            info: info_from(record, vec![ContentType::Plugin], StoreCapabilities::default()),
            api: Api::new(net, base, Vec::new()),
        }
    }

    fn summary(&self, project: &Project) -> ProjectSummary {
        let Namespace { owner, slug } = &project.namespace;
        ProjectSummary {
            summary: project.description.clone(),
            author: owner.clone(),
            icon_url: project.avatar_url.clone().filter(|url| !url.is_empty()),
            downloads: Some(project.stats.downloads),
            updated: project.last_updated.as_deref().and_then(parse_rfc3339),
            categories: vec![title_case(&project.category)],
            page_url: Some(format!("{SITE}/{}/{}", segment(owner), segment(slug))),
            ..ProjectSummary::new(&self.info.id, slug, &project.name, ContentType::Plugin)
        }
    }

    fn version_from(&self, project_id: &str, mut raw: RawVersion) -> Version {
        let files = raw
            .downloads
            .remove(PLATFORM)
            .and_then(|download| {
                let file = match (download.file_info, download.download_url) {
                    (Some(info), Some(url)) => VersionFile {
                        file_name: info.name,
                        source: FileSource::url(url),
                        size: Some(info.size_bytes),
                        hashes: FileHashes {
                            sha256: Some(info.sha256_hash),
                            ..FileHashes::default()
                        },
                        fingerprint: None,
                    },
                    // Hosted somewhere else, often behind a page.
                    _ => VersionFile {
                        file_name: format!("{project_id}-{}.jar", raw.name),
                        source: FileSource::Manual {
                            page_url: download.external_url?,
                            reason: xcvoxel_store::ManualReason::AuthorOptOut,
                        },
                        size: None,
                        hashes: FileHashes::default(),
                        fingerprint: None,
                    },
                };
                Some(file)
            })
            .into_iter()
            .collect();
        let channel = raw.channel.name.to_lowercase();
        Version {
            store_id: self.info.id.clone(),
            project_id: project_id.to_string(),
            id: raw.name.clone(),
            name: raw.name,
            channel: if channel.contains("alpha") || channel.contains("snapshot") {
                ReleaseChannel::Alpha
            } else if channel.contains("beta") {
                ReleaseChannel::Beta
            } else {
                ReleaseChannel::Release
            },
            mc_versions: raw.platform_dependencies.remove(PLATFORM).unwrap_or_default(),
            loaders: Vec::new(),
            published: raw.created_at.as_deref().and_then(parse_rfc3339),
            downloads: raw.stats.map(|stats| stats.total_downloads),
            changelog: raw.description.filter(|text| !text.trim().is_empty()),
            files,
            dependencies: Vec::new(),
        }
    }
}

#[async_trait]
impl StoreProvider for Hangar {
    fn info(&self) -> &StoreInfo {
        &self.info
    }

    async fn search(&self, query: &SearchQuery) -> StoreResult<SearchPage> {
        let sort = match query.sort {
            SortBy::Relevance | SortBy::Downloads => "downloads",
            SortBy::Follows => "stars",
            SortBy::Updated => "updated",
            SortBy::Newest => "newest",
        };
        let direction = if query.reversed { "" } else { "-" };
        let mut params = vec![
            ("platform", PLATFORM.to_string()),
            ("limit", query.limit.min(25).to_string()),
            ("offset", query.offset.to_string()),
            ("sort", format!("{direction}{sort}")),
        ];
        if !query.text.trim().is_empty() {
            params.push(("query", query.text.clone()));
        }
        params.extend(query.mc_versions.iter().map(|version| ("version", version.clone())));
        params.extend(query.filters.iter().map(|id| ("category", id.clone())));
        let page: Page<Project> = self.api.get("/projects", &params, SHORT).await?;
        Ok(SearchPage {
            items: page.result.iter().map(|project| self.summary(project)).collect(),
            total: page.pagination.count,
        })
    }

    async fn project(&self, id: &str) -> StoreResult<ProjectDetails> {
        let path = format!("/projects/{}", segment(id));
        let page_path = format!("/pages/main/{}", segment(id));
        let (project, body) = futures_util::join!(
            self.api.get::<Project>(&path, &[], SHORT),
            self.api.get_bytes(&page_path, SHORT),
        );
        let project = project?;
        let summary = self.summary(&project);
        let mut links: Vec<(LinkKind, String)> =
            summary.page_url.iter().map(|url| (LinkKind::Page, url.clone())).collect();
        for link in project.settings.links.into_iter().flat_map(|group| group.links) {
            let name = link.name.to_lowercase();
            let kind = if name.contains("source") {
                LinkKind::Source
            } else if name.contains("issue") {
                LinkKind::Issues
            } else if name.contains("wiki") {
                LinkKind::Wiki
            } else if name.contains("discord") {
                LinkKind::Discord
            } else {
                continue;
            };
            if let Some(url) = link.url
                && links.iter().all(|(known, _)| *known != kind)
            {
                links.push((kind, url));
            }
        }
        let license = project.settings.license.and_then(|l| l.name.or(l.kind));
        let body = String::from_utf8_lossy(&body.unwrap_or_default()).into_owned();
        Ok(ProjectDetails {
            links,
            license: license.filter(|name| !name.is_empty()),
            mc_versions: project.supported_platforms.get(PLATFORM).cloned().unwrap_or_default(),
            published: project.created_at.as_deref().and_then(parse_rfc3339),
            ..ProjectDetails::new(summary, FormattedText::Markdown(body))
        })
    }

    async fn versions(
        &self,
        project_id: &str,
        content_type: ContentType,
        target: &Target,
    ) -> StoreResult<Vec<Version>> {
        let mut params = vec![("limit", "25".to_string()), ("platform", PLATFORM.to_string())];
        if let Some(version) = &target.mc_version {
            params.push(("platformVersion", version.clone()));
        }
        let path = format!("/projects/{}/versions", segment(project_id));
        let page: Page<RawVersion> = self.api.get(&path, &params, SHORT).await?;
        Ok(page
            .result
            .into_iter()
            .map(|raw| self.version_from(project_id, raw))
            .filter(|version| !version.files.is_empty() && target.accepts(version, content_type))
            .collect())
    }

    async fn filters(&self, _content_type: ContentType) -> StoreResult<Vec<FilterGroup>> {
        let category = |id: &&str| Category { id: id.to_string(), name: title_case(id) };
        Ok(FilterGroup::categories(CATEGORIES.iter().map(category).collect()))
    }
}
