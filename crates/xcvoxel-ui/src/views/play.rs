use std::collections::BTreeMap;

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

    let filtered: Vec<InstanceRecord> = shell
        .state
        .instances
        .iter()
        .filter(|inst| shell.state.loader_filter.is_none_or(|loader| inst.loader == loader))
        .cloned()
        .collect();

    // Group instances cleanly like Prism Launcher / Modrinth App
    let mut grouped: BTreeMap<String, Vec<InstanceRecord>> = BTreeMap::new();
    for inst in &filtered {
        let key = inst.group_name.clone().unwrap_or_else(|| "Ungrouped".to_string());
        grouped.entry(key).or_default().push(inst.clone());
    }

    let filters: &[(Option<LoaderKind>, &str)] = &[
        (None, "All"),
        (Some(LoaderKind::Fabric), "Fabric"),
        (Some(LoaderKind::NeoForge), "NeoForge"),
        (Some(LoaderKind::Forge), "Forge"),
        (Some(LoaderKind::Vanilla), "Vanilla"),
    ];

    div()
        .flex()
        .size_full()
        .min_w_0()
        .min_h_0()
        // Center main library pane (docked toolbar + scrollable instance grid/table)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                // Docked desktop toolbar (40px, flush border-b)
                .child(
                    div()
                        .w_full()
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
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .id("tb-add-instance")
                                        .h(px(28.0))
                                        .px(px(10.0))
                                        .rounded(px(6.0))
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
                                            this.state.create_quick_instance();
                                            cx.notify();
                                        }))
                                        .child(Icon::new(IconName::Plus).size(px(14.0)))
                                        .child("Add instance"),
                                )
                                .child(
                                    div()
                                        .id("tb-import")
                                        .h(px(28.0))
                                        .px(px(10.0))
                                        .rounded(px(6.0))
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
                                            this.state.status_text =
                                                "Import supports .mrpack, CurseForge, Prism, and Packwiz"
                                                    .to_string();
                                            cx.notify();
                                        }))
                                        .child(
                                            Icon::new(IconName::Download)
                                                .size(px(14.0))
                                                .text_color(p.text_secondary),
                                        )
                                        .child("Import"),
                                )
                                .child(div().w(px(1.0)).h(px(16.0)).mx(px(4.0)).bg(p.border_subtle))
                                // Inline loader filter tabs
                                .child(div().flex().items_center().gap(px(2.0)).children(
                                    filters.iter().map(|&(loader, label)| {
                                        let active = shell.state.loader_filter == loader;
                                        div()
                                            .id(SharedString::from(format!("tb-filter-{label}")))
                                            .h(px(26.0))
                                            .px(px(8.0))
                                            .rounded(px(4.0))
                                            .flex()
                                            .items_center()
                                            .bg(if active {
                                                p.bg_elevated
                                            } else {
                                                gpui_kit::transparent_black()
                                            })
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
                                            .hover(move |s| {
                                                s.bg(p.bg_elevated).text_color(p.text_primary)
                                            })
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.state.loader_filter = loader;
                                                cx.notify();
                                            }))
                                            .child(label)
                                    }),
                                )),
                        )
                        // Right toolbar controls: Grid/List + Inspector panel toggle
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .id("tb-view-grid")
                                        .size(px(28.0))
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
                                        .justify_center()
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.state.grid_view = true;
                                            cx.notify();
                                        }))
                                        .child(Icon::new(IconName::LayoutGrid).size(px(15.0))),
                                )
                                .child(
                                    div()
                                        .id("tb-view-list")
                                        .size(px(28.0))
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
                                        .justify_center()
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.state.grid_view = false;
                                            cx.notify();
                                        }))
                                        .child(Icon::new(IconName::List).size(px(15.0))),
                                )
                                .child(div().w(px(1.0)).h(px(16.0)).mx(px(4.0)).bg(p.border_subtle))
                                .child(
                                    div()
                                        .id("tb-toggle-inspector")
                                        .size(px(28.0))
                                        .rounded(px(4.0))
                                        .bg(if shell.state.show_inspector {
                                            p.bg_elevated
                                        } else {
                                            gpui_kit::transparent_black()
                                        })
                                        .text_color(if shell.state.show_inspector {
                                            p.accent_aqua
                                        } else {
                                            p.text_muted
                                        })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.state.show_inspector = !this.state.show_inspector;
                                            cx.notify();
                                        }))
                                        .child(Icon::new(IconName::PanelRight).size(px(15.0))),
                                ),
                        ),
                )
                // Scrollable workspace body
                .child(
                    div()
                        .id("play-workspace-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p(px(16.0))
                        .child(if shell.state.instances.is_empty() {
                            render_empty_workspace(shell, mono.clone(), cx).into_any_element()
                        } else if shell.state.grid_view {
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(20.0))
                                .children(grouped.into_iter().map(|(group, items)| {
                                    let count = items.len();
                                    let mono_g = mono.clone();
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(10.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .child(
                                                    div()
                                                        .text_size(px(12.0))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(p.text_secondary)
                                                        .child(group),
                                                )
                                                .child(
                                                    div()
                                                        .font_family(mono_g)
                                                        .text_size(px(11.0))
                                                        .text_color(p.text_muted)
                                                        .child(format!("{count}")),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .h(px(1.0))
                                                        .bg(p.border_subtle),
                                                ),
                                        )
                                        .child(
                                            div().flex().flex_wrap().gap(px(10.0)).children(
                                                items.iter().map(|inst| {
                                                    render_instance_tile(
                                                        shell,
                                                        inst,
                                                        mono.clone(),
                                                        cx,
                                                    )
                                                }),
                                            ),
                                        )
                                }))
                                .into_any_element()
                        } else {
                            render_instance_table(shell, &filtered, mono.clone(), cx)
                                .into_any_element()
                        }),
                ),
        )
        // Docked Right-Side Prism-style Inspector Pane (264px fixed)
        .when(shell.state.show_inspector, |el| {
            el.child(render_inspector_pane(shell, mono, cx))
        })
}

