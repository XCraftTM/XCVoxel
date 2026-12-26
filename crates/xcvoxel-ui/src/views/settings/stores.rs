//! Built-in and user-added content stores, in the order they are asked.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Anchor, AnyElement, App, Context, Entity, FontWeight, SharedString, Window, div};
use xcvoxel_app::StoreLinks;
use xcvoxel_app::stores::StoreProblem;
use xcvoxel_core::{StoreConfigRecord, StoreKind, StoreTrustTier};
use xcvoxel_store_builtin::{SecretNeed, secret_need, store_options};

use crate::backend;
use crate::components::{
    Menu, MenuItem, NeedsInternet as _, badge, button, card, card_row, hint, more_button,
    section_title, setting_row, small_icon, switch, u,
};
use crate::dialogs::prompt::{self, Prompt};
use crate::dialogs::{self};
use crate::shell::XcVoxelShell;
use crate::state::{LauncherState, NoticeKind};
use crate::theme_bridge::parse_hsla;

/// Page where everyone can get their own CurseForge key.
const CURSEFORGE_KEY_PAGE: &str = "https://console.curseforge.com/";
const GITHUB_TOKEN_PAGE: &str = "https://github.com/settings/personal-access-tokens";

pub fn render(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> AnyElement {
    let state = &shell.state;
    let p = state.palette;
    let entity = cx.entity();
    let add = button("add-store")
        .icon(Icon::new(IconName::Plus))
        .label(state.t("settings.stores_add"))
        .needs_internet(state)
        .on_click(move |_, window, cx| dialogs::store::open(&entity, "", window, cx));

    v_flex()
        .gap(u(20.0))
        .child(
            h_flex()
                .justify_between()
                .gap(u(24.0))
                .child(hint(state.t("settings.stores_hint"), p).flex_1().min_w_0())
                .child(add),
        )
        .child(card(p).children(state.stores.iter().map(|store| store_place(shell, store, cx))))
        .when(StoreLinks::can_be_changed(), |page| {
            let rows = StoreLinks::ALL.map(|links| links_row(state, links, cx));
            let title = section_title(state.t("stores.links"), p);
            page.child(v_flex().gap(u(12.0)).child(title).child(card(p).children(rows)))
        })
        .into_any_element()
}

/// Whether the install buttons on a store's web page lead to this launcher.
fn links_row(
    state: &LauncherState,
    links: StoreLinks,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let (title, explanation) = match links {
        StoreLinks::Modrinth => ("stores.links_modrinth", "stores.links_modrinth_hint"),
        StoreLinks::CurseForge => ("stores.links_curseforge", "stores.links_curseforge_hint"),
    };
    let switch = switch(title)
        .accessibility_label(state.t(title))
        .checked(state.store_links.contains(&links))
        .on_click(cx.listener(move |_, on: &bool, _, cx| {
            let on = *on;
            backend::run_blocking(
                cx,
                move |_| links.set_open_here(on),
                |shell: &mut XcVoxelShell, result, cx| {
                    if let Err(err) = result {
                        let title = shell.state.t("stores.links_failed");
                        shell.state.notify(NoticeKind::Error, title, Some(err.to_string()));
                    }
                    shell.read_store_links(cx);
                },
            )
            .detach();
        }));
    setting_row(state.t(title), Some(state.t(explanation)), switch, state.palette)
}

/// Whether the plugin behind a store may run.
fn plugin_runs(state: &LauncherState, store: &StoreConfigRecord) -> bool {
    store.kind != StoreKind::PluginQuickJs
        || state.plugins.iter().any(|p| p.manifest.store_id() == store.id && p.may_run())
}

/// Place of a store in the list, with which it can be moved.
fn store_place(
    shell: &XcVoxelShell,
    store: &StoreConfigRecord,
    cx: &mut Context<XcVoxelShell>,
) -> AnyElement {
    let p = shell.state.palette;
    let (id, target) = (store.id.clone(), store.id.clone());
    let draw = move |shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>| {
        let store = shell.state.stores.iter().find(|store| store.id == id);
        store.map_or_else(
            || div().into_any_element(),
            |store| store_row(&shell.state, store, cx).into_any_element(),
        )
    };
    let row = shell
        .store_order
        .handle(store.id.clone(), p, cx, draw)
        .child(store_row(&shell.state, store, cx))
        .into_any_element();
    shell.store_order.slot(store.id.clone(), row, p, cx, move |shell, id, cx| {
        move_store(shell, id, &target, cx);
    })
}

fn store_row(
    state: &LauncherState,
    store: &StoreConfigRecord,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = state.palette;
    let (id, name) = (store.id.clone(), store.name.clone());
    let accent = parse_hsla(&store.accent_color);
    let initial: String = store.name.chars().take(1).flat_map(char::to_uppercase).collect();
    let problem = state.store_problems.iter().find(|(id, _)| *id == store.id).map(|(_, p)| p);
    let needs_secret = matches!(problem, Some(StoreProblem::NeedsSecret));
    let detail: AnyElement = match problem {
        Some(StoreProblem::NeedsSecret) => {
            hint(state.t("stores.secret_needed"), p).text_color(p.status_warn).into_any_element()
        }
        Some(StoreProblem::Failed(error)) => {
            hint(error.clone(), p).text_color(p.status_danger).into_any_element()
        }
        None if !plugin_runs(state, store) => {
            hint(state.t("stores.plugin_off"), p).into_any_element()
        }
        None => match &store.base_url {
            Some(url) => hint(url.clone(), p).truncate().into_any_element(),
            None => hint(state.t(description(store.kind)), p).into_any_element(),
        },
    };
    let tag = match store.trust_tier {
        StoreTrustTier::BuiltIn => None,
        StoreTrustTier::UserAdded => Some(store.kind.badge_label().into()),
        StoreTrustTier::Plugin => Some(state.t("stores.from_plugin")),
    };
    let (for_key, for_menu) = (store.clone(), store.clone());
    let (key_shell, menu_shell) = (cx.entity(), cx.entity());
    let switch_id = id.clone();
    let menu = Menu::new(move |menu, _, cx| store_menu(menu, &menu_shell, &for_menu, cx));
    let more = more_button(SharedString::from(format!("more-{id}")), state);

    let row = card_row(p)
        .id(SharedString::from(format!("store-row-{id}")))
        .child(small_icon(IconName::GripVertical).flex_none().text_color(p.text_muted))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(u(34.0))
                .rounded(p.radius_sm)
                .bg(accent.alpha(0.18))
                .text_color(accent)
                .font_weight(FontWeight::SEMIBOLD)
                .child(initial),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    h_flex()
                        .gap(u(8.0))
                        .child(div().truncate().child(store.name.clone()))
                        .children(tag.map(|tag: SharedString| badge(tag, p.text_secondary))),
                )
                .child(detail),
        )
        .when(needs_secret, |row| {
            row.child(
                button(SharedString::from(format!("key-{id}")))
                    .primary()
                    .label(state.t("stores.enter_secret"))
                    .on_click(move |_, window, cx| enter_secret(&key_shell, &for_key, window, cx)),
            )
        })
        .child(menu.behind(more, Anchor::TopRight))
        .child(
            switch(SharedString::from(format!("store-{id}")))
                .accessibility_label(name)
                .checked(store.enabled)
                .on_click(cx.listener(move |shell, enabled: &bool, _, cx| {
                    let result = backend::launcher(cx).set_store_enabled(&switch_id, *enabled);
                    shell.stores_changed(result, cx);
                })),
        );
    menu.on(row)
}

