//! Modpacks from the Technic platform and from self-hosted Solder servers.

use std::collections::BTreeMap;

use futures_util::{StreamExt, stream};
use serde::Deserialize;
use xcvoxel_core::{ContentType, StoreConfigRecord, StoreKind};
use xcvoxel_net::{FileHashes, NetClient, SECRET_QUERY};
use xcvoxel_store::{
    FileSource, FormattedText, LinkKind, PackArchive, PackPlan, PackSource, ProjectDetails,
    ProjectSummary, SearchPage, SearchQuery, StoreCapabilities, StoreError, StoreInfo,
    StoreProvider, StoreResult, Target, Version, VersionFile, async_trait,
};

use crate::api::{Api, LONG, SHORT, info_from, matches_text, or_default, segment};

const API: &str = "https://api.technicpack.net";
/// The API wants the build number of the official launcher.
const BUILD: &str = "999";
const PARALLEL: usize = 8;

#[derive(Deserialize)]
struct Found {
    #[serde(default, deserialize_with = "or_default")]
    modpacks: Vec<FoundPack>,
}

#[derive(Deserialize)]
struct FoundPack {
    slug: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pack {
    name: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    user: Option<String>,
    /// The pack as a single ZIP, if it does not use Solder.
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    platform_url: Option<String>,
    #[serde(default)]
    minecraft: Option<String>,
    #[serde(default)]
    installs: Option<u64>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    icon: Option<Image>,
    #[serde(default)]
    solder: Option<String>,
}

#[derive(Deserialize)]
struct Image {
    #[serde(default)]
    url: Option<String>,
}

#[derive(Deserialize)]
struct SolderIndex {
    #[serde(default, deserialize_with = "or_default")]
    modpacks: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct SolderPack {
    name: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    recommended: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    builds: Vec<String>,
    #[serde(default)]
    icon: Option<String>,
}

#[derive(Deserialize)]
struct Build {
    minecraft: String,
    #[serde(default)]
    memory: Option<serde_json::Value>,
    #[serde(default, deserialize_with = "or_default")]
    mods: Vec<BuildMod>,
}

#[derive(Deserialize)]
struct BuildMod {
    name: String,
    #[serde(default, deserialize_with = "or_default")]
    version: String,
    #[serde(default)]
    md5: Option<String>,
    url: String,
    #[serde(default)]
    filesize: Option<u64>,
}

/// Talks to one Solder server.
struct Solder {
    api: Api,
}

impl Solder {
    /// `key` shows packs that are not public.
    fn new(net: &NetClient, base: &str, key: Option<String>) -> Self {
        let secret = key.map(|key| (format!("{SECRET_QUERY}k"), key));
        Self { api: Api::new(net, base, secret.into_iter().collect()) }
    }

    async fn pack(&self, slug: &str) -> StoreResult<SolderPack> {
        self.api.get(&format!("/modpack/{}", segment(slug)), &[], SHORT).await
    }

    async fn plan(&self, slug: &str, title: String, build: &str) -> StoreResult<PackPlan> {
        let path = format!("/modpack/{}/{}", segment(slug), segment(build));
        let answer: Build = self.api.get(&path, &[], LONG).await?;
        let memory = answer.memory.and_then(|value| {
            value
                .as_u64()
                .or_else(|| value.as_str()?.parse().ok())
                .and_then(|mb| mb.try_into().ok())
        });
        Ok(PackPlan {
            name: title,
            version: build.to_string(),
            mc_version: answer.minecraft,
            memory_mb: memory.filter(|memory| *memory > 0),
            archives: answer
                .mods
                .into_iter()
                .map(|entry| {
                    let md5 = entry.md5.filter(|hash| hash.len() == 32);
                    let name = format!("{}-{}.zip", entry.name, entry.version);
                    archive(name, entry.url, md5, entry.filesize)
                })
                .collect(),
            loader_in_archive: true,
            ..PackPlan::default()
        })
    }
}

fn archive(name: String, url: String, md5: Option<String>, size: Option<u64>) -> PackArchive {
    PackArchive {
        file: VersionFile {
            file_name: name.replace(['/', '\\', ':'], "_"),
            source: FileSource::url(url),
            size,
            hashes: FileHashes { md5, ..FileHashes::default() },
            fingerprint: None,
        },
        prefix: String::new(),
        target: String::new(),
    }
}

fn version(store_id: &str, project_id: &str, id: &str, minecraft: Option<String>) -> Version {
    Version {
        store_id: store_id.to_string(),
        project_id: project_id.to_string(),
        id: id.to_string(),
        name: id.to_string(),
        channel: Default::default(),
        mc_versions: minecraft.into_iter().collect(),
        loaders: Vec::new(),
        published: None,
        downloads: None,
        changelog: None,
        files: Vec::new(),
        dependencies: Vec::new(),
    }
}

/// Newest build first, but the recommended one in front of all.
fn order_builds(pack: SolderPack) -> Vec<String> {
    let mut builds: Vec<String> = pack.builds.into_iter().rev().collect();
    if let Some(index) = builds.iter().position(|build| Some(build) == pack.recommended.as_ref()) {
        let recommended = builds.remove(index);
        builds.insert(0, recommended);
    }
    builds
}

pub(crate) struct Technic {
    info: StoreInfo,
    net: NetClient,
    api: Api,
}

impl Technic {
    pub fn new(net: &NetClient, record: &StoreConfigRecord) -> Self {
        debug_assert_eq!(record.kind, StoreKind::BuiltinTechnic);
        let base = record.base_url.as_deref().unwrap_or(API);
        Self {
            info: info_from(record, vec![ContentType::Modpack], StoreCapabilities::default()),
            net: net.clone(),
            api: Api::new(net, base, Vec::new()),
        }
    }

