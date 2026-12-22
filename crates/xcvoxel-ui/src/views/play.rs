use std::collections::BTreeMap;

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::*;
use gpui_kit::{Context, FontWeight, SharedString, div, px};
use xcvoxel_core::{GraphicsBackend, InstanceRecord, LoaderKind};

use crate::shell::XcVoxelShell;
use crate::state::{STARTER_PRESETS, StarterPreset};
use crate::theme_bridge::parse_hsla;

/// Calm, spacious Library workspace combining Modrinth polish with Prism Launcher's clarity.
pub fn render_play(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> impl IntoElement {
    let p = shell.state.palette;
    let mono = cx.theme().mono_font_family.clone();

    let mut grouped: BTreeMap<String, Vec<InstanceRecord>> = BTreeMap::new();
    for inst in &shell.state.instances {
        let key = inst.group_name.clone().unwrap_or_else(|| "Instances".to_string());
        grouped.entry(key).or_default().push(inst.clone());
    }

    div()
        .flex()
        .size_full()
        .min_w_0()
        .min_h_0()
        // Center open canvas (ONE quiet top action bar + open grouped icons)
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                // Single minimal toolbar (only Add Instance, Import, Folders — calm & airy like Prism)
                .child(
                    div()
                        .w_full()
                        .h(px(38.0))
                        .px(px(14.0))
                        .border_b_1()
                        .border_color(p.border_subtle)
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .id("tb-add-instance")
                                        .h(px(26.0))
                                        .px(px(9.0))
                                        .rounded(px(5.0))
                                        .hover(move |s| {
                                            s.bg(p.bg_elevated).text_color(p.text_primary)
                                        })
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(p.text_primary)
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.state.create_quick_instance();
                                            cx.notify();
                                        }))
                                        .child(
                                            Icon::new(IconName::Plus)
                                                .size(px(14.0))
                                                .text_color(p.accent_aqua),
                                        )
                                        .child("Add Instance"),
                                )
                                .child(
                                    div()
                                        .id("tb-import")
                                        .h(px(26.0))
                                        .px(px(9.0))
                                        .rounded(px(5.0))
                                        .hover(move |s| {
                                            s.bg(p.bg_elevated).text_color(p.text_primary)
                                        })
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .text_size(px(12.0))
                                        .text_color(p.text_secondary)
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.state.status_text =
                                                "Import supports .mrpack, CurseForge, Prism, and Packwiz"
                                                    .to_string();
                                            cx.notify();
                                        }))
                                        .child(Icon::new(IconName::Download).size(px(14.0)))
                                        .child("Import"),
                                )
                                .child(
                                    div()
                                        .id("tb-folders")
                                        .h(px(26.0))
                                        .px(px(9.0))
                                        .rounded(px(5.0))
                                        .hover(move |s| {
                                            s.bg(p.bg_elevated).text_color(p.text_primary)
                                        })
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .text_size(px(12.0))
                                        .text_color(p.text_secondary)
                                        .cursor_pointer()
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Some(id) =
                                                this.state.selected_instance_id.clone()
                                            {
                                                this.state.open_instance_folder(&id);
                                            }
                                            cx.notify();
                                        }))
                                        .child(Icon::new(IconName::FolderOpen).size(px(14.0)))
                                        .child("Folders"),
                                ),
                        )
                        // Subtle Grid / List switch on right
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .id("tb-view-grid")
                                        .size(px(26.0))
                                        .rounded(px(5.0))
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
                                        .child(Icon::new(IconName::LayoutGrid).size(px(14.0))),
                                )
                                .child(
                                    div()
                                        .id("tb-view-list")
                                        .size(px(26.0))
                                        .rounded(px(5.0))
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
                                        .child(Icon::new(IconName::List).size(px(14.0))),
                                ),
                        ),
                )
                // Open, uncluttered instance canvas
                .child(
                    div()
                        .id("play-workspace-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p(px(16.0))
                        .child(if shell.state.instances.is_empty() {
                            render_empty_canvas(shell, mono.clone(), cx).into_any_element()
                        } else if shell.state.grid_view {
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(20.0))
                                .children(grouped.into_iter().map(|(group, items)| {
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
                                                        .flex_1()
                                                        .h(px(1.0))
                                                        .bg(p.border_subtle),
                                                ),
                                        )
                                        .child(
                                            div().flex().flex_wrap().gap(px(8.0)).children(
                                                items.iter().map(|inst| {
                                                    render_instance_icon_tile(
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
                            render_instance_list(shell, &shell.state.instances, mono.clone(), cx)
                                .into_any_element()
                        }),
                ),
        )
        // Slim, calm 204px Prism-style right action sidebar (no metadata table bloat!)
        .child(render_right_sidebar(shell, mono, cx))
}

fn render_empty_canvas(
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
        .py(px(64.0))
        .gap(px(16.0))
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_primary)
                        .child("No instances yet"),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(p.text_muted)
                        .child("Pick a version to create your first instance"),
                ),
        )
        .child(
            div().flex().gap(px(8.0)).children(
                STARTER_PRESETS
                    .iter()
                    .copied()
                    .map(|preset| render_starter_icon_tile(shell, preset, mono.clone(), cx)),
            ),
        )
}

fn render_starter_icon_tile(
    shell: &XcVoxelShell,
    preset: StarterPreset,
    mono: SharedString,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = shell.state.palette;
    let accent = parse_hsla(preset.accent_hex);

    div()
        .id(SharedString::from(format!("empty-preset-{}", preset.id)))
        .w(px(112.0))
        .py(px(12.0))
        .px(px(8.0))
        .rounded(px(8.0))
        .hover(move |s| s.bg(p.bg_surface))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.state.create_instance_from_preset(preset);
            cx.notify();
        }))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(8.0))
        .child(render_emblem(preset.mc_version, accent, 48.0, mono, p))
        .child(
            div().text_size(px(12.0)).text_color(p.text_primary).text_center().child(preset.name),
        )
}

