//! GitHub releases as a source for mods and packs.

use serde::Deserialize;
use xcvoxel_core::{ContentType, LoaderKind, StoreConfigRecord, parse_rfc3339};
use xcvoxel_net::{FileHashes, Headers, NetClient};
use xcvoxel_store::{
    Creator, FileSource, FormattedText, LinkKind, ProjectDetails, ProjectSummary, ReleaseChannel,
    SearchPage, SearchQuery, SortBy, StoreCapabilities, StoreError, StoreInfo, StoreProvider,
    StoreResult, Target, Version, VersionFile, async_trait,
};

use crate::api::{Api, info_from, or_default};

const API: &str = "https://api.github.com";
/// Without a token GitHub allows only 60 requests per hour, so answers are kept longer.
const TTL: i64 = 30 * 60;

pub(crate) struct GitHub {
    info: StoreInfo,
    api: Api,
}

#[derive(Deserialize)]
struct Found {
    total_count: usize,
    items: Vec<Repo>,
}

#[derive(Deserialize)]
struct Repo {
    name: String,
    full_name: String,
    owner: Owner,
    html_url: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    pushed_at: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    topics: Vec<String>,
    #[serde(default)]
    license: Option<License>,
    #[serde(default, deserialize_with = "or_default")]
    has_issues: bool,
}

#[derive(Deserialize)]
struct Owner {
    login: String,
    #[serde(default)]
    avatar_url: Option<String>,
}

#[derive(Deserialize)]
struct License {
    name: String,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    prerelease: bool,
    #[serde(default, deserialize_with = "or_default")]
    draft: bool,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    id: u64,
    name: String,
    size: u64,
    #[serde(default, deserialize_with = "or_default")]
    download_count: u64,
    browser_download_url: String,
    #[serde(default)]
    digest: Option<String>,
}

#[derive(Deserialize)]
struct Readme {
    content: String,
}

/// `owner/name` out of an id, a link or a search text.
fn repo_name(text: &str) -> Option<String> {
    let text = text.trim().trim_end_matches('/');
    let text = text
        .strip_prefix("https://github.com/")
        .or_else(|| text.strip_prefix("github.com/"))
        .unwrap_or(text);
    let mut parts = text.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    let valid = |part: &str| {
        !part.is_empty()
            && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    };
    (valid(owner) && valid(name)).then(|| format!("{owner}/{}", name.trim_end_matches(".git")))
}

fn topic(content: ContentType) -> &'static str {
    match content {
        ContentType::Modpack => "modpack",
        ContentType::ResourcePack => "resource-pack",
        ContentType::Shader => "minecraft-shaders",
        ContentType::DataPack => "datapack",
        ContentType::Mod | ContentType::World => "minecraft-mod",
    }
}

fn content_of(topics: &[String]) -> ContentType {
    let has = |wanted: &str| topics.iter().any(|topic| topic.contains(wanted));
    if has("mod") && !has("modpack") {
        ContentType::Mod
    } else if has("modpack") {
        ContentType::Modpack
    } else if has("resource") || has("texture") {
        ContentType::ResourcePack
    } else if has("shader") {
        ContentType::Shader
    } else if has("datapack") {
        ContentType::DataPack
    } else {
        ContentType::Mod
    }
}

/// Builds for players, not the extra files developers publish next to them.
fn is_wanted(name: &str, content: ContentType) -> bool {
    let name = name.to_ascii_lowercase();
    let extra = ["-sources", "-source", "-dev", "-javadoc", "-api", "-slim", "-shadow", "-deobf"];
    let stem = name.rsplit_once('.').map_or(name.as_str(), |(stem, _)| stem);
    if extra.iter().any(|suffix| stem.ends_with(suffix)) {
        return false;
    }
    match content {
        ContentType::Mod => name.ends_with(".jar") || name.ends_with(".litemod"),
        ContentType::Modpack => name.ends_with(".mrpack") || name.ends_with(".zip"),
        _ => name.ends_with(".zip"),
    }
}

