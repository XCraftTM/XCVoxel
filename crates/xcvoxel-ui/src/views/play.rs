use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::*;
use gpui_kit::{Context, FontWeight, SharedString, div, px};
use xcvoxel_core::{GraphicsBackend, InstanceRecord, LoaderKind, McVersion};

use crate::shell::XcVoxelShell;
use crate::state::{NavTab, STARTER_PRESETS, StarterPreset};
use crate::theme_bridge::parse_hsla;

pub fn render_play(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> impl IntoElement {
    let p = shell.state.palette;
    let mono = cx.theme().mono_font_family.clone();
    let page_pad = px(shell.state.page_padding_px());
    let control_h = px(shell.state.control_height_px());

    let title = SharedString::from(shell.state.t("play.title").to_string());
    let new_label = SharedString::from(shell.state.t("play.new_instance").to_string());
    let import_label = SharedString::from(shell.state.t("play.import").to_string());
    let jump_in_label = SharedString::from(shell.state.t("play.jump_in").to_string());
    let all_label = SharedString::from(shell.state.t("play.all_instances").to_string());
    let quick_start_label = SharedString::from(shell.state.t("play.quick_start").to_string());
    let empty_title = SharedString::from(shell.state.t("play.empty_title").to_string());
    let empty_body = SharedString::from(shell.state.t("play.empty").to_string());

    let total_count = shell.state.instances.len();
    let pinned_count = shell.state.instances.iter().filter(|i| i.pinned).count();
    let subtitle = if total_count == 0 {
        "0 instances".to_string()
    } else if pinned_count > 0 {
        format!("{total_count} instances  ·  {pinned_count} pinned")
    } else {
        format!("{total_count} instances")
    };

    let filtered: Vec<InstanceRecord> = shell
        .state
        .instances
        .iter()
        .filter(|inst| shell.state.loader_filter.is_none_or(|loader| inst.loader == loader))
        .cloned()
        .collect();

    let jump_in: Vec<InstanceRecord> = shell.state.instances.iter().take(3).cloned().collect();

    let filters: &[(Option<LoaderKind>, &str)] = &[
        (None, "All"),
        (Some(LoaderKind::Fabric), "Fabric"),
        (Some(LoaderKind::NeoForge), "NeoForge"),
        (Some(LoaderKind::Forge), "Forge"),
        (Some(LoaderKind::Vanilla), "Vanilla"),
    ];

    let active_stores_count = shell.state.stores.iter().filter(|s| s.enabled).count();
    let total_stores_count = shell.state.stores.len();

    div()
        .w_full()
        .max_w(px(1440.0))
        .p(page_pad)
        .flex()
        .flex_col()
        .gap(px(24.0))
        // Page header
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(16.0))
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap(px(12.0))
                        .child(
                            div()
                                .text_size(px(24.0))
                                .line_height(px(28.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(title),
                        )
                        .child(
                            div()
                                .pb(px(3.0))
                                .font_family(mono.clone())
                                .text_size(px(12.0))
                                .text_color(p.text_muted)
                                .child(subtitle),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        // Segmented Grid / List control
                        .when(total_count > 0, |el| {
                            el.child(
                                div()
                                    .h(control_h)
                                    .p(px(4.0))
                                    .rounded(px(p.radius_md))
                                    .bg(p.bg_surface)
                                    .border_1()
                                    .border_color(p.border_subtle)
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(
                                        div()
                                            .id("btn-view-grid")
                                            .h_full()
                                            .px(px(8.0))
                                            .rounded(px(4.0))
                                            .bg(if shell.state.grid_view {
                                                p.bg_elevated
                                            } else {
                                                gpui_kit::transparent_black()
                                            })
                                            .text_color(if shell.state.grid_view {
                                                p.text_primary
                                            } else {
                                                p.text_muted
                                            })
                                            .flex()
                                            .items_center()
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.state.grid_view = true;
                                                cx.notify();
                                            }))
                                            .child(Icon::new(IconName::LayoutGrid).size(px(16.0))),
                                    )
                                    .child(
                                        div()
                                            .id("btn-view-list")
                                            .h_full()
                                            .px(px(8.0))
                                            .rounded(px(4.0))
                                            .bg(if !shell.state.grid_view {
                                                p.bg_elevated
                                            } else {
                                                gpui_kit::transparent_black()
                                            })
                                            .text_color(if !shell.state.grid_view {
                                                p.text_primary
                                            } else {
                                                p.text_muted
                                            })
                                            .flex()
                                            .items_center()
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.state.grid_view = false;
                                                cx.notify();
                                            }))
                                            .child(Icon::new(IconName::List).size(px(16.0))),
                                    ),
                            )
                        })
                        // Secondary action: Import
                        .child(
                            div()
                                .id("btn-import-pack")
                                .h(control_h)
                                .px(px(12.0))
                                .rounded(px(p.radius_md))
                                .bg(p.bg_surface)
                                .border_1()
                                .border_color(p.border_default)
                                .hover(move |s| s.bg(p.bg_elevated).border_color(p.border_strong))
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.status_banner = Some(
                                        "Import supports .mrpack, CurseForge, Prism, and Packwiz archives"
                                            .to_string(),
                                    );
                                    cx.notify();
                                }))
                                .child(
                                    Icon::new(IconName::Download)
                                        .size(px(16.0))
                                        .text_color(p.text_secondary),
                                )
                                .child(import_label),
                        )
                        // Primary action: crisp solid off-white button (no hue gradient)
                        .child(
                            div()
                                .id("btn-new-instance")
                                .h(control_h)
                                .px(px(16.0))
                                .rounded(px(p.radius_md))
                                .bg(p.text_primary)
                                .hover(move |s| s.bg(p.accent_aqua))
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_on_accent)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.create_quick_instance();
                                    cx.notify();
                                }))
                                .child(Icon::new(IconName::Plus).size(px(16.0)))
                                .child(new_label),
                        ),
                ),
        )
        // Main body: composed Quick-Start workspace when empty, or Jump In + Library when populated
        .child(if total_count == 0 {
            div()
                .flex()
                .flex_col()
                .gap(px(24.0))
                // Calm intro bar
                .child(
                    div()
                        .p(px(20.0))
                        .rounded(px(p.radius_lg))
                        .bg(p.bg_surface)
                        .border_1()
                        .border_color(p.border_subtle)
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
                                        .text_size(px(16.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(p.text_primary)
                                        .child(empty_title),
                                )
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .text_color(p.text_secondary)
                                        .child(empty_body),
                                ),
                        )
                        .child(
                            div()
                                .id("btn-empty-discover")
                                .h(px(32.0))
                                .px(px(12.0))
                                .rounded(px(p.radius_md))
                                .bg(p.bg_elevated)
                                .border_1()
                                .border_color(p.border_default)
                                .hover(move |s| s.border_color(p.border_strong))
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .text_size(px(13.0))
                                .text_color(p.text_primary)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.active_tab = NavTab::Discover;
                                    cx.notify();
                                }))
                                .child(
                                    Icon::new(IconName::Compass)
                                        .size(px(16.0))
                                        .text_color(p.text_secondary),
                                )
                                .child("Browse modpacks"),
                        ),
                )
                // Quick-start profiles grid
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
                                .child(quick_start_label),
                        )
                        .child(
                            div()
                                .w_full()
                                .flex()
                                .gap(px(16.0))
                                .children(STARTER_PRESETS.iter().copied().map(|preset| {
                                    render_starter_card(shell, preset, mono.clone(), cx)
                                })),
                        ),
                )
                // Quiet environment summary strip (real local launcher state, no fake stats)
                .child(
                    div()
                        .w_full()
                        .flex()
                        .gap(px(16.0))
                        .child(render_summary_stat(
                            shell,
                            mono.clone(),
                            "Active stores",
                            format!("{active_stores_count}"),
                            format!("of {total_stores_count} configured"),
                        ))
                        .child(render_summary_stat(
                            shell,
                            mono.clone(),
                            "Default heap",
                            format!("{} MB", shell.state.config.default_max_memory_mb),
                            shell.state.config.default_graphics_backend.display_name().to_string(),
                        ))
                        .child(render_summary_stat(
                            shell,
                            mono,
                            "Storage",
                            if shell.state.paths.is_portable() {
                                "Portable".to_string()
                            } else {
                                "Standard".to_string()
                            },
                            if shell.state.config.use_hardlinks {
                                "CAS hardlinks enabled".to_string()
                            } else {
                                "Full file copy".to_string()
                            },
                        )),
                )
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap(px(24.0))
                // Jump in featured strip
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
                                .child(jump_in_label),
                        )
                        .child(
                            div().flex().flex_wrap().gap(px(16.0)).children(
                                jump_in
                                    .iter()
                                    .map(|inst| render_jump_card(shell, inst, mono.clone(), cx)),
                            ),
                        ),
                )
                // All instances header + segmented loader filter
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(12.0))
                                .child(
                                    div()
                                        .text_size(px(13.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(p.text_secondary)
                                        .child(all_label),
                                )
                                .child(
                                    div()
                                        .p(px(4.0))
                                        .rounded(px(p.radius_md))
                                        .bg(p.bg_surface)
                                        .border_1()
                                        .border_color(p.border_subtle)
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .children(filters.iter().map(|&(loader, label)| {
                                            let active = shell.state.loader_filter == loader;
                                            let id = SharedString::from(format!("filter-{label}"));
                                            div()
                                                .id(id)
                                                .h(px(24.0))
                                                .px(px(10.0))
                                                .rounded(px(4.0))
                                                .flex()
                                                .items_center()
                                                .text_size(px(12.0))
                                                .font_weight(if active {
                                                    FontWeight::MEDIUM
                                                } else {
                                                    FontWeight::NORMAL
                                                })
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
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.state.loader_filter = loader;
                                                    cx.notify();
                                                }))
                                                .child(label)
                                        })),
                                ),
                        )
                        .child(if shell.state.grid_view {
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(px(16.0))
                                .children(filtered.iter().map(|inst| {
                                    render_instance_card(shell, inst, mono.clone(), cx)
                                }))
                                .into_any_element()
                        } else {
                            div()
                                .rounded(px(p.radius_lg))
                                .bg(p.bg_surface)
                                .border_1()
                                .border_color(p.border_subtle)
                                .flex()
                                .flex_col()
                                .children(filtered.iter().enumerate().map(|(idx, inst)| {
                                    render_instance_row(shell, inst, idx > 0, mono.clone(), cx)
                                }))
                                .into_any_element()
                        }),
                )
                .into_any_element()
        })
}

