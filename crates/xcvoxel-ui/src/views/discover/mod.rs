//! Searching the stores for modpacks, mods and packs.

mod filters;
mod results;

use std::collections::HashSet;
use std::time::{Duration, Instant};

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, Pixels, Point, ScrollStrategy, Subscription, Task,
    UniformListScrollHandle, Window,
};
use xcvoxel_app::Launcher;
use xcvoxel_core::{ContentType, InstanceRecord, LoaderKind};
use xcvoxel_store::{
    DependencyFilter, FilterGroup, ProjectSummary, SearchHit, SearchQuery, StoreSearchResult,
    Target,
};

use self::filters::Filters;
pub use self::results::{install_button, pick_button};
use super::content::{kind_icon, type_label};
use crate::backend;
use crate::components::{nav_tabs, u};
use crate::list_keys::ListKeys;
use crate::shell::XcVoxelShell;
use crate::state::{Browse, FocusTarget, LauncherState, Page};

/// Wait for more letters before the stores are asked.
const TYPING_PAUSE: Duration = Duration::from_millis(300);
/// Upper bound on upstream batches fetched in a single backfill turn when `Hide installed` skips
/// many items.
const MAX_BACKFILL_BATCHES: usize = 6;
/// Minimum visible hits per batch in infinite scroll mode.
const INFINITE_STEP: usize = 25;

/// Accumulated search results for the active query, supporting both `Hide installed` page
/// backfilling and optional infinite scroll.
#[derive(Default)]
pub(super) struct SearchStream {
    /// Visible hits collected (already filtered for `hide_installed` when active), deduplicated.
    pub hits: Vec<SearchHit>,
    /// Store status (totals and errors) from the latest upstream response.
    pub stores: Vec<StoreSearchResult>,
    /// Constant upstream batch size used for every batch in this stream.
    pub batch_size: usize,
    /// Next upstream batch index to request (`offset = next_batch * batch_size`).
    pub next_batch: usize,
    /// Raw hits skipped because they are already installed in the target instance.
    pub hidden_count: usize,
    /// True once upstream has no further batches to offer.
    pub exhausted: bool,
    /// Total upstream pages for `batch_size`.
    pub upstream_pages: usize,
    /// First page index represented by `hits[0]`.
    pub base_page: usize,
    /// Raw upstream page count when not filtering installed items.
    pub raw_pages: usize,
    /// Whether upstream returned at least one raw hit (used to distinguish "nothing found" from
    /// "all results already installed").
    pub had_any_raw_hits: bool,
}

impl SearchStream {
    pub fn raw_total(&self) -> usize {
        self.stores.iter().map(|store| store.total).sum()
    }

    pub fn adjusted_total(&self, per_page: usize, hiding_installed: bool) -> usize {
        if !hiding_installed {
            return self.raw_total();
        }
        let known = self.base_page.saturating_mul(per_page).saturating_add(self.hits.len());
        if self.exhausted {
            known
        } else {
            self.raw_total().saturating_sub(self.hidden_count).max(known)
        }
    }

    pub fn page_count(&self, per_page: usize, hiding_installed: bool) -> usize {
        if !hiding_installed {
            return self.raw_pages.max(1);
        }
        let total = self.adjusted_total(per_page, true);
        total.div_ceil(per_page.max(1)).max(1)
    }

    pub fn page_slice(&self, page: usize, per_page: usize, infinite: bool) -> &[SearchHit] {
        if infinite {
            return &self.hits;
        }
        let Some(rel_page) = page.checked_sub(self.base_page) else {
            return &[];
        };
        let start = rel_page.saturating_mul(per_page);
        if start >= self.hits.len() {
            return &[];
        }
        let end = start.saturating_add(per_page).min(self.hits.len());
        &self.hits[start..end]
    }

    pub fn keys(&self) -> HashSet<(String, String)> {
        self.hits.iter().map(|hit| (hit.project.store_id.clone(), hit.project.id.clone())).collect()
    }
}

struct FetchedBatch {
    hits: Vec<SearchHit>,
    stores: Vec<StoreSearchResult>,
    next_batch: usize,
    hidden_added: usize,
    exhausted: bool,
    upstream_pages: usize,
    had_any_raw_hits: bool,
}