/// Clean icon-first Prism/Modrinth hybrid instance tile: NO outer box clutter until hovered/selected!
fn render_instance_icon_tile(
    shell: &XcVoxelShell,
    inst: &InstanceRecord,
    mono: SharedString,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = shell.state.palette;
    let selected = shell.state.selected_instance_id.as_deref() == Some(inst.id.as_str());
    let accent = loader_accent(inst.loader);
    let inst_id = inst.id.clone();

    div()
        .id(SharedString::from(format!("tile-{}", inst.id)))
        .w(px(116.0))
        .py(px(10.0))
        .px(px(8.0))
        .rounded(px(8.0))
        .bg(if selected { p.bg_elevated } else { gpui_kit::transparent_black() })
        .hover(move |s| s.bg(if selected { p.bg_elevated } else { p.bg_surface }))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.state.selected_instance_id = Some(inst_id.clone());
            cx.notify();
        }))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(8.0))
        .child(div().relative().child(render_emblem(&inst.mc_version, accent, 48.0, mono, p)).when(
            selected,
            |el| {
                el.child(
                    div()
                        .absolute()
                        .top(px(-4.0))
                        .right(px(-4.0))
                        .size(px(18.0))
                        .rounded_full()
                        .bg(p.accent_aqua)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(p.text_on_accent)
                        .child(Icon::new(IconName::Play).size(px(10.0))),
                )
            },
        ))
        .child(
            div()
                .w_full()
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(4.0))
                .bg(if selected { p.accent_aqua } else { gpui_kit::transparent_black() })
                .text_size(px(12.0))
                .font_weight(if selected { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                .text_color(if selected { p.text_on_accent } else { p.text_primary })
                .text_center()
                .child(inst.name.clone()),
        )
}

/// Clean list view when toggled.
fn render_instance_list(
    shell: &XcVoxelShell,
    items: &[InstanceRecord],
    mono: SharedString,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement {
    let p = shell.state.palette;
    let row_h = px(shell.state.row_height_px());

    div().w_full().flex().flex_col().gap(px(2.0)).children(items.iter().map(|inst| {
        let selected = shell.state.selected_instance_id.as_deref() == Some(inst.id.as_str());
        let inst_id = inst.id.clone();
        let dot = loader_accent(inst.loader);
        let mono_r = mono.clone();

        div()
            .id(SharedString::from(format!("list-row-{}", inst.id)))
            .h(row_h)
            .px(px(10.0))
            .rounded(px(6.0))
            .bg(if selected { p.bg_elevated } else { gpui_kit::transparent_black() })
            .hover(move |s| s.bg(if selected { p.bg_elevated } else { p.bg_surface }))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.state.selected_instance_id = Some(inst_id.clone());
                cx.notify();
            }))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(div().size(px(8.0)).rounded_full().bg(dot))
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
                    .font_family(mono_r)
                    .text_size(px(11.5))
                    .text_color(p.text_muted)
                    .child(format!("{} · {}", inst.mc_version, inst.loader)),
            )
    }))
}

