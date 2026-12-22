use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::{Context, SharedString, div, linear_color_stop, linear_gradient, px};
use xcvoxel_core::{GraphicsBackend, InstanceRecord, LoaderKind, McVersion};

use crate::shell::XcVoxelShell;

pub fn render_play(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> impl IntoElement {
    let p = shell.state.palette;
    let scale = shell.state.density_scale();
    let pad = px(22.0 * scale);
    let gap = px(14.0 * scale);

    let title = SharedString::from(shell.state.t("play.title").to_string());
    let new_label = SharedString::from(shell.state.t("play.new_instance").to_string());
    let import_label = SharedString::from(shell.state.t("play.import").to_string());
    let jump_in_label = SharedString::from(shell.state.t("play.jump_in").to_string());
    let all_label = SharedString::from(shell.state.t("play.all_instances").to_string());
    let empty_label = SharedString::from(shell.state.t("play.empty").to_string());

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

    div()
        .flex()
        .flex_col()
        .size_full()
        .p(pad)
        .gap(gap)
        // Header row
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_4()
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
                            div()
                                .text_size(px(12.5 * scale))
                                .text_color(p.text_secondary)
                                .child(format!(
                                    "{} instances • SQLite WAL • Ready for MC 26.4 & legacy",
                                    shell.state.instances.len()
                                )),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            div()
                                .id("btn-toggle-view")
                                .flex()
                                .items_center()
                                .gap_1()
                                .px(px(10.0))
                                .py(px(7.0))
                                .rounded(px(p.radius_sm))
                                .bg(p.bg_surface)
                                .border_1()
                                .border_color(p.border_default)
                                .text_color(p.text_secondary)
                                .text_size(px(12.0))
                                .cursor_pointer()
                                .hover(move |s| s.bg(p.bg_elevated).text_color(p.text_primary))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.grid_view = !this.state.grid_view;
                                    cx.notify();
                                }))
                                .child(
                                    Icon::new(if shell.state.grid_view {
                                        IconName::LayoutGrid
                                    } else {
                                        IconName::List
                                    })
                                    .size(px(14.0)),
                                )
                                .child(if shell.state.grid_view { "Grid" } else { "List" }),
                        )
                        .child(
                            div()
                                .id("btn-import-pack")
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .px(px(12.0))
                                .py(px(7.0))
                                .rounded(px(p.radius_sm))
                                .bg(p.bg_surface)
                                .border_1()
                                .border_color(p.border_default)
                                .text_color(p.text_primary)
                                .text_size(px(12.5))
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                .cursor_pointer()
                                .hover(move |s| s.bg(p.bg_elevated).border_color(p.border_strong))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.status_banner = Some(
                                        "Pack importer (.mrpack, CurseForge, Prism, Packwiz) arrives in Phase 5."
                                            .to_string(),
                                    );
                                    cx.notify();
                                }))
                                .child(Icon::new(IconName::Download).size(px(14.0)))
                                .child(import_label),
                        )
                        .child(
                            div()
                                .id("btn-new-instance")
                                .flex()
                                .items_center()
                                .gap_1p5()
                                .px(px(14.0))
                                .py(px(7.0))
                                .rounded(px(p.radius_sm))
                                .bg(linear_gradient(
                                    135.0,
                                    linear_color_stop(p.accent_aqua, 0.0),
                                    linear_color_stop(p.accent_blue, 1.0),
                                ))
                                .text_color(p.text_on_accent)
                                .text_size(px(12.5))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.create_quick_instance();
                                    cx.notify();
                                }))
                                .child(Icon::new(IconName::Plus).size(px(14.0)))
                                .child(new_label),
                        ),
                ),
        )
        // Jump In section (if instances exist)
        .when(!jump_in.is_empty(), |el| {
            el.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(12.0 * scale))
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .text_color(p.text_secondary)
                            .child(jump_in_label),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(gap)
                            .children(
                                jump_in
                                    .iter()
                                    .map(|inst| render_jump_card(shell, inst, cx)),
                            ),
                    ),
            )
        })
        // Filter chips + section label
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .pt_2()
                .child(
                    div()
                        .text_size(px(12.0 * scale))
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(p.text_secondary)
                        .child(all_label),
                )
                .child(div().flex().items_center().gap_1p5().children(filters.iter().map(
                    |&(loader, label)| {
                        let active = shell.state.loader_filter == loader;
                        let id = SharedString::from(format!("filter-{label}"));
                        div()
                            .id(id)
                            .px(px(10.0))
                            .py(px(4.0))
                            .rounded(px(999.0))
                            .text_size(px(11.5))
                            .font_weight(if active {
                                gpui_kit::FontWeight::SEMIBOLD
                            } else {
                                gpui_kit::FontWeight::NORMAL
                            })
                            .bg(if active { p.accent_aqua_soft } else { p.bg_surface })
                            .border_1()
                            .border_color(if active { p.accent_aqua } else { p.border_subtle })
                            .text_color(if active { p.accent_aqua } else { p.text_secondary })
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state.loader_filter = loader;
                                cx.notify();
                            }))
                            .child(label)
                    },
                ))),
        )
        // Instance list/grid or empty state
        .child(if filtered.is_empty() {
            div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_3()
                .py(px(56.0))
                .px_6()
                .rounded(px(p.radius_lg))
                .bg(p.bg_surface)
                .border_1()
                .border_color(p.border_subtle)
                .child(
                    div()
                        .size(px(48.0))
                        .rounded(px(p.radius_md))
                        .bg(p.accent_aqua_soft)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(p.accent_aqua)
                        .child(Icon::new(IconName::Boxes).size(px(24.0))),
                )
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .text_color(p.text_primary)
                        .child(empty_label),
                )
                .child(
                    div()
                        .id("btn-empty-create")
                        .px(px(14.0))
                        .py(px(8.0))
                        .rounded(px(p.radius_sm))
                        .bg(p.accent_aqua)
                        .text_color(p.text_on_accent)
                        .text_size(px(12.5))
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.create_quick_instance();
                            cx.notify();
                        }))
                        .child("Create Sample Instance"),
                )
                .into_any_element()
        } else if shell.state.grid_view {
            div()
                .flex()
                .flex_wrap()
                .gap(gap)
                .children(filtered.iter().map(|inst| render_instance_card(shell, inst, cx)))
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .children(filtered.iter().map(|inst| render_instance_row(shell, inst, cx)))
                .into_any_element()
        })
}

