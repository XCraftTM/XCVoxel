//! Modrinth, and every self-hosted server that speaks the same API.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::json;
use xcvoxel_core::{ContentType, LoaderKind, StoreConfigRecord, StoreKind, parse_rfc3339};
use xcvoxel_net::{FileHashes, Headers, NetClient};
use xcvoxel_store::{
    Category, Creator, DependencyKind, FilterGroup, FilterKind, FormattedText, GalleryImage,
    LinkKind, LocalFile, ProjectDetails, ProjectSummary, ReleaseChannel, SearchPage, SearchQuery,
    Side, StoreCapabilities, StoreInfo, StoreProvider, StoreResult, Target, Version,
    VersionDependency, VersionFile, async_trait,
};

use crate::api::{Api, LONG, SHORT, info_from, or_default, parse_loader, segment};

pub(crate) const API: &str = "https://api.modrinth.com/v2";
/// Asked for at once. The ids are part of the address, which must not get too long.
const MAX_IDS: usize = 100;

pub(crate) struct Modrinth {
    info: StoreInfo,
    api: Api,
    /// Website for project links. Only known for Modrinth itself.
    site: Option<&'static str>,
}

#[derive(Deserialize)]
struct SearchAnswer {
    hits: Vec<Hit>,
    total_hits: usize,
}

#[derive(Deserialize)]
struct Hit {
    project_id: String,
    #[serde(default)]
    slug: Option<String>,
    title: String,
    #[serde(default, deserialize_with = "or_default")]
    description: String,
    #[serde(default, deserialize_with = "or_default")]
    author: String,
    #[serde(default)]
    organization: Option<String>,
    #[serde(default)]
    icon_url: Option<String>,
    #[serde(default)]
    downloads: Option<u64>,
    #[serde(default)]
    follows: Option<u64>,
    #[serde(default)]
    date_modified: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    categories: Vec<String>,
    #[serde(default, deserialize_with = "or_default")]
    display_categories: Vec<String>,
    #[serde(default, deserialize_with = "or_default")]
    client_side: String,
    #[serde(default, deserialize_with = "or_default")]
    server_side: String,
    #[serde(default, deserialize_with = "or_default")]
    gallery: Vec<String>,
    #[serde(default)]
    featured_gallery: Option<String>,
}

#[derive(Deserialize)]
struct Project {
    id: String,
    #[serde(default)]
    slug: Option<String>,
    project_type: String,
    title: String,
    #[serde(default, deserialize_with = "or_default")]
    description: String,
    #[serde(default, deserialize_with = "or_default")]
    body: String,
    #[serde(default)]
    icon_url: Option<String>,
    #[serde(default)]
    downloads: Option<u64>,
    #[serde(default)]
    followers: Option<u64>,
    #[serde(default, deserialize_with = "or_default")]
    client_side: String,
    #[serde(default, deserialize_with = "or_default")]
    server_side: String,
    #[serde(default)]
    published: Option<String>,
    #[serde(default)]
    updated: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    categories: Vec<String>,
    #[serde(default, deserialize_with = "or_default")]
    loaders: Vec<String>,
    #[serde(default, deserialize_with = "or_default")]
    game_versions: Vec<String>,
    #[serde(default)]
    license: Option<License>,
    #[serde(default, deserialize_with = "or_default")]
    gallery: Vec<Image>,
    #[serde(default)]
    source_url: Option<String>,
    #[serde(default)]
    issues_url: Option<String>,
    #[serde(default)]
    wiki_url: Option<String>,
    #[serde(default)]
    discord_url: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    donation_urls: Vec<Donation>,
}

#[derive(Deserialize)]
struct License {
    #[serde(default, deserialize_with = "or_default")]
    id: String,
    #[serde(default, deserialize_with = "or_default")]
    name: String,
}

#[derive(Deserialize)]
struct Donation {
    url: String,
}

#[derive(Deserialize)]
struct Image {
    url: String,
    #[serde(default)]
    raw_url: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    featured: bool,
    #[serde(default, deserialize_with = "or_default")]
    ordering: i64,
}

#[derive(Deserialize)]
struct Member {
    #[serde(default, deserialize_with = "or_default")]
    ordering: i64,
    #[serde(default, deserialize_with = "or_default")]
    role: String,
    #[serde(default, deserialize_with = "or_default")]
    is_owner: bool,
    user: User,
}

