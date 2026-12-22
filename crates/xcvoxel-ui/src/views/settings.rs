use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::*;
use gpui_kit::{Context, FontWeight, SharedString, div, px};
use xcvoxel_core::{GraphicsBackend, UiDensity};

use crate::shell::XcVoxelShell;
use crate::theme_bridge::parse_hsla;

pub fn render_settings(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> impl IntoElement {
    let p = shell.state.palette;
    let mono = cx.theme().mono_font_family.clone();

    let title = SharedString::from(shell.state.t("settings.title").to_string());
    let appearance_title = SharedString::from(shell.state.t("settings.appearance").to_string());
    let density_title = SharedString::from(shell.state.t("settings.density").to_string());
    let lang_title = SharedString::from(shell.state.t("settings.language").to_string());
    let storage_title = SharedString::from(shell.state.t("settings.storage").to_string());

    let themes: Vec<_> = shell.state.themes.list().to_vec();
    let locales: Vec<_> = shell.state.locales.list().to_vec();

    div()
        .w_full()
        .max_w(px(1440.0))
        .p(px(shell.state.page_padding_px()))
        .flex()
        .flex_col()
        .gap(px(28.0))
        .child(
            div()
                .text_size(px(24.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_primary)
                .child(title),
        )
        // Theme picker with miniature window previews
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_secondary)
                        .child(appearance_title),
                )
                .child(div().flex().flex_wrap().gap(px(16.0)).children(themes.into_iter().map(
                    |theme| {
                        let active = shell.state.config.theme_id == theme.id;
                        let theme_id = theme.id.clone();
                        let void_c = parse_hsla(&theme.colors.bg_void);
                        let base_c = parse_hsla(&theme.colors.bg_base);
                        let surface_c = parse_hsla(&theme.colors.bg_surface);
                        let aqua_c = parse_hsla(&theme.colors.accent_aqua);
                        let border_c = parse_hsla(&theme.colors.border_default);

                        div()
                            .id(SharedString::from(format!("theme-{}", theme.id)))
                            .w(px(256.0))
                            .p(px(16.0))
                            .rounded(px(p.radius_lg))
                            .bg(if active { p.bg_elevated } else { p.bg_surface })
                            .border_1()
                            .border_color(if active { p.border_strong } else { p.border_subtle })
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_theme(&theme_id, cx);
                            }))
                            .flex()
                            .flex_col()
                            .gap(px(12.0))
                            // Miniature window wireframe preview in the theme's actual colors
                            .child(
                                div()
                                    .w_full()
                                    .h(px(64.0))
                                    .rounded(px(6.0))
                                    .bg(base_c)
                                    .border_1()
                                    .border_color(border_c)
                                    .overflow_hidden()
                                    .flex()
                                    .child(
                                        div()
                                            .w(px(16.0))
                                            .h_full()
                                            .bg(void_c)
                                            .border_r_1()
                                            .border_color(border_c)
                                            .py(px(8.0))
                                            .flex()
                                            .flex_col()
                                            .items_center()
                                            .gap(px(4.0))
                                            .child(
                                                div()
                                                    .w(px(8.0))
                                                    .h(px(8.0))
                                                    .rounded(px(2.0))
                                                    .bg(aqua_c),
                                            )
                                            .child(
                                                div()
                                                    .w(px(8.0))
                                                    .h(px(8.0))
                                                    .rounded(px(2.0))
                                                    .bg(surface_c),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .p(px(8.0))
                                            .flex()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .h_full()
                                                    .rounded(px(4.0))
                                                    .bg(surface_c)
                                                    .border_1()
                                                    .border_color(border_c),
                                            )
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .h_full()
                                                    .rounded(px(4.0))
                                                    .bg(surface_c)
                                                    .border_1()
                                                    .border_color(border_c),
                                            ),
                                    ),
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
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_size(px(14.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(p.text_primary)
                                                    .child(theme.name),
                                            )
                                            .when(active, |el| {
                                                el.child(
                                                    Icon::new(IconName::Check)
                                                        .size(px(16.0))
                                                        .text_color(p.accent_aqua),
                                                )
                                            }),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .text_color(p.text_secondary)
                                            .child(theme.description),
                                    ),
                            )
                    },
                ))),
        )
        // Interface controls: Density, Language, Graphics Backend
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(24.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_secondary)
                                .child(density_title),
                        )
                        .child(
                            div()
                                .p(px(4.0))
                                .rounded(px(p.radius_md))
                                .bg(p.bg_surface)
                                .border_1()
                                .border_color(p.border_subtle)
                                .flex()
                                .gap(px(4.0))
                                .children(
                                    [UiDensity::Compact, UiDensity::Default, UiDensity::Touch]
                                        .into_iter()
                                        .map(|density| {
                                            let active = shell.state.config.density == density;
                                            div()
                                                .id(SharedString::from(format!(
                                                    "density-{}",
                                                    density.display_name()
                                                )))
                                                .h(px(28.0))
                                                .px(px(12.0))
                                                .rounded(px(4.0))
                                                .flex()
                                                .items_center()
                                                .bg(if active {
                                                    p.bg_elevated
                                                } else {
                                                    gpui_kit::transparent_black()
                                                })
                                                .text_color(if active {
                                                    p.accent_aqua
                                                } else {
                                                    p.text_secondary
                                                })
                                                .text_size(px(13.0))
                                                .font_weight(if active {
                                                    FontWeight::MEDIUM
                                                } else {
                                                    FontWeight::NORMAL
                                                })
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
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_secondary)
                                .child(lang_title),
                        )
                        .child(
                            div()
                                .p(px(4.0))
                                .rounded(px(p.radius_md))
                                .bg(p.bg_surface)
                                .border_1()
                                .border_color(p.border_subtle)
                                .flex()
                                .gap(px(4.0))
                                .children(locales.into_iter().map(|loc| {
                                    let active = shell.state.config.locale == loc.code;
                                    let code = loc.code.clone();
                                    div()
                                        .id(SharedString::from(format!("locale-{}", loc.code)))
                                        .h(px(28.0))
                                        .px(px(12.0))
                                        .rounded(px(4.0))
                                        .flex()
                                        .items_center()
                                        .bg(if active {
                                            p.bg_elevated
                                        } else {
                                            gpui_kit::transparent_black()
                                        })
                                        .text_color(if active {
                                            p.accent_aqua
                                        } else {
                                            p.text_secondary
                                        })
                                        .text_size(px(13.0))
                                        .font_weight(if active {
                                            FontWeight::MEDIUM
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.state.set_locale(&code);
                                            cx.notify();
                                        }))
                                        .child(loc.name)
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_secondary)
                                .child("Minecraft 26.x graphics backend"),
                        )
                        .child(
                            div()
                                .p(px(4.0))
                                .rounded(px(p.radius_md))
                                .bg(p.bg_surface)
                                .border_1()
                                .border_color(p.border_subtle)
                                .flex()
                                .gap(px(4.0))
                                .children(
                                    [
                                        GraphicsBackend::Auto,
                                        GraphicsBackend::Vulkan,
                                        GraphicsBackend::OpenGl,
                                    ]
                                    .into_iter()
                                    .map(|backend| {
                                        let active =
                                            shell.state.config.default_graphics_backend == backend;
                                        div()
                                            .id(SharedString::from(format!(
                                                "gfx-{}",
                                                backend.as_str()
                                            )))
                                            .h(px(28.0))
                                            .px(px(12.0))
                                            .rounded(px(4.0))
                                            .flex()
                                            .items_center()
                                            .bg(if active {
                                                p.bg_elevated
                                            } else {
                                                gpui_kit::transparent_black()
                                            })
                                            .text_color(if active {
                                                p.accent_aqua
                                            } else {
                                                p.text_secondary
                                            })
                                            .text_size(px(13.0))
                                            .font_weight(if active {
                                                FontWeight::MEDIUM
                                            } else {
                                                FontWeight::NORMAL
                                            })
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.state.set_graphics_backend(backend);
                                                cx.notify();
                                            }))
                                            .child(backend.display_name())
                                    }),
                                ),
                        ),
                ),
        )
        // Storage & Portability panel
        .child(
            div()
                .p(px(20.0))
                .rounded(px(p.radius_lg))
                .bg(p.bg_surface)
                .border_1()
                .border_color(p.border_subtle)
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .text_size(px(14.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(
                                    Icon::new(IconName::HardDrive)
                                        .size(px(16.0))
                                        .text_color(p.text_secondary),
                                )
                                .child(storage_title),
                        )
                        .child(
                            div()
                                .id("btn-toggle-hardlinks")
                                .h(px(32.0))
                                .px(px(12.0))
                                .rounded(px(p.radius_md))
                                .bg(p.bg_elevated)
                                .border_1()
                                .border_color(p.border_default)
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.toggle_hardlinks();
                                    cx.notify();
                                }))
                                .child(div().size(px(6.0)).rounded_full().bg(
                                    if shell.state.config.use_hardlinks {
                                        p.status_play
                                    } else {
                                        p.text_muted
                                    },
                                ))
                                .child(if shell.state.config.use_hardlinks {
                                    "Hardlinks enabled"
                                } else {
                                    "Hardlinks disabled"
                                }),
                        ),
                )
                .child(
                    div()
                        .font_family(mono.clone())
                        .text_size(px(12.0))
                        .text_color(p.text_secondary)
                        .child(shell.state.paths.root().display().to_string()),
                )
                .child(div().font_family(mono).text_size(px(12.0)).text_color(p.text_muted).child(
                    format!(
                        "{}  ·  Heap {} MB – {} MB",
                        if shell.state.paths.is_portable() {
                            "Portable mode"
                        } else {
                            "Standard profile"
                        },
                        shell.state.config.default_min_memory_mb,
                        shell.state.config.default_max_memory_mb
                    ),
                )),
        )
}
