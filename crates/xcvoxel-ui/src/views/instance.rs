//! Page of a single instance: header, tabs and the overview.

use std::mem::discriminant;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, AnyView, Context, Corners, Entity, FontWeight, SharedString, Task, Window,
    div, linear_color_stop, linear_gradient,
};
use xcvoxel_app::Launcher;
use xcvoxel_core::{ContentFolder, InstanceOverview, InstanceRecord, LoaderKind};
use xcvoxel_instance::{ContentKind, LinkedPack, WorldInfo, worlds};
use xcvoxel_launch::QuickPlay;
use xcvoxel_store::Version;

use super::content::ContentTab;
use super::culprit::culprit_bar;
use super::instance_settings::SettingsTab;
use super::log::LogTab;
use super::screenshots::{self, ScreenshotsTab, pictures_per_line, screenshot_tile};
use super::worlds::{WorldsTab, supports_quick_play};
use crate::backend;
use crate::components::{
    Disableable as _, NeedsInternet as _, banner, button, card, card_row, hint, icon_plate,
    list_card, list_item, local_icon, play_icon_button, pressable, progress_bar, section_title,
    segmented, small_icon, time_ago, u,
};
use crate::dialogs;
use crate::motion;
use crate::shell::XcVoxelShell;
use crate::state::{ActiveTask, InstanceTab, LauncherState, Page};
use crate::views::instance_actions::{instance_menu, open_folder, play_button, running_since};
use crate::views::library::{play_history, version_line};

const MAX_WORLDS: usize = 5;

pub struct InstancePage {
    shell: Entity<XcVoxelShell>,
    id: String,
    /// Tabs that were opened so far.
    tabs: Vec<(InstanceTab, AnyView)>,
}

impl InstancePage {
    pub fn new(shell: Entity<XcVoxelShell>, id: String, cx: &mut Context<Self>) -> Self {
        // A search may go on since the last start of the launcher.
        if let Some(inst) = shell.read(cx).state.instance(&id).cloned() {
            let read = |launcher: Launcher| (launcher.culprit_search(&inst), inst.id);
            backend::run_blocking(cx, read, |this: &mut Self, (search, id), cx| {
                if let Some(search) = search {
                    this.shell.update(cx, |shell, cx| {
                        shell.state.culprit_searches.insert(id, search);
                        cx.notify();
                    });
                }
            })
            .detach();
        }
        Self { shell, id, tabs: Vec::new() }
    }

    fn tab(&mut self, tab: InstanceTab, window: &mut Window, cx: &mut Context<Self>) -> AnyView {
        let is_it = |open: &InstanceTab| discriminant(open) == discriminant(&tab);
        if let Some((_, view)) = self.tabs.iter().find(|(open, _)| is_it(open)) {
            return view.clone();
        }
        let (shell, id) = (self.shell.clone(), self.id.clone());
        let view: AnyView = match tab {
            InstanceTab::Overview => cx.new(|cx| OverviewTab::new(shell, id, cx)).into(),
            InstanceTab::Content(kind) => {
                cx.new(|cx| ContentTab::new(shell, id, kind, window, cx)).into()
            }
            InstanceTab::Worlds => cx.new(|cx| WorldsTab::new(shell, id, cx)).into(),
            InstanceTab::Screenshots => {
                cx.new(|cx| ScreenshotsTab::new(shell, id, window, cx)).into()
            }
            InstanceTab::Log => cx.new(|cx| LogTab::new(shell, id, window, cx)).into(),
            InstanceTab::Settings => cx.new(|cx| SettingsTab::new(shell, id, window, cx)).into(),
        };
        self.tabs.push((tab, view.clone()));
        view
    }
}

impl Render for InstancePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Page::Instance(_, tab) = *self.shell.read(cx).state.page() else {
            return div().into_any_element();
        };
        let body = self.tab(tab, window, cx);
        let state = &self.shell.read(cx).state;
        // Gone for a moment while a deleted instance's page closes.
        let Some(inst) = state.instance(&self.id) else {
            return div().into_any_element();
        };
        v_flex()
            .size_full()
            .child(header(state, inst, tab, &self.shell))
            .children(
                culprit_bar(state, inst, &self.shell)
                    .map(|bar| div().flex_none().px(u(28.0)).pb(u(8.0)).child(bar)),
            )
            .child(div().flex_1().min_h_0().child(motion::enter_later(
                div().size_full().child(body),
                tab_label(tab),
                (0.0, 10.0),
                cx,
            )))
            .into_any_element()
    }
}