#[derive(Deserialize)]
struct User {
    username: String,
    #[serde(default)]
    avatar_url: Option<String>,
}

#[derive(Deserialize)]
struct RawVersion {
    id: String,
    project_id: String,
    #[serde(default, deserialize_with = "or_default")]
    version_number: String,
    #[serde(default, deserialize_with = "or_default")]
    version_type: String,
    #[serde(default)]
    changelog: Option<String>,
    #[serde(default)]
    date_published: Option<String>,
    #[serde(default)]
    downloads: Option<u64>,
    #[serde(default, deserialize_with = "or_default")]
    game_versions: Vec<String>,
    #[serde(default, deserialize_with = "or_default")]
    loaders: Vec<String>,
    #[serde(default, deserialize_with = "or_default")]
    files: Vec<RawFile>,
    #[serde(default, deserialize_with = "or_default")]
    dependencies: Vec<RawDependency>,
}

#[derive(Deserialize)]
struct RawFile {
    url: String,
    filename: String,
    #[serde(default, deserialize_with = "or_default")]
    primary: bool,
    #[serde(default)]
    size: Option<u64>,
    #[serde(default, deserialize_with = "or_default")]
    hashes: RawHashes,
}

#[derive(Default, Deserialize)]
struct RawHashes {
    #[serde(default)]
    sha1: Option<String>,
    #[serde(default)]
    sha512: Option<String>,
}

#[derive(Deserialize)]
struct RawDependency {
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    version_id: Option<String>,
    dependency_type: String,
}

#[derive(Deserialize)]
struct CategoryTag {
    name: String,
    project_type: String,
    #[serde(default, deserialize_with = "or_default")]
    header: String,
}

impl Modrinth {
    pub fn new(net: &NetClient, record: &StoreConfigRecord, headers: Headers) -> Self {
        let base = record.base_url.as_deref().unwrap_or(API);
        let official = record.kind == StoreKind::BuiltinModrinth;
        let content_types = vec![
            ContentType::Modpack,
            ContentType::Mod,
            ContentType::ResourcePack,
            ContentType::Shader,
            ContentType::DataPack,
        ];
        let capabilities = StoreCapabilities {
            identify: true,
            batch_updates: true,
            lookup_by_slug: true,
            fine_search: official,
            release_types: false,
        };
        Self {
            info: info_from(record, content_types, capabilities),
            api: Api::new(net, base, headers),
            site: official.then_some("https://modrinth.com"),
        }
    }

    fn summary(&self, project: &Project) -> ProjectSummary {
        let slug = project.slug.as_ref().unwrap_or(&project.id);
        let content = content_type(&project.project_type, &project.loaders);
        ProjectSummary {
            page_url: self.page_url(slug),
            slug: slug.clone(),
            summary: project.description.clone(),
            icon_url: project.icon_url.clone().filter(|url| !url.is_empty()),
            downloads: project.downloads,
            follows: project.followers,
            updated: project.updated.as_deref().and_then(parse_rfc3339),
            categories: only_categories(project.categories.clone()),
            loaders: project.loaders.iter().filter_map(|name| parse_loader(name)).collect(),
            side: side(&project.client_side, &project.server_side),
            ..ProjectSummary::new(&self.info.id, &project.id, &project.title, content)
        }
    }

    fn page_url(&self, slug: &str) -> Option<String> {
        self.site.map(|site| format!("{site}/project/{}", segment(slug)))
    }

    fn version_from(&self, raw: RawVersion) -> Version {
        let mut files = raw.files;
        files.sort_by_key(|file| !file.primary);
        Version {
            store_id: self.info.id.clone(),
            project_id: raw.project_id,
            id: raw.id,
            name: raw.version_number,
            channel: match raw.version_type.as_str() {
                "alpha" => ReleaseChannel::Alpha,
                "beta" => ReleaseChannel::Beta,
                _ => ReleaseChannel::Release,
            },
            mc_versions: raw.game_versions,
            loaders: raw.loaders.iter().filter_map(|name| parse_loader(name)).collect(),
            published: raw.date_published.as_deref().and_then(parse_rfc3339),
            downloads: raw.downloads,
            changelog: raw.changelog,
            files: files
                .into_iter()
                .map(|file| VersionFile {
                    file_name: file.filename,
                    source: self.api.file_source(&file.url),
                    size: file.size,
                    hashes: FileHashes {
                        sha1: file.hashes.sha1,
                        sha512: file.hashes.sha512,
                        ..FileHashes::default()
                    },
                    fingerprint: None,
                })
                .collect(),
            dependencies: raw
                .dependencies
                .into_iter()
                .filter_map(|dep| {
                    Some(VersionDependency {
                        store_id: None,
                        project_id: dep.project_id,
                        version_id: dep.version_id,
                        kind: match dep.dependency_type.as_str() {
                            "required" => DependencyKind::Required,
                            "optional" => DependencyKind::Optional,
                            "incompatible" => DependencyKind::Incompatible,
                            "embedded" => DependencyKind::Embedded,
                            _ => return None,
                        },
                    })
                })
                .collect(),
        }
    }

