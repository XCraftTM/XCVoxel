use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::{Context, SharedString, div, px};
use xcvoxel_core::ContentType;

use crate::shell::XcVoxelShell;
use crate::theme_bridge::parse_hsla;

pub fn render_discover(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> impl IntoElement {
    let p = shell.state.palette;
    let scale = shell.state.density_scale();
    let pad = px(22.0 * scale);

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

    let sample_cards = [
        (
            "Sodium",
            "Modern rendering engine and client-side optimization mod.",
            "Modrinth",
            "#1BD96A",
            "Fabric / NeoForge",
        ),
        (
            "Iris Shaders",
            "Modern shaders mod compatible with OptiFine shader packs.",
            "Modrinth",
            "#1BD96A",
            "Fabric / NeoForge",
        ),
        (
            "JEI (Just Enough Items)",
            "View items, recipes, and crafting trees smoothly in-game.",
            "CurseForge",
            "#F16436",
            "NeoForge / Forge / Fabric",
        ),
        (
            "Custom External Pack",
            "Example item served from any user-added xcstore-v1 or Labrinth endpoint.",
            "xcstore-v1",
            "#00E5FF",
            "All Loaders",
        ),
    ];

    div()
        .flex()
        .flex_col()
        .size_full()
        .p(pad)
        .gap_4()
        // Header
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
                    div().text_size(px(12.5 * scale)).text_color(p.text_secondary).child(subtitle),
                ),
        )
        // Store Switcher Pills (live from SQLite!)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child({
                    let active = shell.state.active_store_id.is_none();
                    div()
                        .id("discover-store-all")
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .px(px(11.0))
                        .py(px(6.0))
                        .rounded(px(p.radius_sm))
                        .bg(if active { p.accent_aqua_soft } else { p.bg_surface })
                        .border_1()
                        .border_color(if active { p.accent_aqua } else { p.border_subtle })
                        .text_color(if active { p.accent_aqua } else { p.text_secondary })
                        .text_size(px(12.0))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.active_store_id = None;
                            cx.notify();
                        }))
                        .child(Icon::new(IconName::Sparkles).size(px(13.0)))
                        .child(unified_label)
                })
                .children(enabled_stores.iter().map(|store| {
                    let active = shell.state.active_store_id.as_deref() == Some(store.id.as_str());
                    let dot_color = parse_hsla(&store.accent_color);
                    let store_id = store.id.clone();
                    div()
                        .id(SharedString::from(format!("discover-store-{}", store.id)))
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .px(px(11.0))
                        .py(px(6.0))
                        .rounded(px(p.radius_sm))
                        .bg(if active { p.accent_aqua_soft } else { p.bg_surface })
                        .border_1()
                        .border_color(if active { p.accent_aqua } else { p.border_subtle })
                        .text_color(if active { p.text_primary } else { p.text_secondary })
                        .text_size(px(12.0))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.active_store_id = Some(store_id.clone());
                            cx.notify();
                        }))
                        .child(div().size(px(7.0)).rounded_full().bg(dot_color))
                        .child(store.name.clone())
                })),
        )
        // Content type tabs
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .border_b_1()
                .border_color(p.border_subtle)
                .pb_2()
                .children(content_types.into_iter().map(|ct| {
                    let active = shell.state.active_content_type == ct;
                    div()
                        .id(SharedString::from(format!("ct-{}", ct.display_name())))
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(p.radius_sm))
                        .bg(if active { p.bg_elevated } else { gpui_kit::transparent_black() })
                        .text_color(if active { p.accent_aqua } else { p.text_secondary })
                        .text_size(px(12.5))
                        .font_weight(if active {
                            gpui_kit::FontWeight::SEMIBOLD
                        } else {
                            gpui_kit::FontWeight::NORMAL
                        })
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.active_content_type = ct;
                            cx.notify();
                        }))
                        .child(ct.display_name())
                })),
        )
        // Preview cards
        .child(div().flex().flex_col().gap_2p5().children(sample_cards.into_iter().map(
            |(name, desc, source, badge_hex, loaders)| {
                let badge_color = parse_hsla(badge_hex);
                div()
                    .p(px(14.0))
                    .rounded(px(p.radius_md))
                    .bg(p.bg_surface)
                    .border_1()
                    .border_color(p.border_subtle)
                    .hover(move |s| s.bg(p.bg_elevated).border_color(p.border_strong))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .size(px(40.0))
                                    .rounded(px(p.radius_sm))
                                    .bg(p.bg_input)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(badge_color)
                                    .child(Icon::new(IconName::Package).size(px(19.0))),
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
                                                    .text_size(px(14.0))
                                                    .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                                    .text_color(p.text_primary)
                                                    .child(name),
                                            )
                                            .child(
                                                div()
                                                    .px(px(6.0))
                                                    .py(px(1.5))
                                                    .rounded(px(4.0))
                                                    .bg(p.bg_input)
                                                    .text_size(px(10.5))
                                                    .text_color(badge_color)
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
                            .gap_3()
                            .child(
                                div().text_size(px(11.5)).text_color(p.text_muted).child(loaders),
                            )
                            .child(
                                div()
                                    .px(px(10.0))
                                    .py(px(5.0))
                                    .rounded(px(p.radius_sm))
                                    .bg(p.bg_input)
                                    .border_1()
                                    .border_color(p.border_default)
                                    .text_size(px(11.5))
                                    .text_color(p.text_secondary)
                                    .child("Phase 3 Live API"),
                            ),
                    )
            },
        )))
}
