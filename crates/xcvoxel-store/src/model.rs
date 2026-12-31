//! Store data in one shape, no matter where it comes from.

use std::path::{Path, PathBuf};

use xcvoxel_core::{ContentType, LoaderKind};
use xcvoxel_net::{
    FileHashes, HashAlgorithm, Headers, NetResult, curseforge_fingerprint, hash_bytes,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum SortBy {
    #[default]
    Relevance,
    Downloads,
    Follows,
    Updated,
    Newest,
}

impl SortBy {
    /// Name in the open store protocol.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Relevance => "relevance",
            Self::Downloads => "downloads",
            Self::Follows => "follows",
            Self::Updated => "updated",
            Self::Newest => "newest",
        }
    }
}

/// How a searched project relates to an entry in [`SearchQuery::depends_on`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum DependencyFilterKind {
    /// Required dependency (`required_dependency_project_ids`).
    #[default]
    Required,
    /// Optional dependency (`optional_dependency_project_ids`).
    Optional,
    /// Required or optional dependency (for modpacks: included/compatible project).
    Any,
}

/// One project filter inside [`SearchQuery::depends_on`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DependencyFilter {
    pub project_id: String,
    pub kind: DependencyFilterKind,
}

impl DependencyFilter {
    pub fn required(project_id: impl Into<String>) -> Self {
        Self { project_id: project_id.into(), kind: DependencyFilterKind::Required }
    }

    pub fn optional(project_id: impl Into<String>) -> Self {
        Self { project_id: project_id.into(), kind: DependencyFilterKind::Optional }
    }

    pub fn any(project_id: impl Into<String>) -> Self {
        Self { project_id: project_id.into(), kind: DependencyFilterKind::Any }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchQuery {
    pub text: String,
    pub content_type: ContentType,
    /// Any of these is fine.
    pub mc_versions: Vec<String>,
    /// Any of these is fine. Only used for mods and modpacks.
    pub loaders: Vec<LoaderKind>,
    pub without_loaders: Vec<LoaderKind>,
    /// Ids from [`crate::StoreProvider::filters`]; all have to match.
    pub filters: Vec<String>,
    /// Ids of filters that must not match.
    pub without: Vec<String>,
    /// Projects it needs (required/optional/any) or, as a modpack, contains.
    pub depends_on: Vec<DependencyFilter>,
    /// Release channels to match (empty accepts all).
    pub release_types: Vec<ReleaseChannel>,
    pub sort: SortBy,
    /// Start with the last one.
    pub reversed: bool,
    pub offset: usize,
    pub limit: usize,
}

impl SearchQuery {
    pub fn new(content_type: ContentType) -> Self {
        Self {
            text: String::new(),
            content_type,
            mc_versions: Vec::new(),
            loaders: Vec::new(),
            without_loaders: Vec::new(),
            filters: Vec::new(),
            without: Vec::new(),
            depends_on: Vec::new(),
            release_types: Vec::new(),
            sort: SortBy::default(),
            reversed: false,
            offset: 0,
            limit: 20,
        }
    }

    /// Cut the wanted page out of everything that was found, sorted the usual way around.
    pub fn page_of<T>(&self, mut all: Vec<T>) -> Vec<T> {
        if self.reversed {
            all.reverse();
        }
        all.into_iter().skip(self.offset).take(self.limit).collect()
    }

    /// Whether something for these Minecraft versions and loaders is wanted. Empty lists fit
    /// everything.
    pub fn accepts(&self, mc_versions: &[String], loaders: &[LoaderKind]) -> bool {
        fn overlap<T: PartialEq>(wanted: &[T], found: &[T]) -> bool {
            wanted.is_empty() || found.is_empty() || wanted.iter().any(|one| found.contains(one))
        }
        let loader_matters = matches!(self.content_type, ContentType::Mod | ContentType::Modpack);
        overlap(&self.mc_versions, mc_versions)
            && (!loader_matters || overlap(&self.loaders, loaders))
    }
}

/// What a group of filters is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FilterKind {
    /// `client` and `server`. The interface translates these names, and those of details and
    /// disclosures.
    Environment,
    /// Loaders of shaders. Those of mods are the same in all stores.
    Loader,
    Category,
    Feature,
    Resolution,
    Performance,
    /// `open_source` and `more_files`.
    Details,
    /// What authors have to disclose, such as telemetry. Useful to leave projects out.
    Disclosure,
}

/// Filters of a store for one kind of content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterGroup {
    pub kind: FilterKind,
    pub options: Vec<Category>,
}