    async fn find(
        &self,
        query: &SearchQuery,
        offset: usize,
        limit: usize,
    ) -> StoreResult<SearchAnswer> {
        let params = [
            ("query", query.text.clone()),
            ("facets", facets(query)),
            ("index", query.sort.as_str().to_string()),
            ("offset", offset.to_string()),
            ("limit", limit.to_string()),
        ];
        self.api.get("/search", &params, SHORT).await
    }

    /// Ask one of the endpoints that take a list of checksums.
    async fn by_hash(
        &self,
        path: &str,
        files: &[LocalFile],
        mut body: serde_json::Value,
    ) -> StoreResult<HashMap<usize, Version>> {
        if files.is_empty() {
            return Ok(HashMap::new());
        }
        let hashes: Vec<&str> = files.iter().map(|file| file.sha512.as_str()).collect();
        body["hashes"] = json!(hashes);
        body["algorithm"] = json!("sha512");
        let answer: HashMap<String, RawVersion> = self.api.post(path, &body).await?;
        let mut versions: HashMap<String, Version> =
            answer.into_iter().map(|(hash, raw)| (hash, self.version_from(raw))).collect();
        Ok(files
            .iter()
            .enumerate()
            .filter_map(|(index, file)| Some((index, versions.remove(&file.sha512)?)))
            .collect())
    }
}

fn project_type(content: ContentType) -> &'static str {
    match content {
        ContentType::Modpack => "modpack",
        ContentType::ResourcePack => "resourcepack",
        ContentType::Shader => "shader",
        ContentType::DataPack => "datapack",
        ContentType::Mod | ContentType::World => "mod",
    }
}

fn content_type(project_type: &str, loaders: &[String]) -> ContentType {
    match project_type {
        "modpack" => ContentType::Modpack,
        "resourcepack" => ContentType::ResourcePack,
        "shader" => ContentType::Shader,
        "datapack" => ContentType::DataPack,
        // Data packs also appear as "mod"; the loaders tell them apart.
        _ if loaders.is_empty() || loaders.iter().any(|name| parse_loader(name).is_some()) => {
            ContentType::Mod
        }
        _ if loaders.iter().any(|name| name == "datapack") => ContentType::DataPack,
        _ => ContentType::Mod,
    }
}

/// Servers that take plugins. Some mods are plugins as well.
const PLUGIN_LOADERS: [&str; 6] = ["paper", "spigot", "bukkit", "purpur", "folia", "velocity"];

fn loader_name(loader: LoaderKind) -> &'static str {
    match loader {
        LoaderKind::LegacyFabric => "legacy-fabric",
        other => other.as_str(),
    }
}

/// The `loaders` filter for a kind of content, if there is one.
fn loader_filter(content: ContentType, loaders: &[LoaderKind]) -> Option<Vec<&'static str>> {
    match content {
        ContentType::Mod | ContentType::Modpack if !loaders.is_empty() => {
            Some(loaders.iter().map(|loader| loader_name(*loader)).collect())
        }
        ContentType::DataPack => Some(vec!["datapack"]),
        _ => None,
    }
}

/// Where a project has to be installed. Both sides are `required`, `optional` or `unsupported`.
fn side(client: &str, server: &str) -> Option<Side> {
    match (client, server) {
        ("required", "required") => Some(Side::Both),
        ("optional", "optional") => Some(Side::Either),
        ("required", _) | ("optional", "unsupported") => Some(Side::Client),
        (_, "required") | ("unsupported", "optional") => Some(Side::Server),
        _ => None,
    }
}

