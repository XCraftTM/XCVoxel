use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::*;
use gpui_kit::{Context, FontWeight, SharedString, div, px};
use xcvoxel_core::ContentType;

use crate::shell::XcVoxelShell;
use crate::theme_bridge::parse_hsla;

/// Native Modrinth-style split Discover view: left faceted filter sidebar + right dense catalog.
pub fn render_discover(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> impl IntoElement {
    let p = shell.state.palette;
    let mono = cx.theme().mono_font_family.clone();

    let enabled_stores: Vec<_> = shell.state.stores.iter().filter(|s| s.enabled).cloned().collect();

    let content_types = [
        ContentType::Modpack,
        ContentType::Mod,
        ContentType::ResourcePack,
        ContentType::Shader,
        ContentType::DataPack,
        ContentType::World,
    ];

    let catalog_items = [
        (
            "Sodium",
            "Modern rendering engine and client-side optimization mod",
            "Modrinth",
            "#1BD96A",
            "Fabric · NeoForge",
            "26.4",
        ),
        (
            "Iris Shaders",
            "Shader pipeline compatible with modern rendering engines",
            "Modrinth",
            "#1BD96A",
            "Fabric · NeoForge",
            "26.4",
        ),
        (
            "JEI",
            "Inspect items, recipes, and crafting trees directly in game",
            "CurseForge",
            "#F16436",
            "NeoForge · Forge · Fabric",
            "1.21.11",
        ),
        (
            "Lithium",
            "General-purpose server and singleplayer tick optimization",
            "Modrinth",
            "#1BD96A",
            "Fabric · NeoForge",
            "26.4",
        ),
        (
            "Self-hosted pack entry",
            "External content item served via xcstore-v1 or Labrinth endpoint",
            "xcstore-v1",
            "#00D8F0",
            "All loaders",
            "26.4",
        ),
    ];

    div()
        .flex()
        .size_full()
        .min_w_0()
        .min_h_0()
        // Left docked faceted filter sidebar (220px)
        .child(
            div()
                .w(px(220.0))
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
                        .gap(px(8.0))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_primary)
                        .child(
                            Icon::new(IconName::SlidersHorizontal)
                                .size(px(14.0))
                                .text_color(p.text_secondary),
                        )
                        .child("Filters"),
                )
                .child(
                    div()
                        .p(px(10.0))
                        .flex()
                        .flex_col()
                        .gap(px(16.0))
                        // Store facets
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .px(px(8.0))
                                        .pb(px(4.0))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(p.text_muted)
                                        .child("Stores"),
                                )
                                .child({
                                    let active = shell.state.active_store_id.is_none();
                                    div()
                                        .id("disc-store-all")
                                        .h(px(28.0))
                                        .px(px(8.0))
                                        .rounded(px(5.0))
                                        .bg(if active {
                                            p.bg_elevated
                                        } else {
                                            gpui_kit::transparent_black()
                                        })
                                        .hover(move |s| s.bg(p.bg_elevated))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .text_size(px(12.0))
                                        .font_weight(if active {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(if active {
                                            p.accent_aqua
                                        } else {
                                            p.text_secondary
                                        })
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.state.active_store_id = None;
                                            cx.notify();
                                        }))
                                        .child(Icon::new(IconName::Layers).size(px(13.0)))
                                        .child("All enabled stores")
                                })
                                .children(enabled_stores.iter().map(|store| {
                                    let active = shell.state.active_store_id.as_deref()
                                        == Some(store.id.as_str());
                                    let dot = parse_hsla(&store.accent_color);
                                    let store_id = store.id.clone();
                                    div()
                                        .id(SharedString::from(format!("disc-store-{}", store.id)))
                                        .h(px(28.0))
                                        .px(px(8.0))
                                        .rounded(px(5.0))
                                        .bg(if active {
                                            p.bg_elevated
                                        } else {
                                            gpui_kit::transparent_black()
                                        })
                                        .hover(move |s| s.bg(p.bg_elevated))
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .text_size(px(12.0))
                                        .text_color(if active {
                                            p.text_primary
                                        } else {
                                            p.text_secondary
                                        })
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.state.active_store_id = Some(store_id.clone());
                                            cx.notify();
                                        }))
                                        .child(div().size(px(7.0)).rounded_full().bg(dot))
                                        .child(store.name.clone())
                                })),
                        )
                        // Content type facets
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .px(px(8.0))
                                        .pb(px(4.0))
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(p.text_muted)
                                        .child("Content type"),
                                )
                                .children(content_types.into_iter().map(|ct| {
                                    let active = shell.state.active_content_type == ct;
                                    div()
                                        .id(SharedString::from(format!(
                                            "disc-ct-{}",
                                            ct.display_name()
                                        )))
                                        .h(px(28.0))
                                        .px(px(8.0))
                                        .rounded(px(5.0))
                                        .bg(if active {
                                            p.bg_elevated
                                        } else {
                                            gpui_kit::transparent_black()
                                        })
                                        .hover(move |s| s.bg(p.bg_elevated))
                                        .flex()
                                        .items_center()
                                        .text_size(px(12.0))
                                        .font_weight(if active {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(if active {
                                            p.accent_aqua
                                        } else {
                                            p.text_secondary
                                        })
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.state.active_content_type = ct;
                                            cx.notify();
                                        }))
                                        .child(ct.display_name())
                                })),
                        ),
                ),
        )
        // Main catalog pane
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                // Docked 40px search/sort toolbar
                .child(
                    div()
                        .h(px(40.0))
                        .px(px(12.0))
                        .bg(p.bg_surface)
                        .border_b_1()
                        .border_color(p.border_subtle)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .w(px(320.0))
                                .h(px(28.0))
                                .px(px(8.0))
                                .rounded(px(6.0))
                                .bg(p.bg_base)
                                .border_1()
                                .border_color(p.border_subtle)
                                .text_size(px(12.0))
                                .text_color(p.text_muted)
                                .child(Icon::new(IconName::Search).size(px(14.0)))
                                .child(format!(
                                    "Filter {}...",
                                    shell.state.active_content_type.display_name().to_lowercase()
                                )),
                        )
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_size(px(11.0))
                                .text_color(p.text_muted)
                                .child(format!("{} sources active", enabled_stores.len())),
                        ),
                )
                // Scrollable catalog rows
                .child(
                    div()
                        .id("discover-results-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p(px(12.0))
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .children(catalog_items.into_iter().map(
                            |(name, desc, source, badge_hex, loaders, mc_ver)| {
                                let dot = parse_hsla(badge_hex);
                                let mono_row = mono.clone();
                                div()
                                    .px(px(12.0))
                                    .py(px(10.0))
                                    .rounded(px(6.0))
                                    .bg(p.bg_surface)
                                    .border_1()
                                    .border_color(p.border_subtle)
                                    .hover(move |s| {
                                        s.bg(p.bg_elevated).border_color(p.border_default)
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(12.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(10.0))
                                            .child(
                                                div()
                                                    .size(px(38.0))
                                                    .rounded(px(6.0))
                                                    .bg(p.bg_input)
                                                    .border_1()
                                                    .border_color(p.border_subtle)
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .text_color(p.text_secondary)
                                                    .child(
                                                        Icon::new(IconName::Package).size(px(16.0)),
                                                    ),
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
                                                                    .text_size(px(13.0))
                                                                    .font_weight(FontWeight::MEDIUM)
                                                                    .text_color(p.text_primary)
                                                                    .child(name),
                                                            )
                                                            .child(
                                                                div()
                                                                    .flex()
                                                                    .items_center()
                                                                    .gap(px(5.0))
                                                                    .font_family(mono_row.clone())
                                                                    .text_size(px(11.0))
                                                                    .text_color(p.text_muted)
                                                                    .child(
                                                                        div()
                                                                            .size(px(6.0))
                                                                            .rounded_full()
                                                                            .bg(dot),
                                                                    )
                                                                    .child(source),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(12.0))
                                                            .text_color(p.text_secondary)
                                                            .child(desc),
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
                                                    .text_size(px(11.0))
                                                    .text_color(p.text_muted)
                                                    .child(format!("{mc_ver} · {loaders}")),
                                            )
                                            .child(
                                                div()
                                                    .h(px(28.0))
                                                    .px(px(10.0))
                                                    .rounded(px(6.0))
                                                    .bg(p.bg_elevated)
                                                    .border_1()
                                                    .border_color(p.border_default)
                                                    .hover(move |s| {
                                                        s.bg(p.accent_aqua)
                                                            .text_color(p.text_on_accent)
                                                    })
                                                    .flex()
                                                    .items_center()
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(p.text_primary)
                                                    .cursor_pointer()
                                                    .child("Install"),
                                            ),
                                    )
                            },
                        )),
                ),
        )
}