/// Loaders mentioned in a file name.
fn loaders_in(text: &str) -> Vec<LoaderKind> {
    let text = text.to_ascii_lowercase();
    let mut found = Vec::new();
    if text.contains("neoforge") {
        found.push(LoaderKind::NeoForge);
    }
    if text.replace("neoforge", "").contains("forge") {
        found.push(LoaderKind::Forge);
    }
    if text.contains("fabric") {
        found.push(LoaderKind::Fabric);
    }
    if text.contains("quilt") {
        found.push(LoaderKind::Quilt);
    }
    found
}

/// Minecraft versions mentioned in a name. A plain `1.2.3` is usually the mod's own version, so
/// only numbers that look like Minecraft count.
fn mc_versions_in(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let is_part = |c: char| c.is_ascii_digit() || c == '.';
    let mut rest = text;
    while let Some(start) = rest.find(|c: char| c.is_ascii_digit()) {
        let before = rest[..start].to_ascii_lowercase();
        let end = rest[start..].find(|c| !is_part(c)).map_or(rest.len(), |len| start + len);
        let number = rest[start..end].trim_end_matches('.');
        let parts: Vec<u32> = number.split('.').filter_map(|part| part.parse().ok()).collect();
        let marked = before.ends_with("mc") || before.ends_with("minecraft");
        let looks_right = match parts.as_slice() {
            [1, minor] | [1, minor, _] => marked || (7..=21).contains(minor),
            [year, drop] | [year, drop, _] => (26..=40).contains(year) && *drop <= 9,
            _ => false,
        };
        if looks_right && !found.iter().any(|known| known == number) {
            found.push(number.to_string());
        }
        rest = &rest[end..];
    }
    found
}

impl GitHub {
    pub fn new(net: &NetClient, record: &StoreConfigRecord, token: Option<String>) -> Self {
        let base = record.base_url.as_deref().unwrap_or(API);
        let mut headers: Headers = vec![("accept".into(), "application/vnd.github+json".into())];
        headers.extend(token.map(|token| ("authorization".into(), format!("Bearer {token}"))));
        let content_types = vec![
            ContentType::Modpack,
            ContentType::Mod,
            ContentType::ResourcePack,
            ContentType::Shader,
            ContentType::DataPack,
        ];
        Self {
            info: info_from(record, content_types, StoreCapabilities::default()),
            api: Api::new(net, base, headers),
        }
    }

    async fn repo(&self, id: &str) -> StoreResult<Repo> {
        let name = repo_name(id).ok_or_else(|| StoreError::NotFound(id.to_string()))?;
        self.api.get(&format!("/repos/{name}"), &[], TTL).await
    }

    fn summary(&self, repo: &Repo, content_type: ContentType) -> ProjectSummary {
        ProjectSummary {
            slug: repo.name.to_lowercase(),
            summary: repo.description.clone().unwrap_or_default(),
            author: repo.owner.login.clone(),
            icon_url: repo.owner.avatar_url.clone(),
            updated: repo.pushed_at.as_deref().and_then(parse_rfc3339),
            page_url: Some(repo.html_url.clone()),
            ..ProjectSummary::new(&self.info.id, &repo.full_name, &repo.name, content_type)
        }
    }
}

#[async_trait]
impl StoreProvider for GitHub {
    fn info(&self) -> &StoreInfo {
        &self.info
    }

