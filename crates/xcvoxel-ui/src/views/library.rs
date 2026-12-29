//! Library: the instance to continue with, then all instances by category.

use std::f32::consts::FRAC_PI_2;
use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, ClickEvent, Context, Div, Entity, FontWeight, SharedString, Stateful,
    Window, canvas, div, px, radians,
};
use xcvoxel_core::{
    ContentType, DEFAULT_GROUP_NAME, InstanceRecord, LibraryLayout, LibrarySort, LoaderKind,
};

use crate::assets::{backdrop, instance_icon};
use crate::components::{
    Disableable as _, HoverUnless as _, Menu, MenuItem, PAGE_PADDING, Pressable, banner, button,
    choice, empty_state, exact_time, icon_button, icon_plate, more_button, page_title, page_width,
    pick_box, pressable, progress_bar, reverse_button, section_title, small_icon, tiles_per_line,
    title_link, u,
};
use crate::dialogs;
use crate::motion;
use crate::plates::Backdrop;
use crate::shell::XcVoxelShell;
use crate::state::{ActiveTask, InstanceRunState, LauncherState, LibrarySection, Page};
use crate::views::instance_actions::{
    categories, instance_menu, pin_look, play_button, running_since,
};

const TILE_MIN_WIDTH: f32 = 164.0;
const TILE_GAP: f32 = 18.0;
const TILE_HEIGHT: f32 = 178.0;
const ROW_GAP: f32 = 2.0;
const ROW_HEIGHT: f32 = 58.0;
/// Libraries up to this size are always drawn as a whole.
const DRAW_ALL: usize = 40;
const SECTION_HEADER: f32 = 44.0;
const SECTION_GAP: f32 = 22.0;
/// Up to this library size, a "New instance" tile fills the otherwise empty row.
const SMALL_LIBRARY: usize = 3;

const LIBRARY_SORTS: [(LibrarySort, &str); 5] = [
    (LibrarySort::Manual, "library.sort_manual"),
    (LibrarySort::LastPlayed, "library.sort_last_played"),
    (LibrarySort::Playtime, "library.sort_playtime"),
    (LibrarySort::Name, "library.sort_name"),
    (LibrarySort::McVersion, "library.sort_version"),
];

const LOADER_FILTERS: [Option<LoaderKind>; 6] = [
    None,
    Some(LoaderKind::Vanilla),
    Some(LoaderKind::Fabric),
    Some(LoaderKind::NeoForge),
    Some(LoaderKind::Forge),
    Some(LoaderKind::Quilt),
];

/// Tells which instances of a large library are near the window. The others are replaced by empty
/// space of the same size, so scrolling stays smooth.
struct Nearby {
    visible: Range<f32>,
    columns: usize,
    /// Height of an instance and the space below it.
    height: f32,
    gap: f32,
    /// Where the instances of the current category start.
    top: f32,
    /// How many were drawn so far.
    drawn: usize,
}

/// Instances per line, the height of a line and the gap below it.
fn lines(state: &LauncherState, columns: usize) -> (usize, f32, f32) {
    match state.config.library_layout {
        LibraryLayout::Grid => (columns, TILE_HEIGHT, TILE_GAP),
        LibraryLayout::List => (1, ROW_HEIGHT, ROW_GAP),
    }
}

impl Nearby {
    /// `page_top` is where the page starts in the window, which is above it after scrolling.
    fn new(state: &LauncherState, page_top: f32, columns: usize, window: &Window) -> Self {
        let scale = f32::from(window.rem_size()) / 16.0;
        let screen = f32::from(window.viewport_size().height) / scale;
        let start = -page_top / scale;
        // Another screen in both directions, so nothing is missing while scrolling.
        let visible = match state.instances.len() {
            ..=DRAW_ALL => f32::MIN..f32::MAX,
            _ => start - screen..start + 2.0 * screen,
        };
        let (columns, height, gap) = lines(state, columns);
        // Panel, tool bar and the gaps between them.
        let top = if state.search.trim().is_empty() { 256.0 } else { 82.0 };
        Self { visible, columns, height, gap, top, drawn: 0 }
    }

    /// Only the first few instances of a single category.
    fn top_of(state: &LauncherState, columns: usize) -> Self {
        let (columns, height, gap) = lines(state, columns);
        Self { visible: 0.0..500.0, columns, height, gap, top: 0.0, drawn: 0 }
    }

    /// Go to the instances of the next category.
    fn enter(&mut self) {
        self.top += SECTION_HEADER;
    }

    fn contains(&self, index: usize) -> bool {
        let top = self.top + (index / self.columns) as f32 * (self.height + self.gap);
        top + self.height > self.visible.start && top < self.visible.end
    }

