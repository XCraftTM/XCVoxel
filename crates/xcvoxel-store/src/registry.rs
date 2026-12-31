//! All enabled stores in the user's order, and the search across them.

use std::sync::Arc;
use std::time::Duration;

use futures_util::future::join_all;
use tracing::warn;
use xcvoxel_core::ContentType;
use xcvoxel_net::is_from_disk;

use crate::error::{StoreError, StoreResult};
use crate::model::{ProjectSummary, SearchPage, SearchQuery, SortBy};
use crate::provider::StoreProvider;

const SEARCH_TIMEOUT: Duration = Duration::from_secs(12);
/// Begins the ids of stores the user added.
pub const EXTERNAL: &str = "ext.";

/// Enabled stores. The first one is asked first when a dependency is missing.
#[derive(Clone, Default)]
pub struct StoreRegistry {
    stores: Vec<Arc<dyn StoreProvider>>,
}

/// A project, plus the same project in other stores.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub project: ProjectSummary,
    pub also_in: Vec<ProjectSummary>,
}

#[derive(Debug)]
pub struct StoreSearchResult {
    pub store_id: String,
    pub total: usize,
    pub error: Option<StoreError>,
}

#[derive(Debug, Default)]
pub struct UnifiedSearch {
    pub hits: Vec<SearchHit>,
    pub stores: Vec<StoreSearchResult>,
    pub pages: usize,
}

impl StoreRegistry {
    pub fn new(stores: Vec<Arc<dyn StoreProvider>>) -> Self {
        Self { stores }
    }

    pub fn all(&self) -> &[Arc<dyn StoreProvider>] {
        &self.stores
    }

    pub fn get(&self, id: &str) -> StoreResult<&Arc<dyn StoreProvider>> {
        self.stores
            .iter()
            .find(|store| store.info().id == id)
            .ok_or_else(|| StoreError::NotFound(format!("store '{id}'")))
    }

    /// The store a dependency names. Other stores do not know how the launcher calls it.
    pub fn named(&self, name: &str) -> StoreResult<&Arc<dyn StoreProvider>> {
        self.get(name)
            .or_else(|err| self.get(&format!("{EXTERNAL}{}", name.to_lowercase())).map_err(|_| err))
    }

    /// Stores with content of this type.
    pub fn offering(&self, content: ContentType) -> impl Iterator<Item = &Arc<dyn StoreProvider>> {
        self.stores.iter().filter(move |store| store.info().content_types.contains(&content))
    }

    /// The same project in the other stores.
    pub async fn elsewhere(&self, project: &ProjectSummary) -> Vec<ProjectSummary> {
        let others = self.offering(project.content_type).filter(|store| {
            store.info().id != project.store_id && store.info().capabilities.lookup_by_slug
        });
        let looks = others.map(async |store| {
            let look = tokio::time::timeout(SEARCH_TIMEOUT, store.project(&project.slug));
            let found = look.await.ok()?.ok()?.summary;
            is_same_project(project, &found).then_some(found)
        });
        join_all(looks).await.into_iter().flatten().collect()
    }

    /// Ask every store that offers the content type, or only the one with the id `only`. Slow or
    /// failing stores do not hold up the others; they are listed with their error.
    pub async fn search(&self, query: &SearchQuery, only: Option<&str>) -> UnifiedSearch {
        let stores: Vec<_> = self
            .offering(query.content_type)
            .filter(|store| only.is_none_or(|id| store.info().id == id))
            .collect();
        // Every store fills its part of the page.
        let limit = query.limit.div_ceil(stores.len().max(1)).max(1);
        let mut own = SearchQuery {
            offset: query.offset / query.limit.max(1) * limit,
            limit,
            ..query.clone()
        };
        if stores.len() > 1 {
            // Filters have different names in every store.
            (own.filters, own.without, own.depends_on) = (Vec::new(), Vec::new(), Vec::new());
        }
        let searches = stores.into_iter().map(|store| {
            let search = tokio::time::timeout(SEARCH_TIMEOUT, store.search(&own));
            async { (store.info().id.clone(), search.await.unwrap_or(Err(StoreError::Timeout))) }
        });
        let mut result = UnifiedSearch::default();
        let mut pages = Vec::new();
        for (store_id, answer) in join_all(searches).await {
            let (page, error) = match answer {
                Ok(page) => (page, None),
                Err(err) => {
                    if !is_from_disk() {
                        warn!(store = store_id, error = %err, "store search failed");
                    }
                    (SearchPage::default(), Some(err))
                }
            };
            result.pages = result.pages.max(page.total.div_ceil(limit));
            result.stores.push(StoreSearchResult { store_id, total: page.total, error });
            pages.push(page.items);
        }
        result.hits = merge_pages(pages);
        let name = simplify(&query.text);
        if query.offset == 0 && query.sort == SortBy::Relevance && !name.is_empty() {
            // The stores take turns, so what the user typed exactly may come from a later one.
            result.hits.sort_by_key(|hit| simplify(&hit.project.title) != name);
        }
        result
    }
}