fn is_hit_installed(hit: &SearchHit, installed: &HashSet<(String, String)>) -> bool {
    let mut projects = std::iter::once(&hit.project).chain(&hit.also_in);
    projects.any(|p| installed.contains(&(p.store_id.clone(), p.id.clone())))
}

/// Fetch one or more upstream batches of constant `batch_size`, skipping installed hits when
/// `hide_installed` is active until at least `target_new_visible` hits are collected or upstream
/// runs out.
#[allow(clippy::too_many_arguments)]
async fn fetch_batches(
    launcher: Launcher,
    base_query: SearchQuery,
    store: Option<String>,
    batch_size: usize,
    start_batch: usize,
    installed: Option<HashSet<(String, String)>>,
    hide_inst: Option<InstanceRecord>,
    mut seen_keys: HashSet<(String, String)>,
    target_new_visible: usize,
    max_batches: usize,
) -> FetchedBatch {
    let installed = match (installed, hide_inst) {
        (Some(set), _) => Some(set),
        (None, Some(inst)) => {
            let launcher = launcher.clone();
            let files = tokio::task::spawn_blocking(move || launcher.tracked_files(&inst))
                .await
                .unwrap_or_default();
            Some(files.into_iter().map(|f| (f.store_id, f.project_id)).collect())
        }
        (None, None) => None,
    };

    let mut collected = Vec::new();
    let mut hidden_added = 0usize;
    let mut batch = start_batch;
    let mut last_stores = Vec::new();
    let mut upstream_pages = 0usize;
    let mut exhausted = false;
    let mut had_any_raw_hits = false;

    for _ in 0..max_batches.max(1) {
        let mut query = base_query.clone();
        query.limit = batch_size;
        query.offset = batch.saturating_mul(batch_size);
        let found = launcher.registry().search(&query, store.as_deref()).await;
        last_stores = found.stores;
        upstream_pages = found.pages;
        let raw_empty = found.hits.is_empty();
        if !raw_empty {
            had_any_raw_hits = true;
        }
        batch += 1;
        let all_failed = !last_stores.is_empty() && last_stores.iter().all(|s| s.error.is_some());
        for hit in found.hits {
            let key = (hit.project.store_id.clone(), hit.project.id.clone());
            if !seen_keys.insert(key) {
                continue;
            }
            if let Some(installed) = &installed
                && is_hit_installed(&hit, installed)
            {
                hidden_added += 1;
                continue;
            }
            collected.push(hit);
        }
        if all_failed || raw_empty || batch >= upstream_pages {
            exhausted = !all_failed;
            break;
        }
        if collected.len() >= target_new_visible {
            break;
        }
    }

    FetchedBatch {
        hits: collected,
        stores: last_stores,
        next_batch: batch,
        hidden_added,
        exhausted,
        upstream_pages,
        had_any_raw_hits,
    }
}

pub struct DiscoverPage {
    shell: Entity<XcVoxelShell>,
    /// What the results belong to.
    shown: Browse,
    search: Entity<InputState>,
    keys: ListKeys,
    filters: Filters,
    filters_hidden: bool,
    /// When true while browsing for an instance, version and loader filters are unlocked and
    /// override the instance's defaults without leaving the instance.
    filters_unlocked: bool,
    /// Filters of the store for this type of content.
    groups: Vec<FilterGroup>,
    groups_task: Option<Task<()>>,
    /// Titles of the filter groups that show everything they have.
    expanded: HashSet<&'static str>,
    version_search: Entity<InputState>,
    /// Finds projects the results have to need.
    needs_search: Entity<InputState>,
    needs_found: Vec<ProjectSummary>,
    needs_task: Option<Task<()>>,
    page: usize,
    stream: Option<SearchStream>,
    /// The results are what the stores said the last time, until they answer.
    is_old: bool,
    /// How many searches there were, and when the results of the last one arrived.
    arrived: (usize, Instant),
    /// The results came without a connection, so there are more once it is back.
    is_offline: bool,
    task: Option<Task<()>>,
    /// Incremental backfill / infinite scroll continuation task.
    more_task: Option<Task<()>>,
    /// Guards against queuing duplicate `load_more` defers within one paint frame.
    more_queued: bool,
    /// Last observed `config.discover.infinite_scroll` setting.
    last_infinite: bool,
    /// Last observed accepted MC versions for the target instance, so editing compatible versions
    /// immediately refreshes results.
    last_instance_versions: Vec<String>,
    /// Loads the page of the project the mouse rests on.
    ahead: Option<backend::Work<()>>,
    /// Projects in the instance, as `(store id, project id)`.
    installed: HashSet<(String, String)>,
    installed_loaded: bool,
    seen_files: Option<u64>,
    installed_task: Option<Task<()>>,
    scroll: UniformListScrollHandle,
    /// Scroll offset saved right before navigating into a project page, restored upon return.
    saved_scroll: Option<Point<Pixels>>,
    left_for_project: bool,
    _subscriptions: [Subscription; 3],
}