    async fn pack(&self, slug: &str) -> StoreResult<Pack> {
        let build = [("build", BUILD.to_string())];
        self.api.get(&format!("/modpack/{}", segment(slug)), &build, SHORT).await
    }

    fn solder(&self, pack: &Pack) -> Option<Solder> {
        let base = pack.solder.as_deref().filter(|url| !url.is_empty())?;
        Some(Solder::new(&self.net, base, None))
    }

    fn summary(&self, pack: &Pack) -> ProjectSummary {
        ProjectSummary {
            summary: pack
                .description
                .as_deref()
                .and_then(|text| text.lines().find(|line| !line.trim().is_empty()))
                .unwrap_or_default()
                .to_string(),
            author: pack.user.clone().unwrap_or_default(),
            icon_url: pack.icon.as_ref().and_then(|icon| icon.url.clone()),
            downloads: pack.installs,
            page_url: pack.platform_url.clone(),
            ..ProjectSummary::new(
                &self.info.id,
                &pack.name,
                pack.display_name.as_ref().unwrap_or(&pack.name),
                ContentType::Modpack,
            )
        }
    }
}

#[async_trait]
impl StoreProvider for Technic {
    fn info(&self) -> &StoreInfo {
        &self.info
    }

    async fn search(&self, query: &SearchQuery) -> StoreResult<SearchPage> {
        let mut params = vec![("build", BUILD.to_string())];
        let text = query.text.trim();
        let path = if text.is_empty() { "/trending" } else { "/search" };
        if !text.is_empty() {
            // Hidden packs can be found by pasting their link.
            let text = text.rsplit('/').next().unwrap_or(text);
            let slug = text.rsplit_once('.').filter(|(_, id)| id.parse::<u32>().is_ok());
            params.push(("q", slug.map_or(text, |(slug, _)| slug).to_string()));
        }
        let mut found: Vec<String> = match self.api.get::<Found>(path, &params, SHORT).await {
            Ok(found) => found.modpacks.into_iter().map(|pack| pack.slug).collect(),
            Err(StoreError::NotFound(_)) => Vec::new(),
            Err(err) => return Err(err),
        };
        if found.is_empty() && !text.is_empty() {
            found.push(params[1].1.clone());
        }
        let total = found.len();
        // The search only returns names, so the rest has to be asked for one by one.
        let packs: Vec<StoreResult<Pack>> = stream::iter(query.page_of(found))
            .map(|slug| async move { self.pack(&slug).await })
            .buffered(PARALLEL)
            .collect()
            .await;
        let fits = |pack: &&Pack| match &pack.minecraft {
            Some(version) => query.accepts(std::slice::from_ref(version), &[]),
            None => query.mc_versions.is_empty(),
        };
        let items = packs.iter().flatten().filter(fits).map(|pack| self.summary(pack)).collect();
        Ok(SearchPage { items, total })
    }

    async fn project(&self, id: &str) -> StoreResult<ProjectDetails> {
        let pack = self.pack(id).await?;
        let summary = self.summary(&pack);
        Ok(ProjectDetails {
            links: summary.page_url.iter().map(|url| (LinkKind::Page, url.clone())).collect(),
            mc_versions: pack.minecraft.into_iter().collect(),
            ..ProjectDetails::new(
                summary,
                FormattedText::Markdown(pack.description.unwrap_or_default()),
            )
        })
    }

