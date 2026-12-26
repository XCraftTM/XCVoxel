//! Installed plugins.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Anchor, AnyElement, Context, SharedString, div};
use xcvoxel_plugin::{InstalledPlugin, PluginKind};

use crate::backend;
use crate::components::{
    Menu, MenuItem, badge, button, card, card_row, hint, local_icon, more_button, small_icon,
    switch, u,
};
use crate::dialogs::{self, confirm};
use crate::shell::XcVoxelShell;
use crate::state::LauncherState;
use crate::views::instance_actions::open_folder;

pub fn render(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> AnyElement {
    let state = &shell.state;
    let p = state.palette;
    let entity = cx.entity();
    let add = button("add-plugin")
        .icon(Icon::new(IconName::Plus))
        .label(state.t("plugins.add"))
        .on_click(move |_, window, cx| dialogs::plugin::install(&entity, window, cx));

    v_flex()
        .gap(u(20.0))
        .child(
            h_flex()
                .justify_between()
                .gap(u(24.0))
                .child(hint(state.t("plugins.hint"), p).flex_1().min_w_0())
                .child(add),
        )
        .child(if state.plugins.is_empty() {
            card(p).child(card_row(p).child(hint(state.t("plugins.empty"), p)))
        } else {
            card(p).children(state.plugins.iter().map(|plugin| plugin_row(state, plugin, cx)))
        })
        .into_any_element()
}

fn kind_label(kind: PluginKind) -> &'static str {
    match kind {
        PluginKind::Store => "plugins.kind_store",
        PluginKind::Events => "plugins.kind_events",
        PluginKind::Theme => "plugins.kind_theme",
        PluginKind::Locale => "plugins.kind_locale",
    }
}

fn plugin_row(
    state: &LauncherState,
    plugin: &InstalledPlugin,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = state.palette;
    let manifest = &plugin.manifest;
    let id = manifest.id.clone();
    let entity = cx.entity();
    let store_id = manifest.store_id();
    let problem = state.store_problems.iter().find_map(|(id, problem)| match problem {
        xcvoxel_app::stores::StoreProblem::Failed(error) if *id == store_id => Some(error.clone()),
        _ => None,
    });
    let line = if plugin.needs_review() {
        hint(state.t("plugins.needs_review"), p).text_color(p.status_warn)
    } else if let Some(problem) = problem {
        hint(problem, p).text_color(p.status_danger)
    } else {
        let mut text = vec![manifest.version.clone()];
        text.extend((!manifest.authors.is_empty()).then(|| manifest.authors.join(", ")));
        hint(text.join(" · "), p)
    };
    let icon = plugin.dir.join("icon.png");
    let icon = icon.is_file().then_some(icon);

    let review = plugin.needs_review().then(|| {
        let (shell, plugin) = (entity.clone(), plugin.clone());
        button(SharedString::from(format!("review-{id}")))
            .primary()
            .label(state.t("plugins.review"))
            .on_click(move |_, window, cx| {
                dialogs::plugin::approve(&shell, &plugin, window, cx);
            })
    });
    let more = more_button(SharedString::from(format!("plugin-more-{id}")), state);
    let menu = {
        let (shell, plugin) = (entity, plugin.clone());
        let labels = [
            state.t("plugins.settings"),
            state.t("instance.open_folder"),
            state.t("plugins.homepage"),
            state.t("action.remove"),
        ];
        Menu::new(move |mut menu, _, _| {
            let [settings, folder, homepage, remove] = labels.clone();
            if !plugin.manifest.settings.is_empty() {
                let (shell, plugin) = (shell.clone(), plugin.clone());
                menu = menu.item(
                    MenuItem::new(settings).icon(small_icon(IconName::SlidersHorizontal)).on_click(
                        move |_, window, cx| {
                            dialogs::plugin::settings(&shell, &plugin, window, cx);
                        },
                    ),
                );
            }
            let dir = plugin.dir.clone();
            menu = menu.item(
                MenuItem::new(folder)
                    .icon(small_icon(IconName::FolderOpen))
                    .on_click(move |_, _, cx| open_folder(&dir, cx)),
            );
            if let Some(url) = plugin.manifest.homepage.clone() {
                menu = menu.item(
                    MenuItem::new(homepage)
                        .icon(small_icon(IconName::ExternalLink))
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                );
            }
            let (shell, plugin) = (shell.clone(), plugin.clone());
            menu.separator().item(
                MenuItem::new(remove).icon(small_icon(IconName::Trash)).danger(p).on_click(
                    move |_, window, cx| {
                        let state = &shell.read(cx).state;
                        let name = [("name", plugin.manifest.name.as_str())];
                        let (id, for_remove) = (plugin.manifest.id.clone(), shell.clone());
                        confirm(
                            state.tf("plugins.remove_title", &name),
                            state.t("plugins.remove_body"),
                            state.t("action.remove"),
                            state.t("action.cancel"),
                            move |_, cx| {
                                let result = backend::launcher(cx).remove_plugin(&id);
                                for_remove.update(cx, |shell, cx| shell.stores_changed(result, cx));
                            },
                            window,
                            cx,
                        );
                    },
                ),
            )
        })
    };

    let row = card_row(p)
        .id(SharedString::from(format!("plugin-row-{id}")))
        .child(local_icon(icon.as_deref(), IconName::Plug, 38.0, p))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    h_flex()
                        .gap(u(8.0))
                        .child(div().truncate().child(manifest.name.clone()))
                        .children(
                            manifest
                                .kind
                                .iter()
                                .map(|kind| badge(state.t(kind_label(*kind)), p.text_secondary)),
                        ),
                )
                .child(line),
        )
        .children(review)
        .child(menu.behind(more, Anchor::TopRight))
        .child(
            switch(SharedString::from(format!("plugin-{id}")))
                .accessibility_label(manifest.name.clone())
                .checked(plugin.state.enabled)
                .on_click(cx.listener(move |shell, enabled: &bool, _, cx| {
                    let result = backend::launcher(cx).set_plugin_enabled(&id, *enabled);
                    shell.stores_changed(result, cx);
                })),
        );
    menu.on(row)
}
