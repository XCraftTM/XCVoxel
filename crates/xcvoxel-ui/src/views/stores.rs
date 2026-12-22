use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::*;
use gpui_kit::{Context, FontWeight, SharedString, div, px};
use xcvoxel_core::{StoreKind, StoreTrustTier};

use crate::shell::XcVoxelShell;
use crate::theme_bridge::parse_hsla;

pub fn render_stores(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> impl IntoElement {
    let p = shell.state.palette;
    let mono = cx.theme().mono_font_family.clone();

    let title = SharedString::from(shell.state.t("stores.title").to_string());
    let subtitle = SharedString::from(shell.state.t("stores.subtitle").to_string());
    let add_label = SharedString::from(shell.state.t("stores.add_external").to_string());

    div()
        .w_full()
        .max_w(px(1440.0))
        .p(px(shell.state.page_padding_px()))
        .flex()
        .flex_col()
        .gap(px(20.0))
        // Header + External store actions
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(16.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(px(24.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(13.0))
                                .text_color(p.text_secondary)
                                .child(subtitle),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .id("btn-add-labrinth-store")
                                .h(px(36.0))
                                .px(px(12.0))
                                .rounded(px(p.radius_md))
                                .bg(p.bg_surface)
                                .border_1()
                                .border_color(p.border_default)
                                .hover(move |s| s.bg(p.bg_elevated).border_color(p.border_strong))
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .text_color(p.text_primary)
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state
                                        .add_example_external_store(StoreKind::ModrinthCompat);
                                    cx.notify();
                                }))
                                .child(
                                    Icon::new(IconName::Globe)
                                        .size(px(16.0))
                                        .text_color(p.text_secondary),
                                )
                                .child("Add Labrinth URL"),
                        )
                        .child(
                            div()
                                .id("btn-add-xcstore")
                                .h(px(36.0))
                                .px(px(16.0))
                                .rounded(px(p.radius_md))
                                .bg(p.text_primary)
                                .hover(move |s| s.bg(p.accent_aqua))
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .text_color(p.text_on_accent)
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.add_example_external_store(StoreKind::XcStoreV1);
                                    cx.notify();
                                }))
                                .child(Icon::new(IconName::Plus).size(px(16.0)))
                                .child(add_label),
                        ),
                ),
        )
        // Store table container
        .child(
            div()
                .rounded(px(p.radius_lg))
                .bg(p.bg_surface)
                .border_1()
                .border_color(p.border_subtle)
                .flex()
                .flex_col()
                .children(shell.state.stores.iter().enumerate().map(|(idx, store)| {
                    let dot = parse_hsla(&store.accent_color);
                    let toggle_id = store.id.clone();
                    let delete_id = store.id.clone();
                    let is_enabled = store.enabled;
                    let is_removable = store.trust_tier != StoreTrustTier::BuiltIn;
                    let mono_row = mono.clone();

                    div()
                        .px(px(16.0))
                        .py(px(12.0))
                        .when(idx > 0, |el| el.border_t_1().border_color(p.border_subtle))
                        .hover(move |s| s.bg(p.bg_elevated))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(16.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(12.0))
                                .child(
                                    div()
                                        .size(px(32.0))
                                        .rounded(px(p.radius_md))
                                        .bg(p.bg_elevated)
                                        .border_1()
                                        .border_color(p.border_subtle)
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(div().size(px(8.0)).rounded_full().bg(dot)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .child(
                                                    div()
                                                        .text_size(px(14.0))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(p.text_primary)
                                                        .child(store.name.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .px(px(6.0))
                                                        .py(px(2.0))
                                                        .rounded(px(4.0))
                                                        .bg(p.bg_input)
                                                        .font_family(mono_row.clone())
                                                        .text_size(px(11.0))
                                                        .text_color(p.text_secondary)
                                                        .child(store.kind.badge_label()),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .font_family(mono_row.clone())
                                                .text_size(px(12.0))
                                                .text_color(p.text_muted)
                                                .child(
                                                    store
                                                        .base_url
                                                        .clone()
                                                        .unwrap_or_else(|| "Local plugin".into()),
                                                ),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(12.0))
                                .child(
                                    div()
                                        .font_family(mono_row)
                                        .text_size(px(12.0))
                                        .text_color(p.text_muted)
                                        .child(format!("#{:02}", store.priority)),
                                )
                                .when(is_removable, |el| {
                                    el.child(
                                        div()
                                            .id(SharedString::from(format!("rm-store-{}", store.id)))
                                            .size(px(32.0))
                                            .rounded(px(p.radius_md))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_color(p.text_muted)
                                            .hover(move |s| {
                                                s.bg(p.bg_input).text_color(p.status_danger)
                                            })
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.state.delete_store(&delete_id);
                                                cx.notify();
                                            }))
                                            .child(Icon::new(IconName::Trash).size(px(16.0))),
                                    )
                                })
                                .child(
                                    div()
                                        .id(SharedString::from(format!(
                                            "toggle-store-{}",
                                            store.id
                                        )))
                                        .h(px(32.0))
                                        .px(px(12.0))
                                        .rounded(px(p.radius_md))
                                        .bg(if is_enabled { p.bg_elevated } else { p.bg_input })
                                        .border_1()
                                        .border_color(if is_enabled {
                                            p.border_strong
                                        } else {
                                            p.border_subtle
                                        })
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(if is_enabled {
                                            p.text_primary
                                        } else {
                                            p.text_muted
                                        })
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.state.toggle_store(&toggle_id, !is_enabled);
                                            cx.notify();
                                        }))
                                        .child(div().size(px(6.0)).rounded_full().bg(
                                            if is_enabled { p.status_play } else { p.text_muted },
                                        ))
                                        .child(if is_enabled { "Enabled" } else { "Disabled" }),
                                ),
                        )
                })),
        )
        // Plugin sandbox notice
        .child(
            div()
                .p(px(16.0))
                .rounded(px(p.radius_lg))
                .bg(p.bg_surface)
                .border_1()
                .border_color(p.border_subtle)
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(Icon::new(IconName::Shield).size(px(16.0)).text_color(p.text_secondary))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child("Sandboxed store plugins (.xcvplugin)"),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(p.text_secondary)
                                .child(
                                    "Third-party plugins declare allowed network hosts and Keyring secret keys in plugin.toml with no raw filesystem or process access",
                                ),
                        ),
                ),
        )
}