fn header(
    state: &LauncherState,
    inst: &InstanceRecord,
    tab: InstanceTab,
    shell: &Entity<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = state.palette;
    // Mods do nothing without a loader.
    let content = match inst.loader {
        LoaderKind::Vanilla => ContentKind::ResourcePack,
        _ => ContentKind::Mod,
    };
    let tabs = [
        InstanceTab::Overview,
        InstanceTab::Content(content),
        InstanceTab::Worlds,
        InstanceTab::Screenshots,
        InstanceTab::Log,
        InstanceTab::Settings,
    ];
    let run = state.run(&inst.id);
    let change_icon = state.t("look.title");
    let (for_icon, icon_id) = (shell.clone(), inst.id.clone());
    let (for_tabs, id) = (shell.clone(), inst.id.clone());

    let status: AnyElement = if let Some(run) = run.filter(|run| run.is_running()) {
        running_since(&inst.id, state.running_label(run), run, state).into_any_element()
    } else if let Some(run) = run.filter(|run| run.is_active()) {
        let percent = state.launch_task(&inst.id).and_then(ActiveTask::percent);
        h_flex()
            .gap(u(12.0))
            .text_color(p.text_secondary)
            .child(div().w(u(180.0)).child(progress_bar("header-progress", percent).small()))
            .child(state.stage_label(run.stage))
            .into_any_element()
    } else if inst.last_played_at.is_none() && !state.is_loaded(&inst.id) {
        div().text_color(p.text_secondary).child(state.t("offline.not_loaded")).into_any_element()
    } else {
        play_history(state, inst).into_any_element()
    };

    let menu = instance_menu(shell, &inst.id);
    let more = button("more")
        .size(u(42.0))
        .icon(Icon::new(IconName::Ellipsis))
        .tooltip(state.t("action.more"));

    // Like the page itself.
    let corners = Corners { top_left: p.radius_lg, ..Corners::default() };
    let header = v_flex()
        .id("instance-header")
        .relative()
        .flex_none()
        .w_full()
        .children(banner(&inst.banner, &inst.icon_key, p.bg_base, corners))
        // Let the picture sink into the page.
        .child(div().absolute().inset_0().bg(linear_gradient(
            180.0,
            linear_color_stop(p.bg_base.alpha(0.0), 0.0),
            linear_color_stop(p.bg_base, 1.0),
        )))
        .child(
            h_flex()
                .relative()
                .w_full()
                .px(u(28.0))
                .pt(u(28.0))
                .pb(u(18.0))
                .gap(u(22.0))
                .child(
                    pressable("change-icon", change_icon.clone(), p)
                        .flex_none()
                        .rounded(p.radius_md)
                        .hover(move |s| s.border_color(p.accent_aqua))
                        .tooltip(move |window, cx| {
                            Tooltip::new(change_icon.clone()).build(window, cx)
                        })
                        .child(icon_plate(&inst.icon_key, &inst.plate, 96.0, p))
                        .on_click(move |_, window, cx| {
                            dialogs::look::open(&for_icon, &icon_id, window, cx);
                        }),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(u(4.0))
                        .child(
                            div()
                                .truncate()
                                .text_size(u(28.0))
                                .line_height(u(36.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(inst.name.clone()),
                        )
                        .child(div().text_color(p.text_secondary).child(version_line(inst)))
                        .child(status),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .gap(u(8.0))
                        .child(play_button(state, inst, shell))
                        .child(menu.behind(more, Anchor::TopRight)),
                ),
        )
        .child(div().relative().px(u(28.0)).pb(u(16.0)).flex().child(segmented(
            "instance-tabs",
            tabs.map(|tab| state.t(tab_label(tab))),
            tabs.iter().position(|other| discriminant(other) == discriminant(&tab)),
            p,
            move |ix, _, cx| {
                for_tabs.update(cx, |shell, cx| shell.open_instance(&id, tabs[*ix], cx));
            },
        )));
    menu.on(header)
}

pub fn tab_label(tab: InstanceTab) -> &'static str {
    match tab {
        InstanceTab::Overview => "instance.tab_overview",
        InstanceTab::Content(_) => "instance.tab_content",
        InstanceTab::Worlds => "instance.tab_worlds",
        InstanceTab::Screenshots => "instance.tab_screenshots",
        InstanceTab::Log => "instance.tab_log",
        InstanceTab::Settings => "instance.tab_settings",
    }
}

// -----------------------------------------------------------------------------
// Overview
// -----------------------------------------------------------------------------

struct OverviewTab {
    shell: Entity<XcVoxelShell>,
    id: String,
    /// Revision of the files that are shown.
    seen: Option<u64>,
    folder: Option<(InstanceOverview, Vec<WorldInfo>)>,
    /// Files that have to be downloaded in the browser.
    missing_files: usize,
    /// Tracked store files missing locally (e.g. after cross-device sync), plus first kind.
    missing_tracked: (usize, Option<ContentKind>),
    pack: Option<LinkedPack>,
    pack_update: Option<Version>,
    scan: Option<Task<()>>,
    _pack_check: Task<()>,
}

impl OverviewTab {
    fn new(shell: Entity<XcVoxelShell>, id: String, cx: &mut Context<Self>) -> Self {
        let launcher = backend::launcher(cx);
        let inst = shell.read(cx).state.instance(&id).cloned();
        let pack_check = backend::run(
            cx,
            async move {
                match inst {
                    Some(inst) => launcher.pack_update(&inst).await.ok().flatten(),
                    None => None,
                }
            },
            |this: &mut Self, update, _| this.pack_update = update,
        );
        Self {
            shell,
            id,
            seen: None,
            folder: None,
            missing_files: 0,
            missing_tracked: (0, None),
            pack: None,
            pack_update: None,
            scan: None,
            _pack_check: pack_check,
        }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        if self.seen == Some(state.files_revision) {
            return;
        }
        self.seen = Some(state.files_revision);
        let Some(inst) = state.instance(&self.id).cloned() else {
            return;
        };
        self.scan = Some(backend::run_blocking(
            cx,
            move |launcher| {
                let game_dir = launcher.game_dir(&inst);
                let pack = launcher.settings(&inst).ok().and_then(|settings| settings.pack);
                let folder = (InstanceOverview::scan(&game_dir), worlds::list_worlds(&game_dir));
                let missing_tracked =
                    ContentKind::ALL.into_iter().fold((0usize, None), |(total, first), kind| {
                        let n = launcher.missing_tracked(&inst, kind).len();
                        (total + n, first.or_else(|| (n > 0).then_some(kind)))
                    });
                (folder, launcher.manual_downloads(&inst).len(), missing_tracked, pack)
            },
            |this, (folder, missing_files, missing_tracked, pack), _| {
                (this.folder, this.missing_files, this.missing_tracked) =
                    (Some(folder), missing_files, missing_tracked);
                if this.pack != pack {
                    this.pack_update = this
                        .pack_update
                        .take()
                        .filter(|new| pack.as_ref().is_some_and(|p| p.version_id != new.id));
                    this.pack = pack;
                }
            },
        ));
    }

    fn open_tab(&self, tab: InstanceTab) -> impl Fn(&mut gpui_kit::App) + 'static {
        let (shell, id) = (self.shell.clone(), self.id.clone());
        move |cx| shell.update(cx, |shell, cx| shell.open_instance(&id, tab, cx))
    }

    /// Reminds of files that have to be downloaded in the browser.
    fn missing_files_card(&self, state: &LauncherState) -> impl IntoElement + use<> {
        let p = state.palette;
        let show = self.open_tab(InstanceTab::Content(ContentKind::Mod));
        card(p).child(
            card_row(p)
                .child(small_icon(IconName::FileDown).text_color(p.accent_aqua))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(state.tn("install.browser_needed", self.missing_files)),
                )
                .child(
                    button("missing-files")
                        .primary()
                        .label(state.t("action.show"))
                        .on_click(move |_, _, cx| show(cx)),
                ),
        )
    }

    /// Reminds of tracked files missing locally (for example after cross-device sync).
    fn missing_tracked_card(&self, state: &LauncherState) -> impl IntoElement + use<> {
        let p = state.palette;
        let kind = self.missing_tracked.1.unwrap_or(ContentKind::Mod);
        let show = self.open_tab(InstanceTab::Content(kind));
        card(p).child(
            card_row(p)
                .child(small_icon(IconName::Download).text_color(p.accent_aqua))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(state.tn("content.missing_local", self.missing_tracked.0)),
                )
                .child(
                    button("missing-tracked")
                        .primary()
                        .label(state.t("action.show"))
                        .on_click(move |_, _, cx| show(cx)),
                ),
        )
    }

    fn pack_card(&self, state: &LauncherState, pack: &LinkedPack) -> impl IntoElement + use<> {
        let p = state.palette;
        let (shell, id) = (self.shell.clone(), self.id.clone());
        let blocked = state.is_active(&id) || state.is_changing(&id);
        // Many authors repeat the name of the pack in the names of its versions.
        let version = pack.version.strip_prefix(&pack.name).unwrap_or(&pack.version).trim();
        let store = Some(&pack.store_id).filter(|id| !id.is_empty());
        let mut origin = vec![version.to_string()];
        origin.extend(store.map(|id| state.store_name(id).to_string()));
        origin.retain(|part| !part.is_empty());
        let versions = {
            let (shell, id) = (shell.clone(), id.clone());
            button("pack-versions")
                .ghost()
                .label(state.t("pack.other_version"))
                .disabled(blocked)
                .on_click(move |_, window, cx| {
                    dialogs::modpack::open_versions(&shell, &id, window, cx);
                })
        };
        let update = self.pack_update.clone().map(|version| {
            let label = state.tf("pack.update_to", &[("version", &version.name)]);
            button("pack-update")
                .primary()
                .icon(small_icon(IconName::CircleArrowUp))
                .label(label)
                .needs_internet(state)
                .disabled(blocked)
                .on_click(move |_, window, cx| {
                    dialogs::modpack::update(&shell, &id, version.clone(), window, cx);
                })
        });
        card(p).child(
            card_row(p)
                .child(small_icon(IconName::Package).text_color(p.accent_aqua))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().child(pack.name.clone()))
                        .child(hint(origin.join(" · "), p)),
                )
                .when(!pack.store_id.is_empty(), |row| row.child(versions))
                .children(update),
        )
    }

    fn worlds_card(
        &self,
        state: &LauncherState,
        inst: &InstanceRecord,
        worlds: &[WorldInfo],
    ) -> AnyElement {
        let p = state.palette;
        if worlds.is_empty() {
            return card(p)
                .child(card_row(p).child(hint(state.t("instance.worlds_empty"), p)))
                .into_any_element();
        }
        let can_join = supports_quick_play(inst);
        list_card(p)
            .children(worlds.iter().take(MAX_WORLDS).enumerate().map(|(ix, world)| {
                let open = self.open_tab(InstanceTab::Worlds);
                let (shell, id, folder) =
                    (self.shell.clone(), self.id.clone(), world.folder.clone());
                list_item(("world", ix), world.name.clone(), p)
                    .py(u(6.0))
                    .child(local_icon(world.icon.as_deref(), IconName::Globe, 36.0, p))
                    .child(div().flex_1().min_w_0().truncate().child(world.name.clone()))
                    .children(world.last_played.map(|at| time_ago(("world-time", ix), at, state)))
                    .when(can_join, |row| {
                        row.child(
                            play_icon_button(("play-world", ix), state.t("worlds.play"), p)
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    let target = QuickPlay::World(folder.clone());
                                    shell.update(cx, |shell, cx| {
                                        shell.quick_play(&id, target, cx);
                                    });
                                }),
                        )
                    })
                    .on_click(move |_, _, cx| open(cx))
            }))
            .into_any_element()
    }
}

