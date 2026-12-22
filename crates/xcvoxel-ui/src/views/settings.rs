use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::*;
use gpui_kit::{ClipboardItem, Context, FontWeight, SharedString, div, px};
use xcvoxel_auth::AccountKind;
use xcvoxel_core::{GraphicsBackend, UiDensity};

use crate::shell::XcVoxelShell;
use crate::state::{SettingsSection, open_system_target};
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
                                render_accounts_section(shell, mono, cx).into_any_element()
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
    let ram_options =
        [(2048_u32, "2 GB"), (4096, "4 GB"), (6144, "6 GB"), (8192, "8 GB"), (12288, "12 GB")];
    let installs = shell.state.java_installations.clone();
    let installing = shell.state.installing_java_major;

    div()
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
                                        this.state.set_graphics_backend(backend);
                                        cx.notify();
                                    }))
                                    .child(backend.display_name())
                            }),
                    ),
                ))
                .child(pref_row(
                    "Default maximum JVM memory",
                    "Heap ceiling allocated with Generational ZGC (Java 21/25)",
                    true,
                    p,
                    div().flex().gap(px(4.0)).children(ram_options.into_iter().map(
                        |(mb, label)| {
                            let active = shell.state.config.default_max_memory_mb == mb;
                            div()
                                .id(SharedString::from(format!("ram-{mb}")))
                                .h(px(26.0))
                                .px(px(10.0))
                                .rounded(px(5.0))
                                .flex()
                                .items_center()
                                .bg(if active { p.bg_elevated } else { p.bg_base })
                                .border_1()
                                .border_color(if active { p.accent_aqua } else { p.border_subtle })
                                .font_family(mono.clone())
                                .text_size(px(11.5))
                                .text_color(if active { p.accent_aqua } else { p.text_secondary })
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.state.set_max_memory_mb(mb);
                                    cx.notify();
                                }))
                                .child(label)
                        },
                    )),
                )),
        )
        // Java Runtimes discovery & auto-provisioning
        .child(
            div()
                .rounded(px(6.0))
                .bg(p.bg_surface)
                .border_1()
                .border_color(p.border_subtle)
                .flex()
                .flex_col()
                .child(
                    div()
                        .px(px(14.0))
                        .py(px(12.0))
                        .flex()
                        .items_center()
                        .justify_between()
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
                                        .child("Java Runtimes"),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(p.text_muted)
                                        .child("Auto-detected local JVMs and one-click Mojang/Adoptium provisioning"),
                                ),
                        )
                        .child(
                            div()
                                .id("java-rescan")
                                .h(px(26.0))
                                .px(px(10.0))
                                .rounded(px(5.0))
                                .bg(p.bg_elevated)
                                .border_1()
                                .border_color(p.border_subtle)
                                .hover(move |s| s.border_color(p.border_strong))
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(px(12.0))
                                .text_color(p.text_primary)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.runtime.scan_java_installations();
                                    this.state.status_text = "Rescanning local Java runtimes...".into();
                                    cx.notify();
                                }))
                                .child(Icon::new(IconName::RefreshCw).size(px(12.0)))
                                .child("Rescan"),
                        ),
                )
                .child(
                    div()
                        .px(px(14.0))
                        .py(px(10.0))
                        .border_t_1()
                        .border_color(p.border_subtle)
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .children([25_u32, 21, 17, 8].into_iter().map(|major| {
                            let busy = installing == Some(major);
                            let has_major = installs.iter().any(|j| j.major == major);
                            div()
                                .id(SharedString::from(format!("install-java-{major}")))
                                .h(px(26.0))
                                .px(px(10.0))
                                .rounded(px(5.0))
                                .bg(p.bg_base)
                                .border_1()
                                .border_color(if busy { p.accent_aqua } else { p.border_subtle })
                                .hover(move |s| s.bg(p.bg_elevated).border_color(p.border_strong))
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .text_size(px(11.5))
                                .text_color(if busy { p.accent_aqua } else { p.text_secondary })
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.state.installing_java_major.is_none() {
                                        this.state.installing_java_major = Some(major);
                                        this.runtime.install_java_runtime(
                                            major,
                                            usize::from(
                                                this.state.config.max_concurrent_downloads.max(1),
                                            ),
                                        );
                                        cx.notify();
                                    }
                                }))
                                .child(Icon::new(if has_major { IconName::Check } else { IconName::Download }).size(px(12.0)).text_color(if has_major { p.status_play } else { p.accent_aqua }))
                                .child(if busy {
                                    format!("Installing Java {major}...")
                                } else if has_major {
                                    format!("Java {major} Ready")
                                } else {
                                    format!("Install Java {major}")
                                })
                        })),
                )
                .child(if installs.is_empty() {
                    div()
                        .px(px(14.0))
                        .py(px(12.0))
                        .border_t_1()
                        .border_color(p.border_subtle)
                        .text_size(px(12.0))
                        .text_color(p.text_muted)
                        .child("No local Java installations detected yet — missing runtimes auto-download on launch.")
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_col()
                        .children(installs.into_iter().enumerate().map(|(idx, java)| {
                            div()
                                .id(SharedString::from(format!("java-row-{idx}")))
                                .px(px(14.0))
                                .py(px(9.0))
                                .border_t_1()
                                .border_color(p.border_subtle)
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
                                                .px(px(7.0))
                                                .py(px(2.0))
                                                .rounded(px(4.0))
                                                .bg(p.bg_elevated)
                                                .font_family(mono.clone())
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(p.accent_aqua)
                                                .child(format!("Java {}", java.major)),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(px(1.0))
                                                .child(
                                                    div()
                                                        .text_size(px(12.0))
                                                        .text_color(p.text_primary)
                                                        .child(format!(
                                                            "{} · {} ({})",
                                                            java.version_string,
                                                            java.vendor,
                                                            java.arch
                                                        )),
                                                )
                                                .child(
                                                    div()
                                                        .font_family(mono.clone())
                                                        .text_size(px(10.5))
                                                        .text_color(p.text_muted)
                                                        .child(java.path.display().to_string()),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(if java.managed {
                                            p.status_play
                                        } else {
                                            p.text_muted
                                        })
                                        .child(if java.managed { "Managed" } else { "System" }),
                                )
                        }))
                        .into_any_element()
                }),
        )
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
            "Hardlink identical JARs and assets across instances instead of copying",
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