const CLIENT: &str = "client";
const SERVER: &str = "server";
/// Files next to the main one, such as the source code.
const MORE_FILES: &str = "more_files";

/// Values behind a filter. Any of them is fine.
fn values(filter: &str) -> Vec<String> {
    let all = |field: &str, values: &[&str]| {
        values.iter().map(|value| format!("{field}:{value}")).collect()
    };
    match filter {
        CLIENT => {
            all("environment", &["client_only", "client_only_server_optional", "client_or_server"])
        }
        SERVER => all(
            "environment",
            &[
                "server_only",
                "dedicated_server_only",
                "server_only_client_optional",
                "client_or_server",
            ],
        ),
        MORE_FILES => all(
            "file_types",
            &[
                "sources-jar",
                "dev-jar",
                "javadoc-jar",
                "required-resource-pack",
                "optional-resource-pack",
            ],
        ),
        filter => vec![filter.to_string()],
    }
}

/// Filters of which a project usually has only one, so any of them is fine.
fn is_alternative(filter: &str) -> bool {
    let Some(name) = filter.strip_prefix("categories:") else {
        return [CLIENT, SERVER].contains(&filter);
    };
    name.starts_with(|c: char| c.is_ascii_digit()) || SHADER_LOADERS.contains(&name)
}

const SHADER_LOADERS: [&str; 4] = ["iris", "optifine", "canvas", "vanilla"];

fn facets(query: &SearchQuery) -> String {
    let loader = |loader: &LoaderKind| format!("categories:{}", loader_name(*loader));
    let mut facets = vec![vec![format!("project_type:{}", project_type(query.content_type))]];
    facets.push(query.mc_versions.iter().map(|version| format!("versions:{version}")).collect());
    let mut without: Vec<String> = query.without.iter().flat_map(|id| values(id)).collect();
    if matches!(query.content_type, ContentType::Mod | ContentType::Modpack) {
        facets.push(query.loaders.iter().map(loader).collect());
        without.extend(query.without_loaders.iter().map(loader));
    }
    let (any, all): (Vec<_>, Vec<_>) = query.filters.iter().partition(|id| is_alternative(id));
    facets.push(any.into_iter().flat_map(|id| values(id)).collect());
    facets.extend(all.into_iter().map(|id| values(id)));
    facets.extend(without.into_iter().map(|id| vec![id.replacen(':', "!=", 1)]));
    for dep in &query.depends_on {
        let id = &dep.project_id;
        let clause = match (query.content_type, dep.kind) {
            (ContentType::Modpack, _) => vec![format!("compatible_dependency_project_ids:{id}")],
            (_, xcvoxel_store::DependencyFilterKind::Required) => {
                vec![format!("required_dependency_project_ids:{id}")]
            }
            (_, xcvoxel_store::DependencyFilterKind::Optional) => {
                vec![format!("optional_dependency_project_ids:{id}")]
            }
            (_, xcvoxel_store::DependencyFilterKind::Any) => vec![
                format!("required_dependency_project_ids:{id}"),
                format!("optional_dependency_project_ids:{id}"),
            ],
        };
        facets.push(clause);
    }
    facets.retain(|any| !any.is_empty());
    json!(facets).to_string()
}

#[async_trait]
impl StoreProvider for Modrinth {
    fn info(&self) -> &StoreInfo {
        &self.info
    }

    async fn search(&self, query: &SearchQuery) -> StoreResult<SearchPage> {
        let limit = query.limit.min(100);
        let answer = if query.reversed {
            // Modrinth only sorts one way, so read from the end. The total is a bit too high.
            let total = self.find(query, 0, 1).await?.total_hits;
            let last = total.saturating_sub(100);
            let end = last + self.find(query, last, 100).await?.hits.len();
            let end = end.saturating_sub(query.offset);
            let start = end.saturating_sub(limit);
            let mut answer = self.find(query, start, end - start).await?;
            answer.hits.reverse();
            answer
        } else {
            self.find(query, query.offset, limit).await?
        };
        let hit = |hit: Hit| {
            let slug = hit.slug.unwrap_or_else(|| hit.project_id.clone());
            let content = query.content_type;
            ProjectSummary {
                page_url: self.page_url(&slug),
                slug,
                summary: hit.description,
                author: hit.organization.unwrap_or(hit.author),
                icon_url: hit.icon_url.filter(|url| !url.is_empty()),
                picture_url: hit.featured_gallery.or(hit.gallery.into_iter().next()),
                downloads: hit.downloads,
                follows: hit.follows,
                updated: hit.date_modified.as_deref().and_then(parse_rfc3339),
                categories: only_categories(hit.display_categories),
                loaders: hit.categories.iter().filter_map(|name| parse_loader(name)).collect(),
                side: side(&hit.client_side, &hit.server_side),
                ..ProjectSummary::new(&self.info.id, hit.project_id, hit.title, content)
            }
        };
        Ok(SearchPage {
            items: answer.hits.into_iter().map(hit).collect(),
            total: answer.total_hits,
        })
    }

