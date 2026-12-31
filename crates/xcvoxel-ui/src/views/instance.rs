//! Page of a single instance: header, tabs and linked modpack bar.

use std::mem::discriminant;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, AnyView, Context, Corners, Entity, ExternalPaths, FontWeight, Task, Window,
    div, linear_color_stop, linear_gradient,
};
use xcvoxel_app::Launcher;
use xcvoxel_core::InstanceRecord;
use xcvoxel_instance::LinkedPack;
use xcvoxel_store::Version;

use super::content::ContentTab;
use super::culprit::culprit_bar;
use super::instance_settings::SettingsTab;
use super::log::LogTab;
use super::screenshots::ScreenshotsTab;
use super::worlds::WorldsTab;
use crate::backend;
use crate::components::{
    Disableable as _, NeedsInternet as _, banner, button, card, card_row, hint, icon_plate,
    nav_tabs, pressable, progress_bar, small_icon, u,
};
use crate::dialogs;
use crate::motion;
use crate::shell::XcVoxelShell;
use crate::state::{ActiveTask, InstanceTab, LauncherState, Page};
use crate::views::instance_actions::{instance_menu, play_button, running_since};
use crate::views::library::{play_history, version_line};

pub struct InstancePage {
    shell: Entity<XcVoxelShell>,
    id: String,
    /// Tabs that were opened so far.
    tabs: Vec<(InstanceTab, AnyView)>,
    seen: Option<u64>,
    pack: Option<LinkedPack>,
    pack_update: Option<Version>,
    pack_scan: Option<Task<()>>,
    _pack_check: Task<()>,
}

impl InstancePage {
    pub fn new(shell: Entity<XcVoxelShell>, id: String, cx: &mut Context<Self>) -> Self {
        let launcher = backend::launcher(cx);
        let inst = shell.read(cx).state.instance(&id).cloned();
        // A search may go on since the last start of the launcher.
        if let Some(inst) = inst.clone() {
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
            tabs: Vec::new(),
            seen: None,
            pack: None,
            pack_update: None,
            pack_scan: None,
            _pack_check: pack_check,
        }
    }

    fn refresh_pack(&mut self, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        if self.seen == Some(state.files_revision) {
            return;
        }
        self.seen = Some(state.files_revision);
        let Some(inst) = state.instance(&self.id).cloned() else {
            return;
        };
        self.pack_scan = Some(backend::run_blocking(
            cx,
            move |launcher| launcher.settings(&inst).ok().and_then(|settings| settings.pack),
            |this, pack, _| {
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

    fn tab(&mut self, tab: InstanceTab, window: &mut Window, cx: &mut Context<Self>) -> AnyView {
        let is_it = |open: &InstanceTab| discriminant(open) == discriminant(&tab);
        if let Some((_, view)) = self.tabs.iter().find(|(open, _)| is_it(open)) {
            return view.clone();
        }
        let (shell, id) = (self.shell.clone(), self.id.clone());
        let view: AnyView = match tab {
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
        let unlink = {
            let (shell, id) = (shell.clone(), id.clone());
            let title = state.tf("pack.unlink_title", &[("name", &pack.name)]);
            let (body, ok, cancel) =
                (state.t("pack.unlink_body"), state.t("pack.unlink"), state.t("action.cancel"));
            button("pack-unlink").ghost().label(state.t("pack.unlink")).disabled(blocked).on_click(
                move |_, window, cx| {
                    let (shell, id) = (shell.clone(), id.clone());
                    dialogs::confirm_harmless(
                        title.clone(),
                        body.clone(),
                        ok.clone(),
                        cancel.clone(),
                        move |_, cx| shell.update(cx, |shell, cx| shell.unlink_modpack(&id, cx)),
                        window,
                        cx,
                    );
                },
            )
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
                .child(unlink)
                .children(update),
        )
    }
}

impl Render for InstancePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_pack(cx);
        let Page::Instance(_, tab) = *self.shell.read(cx).state.page() else {
            return div().into_any_element();
        };
        let body = self.tab(tab, window, cx);
        let state = &self.shell.read(cx).state;
        // Gone for a moment while a deleted instance's page closes.
        let Some(inst) = state.instance(&self.id) else {
            return div().into_any_element();
        };
        let p = state.palette;
        let pack_bar = matches!(tab, InstanceTab::Content(_))
            .then(|| self.pack.as_ref().map(|pack| self.pack_card(state, pack)))
            .flatten();
        v_flex()
            .id("instance-page")
            .size_full()
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(p.accent_aqua_soft))
            .on_drop(cx.listener(|this, dropped: &ExternalPaths, window, cx| {
                let id = this.id.clone();
                let paths = dropped.paths().to_vec();
                this.shell.update(cx, |shell, cx| {
                    shell.handle_instance_drop(id, paths, window, cx);
                });
            }))
            .child(header(state, inst, tab, &self.shell))
            .children(
                culprit_bar(state, inst, &self.shell)
                    .map(|bar| div().flex_none().px(u(28.0)).pb(u(8.0)).child(bar)),
            )
            .children(pack_bar.map(|bar| div().flex_none().px(u(28.0)).pb(u(8.0)).child(bar)))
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
    let tabs = [
        InstanceTab::default_for(inst.loader),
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
        let label = state.running_label(run);
        running_since(&inst.id, label, run.started_at, state).into_any_element()
    } else if state.runs_elsewhere(&inst.id) {
        running_since(&inst.id, state.t("stage.running"), None, state).into_any_element()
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
        .child(div().relative().px(u(28.0)).mb(u(12.0)).child(nav_tabs(
            "instance-tabs",
            tabs.map(|tab| (tab_icon(tab), state.t(tab_label(tab)))),
            tabs.iter().position(|other| discriminant(other) == discriminant(&tab)),
            p,
            move |ix, _, cx| {
                for_tabs.update(cx, |shell, cx| shell.open_instance(&id, tabs[*ix], cx));
            },
        )));
    menu.on(header)
}

fn tab_icon(tab: InstanceTab) -> IconName {
    match tab {
        InstanceTab::Content(_) => IconName::Package,
        InstanceTab::Worlds => IconName::Globe,
        InstanceTab::Screenshots => IconName::Camera,
        InstanceTab::Log => IconName::ScrollText,
        InstanceTab::Settings => IconName::Settings,
    }
}

pub fn tab_label(tab: InstanceTab) -> &'static str {
    match tab {
        InstanceTab::Content(_) => "instance.tab_content",
        InstanceTab::Worlds => "instance.tab_worlds",
        InstanceTab::Screenshots => "instance.tab_screenshots",
        InstanceTab::Log => "instance.tab_log",
        InstanceTab::Settings => "instance.tab_settings",
    }
}