    fn leave(&mut self, section: &LibrarySection) {
        let lines = match section.instances.len() {
            _ if section.group.collapsed => 0,
            count => count.div_ceil(self.columns).max(1),
        };
        self.top += lines as f32 * (self.height + self.gap) + SECTION_GAP;
    }
}

pub fn render(
    shell: &XcVoxelShell,
    window: &mut Window,
    cx: &mut Context<XcVoxelShell>,
) -> AnyElement {
    let state = &shell.state;
    let p = state.palette;
    let Some(next) = state.continue_instance() else {
        return empty_library(state, cx);
    };

    let searching = !state.search.trim().is_empty() || state.library_loader_filter.is_some();
    let sections = state.library_sections();
    let columns = tiles_per_line(page_width(window), TILE_MIN_WIDTH, TILE_GAP).max(2);
    let mut nearby = Nearby::new(state, shell.library_top.get(), columns, window);
    let last = sections.len().saturating_sub(1);
    let no_results = sections.is_empty();

    let list = v_flex()
        .w_full()
        .gap(u(SECTION_GAP))
        .children(sections.into_iter().enumerate().map(|(ix, section)| {
            let (name, p) = (section.group.name.clone(), state.palette);
            let content = render_section(shell, section, ix == last, columns, &mut nearby, cx);
            shell.group_order.slot(name.clone(), content, p, cx, move |shell, moved, _| {
                shell.state.move_group(moved, &name);
            })
        }))
        .when(no_results, |el| {
            let clear = button("clear-search").label(state.t("library.clear_search")).on_click(
                cx.listener(|this, _, window, cx| {
                    this.search_input.update(cx, |input, cx| input.set_value("", window, cx));
                    this.state.search.clear();
                    this.state.library_loader_filter = None;
                    cx.notify();
                }),
            );
            let shown_query = if !state.search.trim().is_empty() {
                state.search.trim().to_string()
            } else {
                state
                    .library_loader_filter
                    .map(|l| l.display_name().to_string())
                    .unwrap_or_default()
            };
            el.h(u(320.0)).child(empty_state(
                IconName::Search,
                state.tf("library.no_results", &[("query", &shown_query)]),
                None,
                Some(clear.into_any_element()),
                p,
            ))
        });

    let page = v_flex().id("library").size_full().overflow_y_scrollbar().child(
        v_flex()
            .relative()
            .w_full()
            .min_h_full()
            .px(u(PAGE_PADDING))
            .pt(u(24.0))
            .pb(u(32.0))
            .gap(u(26.0))
            .child(watch_scrolling(shell, cx))
            .when(!searching, |el| el.child(continue_panel(state, next, cx)))
            .child(toolbar(shell, cx))
            .child(list),
    );
    v_flex()
        .size_full()
        .child(div().flex_1().min_h_0().child(page))
        .children((!state.marked.is_empty()).then(|| {
            let bar = div().flex_none().child(marked_bar(state, cx));
            motion::enter(bar, "marked-in", (0.0, 20.0), cx)
        }))
        .into_any_element()
}

/// What can be done with the marked instances. It stays in sight while the library scrolls.
fn marked_bar(state: &LauncherState, cx: &mut Context<XcVoxelShell>) -> impl IntoElement + use<> {
    let p = state.palette;
    let (shell, ids) = (cx.entity(), state.marked.clone());
    let blocked = ids.iter().any(|id| state.is_active(id) || state.is_changing(id));
    let (pin_label, pin_icon) = pin_look(state, &ids);
    let action = |id: &'static str, label: SharedString, icon: IconName| {
        button(id).ghost().icon(small_icon(icon)).label(label)
    };
    let (to_pin, to_move, to_delete) = (ids.clone(), ids.clone(), ids.clone());
    let for_delete = shell.clone();
    h_flex()
        .id("marked-bar")
        .flex_none()
        .h(u(56.0))
        .px(u(PAGE_PADDING))
        .gap(u(6.0))
        .border_t_1()
        .border_color(p.border_subtle)
        .bg(p.bg_surface)
        .child(icon_button("clear-marked", state.t("content.clear"), IconName::X, p).on_click(
            cx.listener(|this, _, _, cx| {
                this.state.marked.clear();
                cx.notify();
            }),
        ))
        .child(state.tf("content.selected", &[("n", &ids.len().to_string())]))
        .child(div().flex_1())
        .child(action("mark-all", state.t("action.select_all"), IconName::ListChecks).on_click(
            cx.listener(|this, _, _, cx| {
                this.state.mark_all_instances();
                cx.notify();
            }),
        ))
        .child(action("pin-marked", pin_label, pin_icon).on_click(cx.listener(
            move |this, _, _, cx| {
                this.state.toggle_pinned(&to_pin);
                cx.notify();
            },
        )))
        .child(
            action("move-marked", state.t("instance.move_to"), IconName::Folder)
                .dropdown_menu_with_anchor(Anchor::BottomRight, move |menu, _, cx| {
                    categories(menu, &shell, &to_move, cx)
                }),
        )
        .child(
            action("delete-marked", state.t("action.delete"), IconName::Trash)
                .disabled(blocked)
                .on_click(move |_, window, cx| {
                    dialogs::confirm_delete_instances(&for_delete, to_delete.clone(), window, cx);
                }),
        )
}