/// Take turns between the stores, so none hides the others, and join equal projects.
fn merge_pages(pages: Vec<Vec<ProjectSummary>>) -> Vec<SearchHit> {
    let mut hits: Vec<SearchHit> = Vec::new();
    let mut pages: Vec<_> = pages.into_iter().map(Vec::into_iter).collect();
    loop {
        let round: Vec<ProjectSummary> = pages.iter_mut().filter_map(Iterator::next).collect();
        if round.is_empty() {
            return hits;
        }
        for project in round {
            let same = hits.iter_mut().find(|hit| {
                hit.project.store_id != project.store_id
                    && hit.also_in.iter().all(|other| other.store_id != project.store_id)
                    && is_same_project(&hit.project, &project)
            });
            match same {
                Some(hit) => hit.also_in.push(project),
                None => hits.push(SearchHit { project, also_in: Vec::new() }),
            }
        }
    }
}

/// Equal title and either an equal author or an equal slug.
pub(crate) fn is_same_project(a: &ProjectSummary, b: &ProjectSummary) -> bool {
    a.content_type == b.content_type
        && simplify(&a.title) == simplify(&b.title)
        && (simplify(&a.author) == simplify(&b.author) || simplify(&a.slug) == simplify(&b.slug))
}

/// Letters and digits only, without additions such as `[Fabric]` or `(FABRIC/FORGE)`.
pub(crate) fn simplify(text: &str) -> String {
    let mut depth = 0u32;
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '[' | '(' => depth += 1,
            ']' | ')' => depth = depth.saturating_sub(1),
            c if depth == 0 && c.is_alphanumeric() => out.extend(c.to_lowercase()),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::HashMap;

    use async_trait::async_trait;
    use xcvoxel_core::{StoreKind, StoreTrustTier};

    use super::*;
    use crate::model::{FormattedText, LocalFile, ProjectDetails, Target, Version};
    use crate::provider::{StoreCapabilities, StoreInfo};

    /// A store that lives in memory.
    pub struct FakeStore {
        info: StoreInfo,
        pub projects: Vec<ProjectSummary>,
        pub versions: Vec<Version>,
        pub known_files: HashMap<String, String>,
        pub broken: bool,
        /// Project whose versions cannot be loaded.
        pub broken_project: &'static str,
    }

    impl FakeStore {
        pub fn new(id: &str) -> Self {
            Self {
                info: StoreInfo {
                    id: id.into(),
                    name: id.into(),
                    kind: StoreKind::XcStoreV1,
                    trust: StoreTrustTier::UserAdded,
                    accent_color: String::new(),
                    content_types: vec![ContentType::Mod],
                    capabilities: StoreCapabilities {
                        identify: true,
                        batch_updates: true,
                        lookup_by_slug: true,
                        ..StoreCapabilities::default()
                    },
                },
                projects: Vec::new(),
                versions: Vec::new(),
                known_files: HashMap::new(),
                broken: false,
                broken_project: "",
            }
        }

        pub fn with_project(mut self, slug: &str, title: &str) -> Self {
            let id = format!("{}-{slug}", self.info.id);
            self.projects.push(ProjectSummary {
                slug: slug.into(),
                author: "Ann".into(),
                ..ProjectSummary::new(&self.info.id, id, title, ContentType::Mod)
            });
            self
        }
    }

    #[async_trait]
    impl StoreProvider for FakeStore {
        fn info(&self) -> &StoreInfo {
            &self.info
        }

        async fn search(&self, query: &SearchQuery) -> StoreResult<SearchPage> {
            if self.broken {
                return Err(StoreError::Timeout);
            }
            let total = self.projects.len();
            Ok(SearchPage { items: query.page_of(self.projects.clone()), total })
        }

        async fn project(&self, id: &str) -> StoreResult<ProjectDetails> {
            let found = self.projects.iter().find(|p| p.id == id || p.slug == id);
            let summary = found.cloned().ok_or_else(|| StoreError::NotFound(id.into()))?;
            Ok(ProjectDetails::new(summary, FormattedText::Markdown(String::new())))
        }

        async fn versions(
            &self,
            project_id: &str,
            content_type: ContentType,
            target: &Target,
        ) -> StoreResult<Vec<Version>> {
            if project_id == self.broken_project {
                return Err(StoreError::Timeout);
            }
            Ok(self
                .versions
                .iter()
                .filter(|v| v.project_id == project_id && target.accepts(v, content_type))
                .cloned()
                .collect())
        }

        async fn identify(&self, files: &[LocalFile]) -> StoreResult<HashMap<usize, Version>> {
            let find = |file: &LocalFile| {
                let id = self.known_files.get(&file.sha1)?;
                self.versions.iter().find(|version| version.id == *id).cloned()
            };
            Ok(files.iter().enumerate().filter_map(|(i, file)| Some((i, find(file)?))).collect())
        }

        async fn latest_for(
            &self,
            files: &[LocalFile],
            _content_type: ContentType,
            target: &Target,
        ) -> StoreResult<HashMap<usize, Version>> {
            let known = self.identify(files).await?;
            let mut latest = HashMap::new();
            for (index, version) in known {
                let versions = self.versions(&version.project_id, ContentType::Mod, target).await?;
                latest.extend(versions.into_iter().next().map(|version| (index, version)));
            }
            Ok(latest)
        }
    }

    #[tokio::test]
    async fn search_joins_equal_projects_and_survives_broken_stores() {
        let one = FakeStore::new("one").with_project("sodium", "Sodium").with_project("a", "A");
        let two = FakeStore::new("two")
            .with_project("sodium-mc", "Sodium [Fabric]")
            .with_project("b", "B");
        let broken = FakeStore { broken: true, ..FakeStore::new("broken") };
        let registry = StoreRegistry::new(vec![Arc::new(one), Arc::new(two), Arc::new(broken)]);

        let found = registry.search(&SearchQuery::new(ContentType::Mod), None).await;
        let titles: Vec<&str> = found.hits.iter().map(|hit| hit.project.title.as_str()).collect();
        assert_eq!(titles, ["Sodium", "A", "B"]);
        assert_eq!(found.hits[0].also_in[0].store_id, "two");
        assert!(matches!(found.stores[2].error, Some(StoreError::Timeout)));

        let typed = SearchQuery { text: " b".into(), ..SearchQuery::new(ContentType::Mod) };
        assert_eq!(registry.search(&typed, None).await.hits[0].project.title, "B");

        let none = registry.search(&SearchQuery::new(ContentType::Shader), None).await;
        assert!(none.stores.is_empty());
    }

    #[tokio::test]
    async fn stores_share_a_page() {
        let store = |id: &str, count: usize| {
            let names: Vec<String> = (0..count).map(|n| format!("{id}{n}")).collect();
            names.iter().fold(FakeStore::new(id), |store, name| store.with_project(name, name))
        };
        let registry = StoreRegistry::new(vec![Arc::new(store("a", 7)), Arc::new(store("b", 1))]);
        let titles = |found: &UnifiedSearch| {
            found.hits.iter().map(|hit| hit.project.title.clone()).collect::<Vec<_>>()
        };
        let mut query = SearchQuery { limit: 4, ..SearchQuery::new(ContentType::Mod) };
        let first = registry.search(&query, None).await;
        assert_eq!(
            (titles(&first), first.pages),
            (["a0", "b0", "a1"].map(String::from).to_vec(), 4)
        );
        query.offset = 4;
        assert_eq!(titles(&registry.search(&query, None).await), ["a2", "a3"]);
        query.reversed = true;
        let only = registry.search(&query, Some("a")).await;
        assert_eq!((titles(&only), only.pages), (["a2", "a1", "a0"].map(String::from).to_vec(), 2));
    }

    #[test]
    fn titles_are_compared_without_decoration() {
        assert_eq!(simplify("Cloth Config API (Fabric/Forge)"), "clothconfigapi");
        assert_eq!(simplify("Fabric API"), simplify("fabric-api"));
    }
}