fn render_accounts_section(
    shell: &XcVoxelShell,
    mono: SharedString,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement {
    let p = shell.state.palette;
    let accounts = shell.state.accounts.clone();

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        // Inline auth error if any
        .when_some(shell.state.auth_error.clone(), |el, err| {
            el.child(
                div()
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(6.0))
                    .bg(p.bg_elevated)
                    .border_1()
                    .border_color(p.status_danger)
                    .text_size(px(12.0))
                    .text_color(p.status_danger)
                    .child(err),
            )
        })
        // Saved accounts list
        .child(
            div()
                .rounded(px(6.0))
                .bg(p.bg_surface)
                .border_1()
                .border_color(p.border_subtle)
                .flex()
                .flex_col()
                .child(
                    div()
                        .px(px(14.0))
                        .py(px(10.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child("Saved Accounts"),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(p.text_muted)
                                .child("Tokens stored securely in OS Keyring"),
                        ),
                )
                .child(if accounts.is_empty() {
                    div()
                        .px(px(14.0))
                        .py(px(12.0))
                        .border_t_1()
                        .border_color(p.border_subtle)
                        .text_size(px(12.0))
                        .text_color(p.text_muted)
                        .child("No accounts added yet. Sign in with Microsoft or add an offline profile below.")
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_col()
                        .children(accounts.into_iter().map(|acc| {
                            let id_use = acc.id.clone();
                            let id_del = acc.id.clone();
                            let kind_label = match acc.kind {
                                AccountKind::Microsoft => "Microsoft",
                                AccountKind::Offline => "Offline",
                                AccountKind::AuthlibInjector { .. } => "Authlib",
                            };
                            div()
                                .id(SharedString::from(format!("acc-row-{}", acc.id)))
                                .px(px(14.0))
                                .py(px(10.0))
                                .border_t_1()
                                .border_color(p.border_subtle)
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(10.0))
                                        .child(
                                            div()
                                                .size(px(7.0))
                                                .rounded_full()
                                                .bg(if acc.active {
                                                    p.status_play
                                                } else {
                                                    p.border_strong
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(p.text_primary)
                                                .child(acc.username),
                                        )
                                        .child(
                                            div()
                                                .px(px(6.0))
                                                .py(px(1.0))
                                                .rounded(px(4.0))
                                                .bg(p.bg_elevated)
                                                .text_size(px(10.5))
                                                .text_color(p.text_secondary)
                                                .child(kind_label),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .when(!acc.active, |btns| {
                                            btns.child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "acc-use-{}",
                                                        id_use
                                                    )))
                                                    .h(px(24.0))
                                                    .px(px(8.0))
                                                    .rounded(px(4.0))
                                                    .bg(p.bg_elevated)
                                                    .border_1()
                                                    .border_color(p.border_subtle)
                                                    .hover(move |s| {
                                                        s.border_color(p.accent_aqua)
                                                            .text_color(p.accent_aqua)
                                                    })
                                                    .flex()
                                                    .items_center()
                                                    .text_size(px(11.5))
                                                    .text_color(p.text_primary)
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        let _ = this
                                                            .runtime
                                                            .account_manager()
                                                            .set_active_account(&id_use);
                                                        this.state.refresh_accounts(
                                                            this.runtime.account_manager(),
                                                        );
                                                        cx.notify();
                                                    }))
                                                    .child("Use"),
                                            )
                                        })
                                        .child(
                                            div()
                                                .id(SharedString::from(format!(
                                                    "acc-del-{}",
                                                    id_del
                                                )))
                                                .h(px(24.0))
                                                .px(px(8.0))
                                                .rounded(px(4.0))
                                                .hover(move |s| {
                                                    s.bg(p.bg_elevated)
                                                        .text_color(p.status_danger)
                                                })
                                                .flex()
                                                .items_center()
                                                .text_size(px(11.5))
                                                .text_color(p.text_muted)
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    let _ = this
                                                        .runtime
                                                        .account_manager()
                                                        .remove_account(&id_del);
                                                    this.state.refresh_accounts(
                                                        this.runtime.account_manager(),
                                                    );
                                                    cx.notify();
                                                }))
                                                .child("Remove"),
                                        ),
                                )
                        }))
                        .into_any_element()
                }),
        )
        // Microsoft OAuth2 Device Code sign-in
        .child(
            div()
                .rounded(px(6.0))
                .bg(p.bg_surface)
                .border_1()
                .border_color(p.border_subtle)
                .flex()
                .flex_col()
                .child(pref_row(
                    "Microsoft account",
                    "OAuth2 Device Code -> Xbox Live -> Minecraft Services",
                    false,
                    p,
                    div()
                        .id("btn-msa-signin")
                        .h(px(28.0))
                        .px(px(12.0))
                        .rounded(px(5.0))
                        .bg(p.accent_aqua)
                        .hover(move |s| s.bg(p.accent_aqua_hover))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_on_accent)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            if !this.state.auth_in_progress {
                                this.start_microsoft_login(cx);
                            }
                        }))
                        .child(if shell.state.auth_in_progress {
                            "Waiting for browser..."
                        } else {
                            "Sign in with Microsoft"
                        }),
                ))
                .when_some(shell.state.device_code_prompt.clone(), |el, prompt| {
                    let code_copy = prompt.user_code.clone();
                    let url_open = prompt.verification_uri.clone();
                    el.child(
                        div()
                            .px(px(14.0))
                            .py(px(12.0))
                            .border_t_1()
                            .border_color(p.border_subtle)
                            .bg(p.bg_elevated)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.0))
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(p.text_secondary)
                                            .child(format!(
                                                "Open {} and enter code:",
                                                prompt.verification_uri
                                            )),
                                    )
                                    .child(
                                        div()
                                            .font_family(mono.clone())
                                            .text_size(px(18.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(p.accent_aqua)
                                            .child(prompt.user_code),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .id("btn-copy-device-code")
                                            .h(px(28.0))
                                            .px(px(10.0))
                                            .rounded(px(5.0))
                                            .bg(p.bg_surface)
                                            .border_1()
                                            .border_color(p.border_default)
                                            .flex()
                                            .items_center()
                                            .text_size(px(12.0))
                                            .text_color(p.text_primary)
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    code_copy.clone(),
                                                ));
                                                this.state.status_text =
                                                    "Copied Microsoft device code".into();
                                                cx.notify();
                                            }))
                                            .child("Copy Code"),
                                    )
                                    .child(
                                        div()
                                            .id("btn-open-device-url")
                                            .h(px(28.0))
                                            .px(px(10.0))
                                            .rounded(px(5.0))
                                            .bg(p.accent_aqua)
                                            .flex()
                                            .items_center()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(p.text_on_accent)
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |_, _, _, _| {
                                                open_system_target(&url_open);
                                            }))
                                            .child("Open Browser"),
                                    ),
                            ),
                    )
                })
                .child(pref_row(
                    "Custom MSA Client ID override",
                    "Optional developer / self-build Azure application ID",
                    true,
                    p,
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(div().w(px(240.0)).child(Input::new(&shell.msa_client_id_input).h(px(28.0))))
                        .child(
                            div()
                                .id("btn-save-client-id")
                                .h(px(28.0))
                                .px(px(10.0))
                                .rounded(px(5.0))
                                .bg(p.bg_elevated)
                                .border_1()
                                .border_color(p.border_subtle)
                                .hover(move |s| s.border_color(p.accent_aqua))
                                .flex()
                                .items_center()
                                .text_size(px(12.0))
                                .text_color(p.text_primary)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.save_custom_msa_client_id_from_input(cx);
                                }))
                                .child("Save"),
                        ),
                )),
        )
        // Offline account quick add
        .child(
            div()
                .rounded(px(6.0))
                .bg(p.bg_surface)
                .border_1()
                .border_color(p.border_subtle)
                .child(pref_row(
                    "Add offline account",
                    "Play singleplayer and LAN worlds without Microsoft sign-in",
                    false,
                    p,
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .w(px(200.0))
                                .child(Input::new(&shell.offline_username_input).h(px(28.0))),
                        )
                        .child(
                            div()
                                .id("btn-add-offline")
                                .h(px(28.0))
                                .px(px(12.0))
                                .rounded(px(5.0))
                                .bg(p.bg_elevated)
                                .border_1()
                                .border_color(p.border_default)
                                .hover(move |s| {
                                    s.border_color(p.accent_aqua).text_color(p.accent_aqua)
                                })
                                .flex()
                                .items_center()
                                .text_size(px(12.0))
                                .text_color(p.text_primary)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.add_offline_account_from_input(window, cx);
                                }))
                                .child("Add Offline"),
                        ),
                )),
        )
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