/// Box that marks an instance.
fn mark_box(
    state: &LauncherState,
    inst: &InstanceRecord,
    cx: &mut Context<XcVoxelShell>,
) -> Pressable {
    let p = state.palette;
    let (id, marked) = (inst.id.clone(), state.marked.contains(&inst.id));
    let label = state.tf("library.mark", &[("name", &inst.name)]);
    pressable(SharedString::from(format!("mark-{id}")), label, p)
        .aria_selected(marked)
        .flex_none()
        .rounded(u(7.0))
        .child(pick_box(marked, p))
        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
            cx.stop_propagation();
            this.state.mark_instance(&id, event.modifiers().shift);
            cx.notify();
        }))
}

/// Remembers how far the page is scrolled, for the next time it is drawn.
fn watch_scrolling(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> impl IntoElement {
    let (page_top, entity) = (shell.library_top.clone(), cx.entity());
    canvas(
        move |bounds, window, cx| {
            let top = f32::from(bounds.origin.y);
            let moved = (page_top.replace(top) - top).abs();
            // After a jump, for example with the scroll bar, other instances have to be drawn.
            if moved > f32::from(window.viewport_size().height) / 2.0 {
                cx.defer(move |cx| entity.update(cx, |_, cx| cx.notify()));
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .top_0()
    .size_0()
}

fn empty_library(state: &LauncherState, cx: &mut Context<XcVoxelShell>) -> AnyElement {
    let (for_create, for_import) = (cx.entity(), cx.entity());
    let ways_to_start = h_flex()
        .flex_wrap()
        .justify_center()
        .gap(u(8.0))
        .child(
            button("create-first")
                .primary()
                .icon(small_icon(IconName::Plus))
                .label(state.t("library.new_instance"))
                .on_click(move |_, window, cx| {
                    dialogs::new_instance::open(&for_create, None, window, cx);
                }),
        )
        .child(
            button("browse-first")
                .icon(small_icon(IconName::Compass))
                .label(state.t("library.browse_modpacks"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.open_discover(ContentType::Modpack, None, cx);
                })),
        )
        .child(
            button("import-first")
                .icon(small_icon(IconName::Import))
                .label(state.t("library.import_launcher"))
                .on_click(move |_, window, cx| dialogs::import::open(&for_import, window, cx)),
        );
    empty_state(
        IconName::Box,
        state.t("library.empty_title"),
        Some(state.t("library.empty_body")),
        Some(ways_to_start.into_any_element()),
        state.palette,
    )
    .into_any_element()
}

pub fn version_line(inst: &InstanceRecord) -> SharedString {
    version_label(inst.loader, &inst.mc_version)
}

/// "Minecraft 26.3", or "Fabric 26.4.1" with a mod loader.
pub fn version_label(loader: LoaderKind, mc_version: &str) -> SharedString {
    match loader {
        LoaderKind::Vanilla => format!("Minecraft {mc_version}").into(),
        loader => format!("{loader} {mc_version}").into(),
    }
}

/// Large panel for the instance the user most likely wants to play next.
fn continue_panel(
    state: &LauncherState,
    inst: &InstanceRecord,
    cx: &mut Context<XcVoxelShell>,
) -> AnyElement {
    let p = state.palette;
    let id = inst.id.clone();
    let run = state.run(&id);
    let preparing = run.is_some_and(|run| run.is_active() && !run.is_running());

    let status: AnyElement = if preparing {
        let stage = run.map(|run| state.stage_label(run.stage)).unwrap_or_default();
        let percent = state.launch_task(&id).and_then(ActiveTask::percent);
        v_flex()
            .max_w(u(320.0))
            .gap(u(8.0))
            .child(div().text_color(p.text_secondary).child(stage))
            .child(progress_bar("continue-progress", percent).small())
            .into_any_element()
    } else if let Some(run) = run.filter(|run| run.is_running()) {
        running_since("next", state.running_label(run), run, state).into_any_element()
    } else {
        play_history(state, inst).into_any_element()
    };

    let panel = pressable("continue", inst.name.clone(), p)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .w_full()
        .h(u(148.0))
        .gap(u(22.0))
        .px(u(24.0))
        .rounded(p.radius_lg)
        .bg(p.bg_surface)
        .overflow_hidden()
        .hover(move |s| s.border_color(p.border_strong))
        .children(banner(&inst.banner, &inst.icon_key, p.bg_surface, p.radius_lg))
        .child(icon_plate(&inst.icon_key, &inst.plate, 100.0, p))
        .child(
            v_flex()
                .relative()
                .flex_1()
                .min_w_0()
                .gap(u(4.0))
                .child(
                    div()
                        .truncate()
                        .text_size(u(26.0))
                        .line_height(u(34.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(inst.name.clone()),
                )
                .child(div().text_color(p.text_secondary).child(version_line(inst)))
                .child(status),
        )
        .child(div().relative().flex_none().child(play_button(state, inst, &cx.entity())))
        .on_click(cx.listener(move |this, _, _, cx| {
            this.open_instance_default(&id, cx);
        }));
    instance_menu(&cx.entity(), &inst.id).on(panel).into_any_element()
}

/// "Last played 3 h ago · Played 12 h 4 min"
pub fn play_history(state: &LauncherState, inst: &InstanceRecord) -> Stateful<Div> {
    let line = div().id("history").truncate().text_color(state.palette.text_secondary);
    let Some(last) = inst.last_played_at else {
        return line.child(state.t("library.never_played"));
    };
    let mut facts = vec![state.tf("instance.last_played", &[("when", &state.relative_time(last))])];
    if state.config.playtime.show {
        let time = state.duration(inst.playtime_secs);
        facts.push(state.tf("instance.played_for", &[("time", &time)]));
    }
    exact_time(line.child(facts.join(" · ")), last, state)
}

fn toolbar(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> impl IntoElement {
    let state = &shell.state;
    let p = state.palette;
    let entity = cx.entity();
    let for_category = entity.clone();
    let is_grid = state.config.library_layout == LibraryLayout::Grid;
    let (layout_label, layout_icon) = if is_grid {
        (state.t("library.layout_list"), IconName::List)
    } else {
        (state.t("library.layout_grid"), IconName::LayoutGrid)
    };
    let total: i64 = state.instances.iter().map(|inst| inst.playtime_secs).sum();
    let total = (total > 0 && state.config.playtime.show_total).then(|| {
        let text = state.tf("instance.played_for", &[("time", &state.duration(total))]);
        let explanation = state.t("playtime.open");
        title_link("playtime", text, p)
            .mx(u(8.0))
            .text_size(u(13.0))
            .text_color(p.text_muted)
            .tooltip(move |window, cx| Tooltip::new(explanation.clone()).build(window, cx))
            .on_click(cx.listener(|this, _, _, cx| this.open_page(Page::Playtime, cx)))
    });

    let for_sort = entity.clone();
    let sort_labels: Vec<SharedString> = LIBRARY_SORTS.map(|(_, key)| state.t(key)).to_vec();
    let sort_selected = LIBRARY_SORTS.iter().position(|(s, _)| *s == state.config.library_sort);
    let sort_choice = choice("library-sort", sort_labels, sort_selected, "", move |ix, _, cx| {
        for_sort.update(cx, |shell, cx| {
            shell.state.config.library_sort = LIBRARY_SORTS[ix].0;
            shell.state.save_config();
            cx.notify();
        });
    });
    let sort_reverse = (state.config.library_sort != LibrarySort::Manual).then(|| {
        reverse_button(state.config.library_sort_reversed, state).on_click(cx.listener(
            |this, _, _, cx| {
                this.state.config.library_sort_reversed = !this.state.config.library_sort_reversed;
                this.state.save_config();
                cx.notify();
            },
        ))
    });
    let for_loader = entity.clone();
    let loader_labels: Vec<SharedString> = LOADER_FILTERS
        .map(|loader| match loader {
            None => state.t("library.loader_all"),
            Some(l) => l.display_name().into(),
        })
        .to_vec();
    let loader_selected = LOADER_FILTERS.iter().position(|l| *l == state.library_loader_filter);
    let loader_choice =
        choice("library-loader", loader_labels, loader_selected, "", move |ix, _, cx| {
            for_loader.update(cx, |shell, cx| {
                shell.state.library_loader_filter = LOADER_FILTERS[ix];
                cx.notify();
            });
        });

    h_flex()
        .flex_none()
        .w_full()
        .gap(u(8.0))
        .child(page_title(state.t("nav.library"), p).mr(u(8.0)))
        .child(
            div().w(u(220.0)).child(
                Input::new(&shell.search_input)
                    .prefix(small_icon(IconName::Search).text_color(p.text_muted))
                    .cleanable(true),
            ),
        )
        .child(loader_choice)
        .child(sort_choice)
        .children(sort_reverse)
        .child(div().flex_1())
        .children(total)
        .child(icon_button("layout", layout_label, layout_icon, p).on_click(cx.listener(
            |this, _, _, cx| {
                this.state.config.library_layout = match this.state.config.library_layout {
                    LibraryLayout::Grid => LibraryLayout::List,
                    LibraryLayout::List => LibraryLayout::Grid,
                };
                this.state.save_config();
                cx.notify();
            },
        )))
        .child(
            icon_button("new-category", state.t("library.new_category"), IconName::FolderPlus, p)
                .on_click(move |_, window, cx| {
                    dialogs::category::open_new(&for_category, window, cx);
                }),
        )
        .child(
            h_flex()
                .ml(u(4.0))
                .gap(px(1.0))
                .child(
                    button("new-instance")
                        .primary()
                        .rounded_r(px(0.0))
                        .icon(Icon::new(IconName::Plus))
                        .label(state.t("library.new_instance"))
                        .on_click({
                            let entity = entity.clone();
                            move |_, window, cx| {
                                dialogs::new_instance::open(&entity, None, window, cx);
                            }
                        }),
                )
                .child(
                    button("import")
                        .primary()
                        .rounded_l(px(0.0))
                        .icon(Icon::new(IconName::ChevronDown))
                        .tooltip(state.t("library.import"))
                        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
                            import_menu(menu, &entity, cx)
                        }),
                ),
        )
}

/// Other ways to get an instance than starting from scratch.
fn import_menu(
    menu: PopupMenu,
    shell: &Entity<XcVoxelShell>,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let state = &shell.read(cx).state;
    let (browse, pack, launcher) = (
        state.t("library.browse_modpacks"),
        state.t("library.import_pack"),
        state.t("library.import_launcher"),
    );
    let (for_browse, for_pack, for_launcher) = (shell.clone(), shell.clone(), shell.clone());
    menu.item(MenuItem::new(browse).icon(small_icon(IconName::Compass)).on_click(
        move |_, _, cx| {
            for_browse.update(cx, |shell, cx| shell.open_discover(ContentType::Modpack, None, cx));
        },
    ))
    .item(
        MenuItem::new(pack)
            .icon(small_icon(IconName::FileArchive))
            .on_click(move |_, window, cx| dialogs::modpack::open_source(&for_pack, window, cx)),
    )
    .item(
        MenuItem::new(launcher)
            .icon(small_icon(IconName::Import))
            .on_click(move |_, window, cx| dialogs::import::open(&for_launcher, window, cx)),
    )
}

// -----------------------------------------------------------------------------
// Categories
// -----------------------------------------------------------------------------

fn render_section(
    shell: &XcVoxelShell,
    section: LibrarySection,
    is_last: bool,
    columns: usize,
    nearby: &mut Nearby,
    cx: &mut Context<XcVoxelShell>,
) -> AnyElement {
    let state = &shell.state;
    let p = state.palette;
    let name = section.group.name.clone();
    let is_empty = section.instances.is_empty();
    let show_new_tile = is_last
        && !is_empty
        && state.search.trim().is_empty()
        && state.instances.len() <= SMALL_LIBRARY;

    nearby.enter();
    let mut instances = Vec::with_capacity(section.instances.len());
    if !section.group.collapsed {
        for (ix, inst) in section.instances.iter().enumerate() {
            instances.push(match nearby.contains(ix) {
                true => {
                    nearby.drawn += 1;
                    let entry = div().min_w_0().child(place(shell, inst, cx));
                    let id = SharedString::from(format!("in-{}", inst.id));
                    let opened = motion::opened(cx);
                    motion::enter_in_turn(entry, id, nearby.drawn - 1, opened, cx)
                        .into_any_element()
                }
                false => div().h(u(nearby.height)).into_any_element(),
            });
        }
    }
    nearby.leave(&section);

    let content: AnyElement = if is_empty {
        h_flex()
            .h(u(64.0))
            .justify_center()
            .rounded(p.radius_md)
            .border_1()
            .border_dashed()
            .border_color(p.border_strong)
            .text_color(p.text_muted)
            .child(state.t("library.category_empty"))
            .into_any_element()
    } else {
        match state.config.library_layout {
            LibraryLayout::Grid => div()
                .grid()
                .grid_cols(columns as u16)
                .gap(u(TILE_GAP))
                .children(instances)
                .when(show_new_tile, |grid| grid.child(new_instance_tile(state, &name, cx)))
                .into_any_element(),
            LibraryLayout::List => v_flex().gap(u(ROW_GAP)).children(instances).into_any_element(),
        }
    };

    let draw = {
        let name = name.clone();
        move |shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>| {
            let mut sections = shell.state.library_sections().into_iter();
            match sections.find(|section| section.group.name == name) {
                Some(section) => {
                    let nearby = &mut Nearby::top_of(&shell.state, columns);
                    render_section(shell, section, false, columns, nearby, cx)
                }
                None => div().into_any_element(),
            }
        }
    };
    let collapsed = section.group.collapsed;
    let header = shell
        .group_order
        .handle(name.clone(), p, cx, draw)
        .child(section_header(state, &section, cx));
    let section = v_flex().w_full().gap(u(12.0)).child(header).when(!collapsed, |el| {
        let id = SharedString::from(format!("open-{name}"));
        el.child(motion::enter_later(div().child(content), id, (0.0, -10.0), cx))
    });
    if collapsed || is_empty {
        // Nothing in there makes room, so the category itself takes instances in.
        let area = shell.instance_order.area(name.clone(), cx, move |shell, id, _| {
            shell.state.move_instance(id, &name, None);
        });
        return area.child(section).into_any_element();
    }
    section.into_any_element()
}

fn section_header(
    state: &LauncherState,
    section: &LibrarySection,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement {
    let p = state.palette;
    let name = section.group.name.clone();
    let label = state.group_label(&name);
    let collapsed = section.group.collapsed;
    let group = SharedString::from(format!("section-{name}"));
    let (entity, for_menu, toggle) = (cx.entity(), name.clone(), name.clone());
    let menu = Menu::new(move |menu, _, cx| group_menu(menu, &entity, &for_menu, cx));
    let more = more_button(SharedString::from(format!("group-menu-{name}")), state).small();

    let header = h_flex()
        .id(group.clone())
        .group(group.clone())
        .w_full()
        .h(u(32.0))
        .gap(u(4.0))
        .child(
            pressable(SharedString::from(format!("group-{name}")), label.clone(), p)
                .aria_expanded(!collapsed)
                .flex()
                .items_center()
                .h_full()
                .gap(u(8.0))
                .ml(u(-8.0))
                .px(u(8.0))
                .rounded(p.radius_sm)
                .hover(move |s| s.bg(p.bg_surface))
                .child(motion::switch_over(
                    small_icon(IconName::ChevronRight).text_color(p.text_muted),
                    SharedString::from(format!("chevron-{name}")),
                    !collapsed,
                    cx,
                    |icon, open| icon.rotate(radians(open * FRAC_PI_2)),
                ))
                .child(section_title(label, p))
                .child(div().text_color(p.text_muted).child(section.instances.len().to_string()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.toggle_group_collapsed(&toggle);
                    cx.notify();
                })),
        )
        .child(
            div()
                .invisible()
                .group_hover(group, |s| s.visible())
                .child(menu.behind(more, Anchor::TopLeft)),
        );
    menu.on(header)
}

fn group_menu(
    menu: PopupMenu,
    shell: &Entity<XcVoxelShell>,
    name: &str,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let state = &shell.read(cx).state;
    let (add, rename, delete) =
        (state.t("library.new_instance"), state.t("action.rename"), state.t("action.delete"));
    let (for_add, for_rename, for_delete) = (shell.clone(), shell.clone(), shell.clone());
    let (add_name, rename_name, delete_name) =
        (name.to_string(), name.to_string(), name.to_string());

    let menu = menu
        .item(MenuItem::new(add).icon(small_icon(IconName::Plus)).on_click(move |_, window, cx| {
            dialogs::new_instance::open(&for_add, Some(add_name.clone()), window, cx);
        }))
        .item(MenuItem::new(rename).icon(small_icon(IconName::Pencil)).on_click(
            move |_, window, cx| {
                dialogs::category::open_rename(&for_rename, &rename_name, window, cx);
            },
        ));
    // Instances of a deleted category move to the default one, so that one has to stay.
    if name == DEFAULT_GROUP_NAME {
        return menu;
    }
    menu.separator().item(
        MenuItem::new(delete).icon(small_icon(IconName::Trash)).danger(state.palette).on_click(
            move |_, window, cx| {
                dialogs::confirm_delete_category(&for_delete, &delete_name, window, cx);
            },
        ),
    )
}

// -----------------------------------------------------------------------------
// Instances
// -----------------------------------------------------------------------------

/// An instance as a tile or row, whatever the user prefers.
fn entry(
    state: &LauncherState,
    inst: &InstanceRecord,
    cx: &mut Context<XcVoxelShell>,
) -> AnyElement {
    match state.config.library_layout {
        LibraryLayout::Grid => tile(state, inst, cx),
        LibraryLayout::List => row(state, inst, cx),
    }
}

/// Place of an instance, with which it can be moved elsewhere.
fn place(
    shell: &XcVoxelShell,
    inst: &InstanceRecord,
    cx: &mut Context<XcVoxelShell>,
) -> AnyElement {
    let p = shell.state.palette;
    let (id, target) = (inst.id.clone(), inst.id.clone());
    let draw =
        move |shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>| match shell.state.instance(&id)
        {
            Some(inst) => entry(&shell.state, inst, cx),
            None => div().into_any_element(),
        };
    let movable = shell
        .instance_order
        .handle(inst.id.clone(), p, cx, draw)
        .child(entry(&shell.state, inst, cx))
        .into_any_element();
    shell.instance_order.slot(inst.id.clone(), movable, p, cx, move |shell, id, _| {
        shell.state.take_place(id, &target);
    })
}

/// Round Play or Stop button that sits on a tile or at the end of a row.
fn quick_play(
    state: &LauncherState,
    inst: &InstanceRecord,
    cx: &mut Context<XcVoxelShell>,
) -> Pressable {
    let p = state.palette;
    let id = inst.id.clone();
    let running = state.run(&id).is_some_and(InstanceRunState::is_running);
    let label = state.t(if running { "action.stop" } else { "action.play" });
    pressable(SharedString::from(format!("quick-{id}")), label, p)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(u(38.0))
        .rounded(p.radius_sm)
        .text_color(if running { p.text_on_danger } else { p.text_on_play })
        .bg(if running { p.status_danger } else { p.status_play })
        .hover(move |s| {
            s.bg(if running { p.status_danger.opacity(0.85) } else { p.status_play_hover })
        })
        .child(Icon::new(if running { IconName::Square } else { IconName::Play }).size(u(18.0)))
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            if running {
                this.stop_instance(&id, cx);
            } else {
                this.play_instance(&id, cx);
            }
        }))
}

fn tile(
    state: &LauncherState,
    inst: &InstanceRecord,
    cx: &mut Context<XcVoxelShell>,
) -> AnyElement {
    let p = state.palette;
    let id = inst.id.clone();
    let group = SharedString::from(format!("tile-{id}"));
    let run = state.run(&id);
    let running = run.is_some_and(InstanceRunState::is_running);
    let preparing = run.is_some_and(InstanceRunState::is_active) && !running;
    let open_id = id.clone();
    let (marked, is_marking) = (state.marked.contains(&id), !state.marked.is_empty());

    let plate = div()
        .relative()
        .w_full()
        .h(u(124.0))
        .rounded(p.radius_md)
        .overflow_hidden()
        .child(backdrop(Backdrop::Plate, &inst.plate, &inst.icon_key, p.radius_md))
        .child(
            h_flex()
                .absolute()
                .inset_0()
                .justify_center()
                .child(instance_icon(&inst.icon_key, u(68.0))),
        )
        // Light up the plate on hover.
        .child(
            div()
                .absolute()
                .inset_0()
                .rounded(p.radius_md)
                .border_1()
                .border_color(p.text_primary.alpha(0.08))
                .when(!marked, |el| {
                    el.group_hover(group.clone(), move |s| {
                        s.bg(p.text_primary.alpha(0.05)).border_color(p.text_primary.alpha(0.28))
                    })
                })
                .when(marked, |el| el.border_2().border_color(p.accent_aqua)),
        )
        .child(
            // Darker around the box, so it stands out from any picture.
            div()
                .absolute()
                .top(u(8.0))
                .left(u(8.0))
                .p(u(3.0))
                .rounded(u(10.0))
                .bg(p.bg_void.alpha(0.6))
                .when(!is_marking, |el| el.invisible().group_hover(group.clone(), |s| s.visible()))
                .child(mark_box(state, inst, cx)),
        )
        .when(preparing, |el| {
            let percent = state.launch_task(&id).and_then(ActiveTask::percent);
            el.child(div().absolute().left(u(10.0)).right(u(10.0)).bottom(u(10.0)).child(
                progress_bar(SharedString::from(format!("tile-progress-{id}")), percent).small(),
            ))
        })
        .children(run.filter(|run| run.is_running()).map(|run| {
            let label = state.running_time(run).unwrap_or_else(|| state.t("stage.running"));
            running_since(&id, label, run, state)
                .absolute()
                .left(u(10.0))
                .bottom(u(10.0))
                .px(u(8.0))
                .py(u(2.0))
                .rounded(p.radius_sm)
                .bg(p.bg_void.alpha(0.8))
                .text_size(u(12.5))
        }))
        .when(!preparing, |el| {
            el.child(
                div()
                    .absolute()
                    .right(u(10.0))
                    .bottom(u(10.0))
                    .when(!running, |el| el.invisible().group_hover(group.clone(), |s| s.visible()))
                    .child(quick_play(state, inst, cx)),
            )
        });

    let tile = pressable(SharedString::from(format!("instance-{id}")), inst.name.clone(), p)
        .group(group.clone())
        .flex()
        .flex_col()
        .w_full()
        .gap(u(8.0))
        .rounded(p.radius_md)
        .child(plate)
        .child(
            v_flex()
                .min_w_0()
                .px(u(2.0))
                .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(inst.name.clone()))
                .child(
                    div()
                        .truncate()
                        .text_size(u(13.0))
                        .text_color(p.text_muted)
                        .child(version_line(inst)),
                ),
        )
        .aria_selected(marked)
        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
            this.click_instance(&open_id, event, cx);
        }));
    div()
        .relative()
        .min_w_0()
        .h(u(TILE_HEIGHT))
        .child(motion::lift(
            SharedString::from(format!("lift-{}", inst.id)),
            instance_menu(&cx.entity(), &inst.id).on(tile),
        ))
        .into_any_element()
}