impl Render for OverviewTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh(cx);
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        // The folder scan takes a few milliseconds, so there is nothing to show until it is done.
        let (Some((overview, worlds)), Some(inst)) = (&self.folder, state.instance(&self.id))
        else {
            return div().into_any_element();
        };
        let game_dir = state.game_dir(inst);

        let worlds = v_flex()
            .flex_1()
            .min_w_0()
            .gap(u(12.0))
            .child(section_title(state.t("instance.worlds"), p))
            .child(self.worlds_card(state, inst, worlds));

        // Vanilla ignores these folders, so they only show up once something is in them.
        let needs_loader = [ContentFolder::Mods, ContentFolder::ShaderPacks, ContentFolder::Config];
        let folders = v_flex()
            .flex_none()
            .w(u(300.0))
            .gap(u(12.0))
            .child(section_title(state.t("instance.folders"), p))
            .child(
                list_card(p).children(
                    ContentFolder::ALL
                        .into_iter()
                        .filter(|folder| {
                            inst.loader != LoaderKind::Vanilla
                                || !needs_loader.contains(folder)
                                || overview.count(*folder) > 0
                        })
                        .map(|folder| {
                            let path = game_dir.join(folder.dir_name());
                            let label = state.t(folder_label(folder));
                            list_item(folder.dir_name(), label.clone(), p)
                                .h(u(42.0))
                                .child(small_icon(folder_icon(folder)).text_color(p.text_secondary))
                                .child(div().flex_1().min_w_0().truncate().child(label))
                                .child(
                                    div()
                                        .text_size(u(13.0))
                                        .text_color(p.text_muted)
                                        .child(item_count(state, overview.count(folder))),
                                )
                                .on_click(move |_, _, cx| open_folder(&path, cx))
                        }),
                ),
            );

        let show_all = self.open_tab(InstanceTab::Screenshots);
        let newest = overview.screenshots.iter().take(pictures_per_line(window));
        let screenshots = (!overview.screenshots.is_empty()).then(|| {
            v_flex()
                .w_full()
                .gap(u(12.0))
                .child(
                    h_flex()
                        .justify_between()
                        .child(section_title(state.t("instance.screenshots"), p))
                        .child(
                            button("all-screenshots")
                                .ghost()
                                .small()
                                .label(state.t("instance.show_all"))
                                .on_click(move |_, _, cx| show_all(cx)),
                        ),
                )
                .child(h_flex().gap(u(screenshots::GAP)).children(newest.enumerate().map(
                    |(ix, shot)| {
                        let open = self.open_tab(InstanceTab::Screenshots);
                        screenshot_tile(ix, shot, state).on_click(move |_, _, cx| open(cx))
                    },
                )))
        });

        v_flex()
            .id("overview")
            .size_full()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .px(u(28.0))
                    .pt(u(8.0))
                    .pb(u(32.0))
                    .gap(u(28.0))
                    .when(self.missing_tracked.0 > 0, |page| {
                        page.child(self.missing_tracked_card(state))
                    })
                    .when(self.missing_files > 0, |page| page.child(self.missing_files_card(state)))
                    .children(self.pack.as_ref().map(|pack| self.pack_card(state, pack)))
                    .child(div().flex().items_start().gap(u(24.0)).child(worlds).child(folders))
                    .children(screenshots),
            )
            .into_any_element()
    }
}

fn folder_label(folder: ContentFolder) -> &'static str {
    match folder {
        ContentFolder::Mods => "folder.mods",
        ContentFolder::ResourcePacks => "folder.resource_packs",
        ContentFolder::ShaderPacks => "folder.shader_packs",
        ContentFolder::Saves => "folder.worlds",
        ContentFolder::Screenshots => "folder.screenshots",
        ContentFolder::Config => "folder.config",
    }
}

fn folder_icon(folder: ContentFolder) -> IconName {
    match folder {
        ContentFolder::Mods => IconName::Puzzle,
        ContentFolder::ResourcePacks => IconName::Package,
        ContentFolder::ShaderPacks => IconName::Sparkles,
        ContentFolder::Saves => IconName::Globe,
        ContentFolder::Screenshots => IconName::Camera,
        ContentFolder::Config => IconName::SlidersHorizontal,
    }
}

fn item_count(state: &LauncherState, count: usize) -> SharedString {
    match count {
        0 => state.t("folder.empty"),
        1 => state.t("folder.one_item"),
        n => state.tf("folder.items", &[("n", &n.to_string())]),
    }
}