impl DiscoverPage {
    pub fn new(
        shell: Entity<XcVoxelShell>,
        shown: Browse,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (labels, last_infinite, last_instance_versions, load_manifest) = {
            let state = &shell.read(cx).state;
            let labels = ["discover.search", "filter.version_search", "filter.project_search"]
                .map(|key| state.t(key));
            let load_manifest = state.mojang_manifest.is_none() && !state.manifest_loading;
            let versions = shown
                .instance
                .as_ref()
                .and_then(|id| state.instance(id))
                .map(|inst| state.accepted_mc_versions(inst))
                .unwrap_or_default();
            (labels, state.config.discover.infinite_scroll, versions, load_manifest)
        };
        if load_manifest {
            let shell = shell.clone();
            cx.defer(move |cx| shell.update(cx, |shell, cx| shell.load_minecraft_versions(cx)));
        }
        let [search, version_search, needs_search] =
            labels.map(|label| cx.new(|cx| InputState::new(window, cx).placeholder(label)));
        let changed = |event: &InputEvent| matches!(event, InputEvent::Change);
        let _subscriptions = [
            cx.subscribe(&search, move |this, _, event, cx| {
                if changed(event) {
                    this.load(TYPING_PAUSE, cx);
                }
            }),
            cx.subscribe(&version_search, move |_, _, event, cx| {
                if changed(event) {
                    cx.notify();
                }
            }),
            cx.subscribe(&needs_search, move |this, _, event, cx| {
                if changed(event) {
                    this.find_needed(cx);
                }
            }),
        ];
        let mut page = Self {
            shell,
            shown,
            search,
            keys: ListKeys::new(cx),
            filters: Filters::default(),
            filters_hidden: false,
            filters_unlocked: false,
            groups: Vec::new(),
            groups_task: None,
            expanded: HashSet::new(),
            version_search,
            needs_search,
            needs_found: Vec::new(),
            needs_task: None,
            page: 0,
            stream: None,
            is_old: false,
            arrived: (0, Instant::now()),
            is_offline: false,
            task: None,
            more_task: None,
            more_queued: false,
            last_infinite,
            last_instance_versions,
            ahead: None,
            installed: HashSet::new(),
            installed_loaded: false,
            seen_files: None,
            installed_task: None,
            scroll: UniformListScrollHandle::new(),
            saved_scroll: None,
            left_for_project: false,
            _subscriptions,
        };
        page.load_groups(cx);
        page.load(Duration::ZERO, cx);
        page
    }

