//! Window frame around the pages: title bar and navigation rail.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::progress::ProgressCircle;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Icon, Sizable as _, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, Context, ElementId, FontWeight, Pixels, Point, SharedString, Window,
    div, point, px,
};
use xcvoxel_core::ContentType;

use crate::assets::logo;
use crate::components::{
    HoverUnless as _, MenuItem, Pressable, account_head, button, dot, icon_button, icon_plate,
    icon_surface, menu_width, pressable, small_icon, u,
};
use crate::dialogs;
use crate::main_window::Closing;
use crate::motion;
use crate::shell::XcVoxelShell;
use crate::state::{ActiveTask, Browse, InstanceTab, LauncherState, Page, SettingsSection};
use crate::views::content::kind_label;
use crate::views::instance::tab_label;
use crate::views::instance_actions::instance_menu;
use crate::views::settings::section_label;

pub const RAIL_WIDTH: f32 = 64.0;

/// Where macOS puts the buttons of the window: in the middle of the bar, instead of the logo.
pub const MAC_BUTTONS: Point<Pixels> = point(px(14.0), px(15.0));

pub fn title_bar(
    shell: &XcVoxelShell,
    window: &Window,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement {
    let state = &shell.state;
    let p = state.palette;
    let step = |id, label, icon, forward| {
        let button = icon_surface(id, state.t(label), icon, p).occlude().size(u(30.0));
        if !state.can_go(forward) {
            return button.cursor_default().text_color(p.text_muted.opacity(0.45));
        }
        button
            .text_color(p.text_secondary)
            .hover(move |s| s.bg(p.bg_surface).text_color(p.text_primary))
            .on_click(cx.listener(move |this, _, _, cx| this.go(forward, cx)))
    };
    let back = step("back", "nav.back", IconName::ArrowLeft, false);
    let forward = step("forward", "nav.forward", IconName::ArrowRight, true);

    window_bar(cx).child(
        h_flex()
            .size_full()
            .min_w_0()
            .child(match cfg!(target_os = "macos") && !window.is_fullscreen() {
                true => div().flex_none().w(px(84.0)),
                false => {
                    div().flex().flex_none().w(u(RAIL_WIDTH)).justify_center().child(logo(u(24.0)))
                }
            })
            .child(back)
            .child(forward)
            .child(breadcrumbs(state, cx))
            .child(div().flex_1())
            .children(offline(state, cx).map(|pill| arrive("offline-in".into(), pill, cx)))
            .children(
                sync_conflict_pill(shell, cx)
                    .map(|pill| arrive("sync-conflict-in".into(), pill, cx)),
            )
            .children(
                activity(shell, cx)
                    .into_iter()
                    .enumerate()
                    .map(|(ix, pill)| arrive(("activity-in", ix).into(), pill, cx))
                    .collect::<Vec<_>>(),
            )
            .children(new_version(shell, cx).map(|pill| arrive("version-in".into(), pill, cx))),
    )
}

/// Something new in the title bar.
fn arrive(id: ElementId, pill: impl IntoElement, cx: &App) -> impl IntoElement {
    motion::enter(div().flex_none().child(pill), id, (14.0, 0.0), cx)
}

/// Title bar of the setup, which has no pages to go to.
pub fn bare_title_bar(
    shell: &XcVoxelShell,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    window_bar(cx).child(h_flex().size_full().justify_end().children(offline(&shell.state, cx)))
}

fn window_bar(cx: &mut Context<XcVoxelShell>) -> TitleBar {
    let close = cx.listener(|this, _, window, cx| {
        if this.may_close(Closing::Closed, window, cx) {
            window.remove_window();
        }
    });
    TitleBar::new().on_close_window(close).h(u(44.0)).pl(px(0.0))
}

/// The way to the open page. All parts but the last one lead there.
fn breadcrumbs(state: &LauncherState, cx: &Context<XcVoxelShell>) -> impl IntoElement + use<> {
    let p = state.palette;
    let mut crumbs = crumbs(state);
    let last = crumbs.pop().map(|(label, _)| {
        div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).px(u(6.0)).child(label)
    });
    let steps = crumbs.into_iter().enumerate().flat_map(|(ix, (label, page))| {
        let step = pressable(("crumb", ix), label.clone(), p)
            .occlude()
            .min_w_0()
            .truncate()
            .px(u(6.0))
            .py(u(2.0))
            .rounded(p.radius_sm)
            .text_color(p.text_secondary)
            .hover(move |s| s.bg(p.bg_surface).text_color(p.text_primary))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| this.open_page(page.clone(), cx)));
        let arrow = small_icon(IconName::ChevronRight).flex_none().text_color(p.text_muted);
        [step.into_any_element(), arrow.into_any_element()]
    });
    h_flex().min_w_0().ml(u(8.0)).children(steps).children(last)
}