impl FilterGroup {
    pub fn categories(options: Vec<Category>) -> Vec<Self> {
        match options.is_empty() {
            true => Vec::new(),
            false => vec![Self { kind: FilterKind::Category, options }],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Category {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectSummary {
    pub store_id: String,
    pub id: String,
    pub slug: String,
    pub title: String,
    pub summary: String,
    pub author: String,
    pub icon_url: Option<String>,
    /// Large picture that shows the project.
    pub picture_url: Option<String>,
    pub downloads: Option<u64>,
    pub follows: Option<u64>,
    pub updated: Option<i64>,
    pub categories: Vec<String>,
    pub loaders: Vec<LoaderKind>,
    pub side: Option<Side>,
    pub content_type: ContentType,
    pub page_url: Option<String>,
}

impl ProjectSummary {
    pub fn new(
        store_id: &str,
        id: impl Into<String>,
        title: impl Into<String>,
        content_type: ContentType,
    ) -> Self {
        let id = id.into();
        Self {
            store_id: store_id.to_string(),
            slug: id.clone(),
            id,
            title: title.into(),
            summary: String::new(),
            author: String::new(),
            icon_url: None,
            picture_url: None,
            downloads: None,
            follows: None,
            updated: None,
            categories: Vec::new(),
            loaders: Vec::new(),
            side: None,
            content_type,
            page_url: None,
        }
    }

    /// Whether this is the same project of the same store.
    pub fn is(&self, other: &Self) -> bool {
        self.store_id == other.store_id && self.id == other.id
    }
}

/// Where a project has to be installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Client,
    Server,
    Both,
    /// One of them is enough.
    Either,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchPage {
    pub items: Vec<ProjectSummary>,
    pub total: usize,
}

/// Description or changelog, as its store sends it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FormattedText {
    Markdown(String),
    Html(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GalleryImage {
    /// Small version for lists.
    pub thumbnail_url: String,
    pub url: String,
    pub title: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkKind {
    Page,
    Source,
    Issues,
    Wiki,
    Discord,
    Donate,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectDetails {
    pub summary: ProjectSummary,
    pub body: FormattedText,
    pub gallery: Vec<GalleryImage>,
    pub links: Vec<(LinkKind, String)>,
    pub license: Option<String>,
    pub mc_versions: Vec<String>,
    pub loaders: Vec<LoaderKind>,
    pub published: Option<i64>,
    /// People behind it, the most important first.
    pub creators: Vec<Creator>,
}

impl ProjectDetails {
    pub fn new(summary: ProjectSummary, body: FormattedText) -> Self {
        Self {
            summary,
            body,
            gallery: Vec::new(),
            links: Vec::new(),
            license: None,
            mc_versions: Vec::new(),
            loaders: Vec::new(),
            published: None,
            creators: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Creator {
    pub name: String,
    pub role: String,
    pub picture_url: Option<String>,
    pub page_url: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ReleaseChannel {
    Alpha,
    Beta,
    #[default]
    Release,
}

/// The Minecraft version and loader something has to work with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Target {
    pub mc_version: Option<String>,
    /// Additional compatible Minecraft versions accepted as fallback (e.g. `26.4` on `26.4.1`).
    pub extra_mc_versions: Vec<String>,
    pub loaders: Vec<LoaderKind>,
}

impl Target {
    pub fn new(mc_version: impl Into<String>, loader: LoaderKind) -> Self {
        Self {
            mc_version: Some(mc_version.into()),
            extra_mc_versions: Vec::new(),
            loaders: loader.compatible_mod_loaders().to_vec(),
        }
    }

    pub fn with_extra_mc_versions(mut self, versions: impl IntoIterator<Item = String>) -> Self {
        for version in versions {
            let trimmed = version.trim();
            if trimmed.is_empty()
                || self.mc_version.as_deref() == Some(trimmed)
                || self.extra_mc_versions.iter().any(|existing| existing == trimmed)
            {
                continue;
            }
            self.extra_mc_versions.push(trimmed.to_string());
        }
        self
    }

    /// All accepted Minecraft versions, primary first.
    pub fn all_mc_versions(&self) -> Vec<&str> {
        let mut out = Vec::with_capacity(1 + self.extra_mc_versions.len());
        if let Some(primary) = self.mc_version.as_deref() {
            out.push(primary);
        }
        for extra in &self.extra_mc_versions {
            if !out.contains(&extra.as_str()) {
                out.push(extra.as_str());
            }
        }
        out
    }

    /// Loaders only matter for mods and modpacks.
    pub fn accepts(&self, version: &Version, content_type: ContentType) -> bool {
        let accepted = self.all_mc_versions();
        let version_fits = accepted.is_empty()
            || version.mc_versions.is_empty()
            || version.mc_versions.iter().any(|v| accepted.contains(&v.as_str()));
        let loader_matters = matches!(content_type, ContentType::Mod | ContentType::Modpack);
        version_fits
            && (!loader_matters
                || self.loaders.is_empty()
                || version.loaders.is_empty()
                || version.loaders.iter().any(|loader| self.loaders.contains(loader)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DependencyKind {
    Required,
    Optional,
    Incompatible,
    /// Already contained in the file.
    Embedded,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionDependency {
    /// Set when the project lives in another store.
    pub store_id: Option<String>,
    pub project_id: Option<String>,
    pub version_id: Option<String>,
    pub kind: DependencyKind,
}

/// Why a file cannot be downloaded by the launcher.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManualReason {
    /// The author only allows downloads on the store's website.
    AuthorOptOut,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileSource {
    /// Mirrors, tried in order. `headers` may carry a store's sign-in.
    Direct { urls: Vec<String>, headers: Headers },
    /// The user has to download the file in the browser.
    Manual { page_url: String, reason: ManualReason },
}

impl FileSource {
    pub fn url(url: impl Into<String>) -> Self {
        Self::Direct { urls: vec![url.into()], headers: Vec::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionFile {
    pub file_name: String,
    pub source: FileSource,
    pub size: Option<u64>,
    pub hashes: FileHashes,
    /// CurseForge's own checksum.
    pub fingerprint: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Version {
    pub store_id: String,
    pub project_id: String,
    pub id: String,
    pub name: String,
    pub channel: ReleaseChannel,
    pub mc_versions: Vec<String>,
    pub loaders: Vec<LoaderKind>,
    pub published: Option<i64>,
    pub downloads: Option<u64>,
    /// `None` when it has to be loaded separately.
    pub changelog: Option<String>,
    /// The main file comes first.
    pub files: Vec<VersionFile>,
    pub dependencies: Vec<VersionDependency>,
}

/// An installed file with every checksum a store may ask for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalFile {
    pub path: PathBuf,
    pub sha1: String,
    pub sha256: String,
    pub sha512: String,
    pub fingerprint: u32,
}

impl LocalFile {
    /// Read and hash a file. Blocks, so call it on a worker thread.
    pub fn read(path: &Path) -> NetResult<Self> {
        let bytes = std::fs::read(path)
            .map_err(|source| xcvoxel_net::NetError::Io { path: path.to_path_buf(), source })?;
        Ok(Self {
            path: path.to_path_buf(),
            sha1: hash_bytes(&bytes, HashAlgorithm::Sha1),
            sha256: hash_bytes(&bytes, HashAlgorithm::Sha256),
            sha512: hash_bytes(&bytes, HashAlgorithm::Sha512),
            fingerprint: curseforge_fingerprint(&bytes),
        })
    }
}

/// How a store delivers a modpack.
#[derive(Debug, Clone, PartialEq)]
pub enum PackSource {
    /// A pack file (`.mrpack`, CurseForge ZIP, …) that describes itself.
    Archive(Box<VersionFile>),
    /// A list of files put together by the store.
    Plan(Box<PackPlan>),
}

/// Everything needed to turn a modpack into an instance.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PackPlan {
    pub name: String,
    pub version: String,
    pub mc_version: String,
    pub loader: LoaderKind,
    pub loader_version: Option<String>,
    pub files: Vec<PackFile>,
    /// Old mods that are merged into the game itself, in order.
    pub jar_mods: Vec<PackFile>,
    pub archives: Vec<PackArchive>,
    /// Memory the pack's author suggests, in megabytes.
    pub memory_mb: Option<u32>,
    pub java_args: Option<String>,
    /// The archives describe the loader themselves in `bin/`, as Technic packs do.
    pub loader_in_archive: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PackFile {
    /// Path inside the game folder, with forward slashes.
    pub path: String,
    pub file: VersionFile,
    /// The user may leave it out.
    pub optional: bool,
    /// Preselected if optional.
    pub enabled: bool,
    pub title: Option<String>,
    /// `(store, project, version)` if the file belongs to a store project.
    pub origin: Option<(String, String, String)>,
}

/// A ZIP that is unpacked into the game folder.
#[derive(Debug, Clone, PartialEq)]
pub struct PackArchive {
    pub file: VersionFile,
    /// Folder inside the archive to take. Empty for everything.
    pub prefix: String,
    /// Target folder below the game folder. Empty for the game folder itself.
    pub target: String,
}