/// Put a store in the place of another one.
fn move_store(shell: &mut XcVoxelShell, id: &str, target: &str, cx: &mut Context<XcVoxelShell>) {
    let mut ids: Vec<String> = shell.state.stores.iter().map(|store| store.id.clone()).collect();
    let place = |wanted: &str| ids.iter().position(|id| id == wanted);
    if let (Some(from), Some(to)) = (place(id), place(target)) {
        let moved = ids.remove(from);
        ids.insert(to, moved);
        let result = backend::launcher(cx).reorder_stores(&ids);
        shell.stores_changed(result, cx);
    }
}

fn store_menu(
    menu: PopupMenu,
    shell: &Entity<XcVoxelShell>,
    store: &StoreConfigRecord,
    cx: &App,
) -> PopupMenu {
    let state = &shell.read(cx).state;
    let place = state.stores.iter().position(|s| s.id == store.id);
    let neighbor = |step: isize| {
        let ix = place?.checked_add_signed(step)?;
        state.stores.get(ix).map(|other| other.id.clone())
    };
    let mover = |target: Option<String>| {
        let (shell, id) = (shell.clone(), store.id.clone());
        move |_: &gpui_kit::ClickEvent, _: &mut Window, cx: &mut App| {
            if let Some(target) = &target {
                shell.update(cx, |shell, cx| move_store(shell, &id, target, cx));
            }
        }
    };
    let (up, down) = (neighbor(-1), neighbor(1));
    let mut menu = menu
        .item(
            MenuItem::new(state.t("action.move_up"))
                .icon(small_icon(IconName::ArrowUp))
                .disabled(up.is_none())
                .on_click(mover(up)),
        )
        .item(
            MenuItem::new(state.t("action.move_down"))
                .icon(small_icon(IconName::ArrowDown))
                .disabled(down.is_none())
                .on_click(mover(down)),
        );
    if secret_need(store) != SecretNeed::None {
        let has_secret = backend::launcher(cx).has_store_secret(store);
        let (for_key, record) = (shell.clone(), store.clone());
        menu = menu.separator().item(
            MenuItem::new(state.t("stores.enter_secret"))
                .icon(small_icon(IconName::Key))
                .on_click(move |_, window, cx| enter_secret(&for_key, &record, window, cx)),
        );
        if has_secret {
            let (shell, id) = (shell.clone(), store.id.clone());
            menu = menu.item(
                MenuItem::new(state.t("stores.remove_secret"))
                    .icon(small_icon(IconName::X))
                    .on_click(move |_, _, cx| {
                        let result = backend::launcher(cx).set_store_secret(&id, None);
                        shell.update(cx, |shell, cx| shell.stores_changed(result, cx));
                    }),
            );
        }
    }
    if store.trust_tier == StoreTrustTier::UserAdded {
        let (shell, id, name) = (shell.clone(), store.id.clone(), store.name.clone());
        menu = menu.separator().item(
            MenuItem::new(state.t("action.remove"))
                .icon(small_icon(IconName::Trash))
                .danger(state.palette)
                .on_click(move |_, window, cx| {
                    dialogs::confirm_delete_store(&shell, &id, &name, window, cx);
                }),
        );
    }
    menu
}