fn render_starter_card(
    shell: &XcVoxelShell,
    preset: StarterPreset,
    mono: SharedString,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = shell.state.palette;
    let loader_dot = parse_hsla(preset.accent_hex);
    let parsed_ver: Option<McVersion> = preset.mc_version.parse().ok();
    let java_major = parsed_ver.as_ref().map(McVersion::recommended_java_major).unwrap_or(21);
    let gpu_short = match preset.graphics_backend {
        GraphicsBackend::Auto => "Auto",
        GraphicsBackend::Vulkan => "Vulkan",
        GraphicsBackend::OpenGl => "OpenGL",
    };

    let spec_footer = match preset.loader_version {
        Some(ver) => format!("{} {ver}", preset.loader.as_str()),
        None => format!("vanilla · {}", gpu_short.to_ascii_lowercase()),
    };

    div()
        .id(SharedString::from(format!("starter-{}", preset.id)))
        .flex_1()
        .min_w(px(220.0))
        .p(px(20.0))
        .rounded(px(p.radius_lg))
        .bg(p.bg_surface)
        .border_1()
        .border_color(p.border_subtle)
        .hover(move |s| s.bg(p.bg_elevated).border_color(p.border_default))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.state.create_instance_from_preset(preset);
            cx.notify();
        }))
        .flex()
        .flex_col()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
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
                                .size(px(36.0))
                                .rounded(px(p.radius_md))
                                .bg(p.bg_elevated)
                                .border_1()
                                .border_color(p.border_subtle)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(div().size(px(8.0)).rounded_full().bg(loader_dot)),
                        )
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_size(px(12.0))
                                .text_color(p.text_muted)
                                .child(format!("J{java_major} · {gpu_short}")),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(preset.name),
                        )
                        .child(
                            div()
                                .text_size(px(13.0))
                                .text_color(p.text_secondary)
                                .child(preset.summary),
                        ),
                ),
        )
        .child(
            div()
                .pt(px(4.0))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .font_family(mono)
                        .text_size(px(12.0))
                        .text_color(p.text_muted)
                        .child(spec_footer),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.accent_aqua)
                        .child("Create"),
                ),
        )
}