    async fn search(&self, query: &SearchQuery) -> StoreResult<SearchPage> {
        if let Some(name) = repo_name(&query.text) {
            let repo = self.repo(&name).await?;
            let items = vec![self.summary(&repo, query.content_type)];
            return Ok(SearchPage { items, total: 1 });
        }
        let limit = query.limit.clamp(1, 100);
        let mut params = vec![
            ("q", format!("{} topic:{}", query.text.trim(), topic(query.content_type))),
            ("per_page", limit.to_string()),
            ("page", (query.offset / limit + 1).to_string()),
        ];
        match query.sort {
            SortBy::Relevance if !query.text.trim().is_empty() => {}
            SortBy::Updated | SortBy::Newest => params.push(("sort", "updated".into())),
            _ => params.push(("sort", "stars".into())),
        }
        if query.reversed {
            params.push(("order", "asc".into()));
        }
        let found: Found = self.api.get("/search/repositories", &params, TTL).await?;
        Ok(SearchPage {
            items: found.items.iter().map(|r| self.summary(r, query.content_type)).collect(),
            // GitHub only shows the first 1000 results.
            total: found.total_count.min(1000),
        })
    }

    async fn project(&self, id: &str) -> StoreResult<ProjectDetails> {
        let repo = self.repo(id).await?;
        let readme: Option<Readme> =
            self.api.get(&format!("/repos/{}/readme", repo.full_name), &[], TTL).await.ok();
        let body = readme
            .and_then(|readme| {
                use base64::Engine;
                let raw: String = readme.content.split_whitespace().collect();
                base64::engine::general_purpose::STANDARD.decode(raw).ok()
            })
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .unwrap_or_default();
        let mut links = vec![(LinkKind::Page, repo.html_url.clone())];
        if repo.has_issues {
            links.push((LinkKind::Issues, format!("{}/issues", repo.html_url)));
        }
        let summary = self.summary(&repo, content_of(&repo.topics));
        let owner = Creator {
            page_url: Some(format!("https://github.com/{}", repo.owner.login)),
            name: repo.owner.login,
            role: String::new(),
            picture_url: repo.owner.avatar_url,
        };
        Ok(ProjectDetails {
            links,
            license: repo.license.map(|license| license.name),
            published: repo.created_at.as_deref().and_then(parse_rfc3339),
            creators: vec![owner],
            ..ProjectDetails::new(summary, FormattedText::Markdown(body))
        })
    }