/// Slim 204px Prism-style right action sidebar: ONLY icon, name, Launch, and crisp actions.
fn render_right_sidebar(
    shell: &XcVoxelShell,
    mono: SharedString,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement {
    let p = shell.state.palette;

    div()
        .w(px(204.0))
        .h_full()
        .bg(p.bg_surface)
        .border_l_1()
        .border_color(p.border_subtle)
        .flex()
        .flex_col()
        .child(match shell.state.selected_instance().cloned() {
            Some(inst) => {
                let accent = loader_accent(inst.loader);
                let name_play = inst.name.clone();
                let id_folder = inst.id.clone();
                let id_gfx = inst.id.clone();
                let id_dup = inst.id.clone();
                let id_del = inst.id.clone();
                let gpu_label: &'static str = match inst.graphics_backend {
                    GraphicsBackend::Auto => "GPU: Auto",
                    GraphicsBackend::Vulkan => "GPU: Vulkan",
                    GraphicsBackend::OpenGl => "GPU: OpenGL",
                };

                div()
                    .flex()
                    .flex_col()
                    .p(px(12.0))
                    .gap(px(10.0))
                    // Centered emblem + name (exact calm Prism proportion)
                    .child(
                        div()
                            .py(px(10.0))
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(8.0))
                            .child(render_emblem(&inst.mc_version, accent, 56.0, mono, p))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.text_primary)
                                    .text_center()
                                    .child(inst.name),
                            ),
                    )
                    // Launch button
                    .child(
                        div()
                            .id("side-launch")
                            .w_full()
                            .h(px(32.0))
                            .rounded(px(6.0))
                            .bg(p.accent_aqua)
                            .hover(move |s| s.bg(p.accent_aqua_hover))
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(6.0))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.text_on_accent)
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state.status_text = format!("Prepared launch for {name_play}");
                                cx.notify();
                            }))
                            .child(Icon::new(IconName::Play).size(px(13.0)))
                            .child("Launch"),
                    )
                    .child(div().w_full().h(px(1.0)).bg(p.border_subtle))
                    // Quiet vertical action list (calm breathing space below)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(side_action(
                                "side-edit",
                                IconName::Wrench,
                                "Edit",
                                false,
                                p,
                                cx.listener(|this, _, _, cx| {
                                    this.state.status_text =
                                        "Instance editor ready in Phase 2".into();
                                    cx.notify();
                                }),
                            ))
                            .child(side_action(
                                "side-folder",
                                IconName::FolderOpen,
                                "Folder",
                                false,
                                p,
                                cx.listener(move |this, _, _, cx| {
                                    this.state.open_instance_folder(&id_folder);
                                    cx.notify();
                                }),
                            ))
                            .child(side_action(
                                "side-gpu",
                                IconName::Monitor,
                                gpu_label,
                                false,
                                p,
                                cx.listener(move |this, _, _, cx| {
                                    this.state.cycle_instance_graphics(&id_gfx);
                                    cx.notify();
                                }),
                            ))
                            .child(side_action(
                                "side-export",
                                IconName::Archive,
                                "Export",
                                false,
                                p,
                                cx.listener(|this, _, _, cx| {
                                    this.state.status_text =
                                        "Export (.mrpack, Prism) ready in Phase 5".into();
                                    cx.notify();
                                }),
                            ))
                            .child(side_action(
                                "side-copy",
                                IconName::Copy,
                                "Copy",
                                false,
                                p,
                                cx.listener(move |this, _, _, cx| {
                                    this.state.duplicate_instance(&id_dup);
                                    cx.notify();
                                }),
                            ))
                            .child(side_action(
                                "side-delete",
                                IconName::Trash,
                                "Delete",
                                true,
                                p,
                                cx.listener(move |this, _, _, cx| {
                                    this.state.delete_instance(&id_del);
                                    cx.notify();
                                }),
                            )),
                    )
                    .into_any_element()
            }
            None => div()
                .p(px(16.0))
                .text_size(px(12.0))
                .text_color(p.text_muted)
                .child("Select an instance to launch or edit")
                .into_any_element(),
        })
}

fn render_emblem(
    mc_version: &str,
    accent: gpui_kit::Hsla,
    size_px: f32,
    mono: SharedString,
    p: crate::theme_bridge::XcPalette,
) -> impl IntoElement {
    let base_ver = mc_version.split('-').next().unwrap_or(mc_version);
    let suffix = mc_version.split_once('-').map(|(_, tail)| tail);
    let font_px = if base_ver.len() >= 7 { 9.5 } else { 11.5 };
    div()
        .relative()
        .size(px(size_px))
        .rounded(px(8.0))
        .bg(p.bg_elevated)
        .border_1()
        .border_color(p.border_default)
        .overflow_hidden()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .child(
            div()
                .font_family(mono.clone())
                .text_size(px(font_px))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_primary)
                .child(base_ver.to_string()),
        )
        .when_some(suffix, |el, s| {
            el.child(
                div()
                    .font_family(mono)
                    .text_size(px(8.5))
                    .text_color(p.text_muted)
                    .child(s.replace('-', "")),
            )
        })
        .child(div().absolute().bottom_0().left_0().right_0().h(px(3.0)).bg(accent))
}

fn side_action(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    danger: bool,
    p: crate::theme_bridge::XcPalette,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .h(px(28.0))
        .px(px(8.0))
        .rounded(px(5.0))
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