fn render_summary_stat(
    shell: &XcVoxelShell,
    mono: SharedString,
    label: &'static str,
    value: String,
    meta: String,
) -> impl IntoElement + use<> {
    let p = shell.state.palette;
    div()
        .flex_1()
        .min_w(px(240.0))
        .p(px(20.0))
        .rounded(px(p.radius_lg))
        .bg(p.bg_surface)
        .border_1()
        .border_color(p.border_subtle)
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(div().text_size(px(12.0)).text_color(p.text_secondary).child(label))
        .child(
            div()
                .font_family(mono)
                .text_size(px(24.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_primary)
                .child(value),
        )
        .child(div().text_size(px(12.0)).text_color(p.text_muted).child(meta))
}

fn render_jump_card(
    shell: &XcVoxelShell,
    inst: &InstanceRecord,
    mono: SharedString,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = shell.state.palette;
    let name_clone = inst.name.clone();
    let play_label = SharedString::from(shell.state.t("play.launch").to_string());
    let parsed_ver: Option<McVersion> = inst.mc_version.parse().ok();
    let java_major = parsed_ver.as_ref().map(McVersion::recommended_java_major).unwrap_or(21);
    let loader_dot = loader_accent(inst.loader);

    div()
        .w(px(320.0))
        .p(px(20.0))
        .rounded(px(p.radius_lg))
        .bg(p.bg_surface)
        .border_1()
        .border_color(p.border_subtle)
        .hover(move |s| s.bg(p.bg_elevated).border_color(p.border_default))
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .size(px(40.0))
                        .rounded(px(p.radius_md))
                        .bg(p.bg_elevated)
                        .border_1()
                        .border_color(p.border_default)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(div().size(px(8.0)).rounded_full().bg(loader_dot)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .overflow_hidden()
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(inst.name.clone()),
                        )
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_size(px(12.0))
                                .text_color(p.text_muted)
                                .child(format!(
                                    "{} · {} · J{java_major}",
                                    inst.mc_version, inst.loader
                                )),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(render_graphics_tag(shell, inst.graphics_backend, mono))
                .child(
                    div()
                        .id(SharedString::from(format!("jump-play-{}", inst.id)))
                        .h(px(32.0))
                        .px(px(12.0))
                        .rounded(px(p.radius_md))
                        .bg(p.status_play)
                        .hover(move |s| s.bg(p.status_play_hover))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_color(p.text_on_accent)
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.status_banner =
                                Some(format!("Prepared launch profile for {name_clone}"));
                            cx.notify();
                        }))
                        .child(Icon::new(IconName::Play).size(px(14.0)))
                        .child(play_label),
                ),
        )
}

