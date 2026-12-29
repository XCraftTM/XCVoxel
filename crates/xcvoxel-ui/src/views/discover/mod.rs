//! Searching the stores for modpacks, mods and packs.

mod filters;
mod results;

use std::collections::HashSet;
use std::time::{Duration, Instant};

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, ScrollStrategy, Subscription, Task, UniformListScrollHandle,
    Window,
};
use xcvoxel_core::{ContentType, InstanceRecord, LoaderKind};
use xcvoxel_store::{DependencyFilter, FilterGroup, ProjectSummary, SearchQuery, UnifiedSearch};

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

pub struct DiscoverPage {
    shell: Entity<XcVoxelShell>,
    /// What the results belong to.
    shown: Browse,
    search: Entity<InputState>,
    keys: ListKeys,
    filters: Filters,
    filters_hidden: bool,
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
    results: Option<UnifiedSearch>,
    /// The results are what the stores said the last time, until they answer.
    is_old: bool,
    /// How many searches there were, and when the results of the last one arrived.
    arrived: (usize, Instant),
    /// The results came without a connection, so there are more once it is back.
    is_offline: bool,
    task: Option<Task<()>>,
    /// Loads the page of the project the mouse rests on.
    ahead: Option<backend::Work<()>>,
    /// Projects in the instance, as `(store id, project id)`.
    installed: HashSet<(String, String)>,
    seen_files: Option<u64>,
    installed_task: Option<Task<()>>,
    scroll: UniformListScrollHandle,
    _subscriptions: [Subscription; 3],
}

impl DiscoverPage {
    pub fn new(
        shell: Entity<XcVoxelShell>,
        shown: Browse,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = &shell.read(cx).state;
        let labels = ["discover.search", "filter.version_search", "filter.project_search"];
        let labels = labels.map(|key| state.t(key));
        if state.mojang_manifest.is_none() && !state.manifest_loading {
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
            groups: Vec::new(),
            groups_task: None,
            expanded: HashSet::new(),
            version_search,
            needs_search,
            needs_found: Vec::new(),
            needs_task: None,
            page: 0,
            results: None,
            is_old: false,
            arrived: (0, Instant::now()),
            is_offline: false,
            task: None,
            ahead: None,
            installed: HashSet::new(),
            seen_files: None,
            installed_task: None,
            scroll: UniformListScrollHandle::new(),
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
        let state = &self.shell.read(cx).state;
        let wanted = match state.page() {
            Page::Discover(wanted) => wanted.clone(),
            _ => self.shown.clone(),
        };
        let files = state.files_revision;
        if self.is_offline && state.is_online() {
            self.is_offline = false;
            self.load_groups(cx);
            self.request(Duration::ZERO, cx);
        }
        let other_instance = wanted.instance != self.shown.instance;
        if wanted != self.shown {
            let other_content = wanted.content != self.shown.content;
            self.shown = wanted;
            if other_content {
                self.filters.forget_options();
                self.needs_task = None;
                self.needs_found.clear();
                self.needs_search.update(cx, |search, cx| search.set_value("", window, cx));
                self.load_groups(cx);
            }
            self.results = None;
            self.load(Duration::ZERO, cx);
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
            return;
        };
        self.installed_task = Some(backend::run_blocking(
            cx,
            move |launcher| launcher.tracked_files(&inst),
            |this, files, _| {
                let key = |file: xcvoxel_instance::TrackedFile| (file.store_id, file.project_id);
                this.installed = files.into_iter().map(key).collect();
            },
        ));
    }

    fn instance<'a>(&self, state: &'a LauncherState) -> Option<&'a InstanceRecord> {
        self.shown.instance.as_ref().and_then(|id| state.instance(id))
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

    fn query(&self, cx: &Context<Self>) -> SearchQuery {
        let state = &self.shell.read(cx).state;
        let config = &state.config.discover;
        let limit = config.per_page.clamp(1, 100);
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
            offset: self.page * limit,
            limit,
            ..SearchQuery::new(self.shown.content)
        };
        match self.instance(state) {
            Some(inst) => {
                query.mc_versions = vec![inst.mc_version.clone()];
                query.loaders = inst.loader.compatible_mod_loaders().to_vec();
            }
            None => {
                query.mc_versions = filters.mc_versions.clone();
                query.loaders = filters.loaders.clone();
                query.without_loaders = filters.without_loaders.clone();
            }
        }
        query
    }

    /// Start a new search after `pause`.
    fn load(&mut self, pause: Duration, cx: &mut Context<Self>) {
        self.page = 0;
        self.request(pause, cx);
    }

    fn request(&mut self, pause: Duration, cx: &mut Context<Self>) {
        let (query, store, launcher) = (self.query(cx), self.store(cx), backend::launcher(cx));
        let question = move || {
            let (launcher, query, store) = (launcher.clone(), query.clone(), store.clone());
            async move { launcher.registry().search(&query, store.as_deref()).await }
        };
        self.is_old = false;
        self.task = Some(backend::ask(cx, pause, question, |this, found, is_new, cx| {
            // A part of the stores would only make the rest jump in between later.
            if !is_new && found.stores.iter().any(|store| store.error.is_some()) {
                return;
            }
            // Whoever already looks at the old results stays where they are.
            if !this.is_old {
                this.arrived = (this.arrived.0 + 1, Instant::now());
                this.keys.set(None);
                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
            }
            this.results = Some(found);
            this.is_old = !is_new;
            if is_new {
                this.task = None;
                this.is_offline = !this.shell.read(cx).state.is_online();
            }
        }));
        cx.notify();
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
