use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::{Context, SharedString, div, px};
use xcvoxel_core::{GraphicsBackend, UiDensity};

use crate::shell::XcVoxelShell;
use crate::theme_bridge::parse_hsla;

pub fn render_settings(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> impl IntoElement {
    let p = shell.state.palette;
    let scale = shell.state.density_scale();
    let pad = px(22.0 * scale);

    let title = SharedString::from(shell.state.t("settings.title").to_string());
    let appearance_title = SharedString::from(shell.state.t("settings.appearance").to_string());
    let density_title = SharedString::from(shell.state.t("settings.density").to_string());
    let lang_title = SharedString::from(shell.state.t("settings.language").to_string());
    let storage_title = SharedString::from(shell.state.t("settings.storage").to_string());

    let themes: Vec<_> = shell.state.themes.list().to_vec();
    let locales: Vec<_> = shell.state.locales.list().to_vec();

    div()
        .flex()
        .flex_col()
        .size_full()
        .p(pad)
        .gap_5()
        .child(
            div()
                .text_size(px(22.0 * scale))
                .font_weight(gpui_kit::FontWeight::BOLD)
                .text_color(p.text_primary)
                .child(title),
        )
        // Theme picker
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2p5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(13.5))
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .child(
                            Icon::new(IconName::Palette).size(px(15.0)).text_color(p.accent_aqua),
                        )
                        .child(appearance_title),
                )
                .child(div().flex().flex_wrap().gap_3().children(themes.into_iter().map(
                    |theme| {
                        let active = shell.state.config.theme_id == theme.id;
                        let theme_id = theme.id.clone();
                        let bg_swatch = parse_hsla(&theme.colors.bg_base);
                        let surface_swatch = parse_hsla(&theme.colors.bg_surface);
                        let aqua_swatch = parse_hsla(&theme.colors.accent_aqua);
                        let play_swatch = parse_hsla(&theme.colors.status_play);

                        div()
                            .id(SharedString::from(format!("theme-{}", theme.id)))
                            .w(px(230.0))
                            .p(px(13.0))
                            .rounded(px(p.radius_md))
                            .bg(if active { p.bg_elevated } else { p.bg_surface })
                            .border_1()
                            .border_color(if active { p.accent_aqua } else { p.border_subtle })
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_theme(&theme_id, cx);
                            }))
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                            .text_color(p.text_primary)
                                            .child(theme.name),
                                    )
                                    .when(active, |el| {
                                        el.child(
                                            Icon::new(IconName::Check)
                                                .size(px(14.0))
                                                .text_color(p.accent_aqua),
                                        )
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(p.text_secondary)
                                    .child(theme.description),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .pt_1()
                                    .child(swatch(bg_swatch, p.border_strong))
                                    .child(swatch(surface_swatch, p.border_strong))
                                    .child(swatch(aqua_swatch, p.border_strong))
                                    .child(swatch(play_swatch, p.border_strong)),
                            )
                    },
                ))),
        )
        // UI Density + Language row
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_5()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(p.text_primary)
                                .child(density_title),
                        )
                        .child(
                            div().flex().gap_2().children(
                                [UiDensity::Compact, UiDensity::Default, UiDensity::Touch]
                                    .into_iter()
                                    .map(|density| {
                                        let active = shell.state.config.density == density;
                                        div()
                                            .id(SharedString::from(format!(
                                                "density-{}",
                                                density.display_name()
                                            )))
                                            .px(px(12.0))
                                            .py(px(6.0))
                                            .rounded(px(p.radius_sm))
                                            .bg(if active {
                                                p.accent_aqua_soft
                                            } else {
                                                p.bg_surface
                                            })
                                            .border_1()
                                            .border_color(if active {
                                                p.accent_aqua
                                            } else {
                                                p.border_subtle
                                            })
                                            .text_color(if active {
                                                p.accent_aqua
                                            } else {
                                                p.text_secondary
                                            })
                                            .text_size(px(12.0))
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.state.set_density(density);
                                                cx.notify();
                                            }))
                                            .child(density.display_name())
                                    }),
                            ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(p.text_primary)
                                .child(lang_title),
                        )
                        .child(div().flex().gap_2().children(locales.into_iter().map(|loc| {
                            let active = shell.state.config.locale == loc.code;
                            let code = loc.code.clone();
                            div()
                                .id(SharedString::from(format!("locale-{}", loc.code)))
                                .px(px(12.0))
                                .py(px(6.0))
                                .rounded(px(p.radius_sm))
                                .bg(if active { p.accent_aqua_soft } else { p.bg_surface })
                                .border_1()
                                .border_color(if active { p.accent_aqua } else { p.border_subtle })
                                .text_color(if active { p.accent_aqua } else { p.text_secondary })
                                .text_size(px(12.0))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.state.set_locale(&code);
                                    cx.notify();
                                }))
                                .child(loc.name)
                        }))),
                ),
        )
        // Minecraft 26.x Graphics Backend Default
        .child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .child("Minecraft 26.x+ Default Graphics Backend"),
                )
                .child(
                    div().flex().gap_2().children(
                        [GraphicsBackend::Auto, GraphicsBackend::Vulkan, GraphicsBackend::OpenGl]
                            .into_iter()
                            .map(|backend| {
                                let active = shell.state.config.default_graphics_backend == backend;
                                div()
                                    .id(SharedString::from(format!("gfx-{}", backend.as_str())))
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .rounded(px(p.radius_sm))
                                    .bg(if active { p.accent_aqua_soft } else { p.bg_surface })
                                    .border_1()
                                    .border_color(if active {
                                        p.accent_aqua
                                    } else {
                                        p.border_subtle
                                    })
                                    .text_color(if active {
                                        p.accent_aqua
                                    } else {
                                        p.text_secondary
                                    })
                                    .text_size(px(12.0))
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.state.set_graphics_backend(backend);
                                        cx.notify();
                                    }))
                                    .child(backend.display_name())
                            }),
                    ),
                ),
        )
        // Storage & Portability panel
        .child(
            div()
                .p(px(14.0))
                .rounded(px(p.radius_md))
                .bg(p.bg_surface)
                .border_1()
                .border_color(p.border_subtle)
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_size(px(13.0))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(p.text_primary)
                                .child(
                                    Icon::new(IconName::HardDrive)
                                        .size(px(15.0))
                                        .text_color(p.accent_aqua),
                                )
                                .child(storage_title),
                        )
                        .child(
                            div()
                                .id("btn-toggle-hardlinks")
                                .px(px(10.0))
                                .py(px(4.0))
                                .rounded(px(999.0))
                                .bg(if shell.state.config.use_hardlinks {
                                    p.accent_aqua_soft
                                } else {
                                    p.bg_input
                                })
                                .border_1()
                                .border_color(if shell.state.config.use_hardlinks {
                                    p.accent_aqua
                                } else {
                                    p.border_default
                                })
                                .text_color(if shell.state.config.use_hardlinks {
                                    p.accent_aqua
                                } else {
                                    p.text_muted
                                })
                                .text_size(px(11.0))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.toggle_hardlinks();
                                    cx.notify();
                                }))
                                .child(if shell.state.config.use_hardlinks {
                                    "CAS Hardlinks: ON"
                                } else {
                                    "CAS Hardlinks: OFF"
                                }),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(p.text_secondary)
                        .child(format!("Data Root: {}", shell.state.paths.root().display())),
                )
                .child(div().text_size(px(11.5)).text_color(p.text_muted).child(format!(
                    "Mode: {} • Default Heap: {} MB – {} MB",
                    if shell.state.paths.is_portable() {
                        "Portable (portable.txt)"
                    } else {
                        "Standard OS Profile"
                    },
                    shell.state.config.default_min_memory_mb,
                    shell.state.config.default_max_memory_mb
                ))),
        )
}

fn swatch(color: gpui_kit::Hsla, border: gpui_kit::Hsla) -> impl IntoElement {
    div().size(px(16.0)).rounded(px(4.0)).bg(color).border_1().border_color(border)
}
