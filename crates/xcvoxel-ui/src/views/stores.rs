use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::{Context, SharedString, div, px};
use xcvoxel_core::{StoreKind, StoreTrustTier};

use crate::shell::XcVoxelShell;
use crate::theme_bridge::parse_hsla;

pub fn render_stores(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> impl IntoElement {
    let p = shell.state.palette;
    let scale = shell.state.density_scale();
    let pad = px(22.0 * scale);

    let title = SharedString::from(shell.state.t("stores.title").to_string());
    let subtitle = SharedString::from(shell.state.t("stores.subtitle").to_string());
    let add_label = SharedString::from(shell.state.t("stores.add_external").to_string());

    div()
        .flex()
        .flex_col()
        .size_full()
        .p(pad)
        .gap_4()
        // Header + External store add buttons
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_4()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .text_size(px(22.0 * scale))
                                .font_weight(gpui_kit::FontWeight::BOLD)
                                .text_color(p.text_primary)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(12.5 * scale))
                                .text_color(p.text_secondary)
                                .child(subtitle),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id("btn-add-labrinth-store")
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .px(px(11.0))
                                .py(px(7.0))
                                .rounded(px(p.radius_sm))
                                .bg(p.bg_surface)
                                .border_1()
                                .border_color(p.border_default)
                                .hover(move |s| s.bg(p.bg_elevated).border_color(p.border_strong))
                                .text_color(p.text_primary)
                                .text_size(px(12.0))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state
                                        .add_example_external_store(StoreKind::ModrinthCompat);
                                    cx.notify();
                                }))
                                .child(Icon::new(IconName::Globe).size(px(13.0)))
                                .child("+ Labrinth Endpoint"),
                        )
                        .child(
                            div()
                                .id("btn-add-xcstore")
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .px(px(12.0))
                                .py(px(7.0))
                                .rounded(px(p.radius_sm))
                                .bg(p.accent_aqua)
                                .hover(move |s| s.bg(p.accent_aqua_hover))
                                .text_color(p.text_on_accent)
                                .text_size(px(12.0))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.add_example_external_store(StoreKind::XcStoreV1);
                                    cx.notify();
                                }))
                                .child(Icon::new(IconName::Plus).size(px(13.0)))
                                .child(add_label),
                        ),
                ),
        )
        // Store cards from SQLite
        .child(div().flex().flex_col().gap_2().children(shell.state.stores.iter().map(|store| {
            let accent = parse_hsla(&store.accent_color);
            let toggle_id = store.id.clone();
            let delete_id = store.id.clone();
            let is_enabled = store.enabled;
            let is_removable = store.trust_tier != StoreTrustTier::BuiltIn;

            div()
                .px(px(14.0))
                .py(px(12.0))
                .rounded(px(p.radius_md))
                .bg(p.bg_surface)
                .border_1()
                .border_color(if is_enabled { p.border_default } else { p.border_subtle })
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(
                            div()
                                .size(px(34.0))
                                .rounded(px(p.radius_sm))
                                .bg(p.bg_input)
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(accent)
                                .child(Icon::new(IconName::Plug).size(px(16.0))),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_size(px(13.5))
                                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                .text_color(p.text_primary)
                                                .child(store.name.clone()),
                                        )
                                        .child(
                                            div()
                                                .px(px(6.0))
                                                .py(px(1.5))
                                                .rounded(px(4.0))
                                                .bg(p.bg_input)
                                                .text_size(px(10.5))
                                                .text_color(accent)
                                                .child(store.kind.badge_label()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .text_color(p.text_muted)
                                                .child(format!("Priority #{}", store.priority)),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(p.text_secondary)
                                        .child(
                                            store
                                                .base_url
                                                .clone()
                                                .unwrap_or_else(|| "Local plugin provider".into()),
                                        ),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .when(is_removable, |el| {
                            el.child(
                                div()
                                    .id(SharedString::from(format!("rm-store-{}", store.id)))
                                    .p(px(6.0))
                                    .rounded(px(p.radius_sm))
                                    .text_color(p.text_muted)
                                    .hover(move |s| s.bg(p.bg_input).text_color(p.status_danger))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.state.delete_store(&delete_id);
                                        cx.notify();
                                    }))
                                    .child(Icon::new(IconName::Trash).size(px(14.0))),
                            )
                        })
                        .child(
                            div()
                                .id(SharedString::from(format!("toggle-store-{}", store.id)))
                                .px(px(12.0))
                                .py(px(5.0))
                                .rounded(px(999.0))
                                .bg(if is_enabled { p.accent_aqua_soft } else { p.bg_input })
                                .border_1()
                                .border_color(if is_enabled {
                                    p.accent_aqua
                                } else {
                                    p.border_default
                                })
                                .text_color(if is_enabled {
                                    p.accent_aqua
                                } else {
                                    p.text_muted
                                })
                                .text_size(px(11.5))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.state.toggle_store(&toggle_id, !is_enabled);
                                    cx.notify();
                                }))
                                .child(if is_enabled { "Enabled" } else { "Disabled" }),
                        ),
                )
        })))
        // Plugin Sandbox callout
        .child(
            div()
                .p(px(14.0))
                .rounded(px(p.radius_md))
                .bg(p.bg_surface)
                .border_1()
                .border_color(p.border_subtle)
                .flex()
                .items_center()
                .gap_3()
                .child(Icon::new(IconName::Shield).size(px(18.0)).text_color(p.accent_aqua))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(p.text_primary)
                                .child("Tier-3 QuickJS Plugin Sandbox (.xcvplugin)"),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(p.text_secondary)
                                .child(
                                    "Plugins declare explicit permissions (net_hosts, Keyring secrets) in plugin.toml — zero raw filesystem or process access. Activates in Phase 4.",
                                ),
                        ),
                ),
        )
}