fn render_instance_card(
    shell: &XcVoxelShell,
    inst: &InstanceRecord,
    mono: SharedString,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = shell.state.palette;
    let id_pin = inst.id.clone();
    let id_del = inst.id.clone();
    let is_pinned = inst.pinned;
    let loader_dot = loader_accent(inst.loader);

    div()
        .w(px(240.0))
        .p(px(20.0))
        .rounded(px(p.radius_lg))
        .bg(p.bg_surface)
        .border_1()
        .border_color(p.border_subtle)
        .hover(move |s| s.bg(p.bg_elevated).border_color(p.border_default))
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
                        .gap(px(6.0))
                        .child(div().size(px(6.0)).rounded_full().bg(loader_dot))
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_size(px(12.0))
                                .text_color(p.text_secondary)
                                .child(inst.loader.display_name()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            div()
                                .id(SharedString::from(format!("pin-{}", inst.id)))
                                .size(px(28.0))
                                .rounded(px(6.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(if is_pinned { p.accent_aqua } else { p.text_muted })
                                .hover(move |s| s.bg(p.bg_input).text_color(p.text_primary))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.state.toggle_instance_pin(&id_pin, !is_pinned);
                                    cx.notify();
                                }))
                                .child(Icon::new(IconName::Pin).size(px(14.0))),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("del-{}", inst.id)))
                                .size(px(28.0))
                                .rounded(px(6.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_color(p.text_muted)
                                .hover(move |s| s.bg(p.bg_input).text_color(p.status_danger))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.state.delete_instance(&id_del);
                                    cx.notify();
                                }))
                                .child(Icon::new(IconName::Trash).size(px(14.0))),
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
                        .text_size(px(14.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_primary)
                        .child(inst.name.clone()),
                )
                .child(
                    div()
                        .font_family(mono.clone())
                        .text_size(px(12.0))
                        .text_color(p.text_muted)
                        .child(format!(
                            "{}{}",
                            inst.mc_version,
                            inst.loader_version
                                .as_deref()
                                .map(|v| format!(" · {v}"))
                                .unwrap_or_default()
                        )),
                ),
        )
        .child(
            div()
                .pt(px(4.0))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(p.text_muted)
                        .child(inst.group_name.clone().unwrap_or_else(|| "Ungrouped".into())),
                )
                .child(render_graphics_tag(shell, inst.graphics_backend, mono)),
        )
}