    // ---- Data -------------------------------------------------------------------------------

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.shell.update(cx, |shell, _| shell.state.focus_request.take()) {
            Some(FocusTarget::Search) => {
                self.search.update(cx, |search, cx| search.focus(window, cx));
            }
            Some(FocusTarget::List) => self.keys.focus.focus(window, cx),
            None => {}
        }
        let (wanted, files, is_online, infinite, inst_versions, on_discover) = {
            let state = &self.shell.read(cx).state;
            let on_discover = matches!(state.page(), Page::Discover(_));
            let wanted = match state.page() {
                Page::Discover(wanted) => wanted.clone(),
                _ => self.shown.clone(),
            };
            let inst_versions = wanted
                .instance
                .as_ref()
                .and_then(|id| state.instance(id))
                .map(|inst| state.accepted_mc_versions(inst))
                .unwrap_or_default();
            (
                wanted,
                state.files_revision,
                state.is_online(),
                state.config.discover.infinite_scroll,
                inst_versions,
                on_discover,
            )
        };
        if self.is_offline && is_online {
            self.is_offline = false;
            self.load_groups(cx);
            self.request(Duration::ZERO, cx);
        }
        let other_instance = wanted.instance != self.shown.instance;
        if wanted != self.shown {
            let other_content = wanted.content != self.shown.content;
            self.shown = wanted;
            self.saved_scroll = None;
            self.left_for_project = false;
            if other_instance {
                self.filters_unlocked = false;
                self.filters.mc_versions.clear();
                self.filters.loaders.clear();
                self.filters.without_loaders.clear();
                self.installed_loaded = false;
            }
            if other_content {
                self.filters.forget_options();
                self.needs_task = None;
                self.needs_found.clear();
                self.needs_search.update(cx, |search, cx| search.set_value("", window, cx));
                self.load_groups(cx);
            }
            self.last_instance_versions = inst_versions;
            self.last_infinite = infinite;
            self.stream = None;
            self.load(Duration::ZERO, cx);
        } else {
            if self.last_infinite != infinite {
                self.last_infinite = infinite;
                self.saved_scroll = None;
                self.load(Duration::ZERO, cx);
            } else if !self.filters_unlocked && self.last_instance_versions != inst_versions {
                self.last_instance_versions = inst_versions;
                self.load(Duration::ZERO, cx);
            } else if on_discover && self.left_for_project {
                self.left_for_project = false;
                if let Some(offset) = self.saved_scroll.take() {
                    self.scroll.0.borrow().base_handle.set_offset(offset);
                    let entity = cx.entity();
                    cx.defer(move |cx| {
                        entity.update(cx, |this, cx| {
                            this.scroll.0.borrow().base_handle.set_offset(offset);
                            cx.notify();
                        });
                    });
                }
            }
        }
        if other_instance || self.seen_files != Some(files) {
            self.seen_files = Some(files);
            self.find_installed(cx);
        }
    }

    fn find_installed(&mut self, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        let Some(inst) = self.instance(state).cloned() else {
            self.installed.clear();
            self.installed_loaded = true;
            return;
        };
        self.installed_task = Some(backend::run_blocking(
            cx,
            move |launcher| launcher.tracked_files(&inst),
            |this, files, cx| {
                let key = |file: xcvoxel_instance::TrackedFile| (file.store_id, file.project_id);
                this.installed = files.into_iter().map(key).collect();
                this.installed_loaded = true;
                this.reconcile_installed(cx);
            },
        ));
    }

    /// Prune any newly installed items from the current stream when `Hide installed` is active,
    /// and quietly top up the current page without losing the user's scroll position.
    fn reconcile_installed(&mut self, cx: &mut Context<Self>) {
        let (hiding, infinite, per_page) = {
            let state = &self.shell.read(cx).state;
            (
                self.hiding_installed(state),
                state.config.discover.infinite_scroll,
                state.config.discover.per_page.clamp(1, 100),
            )
        };
        if !hiding {
            return;
        }
        let Some(stream) = &mut self.stream else {
            return;
        };
        let before = stream.hits.len();
        stream.hits.retain(|hit| !is_hit_installed(hit, &self.installed));
        let removed = before - stream.hits.len();
        if removed == 0 {
            return;
        }
        stream.hidden_count = stream.hidden_count.saturating_add(removed);
        if stream.exhausted || self.task.is_some() || self.more_task.is_some() {
            return;
        }
        let needed = if infinite {
            INFINITE_STEP.saturating_sub(stream.hits.len())
        } else if let Some(rel) = self.page.checked_sub(stream.base_page) {
            (rel + 1).saturating_mul(per_page).saturating_sub(stream.hits.len())
        } else {
            0
        };
        if needed > 0 {
            self.append_batches(needed, false, cx);
        }
    }

    fn instance<'a>(&self, state: &'a LauncherState) -> Option<&'a InstanceRecord> {
        self.shown.instance.as_ref().and_then(|id| state.instance(id))
    }

    /// Fallback target built from unlocked Discover filters, used so clicking Install on a mod
    /// found via unlocked version/loader filters succeeds even if the instance's own target does
    /// not match.
    pub(super) fn unlocked_target(&self) -> Option<Target> {
        if self.shown.instance.is_none() || !self.filters_unlocked {
            return None;
        }
        let mut versions = self.filters.mc_versions.iter();
        let primary = versions.next().cloned();
        let extra: Vec<String> = versions.cloned().collect();
        Some(
            Target {
                mc_version: primary,
                extra_mc_versions: Vec::new(),
                loaders: self.filters.loaders.clone(),
            }
            .with_extra_mc_versions(extra),
        )
    }

    /// Ids of the stores with content of the shown type.
    fn offering(&self, cx: &Context<Self>) -> Vec<String> {
        let registry = backend::launcher(cx).registry();
        registry.offering(self.shown.content).map(|store| store.info().id.clone()).collect()
    }

    /// The store that is searched, or `None` for all of them.
    fn store(&self, cx: &Context<Self>) -> Option<String> {
        let mut stores = self.offering(cx);
        if self.filters.all_stores && stores.len() > 1 {
            return None;
        }
        let chosen = self.filters.store.as_ref();
        let place = stores.iter().position(|store| Some(store) == chosen).unwrap_or(0);
        (place < stores.len()).then(|| stores.swap_remove(place))
    }

    fn load_groups(&mut self, cx: &mut Context<Self>) {
        self.groups.clear();
        self.groups_task = None;
        let Some(store) = self.store(cx) else {
            return;
        };
        let (launcher, content) = (backend::launcher(cx), self.shown.content);
        let question = move || {
            let (launcher, store) = (launcher.clone(), store.clone());
            async move {
                let registry = launcher.registry();
                registry.get(&store).ok()?.filters(content).await.ok()
            }
        };
        self.groups_task =
            Some(backend::ask(cx, Duration::ZERO, question, |this, groups, is_new, _| {
                if is_new {
                    this.groups_task = None;
                }
                if let Some(groups) = groups {
                    this.groups = groups;
                }
            }));
    }

    fn base_query(&self, cx: &Context<Self>) -> SearchQuery {
        let state = &self.shell.read(cx).state;
        let config = &state.config.discover;
        let filters = &self.filters;
        let mut query = SearchQuery {
            text: self.search.read(cx).value().trim().to_string(),
            filters: filters.options.clone(),
            without: [filters.without.as_slice(), &config.without].concat(),
            depends_on: filters
                .needs
                .iter()
                .map(|need| DependencyFilter {
                    project_id: need.project.id.clone(),
                    kind: need.kind,
                })
                .collect(),
            release_types: filters.release_types.clone(),
            sort: filters.sort,
            reversed: filters.reversed,
            offset: 0,
            limit: config.per_page.clamp(1, 100),
            ..SearchQuery::new(self.shown.content)
        };
        match self.instance(state) {
            Some(inst) if !self.filters_unlocked => {
                query.mc_versions = state.accepted_mc_versions(inst);
                query.loaders = inst.loader.compatible_mod_loaders().to_vec();
            }
            _ => {
                query.mc_versions = filters.mc_versions.clone();
                query.loaders = filters.loaders.clone();
                query.without_loaders = filters.without_loaders.clone();
            }
        }
        query
    }

    fn stream_batch_size(&self, state: &LauncherState) -> usize {
        let per_page = state.config.discover.per_page.clamp(1, 100);
        let hiding = self.hiding_installed(state);
        if hiding {
            per_page.clamp(50, 100)
        } else if state.config.discover.infinite_scroll {
            per_page.clamp(INFINITE_STEP, 50)
        } else {
            per_page
        }
    }

    /// Start a new search after `pause`.
    pub(super) fn load(&mut self, pause: Duration, cx: &mut Context<Self>) {
        self.page = 0;
        self.saved_scroll = None;
        self.left_for_project = false;
        self.more_task = None;
        self.more_queued = false;
        self.request_fresh(pause, 0, 0, 0, cx);
    }

    pub(super) fn request(&mut self, pause: Duration, cx: &mut Context<Self>) {
        self.more_task = None;
        self.more_queued = false;
        let state = &self.shell.read(cx).state;
        let infinite = state.config.discover.infinite_scroll;
        let hiding = self.hiding_installed(state);
        let start_batch = if infinite || hiding { 0 } else { self.page };
        let base_page = if infinite || hiding { 0 } else { self.page };
        self.request_fresh(pause, base_page, start_batch, 0, cx);
    }

    fn request_fresh(
        &mut self,
        pause: Duration,
        base_page: usize,
        start_batch: usize,
        baseline_hidden: usize,
        cx: &mut Context<Self>,
    ) {
        let (base_query, store, launcher) =
            (self.base_query(cx), self.store(cx), backend::launcher(cx));
        let (batch_size, target_visible, max_batches, installed, hide_inst) = {
            let state = &self.shell.read(cx).state;
            let per_page = state.config.discover.per_page.clamp(1, 100);
            let hiding = self.hiding_installed(state);
            let infinite = state.config.discover.infinite_scroll;
            let batch_size = self.stream_batch_size(state);
            let target_visible = if infinite { INFINITE_STEP } else { per_page };
            let max_batches = if hiding { MAX_BACKFILL_BATCHES } else { 1 };
            let installed = (hiding && self.installed_loaded).then(|| self.installed.clone());
            let hide_inst =
                (hiding && !self.installed_loaded).then(|| self.instance(state).cloned()).flatten();
            (batch_size, target_visible, max_batches, installed, hide_inst)
        };
        let question = move || {
            fetch_batches(
                launcher.clone(),
                base_query.clone(),
                store.clone(),
                batch_size,
                start_batch,
                installed.clone(),
                hide_inst.clone(),
                HashSet::new(),
                target_visible,
                max_batches,
            )
        };
        self.is_old = false;
        self.more_task = None;
        self.more_queued = false;
        self.task = Some(backend::ask(cx, pause, question, move |this, batch, is_new, cx| {
            // A part of the stores would only make the rest jump in between later.
            if !is_new && batch.stores.iter().any(|store| store.error.is_some()) {
                return;
            }
            // Whoever already looks at the old results stays where they are.
            if !this.is_old {
                this.arrived = (this.arrived.0 + 1, Instant::now());
                this.keys.set(None);
                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
            }
            this.stream = Some(SearchStream {
                hits: batch.hits,
                stores: batch.stores,
                batch_size,
                next_batch: batch.next_batch,
                hidden_count: baseline_hidden.saturating_add(batch.hidden_added),
                exhausted: batch.exhausted,
                upstream_pages: batch.upstream_pages,
                base_page,
                raw_pages: batch.upstream_pages,
                had_any_raw_hits: batch.had_any_raw_hits,
            });
            this.is_old = !is_new;
            if is_new {
                this.task = None;
                this.is_offline = !this.shell.read(cx).state.is_online();
            }
        }));
        cx.notify();
    }

    /// Append additional batches to the active stream (for Infinite Scroll or sequential `Hide
    /// installed` page backfilling).
    pub(super) fn append_batches(
        &mut self,
        target_new_visible: usize,
        scroll_top: bool,
        cx: &mut Context<Self>,
    ) {
        if self.more_task.is_some() || self.task.is_some() {
            return;
        }
        let Some(stream) = &self.stream else {
            return;
        };
        if stream.exhausted {
            return;
        }
        let batch_size = stream.batch_size.max(1);
        let start_batch = stream.next_batch;
        let seen_keys = stream.keys();
        let (base_query, store, launcher) =
            (self.base_query(cx), self.store(cx), backend::launcher(cx));
        let (max_batches, installed, hide_inst) = {
            let state = &self.shell.read(cx).state;
            let hiding = self.hiding_installed(state);
            let max_batches = if hiding { MAX_BACKFILL_BATCHES } else { 1 };
            let installed = (hiding && self.installed_loaded).then(|| self.installed.clone());
            let hide_inst =
                (hiding && !self.installed_loaded).then(|| self.instance(state).cloned()).flatten();
            (max_batches, installed, hide_inst)
        };
        let work = fetch_batches(
            launcher,
            base_query,
            store,
            batch_size,
            start_batch,
            installed,
            hide_inst,
            seen_keys,
            target_new_visible,
            max_batches,
        );
        self.more_task = Some(backend::run(cx, work, move |this, batch, cx| {
            this.more_task = None;
            this.more_queued = false;
            if let Some(stream) = &mut this.stream {
                stream.hits.extend(batch.hits);
                stream.stores = batch.stores;
                stream.next_batch = batch.next_batch;
                stream.hidden_count = stream.hidden_count.saturating_add(batch.hidden_added);
                stream.exhausted = batch.exhausted;
                stream.upstream_pages = batch.upstream_pages;
                stream.had_any_raw_hits |= batch.had_any_raw_hits;
            }
            if scroll_top {
                this.keys.set(None);
                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
            }
            this.is_offline = !this.shell.read(cx).state.is_online();
        }));
        cx.notify();
    }

    pub(super) fn load_more(&mut self, cx: &mut Context<Self>) {
        self.append_batches(INFINITE_STEP, false, cx);
    }

    // ---- Interface --------------------------------------------------------------------------

    fn types(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        let registry = backend::launcher(cx).registry();
        let inst = self.instance(state);
        let types: Vec<ContentType> = ContentType::ALL
            .into_iter()
            .filter(|content| {
                *content == self.shown.content
                    || (registry.offering(*content).next().is_some()
                        && inst.is_none_or(|inst| belongs_into(*content, inst)))
            })
            .collect();
        let labels =
            types.iter().map(|content| (kind_icon(*content), state.t(type_label(*content))));
        let selected = types.iter().position(|content| *content == self.shown.content);
        let (shell, instance, options) =
            (self.shell.clone(), self.shown.instance.clone(), types.clone());
        let types = nav_tabs("discover-type", labels, selected, state.palette, move |ix, _, cx| {
            shell.update(cx, |shell, cx| {
                shell.open_discover(options[*ix], instance.clone(), cx);
            });
        });
        types.into_any_element()
    }
}