fn render_jump_card(
    shell: &XcVoxelShell,
    inst: &InstanceRecord,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = shell.state.palette;
    let id_clone = inst.id.clone();
    let name_clone = inst.name.clone();
    let play_label = SharedString::from(shell.state.t("play.launch").to_string());
    let parsed_ver: Option<McVersion> = inst.mc_version.parse().ok();
    let java_tag = parsed_ver
        .as_ref()
        .map(|v| format!("Java {}", v.recommended_java_major()))
        .unwrap_or_else(|| "Java 21".to_string());

    div()
        .w(px(290.0))
        .p(px(14.0))
        .rounded(px(p.radius_md))
        .bg(p.bg_surface)
        .border_1()
        .border_color(p.border_default)
        .hover(move |s| s.bg(p.bg_elevated).border_color(p.border_strong))
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(
                    div()
                        .size(px(42.0))
                        .rounded(px(p.radius_sm))
                        .bg(p.accent_aqua_soft)
                        .border_1()
                        .border_color(p.accent_aqua)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(p.accent_aqua)
                        .child(Icon::new(IconName::Box).size(px(20.0))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .overflow_hidden()
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .text_color(p.text_primary)
                                .child(inst.name.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(p.text_secondary)
                                .child(format!(
                                    "MC {} • {} • {}",
                                    inst.mc_version, inst.loader, java_tag
                                )),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(render_graphics_pill(shell, inst.graphics_backend))
                .child(
                    div()
                        .id(SharedString::from(format!("jump-play-{}", inst.id)))
                        .flex()
                        .items_center()
                        .gap_1()
                        .px(px(12.0))
                        .py(px(5.0))
                        .rounded(px(p.radius_sm))
                        .bg(p.status_play)
                        .hover(move |s| s.bg(p.status_play_hover))
                        .text_color(p.text_on_accent)
                        .text_size(px(12.0))
                        .font_weight(gpui_kit::FontWeight::BOLD)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.status_banner = Some(format!(
                                "Launch pipeline for \"{name_clone}\" ({id_clone}) connects in Phase 1."
                            ));
                            cx.notify();
                        }))
                        .child(Icon::new(IconName::Play).size(px(12.0)))
                        .child(play_label),
                ),
        )
}