fn render_instance_row(
    shell: &XcVoxelShell,
    inst: &InstanceRecord,
    top_border: bool,
    mono: SharedString,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = shell.state.palette;
    let id_del = inst.id.clone();
    let loader_dot = loader_accent(inst.loader);

    div()
        .h(px(48.0))
        .px(px(16.0))
        .when(top_border, |el| el.border_t_1().border_color(p.border_subtle))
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
                .child(div().size(px(8.0)).rounded_full().bg(loader_dot))
                .child(
                    div()
                        .w(px(220.0))
                        .text_size(px(14.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_primary)
                        .child(inst.name.clone()),
                )
                .child(
                    div()
                        .w(px(160.0))
                        .font_family(mono.clone())
                        .text_size(px(12.0))
                        .text_color(p.text_secondary)
                        .child(format!("{} · {}", inst.mc_version, inst.loader)),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(render_graphics_tag(shell, inst.graphics_backend, mono))
                .child(
                    div()
                        .id(SharedString::from(format!("row-del-{}", inst.id)))
                        .size(px(28.0))
                        .rounded(px(6.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(p.text_muted)
                        .hover(move |s| s.bg(p.bg_input).text_color(p.status_danger))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.delete_instance(&id_del);
                            cx.notify();
                        }))
                        .child(Icon::new(IconName::Trash).size(px(14.0))),
                ),
        )
}

fn render_graphics_tag(
    shell: &XcVoxelShell,
    backend: GraphicsBackend,
    mono: SharedString,
) -> impl IntoElement + use<> {
    let p = shell.state.palette;
    let (text, color) = match backend {
        GraphicsBackend::Auto => ("Auto GPU", p.text_muted),
        GraphicsBackend::Vulkan => ("Vulkan", p.text_secondary),
        GraphicsBackend::OpenGl => ("OpenGL", p.status_warn),
    };
    div()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .bg(p.bg_input)
        .font_family(mono)
        .text_size(px(11.0))
        .text_color(color)
        .child(text)
}

fn loader_accent(loader: LoaderKind) -> gpui_kit::Hsla {
    match loader {
        LoaderKind::Fabric => parse_hsla("#D8C89E"),
        LoaderKind::NeoForge => parse_hsla("#E08A54"),
        LoaderKind::Forge => parse_hsla("#7BA4D9"),
        LoaderKind::Quilt => parse_hsla("#B898E8"),
        LoaderKind::Vanilla => parse_hsla("#3DD68C"),
        _ => parse_hsla("#9BB0BF"),
    }
}