fn render_empty_workspace(
    shell: &XcVoxelShell,
    mono: SharedString,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement {
    let p = shell.state.palette;

    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .py(px(48.0))
        .gap(px(16.0))
        .child(
            div()
                .size(px(44.0))
                .rounded(px(8.0))
                .bg(p.bg_surface)
                .border_1()
                .border_color(p.border_default)
                .flex()
                .items_center()
                .justify_center()
                .text_color(p.text_secondary)
                .child(Icon::new(IconName::Boxes).size(px(20.0))),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_primary)
                        .child("No instances yet"),
                )
                .child(
                    div().text_size(px(12.0)).text_color(p.text_secondary).child(
                        "Create a profile below, drop a modpack archive, or browse Discover",
                    ),
                ),
        )
        // Compact 2x2 desktop launcher preset tiles (not tall marketing cards)
        .child(
            div().w(px(540.0)).flex().flex_wrap().gap(px(8.0)).children(
                STARTER_PRESETS
                    .iter()
                    .copied()
                    .map(|preset| render_compact_preset_tile(shell, preset, mono.clone(), cx)),
            ),
        )
}

fn render_compact_preset_tile(
    shell: &XcVoxelShell,
    preset: StarterPreset,
    mono: SharedString,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = shell.state.palette;
    let accent = parse_hsla(preset.accent_hex);
    let parsed_ver: Option<McVersion> = preset.mc_version.parse().ok();
    let java_major = parsed_ver.as_ref().map(McVersion::recommended_java_major).unwrap_or(21);
    let sub = match preset.loader_version {
        Some(v) => format!("{} {v} · J{java_major}", preset.loader),
        None => format!("Vanilla · J{java_major} · OpenGL"),
    };

    div()
        .id(SharedString::from(format!("empty-preset-{}", preset.id)))
        .w(px(266.0))
        .h(px(64.0))
        .px(px(12.0))
        .rounded(px(8.0))
        .bg(p.bg_surface)
        .border_1()
        .border_color(p.border_subtle)
        .hover(move |s| s.bg(p.bg_elevated).border_color(p.border_strong))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.state.create_instance_from_preset(preset);
            cx.notify();
        }))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(render_instance_emblem(preset.mc_version, accent, mono.clone(), p))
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
                                .child(preset.name),
                        )
                        .child(
                            div()
                                .font_family(mono)
                                .text_size(px(11.0))
                                .text_color(p.text_muted)
                                .child(sub),
                        ),
                ),
        )
        .child(Icon::new(IconName::Plus).size(px(14.0)).text_color(p.text_muted))
}