    async fn versions(
        &self,
        project_id: &str,
        content_type: ContentType,
        target: &Target,
    ) -> StoreResult<Vec<Version>> {
        let name = repo_name(project_id).ok_or_else(|| StoreError::NotFound(project_id.into()))?;
        let per_page = [("per_page", "50".to_string())];
        let releases: Vec<Release> =
            self.api.get(&format!("/repos/{name}/releases"), &per_page, TTL).await?;
        let mut versions = Vec::new();
        for release in releases.into_iter().filter(|release| !release.draft) {
            let title = release.name.clone().unwrap_or_default();
            let assets: Vec<Asset> = release
                .assets
                .into_iter()
                .filter(|asset| is_wanted(&asset.name, content_type))
                .collect();
            let single = assets.len() == 1;
            for asset in assets {
                let from_name = |found: Vec<String>, fallback: Vec<String>| {
                    if found.is_empty() { fallback } else { found }
                };
                let about = format!("{} {title}", release.tag_name);
                let mc_versions = from_name(mc_versions_in(&asset.name), mc_versions_in(&about));
                let mut loaders = loaders_in(&asset.name);
                if loaders.is_empty() && single {
                    loaders = loaders_in(&about);
                }
                let sha256 = asset.digest.as_deref().and_then(|d| d.strip_prefix("sha256:"));
                versions.push(Version {
                    store_id: self.info.id.clone(),
                    project_id: name.clone(),
                    id: asset.id.to_string(),
                    name: release.tag_name.clone(),
                    channel: if release.prerelease {
                        ReleaseChannel::Beta
                    } else {
                        ReleaseChannel::Release
                    },
                    mc_versions,
                    loaders,
                    published: release.published_at.as_deref().and_then(parse_rfc3339),
                    downloads: Some(asset.download_count),
                    changelog: release.body.clone().filter(|text| !text.trim().is_empty()),
                    files: vec![VersionFile {
                        file_name: asset.name,
                        source: FileSource::url(asset.browser_download_url),
                        size: Some(asset.size),
                        hashes: FileHashes {
                            sha256: sha256.map(str::to_string),
                            ..FileHashes::default()
                        },
                        fingerprint: None,
                    }],
                    dependencies: Vec::new(),
                });
            }
        }
        versions.retain(|version| target.accepts(version, content_type));
        Ok(versions)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wiremock::matchers::path;
    use wiremock::{Mock, MockServer, ResponseTemplate};
    use xcvoxel_core::{StoreKind, StoreTrustTier};
    use xcvoxel_store::PackSource;

    use super::*;

    fn store(server: &MockServer) -> GitHub {
        let record = StoreConfigRecord {
            id: "github-releases".into(),
            name: "GitHub".into(),
            kind: StoreKind::BuiltinGitHub,
            base_url: Some(server.uri()),
            enabled: true,
            priority: 1,
            trust_tier: StoreTrustTier::BuiltIn,
            accent_color: String::new(),
            config_json: String::new(),
            created_at: 0,
        };
        GitHub::new(&NetClient::new(None, false).expect("client"), &record, None)
    }

    #[tokio::test]
    async fn modpacks_are_found_by_their_version() {
        let server = MockServer::start().await;
        let asset = |id: u64, name: &str| json!({ "id": id, "name": name, "size": 1, "browser_download_url": "https://e.org/x" });
        let releases = json!([{ "tag_name": "1", "assets": [asset(1, "helper.jar"), asset(2, "pack.mrpack")] }]);
        Mock::given(path("/repos/a/pack/releases"))
            .respond_with(ResponseTemplate::new(200).set_body_json(releases))
            .mount(&server)
            .await;
        let pack = store(&server).modpack("a/pack", "2").await.expect("pack");
        assert!(matches!(pack, PackSource::Archive(file) if file.file_name == "pack.mrpack"));
    }

    #[tokio::test]
    async fn the_limit_is_not_a_refused_key() {
        let server = MockServer::start().await;
        let limited = ResponseTemplate::new(403).insert_header("x-ratelimit-remaining", "0");
        Mock::given(path("/repos/a/b")).respond_with(limited).mount(&server).await;
        let refused = ResponseTemplate::new(403).insert_header("x-ratelimit-remaining", "59");
        Mock::given(path("/repos/a/c")).respond_with(refused).mount(&server).await;
        let store = store(&server);
        assert!(matches!(store.project("a/b").await, Err(StoreError::TooManyRequests)));
        assert!(matches!(store.project("a/c").await, Err(StoreError::AuthRejected)));
    }

    #[test]
    fn names_tell_loader_and_minecraft_version() {
        let name = "sodium-neoforge-0.6.13+mc1.21.4.jar";
        assert_eq!(mc_versions_in(name), ["1.21.4"]);
        assert_eq!(loaders_in(name), [LoaderKind::NeoForge]);
        assert_eq!(mc_versions_in("mymod-1.2.3.jar"), Vec::<String>::new());
        assert_eq!(mc_versions_in("mymod-2.0-1.20.1-forge.jar"), ["1.20.1"]);
        assert_eq!(mc_versions_in("Sodium 0.9.4 for Minecraft 26.4"), ["26.4"]);
        assert_eq!(loaders_in("mod-forge-fabric.jar"), [LoaderKind::Forge, LoaderKind::Fabric]);
    }

    #[test]
    fn repositories_and_files_are_recognized() {
        assert_eq!(repo_name("https://github.com/a/b/releases").as_deref(), Some("a/b"));
        assert_eq!(repo_name("a/b.git").as_deref(), Some("a/b"));
        assert_eq!(repo_name("just words"), None);
        assert_eq!(repo_name("../x y"), None);
        assert!(is_wanted("mod-1.0.jar", ContentType::Mod));
        assert!(!is_wanted("mod-1.0-sources.jar", ContentType::Mod));
        assert!(is_wanted("pack.mrpack", ContentType::Modpack));
    }
}