fn render_instance_card(
    shell: &XcVoxelShell,
    inst: &InstanceRecord,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = shell.state.palette;
    let id_pin = inst.id.clone();
    let id_del = inst.id.clone();
    let is_pinned = inst.pinned;

    div()
        .w(px(236.0))
        .p(px(14.0))
        .rounded(px(p.radius_md))
        .bg(p.bg_surface)
        .border_1()
        .border_color(p.border_subtle)
        .hover(move |s| s.bg(p.bg_elevated).border_color(p.border_strong))
        .flex()
        .flex_col()
        .gap_3()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .bg(p.bg_input)
                        .text_size(px(10.5))
                        .text_color(p.accent_aqua)
                        .child(inst.loader.display_name()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .id(SharedString::from(format!("pin-{}", inst.id)))
                                .p(px(4.0))
                                .rounded(px(4.0))
                                .text_color(if is_pinned { p.accent_aqua } else { p.text_muted })
                                .hover(move |s| s.bg(p.bg_input).text_color(p.text_primary))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.state.toggle_instance_pin(&id_pin, !is_pinned);
                                    cx.notify();
                                }))
                                .child(Icon::new(IconName::Pin).size(px(13.0))),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("del-{}", inst.id)))
                                .p(px(4.0))
                                .rounded(px(4.0))
                                .text_color(p.text_muted)
                                .hover(move |s| s.bg(p.bg_input).text_color(p.status_danger))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.state.delete_instance(&id_del);
                                    cx.notify();
                                }))
                                .child(Icon::new(IconName::Trash).size(px(13.0))),
                        ),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .child(inst.name.clone()),
                )
                .child(div().text_size(px(11.5)).text_color(p.text_secondary).child(format!(
                    "Minecraft {}{}",
                    inst.mc_version,
                    inst.loader_version.as_deref().map(|v| format!(" • {v}")).unwrap_or_default()
                ))),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .pt_1()
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(p.text_muted)
                        .child(inst.group_name.clone().unwrap_or_else(|| "Ungrouped".into())),
                )
                .child(render_graphics_pill(shell, inst.graphics_backend)),
        )
}

fn render_instance_row(
    shell: &XcVoxelShell,
    inst: &InstanceRecord,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = shell.state.palette;
    let id_del = inst.id.clone();

    div()
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(p.radius_sm))
        .bg(p.bg_surface)
        .border_1()
        .border_color(p.border_subtle)
        .hover(move |s| s.bg(p.bg_elevated).border_color(p.border_default))
        .flex()
        .items_center()
        .justify_between()
        .child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .child(Icon::new(IconName::Box).size(px(16.0)).text_color(p.accent_aqua))
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .child(inst.name.clone()),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(p.text_secondary)
                        .child(format!("MC {} • {}", inst.mc_version, inst.loader)),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(render_graphics_pill(shell, inst.graphics_backend))
                .child(
                    div()
                        .id(SharedString::from(format!("row-del-{}", inst.id)))
                        .p(px(5.0))
                        .rounded(px(4.0))
                        .text_color(p.text_muted)
                        .hover(move |s| s.bg(p.bg_input).text_color(p.status_danger))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.delete_instance(&id_del);
                            cx.notify();
                        }))
                        .child(Icon::new(IconName::Trash).size(px(13.0))),
                ),
        )
}

fn render_graphics_pill(
    shell: &XcVoxelShell,
    backend: GraphicsBackend,
) -> impl IntoElement + use<> {
    let p = shell.state.palette;
    let (text, color) = match backend {
        GraphicsBackend::Auto => ("Auto GPU", p.text_muted),
        GraphicsBackend::Vulkan => ("Vulkan", p.accent_aqua),
        GraphicsBackend::OpenGl => ("OpenGL", p.status_warn),
    };
    div()
        .px(px(7.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .bg(p.bg_input)
        .text_size(px(10.5))
        .text_color(color)
        .child(text)
}