/// Compact Modrinth-style horizontal desktop instance tile (272x74px).
fn render_instance_tile(
    shell: &XcVoxelShell,
    inst: &InstanceRecord,
    mono: SharedString,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = shell.state.palette;
    let selected = shell.state.selected_instance_id.as_deref() == Some(inst.id.as_str());
    let accent = loader_accent(inst.loader);
    let inst_id_sel = inst.id.clone();
    let inst_name_play = inst.name.clone();

    div()
        .id(SharedString::from(format!("tile-{}", inst.id)))
        .w(px(276.0))
        .h(px(74.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .bg(if selected { p.bg_elevated } else { p.bg_surface })
        .border_1()
        .border_color(if selected { p.accent_aqua } else { p.border_subtle })
        .hover(move |s| {
            s.bg(p.bg_elevated).border_color(if selected { p.accent_aqua } else { p.border_strong })
        })
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.state.selected_instance_id = Some(inst_id_sel.clone());
            cx.notify();
        }))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .min_w_0()
                .child(render_instance_emblem(&inst.mc_version, accent, mono.clone(), p))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(inst.name.clone()),
                        )
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_size(px(11.0))
                                .text_color(p.text_secondary)
                                .child(format!("{} {}", inst.loader, inst.mc_version)),
                        )
                        .when(inst.graphics_backend == GraphicsBackend::OpenGl, |el| {
                            el.child(
                                div()
                                    .font_family(mono)
                                    .text_size(px(10.0))
                                    .text_color(p.status_warn)
                                    .child("OpenGL"),
                            )
                        }),
                ),
        )
        .child(
            div()
                .id(SharedString::from(format!("tile-play-{}", inst.id)))
                .size(px(30.0))
                .rounded(px(6.0))
                .bg(p.bg_input)
                .hover(move |s| s.bg(p.status_play).text_color(p.text_on_accent))
                .flex()
                .items_center()
                .justify_center()
                .text_color(p.status_play)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.status_text = format!("Prepared launch for {inst_name_play}");
                    cx.notify();
                }))
                .child(Icon::new(IconName::Play).size(px(13.0))),
        )
}

