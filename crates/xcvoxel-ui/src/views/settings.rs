use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::*;
use gpui_kit::{Context, FontWeight, SharedString, div, px};
use xcvoxel_core::{GraphicsBackend, UiDensity};

use crate::shell::XcVoxelShell;
use crate::state::SettingsSection;
use crate::theme_bridge::parse_hsla;

/// Native desktop preferences window: left category tree + right detail pane.
pub fn render_settings(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> impl IntoElement {
    let p = shell.state.palette;
    let mono = cx.theme().mono_font_family.clone();

    let sections = [
        (SettingsSection::Appearance, IconName::Palette, "Appearance"),
        (SettingsSection::Minecraft, IconName::Monitor, "Minecraft & Java"),
        (SettingsSection::Storage, IconName::HardDrive, "Storage"),
        (SettingsSection::Accounts, IconName::KeyRound, "Accounts"),
    ];

    let active_title = match shell.state.settings_section {
        SettingsSection::Appearance => "Appearance",
        SettingsSection::Minecraft => "Minecraft & Java",
        SettingsSection::Storage => "Storage",
        SettingsSection::Accounts => "Accounts",
    };

    div()
        .flex()
        .size_full()
        .min_w_0()
        .min_h_0()
        // Left docked category sidebar (204px)
        .child(
            div()
                .w(px(204.0))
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
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_primary)
                        .child(shell.state.t("settings.title").to_string()),
                )
                .child(div().p(px(8.0)).flex().flex_col().gap(px(2.0)).children(
                    sections.into_iter().map(|(sec, icon, label)| {
                        let active = shell.state.settings_section == sec;
                        div()
                            .id(SharedString::from(format!("set-sec-{label}")))
                            .h(px(32.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .bg(if active { p.bg_elevated } else { gpui_kit::transparent_black() })
                            .hover(move |s| s.bg(p.bg_elevated))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .text_size(px(12.5))
                            .font_weight(if active {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if active { p.accent_aqua } else { p.text_secondary })
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state.settings_section = sec;
                                cx.notify();
                            }))
                            .child(Icon::new(icon).size(px(15.0)))
                            .child(label)
                    }),
                )),
        )
        // Right settings detail pane
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .child(
                    div()
                        .h(px(40.0))
                        .px(px(16.0))
                        .bg(p.bg_surface)
                        .border_b_1()
                        .border_color(p.border_subtle)
                        .flex()
                        .items_center()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_primary)
                        .child(active_title),
                )
                .child(
                    div()
                        .id("settings-content-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p(px(16.0))
                        .child(match shell.state.settings_section {
                            SettingsSection::Appearance => {
                                render_appearance_section(shell, cx).into_any_element()
                            }
                            SettingsSection::Minecraft => {
                                render_minecraft_section(shell, mono, cx).into_any_element()
                            }
                            SettingsSection::Storage => {
                                render_storage_section(shell, mono, cx).into_any_element()
                            }
                            SettingsSection::Accounts => {
                                render_accounts_section(shell, mono).into_any_element()
                            }
                        }),
                ),
        )
}

