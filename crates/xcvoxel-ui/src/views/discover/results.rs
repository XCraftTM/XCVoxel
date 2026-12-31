//! What the search found, as rows or as cards with pictures, and the pages of it.

use std::ops::Range;
use std::time::Duration;

use gpui_kit::accesskit::Role;
use gpui_kit::assets::IconName;
use gpui_kit::base::{PaginationItem, PaginationState};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, MoveDown};
use gpui_kit::component::scroll::ScrollbarAxis;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Corners, ElementId, Entity, FontWeight, KeyDownEvent, ScrollStrategy,
    SharedString, Window, div, uniform_list,
};
use xcvoxel_core::{ContentType, LibraryLayout};
use xcvoxel_store::{ProjectSummary, SearchHit, SortBy};

use super::DiscoverPage;
use super::filters::PANEL_WIDTH;
use crate::assets::instance_icon;
use crate::backend;
use crate::components::{
    Disableable as _, HoverUnless as _, ListScroll as _, NeedsInternet as _, Pressable, button,
    choice, cover, empty_state, hint, icon_button, notice_box, page_width, pick_box,
    pickable_entry, pressable, remote_icon, reverse_button, side_look, small_icon, store_icon, tag,
    tiles_per_line, title_link, u,
};
use crate::dialogs::install::{self, Wanted};
use crate::format;
use crate::list_keys::ListKey;
use crate::motion;
use crate::shell::XcVoxelShell;
use crate::skeleton;
use crate::state::{LauncherState, Page};
use crate::theme_bridge::XcPalette;
use crate::views::content::{kind_icon, type_label};
use crate::web_image::web_image;

const ROW_HEIGHT: f32 = 112.0;
const CARD_HEIGHT: f32 = 330.0;
const CARD_WIDTH: f32 = 280.0;
const PICTURE_HEIGHT: f32 = 140.0;
const GAP: f32 = 8.0;
/// The mouse only passes over projects it leaves sooner.
const REST: Duration = Duration::from_millis(90);
/// Room for the scrollbar next to the results.
const SCROLLBAR: f32 = 10.0;
/// More tags are behind a number.
const CARD_TAGS: usize = 2;
/// Usual width of a tag, and of everything else in a row.
const TAG_WIDTH: f32 = 95.0;
const BESIDE_TAGS: f32 = 295.0;
const PAGE_BUTTONS: usize = 7;
/// Rows from this width on have room for the name of the button with the details.
const WIDE_ROW: f32 = 720.0;

const PER_PAGE: [usize; 6] = [5, 10, 15, 20, 50, 100];

const SORTS: [(SortBy, &str); 5] = [
    (SortBy::Relevance, "discover.sort_relevance"),
    (SortBy::Downloads, "discover.sort_downloads"),
    (SortBy::Follows, "discover.sort_follows"),
    (SortBy::Updated, "discover.sort_updated"),
    (SortBy::Newest, "discover.sort_newest"),
];

/// How the results use the room there is.
#[derive(Clone, Copy)]
struct Shape {
    columns: usize,
    /// Tags of a project that are shown.
    tags: usize,
    is_grid: bool,
    is_wide: bool,
}