    async fn project(&self, id: &str) -> StoreResult<ProjectDetails> {
        let path = format!("/project/{}", segment(id));
        let members_path = format!("{path}/members");
        let (project, members) = futures_util::join!(
            self.api.get::<Project>(&path, &[], SHORT),
            self.api.get::<Vec<Member>>(&members_path, &[], LONG),
        );
        let project = project?;
        let mut members = members.unwrap_or_default();
        let is_owner =
            |member: &Member| member.is_owner || member.role.eq_ignore_ascii_case("owner");
        members.sort_by_key(|member| (!is_owner(member), member.ordering));
        let summary = ProjectSummary {
            author: members.first().map(|m| m.user.username.clone()).unwrap_or_default(),
            ..self.summary(&project)
        };

        let mut gallery = project.gallery;
        gallery.sort_by_key(|image| (!image.featured, image.ordering));
        let mut links: Vec<(LinkKind, String)> = Vec::new();
        links.extend(summary.page_url.clone().map(|url| (LinkKind::Page, url)));
        for (kind, url) in [
            (LinkKind::Source, project.source_url),
            (LinkKind::Issues, project.issues_url),
            (LinkKind::Wiki, project.wiki_url),
            (LinkKind::Discord, project.discord_url),
            (LinkKind::Donate, project.donation_urls.into_iter().next().map(|d| d.url)),
        ] {
            links.extend(url.filter(|url| !url.is_empty()).map(|url| (kind, url)));
        }
        Ok(ProjectDetails {
            gallery: gallery
                .into_iter()
                .map(|image| GalleryImage {
                    url: image.raw_url.unwrap_or_else(|| image.url.clone()),
                    thumbnail_url: image.url,
                    title: image.title.filter(|title| !title.is_empty()),
                })
                .collect(),
            links,
            license: project
                .license
                // Ids such as `LicenseRef-Custom` are no names.
                .map(|license| match license.id.starts_with("LicenseRef-") {
                    true if !license.name.is_empty() => license.name,
                    _ => license.id,
                })
                .filter(|name| !name.is_empty()),
            mc_versions: project.game_versions,
            loaders: summary.loaders.clone(),
            published: project.published.as_deref().and_then(parse_rfc3339),
            creators: members
                .into_iter()
                .map(|member| Creator {
                    page_url: self
                        .site
                        .map(|site| format!("{site}/user/{}", segment(&member.user.username))),
                    name: member.user.username,
                    role: member.role,
                    picture_url: member.user.avatar_url.filter(|url| !url.is_empty()),
                })
                .collect(),
            ..ProjectDetails::new(summary, FormattedText::Markdown(project.body))
        })
    }

    async fn versions(
        &self,
        project_id: &str,
        content_type: ContentType,
        target: &Target,
    ) -> StoreResult<Vec<Version>> {
        let mut params = vec![("include_changelog", "false".to_string())];
        if let Some(loaders) = loader_filter(content_type, &target.loaders) {
            params.push(("loaders", json!(loaders).to_string()));
        }
        let mc_versions = target.all_mc_versions();
        if !mc_versions.is_empty() {
            params.push(("game_versions", json!(mc_versions).to_string()));
        }
        let path = format!("/project/{}/version", segment(project_id));
        let raw: Vec<RawVersion> = self.api.get(&path, &params, SHORT).await?;
        let mut versions: Vec<Version> =
            raw.into_iter().map(|version| self.version_from(version)).collect();
        versions.sort_by_key(|version| std::cmp::Reverse(version.published));
        Ok(versions)
    }