/// Whether it makes sense to look for this type for an existing instance.
fn belongs_into(content: ContentType, inst: &InstanceRecord) -> bool {
    match content {
        ContentType::Mod | ContentType::Shader => inst.loader != LoaderKind::Vanilla,
        ContentType::ResourcePack | ContentType::DataPack | ContentType::World => true,
        ContentType::Modpack => false,
    }
}

/// Minecraft releases, newest first.
pub fn releases(state: &LauncherState) -> Vec<String> {
    let versions = state.mojang_manifest.iter().flat_map(|manifest| &manifest.versions);
    versions.filter(|v| v.version_type == "release").map(|v| v.id.clone()).collect()
}

impl Render for DiscoverPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync(window, cx);
        let state = &self.shell.read(cx).state;
        v_flex()
            .size_full()
            .px(u(28.0))
            .pt(u(20.0))
            .pb(u(14.0))
            .gap(u(14.0))
            .child(self.types(state, cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .gap(u(18.0))
                    .when(!self.filters_hidden, |row| row.child(self.filter_panel(state, cx)))
                    .child(self.results(state, window, cx)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(id: &str) -> SearchHit {
        SearchHit {
            project: ProjectSummary::new("modrinth", id, id, ContentType::Mod),
            also_in: Vec::new(),
        }
    }

    fn store_result(total: usize) -> StoreSearchResult {
        StoreSearchResult { store_id: "modrinth".into(), total, error: None }
    }

    #[test]
    fn stream_counts_adjust_when_hiding_installed() {
        // 35 total hits, 20 installed hidden, all fetched -> 15 visible, 1 page at 20/page.
        let exhausted = SearchStream {
            hits: (0..15).map(|i| hit(&format!("m{i}"))).collect(),
            stores: vec![store_result(35)],
            batch_size: 50,
            next_batch: 1,
            hidden_count: 20,
            exhausted: true,
            upstream_pages: 1,
            base_page: 0,
            raw_pages: 2,
            had_any_raw_hits: true,
        };
        assert_eq!(exhausted.adjusted_total(20, true), 15);
        assert_eq!(exhausted.page_count(20, true), 1);
        assert_eq!(exhausted.page_slice(0, 20, false).len(), 15);

        // Large result set: 13,068 raw hits, 55 installed skipped so far, 45 visible collected.
        let partial = SearchStream {
            hits: (0..45).map(|i| hit(&format!("m{i}"))).collect(),
            stores: vec![store_result(13_068)],
            batch_size: 50,
            next_batch: 2,
            hidden_count: 55,
            exhausted: false,
            upstream_pages: 262,
            base_page: 0,
            raw_pages: 654,
            had_any_raw_hits: true,
        };
        assert_eq!(partial.adjusted_total(20, true), 13_013);
        assert_eq!(partial.page_count(20, true), 651);
        assert_eq!(partial.page_slice(0, 20, false).len(), 20);
        assert_eq!(partial.page_slice(1, 20, false).len(), 20);
        assert_eq!(partial.page_slice(0, 20, true).len(), 45);
    }
}