impl DiscoverPage {
    pub(super) fn results(
        &self,
        state: &LauncherState,
        window: &Window,
        cx: &Context<Self>,
    ) -> AnyElement {
        let outdated = self.stream.is_some() && self.task.is_some() && !self.is_old;
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .gap(u(10.0))
            .child(self.toolbar(state, cx))
            .when(!self.is_offline, |el| el.children(self.errors(state, cx)))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .when(outdated, |el| el.opacity(0.6))
                    .child(self.list(state, window, cx)),
            )
            .child(self.bottom_bar(state, cx))
            .into_any_element()
    }

    fn layout(&self, state: &LauncherState) -> LibraryLayout {
        let content = self.shown.content;
        // What these look like says more than their name.
        let usual = match content {
            ContentType::Shader | ContentType::ResourcePack => LibraryLayout::Grid,
            _ => LibraryLayout::List,
        };
        state.config.discover.layouts.get(content.as_str()).copied().unwrap_or(usual)
    }

    fn toolbar(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        let this = cx.entity();
        let sort = choice(
            "sort",
            SORTS.map(|(_, label)| state.t(label)).to_vec(),
            SORTS.iter().position(|(sort, _)| *sort == self.filters.sort),
            "",
            move |ix, _, cx| {
                this.update(cx, |this, cx| {
                    this.filters.sort = SORTS[ix].0;
                    // The least relevant first makes no sense.
                    this.filters.reversed &= this.filters.sort != SortBy::Relevance;
                    this.load(Duration::ZERO, cx);
                });
            },
        );
        let reverse = (self.filters.sort != SortBy::Relevance).then(|| {
            reverse_button(self.filters.reversed, state).on_click(cx.listener(|this, _, _, cx| {
                this.filters.reversed = !this.filters.reversed;
                this.load(Duration::ZERO, cx);
            }))
        });
        let (next, label, icon) = match self.layout(state) {
            LibraryLayout::Grid => (LibraryLayout::List, "library.layout_list", IconName::List),
            LibraryLayout::List => {
                (LibraryLayout::Grid, "library.layout_grid", IconName::LayoutGrid)
            }
        };
        let layout = icon_button("layout", state.t(label), icon, p).on_click(cx.listener(
            move |this, _, _, cx| {
                let content = this.shown.content.as_str().to_string();
                this.shell.update(cx, |shell, _| {
                    shell.state.config.discover.layouts.insert(content, next);
                    shell.state.save_config();
                });
                cx.notify();
            },
        ));
        let hidden = self.filters_hidden;
        let filters = icon_button(
            "toggle-filters",
            state.t(if hidden { "filter.show" } else { "filter.hide" }),
            IconName::ListFilter,
            p,
        )
        .aria_expanded(!hidden)
        .when(!hidden, |el| el.bg(p.bg_input))
        .on_click(cx.listener(|this, _, _, cx| {
            this.filters_hidden = !this.filters_hidden;
            cx.notify();
        }));
        h_flex()
            .flex_none()
            .gap(u(8.0))
            .child(filters)
            .child(
                div().flex_1().min_w_0().capture_action(cx.listener(Self::leave_search)).child(
                    Input::new(&self.search)
                        .prefix(small_icon(IconName::Search).text_color(p.text_muted))
                        .cleanable(true),
                ),
            )
            .child(sort)
            .children(reverse)
            .child(layout)
            .into_any_element()
    }

    /// Down in the search field leads to what was found.
    fn leave_search(&mut self, _: &MoveDown, window: &mut Window, cx: &mut Context<Self>) {
        self.keys.focus.focus(window, cx);
        cx.stop_propagation();
        cx.notify();
    }

    /// Stores that could not be asked.
    fn errors(&self, state: &LauncherState, cx: &Context<Self>) -> Vec<AnyElement> {
        let p = state.palette;
        let stores = self.stream.iter().flat_map(|stream| &stream.stores);
        let failed = stores.filter_map(|store| Some((&store.store_id, store.error.as_ref()?)));
        failed
            .enumerate()
            .map(|(ix, (store, error))| {
                let name = state.store_name(store);
                let title = state.tf("discover.store_failed", &[("store", &name)]);
                let text = v_flex().child(title).child(hint(state.explain(error), p));
                let retry = button(("retry", ix))
                    .label(state.t("action.retry"))
                    .on_click(cx.listener(|this, _, _, cx| this.request(Duration::ZERO, cx)))
                    .into_any_element();
                notice_box(kind_icon(self.shown.content), p.status_warn, text, Some(retry), p)
                    .into_any_element()
            })
            .collect()
    }

    fn list(&self, state: &LauncherState, window: &Window, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        let Some(stream) = &self.stream else {
            return self.outline(state, window);
        };
        let infinite = state.config.discover.infinite_scroll;
        let visible = self.shown_hits(state);
        if visible.is_empty() {
            if self.more_task.is_some() {
                return self.outline(state, window);
            }
            if self.is_offline {
                let (title, body) = (state.t("offline.discover"), state.t("offline.discover_body"));
                return empty_state(IconName::WifiOff, title, Some(body), None, p)
                    .into_any_element();
            }
            // The problem is already shown above.
            if stream.stores.iter().any(|store| store.error.is_some()) {
                return div().into_any_element();
            }
            if let Some(error) = &stream.failed {
                return self.failed_row(error, state, cx);
            }
            if stream.stores.is_empty() {
                return empty_state(
                    IconName::Store,
                    state.t("discover.no_store"),
                    Some(state.t("discover.no_store_body")),
                    None,
                    p,
                )
                .into_any_element();
            }
            if self.hiding_installed(state) && stream.had_any_raw_hits {
                return empty_state(
                    IconName::Check,
                    state.t("discover.all_installed"),
                    Some(state.t("discover.all_installed_body")),
                    None,
                    p,
                )
                .into_any_element();
            }
            return empty_state(
                IconName::SearchX,
                state.t("discover.nothing"),
                Some(state.t("discover.nothing_body")),
                None,
                p,
            )
            .into_any_element();
        }
        let shape = self.shape(state, window);
        let item_rows = visible.len().div_ceil(shape.columns);
        let loading_more = infinite && self.more_task.is_some();
        let row_count = item_rows + usize::from(loading_more || stream.failed.is_some());
        div()
            .id("results")
            .role(Role::ListBox)
            .aria_label(state.t(type_label(self.shown.content)))
            .track_focus(&self.keys.focus)
            .tab_index(0)
            .on_key_down(cx.listener(move |this, event, window, cx| {
                this.on_key(event, shape.columns, window, cx);
            }))
            .relative()
            .size_full()
            .child(
                uniform_list(
                    if shape.is_grid { "cards" } else { "rows" },
                    row_count,
                    cx.processor(move |this, range: Range<usize>, window, cx| {
                        let infinite = this.shell.read(cx).state.config.discover.infinite_scroll;
                        if infinite
                            && !this.is_old
                            && this.task.is_none()
                            && this.more_task.is_none()
                            && !this.more_queued
                            && this
                                .stream
                                .as_ref()
                                .is_some_and(|s| !s.exhausted && s.failed.is_none())
                            && range.end + 4 >= item_rows
                        {
                            this.more_queued = true;
                            let entity = cx.entity();
                            cx.defer(move |cx| {
                                entity.update(cx, |this, cx| {
                                    this.more_queued = false;
                                    this.load_more(cx);
                                });
                            });
                        }
                        let at = this.keys.highlighted(window);
                        range
                            .map(|line| {
                                if line < item_rows {
                                    return this.line(line, shape, at, cx);
                                }
                                let state = &this.shell.read(cx).state;
                                let stream = this.stream.as_ref();
                                match stream.and_then(|stream| stream.failed.as_ref()) {
                                    Some(error) => this.failed_row(error, state, cx),
                                    None => this.loading_row(shape, state),
                                }
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.scroll)
                .size_full(),
            )
            .list_scrollbar(&self.scroll, ScrollbarAxis::Vertical)
            .into_any_element()
    }

    /// Takes the place of results that could not be loaded.
    fn failed_row(&self, error: &str, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        let title = state.t("discover.more_failed");
        let text = v_flex().child(title).child(hint(state.explain(&error), p));
        let retry = button("retry-more")
            .label(state.t("action.retry"))
            .needs_internet(state)
            .on_click(cx.listener(|this, _, _, cx| this.load_more(cx)))
            .into_any_element();
        let row = notice_box(kind_icon(self.shown.content), p.status_warn, text, Some(retry), p);
        div().w_full().pr(u(SCROLLBAR)).child(row).into_any_element()
    }

    /// Single uniform-height skeleton row shown at the bottom of infinite scroll while loading.
    fn loading_row(&self, shape: Shape, state: &LauncherState) -> AnyElement {
        let p = state.palette;
        let surface = || div().rounded(p.radius_md).bg(p.bg_surface);
        let entry = |ix: usize| match shape.is_grid {
            true => surface()
                .h(u(CARD_HEIGHT))
                .child(skeleton::block(0.0, PICTURE_HEIGHT, p).w_full())
                .child(
                    h_flex()
                        .p(u(12.0))
                        .gap(u(10.0))
                        .child(skeleton::block(42.0, 42.0, p))
                        .child(skeleton::lines(ix, p)),
                )
                .child(v_flex().px(u(12.0)).child(skeleton::lines(ix + 2, p))),
            false => surface()
                .flex()
                .items_center()
                .h(u(ROW_HEIGHT))
                .px(u(14.0))
                .gap(u(14.0))
                .child(skeleton::block(84.0, 84.0, p))
                .child(skeleton::lines(ix, p))
                .child(skeleton::block(104.0, 32.0, p)),
        };
        let row = div()
            .w_full()
            .grid()
            .grid_cols(shape.columns as u16)
            .gap(u(GAP))
            .pb(u(GAP))
            .pr(u(SCROLLBAR))
            .children((0..shape.columns).map(entry));
        skeleton::outline(row)
    }

    /// How projects are arranged in the window.
    fn shape(&self, state: &LauncherState, window: &Window) -> Shape {
        let width = self.width(window);
        let is_wide = width > WIDE_ROW;
        // Room for the button with the details, with its name or only an icon.
        let details = match can_pick(self.shown.content) {
            true if is_wide => 80.0,
            true => 36.0,
            false => 0.0,
        };
        match self.layout(state) {
            LibraryLayout::Grid => Shape {
                columns: tiles_per_line(width, CARD_WIDTH, GAP),
                tags: CARD_TAGS,
                is_grid: true,
                is_wide: false,
            },
            LibraryLayout::List => Shape {
                columns: 1,
                tags: ((width - BESIDE_TAGS - details) / TAG_WIDTH).clamp(1.0, 5.0) as usize,
                is_grid: false,
                is_wide,
            },
        }
    }

    /// Projects that nobody knows yet.
    fn outline(&self, state: &LauncherState, window: &Window) -> AnyElement {
        const LINES: usize = 6;
        let p = state.palette;
        let shape = self.shape(state, window);
        let surface = || div().rounded(p.radius_md).bg(p.bg_surface);
        let entry = |ix: usize| match shape.is_grid {
            true => surface()
                .h(u(CARD_HEIGHT))
                .child(skeleton::block(0.0, PICTURE_HEIGHT, p).w_full())
                .child(
                    h_flex()
                        .p(u(12.0))
                        .gap(u(10.0))
                        .child(skeleton::block(42.0, 42.0, p))
                        .child(skeleton::lines(ix, p)),
                )
                .child(v_flex().px(u(12.0)).child(skeleton::lines(ix + 2, p))),
            false => surface()
                .flex()
                .items_center()
                .h(u(ROW_HEIGHT))
                .px(u(14.0))
                .gap(u(14.0))
                .child(skeleton::block(84.0, 84.0, p))
                .child(skeleton::lines(ix, p))
                .child(skeleton::block(104.0, 32.0, p)),
        };
        let entries = (0..LINES * shape.columns)
            .map(|ix| entry(ix).opacity(skeleton::fainter(ix / shape.columns, LINES)));
        let grid = div().grid().grid_cols(shape.columns as u16).gap(u(GAP)).pr(u(SCROLLBAR));
        skeleton::outline(grid.children(entries))
    }

    fn on_key(
        &mut self,
        event: &KeyDownEvent,
        columns: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = self.shown_hits(&self.shell.read(cx).state).len();
        match self.keys.press(event, count, columns, window, cx) {
            Some(ListKey::Moved(ix)) => {
                self.scroll.scroll_to_item(ix / columns, ScrollStrategy::Nearest);
                self.look_ahead(Some(ix), cx);
            }
            Some(ListKey::Pressed(ix)) => self.choose(ix, cx),
            Some(ListKey::Above) => {
                self.search.update(cx, |search, cx| search.focus(window, cx));
            }
            None => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Room for the results.
    fn width(&self, window: &Window) -> f32 {
        let panel = if self.filters_hidden { 0.0 } else { PANEL_WIDTH + 18.0 };
        page_width(window) - panel - SCROLLBAR
    }

    pub(super) fn hiding_installed(&self, state: &LauncherState) -> bool {
        self.instance(state).is_some() && state.config.discover.hide_installed
    }

    /// Hits currently shown on this page (or all loaded hits in infinite scroll mode).
    fn shown_hits(&self, state: &LauncherState) -> &[SearchHit] {
        let Some(stream) = &self.stream else {
            return &[];
        };
        let per_page = state.config.discover.per_page.clamp(1, 100);
        stream.page_slice(self.page, per_page, state.config.discover.infinite_scroll)
    }

    fn visible_hit(&self, pos: usize, state: &LauncherState) -> Option<&SearchHit> {
        self.shown_hits(state).get(pos)
    }

    fn line(&self, line: usize, shape: Shape, at: Option<usize>, cx: &Context<Self>) -> AnyElement {
        let state = &self.shell.read(cx).state;
        let hits = self.shown_hits(state);
        let entries: Vec<_> = hits
            .iter()
            .enumerate()
            .skip(line * shape.columns)
            .take(shape.columns)
            .map(|(pos, hit)| {
                let entry = self.entry(pos, hit, at == Some(pos), state, cx);
                match shape.is_grid {
                    true => self.card(entry, pos, hit, shape, state, cx),
                    false => self.row(entry, pos, hit, shape, state, cx),
                }
            })
            .collect();
        let entries = div()
            .w_full()
            .grid()
            .grid_cols(shape.columns as u16)
            .gap(u(GAP))
            .pb(u(GAP))
            .pr(u(SCROLLBAR))
            .children(entries);
        let (search, since) = self.arrived;
        let id = SharedString::from(format!("line-{search}-{line}"));
        motion::enter_in_turn(entries, id, line, since, cx).into_any_element()
    }

    // ---- A project --------------------------------------------------------------------------

    fn is_installed(&self, hit: &SearchHit) -> bool {
        let mut projects = std::iter::once(&hit.project).chain(&hit.also_in);
        projects.any(|p| self.installed.contains(&(p.store_id.clone(), p.id.clone())))
    }

    fn is_picked(&self, hit: &SearchHit, state: &LauncherState) -> bool {
        state.is_picked(self.shown.instance.as_deref(), &hit.project)
    }

    /// What a click on a project does: mark it, or open its page where nothing can be marked.
    fn choose(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.keys.set(Some(ix));
        cx.notify();
        let Some(hit) = self.visible_hit(ix, &self.shell.read(cx).state).cloned() else {
            return;
        };
        if !can_pick(hit.project.content_type) {
            self.open(ix, cx);
        } else if !self.is_installed(&hit) {
            let (instance, project) = (self.shown.instance.clone(), hit.project);
            self.shell.update(cx, |shell, cx| {
                shell.state.toggle_picked(instance.as_deref(), project);
                cx.notify();
            });
        }
    }

    fn open(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.keys.set(Some(ix));
        let offset = self.scroll.0.borrow().base_handle.offset();
        self.saved_scroll = Some(offset);
        self.left_for_project = true;
        let Some(project) =
            self.visible_hit(ix, &self.shell.read(cx).state).map(|hit| hit.project.clone())
        else {
            return;
        };
        let browse = self.shown.clone();
        self.shell.update(cx, |shell, cx| {
            let key = (project.store_id, project.id);
            shell.state.project_names.insert(key.clone(), project.title.into());
            shell.open_page(Page::Project(browse, key), cx);
        });
    }

    /// Load the page of a project soon, so that it is there with the click.
    fn look_ahead(&mut self, ix: Option<usize>, cx: &Context<Self>) {
        let launcher = backend::launcher(cx);
        let state = &self.shell.read(cx).state;
        let project = ix.and_then(|ix| self.visible_hit(ix, state)).map(|hit| &hit.project);
        self.ahead = project.map(|project| {
            let (store, id) = (project.store_id.clone(), project.id.clone());
            backend::start(cx, async move {
                tokio::time::sleep(REST).await;
                let registry = launcher.registry();
                if let Ok(store) = registry.get(&store)
                    && store.info().kind.is_cached()
                {
                    let _ = store.project(&id).await;
                }
            })
        });
    }

    /// Surface of a project.
    fn entry(
        &self,
        ix: usize,
        hit: &SearchHit,
        highlighted: bool,
        state: &LauncherState,
        cx: &Context<Self>,
    ) -> Pressable {
        let p = state.palette;
        let picked = self.is_picked(hit, state);
        let does_nothing = can_pick(hit.project.content_type) && self.is_installed(hit);
        let title = hit.project.title.clone();
        pickable_entry(("project", ix), title, picked, highlighted, p)
            .min_w_0()
            .rounded(p.radius_md)
            .bg(if highlighted { p.bg_elevated } else { p.bg_surface })
            .when(picked && !highlighted, |el| el.border_color(p.accent_aqua.alpha(0.6)))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                this.look_ahead(hovered.then_some(ix), cx);
            }))
            .map(|el| match does_nothing {
                true => el.cursor_default(),
                false => el
                    .hover_unless(picked, move |s| s.bg(p.bg_elevated))
                    .on_click(cx.listener(move |this, _, _, cx| this.choose(ix, cx))),
            })
    }

    /// Whether Tab stops at the buttons of a project. Only those of the current one are in reach,
    /// or it would take forever to get past the list.
    fn is_in_reach(&self, ix: usize) -> bool {
        ix == self.keys.at()
    }

    fn title(&self, ix: usize, hit: &SearchHit, p: XcPalette, cx: &Context<Self>) -> Pressable {
        title_link(("title", ix), hit.project.title.clone(), p)
            .tab_stop(self.is_in_reach(ix))
            .text_size(u(16.0))
            .line_height(u(22.0))
            .font_weight(FontWeight::SEMIBOLD)
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.open(ix, cx);
            }))
    }

    /// Buttons at the end of a project.
    fn buttons(
        &self,
        ix: usize,
        hit: &SearchHit,
        shape: Shape,
        state: &LauncherState,
        cx: &Context<Self>,
    ) -> AnyElement {
        let in_reach = self.is_in_reach(ix);
        // Other projects open with a click anywhere.
        let details = can_pick(hit.project.content_type).then(|| {
            let label = state.t("action.details");
            button(("details", ix))
                .ghost()
                .tab_stop(in_reach)
                .map(|button| match shape.is_wide {
                    true => button.label(label),
                    false => button.icon(small_icon(IconName::Info)).tooltip(label),
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.open(ix, cx);
                }))
        });
        let install = install_button(
            ("install", ix),
            &self.shell,
            state,
            Wanted {
                project: hit.project.clone(),
                version: None,
                fallback: self.unlocked_target(),
            },
            self.shown.instance.as_deref(),
            self.is_installed(hit),
        )
        .tab_stop(in_reach);
        let buttons = details.into_iter().chain([install]);
        h_flex()
            .flex_none()
            .gap(u(4.0))
            .children(buttons.map(|button| if shape.is_grid { button.small() } else { button }))
            .into_any_element()
    }

    fn row(
        &self,
        entry: Pressable,
        ix: usize,
        hit: &SearchHit,
        shape: Shape,
        state: &LauncherState,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = state.palette;
        let project = &hit.project;
        let author = (!project.author.is_empty()).then(|| {
            hint(state.tf("discover.by", &[("author", &project.author)]), p).min_w_0().truncate()
        });
        let boxes = can_pick(project.content_type).then(|| {
            // Keeps the icons in line when some are installed already.
            let pick = (!self.is_installed(hit)).then(|| pick_box(self.is_picked(hit, state), p));
            div().flex_none().w(u(22.0)).children(pick)
        });
        let numbers = h_flex().gap(u(14.0)).children(counts(ix, project, state));
        entry
            .flex()
            .items_center()
            .h(u(ROW_HEIGHT))
            .px(u(14.0))
            .py(u(12.0))
            .gap(u(14.0))
            .children(boxes)
            .child(remote_icon(project.icon_url.as_deref(), &project.title, 84.0, p))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .justify_between()
                    .child(
                        v_flex()
                            .child(
                                h_flex()
                                    .items_baseline()
                                    .gap(u(8.0))
                                    .child(self.title(ix, hit, p, cx))
                                    .children(author),
                            )
                            .child(project_summary(project, p)),
                    )
                    .child(self.tags(ix, hit, shape.tags, state)),
            )
            .child(
                v_flex()
                    .flex_none()
                    .h_full()
                    .items_end()
                    .justify_between()
                    .text_size(u(13.0))
                    .text_color(p.text_secondary)
                    .child(self.buttons(ix, hit, shape, state, cx))
                    .child(
                        v_flex()
                            .items_end()
                            .gap(u(2.0))
                            .child(numbers)
                            .children(project.updated.map(|at| updated(ix, at, state))),
                    ),
            )
            .into_any_element()
    }

    fn card(
        &self,
        entry: Pressable,
        ix: usize,
        hit: &SearchHit,
        shape: Shape,
        state: &LauncherState,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = state.palette;
        let project = &hit.project;
        let top = Corners { top_left: p.radius_md, top_right: p.radius_md, ..Corners::default() };
        let picture = div()
            .relative()
            .flex_none()
            .h(u(PICTURE_HEIGHT))
            .rounded_t(p.radius_md)
            .bg(p.bg_input)
            .map(|el| match &project.picture_url {
                Some(url) => el.child(cover(web_image(url.clone(), 640), top)),
                None => el.flex().items_center().justify_center().child(
                    Icon::new(kind_icon(project.content_type))
                        .size(u(40.0))
                        .text_color(p.text_muted),
                ),
            })
            .when(can_pick(project.content_type) && !self.is_installed(hit), |el| {
                // Darker around it, so it stands out from any picture.
                let ground = div().absolute().top(u(8.0)).left(u(8.0)).p(u(4.0));
                let ground = ground.rounded(u(9.0)).bg(p.bg_void.alpha(0.6));
                el.child(ground.child(pick_box(self.is_picked(hit, state), p)))
            });
        entry
            .flex()
            .flex_col()
            .h(u(CARD_HEIGHT))
            .child(picture)
            .child(
                v_flex()
                    .flex_1()
                    .min_h_0()
                    .p(u(12.0))
                    .justify_between()
                    .child(
                        h_flex()
                            .gap(u(10.0))
                            .child(remote_icon(
                                project.icon_url.as_deref(),
                                &project.title,
                                42.0,
                                p,
                            ))
                            .child(
                                v_flex()
                                    .min_w_0()
                                    .child(h_flex().child(self.title(ix, hit, p, cx)))
                                    .child(hint(project.author.clone(), p).truncate()),
                            ),
                    )
                    .child(project_summary(project, p))
                    .child(self.tags(ix, hit, shape.tags, state))
                    .child(
                        h_flex()
                            .justify_between()
                            .child(
                                h_flex()
                                    .gap(u(12.0))
                                    .text_size(u(13.0))
                                    .text_color(p.text_secondary)
                                    .children(counts(ix, project, state)),
                            )
                            .child(self.buttons(ix, hit, shape, state, cx)),
                    ),
            )
            .into_any_element()
    }

    /// Where it runs, what it is about and which loaders it is for.
    fn tags(&self, ix: usize, hit: &SearchHit, most: usize, state: &LauncherState) -> AnyElement {
        let p = state.palette;
        let project = &hit.project;
        let symbol = |icon: IconName| Icon::new(icon).size(u(13.0)).flex_none().into_any_element();
        let mut tags: Vec<(Option<AnyElement>, SharedString)> = Vec::new();
        if self.filters.all_stores {
            let stores = std::iter::once(project).chain(&hit.also_in);
            tags.extend(
                stores
                    .filter_map(|one| state.store(&one.store_id))
                    .map(|store| (Some(store_icon(store, 13.0, p)), store.name.clone().into())),
            );
        }
        tags.extend(project.side.map(|side| {
            let (icon, label) = side_look(side);
            (Some(symbol(icon)), state.t(label))
        }));
        tags.extend(project.categories.iter().map(|name| (None, name.clone().into())));
        tags.extend(project.loaders.iter().map(|loader| {
            let logo = instance_icon(loader.default_icon_key(), u(13.0));
            (Some(logo), loader.display_name().into())
        }));
        let shown = most.min(tags.len());
        let rest: Vec<_> = tags.split_off(shown).into_iter().map(|(_, name)| name).collect();
        let more = (!rest.is_empty()).then(|| {
            let names = SharedString::from(rest.join(", "));
            tag(None, format!("+{}", rest.len()), p)
                .id(("more-tags", ix))
                .tooltip(move |window, cx| Tooltip::new(names.clone()).build(window, cx))
        });
        h_flex()
            .h(u(22.0))
            .gap(u(5.0))
            .overflow_hidden()
            .children(tags.into_iter().map(|(icon, label)| tag(icon, label, p)))
            .children(more)
            .into_any_element()
    }

    // ---- Pages and selection ----------------------------------------------------------------

    fn go_to(&mut self, page: usize, cx: &mut Context<Self>) {
        self.saved_scroll = None;
        self.left_for_project = false;
        self.page = page;
        let (per_page, hiding, batch_size) = {
            let state = &self.shell.read(cx).state;
            (
                state.config.discover.per_page.clamp(1, 100),
                self.hiding_installed(state),
                self.stream_batch_size(state),
            )
        };
        if !hiding {
            self.request_fresh(Duration::ZERO, page, page, 0, cx);
            return;
        }
        if let Some(stream) = &self.stream {
            if let Some(rel) = page.checked_sub(stream.base_page) {
                let needed_end = (rel + 1).saturating_mul(per_page);
                let have_page = needed_end <= stream.hits.len()
                    || (stream.exhausted && rel.saturating_mul(per_page) < stream.hits.len());
                if have_page {
                    self.keys.set(None);
                    self.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                    return;
                }
                let missing = needed_end.saturating_sub(stream.hits.len());
                if !stream.exhausted && missing <= stream.batch_size.max(1).saturating_mul(4) {
                    self.append_batches(missing, true, cx);
                    return;
                }
                let baseline = stream.hidden_count;
                let raw_start = page.saturating_mul(per_page).saturating_add(baseline);
                let start_batch =
                    (raw_start / batch_size.max(1)).min(stream.upstream_pages.saturating_sub(1));
                self.request_fresh(Duration::ZERO, page, start_batch, baseline, cx);
                return;
            }
            if page == 0 {
                self.request_fresh(Duration::ZERO, 0, 0, 0, cx);
                return;
            }
            let start_batch = page.saturating_mul(per_page) / batch_size.max(1);
            self.request_fresh(Duration::ZERO, page, start_batch, 0, cx);
        } else {
            self.request_fresh(Duration::ZERO, 0, 0, 0, cx);
        }
    }

    fn bottom_bar(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        let instance = self.shown.instance.as_deref();
        let picked = state.picked(instance);
        let stream = self.stream.as_ref();
        let infinite = state.config.discover.infinite_scroll;
        let per_page = state.config.discover.per_page.clamp(1, 100);
        let hiding = self.hiding_installed(state);
        let left = if picked.is_empty() {
            let total = stream.map(|stream| {
                let total = stream.adjusted_total(per_page, hiding);
                let base = state.tf("discover.total", &[("n", &format::exact(total as u64))]);
                if hiding && stream.hidden_count > 0 {
                    format!(
                        "{base} · {}",
                        state.tn("discover.hidden_installed", stream.hidden_count)
                    )
                    .into()
                } else {
                    base
                }
            });
            hint(total.unwrap_or_default(), p).into_any_element()
        } else {
            let changing = instance.is_some_and(|id| state.is_active(id) || state.is_changing(id));
            let shell = self.shell.clone();
            let fallback = self.unlocked_target();
            h_flex()
                .gap(u(6.0))
                .child(
                    icon_button("clear-picked", state.t("content.clear"), IconName::X, p).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.shell.update(cx, |shell, cx| {
                                shell.state.keep_picked(|_| false);
                                cx.notify();
                            });
                        }),
                    ),
                )
                .child(state.tf("content.selected", &[("n", &picked.len().to_string())]))
                .child(
                    button("review-picked")
                        .primary()
                        .icon(small_icon(IconName::ListChecks))
                        .label(state.t("discover.review"))
                        .disabled(changing)
                        .ml(u(8.0))
                        .on_click({
                            let instance = self.shown.instance.clone();
                            move |_, window, cx| {
                                let id = instance.as_deref();
                                let picked = shell.read(cx).state.picked(id).to_vec();
                                install::start_all(
                                    &shell,
                                    picked,
                                    id,
                                    fallback.clone(),
                                    window,
                                    cx,
                                );
                            }
                        }),
                )
                .into_any_element()
        };
        let right = if infinite {
            let status = self
                .more_task
                .is_some()
                .then(|| hint(state.t("discover.loading_more"), p).into_any_element());
            h_flex().children(status).into_any_element()
        } else {
            let this = cx.entity();
            let per_page_choice = choice(
                "per-page",
                PER_PAGE.map(|n| state.tf("discover.per_page", &[("n", &n.to_string())])).to_vec(),
                PER_PAGE.iter().position(|n| *n == per_page),
                per_page.to_string(),
                move |ix, _, cx| {
                    this.update(cx, |this, cx| {
                        this.shell.update(cx, |shell, _| {
                            shell.state.config.discover.per_page = PER_PAGE[ix];
                            shell.state.save_config();
                        });
                        this.load(Duration::ZERO, cx);
                    });
                },
            );
            let pages = stream.map(|stream| stream.page_count(per_page, hiding));
            h_flex()
                .gap(u(12.0))
                .children(pages.and_then(|pages| self.pager(pages, state, cx)))
                .child(per_page_choice)
                .into_any_element()
        };
        h_flex()
            .flex_none()
            .flex_wrap()
            .min_h(u(40.0))
            .justify_between()
            .gap(u(10.0))
            .child(left)
            .child(right)
            .into_any_element()
    }

    fn pager(&self, pages: usize, state: &LauncherState, cx: &Context<Self>) -> Option<AnyElement> {
        if pages < 2 {
            return None;
        }
        let p = state.palette;
        let pager = PaginationState::new(self.page + 1, pages).visible_pages(PAGE_BUTTONS);
        let arrow = |id: &'static str, label: &str, icon: IconName, page: Option<usize>| {
            icon_button(id, state.t(label), icon, p)
                .size(u(32.0))
                .when(page.is_none(), |el| el.opacity(0.4).cursor_default())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(page) = page {
                        this.go_to(page - 1, cx);
                    }
                }))
        };
        let numbers = pager.items().into_iter().map(|item| match item {
            PaginationItem::Ellipsis(_) => {
                div().px(u(4.0)).text_color(p.text_muted).child("…").into_any_element()
            }
            PaginationItem::Page(page) => {
                let current = page == self.page + 1;
                let label = state.tf("discover.page", &[("n", &page.to_string())]);
                pressable(("page", page), label, p)
                    .aria_selected(current)
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(u(32.0))
                    .min_w(u(32.0))
                    .px(u(7.0))
                    .rounded(p.radius_sm)
                    .map(|el| match current {
                        true => el.bg(p.accent_aqua_soft).text_color(p.accent_aqua),
                        false => el
                            .text_color(p.text_secondary)
                            .hover(move |s| s.bg(p.bg_input).text_color(p.text_primary)),
                    })
                    .child(page.to_string())
                    .on_click(cx.listener(move |this, _, _, cx| this.go_to(page - 1, cx)))
                    .into_any_element()
            }
        });
        let (previous, next) = (pager.previous_page(), pager.next_page());
        Some(
            h_flex()
                .gap(u(2.0))
                .child(arrow("previous", "discover.previous", IconName::ChevronLeft, previous))
                .children(numbers)
                .child(arrow("next", "discover.next", IconName::ChevronRight, next))
                .into_any_element(),
        )
    }
}