fn crumbs(state: &LauncherState) -> Vec<(SharedString, Page)> {
    let page = state.page();
    let named = |label: &str| (state.t(label), page.clone());
    let instance = |id: &str, tab: InstanceTab| {
        let name = state.instance(id).map(|inst| inst.name.clone()).unwrap_or_default();
        let home = (name.into(), Page::Instance(id.to_string(), state.default_instance_tab(id)));
        let label = match tab {
            InstanceTab::Content(kind) => kind_label(kind),
            tab => tab_label(tab),
        };
        vec![
            (state.t("nav.library"), Page::Library),
            home,
            (state.t(label), Page::Instance(id.to_string(), tab)),
        ]
    };
    let discover = |browse: &Browse| match &browse.instance {
        Some(id) => {
            let mut crumbs = instance(id, InstanceTab::with(browse.content));
            let label = match browse.content {
                ContentType::Mod => "content.add_mods",
                ContentType::ResourcePack => "content.add_resource_packs",
                ContentType::Shader => "content.add_shaders",
                ContentType::DataPack => "content.add_data_packs",
                ContentType::World | ContentType::Modpack => "discover.add_content",
            };
            crumbs.push((state.t(label), Page::Discover(browse.clone())));
            crumbs
        }
        None => vec![(state.t("nav.discover"), Page::Discover(browse.clone()))],
    };
    match page {
        Page::Library => vec![named("nav.library")],
        Page::Skins => vec![named("nav.skins")],
        Page::Screenshots => vec![named("nav.screenshots")],
        Page::Playtime => {
            vec![(state.t("nav.library"), Page::Library), named("nav.playtime")]
        }
        Page::Settings(section) => {
            let first = Page::Settings(SettingsSection::Appearance);
            vec![(state.t("nav.settings"), first), named(section_label(*section))]
        }
        Page::Instance(id, tab) => instance(id, *tab),
        Page::Discover(browse) => discover(browse),
        Page::Project(browse, project) => {
            let name = state.project_names.get(project).cloned();
            let mut crumbs = discover(browse);
            crumbs.push((name.unwrap_or_else(|| "…".into()), page.clone()));
            crumbs
        }
    }
}

/// Tells that there is no internet, and looks for it again.
fn offline(state: &LauncherState, cx: &Context<XcVoxelShell>) -> Option<impl IntoElement + use<>> {
    let p = state.palette;
    let icon = small_icon(IconName::WifiOff).text_color(p.status_warn).into_any_element();
    let explanation = state.t("offline.body");
    (!state.is_online()).then(|| {
        pill("offline".into(), icon, state.t("offline.title"), p)
            .tooltip(move |window, cx| Tooltip::new(explanation.clone()).build(window, cx))
            .on_click(cx.listener(|this, _, _, cx| this.check_connection(cx)))
    })
}

/// Appears quietly only when cross-device sync detected an unmergeable conflict.
fn sync_conflict_pill(shell: &XcVoxelShell, cx: &Context<XcVoxelShell>) -> Option<AnyElement> {
    let state = &shell.state;
    if state.sync_conflicts.is_empty() {
        return None;
    }
    let p = state.palette;
    let icon = small_icon(IconName::TriangleAlert).text_color(p.status_warn).into_any_element();
    let label = state.tn("sync.conflict_pill", state.sync_conflicts.len());
    let entity = cx.entity();
    Some(
        pill("sync-conflict".into(), icon, label, p)
            .on_click(move |_, window, cx| dialogs::sync_conflict::open(&entity, window, cx))
            .into_any_element(),
    )
}