/// Prism-style dense tabular instance list view.
fn render_instance_table(
    shell: &XcVoxelShell,
    items: &[InstanceRecord],
    mono: SharedString,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement {
    let p = shell.state.palette;
    let row_h = px(shell.state.row_height_px());

    div()
        .w_full()
        .rounded(px(6.0))
        .bg(p.bg_surface)
        .border_1()
        .border_color(p.border_subtle)
        .flex()
        .flex_col()
        // Table column header
        .child(
            div()
                .h(px(30.0))
                .px(px(12.0))
                .border_b_1()
                .border_color(p.border_subtle)
                .bg(p.bg_void)
                .flex()
                .items_center()
                .gap(px(12.0))
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_muted)
                .child(div().flex_1().child("Instance"))
                .child(div().w(px(90.0)).child("Version"))
                .child(div().w(px(110.0)).child("Loader"))
                .child(div().w(px(96.0)).child("Graphics"))
                .child(div().w(px(108.0)).child("Group")),
        )
        .children(items.iter().enumerate().map(|(idx, inst)| {
            let selected = shell.state.selected_instance_id.as_deref() == Some(inst.id.as_str());
            let inst_id = inst.id.clone();
            let dot = loader_accent(inst.loader);
            let mono_r = mono.clone();
            div()
                .id(SharedString::from(format!("tbl-row-{}", inst.id)))
                .h(row_h)
                .px(px(12.0))
                .when(idx > 0, |el| el.border_t_1().border_color(p.border_subtle))
                .bg(if selected { p.bg_elevated } else { gpui_kit::transparent_black() })
                .hover(move |s| s.bg(p.bg_elevated))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.selected_instance_id = Some(inst_id.clone());
                    cx.notify();
                }))
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(div().size(px(7.0)).rounded_full().bg(dot))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(if selected {
                                    FontWeight::MEDIUM
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if selected { p.accent_aqua } else { p.text_primary })
                                .child(inst.name.clone()),
                        ),
                )
                .child(
                    div()
                        .w(px(90.0))
                        .font_family(mono_r.clone())
                        .text_size(px(12.0))
                        .text_color(p.text_secondary)
                        .child(inst.mc_version.clone()),
                )
                .child(
                    div()
                        .w(px(110.0))
                        .font_family(mono_r.clone())
                        .text_size(px(12.0))
                        .text_color(p.text_secondary)
                        .child(inst.loader.display_name()),
                )
                .child(
                    div()
                        .w(px(96.0))
                        .font_family(mono_r)
                        .text_size(px(11.0))
                        .text_color(if inst.graphics_backend == GraphicsBackend::OpenGl {
                            p.status_warn
                        } else {
                            p.text_muted
                        })
                        .child(match inst.graphics_backend {
                            GraphicsBackend::Auto => "Auto",
                            GraphicsBackend::Vulkan => "Vulkan",
                            GraphicsBackend::OpenGl => "OpenGL",
                        }),
                )
                .child(
                    div()
                        .w(px(108.0))
                        .text_size(px(12.0))
                        .text_color(p.text_muted)
                        .child(inst.group_name.clone().unwrap_or_else(|| "Ungrouped".into())),
                )
        }))
}