/// Whether several can be marked and installed at once.
fn can_pick(content: ContentType) -> bool {
    matches!(content, ContentType::Mod | ContentType::ResourcePack | ContentType::Shader)
}

fn project_summary(project: &ProjectSummary, p: XcPalette) -> impl IntoElement + use<> {
    div()
        .line_clamp(2)
        .text_ellipsis()
        .text_size(u(14.0))
        .line_height(u(19.0))
        .text_color(p.text_secondary)
        .child(project.summary.replace('\n', " "))
}

/// Number or time in short form. The tooltip has all of it.
fn stat(
    id: impl Into<ElementId>,
    icon: IconName,
    text: SharedString,
    exact: SharedString,
) -> AnyElement {
    h_flex()
        .id(id)
        .flex_none()
        .gap(u(5.0))
        .child(Icon::new(icon).size(u(14.0)))
        .child(text)
        .tooltip(move |window, cx| Tooltip::new(exact.clone()).build(window, cx))
        .into_any_element()
}

fn counts(ix: usize, project: &ProjectSummary, state: &LauncherState) -> Vec<AnyElement> {
    let count = |id: &'static str, icon: IconName, key: &str, n: Option<u64>| {
        let n = n.filter(|n| *n > 0)?;
        let exact = state.tf(key, &[("n", &format::exact(n))]);
        Some(stat((id, ix), icon, format::count(n).into(), exact))
    };
    let downloads = count("downloads", IconName::Download, "discover.downloads", project.downloads);
    let follows = count("follows", IconName::Heart, "discover.follows", project.follows);
    downloads.into_iter().chain(follows).collect()
}

