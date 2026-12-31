//! `xcstore-v1`, the open protocol for stores anyone can host. See `docs/specs/xcstore-v1.md`.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::{Host, Url};
use xcvoxel_core::{ContentType, StoreConfigRecord, parse_rfc3339};
use xcvoxel_net::{FileHashes, Headers, NetClient, NetError, is_from_disk};
use xcvoxel_store::{
    Category, Creator, DependencyKind, FileSource, FilterGroup, FormattedText, GalleryImage,
    LinkKind, LocalFile, ProjectDetails, ProjectSummary, ReleaseChannel, SearchPage, SearchQuery,
    SortBy, StoreCapabilities, StoreError, StoreInfo, StoreProvider, StoreResult, Target, Version,
    VersionDependency, VersionFile, async_trait,
};

use crate::api::{
    Api, LONG, SHORT, info_from, matches_text, or_default, parse_loader, same_origin, segment,
};
use crate::modrinth::title_case;

pub const SPEC_VERSION: u32 = 1;
const CATALOG_LIMIT: usize = 64 * 1024 * 1024;
/// How long a parsed catalog is reused before the server is asked again.
const CATALOG_AGE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Static,
    Dynamic,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestAuth {
    /// `none`, `bearer`, `bearer_optional`, `header` or `header_optional`.
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    /// Page where users get their token.
    #[serde(default, rename = "loginUrl", skip_serializing_if = "Option::is_none")]
    pub login_url: Option<String>,
}