fn render_appearance_section(
    shell: &XcVoxelShell,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement {
    let p = shell.state.palette;
    let themes: Vec<_> = shell.state.themes.list().to_vec();
    let locales: Vec<_> = shell.state.locales.list().to_vec();

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        // Theme cards
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_secondary)
                        .child("Color theme"),
                )
                .child(div().flex().flex_wrap().gap(px(10.0)).children(themes.into_iter().map(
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
                            .w(px(220.0))
                            .p(px(10.0))
                            .rounded(px(8.0))
                            .bg(if active { p.bg_elevated } else { p.bg_surface })
                            .border_1()
                            .border_color(if active { p.accent_aqua } else { p.border_subtle })
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.select_theme(&theme_id, cx);
                            }))
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .w_full()
                                    .h(px(52.0))
                                    .rounded(px(4.0))
                                    .bg(base_c)
                                    .border_1()
                                    .border_color(border_c)
                                    .overflow_hidden()
                                    .flex()
                                    .child(
                                        div()
                                            .w(px(14.0))
                                            .h_full()
                                            .bg(void_c)
                                            .border_r_1()
                                            .border_color(border_c)
                                            .py(px(6.0))
                                            .flex()
                                            .flex_col()
                                            .items_center()
                                            .gap(px(4.0))
                                            .child(div().size(px(6.0)).rounded(px(2.0)).bg(aqua_c))
                                            .child(
                                                div().size(px(6.0)).rounded(px(2.0)).bg(surface_c),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .p(px(6.0))
                                            .flex()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .h_full()
                                                    .rounded(px(3.0))
                                                    .bg(surface_c),
                                            )
                                            .child(
                                                div()
                                                    .w(px(48.0))
                                                    .h_full()
                                                    .rounded(px(3.0))
                                                    .bg(surface_c)
                                                    .border_l_1()
                                                    .border_color(border_c),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::MEDIUM)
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
                    },
                ))),
        )
        // Preferences rows box
        .child(
            div()
                .rounded(px(6.0))
                .bg(p.bg_surface)
                .border_1()
                .border_color(p.border_subtle)
                .flex()
                .flex_col()
                .child(pref_row(
                    "Interface density",
                    "Row height and touch hit targets",
                    false,
                    p,
                    div().flex().gap(px(4.0)).children(
                        [UiDensity::Compact, UiDensity::Default, UiDensity::Touch].into_iter().map(
                            |density| {
                                let active = shell.state.config.density == density;
                                div()
                                    .id(SharedString::from(format!(
                                        "density-{}",
                                        density.display_name()
                                    )))
                                    .h(px(26.0))
                                    .px(px(10.0))
                                    .rounded(px(5.0))
                                    .flex()
                                    .items_center()
                                    .bg(if active { p.bg_elevated } else { p.bg_base })
                                    .border_1()
                                    .border_color(if active {
                                        p.accent_aqua
                                    } else {
                                        p.border_subtle
                                    })
                                    .text_size(px(12.0))
                                    .text_color(if active {
                                        p.accent_aqua
                                    } else {
                                        p.text_secondary
                                    })
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.state.set_density(density);
                                        cx.notify();
                                    }))
                                    .child(density.display_name())
                            },
                        ),
                    ),
                ))
                .child(pref_row(
                    "Language",
                    "Interface text localization",
                    true,
                    p,
                    div().flex().gap(px(4.0)).children(locales.into_iter().map(|loc| {
                        let active = shell.state.config.locale == loc.code;
                        let code = loc.code.clone();
                        div()
                            .id(SharedString::from(format!("locale-{}", loc.code)))
                            .h(px(26.0))
                            .px(px(10.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .bg(if active { p.bg_elevated } else { p.bg_base })
                            .border_1()
                            .border_color(if active { p.accent_aqua } else { p.border_subtle })
                            .text_size(px(12.0))
                            .text_color(if active { p.accent_aqua } else { p.text_secondary })
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state.set_locale(&code);
                                cx.notify();
                            }))
                            .child(loc.name)
                    })),
                )),
        )
}

fn render_minecraft_section(
    shell: &XcVoxelShell,
    mono: SharedString,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement {
    let p = shell.state.palette;
    div()
        .rounded(px(6.0))
        .bg(p.bg_surface)
        .border_1()
        .border_color(p.border_subtle)
        .flex()
        .flex_col()
        .child(pref_row(
            "Minecraft 26.x graphics backend",
            "Override default Vulkan or force legacy OpenGL fallback per instance",
            false,
            p,
            div().flex().gap(px(4.0)).children(
                [GraphicsBackend::Auto, GraphicsBackend::Vulkan, GraphicsBackend::OpenGl]
                    .into_iter()
                    .map(|backend| {
                        let active = shell.state.config.default_graphics_backend == backend;
                        div()
                            .id(SharedString::from(format!("gfx-{}", backend.as_str())))
                            .h(px(26.0))
                            .px(px(10.0))
                            .rounded(px(5.0))
                            .flex()
                            .items_center()
                            .bg(if active { p.bg_elevated } else { p.bg_base })
                            .border_1()
                            .border_color(if active { p.accent_aqua } else { p.border_subtle })
                            .text_size(px(12.0))
                            .text_color(if active { p.accent_aqua } else { p.text_secondary })
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state.set_graphics_backend(backend);
                                cx.notify();
                            }))
                            .child(backend.display_name())
                    }),
            ),
        ))
        .child(pref_row(
            "Default memory allocation",
            "Applied to new Minecraft 26.x instances",
            true,
            p,
            div().font_family(mono).text_size(px(12.0)).text_color(p.text_primary).child(format!(
                "{} MB – {} MB",
                shell.state.config.default_min_memory_mb, shell.state.config.default_max_memory_mb
            )),
        ))
}

