use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::*;
use gpui_kit::{Context, FontWeight, SharedString, div, px};
use xcvoxel_core::ContentType;

use crate::shell::XcVoxelShell;
use crate::theme_bridge::parse_hsla;

pub fn render_discover(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> impl IntoElement {
    let p = shell.state.palette;
    let mono = cx.theme().mono_font_family.clone();

    let title = SharedString::from(shell.state.t("discover.title").to_string());
    let subtitle = SharedString::from(shell.state.t("discover.subtitle").to_string());
    let unified_label = SharedString::from(shell.state.t("discover.unified_search").to_string());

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
            "Self-hosted pack entry",
            "External content item served over xcstore-v1 or Labrinth API",
            "xcstore-v1",
            "#00D8F0",
            "All loaders",
            "26.4",
        ),
    ];

    div()
        .w_full()
        .max_w(px(1440.0))
        .p(px(shell.state.page_padding_px()))
        .flex()
        .flex_col()
        .gap(px(20.0))
        // Header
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
                .child(div().text_size(px(13.0)).text_color(p.text_secondary).child(subtitle)),
        )
        // Store selector bar (quiet hairline surface, store dots carry identity)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .child({
                    let active = shell.state.active_store_id.is_none();
                    div()
                        .id("discover-store-all")
                        .h(px(32.0))
                        .px(px(12.0))
                        .rounded(px(p.radius_md))
                        .bg(if active { p.bg_elevated } else { p.bg_surface })
                        .border_1()
                        .border_color(if active { p.border_strong } else { p.border_subtle })
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(px(13.0))
                        .font_weight(if active { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                        .text_color(if active { p.accent_aqua } else { p.text_secondary })
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.active_store_id = None;
                            cx.notify();
                        }))
                        .child(Icon::new(IconName::Layers).size(px(16.0)))
                        .child(unified_label)
                })
                .children(enabled_stores.iter().map(|store| {
                    let active = shell.state.active_store_id.as_deref() == Some(store.id.as_str());
                    let dot_color = parse_hsla(&store.accent_color);
                    let store_id = store.id.clone();
                    div()
                        .id(SharedString::from(format!("discover-store-{}", store.id)))
                        .h(px(32.0))
                        .px(px(12.0))
                        .rounded(px(p.radius_md))
                        .bg(if active { p.bg_elevated } else { p.bg_surface })
                        .border_1()
                        .border_color(if active { p.border_strong } else { p.border_subtle })
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .text_size(px(13.0))
                        .font_weight(if active { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                        .text_color(if active { p.text_primary } else { p.text_secondary })
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.active_store_id = Some(store_id.clone());
                            cx.notify();
                        }))
                        .child(div().size(px(6.0)).rounded_full().bg(dot_color))
                        .child(store.name.clone())
                })),
        )
        // Content type tabs
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .border_b_1()
                .border_color(p.border_subtle)
                .pb(px(8.0))
                .children(content_types.into_iter().map(|ct| {
                    let active = shell.state.active_content_type == ct;
                    div()
                        .id(SharedString::from(format!("ct-{}", ct.display_name())))
                        .h(px(32.0))
                        .px(px(12.0))
                        .rounded(px(p.radius_md))
                        .flex()
                        .items_center()
                        .bg(if active { p.bg_elevated } else { gpui_kit::transparent_black() })
                        .text_color(if active { p.text_primary } else { p.text_secondary })
                        .text_size(px(13.0))
                        .font_weight(if active { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.active_content_type = ct;
                            cx.notify();
                        }))
                        .child(ct.display_name())
                })),
        )
        // Unified result list
        .child(
            div()
                .rounded(px(p.radius_lg))
                .bg(p.bg_surface)
                .border_1()
                .border_color(p.border_subtle)
                .flex()
                .flex_col()
                .children(catalog_items.into_iter().enumerate().map(
                    |(idx, (name, desc, source, badge_hex, loaders, mc_ver))| {
                        let dot_color = parse_hsla(badge_hex);
                        let mono_row = mono.clone();
                        div()
                            .p(px(16.0))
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
                                            .size(px(36.0))
                                            .rounded(px(p.radius_md))
                                            .bg(p.bg_elevated)
                                            .border_1()
                                            .border_color(p.border_subtle)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_color(p.text_secondary)
                                            .child(Icon::new(IconName::Package).size(px(16.0))),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(4.0))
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
                                                            .child(name),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(6.0))
                                                            .font_family(mono_row.clone())
                                                            .text_size(px(12.0))
                                                            .text_color(p.text_muted)
                                                            .child(
                                                                div()
                                                                    .size(px(6.0))
                                                                    .rounded_full()
                                                                    .bg(dot_color),
                                                            )
                                                            .child(source),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(13.0))
                                                    .text_color(p.text_secondary)
                                                    .child(desc),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(16.0))
                                    .child(
                                        div()
                                            .font_family(mono_row)
                                            .text_size(px(12.0))
                                            .text_color(p.text_muted)
                                            .child(format!("{mc_ver} · {loaders}")),
                                    )
                                    .child(
                                        div()
                                            .h(px(32.0))
                                            .px(px(12.0))
                                            .rounded(px(p.radius_md))
                                            .bg(p.bg_elevated)
                                            .border_1()
                                            .border_color(p.border_default)
                                            .flex()
                                            .items_center()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(p.text_secondary)
                                            .child("Install"),
                                    ),
                            )
                    },
                )),
        )
}