/// Prism-style docked right-hand action & properties inspector (264px).
fn render_inspector_pane(
    shell: &XcVoxelShell,
    mono: SharedString,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement {
    let p = shell.state.palette;

    div()
        .w(px(264.0))
        .h_full()
        .bg(p.bg_surface)
        .border_l_1()
        .border_color(p.border_subtle)
        .flex()
        .flex_col()
        .child(match shell.state.selected_instance().cloned() {
            Some(inst) => render_selected_inspector(shell, inst, mono, cx).into_any_element(),
            None => render_quick_create_inspector(shell, mono, cx).into_any_element(),
        })
}

fn render_selected_inspector(
    shell: &XcVoxelShell,
    inst: InstanceRecord,
    mono: SharedString,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement {
    let p = shell.state.palette;
    let accent = loader_accent(inst.loader);
    let parsed_ver: Option<McVersion> = inst.mc_version.parse().ok();
    let java_major = parsed_ver.as_ref().map(McVersion::recommended_java_major).unwrap_or(21);

    let id_play = inst.name.clone();
    let id_folder = inst.id.clone();
    let id_gfx = inst.id.clone();
    let id_pin = inst.id.clone();
    let is_pinned = inst.pinned;
    let id_dup = inst.id.clone();
    let id_del = inst.id.clone();

    let playtime_str = if inst.playtime_secs < 60 {
        "0m".to_string()
    } else if inst.playtime_secs < 3600 {
        format!("{}m", inst.playtime_secs / 60)
    } else {
        format!("{}h {}m", inst.playtime_secs / 3600, (inst.playtime_secs % 3600) / 60)
    };

    div()
        .flex()
        .flex_col()
        .size_full()
        // Header: icon + title + version
        .child(
            div()
                .p(px(14.0))
                .border_b_1()
                .border_color(p.border_subtle)
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(render_instance_emblem(&inst.mc_version, accent, mono.clone(), p))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .min_w_0()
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
                                .text_size(px(11.0))
                                .text_color(p.text_secondary)
                                .child(format!("MC {} · {}", inst.mc_version, inst.loader)),
                        ),
                ),
        )
        // Primary launch block
        .child(
            div()
                .p(px(12.0))
                .border_b_1()
                .border_color(p.border_subtle)
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .id("insp-play")
                        .w_full()
                        .h(px(34.0))
                        .rounded(px(6.0))
                        .bg(p.status_play)
                        .hover(move |s| s.bg(p.status_play_hover))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(8.0))
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_on_accent)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.status_text = format!("Prepared launch for {id_play}");
                            cx.notify();
                        }))
                        .child(Icon::new(IconName::Play).size(px(14.0)))
                        .child("Play"),
                )
                .child(
                    div()
                        .id("insp-offline")
                        .w_full()
                        .h(px(28.0))
                        .rounded(px(6.0))
                        .bg(p.bg_elevated)
                        .border_1()
                        .border_color(p.border_subtle)
                        .hover(move |s| s.border_color(p.border_strong))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.0))
                        .text_color(p.text_secondary)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.status_text = "Offline launch queues in Phase 1".to_string();
                            cx.notify();
                        }))
                        .child("Launch offline"),
                ),
        )
        // Prism-style vertical action list
        .child(
            div()
                .p(px(8.0))
                .border_b_1()
                .border_color(p.border_subtle)
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(inspector_action_row(
                    "insp-edit",
                    IconName::Wrench,
                    "Edit components & mods",
                    false,
                    p,
                    cx.listener(|this, _, _, cx| {
                        this.state.status_text = "Component & mod editor arrives in Phase 2".into();
                        cx.notify();
                    }),
                ))
                .child(inspector_action_row(
                    "insp-folder",
                    IconName::FolderOpen,
                    "Open instance folder",
                    false,
                    p,
                    cx.listener(move |this, _, _, cx| {
                        this.state.open_instance_folder(&id_folder);
                        cx.notify();
                    }),
                ))
                .child(inspector_action_row(
                    "insp-gfx",
                    IconName::Monitor,
                    "Switch GPU backend",
                    false,
                    p,
                    cx.listener(move |this, _, _, cx| {
                        this.state.cycle_instance_graphics(&id_gfx);
                        cx.notify();
                    }),
                ))
                .child(inspector_action_row(
                    "insp-pin",
                    IconName::Pin,
                    if is_pinned { "Unpin from rail" } else { "Pin to rail" },
                    false,
                    p,
                    cx.listener(move |this, _, _, cx| {
                        this.state.toggle_instance_pin(&id_pin, !is_pinned);
                        cx.notify();
                    }),
                ))
                .child(inspector_action_row(
                    "insp-dup",
                    IconName::Copy,
                    "Duplicate instance",
                    false,
                    p,
                    cx.listener(move |this, _, _, cx| {
                        this.state.duplicate_instance(&id_dup);
                        cx.notify();
                    }),
                ))
                .child(inspector_action_row(
                    "insp-export",
                    IconName::Archive,
                    "Export pack",
                    false,
                    p,
                    cx.listener(|this, _, _, cx| {
                        this.state.status_text =
                            "Export (.mrpack, Prism, .xcvpack) arrives in Phase 5".into();
                        cx.notify();
                    }),
                ))
                .child(inspector_action_row(
                    "insp-del",
                    IconName::Trash,
                    "Delete instance",
                    true,
                    p,
                    cx.listener(move |this, _, _, cx| {
                        this.state.delete_instance(&id_del);
                        cx.notify();
                    }),
                )),
        )
        // Technical properties key-value inspector
        .child(
            div()
                .p(px(12.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_muted)
                        .child("Properties"),
                )
                .child(prop_row("Minecraft", inst.mc_version, mono.clone(), p))
                .child(prop_row(
                    "Loader",
                    inst.loader_version
                        .map(|v| format!("{} {v}", inst.loader))
                        .unwrap_or_else(|| inst.loader.display_name().to_string()),
                    mono.clone(),
                    p,
                ))
                .child(prop_row("Java", format!("Java {java_major}"), mono.clone(), p))
                .child(prop_row(
                    "Graphics",
                    inst.graphics_backend.display_name().to_string(),
                    mono.clone(),
                    p,
                ))
                .child(prop_row(
                    "Group",
                    inst.group_name.unwrap_or_else(|| "Ungrouped".into()),
                    mono.clone(),
                    p,
                ))
                .child(prop_row("Playtime", playtime_str, mono, p)),
        )
}