fn updated(ix: usize, at: i64, state: &LauncherState) -> AnyElement {
    let exact = state.tf("discover.updated", &[("date", &state.date_time(at))]);
    stat(("updated", ix), IconName::RotateCcwClock, state.relative_time(at), exact)
}

/// Button that installs a project and shows how that is going.
pub fn install_button(
    id: impl Into<ElementId>,
    shell: &Entity<XcVoxelShell>,
    state: &LauncherState,
    wanted: Wanted,
    instance: Option<&str>,
    installed: bool,
) -> Button {
    let button = button(id);
    if state.is_installing(&wanted.project.store_id, &wanted.project.id) {
        return button.label(state.t("action.installing")).loading(true);
    }
    if installed {
        return button
            .ghost()
            .icon(small_icon(IconName::Check))
            .label(state.t("content.installed"))
            .disabled(true);
    }
    let running = instance.is_some_and(|id| state.is_active(id) || state.is_changing(id));
    let (shell, instance) = (shell.clone(), instance.map(str::to_string));
    button
        .icon(small_icon(IconName::Download))
        .label(state.t("action.install"))
        .needs_internet(state)
        .disabled(running)
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            install::start(&shell, wanted.clone(), instance.as_deref(), window, cx);
        })
}

/// Button that marks a project, to install it together with others later.
pub fn pick_button(
    shell: &Entity<XcVoxelShell>,
    state: &LauncherState,
    project: &ProjectSummary,
    instance: Option<&str>,
) -> Option<Button> {
    let picked = state.is_picked(instance, project);
    let (shell, instance) = (shell.clone(), instance.map(str::to_string));
    let key = if picked { "discover.picked" } else { "action.select" };
    let project = Some(project.clone()).filter(|project| can_pick(project.content_type))?;
    Some(
        button("pick-project")
            .icon(small_icon(if picked { IconName::Check } else { IconName::ListPlus }))
            .label(state.t(key))
            .on_click(move |_, _: &mut Window, cx| {
                shell.update(cx, |shell, cx| {
                    shell.state.toggle_picked(instance.as_deref(), project.clone());
                    cx.notify();
                });
            }),
    )
}