/// `xcstore.json`, the file a store is added with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub spec_version: u32,
    pub id: String,
    pub name: String,
    #[serde(default, deserialize_with = "or_default")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent_color: Option<String>,
    pub mode: Mode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub static_catalog_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth: Option<ManifestAuth>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key_ed25519: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    pub capabilities: Vec<String>,
    #[serde(default, deserialize_with = "or_default")]
    pub content_types: Vec<String>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawProject {
    id: String,
    #[serde(default)]
    slug: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    title: String,
    #[serde(default, deserialize_with = "or_default")]
    summary: String,
    #[serde(default, deserialize_with = "or_default")]
    author: String,
    #[serde(default)]
    icon_url: Option<String>,
    #[serde(default)]
    downloads: Option<u64>,
    #[serde(default)]
    published: Option<String>,
    #[serde(default)]
    updated: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    creators: Vec<RawCreator>,
    #[serde(default, deserialize_with = "or_default")]
    categories: Vec<String>,
    #[serde(default, deserialize_with = "or_default")]
    body: String,
    #[serde(default, deserialize_with = "or_default")]
    gallery: Vec<RawImage>,
    #[serde(default, deserialize_with = "or_default")]
    links: RawLinks,
    #[serde(default)]
    license: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    mc_versions: Vec<String>,
    #[serde(default, deserialize_with = "or_default")]
    loaders: Vec<String>,
    /// Only in static catalogs.
    #[serde(default, deserialize_with = "or_default")]
    versions: Vec<RawVersion>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawImage {
    url: String,
    #[serde(default)]
    thumbnail_url: Option<String>,
    #[serde(default)]
    title: Option<String>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCreator {
    name: String,
    #[serde(default, deserialize_with = "or_default")]
    role: String,
    #[serde(default)]
    picture_url: Option<String>,
    #[serde(default)]
    page_url: Option<String>,
}

#[derive(Clone, Default, Deserialize)]
struct RawLinks {
    #[serde(default)]
    page: Option<String>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    issues: Option<String>,
    #[serde(default)]
    wiki: Option<String>,
    #[serde(default)]
    discord: Option<String>,
    #[serde(default)]
    donate: Option<String>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawVersion {
    id: String,
    #[serde(default)]
    project_id: Option<String>,
    name: String,
    #[serde(default)]
    channel: Option<String>,
    #[serde(default, deserialize_with = "or_default")]
    mc_versions: Vec<String>,
    #[serde(default, deserialize_with = "or_default")]
    loaders: Vec<String>,
    #[serde(default)]
    published: Option<String>,
    #[serde(default)]
    downloads: Option<u64>,
    #[serde(default)]
    changelog: Option<String>,
    files: Vec<RawFile>,
    #[serde(default, deserialize_with = "or_default")]
    dependencies: Vec<RawDependency>,
}

#[derive(Clone, Deserialize)]
struct RawFile {
    name: String,
    url: String,
    #[serde(default)]
    size: Option<u64>,
    hashes: FileHashes,
    /// Only for scripts; servers use the store's sign-in.
    #[serde(default, deserialize_with = "or_default")]
    headers: BTreeMap<String, String>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawDependency {
    #[serde(default)]
    store: Option<String>,
    #[serde(default)]
    project_id: Option<String>,
    #[serde(default)]
    version_id: Option<String>,
    kind: String,
}

#[derive(Deserialize)]
struct Catalog {
    projects: Vec<RawProject>,
}

#[derive(Deserialize)]
struct RawPage {
    items: Vec<RawProject>,
    total: usize,
}

#[derive(Deserialize)]
struct RawVersions {
    versions: Vec<RawVersion>,
}

#[derive(Deserialize)]
struct RawLookup {
    versions: HashMap<String, Value>,
}

#[derive(Deserialize)]
struct RawCategories {
    categories: Vec<RawCategory>,
}

#[derive(Deserialize)]
struct RawCategory {
    id: String,
    name: String,
}

type CachedCatalog = Option<(Instant, Arc<Catalog>)>;

/// A store whose answers come from a script instead of a server. The script speaks the same
/// JSON as a dynamic server.
#[async_trait]
pub trait StoreScript: Send + Sync {
    /// Call a function of the script. [`StoreError::Unsupported`] if it does not have it.
    async fn call(&self, function: &'static str, args: Vec<Value>) -> StoreResult<Value>;

    /// Whether the user allowed the script to use this server.
    fn may_use(&self, url: &Url) -> bool;

    /// Put secrets into a header's text.
    fn fill_secrets(&self, text: &str) -> String;
}

enum Source {
    Catalog(Mutex<CachedCatalog>),
    Server(Api),
    Script(Arc<dyn StoreScript>),
}

/// A question to a dynamic store, for servers and for scripts.
struct Question {
    path: String,
    params: Vec<(&'static str, String)>,
    ttl: i64,
    function: &'static str,
    args: Vec<Value>,
}

pub struct XcStore {
    info: StoreInfo,
    net: NetClient,
    source: Source,
    headers: Headers,
    /// Address of the catalog, or the API's base with a slash at the end.
    base: String,
    /// Key the user accepted when adding the store. It never changes on its own.
    pinned_key: Option<String>,
}

/// HTTPS everywhere. Plain HTTP only on this computer, or in the local network if the user
/// allowed it.
pub(crate) fn check_url(raw: &str, allow_lan: bool) -> StoreResult<Url> {
    let forbidden = || StoreError::ForbiddenUrl(raw.to_string());
    let url = Url::parse(raw).map_err(|_| forbidden())?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(forbidden());
    }
    match (url.scheme(), url.host()) {
        ("https", Some(_)) => Ok(url),
        ("http", Some(host)) if is_this_computer(&host) || (allow_lan && is_local(&host)) => {
            Ok(url)
        }
        _ => Err(forbidden()),
    }
}

fn is_this_computer(host: &Host<&str>) -> bool {
    match host {
        Host::Domain(name) => name.eq_ignore_ascii_case("localhost"),
        Host::Ipv4(ip) => ip.is_loopback(),
        Host::Ipv6(ip) => ip.is_loopback(),
    }
}

fn is_local(host: &Host<&str>) -> bool {
    match host {
        Host::Domain(name) => {
            let name = name.to_ascii_lowercase();
            !name.contains('.')
                || [".local", ".lan", ".home.arpa"].iter().any(|suffix| name.ends_with(suffix))
        }
        Host::Ipv4(ip) => ip.is_private() || ip.is_link_local(),
        Host::Ipv6(ip) => ip.is_unique_local() || ip.is_unicast_link_local(),
    }
}

/// Check the content of a `.sig` file.
pub fn check_signature(key: &str, signature: &[u8], data: &[u8]) -> StoreResult<()> {
    xcvoxel_net::verify_signature(key, &String::from_utf8_lossy(signature), data)
        .map_err(|_| StoreError::BadSignature)
}

impl Manifest {
    /// Parse and check a manifest that was loaded from `url`.
    pub fn parse(url: &str, bytes: &[u8], allow_lan: bool) -> StoreResult<Self> {
        let invalid = |what: String| StoreError::InvalidAnswer(what);
        let mut manifest: Self =
            serde_json::from_slice(bytes).map_err(|err| invalid(err.to_string()))?;
        if manifest.spec_version != SPEC_VERSION {
            return Err(invalid(format!("unknown specVersion {}", manifest.spec_version)));
        }
        let valid_id = |id: &str| {
            !id.is_empty()
                && id.len() <= 64
                && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        };
        if !valid_id(&manifest.id) || manifest.name.trim().is_empty() {
            return Err(invalid("the store needs a valid id and a name".into()));
        }
        // Addresses may be relative to the manifest.
        let base = check_url(url, allow_lan)?;
        let absolute = |raw: &Option<String>| -> StoreResult<Option<String>> {
            let Some(raw) = raw.as_deref().filter(|raw| !raw.is_empty()) else { return Ok(None) };
            let joined = base.join(raw).map_err(|_| StoreError::ForbiddenUrl(raw.to_string()))?;
            check_url(joined.as_str(), allow_lan)?;
            Ok(Some(joined.into()))
        };
        manifest.api_base = absolute(&manifest.api_base)?;
        manifest.static_catalog_url = absolute(&manifest.static_catalog_url)?;
        manifest.icon_url = absolute(&manifest.icon_url)?;
        let present = match manifest.mode {
            Mode::Static => manifest.static_catalog_url.is_some(),
            Mode::Dynamic => manifest.api_base.is_some(),
        };
        if !present {
            return Err(invalid("the manifest does not say where the store's data is".into()));
        }
        if let Some(key) = &manifest.public_key_ed25519
            && BASE64.decode(key.trim()).map_or(true, |key| key.len() != 32)
        {
            return Err(invalid("publicKeyEd25519 is not a valid key".into()));
        }
        Ok(manifest)
    }

    fn content_types(&self) -> Vec<ContentType> {
        let known: Vec<ContentType> =
            self.content_types.iter().filter_map(|name| parse_content_type(name)).collect();
        if known.is_empty() { vec![ContentType::Mod, ContentType::Modpack] } else { known }
    }

    fn can(&self, capability: &str) -> bool {
        self.capabilities.iter().any(|name| name == capability)
    }
}

pub fn parse_content_type(name: &str) -> Option<ContentType> {
    let name: String = name.chars().filter(char::is_ascii_alphanumeric).collect();
    ContentType::ALL
        .into_iter()
        .find(|content| content.as_str().replace('_', "").eq_ignore_ascii_case(&name))
}

/// How the protocol writes content types: `resourcepack`, not `resource_pack`.
fn type_name(content: ContentType) -> String {
    content.as_str().replace('_', "")
}

impl XcStore {
    pub fn new(
        net: &NetClient,
        record: &StoreConfigRecord,
        manifest: &Manifest,
        headers: Headers,
    ) -> StoreResult<Self> {
        let is_static = manifest.mode == Mode::Static;
        let base = if is_static { &manifest.static_catalog_url } else { &manifest.api_base };
        let mut base = base
            .clone()
            .ok_or_else(|| StoreError::InvalidAnswer("the manifest is incomplete".into()))?;
        if !is_static && !base.ends_with('/') {
            base.push('/');
        }
        let capabilities = StoreCapabilities {
            identify: is_static || manifest.can("hash_sha512"),
            batch_updates: is_static || manifest.can("updates"),
            lookup_by_slug: true,
            ..StoreCapabilities::default()
        };
        Ok(Self {
            info: info_from(record, manifest.content_types(), capabilities),
            net: net.clone(),
            source: if is_static {
                Source::Catalog(Mutex::new(None))
            } else {
                Source::Server(Api::new(net, &base, headers.clone()))
            },
            headers,
            base,
            pinned_key: manifest.public_key_ed25519.clone(),
        })
    }

    /// A store that lives in a plugin.
    pub fn from_script(
        net: &NetClient,
        record: &StoreConfigRecord,
        content_types: Vec<ContentType>,
        capabilities: StoreCapabilities,
        script: Arc<dyn StoreScript>,
    ) -> Self {
        Self {
            info: info_from(record, content_types, capabilities),
            net: net.clone(),
            source: Source::Script(script),
            headers: Headers::new(),
            base: String::new(),
            pinned_key: None,
        }
    }

    async fn ask<T: DeserializeOwned>(&self, question: Question) -> StoreResult<T> {
        match &self.source {
            Source::Server(api) => api.get(&question.path, &question.params, question.ttl).await,
            // Nobody knows whether a plugin needs the internet for its answer.
            Source::Script(_) if is_from_disk() => Err(StoreError::from_net(NetError::Offline)),
            Source::Script(script) => {
                let answer = script.call(question.function, question.args).await?;
                serde_json::from_value(answer).map_err(|err| {
                    StoreError::InvalidAnswer(format!("{}: {err}", question.function))
                })
            }
            Source::Catalog(_) => Err(StoreError::Unsupported(question.function)),
        }
    }

    async fn catalog(&self) -> StoreResult<Option<Arc<Catalog>>> {
        let Source::Catalog(cache) = &self.source else { return Ok(None) };
        let cached = cache.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some((loaded, catalog)) = cached
            && loaded.elapsed() < CATALOG_AGE
        {
            return Ok(Some(catalog));
        }
        let bytes = self
            .net
            .get_bytes_cached_with(&self.base, &self.headers, 0)
            .await
            .map_err(StoreError::from_net)?;
        if bytes.len() > CATALOG_LIMIT {
            return Err(StoreError::InvalidAnswer("the catalog is too large".into()));
        }
        if let Some(key) = &self.pinned_key {
            let signature = self
                .net
                .get_bytes_cached_with(&format!("{}.sig", self.base), &self.headers, 0)
                .await
                .map_err(|_| StoreError::BadSignature)?;
            check_signature(key, &signature, &bytes)?;
        }
        let catalog: Catalog = serde_json::from_slice(&bytes)
            .map_err(|err| StoreError::InvalidAnswer(err.to_string()))?;
        let catalog = Arc::new(catalog);
        if !is_from_disk() {
            *cache.lock().unwrap_or_else(|e| e.into_inner()) =
                Some((Instant::now(), catalog.clone()));
        }
        Ok(Some(catalog))
    }

    /// Make a link absolute. The store may only point to HTTPS or to itself.
    fn link(&self, raw: &str) -> Option<String> {
        if matches!(self.source, Source::Script(_)) {
            let url = Url::parse(raw).ok()?;
            return (url.scheme() == "https").then(|| url.into());
        }
        let joined = Url::parse(&self.base).ok()?.join(raw).ok()?;
        let safe = joined.scheme() == "https" || same_origin(&self.base, joined.as_str());
        safe.then(|| joined.into())
    }

    /// A link the launcher opens on its own, like images and files. Scripts are limited to the
    /// servers they asked for.
    fn asset(&self, raw: &str) -> Option<String> {
        if let Source::Script(script) = &self.source {
            let url = Url::parse(raw).ok()?;
            return script.may_use(&url).then(|| url.into());
        }
        self.link(raw)
    }

    fn summary(&self, raw: &RawProject) -> Option<ProjectSummary> {
        let picture = raw.gallery.first().map(|image| image.url.as_str());
        Some(ProjectSummary {
            slug: raw.slug.clone().unwrap_or_else(|| raw.id.clone()),
            summary: raw.summary.clone(),
            author: raw.author.clone(),
            icon_url: raw.icon_url.as_deref().and_then(|url| self.asset(url)),
            picture_url: picture.and_then(|url| self.asset(url)),
            downloads: raw.downloads,
            updated: raw.updated.as_deref().and_then(parse_rfc3339),
            categories: raw.categories.iter().map(|name| title_case(name)).collect(),
            loaders: raw.loaders.iter().filter_map(|name| parse_loader(name)).collect(),
            page_url: raw.links.page.as_deref().and_then(|url| self.link(url)),
            ..ProjectSummary::new(
                &self.info.id,
                &raw.id,
                &raw.title,
                parse_content_type(&raw.kind)?,
            )
        })
    }

    fn version_from(&self, project_id: &str, raw: RawVersion) -> StoreResult<Version> {
        let files = raw
            .files
            .into_iter()
            .map(|file| {
                if file.hashes.sha256.is_none() && file.hashes.sha512.is_none() {
                    return Err(StoreError::InvalidAnswer(format!(
                        "{} has neither a sha256 nor a sha512 checksum",
                        file.name
                    )));
                }
                let url = self
                    .asset(&file.url)
                    .ok_or_else(|| StoreError::ForbiddenUrl(file.url.clone()))?;
                let headers = match &self.source {
                    Source::Script(script) => file
                        .headers
                        .into_iter()
                        .map(|(name, value)| (name, script.fill_secrets(&value)))
                        .collect(),
                    _ if same_origin(&self.base, &url) => self.headers.clone(),
                    _ => Vec::new(),
                };
                Ok(VersionFile {
                    file_name: file.name,
                    source: FileSource::Direct { urls: vec![url], headers },
                    size: file.size,
                    hashes: file.hashes,
                    fingerprint: None,
                })
            })
            .collect::<StoreResult<Vec<_>>>()?;
        Ok(Version {
            store_id: self.info.id.clone(),
            project_id: raw
                .project_id
                .filter(|id| !id.is_empty())
                .unwrap_or_else(|| project_id.to_string()),
            id: raw.id,
            name: raw.name,
            channel: match raw.channel.as_deref() {
                Some("alpha") => ReleaseChannel::Alpha,
                Some("beta") => ReleaseChannel::Beta,
                _ => ReleaseChannel::Release,
            },
            mc_versions: raw.mc_versions,
            loaders: raw.loaders.iter().filter_map(|name| parse_loader(name)).collect(),
            published: raw.published.as_deref().and_then(parse_rfc3339),
            downloads: raw.downloads,
            changelog: raw.changelog.filter(|text| !text.trim().is_empty()),
            files,
            dependencies: raw
                .dependencies
                .into_iter()
                .filter_map(|dep| {
                    Some(VersionDependency {
                        store_id: dep.store,
                        project_id: dep.project_id,
                        version_id: dep.version_id,
                        kind: match dep.kind.as_str() {
                            "required" => DependencyKind::Required,
                            "optional" => DependencyKind::Optional,
                            "incompatible" => DependencyKind::Incompatible,
                            "embedded" => DependencyKind::Embedded,
                            _ => return None,
                        },
                    })
                })
                .collect(),
        })
    }

    fn details(&self, raw: RawProject) -> StoreResult<ProjectDetails> {
        let summary = self.summary(&raw).ok_or_else(|| {
            StoreError::InvalidAnswer(format!("unknown project type '{}'", raw.kind))
        })?;
        let mut mc_versions = raw.mc_versions;
        let mut loaders: Vec<_> =
            raw.loaders.iter().filter_map(|name| parse_loader(name)).collect();
        for version in &raw.versions {
            for mc in &version.mc_versions {
                if !mc_versions.contains(mc) {
                    mc_versions.push(mc.clone());
                }
            }
            for loader in version.loaders.iter().filter_map(|name| parse_loader(name)) {
                if !loaders.contains(&loader) {
                    loaders.push(loader);
                }
            }
        }
        let links = raw.links;
        Ok(ProjectDetails {
            gallery: raw
                .gallery
                .into_iter()
                .filter_map(|image| {
                    let url = self.asset(&image.url)?;
                    let thumbnail = image.thumbnail_url.and_then(|url| self.asset(&url));
                    Some(GalleryImage {
                        thumbnail_url: thumbnail.unwrap_or_else(|| url.clone()),
                        url,
                        title: image.title,
                    })
                })
                .collect(),
            links: [
                (LinkKind::Page, links.page),
                (LinkKind::Source, links.source),
                (LinkKind::Issues, links.issues),
                (LinkKind::Wiki, links.wiki),
                (LinkKind::Discord, links.discord),
                (LinkKind::Donate, links.donate),
            ]
            .into_iter()
            .filter_map(|(kind, url)| Some((kind, self.link(&url?)?)))
            .collect(),
            license: raw.license,
            mc_versions,
            loaders,
            published: raw.published.as_deref().and_then(parse_rfc3339),
            creators: raw
                .creators
                .into_iter()
                .map(|creator| Creator {
                    picture_url: creator.picture_url.and_then(|url| self.asset(&url)),
                    page_url: creator.page_url.and_then(|url| self.link(&url)),
                    name: creator.name,
                    role: creator.role,
                })
                .collect(),
            ..ProjectDetails::new(summary, FormattedText::Markdown(raw.body))
        })
    }

    async fn by_hash(
        &self,
        path: &str,
        function: &'static str,
        files: &[LocalFile],
        filter: Option<(ContentType, &Target)>,
    ) -> StoreResult<HashMap<usize, Version>> {
        let hashes: Vec<&str> = files.iter().map(|file| file.sha512.as_str()).collect();
        let mut body = json!({ "algorithm": "sha512", "hashes": hashes });
        if let Some((content, target)) = filter {
            body["type"] = json!(type_name(content));
            body["mcVersion"] = json!(target.mc_version);
            if !target.extra_mc_versions.is_empty() {
                body["mcVersions"] = json!(target.all_mc_versions());
            }
            body["loaders"] = json!(target.loaders.iter().map(|l| l.as_str()).collect::<Vec<_>>());
        }
        let mut answer: RawLookup = match &self.source {
            Source::Server(api) => api.post(path, &body).await?,
            Source::Script(script) => {
                let answer = script.call(function, vec![body]).await?;
                serde_json::from_value(answer)
                    .map_err(|err| StoreError::InvalidAnswer(format!("{function}: {err}")))?
            }
            Source::Catalog(_) => return Err(StoreError::Unsupported(function)),
        };
        let mut found = HashMap::new();
        for (index, file) in files.iter().enumerate() {
            let Some(raw) = answer.versions.remove(&file.sha512) else { continue };
            // An unusable version, or one of no project, is as good as none.
            let version = serde_json::from_value(raw).ok();
            let version = version.and_then(|raw| self.version_from("", raw).ok());
            let version = version.filter(|version| !version.project_id.is_empty());
            found.extend(version.map(|version| (index, version)));
        }
        Ok(found)
    }

    /// The project and version of a file in a static catalog.
    fn find_file<'a>(
        catalog: &'a Catalog,
        file: &LocalFile,
    ) -> Option<(&'a RawProject, &'a RawVersion)> {
        let same = |hash: &Option<String>, wanted: &str| {
            hash.as_deref().is_some_and(|hash| hash.eq_ignore_ascii_case(wanted))
        };
        catalog.projects.iter().find_map(|project| {
            let version = project.versions.iter().find(|version| {
                version.files.iter().any(|known| {
                    same(&known.hashes.sha512, &file.sha512)
                        || same(&known.hashes.sha1, &file.sha1)
                        || same(&known.hashes.sha256, &file.sha256)
                })
            })?;
            Some((project, version))
        })
    }

    fn versions_of(
        &self,
        project: &RawProject,
        content_type: ContentType,
        target: &Target,
    ) -> StoreResult<Vec<Version>> {
        let mut versions = project
            .versions
            .iter()
            .map(|raw| self.version_from(&project.id, raw.clone()))
            .collect::<StoreResult<Vec<_>>>()?;
        versions.retain(|version| target.accepts(version, content_type));
        versions.sort_by_key(|version| std::cmp::Reverse(version.published));
        Ok(versions)
    }
}

/// Whether a project of a static catalog fits the filters of a search.
fn fits(project: &RawProject, query: &SearchQuery) -> bool {
    if parse_content_type(&project.kind) != Some(query.content_type)
        || !query.filters.iter().all(|wanted| project.categories.contains(wanted))
    {
        return false;
    }
    let slug = project.slug.as_deref().unwrap_or_default();
    let tags = project.categories.join(" ");
    let fields = [project.title.as_str(), slug, &project.summary, &project.author, &tags];
    if !matches_text(&query.text, &fields) {
        return false;
    }
    project.versions.iter().any(|version| {
        let loaders: Vec<_> =
            version.loaders.iter().filter_map(|name| parse_loader(name)).collect();
        query.accepts(&version.mc_versions, &loaders)
    })
}

#[async_trait]
impl StoreProvider for XcStore {
    fn info(&self) -> &StoreInfo {
        &self.info
    }

    async fn search(&self, query: &SearchQuery) -> StoreResult<SearchPage> {
        let Some(catalog) = self.catalog().await? else {
            let (sort, order) = (query.sort.as_str(), if query.reversed { "asc" } else { "desc" });
            let mut params = vec![
                ("q", query.text.clone()),
                ("type", type_name(query.content_type)),
                ("sort", sort.to_string()),
                ("order", order.to_string()),
                ("offset", query.offset.to_string()),
                ("limit", query.limit.to_string()),
            ];
            params.extend(query.mc_versions.iter().map(|version| ("mcVersion", version.clone())));
            params.extend(query.loaders.iter().map(|l| ("loader", l.as_str().to_string())));
            params.extend(query.filters.iter().map(|id| ("category", id.clone())));
            let args = json!({
                "text": query.text,
                "type": type_name(query.content_type),
                "sort": sort,
                "order": order,
                "offset": query.offset,
                "limit": query.limit,
                "mcVersions": query.mc_versions,
                "loaders": query.loaders.iter().map(|l| l.as_str()).collect::<Vec<_>>(),
                "categories": query.filters,
            });
            let page: RawPage = self
                .ask(Question {
                    path: "/search".into(),
                    params,
                    ttl: SHORT,
                    function: "search",
                    args: vec![args],
                })
                .await?;
            let items = page.items.iter().filter_map(|raw| self.summary(raw)).collect();
            return Ok(SearchPage { items, total: page.total });
        };
        let mut found: Vec<ProjectSummary> = catalog
            .projects
            .iter()
            .filter(|project| fits(project, query))
            .filter_map(|project| self.summary(project))
            .collect();
        match query.sort {
            // Titles that begin with the search text first, otherwise the catalog's own order.
            SortBy::Relevance => {
                let text = query.text.trim().to_lowercase();
                found.sort_by_key(|project| !project.title.to_lowercase().starts_with(&text));
            }
            SortBy::Downloads | SortBy::Follows => {
                found.sort_by_key(|p| std::cmp::Reverse(p.downloads));
            }
            SortBy::Updated | SortBy::Newest => {
                found.sort_by_key(|p| std::cmp::Reverse(p.updated));
            }
        }
        let total = found.len();
        Ok(SearchPage { items: query.page_of(found), total })
    }

    fn may_show(&self, url: &str) -> bool {
        match &self.source {
            Source::Script(script) => Url::parse(url).is_ok_and(|url| script.may_use(&url)),
            _ => true,
        }
    }

    async fn project(&self, id: &str) -> StoreResult<ProjectDetails> {
        let raw = if let Some(catalog) = self.catalog().await? {
            let found =
                catalog.projects.iter().find(|p| p.id == id || p.slug.as_deref() == Some(id));
            found.cloned().ok_or_else(|| StoreError::NotFound(id.to_string()))?
        } else {
            self.ask(Question {
                path: format!("/projects/{}", segment(id)),
                params: Vec::new(),
                ttl: SHORT,
                function: "project",
                args: vec![json!(id)],
            })
            .await?
        };
        self.details(raw)
    }

    async fn versions(
        &self,
        project_id: &str,
        content_type: ContentType,
        target: &Target,
    ) -> StoreResult<Vec<Version>> {
        let Some(catalog) = self.catalog().await? else {
            let mut params = vec![("type", type_name(content_type))];
            if target.extra_mc_versions.is_empty() {
                params
                    .extend(target.mc_version.iter().map(|version| ("mcVersion", version.clone())));
            }
            params.extend(target.loaders.iter().map(|l| ("loader", l.as_str().to_string())));
            let path = format!("/projects/{}/versions", segment(project_id));
            let mut filter = json!({
                "type": type_name(content_type),
                "mcVersion": if target.extra_mc_versions.is_empty() { &target.mc_version } else { &None },
                "loaders": target.loaders.iter().map(|l| l.as_str()).collect::<Vec<_>>(),
            });
            if !target.extra_mc_versions.is_empty() {
                filter["mcVersions"] = json!(target.all_mc_versions());
            }
            let answer: RawVersions = self
                .ask(Question {
                    path,
                    params,
                    ttl: SHORT,
                    function: "versions",
                    args: vec![json!(project_id), filter],
                })
                .await?;
            let mut versions = answer
                .versions
                .into_iter()
                .map(|raw| self.version_from(project_id, raw))
                .collect::<StoreResult<Vec<_>>>()?;
            // Do not rely on the server's filters.
            versions.retain(|version| target.accepts(version, content_type));
            versions.sort_by_key(|version| std::cmp::Reverse(version.published));
            return Ok(versions);
        };
        let project = catalog
            .projects
            .iter()
            .find(|project| project.id == project_id)
            .ok_or_else(|| StoreError::NotFound(project_id.to_string()))?;
        self.versions_of(project, content_type, target)
    }

    async fn filters(&self, content_type: ContentType) -> StoreResult<Vec<FilterGroup>> {
        let Some(catalog) = self.catalog().await? else {
            let answer: StoreResult<RawCategories> = self
                .ask(Question {
                    path: "/categories".into(),
                    params: vec![("type", type_name(content_type))],
                    ttl: LONG,
                    function: "categories",
                    args: vec![json!(type_name(content_type))],
                })
                .await;
            return match answer {
                Ok(found) => {
                    let category = |raw: RawCategory| Category { id: raw.id, name: raw.name };
                    Ok(FilterGroup::categories(
                        found.categories.into_iter().map(category).collect(),
                    ))
                }
                // The endpoint is optional.
                Err(StoreError::NotFound(_) | StoreError::Unsupported(_)) => Ok(Vec::new()),
                Err(err) => Err(err),
            };
        };
        let mut names: Vec<&String> = catalog
            .projects
            .iter()
            .filter(|project| parse_content_type(&project.kind) == Some(content_type))
            .flat_map(|project| &project.categories)
            .collect();
        names.sort();
        names.dedup();
        let category = |id: &String| Category { id: id.clone(), name: title_case(id) };
        Ok(FilterGroup::categories(names.into_iter().map(category).collect()))
    }

    async fn identify(&self, files: &[LocalFile]) -> StoreResult<HashMap<usize, Version>> {
        let Some(catalog) = self.catalog().await? else {
            return self.by_hash("/hashes/lookup", "identify", files, None).await;
        };
        let mut found = HashMap::new();
        for (index, file) in files.iter().enumerate() {
            if let Some((project, version)) = Self::find_file(&catalog, file)
                && let Ok(version) = self.version_from(&project.id, version.clone())
            {
                found.insert(index, version);
            }
        }
        Ok(found)
    }

    async fn latest_for(
        &self,
        files: &[LocalFile],
        content_type: ContentType,
        target: &Target,
    ) -> StoreResult<HashMap<usize, Version>> {
        let Some(catalog) = self.catalog().await? else {
            return self.by_hash("/updates", "updates", files, Some((content_type, target))).await;
        };
        let mut found = HashMap::new();
        for (index, file) in files.iter().enumerate() {
            if let Some((project, _)) = Self::find_file(&catalog, file)
                && let Ok(versions) = self.versions_of(project, content_type, target)
            {
                found.extend(xcvoxel_store::resolve::pick(versions).map(|v| (index, v)));
            }
        }
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use ed25519_dalek::{Signer, SigningKey};
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};
    use xcvoxel_core::{LoaderKind, StoreKind, StoreTrustTier};

    use super::*;

    fn record() -> StoreConfigRecord {
        StoreConfigRecord {
            id: "ext".into(),
            name: "Ext".into(),
            kind: StoreKind::XcStoreV1,
            base_url: None,
            enabled: true,
            priority: 1,
            trust_tier: StoreTrustTier::UserAdded,
            accent_color: String::new(),
            config_json: String::new(),
            created_at: 0,
        }
    }

    fn catalog() -> String {
        let version = |id: &str, mc: &str, day: u32| {
            json!({ "id": id, "name": id, "mcVersions": [mc], "loaders": ["fabric"],
                "published": format!("2026-01-{day:02}T00:00:00Z"),
                "files": [{ "name": format!("{id}.jar"), "url": format!("files/{id}.jar"),
                    "hashes": { "sha512": id.repeat(2) } }],
                "dependencies": [{ "store": "modrinth", "projectId": "P7dR8mSH", "kind": "required" }] })
        };
        json!({ "projects": [
            { "id": "p1", "slug": "hello", "type": "mod", "title": "Hello Mod", "author": "Ann",
              "categories": ["utility"], "versions": [version("a1", "1.21", 1), version("a2", "1.21", 2)] },
            { "id": "p2", "type": "resourcepack", "title": "Pack", "versions": [version("b1", "1.21", 1)] },
            { "id": "p3", "type": "mod", "title": "Old", "versions": [version("c1", "1.20", 1)] },
        ]})
        .to_string()
    }

    async fn serve(server: &MockServer, at: &str, body: impl Into<Vec<u8>>) {
        Mock::given(method("GET"))
            .and(path(at))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(body))
            .mount(server)
            .await;
    }

    fn manifest(server: &MockServer, extra: serde_json::Value) -> StoreResult<Manifest> {
        let mut raw = json!({ "specVersion": 1, "id": "ext", "name": "Ext", "mode": "static",
            "staticCatalogUrl": "catalog.json", "contentTypes": ["mod", "resourcepack"] });
        for (key, value) in extra.as_object().expect("object") {
            raw[key] = value.clone();
        }
        Manifest::parse(
            &format!("{}/xcstore.json", server.uri()),
            raw.to_string().as_bytes(),
            false,
        )
    }

    #[tokio::test]
    async fn static_catalogs_are_searched_locally() {
        let server = MockServer::start().await;
        serve(&server, "/catalog.json", catalog()).await;
        let manifest = manifest(&server, json!({})).expect("manifest");
        let net = NetClient::new(None, false).expect("client");
        let store = XcStore::new(&net, &record(), &manifest, Vec::new()).expect("store");

        let mut query = SearchQuery::new(ContentType::Mod);
        assert_eq!(store.search(&query).await.expect("search").total, 2);
        query.mc_versions = vec!["1.21".into()];
        query.loaders = vec![LoaderKind::Fabric];
        query.text = "hello utility".into();
        let page = store.search(&query).await.expect("search");
        assert_eq!(page.items[0].slug, "hello");

        let target = Target::new("1.21", LoaderKind::Fabric);
        let versions = store.versions("p1", ContentType::Mod, &target).await.expect("versions");
        assert_eq!(versions[0].id, "a2");
        assert_eq!(versions[0].dependencies[0].store_id.as_deref(), Some("modrinth"));
        let FileSource::Direct { urls, .. } = &versions[0].files[0].source else {
            panic!("source")
        };
        assert_eq!(urls[0], format!("{}/files/a2.jar", server.uri()));

        let file = LocalFile {
            path: "x.jar".into(),
            sha1: String::new(),
            sha256: String::new(),
            sha512: "a1a1".into(),
            fingerprint: 0,
        };
        let files = [file];
        assert_eq!(store.identify(&files).await.expect("identify")[&0].id, "a1");
        let latest = store.latest_for(&files, ContentType::Mod, &target).await.expect("latest");
        assert_eq!(latest[&0].id, "a2");
    }

    #[tokio::test]
    async fn signed_catalogs_must_not_be_changed() {
        let server = MockServer::start().await;
        let key = SigningKey::from_bytes(&[7; 32]);
        let signature = BASE64.encode(key.sign(catalog().as_bytes()).to_bytes());
        serve(&server, "/catalog.json", catalog()).await;
        serve(&server, "/catalog.json.sig", signature.clone()).await;
        serve(&server, "/changed.json", catalog().replace("Hello", "Evil")).await;
        serve(&server, "/changed.json.sig", signature).await;
        serve(&server, "/unsigned.json", catalog()).await;

        let public = BASE64.encode(key.verifying_key().to_bytes());
        let net = NetClient::new(None, false).expect("client");
        for (file, valid) in
            [("catalog.json", true), ("changed.json", false), ("unsigned.json", false)]
        {
            let extra = json!({ "staticCatalogUrl": file, "publicKeyEd25519": public });
            let manifest = manifest(&server, extra).expect("manifest");
            let store = XcStore::new(&net, &record(), &manifest, Vec::new()).expect("store");
            let result = store.search(&SearchQuery::new(ContentType::Mod)).await;
            assert_eq!(result.is_ok(), valid, "{file}");
        }
    }

    #[tokio::test]
    async fn dynamic_stores_are_asked_for_everything() {
        let server = MockServer::start().await;
        let page = json!({ "total": 40, "items": [
            { "id": "p1", "type": "mod", "title": "Hello", "iconUrl": "/icon.png" }] });
        Mock::given(method("GET"))
            .and(path("/api/search"))
            .and(query_param("q", "hel lo"))
            .and(query_param("type", "mod"))
            .respond_with(ResponseTemplate::new(200).set_body_json(page))
            .mount(&server)
            .await;
        let bad = json!({ "versions": [{ "id": "v", "name": "1", "files": [
            { "name": "a.jar", "url": "https://e.org/a.jar", "hashes": { "sha1": "aa" } }] }] });
        serve(&server, "/api/projects/p1/versions", bad.to_string()).await;

        let manifest =
            manifest(&server, json!({ "mode": "dynamic", "apiBase": "/api" })).expect("manifest");
        let net = NetClient::new(None, false).expect("client");
        let store = XcStore::new(&net, &record(), &manifest, Vec::new()).expect("store");
        let query = SearchQuery { text: "hel lo".into(), ..SearchQuery::new(ContentType::Mod) };
        let page = store.search(&query).await.expect("search");
        assert_eq!(page.total, 40);
        assert_eq!(page.items[0].icon_url, Some(format!("{}/icon.png", server.uri())));

        let versions = store.versions("p1", ContentType::Mod, &Target::default()).await;
        assert!(versions.is_err(), "weak checksums are not enough");
    }

    #[tokio::test]
    async fn one_bad_answer_does_not_spoil_the_others() {
        let server = MockServer::start().await;
        let version = |id: &str, project: Option<&str>| {
            json!({ "id": id, "name": id, "projectId": project,
                "files": [{ "name": "a.jar", "url": "https://e.org/a.jar", "hashes": { "sha512": "a" } }] })
        };
        let answer = json!({ "versions": {
            "good": version("v1", Some("p1")), "homeless": version("v2", None),
            "empty": version("v3", Some("")), "broken": { "id": 5 },
        } });
        Mock::given(path("/api/hashes/lookup"))
            .respond_with(ResponseTemplate::new(200).set_body_json(answer))
            .mount(&server)
            .await;
        let manifest =
            manifest(&server, json!({ "mode": "dynamic", "apiBase": "/api" })).expect("manifest");
        let net = NetClient::new(None, false).expect("client");
        let store = XcStore::new(&net, &record(), &manifest, Vec::new()).expect("store");
        let files = ["homeless", "good", "broken", "empty"].map(|hash| LocalFile {
            path: "x.jar".into(),
            sha1: String::new(),
            sha256: String::new(),
            sha512: hash.into(),
            fingerprint: 0,
        });
        let found = store.identify(&files).await.expect("identify");
        assert_eq!((found.len(), found[&1].project_id.as_str()), (1, "p1"));
    }

    struct Script;

    #[async_trait]
    impl StoreScript for Script {
        async fn call(&self, function: &'static str, _: Vec<Value>) -> StoreResult<Value> {
            Err(StoreError::Unsupported(function))
        }

        fn may_use(&self, url: &Url) -> bool {
            url.host_str() == Some("e.org")
        }

        fn fill_secrets(&self, text: &str) -> String {
            text.to_string()
        }
    }

    #[test]
    fn texts_of_plugins_only_show_pictures_of_allowed_servers() {
        let net = NetClient::new(None, false).expect("client");
        let (can, script) = (StoreCapabilities::default(), Arc::new(Script));
        let store = XcStore::from_script(&net, &record(), vec![ContentType::Mod], can, script);
        assert!(store.may_show("https://e.org/a.png"));
        assert!(!store.may_show("https://other.org/a.png") && !store.may_show("a.png"));
    }

    #[test]
    fn plain_http_is_only_for_the_local_network() {
        assert!(check_url("https://example.org/xcstore.json", false).is_ok());
        assert!(check_url("http://localhost:8080/", false).is_ok());
        assert!(check_url("http://127.0.0.1/", false).is_ok());
        assert!(check_url("http://192.168.1.5/", false).is_err());
        assert!(check_url("http://192.168.1.5/", true).is_ok());
        assert!(check_url("http://nas.lan/", true).is_ok());
        assert!(check_url("http://example.org/", true).is_err());
        assert!(check_url("ftp://example.org/", true).is_err());
        assert!(check_url("https://user:pw@example.org/", true).is_err());
    }

    #[test]
    fn incomplete_manifests_are_refused() {
        let parse = |raw: serde_json::Value| {
            Manifest::parse("https://e.org/xcstore.json", raw.to_string().as_bytes(), false)
        };
        let base = json!({ "specVersion": 1, "id": "a", "name": "A", "mode": "static",
            "staticCatalogUrl": "c.json" });
        let with = |key: &str, value: serde_json::Value| {
            let mut raw = base.clone();
            raw[key] = value;
            raw
        };
        assert!(parse(base.clone()).is_ok());
        assert!(parse(with("specVersion", json!(2))).is_err());
        assert!(parse(with("id", json!("../a"))).is_err());
        assert!(parse(with("mode", json!("dynamic"))).is_err());
        assert!(parse(with("staticCatalogUrl", json!("http://e.org/c.json"))).is_err());
        assert!(parse(with("publicKeyEd25519", json!("abc"))).is_err());
    }
}