fn enter_secret(
    shell: &Entity<XcVoxelShell>,
    store: &StoreConfigRecord,
    window: &mut Window,
    cx: &mut App,
) {
    let state = &shell.read(cx).state;
    let (explanation, page) = match store.kind {
        StoreKind::BuiltinCurseForge => {
            ("stores.curseforge_key", Some(CURSEFORGE_KEY_PAGE.to_string()))
        }
        StoreKind::BuiltinGitHub => ("stores.github_token", Some(GITHUB_TOKEN_PAGE.to_string())),
        _ => ("stores.secret_hint", store_options(store).login_url),
    };
    let prompt = Prompt {
        title: state.tf("stores.secret_title", &[("name", &store.name)]),
        explanation: Some(state.t(explanation)),
        link: page.map(|url| (state.t("stores.get_secret"), url.into())),
        secret: true,
        confirm: state.t("action.save"),
        ..Prompt::default()
    };
    let (for_save, id) = (shell.clone(), store.id.clone());
    let save = move |secret: &str, _: &mut Window, cx: &mut App| {
        let result = backend::launcher(cx).set_store_secret(&id, Some(secret));
        for_save.update(cx, |shell, cx| shell.stores_changed(result, cx));
        Ok(())
    };
    prompt::open(shell, prompt, save, window, cx);
}

fn description(kind: StoreKind) -> &'static str {
    match kind {
        StoreKind::BuiltinModrinth => "stores.about_modrinth",
        StoreKind::BuiltinCurseForge => "stores.about_curseforge",
        StoreKind::BuiltinFtb | StoreKind::BuiltinAtLauncher | StoreKind::BuiltinTechnic => {
            "stores.about_packs"
        }
        StoreKind::BuiltinHangar => "stores.about_hangar",
        StoreKind::BuiltinGitHub => "stores.about_github",
        StoreKind::XcStoreV1
        | StoreKind::ModrinthCompat
        | StoreKind::Solder
        | StoreKind::PluginQuickJs => "stores.about_custom",
    }
}