    async fn version(
        &self,
        _project_id: &str,
        _content_type: ContentType,
        version_id: &str,
    ) -> StoreResult<Version> {
        let raw: RawVersion =
            self.api.get(&format!("/version/{}", segment(version_id)), &[], LONG).await?;
        Ok(self.version_from(raw))
    }

    async fn versions_by_id(
        &self,
        ids: &[(String, String)],
    ) -> StoreResult<Vec<(ProjectSummary, Version)>> {
        let mut found = Vec::with_capacity(ids.len());
        for ids in ids.chunks(MAX_IDS) {
            let (projects, versions): (Vec<_>, Vec<_>) = ids.iter().map(|(p, v)| (p, v)).unzip();
            let projects = [("ids", json!(projects).to_string())];
            let versions =
                [("ids", json!(versions).to_string()), ("include_changelog", "false".to_string())];
            let (projects, versions) = futures_util::try_join!(
                self.api.get::<Vec<Project>>("/projects", &projects, LONG),
                self.api.get::<Vec<RawVersion>>("/versions", &versions, LONG),
            )?;
            found.extend(versions.into_iter().filter_map(|version| {
                let project = projects.iter().find(|project| project.id == version.project_id)?;
                Some((self.summary(project), self.version_from(version)))
            }));
        }
        Ok(found)
    }

    async fn filters(&self, content_type: ContentType) -> StoreResult<Vec<FilterGroup>> {
        let wanted = match content_type {
            ContentType::DataPack => "mod",
            other => project_type(other),
        };
        let tags: Vec<CategoryTag> = self.api.get("/tag/category", &[], LONG).await?;
        let option = |id: &str, name: &str| Category { id: id.into(), name: name.into() };
        let category = |name: &str| option(&format!("categories:{name}"), &title_case(name));
        let headed = |header: &str| -> Vec<Category> {
            let fits = |tag: &&CategoryTag| tag.project_type == wanted && tag.header == header;
            tags.iter().filter(fits).map(|tag| category(&tag.name)).collect()
        };
        let mut groups = vec![
            (FilterKind::Category, headed("categories")),
            (FilterKind::Feature, headed("features")),
            (FilterKind::Resolution, headed("resolutions")),
            (FilterKind::Performance, headed("performance impact")),
        ];
        // Servers with the same interface do not know the rest.
        if self.site.is_some() {
            match content_type {
                ContentType::Mod | ContentType::Modpack => {
                    let sides = vec![option(CLIENT, "client"), option(SERVER, "server")];
                    groups.insert(0, (FilterKind::Environment, sides));
                }
                ContentType::Shader => {
                    groups.insert(0, (FilterKind::Loader, SHADER_LOADERS.map(category).to_vec()));
                }
                _ => {}
            }
            let details =
                vec![option("open_source:true", "open_source"), option(MORE_FILES, "more_files")];
            let disclosure = |name| option(&format!("disclosure_types:{name}"), name);
            let disclosures = DISCLOSURES.map(disclosure).to_vec();
            groups.extend([(FilterKind::Details, details), (FilterKind::Disclosure, disclosures)]);
        }
        groups.retain(|(_, options)| !options.is_empty());
        Ok(groups.into_iter().map(|(kind, options)| FilterGroup { kind, options }).collect())
    }

    async fn identify(&self, files: &[LocalFile]) -> StoreResult<HashMap<usize, Version>> {
        self.by_hash("/version_files", files, json!({})).await
    }

    async fn latest_for(
        &self,
        files: &[LocalFile],
        content_type: ContentType,
        target: &Target,
    ) -> StoreResult<HashMap<usize, Version>> {
        let mut base = json!({});
        if let Some(loaders) = loader_filter(content_type, &target.loaders) {
            base["loaders"] = json!(loaders);
        }
        let mc_versions = target.all_mc_versions();
        if mc_versions.len() <= 1 {
            if let Some(version) = mc_versions.first() {
                base["game_versions"] = json!([version]);
            }
            return self.by_hash("/version_files/update", files, base).await;
        }
        // Prefer native primary-version builds; fall back to extra compatible versions only for
        // files that have no build marked for the primary Minecraft version.
        let mut primary_body = base.clone();
        primary_body["game_versions"] = json!([mc_versions[0]]);
        let mut found = self.by_hash("/version_files/update", files, primary_body).await?;
        let unmatched: Vec<(usize, LocalFile)> = files
            .iter()
            .enumerate()
            .filter(|(ix, _)| !found.contains_key(ix))
            .map(|(ix, file)| (ix, file.clone()))
            .collect();
        if !unmatched.is_empty() {
            let mut extra_body = base;
            extra_body["game_versions"] = json!(mc_versions);
            let extra_files: Vec<LocalFile> =
                unmatched.iter().map(|(_, file)| file.clone()).collect();
            for (local_ix, version) in
                self.by_hash("/version_files/update", &extra_files, extra_body).await?
            {
                if let Some((orig_ix, _)) = unmatched.get(local_ix) {
                    found.insert(*orig_ix, version);
                }
            }
        }
        Ok(found)
    }
}