fn new_instance_tile(
    state: &LauncherState,
    group: &str,
    cx: &mut Context<XcVoxelShell>,
) -> AnyElement {
    let p = state.palette;
    let entity = cx.entity();
    let group = group.to_string();
    pressable("new-instance-tile", state.t("library.new_instance"), p)
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(u(8.0))
        .w_full()
        .h(u(124.0))
        .rounded(p.radius_md)
        .border_dashed()
        .border_color(p.border_strong)
        .text_color(p.text_muted)
        .hover(move |s| s.bg(p.bg_surface).text_color(p.text_primary))
        .child(Icon::new(IconName::Plus).size(u(22.0)))
        .child(state.t("library.new_instance"))
        .on_click(move |_, window, cx| {
            dialogs::new_instance::open(&entity, Some(group.clone()), window, cx);
        })
        .into_any_element()
}

fn row(state: &LauncherState, inst: &InstanceRecord, cx: &mut Context<XcVoxelShell>) -> AnyElement {
    let p = state.palette;
    let id = inst.id.clone();
    let group = SharedString::from(format!("row-{id}"));
    let run = state.run(&id);
    let running = run.is_some_and(InstanceRunState::is_running);
    let preparing = run.is_some_and(InstanceRunState::is_active) && !running;
    let open_id = id.clone();
    let marked = state.marked.contains(&id);
    let last_played = div().id(SharedString::from(format!("played-{id}")));
    let last_played = match (run.filter(|run| run.is_running()), inst.last_played_at) {
        (Some(run), _) => running_since(&id, state.running_label(run), run, state),
        (None, Some(at)) => exact_time(last_played.child(state.relative_time(at)), at, state),
        (None, None) => last_played.child(state.t("library.never_played")),
    };
    let playtime = if inst.playtime_secs > 0 && state.config.playtime.show {
        state.tf("instance.played_for", &[("time", &state.duration(inst.playtime_secs))])
    } else {
        SharedString::default()
    };

    let row = pressable(SharedString::from(format!("instance-{id}")), inst.name.clone(), p)
        .group(group.clone())
        .relative()
        .flex()
        .items_center()
        .w_full()
        .h(u(ROW_HEIGHT))
        .gap(u(14.0))
        .px(u(10.0))
        .rounded(p.radius_md)
        .aria_selected(marked)
        .when(marked, |el| el.bg(p.accent_aqua_soft))
        .hover_unless(marked, move |s| s.bg(p.bg_surface))
        .child(mark_box(state, inst, cx))
        .child(icon_plate(&inst.icon_key, &inst.plate, 42.0, p))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(inst.name.clone()))
                .child(
                    div()
                        .truncate()
                        .text_size(u(13.0))
                        .text_color(p.text_muted)
                        .child(version_line(inst)),
                ),
        )
        .child(div().w(u(190.0)).flex_none().text_color(p.text_secondary).child(last_played))
        .child(div().w(u(180.0)).flex_none().text_color(p.text_secondary).child(playtime))
        .child(if preparing {
            let percent = state.launch_task(&id).and_then(ActiveTask::percent);
            div()
                .w(u(96.0))
                .child(progress_bar(SharedString::from(format!("row-progress-{id}")), percent))
                .into_any_element()
        } else {
            div()
                .when(!running, |el| el.invisible().group_hover(group.clone(), |s| s.visible()))
                .child(quick_play(state, inst, cx))
                .into_any_element()
        })
        .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
            this.click_instance(&open_id, event, cx);
        }));
    instance_menu(&cx.entity(), &inst.id).on(row).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_lines_near_the_window_are_drawn() {
        let mut nearby = Nearby {
            visible: 300.0..900.0,
            columns: 3,
            height: 178.0,
            gap: 18.0,
            top: 256.0,
            drawn: 0,
        };
        nearby.enter();
        // Lines start at 300, 496, 692, 888 and 1084.
        let drawn: Vec<usize> = (0..15).filter(|ix| nearby.contains(*ix)).collect();
        assert_eq!(drawn, (0..12).collect::<Vec<_>>());
        nearby.visible = 500.0..600.0;
        let drawn: Vec<usize> = (0..15).filter(|ix| nearby.contains(*ix)).collect();
        assert_eq!(drawn, [3, 4, 5]);
    }
}