/// Pills for running games. Empty while nobody plays.
fn activity(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> Vec<AnyElement> {
    const MAX_PILLS: usize = 3;
    let state = &shell.state;
    let p = state.palette;

    let mut pills = Vec::new();
    for inst in &state.instances {
        let Some(run) = state.run(&inst.id).filter(|run| run.is_active()) else {
            continue;
        };
        let id = inst.id.clone();
        let indicator = if run.is_running() {
            dot(p.status_play).into_any_element()
        } else {
            let percent = state.launch_task(&inst.id).and_then(ActiveTask::percent);
            progress_circle("pill-progress", percent)
        };
        let label = match state.running_time(run) {
            _ if !run.is_running() => state.tf("downloads.preparing", &[("name", &inst.name)]),
            Some(time) => format!("{} · {time}", inst.name).into(),
            None => inst.name.clone().into(),
        };
        pills.push(
            pill(SharedString::from(format!("activity-{id}")), indicator, label, p)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_instance_default(&id, cx);
                }))
                .into_any_element(),
        );
    }
    pills.truncate(MAX_PILLS);
    pills
}

/// Leads to the new version of the launcher, shows update download progress, or restarts once it
/// is ready.
fn new_version(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> Option<AnyElement> {
    let state = &shell.state;
    let p = state.palette;
    let icon = |icon| small_icon(icon).text_color(p.accent_aqua).into_any_element();
    if let Some(staged) = &state.staged_update {
        let label = state.t("update.restart");
        let tip = state.tf("update.title", &[("version", &staged.release.version.to_string())]);
        let restart = pill("restart".into(), icon(IconName::RefreshCw), label, p)
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx));
        return Some(
            restart
                .on_click(cx.listener(|this, _, _, cx| this.apply_staged_update(cx)))
                .into_any_element(),
        );
    }
    if let Some(task) = state.launcher_update_task() {
        let indicator = progress_circle("update-progress", task.percent());
        let label = state.t("update.downloading");
        let tip = state.task_title(&task.kind);
        let downloading = pill("update-downloading".into(), indicator, label, p)
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx));
        return Some(
            downloading
                .on_click(cx.listener(|this, _, _, cx| this.show_downloads(true, cx)))
                .into_any_element(),
        );
    }
    let version = state.update.as_ref()?.release.version.to_string();
    let label = state.tf("update.available", &[("version", &version)]);
    let tip = state.tf("update.title", &[("version", &version)]);
    let entity = cx.entity();
    Some(
        pill("new-version".into(), icon(IconName::CircleArrowUp), label, p)
            .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            .on_click(move |_, window, cx| dialogs::update::open(&entity, window, cx))
            .into_any_element(),
    )
}

fn progress_circle(id: &'static str, percent: Option<f32>) -> AnyElement {
    ProgressCircle::new(id)
        .loading(percent.is_none())
        .value(percent.unwrap_or_default())
        .xsmall()
        .into_any_element()
}

fn pill(
    id: SharedString,
    indicator: AnyElement,
    label: SharedString,
    p: crate::theme_bridge::XcPalette,
) -> Pressable {
    pressable(id, label.clone(), p)
        .occlude()
        .flex()
        .flex_none()
        .items_center()
        .gap(u(8.0))
        .h(u(28.0))
        .max_w(u(260.0))
        .mr(u(8.0))
        .px(u(12.0))
        .rounded_full()
        .bg(p.bg_surface)
        .text_size(u(13.0))
        .hover(move |s| s.bg(p.bg_elevated))
        .child(indicator)
        .child(div().min_w_0().truncate().child(label))
}