fn render_quick_create_inspector(
    shell: &XcVoxelShell,
    mono: SharedString,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement {
    let p = shell.state.palette;

    div()
        .flex()
        .flex_col()
        .size_full()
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
                .child("Inspector"),
        )
        .child(
            div()
                .p(px(12.0))
                .border_b_1()
                .border_color(p.border_subtle)
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_muted)
                        .child("Quick create"),
                )
                .children(STARTER_PRESETS.iter().copied().map(|preset| {
                    let dot = parse_hsla(preset.accent_hex);
                    let mono_r = mono.clone();
                    div()
                        .id(SharedString::from(format!("insp-preset-{}", preset.id)))
                        .h(px(32.0))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .hover(move |s| s.bg(p.bg_elevated))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.create_instance_from_preset(preset);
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
                                .child(div().size(px(7.0)).rounded_full().bg(dot))
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(p.text_primary)
                                        .child(preset.name),
                                ),
                        )
                        .child(
                            div()
                                .font_family(mono_r)
                                .text_size(px(11.0))
                                .text_color(p.text_muted)
                                .child(preset.mc_version),
                        )
                })),
        )
        .child(
            div()
                .p(px(12.0))
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_muted)
                        .child("Actions"),
                )
                .child(inspector_action_row(
                    "insp-empty-discover",
                    IconName::Compass,
                    "Browse Discover stores",
                    false,
                    p,
                    cx.listener(|this, _, _, cx| {
                        this.state.navigate(NavTab::Discover);
                        cx.notify();
                    }),
                ))
                .child(inspector_action_row(
                    "insp-empty-stores",
                    IconName::Layers,
                    "Manage external stores",
                    false,
                    p,
                    cx.listener(|this, _, _, cx| {
                        this.state.navigate(NavTab::Stores);
                        cx.notify();
                    }),
                )),
        )
}

fn render_instance_emblem(
    mc_version: &str,
    accent: gpui_kit::Hsla,
    mono: SharedString,
    p: crate::theme_bridge::XcPalette,
) -> impl IntoElement {
    let font_px = if mc_version.len() >= 7 { 9.5 } else { 11.0 };
    div()
        .relative()
        .size(px(44.0))
        .rounded(px(6.0))
        .bg(p.bg_input)
        .border_1()
        .border_color(p.border_default)
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .font_family(mono)
                .text_size(px(font_px))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_primary)
                .child(mc_version.to_string()),
        )
        .child(div().absolute().bottom_0().left_0().right_0().h(px(3.0)).bg(accent))
}

fn inspector_action_row(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    danger: bool,
    p: crate::theme_bridge::XcPalette,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .h(px(30.0))
        .px(px(8.0))
        .rounded(px(6.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_size(px(12.0))
        .text_color(if danger { p.text_secondary } else { p.text_primary })
        .hover(move |s| {
            s.bg(p.bg_elevated).text_color(if danger { p.status_danger } else { p.text_primary })
        })
        .cursor_pointer()
        .on_click(on_click)
        .child(Icon::new(icon).size(px(14.0)).text_color(if danger {
            p.status_danger
        } else {
            p.text_secondary
        }))
        .child(label)
}

fn prop_row(
    key: &'static str,
    value: String,
    mono: SharedString,
    p: crate::theme_bridge::XcPalette,
) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(div().text_size(px(11.5)).text_color(p.text_muted).child(key))
        .child(
            div().font_family(mono).text_size(px(11.5)).text_color(p.text_secondary).child(value),
        )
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