fn render_storage_section(
    shell: &XcVoxelShell,
    mono: SharedString,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement {
    let p = shell.state.palette;
    div()
        .rounded(px(6.0))
        .bg(p.bg_surface)
        .border_1()
        .border_color(p.border_subtle)
        .flex()
        .flex_col()
        .child(pref_row(
            "Data root directory",
            "Active launcher configuration, database, and instance root",
            false,
            p,
            div()
                .font_family(mono.clone())
                .text_size(px(12.0))
                .text_color(p.text_primary)
                .child(shell.state.paths.root().display().to_string()),
        ))
        .child(pref_row(
            "CAS hardlink deduplication",
            "Hardlink identical JARs and packs across instances instead of copying",
            true,
            p,
            div()
                .id("btn-toggle-hardlinks")
                .h(px(26.0))
                .px(px(10.0))
                .rounded(px(5.0))
                .bg(p.bg_elevated)
                .border_1()
                .border_color(p.border_default)
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.0))
                .text_color(p.text_primary)
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.toggle_hardlinks();
                    cx.notify();
                }))
                .child(div().size(px(6.0)).rounded_full().bg(if shell.state.config.use_hardlinks {
                    p.status_play
                } else {
                    p.text_muted
                }))
                .child(if shell.state.config.use_hardlinks { "Enabled" } else { "Disabled" }),
        ))
        .child(pref_row(
            "Portable mode",
            "Place portable.txt beside xcvoxel.exe to store all data locally",
            true,
            p,
            div()
                .font_family(mono)
                .text_size(px(12.0))
                .text_color(p.text_secondary)
                .child(if shell.state.paths.is_portable() { "Active" } else { "Standard OS path" }),
        ))
}

fn render_accounts_section(shell: &XcVoxelShell, mono: SharedString) -> impl IntoElement {
    let p = shell.state.palette;
    div()
        .rounded(px(6.0))
        .bg(p.bg_surface)
        .border_1()
        .border_color(p.border_subtle)
        .flex()
        .flex_col()
        .child(pref_row(
            "Microsoft account",
            "OAuth2 PKCE + Xbox Live + Minecraft Services via OS Keyring",
            false,
            p,
            div()
                .font_family(mono.clone())
                .text_size(px(12.0))
                .text_color(p.text_muted)
                .child("Not signed in"),
        ))
        .child(pref_row(
            "Custom MSA Client ID override",
            "Optional developer / self-build Azure application ID",
            true,
            p,
            div().font_family(mono).text_size(px(12.0)).text_color(p.text_muted).child(
                shell.state.config.custom_msa_client_id.clone().unwrap_or_else(|| "Unset".into()),
            ),
        ))
}

fn pref_row(
    title: &'static str,
    subtitle: &'static str,
    border_top: bool,
    p: crate::theme_bridge::XcPalette,
    control: impl IntoElement,
) -> impl IntoElement {
    div()
        .px(px(14.0))
        .py(px(12.0))
        .when(border_top, |el| el.border_t_1().border_color(p.border_subtle))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(16.0))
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
                        .child(title),
                )
                .child(div().text_size(px(11.5)).text_color(p.text_muted).child(subtitle)),
        )
        .child(control)
}