pub fn rail(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> impl IntoElement {
    let state = &shell.state;
    let p = state.palette;
    let page = state.page();
    let discover = Page::Discover(Browse { content: ContentType::Modpack, instance: None });
    let in_instance_browse = matches!(
        page,
        Page::Discover(Browse { instance: Some(_), .. })
            | Page::Project(Browse { instance: Some(_), .. }, _)
    );
    let on_discover = matches!(page, Page::Discover(_) | Page::Project(..)) && !in_instance_browse;
    let on_library =
        matches!(page, Page::Library | Page::Instance(..) | Page::Playtime) || in_instance_browse;
    let on_settings = matches!(page, Page::Settings(_));

    let pinned: Vec<AnyElement> = state
        .pinned_instances()
        .map(|inst| {
            let id = inst.id.clone();
            let open = matches!(
                page,
                Page::Instance(open, _)
                    | Page::Discover(Browse { instance: Some(open), .. })
                    | Page::Project(Browse { instance: Some(open), .. }, _)
                    if *open == id
            );
            let running =
                state.run(&id).is_some_and(|run| run.is_running()) || state.runs_elsewhere(&id);
            let name = SharedString::from(inst.name.clone());
            let menu = instance_menu(&cx.entity(), &id);
            let pin = pressable(SharedString::from(format!("pin-{id}")), name.clone(), p)
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .size(u(44.0))
                .rounded(p.radius_md)
                .when(open, |el| el.bg(p.bg_surface))
                .hover(move |s| s.bg(p.bg_surface))
                .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx))
                .child(icon_plate(&inst.icon_key, &inst.plate, 34.0, p))
                .when(running, |el| {
                    el.child(
                        div().absolute().right(u(3.0)).bottom(u(3.0)).child(dot(p.status_play)),
                    )
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_instance_default(&id, cx);
                }));
            menu.on(pin).into_any_element()
        })
        .collect();

    v_flex()
        .relative()
        .flex_none()
        .w(u(RAIL_WIDTH))
        .h_full()
        .items_center()
        .pt(u(8.0))
        .pb(u(12.0))
        .gap(u(6.0))
        .child(motion::highlight("rail", p.accent_aqua_soft, p.radius_md, true))
        .child(rail_item(shell, "library", IconName::LayoutGrid, on_library, Page::Library, cx))
        .child(rail_item(shell, "discover", IconName::Compass, on_discover, discover, cx))
        .child(rail_item(shell, "skins", IconName::Shirt, *page == Page::Skins, Page::Skins, cx))
        .child(rail_item(
            shell,
            "screenshots",
            IconName::Camera,
            *page == Page::Screenshots,
            Page::Screenshots,
            cx,
        ))
        .when(!pinned.is_empty(), |rail| {
            rail.child(div().flex_none().w(u(28.0)).h(px(1.0)).my(u(4.0)).bg(p.border_default))
                .child(
                    v_flex()
                        .id("pinned")
                        .min_h_0()
                        .items_center()
                        .gap(u(4.0))
                        .overflow_y_scrollbar()
                        .children(pinned),
                )
        })
        .child(div().flex_1())
        .child(crate::views::downloads::rail_button(shell, cx))
        .child(rail_item(
            shell,
            "settings",
            IconName::Settings,
            on_settings,
            Page::Settings(SettingsSection::Appearance),
            cx,
        ))
        .child(account_button(shell, cx))
}