    async fn versions(
        &self,
        project_id: &str,
        _content_type: ContentType,
        _target: &Target,
    ) -> StoreResult<Vec<Version>> {
        let pack = self.pack(project_id).await?;
        let (store, project) = (&self.info.id, &pack.name);
        if let Some(solder) = self.solder(&pack) {
            // Only the manifest of a build tells its Minecraft version.
            let builds = order_builds(solder.pack(&pack.name).await?);
            return Ok(builds.iter().map(|build| version(store, project, build, None)).collect());
        }
        let id = pack.version.clone().unwrap_or_else(|| "1.0".into());
        Ok(vec![version(store, project, &id, pack.minecraft.clone())])
    }

    async fn modpack(&self, project_id: &str, version_id: &str) -> StoreResult<PackSource> {
        let pack = self.pack(project_id).await?;
        let title = pack.display_name.clone().unwrap_or_else(|| pack.name.clone());
        let plan = match (self.solder(&pack), pack.url.filter(|url| !url.is_empty())) {
            (Some(solder), _) => solder.plan(&pack.name, title, version_id).await?,
            (None, Some(url)) => PackPlan {
                name: title,
                version: version_id.to_string(),
                mc_version: pack.minecraft.unwrap_or_default(),
                archives: vec![archive(format!("{}.zip", pack.name), url, None, None)],
                loader_in_archive: true,
                ..PackPlan::default()
            },
            (None, None) => return Err(StoreError::NotFound(project_id.to_string())),
        };
        Ok(PackSource::Plan(Box::new(plan)))
    }
}

/// A Solder server without the Technic platform around it.
pub(crate) struct SolderStore {
    info: StoreInfo,
    solder: Solder,
}

impl SolderStore {
    pub fn new(
        net: &NetClient,
        record: &StoreConfigRecord,
        key: Option<String>,
    ) -> StoreResult<Self> {
        let base = record.base_url.as_deref().ok_or_else(|| {
            StoreError::InvalidAnswer("a Solder store needs an address".to_string())
        })?;
        Ok(Self {
            info: info_from(record, vec![ContentType::Modpack], StoreCapabilities::default()),
            solder: Solder::new(net, base, key),
        })
    }

    fn summary(&self, slug: &str, title: &str, icon: Option<String>) -> ProjectSummary {
        ProjectSummary {
            icon_url: icon.filter(|url| !url.is_empty()),
            ..ProjectSummary::new(&self.info.id, slug, title, ContentType::Modpack)
        }
    }
}

#[async_trait]
impl StoreProvider for SolderStore {
    fn info(&self) -> &StoreInfo {
        &self.info
    }

    async fn search(&self, query: &SearchQuery) -> StoreResult<SearchPage> {
        let index: SolderIndex = self.solder.api.get("/modpack", &[], SHORT).await?;
        let found: Vec<_> = index
            .modpacks
            .iter()
            .filter(|(slug, title)| matches_text(&query.text, &[slug, title]))
            .collect();
        Ok(SearchPage {
            total: found.len(),
            items: query
                .page_of(found)
                .into_iter()
                .map(|(slug, title)| self.summary(slug, title, None))
                .collect(),
        })
    }

    async fn project(&self, id: &str) -> StoreResult<ProjectDetails> {
        let pack = self.solder.pack(id).await?;
        let title = pack.display_name.unwrap_or_else(|| pack.name.clone());
        let summary = self.summary(&pack.name, &title, pack.icon);
        Ok(ProjectDetails::new(summary, FormattedText::Markdown(String::new())))
    }

    async fn versions(
        &self,
        project_id: &str,
        _content_type: ContentType,
        _target: &Target,
    ) -> StoreResult<Vec<Version>> {
        let builds = order_builds(self.solder.pack(project_id).await?);
        Ok(builds.iter().map(|build| version(&self.info.id, project_id, build, None)).collect())
    }

    async fn modpack(&self, project_id: &str, version_id: &str) -> StoreResult<PackSource> {
        let pack = self.solder.pack(project_id).await?;
        let title = pack.display_name.unwrap_or_else(|| pack.name.clone());
        let plan = self.solder.plan(&pack.name, title, version_id).await?;
        Ok(PackSource::Plan(Box::new(plan)))
    }
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    #[tokio::test]
    async fn solder_gets_its_key() {
        let server = MockServer::start().await;
        Mock::given(path("/modpack"))
            .and(query_param("k", "secret"))
            .respond_with(ResponseTemplate::new(200).set_body_string(r#"{"modpacks":{"a":"A"}}"#))
            .mount(&server)
            .await;
        let net = NetClient::new(None, false).expect("client");
        let index = async |key: Option<&str>| {
            let solder = Solder::new(&net, &server.uri(), key.map(str::to_string));
            solder.api.get::<SolderIndex>("/modpack", &[], SHORT).await
        };
        assert_eq!(index(Some("secret")).await.expect("index").modpacks.len(), 1);
        assert!(index(None).await.is_err());
    }
}
