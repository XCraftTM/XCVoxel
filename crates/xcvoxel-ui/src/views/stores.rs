use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::*;
use gpui_kit::{Context, FontWeight, SharedString, div, px};
use xcvoxel_core::{StoreKind, StoreTrustTier};

use crate::shell::XcVoxelShell;
use crate::theme_bridge::parse_hsla;

/// Native master-detail Stores & Plugins desktop manager.
pub fn render_stores(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> impl IntoElement {
    let p = shell.state.palette;
    let mono = cx.theme().mono_font_family.clone();

    div()
        .flex()
        .size_full()
        .min_w_0()
        .min_h_0()
        // Left store list sidebar (268px)
        .child(
            div()
                .w(px(268.0))
                .h_full()
                .bg(p.bg_surface)
                .border_r_1()
                .border_color(p.border_subtle)
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(40.0))
                        .px(px(12.0))
                        .border_b_1()
                        .border_color(p.border_subtle)
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child("Configured stores"),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .id("btn-add-labrinth-store")
                                        .h(px(24.0))
                                        .px(px(6.0))
                                        .rounded(px(4.0))
                                        .bg(p.bg_elevated)
                                        .border_1()
                                        .border_color(p.border_subtle)
                                        .hover(move |s| s.border_color(p.border_strong))
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .text_size(px(11.0))
                                        .text_color(p.text_secondary)
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.state.add_example_external_store(
                                                StoreKind::ModrinthCompat,
                                            );
                                            cx.notify();
                                        }))
                                        .child("+ Labrinth"),
                                )
                                .child(
                                    div()
                                        .id("btn-add-xcstore")
                                        .h(px(24.0))
                                        .px(px(6.0))
                                        .rounded(px(4.0))
                                        .bg(p.accent_aqua)
                                        .hover(move |s| s.bg(p.accent_aqua_hover))
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(p.text_on_accent)
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.state
                                                .add_example_external_store(StoreKind::XcStoreV1);
                                            cx.notify();
                                        }))
                                        .child("+ xcstore"),
                                ),
                        ),
                )
                .child(
                    div()
                        .id("stores-list-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p(px(6.0))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .children(shell.state.stores.iter().map(|store| {
                            let selected =
                                shell.state.selected_store_id.as_deref() == Some(store.id.as_str());
                            let dot = parse_hsla(&store.accent_color);
                            let store_id = store.id.clone();
                            let enabled = store.enabled;

                            div()
                                .id(SharedString::from(format!("store-item-{}", store.id)))
                                .h(px(40.0))
                                .px(px(8.0))
                                .rounded(px(6.0))
                                .bg(if selected {
                                    p.bg_elevated
                                } else {
                                    gpui_kit::transparent_black()
                                })
                                .hover(move |s| s.bg(p.bg_elevated))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.state.selected_store_id = Some(store_id.clone());
                                    cx.notify();
                                }))
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .child(div().size(px(8.0)).rounded_full().bg(dot))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .child(
                                                    div()
                                                        .text_size(px(12.5))
                                                        .font_weight(if selected {
                                                            FontWeight::MEDIUM
                                                        } else {
                                                            FontWeight::NORMAL
                                                        })
                                                        .text_color(if selected {
                                                            p.text_primary
                                                        } else {
                                                            p.text_secondary
                                                        })
                                                        .child(store.name.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(10.5))
                                                        .text_color(p.text_muted)
                                                        .child(store.kind.badge_label()),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .size(px(6.0))
                                        .rounded_full()
                                        .bg(if enabled { p.status_play } else { p.border_strong }),
                                )
                        })),
                ),
        )
        // Right detail / configuration pane
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(match shell.state.selected_store().cloned() {
                    Some(store) => {
                        let toggle_id = store.id.clone();
                        let delete_id = store.id.clone();
                        let is_enabled = store.enabled;
                        let is_removable = store.trust_tier != StoreTrustTier::BuiltIn;
                        let dot = parse_hsla(&store.accent_color);

                        div()
                            .flex()
                            .flex_col()
                            .size_full()
                            .child(
                                div()
                                    .h(px(40.0))
                                    .px(px(16.0))
                                    .bg(p.bg_surface)
                                    .border_b_1()
                                    .border_color(p.border_subtle)
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(div().size(px(8.0)).rounded_full().bg(dot))
                                            .child(
                                                div()
                                                    .text_size(px(13.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(p.text_primary)
                                                    .child(store.name.clone()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .when(is_removable, |el| {
                                                el.child(
                                                    div()
                                                        .id("store-detail-remove")
                                                        .h(px(28.0))
                                                        .px(px(10.0))
                                                        .rounded(px(6.0))
                                                        .bg(p.bg_elevated)
                                                        .border_1()
                                                        .border_color(p.border_subtle)
                                                        .hover(move |s| {
                                                            s.text_color(p.status_danger)
                                                        })
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(6.0))
                                                        .text_size(px(12.0))
                                                        .text_color(p.text_secondary)
                                                        .cursor_pointer()
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.state.delete_store(&delete_id);
                                                                cx.notify();
                                                            },
                                                        ))
                                                        .child(
                                                            Icon::new(IconName::Trash)
                                                                .size(px(13.0)),
                                                        )
                                                        .child("Remove"),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .id("store-detail-toggle")
                                                    .h(px(28.0))
                                                    .px(px(12.0))
                                                    .rounded(px(6.0))
                                                    .bg(if is_enabled {
                                                        p.bg_elevated
                                                    } else {
                                                        p.accent_aqua
                                                    })
                                                    .border_1()
                                                    .border_color(if is_enabled {
                                                        p.border_default
                                                    } else {
                                                        p.accent_aqua
                                                    })
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(if is_enabled {
                                                        p.text_primary
                                                    } else {
                                                        p.text_on_accent
                                                    })
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.state
                                                            .toggle_store(&toggle_id, !is_enabled);
                                                        cx.notify();
                                                    }))
                                                    .child(if is_enabled {
                                                        "Disable"
                                                    } else {
                                                        "Enable"
                                                    }),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .p(px(16.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(16.0))
                                    .child(
                                        div()
                                            .rounded(px(6.0))
                                            .bg(p.bg_surface)
                                            .border_1()
                                            .border_color(p.border_subtle)
                                            .flex()
                                            .flex_col()
                                            .child(spec_row("Store ID", store.id, mono.clone(), false, p))
                                            .child(spec_row(
                                                "Protocol",
                                                store.kind.badge_label().to_string(),
                                                mono.clone(),
                                                true,
                                                p,
                                            ))
                                            .child(spec_row(
                                                "Endpoint",
                                                store
                                                    .base_url
                                                    .unwrap_or_else(|| "Local plugin".into()),
                                                mono.clone(),
                                                true,
                                                p,
                                            ))
                                            .child(spec_row(
                                                "Priority",
                                                format!("#{:02}", store.priority),
                                                mono.clone(),
                                                true,
                                                p,
                                            ))
                                            .child(spec_row(
                                                "Trust tier",
                                                store.trust_tier.as_str().to_string(),
                                                mono,
                                                true,
                                                p,
                                            )),
                                    )
                                    .child(
                                        div()
                                            .p(px(12.0))
                                            .rounded(px(6.0))
                                            .bg(p.bg_surface)
                                            .border_1()
                                            .border_color(p.border_subtle)
                                            .flex()
                                            .items_center()
                                            .gap(px(10.0))
                                            .child(
                                                Icon::new(IconName::Shield)
                                                    .size(px(15.0))
                                                    .text_color(p.text_secondary),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .text_color(p.text_secondary)
                                                    .child(
                                                        "External store tokens and API keys are stored exclusively in your OS Keyring. Sandboxed QuickJS .xcvplugin adapters declare allowed network hosts in plugin.toml",
                                                    ),
                                            ),
                                    ),
                            )
                            .into_any_element()
                    }
                    None => div().p(px(16.0)).text_color(p.text_muted).child("Select a store").into_any_element(),
                }),
        )
}

fn spec_row(
    label: &'static str,
    value: String,
    mono: SharedString,
    border_top: bool,
    p: crate::theme_bridge::XcPalette,
) -> impl IntoElement {
    div()
        .h(px(36.0))
        .px(px(12.0))
        .when(border_top, |el| el.border_t_1().border_color(p.border_subtle))
        .flex()
        .items_center()
        .justify_between()
        .child(div().text_size(px(12.0)).text_color(p.text_muted).child(label))
        .child(div().font_family(mono).text_size(px(12.0)).text_color(p.text_primary).child(value))
}