fn rail_item(
    shell: &XcVoxelShell,
    id: &'static str,
    icon: IconName,
    active: bool,
    page: Page,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement {
    let p = shell.state.palette;
    let label = shell.state.t(match page {
        Page::Library | Page::Instance(..) => "nav.library",
        Page::Discover(_) | Page::Project(..) => "nav.discover",
        Page::Skins => "nav.skins",
        Page::Screenshots => "nav.screenshots",
        Page::Playtime => "nav.playtime",
        Page::Settings(_) => "nav.settings",
    });
    pressable(id, label.clone(), p)
        .aria_selected(active)
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(u(44.0))
        .rounded(p.radius_md)
        .text_color(if active { p.accent_aqua } else { p.text_secondary })
        .when(active, |el| el.child(motion::selected("rail")))
        .hover_unless(active, move |s| s.bg(p.bg_surface).text_color(p.text_primary))
        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
        .child(Icon::new(icon).size(u(21.0)))
        .on_click(cx.listener(move |this, _, _, cx| this.open_page(page.clone(), cx)))
}

fn account_button(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> AnyElement {
    let state = &shell.state;
    let p = state.palette;
    let Some(active) = state.active_account() else {
        let label = state.t("accounts.sign_in");
        return icon_button("account", label, IconName::CircleUserRound, p)
            .size(u(44.0))
            .rounded(p.radius_md)
            .on_click(cx.listener(|this, _, _, cx| {
                this.open_page(Page::Settings(SettingsSection::Accounts), cx);
            }))
            .into_any_element();
    };

    let accounts: Vec<_> = state.accounts.iter().map(|a| (a.clone(), a.id == active.id)).collect();
    let (add, manage) = (state.t("accounts.add"), state.t("accounts.manage"));
    let entity = cx.entity();

    button("account")
        .ghost()
        .size(u(44.0))
        .p(px(0.0))
        .rounded(p.radius_md)
        .accessibility_label(active.username.clone())
        .tooltip(active.username.clone())
        .child(account_head(active, 32.0, p))
        .dropdown_menu_with_anchor(Anchor::BottomLeft, move |menu, window, _| {
            let mut menu =
                menu.min_w(menu_width(256.0, window)).check_side(gpui_kit::component::Side::Right);
            for (account, is_active) in accounts.clone() {
                let entity = entity.clone();
                let id = account.id.clone();
                let name: SharedString = account.username.clone().into();
                let head_account = account.clone();
                menu = menu.item(
                    MenuItem::new(name)
                        .height(42.0)
                        .checked(is_active)
                        .leading(move || account_head(&head_account, 26.0, p).into_any_element())
                        .on_click(move |_, _, cx| {
                            entity.update(cx, |shell, cx| shell.use_account(&id, cx))
                        }),
                );
            }
            let open = |label: &SharedString, icon, signs_in: bool| {
                let entity = entity.clone();
                let open = move |shell: &mut XcVoxelShell, cx: &mut Context<XcVoxelShell>| {
                    shell.open_page(Page::Settings(SettingsSection::Accounts), cx);
                    if signs_in {
                        shell.start_microsoft_login(cx);
                    }
                };
                MenuItem::new(label.clone())
                    .height(36.0)
                    .leading(move || {
                        h_flex()
                            .flex_none()
                            .size(u(26.0))
                            .justify_center()
                            .text_color(p.text_secondary)
                            .child(Icon::new(icon).size(u(17.0)))
                            .into_any_element()
                    })
                    .on_click(move |_, _, cx| entity.update(cx, open))
            };
            menu.separator().item(open(&add, IconName::UserPlus, true)).item(open(
                &manage,
                IconName::Users,
                false,
            ))
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;
    use xcvoxel_app::{Launcher, NewInstance};
    use xcvoxel_core::{DEFAULT_GROUP_NAME, LauncherPaths, LoaderKind};
    use xcvoxel_instance::ContentKind;

    use super::*;

    #[test]
    fn instance_and_browse_breadcrumbs_keep_library_root() {
        let tmp = TempDir::new().expect("temp dir");
        let launcher =
            Launcher::open(LauncherPaths::from_root(tmp.path(), true)).expect("open launcher");
        let mut state = LauncherState::new(launcher).expect("state");
        let inst = state
            .create_instance(NewInstance {
                name: "Fabric 26.4.1".into(),
                mc_version: "26.4.1".into(),
                loader: LoaderKind::Fabric,
                loader_version: None,
                group: DEFAULT_GROUP_NAME.into(),
                icon_key: String::new(),
                graphics: Default::default(),
            })
            .expect("create instance");

        // Instance page keeps Library as the first breadcrumb.
        state.navigate(Page::Instance(inst.id.clone(), InstanceTab::Content(ContentKind::Mod)));
        let pages: Vec<Page> = crumbs(&state).into_iter().map(|(_, p)| p).collect();
        assert_eq!(
            pages,
            vec![
                Page::Library,
                Page::Instance(inst.id.clone(), InstanceTab::Content(ContentKind::Mod)),
                Page::Instance(inst.id.clone(), InstanceTab::Content(ContentKind::Mod)),
            ]
        );
        let labels: Vec<String> = crumbs(&state).into_iter().map(|(l, _)| l.to_string()).collect();
        assert_eq!(labels[0], state.t("nav.library").as_ref());
        assert_eq!(labels[1], "Fabric 26.4.1");

        // Instance-scoped "Add mods" keeps Library > Instance > Mods > Add mods.
        let browse = Browse { content: ContentType::Mod, instance: Some(inst.id.clone()) };
        state.navigate(Page::Discover(browse.clone()));
        let labels: Vec<String> = crumbs(&state).into_iter().map(|(l, _)| l.to_string()).collect();
        assert_eq!(labels.len(), 4);
        assert_eq!(labels[0], state.t("nav.library").as_ref());
        assert_eq!(labels[1], "Fabric 26.4.1");
        assert_eq!(labels[3], state.t("content.add_mods").as_ref());

        // Standalone Discover stays rooted at Discover.
        state.navigate(Page::Discover(Browse { content: ContentType::Modpack, instance: None }));
        let labels: Vec<String> = crumbs(&state).into_iter().map(|(l, _)| l.to_string()).collect();
        assert_eq!(labels, vec![state.t("nav.discover").to_string()]);
    }
}