/// What authors on Modrinth have to disclose.
const DISCLOSURES: [&str; 14] = [
    "ai_content",
    "ai_functionality",
    "advertisements",
    "telemetry",
    "epilepsy_triggers",
    "system_interactions",
    "paid_features",
    "archived",
    "ai_content_code",
    "ai_content_assets",
    "ai_content_text",
    "telemetry_opt_in",
    "telemetry_opt_out",
    "telemetry_always_active",
];

/// Names for people. Modrinth lists loaders among the categories.
fn only_categories(mut names: Vec<String>) -> Vec<String> {
    names.retain(|name| parse_loader(name).is_none() && !PLUGIN_LOADERS.contains(&name.as_str()));
    names.retain(|name| !["datapack", "minecraft", "mrpack"].contains(&name.as_str()));
    names.iter().map(|name| title_case(name)).collect()
}

/// `game-mechanics` → `Game Mechanics`.
pub(crate) fn title_case(slug: &str) -> String {
    match slug {
        "optifine" => return "OptiFine".into(),
        "pbr" => return "PBR".into(),
        _ => {}
    }
    slug.split(['-', '_'])
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or(String::new(), |c| c.to_uppercase().chain(chars).collect())
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facets_combine_filters() {
        let strings = |all: &[&str]| all.iter().map(|one| one.to_string()).collect::<Vec<_>>();
        let query = SearchQuery {
            mc_versions: strings(&["1.21.1", "26.4"]),
            loaders: vec![LoaderKind::Quilt, LoaderKind::Fabric],
            without_loaders: vec![LoaderKind::Forge],
            filters: strings(&["categories:magic", "categories:mobs", "open_source:true"]),
            without: strings(&["disclosure_types:telemetry"]),
            depends_on: vec![
                xcvoxel_store::DependencyFilter::required("P7dR8mSH"),
                xcvoxel_store::DependencyFilter::optional("mOgUt4GM"),
                xcvoxel_store::DependencyFilter::any("AANobbMI"),
            ],
            ..SearchQuery::new(ContentType::Mod)
        };
        assert_eq!(
            facets(&query),
            r#"[["project_type:mod"],["versions:1.21.1","versions:26.4"],["categories:quilt","categories:fabric"],["categories:magic"],["categories:mobs"],["open_source:true"],["disclosure_types!=telemetry"],["categories!=forge"],["required_dependency_project_ids:P7dR8mSH"],["optional_dependency_project_ids:mOgUt4GM"],["required_dependency_project_ids:AANobbMI","optional_dependency_project_ids:AANobbMI"]]"#
        );
        // Loaders of mods do not matter for packs, and any of the resolutions is fine.
        let pack = SearchQuery {
            content_type: ContentType::ResourcePack,
            filters: strings(&["categories:16x", "categories:realistic", "categories:32x"]),
            ..query
        };
        let facets = facets(&pack);
        assert!(!facets.contains("quilt") && !facets.contains("forge"), "{facets}");
        assert!(facets.contains(r#"["categories:16x","categories:32x"],["categories:realistic"]"#));
    }

    #[test]
    fn data_packs_are_told_apart_from_mods() {
        let of = |loaders: &[&str]| {
            content_type("mod", &loaders.iter().map(ToString::to_string).collect::<Vec<_>>())
        };
        assert_eq!(of(&["fabric", "datapack"]), ContentType::Mod);
        assert_eq!(of(&["datapack"]), ContentType::DataPack);
        assert_eq!(title_case("kitchen-sink"), "Kitchen Sink");
    }
}
