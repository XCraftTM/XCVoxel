use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::*;
use gpui_kit::{ClipboardItem, Context, FontWeight, SharedString, Window, div, px, relative};
use xcvoxel_core::{
    BUNDLED_INSTANCE_ICONS, GraphicsBackend, InstanceGroupRecord, InstanceRecord, LoaderKind,
};
use xcvoxel_launch::LogStream;

use crate::assets::render_instance_icon;
use crate::shell::XcVoxelShell;
use crate::state::{STARTER_PRESETS, SidebarMode, StarterPreset};
use crate::theme_bridge::XcPalette;

// -----------------------------------------------------------------------------
// Drag & Drop Payloads + Ghost Previews
// -----------------------------------------------------------------------------

#[derive(Clone)]
struct DraggedInstance {
    id: String,
    name: String,
    icon_key: String,
    loader: LoaderKind,
    palette: XcPalette,
}

impl Render for DraggedInstance {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        div()
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(8.0))
            .bg(p.bg_elevated)
            .border_1()
            .border_color(p.accent_aqua)
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(render_instance_icon(&self.icon_key, self.loader, 24.0))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_primary)
                    .child(self.name.clone()),
            )
    }
}

#[derive(Clone)]
struct DraggedGroup {
    name: String,
    palette: XcPalette,
}

impl Render for DraggedGroup {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        div()
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(6.0))
            .bg(p.bg_elevated)
            .border_1()
            .border_color(p.accent_aqua)
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(Icon::new(IconName::GripVertical).size(px(13.0)).text_color(p.accent_aqua))
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.text_primary)
                    .child(self.name.clone()),
            )
    }
}

// -----------------------------------------------------------------------------
// Main Library View (Drag & Drop Categories + Profiles + Live Launch & Console)
// -----------------------------------------------------------------------------

/// Calm, spacious Library workspace combining Modrinth polish with Prism Launcher's clarity.
pub fn render_play(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> impl IntoElement {
    let p = shell.state.palette;
    let mono = cx.theme().mono_font_family.clone();

    if let Some(log_inst_id) = shell.state.viewing_logs_instance_id.clone() {
        return render_instance_logs(shell, &log_inst_id, mono, cx).into_any_element();
    }

    div()
        .flex()
        .size_full()
        .min_w_0()
        .min_h_0()
        // Center open canvas
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .min_h_0()
                // Single minimal toolbar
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
                                        .bg(if shell.state.sidebar_mode
                                            == SidebarMode::CreateInstance
                                        {
                                            p.bg_elevated
                                        } else {
                                            gpui_kit::transparent_black()
                                        })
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
                                            this.state.sidebar_mode = SidebarMode::CreateInstance;
                                            if this.state.mojang_manifest.is_none() {
                                                this.state.manifest_loading = true;
                                                this.runtime.fetch_mojang_manifest();
                                            }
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
                                        .id("tb-add-group")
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
                                            this.state.create_new_group();
                                            cx.notify();
                                        }))
                                        .child(Icon::new(IconName::FolderPlus).size(px(14.0)))
                                        .child("New Group"),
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
                // Open instance canvas with draggable categories and profiles
                .child(
                    div()
                        .id("play-workspace-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .p(px(16.0))
                        .child(if shell.state.instances.is_empty() && shell.state.groups.is_empty() {
                            render_empty_canvas(shell, cx).into_any_element()
                        } else {
                            let groups: Vec<InstanceGroupRecord> = shell.state.groups.clone();
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(18.0))
                                .children(groups.into_iter().map(|group| {
                                    render_category_section(shell, group, mono.clone(), cx)
                                }))
                                .child(
                                    div()
                                        .id("group-drop-end")
                                        .w_full()
                                        .h(px(28.0))
                                        .rounded(px(6.0))
                                        .drag_over::<DraggedGroup>(move |style, _, _, _| {
                                            style.border_t_2().border_color(p.accent_aqua)
                                        })
                                        .on_drop(cx.listener(
                                            |this, dragged: &DraggedGroup, _, cx| {
                                                this.state.move_group_to_end(&dragged.name);
                                                cx.notify();
                                            },
                                        )),
                                )
                                .into_any_element()
                        }),
                ),
        )
        // Slim right action sidebar (actions, icon picker, group picker, or version creator)
        .child(render_right_sidebar(shell, mono, cx))
        .into_any_element()
}

// -----------------------------------------------------------------------------
// Live Game Console / Logs View (with Crash Hints + 1-Click OpenGL Recovery)
// -----------------------------------------------------------------------------

fn render_instance_logs(
    shell: &XcVoxelShell,
    inst_id: &str,
    mono: SharedString,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement {
    let p = shell.state.palette;
    let inst = shell.state.instances.iter().find(|i| i.id == inst_id).cloned();
    let run = shell.state.instance_runs.get(inst_id).cloned();
    let is_running = run.as_ref().is_some_and(|r| r.is_running_process());

    let title = inst
        .as_ref()
        .map(|i| format!("{} — Logs", i.name))
        .unwrap_or_else(|| "Instance Logs".to_string());
    let status_badge = match &run {
        Some(r) if r.is_running_process() => match r.pid {
            Some(pid) => format!("Running (PID {pid})"),
            None => "Running".to_string(),
        },
        Some(r) if r.error.is_some() => "Launch failed".to_string(),
        Some(r) => match r.exit_code {
            Some(code) => format!("Exited ({code})"),
            None => r.stage.label().to_string(),
        },
        None => "Idle".to_string(),
    };

    let inst_id_kill = inst_id.to_string();
    let inst_id_clear = inst_id.to_string();
    let inst_id_opengl = inst_id.to_string();
    let all_log_text: String = run
        .as_ref()
        .map(|r| r.logs.iter().map(|(_, line)| line.as_str()).collect::<Vec<_>>().join("\n"))
        .unwrap_or_default();

    div()
        .flex()
        .flex_col()
        .size_full()
        .min_w_0()
        .min_h_0()
        // Console top toolbar
        .child(
            div()
                .h(px(40.0))
                .px(px(14.0))
                .bg(p.bg_surface)
                .border_b_1()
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
                                .id("logs-back")
                                .h(px(26.0))
                                .px(px(8.0))
                                .rounded(px(5.0))
                                .hover(move |s| s.bg(p.bg_elevated))
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .text_size(px(12.0))
                                .text_color(p.text_secondary)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.state.viewing_logs_instance_id = None;
                                    cx.notify();
                                }))
                                .child(Icon::new(IconName::ArrowLeft).size(px(13.0)))
                                .child("Library"),
                        )
                        .when_some(inst, |el, i| {
                            el.child(render_instance_icon(&i.icon_key, i.loader, 20.0))
                        })
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(title),
                        )
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded(px(4.0))
                                .bg(p.bg_elevated)
                                .font_family(mono.clone())
                                .text_size(px(11.0))
                                .text_color(if is_running {
                                    p.status_play
                                } else {
                                    p.text_secondary
                                })
                                .child(status_badge),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when(is_running, |el| {
                            el.child(
                                div()
                                    .id("logs-kill-btn")
                                    .h(px(26.0))
                                    .px(px(10.0))
                                    .rounded(px(5.0))
                                    .bg(p.bg_elevated)
                                    .border_1()
                                    .border_color(p.status_danger)
                                    .flex()
                                    .items_center()
                                    .gap(px(5.0))
                                    .text_size(px(12.0))
                                    .text_color(p.status_danger)
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.runtime.kill_instance(&inst_id_kill);
                                        cx.notify();
                                    }))
                                    .child(Icon::new(IconName::Square).size(px(11.0)))
                                    .child("Kill"),
                            )
                        })
                        .child(
                            div()
                                .id("logs-copy-btn")
                                .h(px(26.0))
                                .px(px(10.0))
                                .rounded(px(5.0))
                                .bg(p.bg_elevated)
                                .border_1()
                                .border_color(p.border_subtle)
                                .hover(move |s| s.border_color(p.border_strong))
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .text_size(px(12.0))
                                .text_color(p.text_primary)
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(
                                        all_log_text.clone(),
                                    ));
                                    this.state.status_text = "Copied logs to clipboard".into();
                                    cx.notify();
                                }))
                                .child(Icon::new(IconName::Copy).size(px(12.0)))
                                .child("Copy"),
                        )
                        .child(
                            div()
                                .id("logs-clear-btn")
                                .h(px(26.0))
                                .px(px(8.0))
                                .rounded(px(5.0))
                                .hover(move |s| s.bg(p.bg_elevated))
                                .flex()
                                .items_center()
                                .text_size(px(12.0))
                                .text_color(p.text_muted)
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(r) =
                                        this.state.instance_runs.get_mut(&inst_id_clear)
                                    {
                                        r.logs.clear();
                                    }
                                    cx.notify();
                                }))
                                .child("Clear"),
                        ),
                ),
        )
        // Optional crash hint bar (e.g. Vulkan driver crash -> 1-click OpenGL fallback)
        .when_some(run.as_ref().and_then(|r| r.crash_hint.clone()), |el, hint| {
            el.child(
                div()
                    .px(px(16.0))
                    .py(px(10.0))
                    .bg(p.bg_elevated)
                    .border_b_1()
                    .border_color(p.status_warn)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.status_warn)
                                    .child(hint.title),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(p.text_secondary)
                                    .child(hint.detail),
                            ),
                    )
                    .when(hint.suggest_opengl_fallback, |bar| {
                        bar.child(
                            div()
                                .id("crash-switch-opengl")
                                .h(px(28.0))
                                .px(px(12.0))
                                .rounded(px(5.0))
                                .bg(p.accent_aqua)
                                .hover(move |s| s.bg(p.accent_aqua_hover))
                                .flex()
                                .items_center()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_on_accent)
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.state.set_instance_graphics(
                                        &inst_id_opengl,
                                        GraphicsBackend::OpenGl,
                                    );
                                    this.start_instance_launch(&inst_id_opengl, cx);
                                }))
                                .child("Switch to OpenGL & Relaunch"),
                        )
                    }),
            )
        })
        // Monospace log stream
        .child(
            div()
                .id("logs-scroll-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .bg(p.bg_void)
                .p(px(12.0))
                .font_family(mono)
                .text_size(px(11.5))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .children(run.map(|r| r.logs).unwrap_or_default().into_iter().enumerate().map(
                    |(idx, (stream, line))| {
                        let color = match stream {
                            LogStream::Stdout => p.text_primary,
                            LogStream::Stderr => p.status_danger,
                            LogStream::Launcher => p.accent_aqua,
                        };
                        div()
                            .id(SharedString::from(format!("log-line-{idx}")))
                            .text_color(color)
                            .child(line)
                    },
                )),
        )
}

fn render_category_section(
    shell: &XcVoxelShell,
    group: InstanceGroupRecord,
    mono: SharedString,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = shell.state.palette;
    let group_name = group.name.clone();
    let group_name_toggle = group.name.clone();
    let group_name_drop_group = group.name.clone();
    let group_name_drop_inst_hdr = group.name.clone();
    let group_name_drop_inst_body = group.name.clone();

    let items: Vec<InstanceRecord> =
        shell.state.instances.iter().filter(|i| i.group_name == group.name).cloned().collect();

    let drag_group_payload = DraggedGroup { name: group.name.clone(), palette: p };

    div()
        .id(SharedString::from(format!("group-sec-{}", group.name)))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .rounded(px(8.0))
        .drag_over::<DraggedGroup>(move |style, _, _, _| {
            style.border_t_2().border_color(p.accent_aqua)
        })
        .on_drop(cx.listener(move |this, dragged: &DraggedGroup, _, cx| {
            this.state.move_group_before(&dragged.name, &group_name_drop_group);
            cx.notify();
        }))
        .child(
            div()
                .id(SharedString::from(format!("group-hdr-{}", group.name)))
                .h(px(26.0))
                .px(px(4.0))
                .rounded(px(5.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .cursor_grab()
                .hover(move |s| s.bg(p.bg_surface))
                .on_drag(drag_group_payload, |drag, _, _, cx| cx.new(|_| drag.clone()))
                .drag_over::<DraggedInstance>(move |style, _, _, _| {
                    style.bg(p.accent_aqua_soft).border_1().border_color(p.accent_aqua)
                })
                .on_drop(cx.listener(move |this, dragged: &DraggedInstance, _, cx| {
                    this.state.move_instance(&dragged.id, &group_name_drop_inst_hdr, None);
                    cx.notify();
                }))
                .child(
                    div()
                        .id(SharedString::from(format!("group-collapse-{}", group.name)))
                        .size(px(20.0))
                        .rounded(px(4.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(p.text_muted)
                        .hover(move |s| s.text_color(p.text_primary))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.toggle_group_collapsed(&group_name_toggle);
                            cx.notify();
                        }))
                        .child(
                            Icon::new(if group.collapsed {
                                IconName::ChevronRight
                            } else {
                                IconName::ChevronDown
                            })
                            .size(px(14.0)),
                        ),
                )
                .child(Icon::new(IconName::GripVertical).size(px(12.0)).text_color(p.text_muted))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_secondary)
                        .child(group_name),
                )
                .child(div().flex_1().h(px(1.0)).ml(px(4.0)).bg(p.border_subtle)),
        )
        .when(!group.collapsed, |el| {
            el.child(
                div()
                    .id(SharedString::from(format!("group-body-{}", group.name)))
                    .min_h(px(44.0))
                    .rounded(px(8.0))
                    .p(px(2.0))
                    .drag_over::<DraggedInstance>(move |style, _, _, _| {
                        style.bg(p.accent_aqua_soft).border_1().border_color(p.accent_aqua)
                    })
                    .on_drop(cx.listener(move |this, dragged: &DraggedInstance, _, cx| {
                        this.state.move_instance(&dragged.id, &group_name_drop_inst_body, None);
                        cx.notify();
                    }))
                    .child(if items.is_empty() {
                        div()
                            .h(px(44.0))
                            .px(px(12.0))
                            .rounded(px(6.0))
                            .border_1()
                            .border_color(p.border_subtle)
                            .flex()
                            .items_center()
                            .text_size(px(11.5))
                            .text_color(p.text_muted)
                            .child("Drop profiles here")
                            .into_any_element()
                    } else if shell.state.grid_view {
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.0))
                            .children(
                                items.iter().map(|inst| render_instance_icon_tile(shell, inst, cx)),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .children(items.iter().map(|inst| {
                                render_instance_list_row(shell, inst, mono.clone(), cx)
                            }))
                            .into_any_element()
                    }),
            )
        })
}

fn render_empty_canvas(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> impl IntoElement {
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
                        .child("Pick a starter profile or click Add Instance"),
                ),
        )
        .child(
            div().flex().gap(px(10.0)).children(
                STARTER_PRESETS
                    .iter()
                    .copied()
                    .map(|preset| render_starter_icon_tile(shell, preset, cx)),
            ),
        )
}

fn render_starter_icon_tile(
    shell: &XcVoxelShell,
    preset: StarterPreset,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = shell.state.palette;

    div()
        .id(SharedString::from(format!("empty-preset-{}", preset.id)))
        .w(px(116.0))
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
        .child(render_instance_icon(preset.loader.default_icon_key(), preset.loader, 48.0))
        .child(
            div().text_size(px(12.0)).text_color(p.text_primary).text_center().child(preset.name),
        )
}

/// Clean icon-first Prism/Modrinth hybrid instance tile supporting native drag & drop.
fn render_instance_icon_tile(
    shell: &XcVoxelShell,
    inst: &InstanceRecord,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = shell.state.palette;
    let selected = shell.state.selected_instance_id.as_deref() == Some(inst.id.as_str());
    let is_running =
        shell.state.instance_runs.get(&inst.id).is_some_and(|r| r.is_running_process());
    let inst_id_click = inst.id.clone();
    let inst_id_drop = inst.id.clone();
    let inst_group_drop = inst.group_name.clone();

    let drag_payload = DraggedInstance {
        id: inst.id.clone(),
        name: inst.name.clone(),
        icon_key: inst.icon_key.clone(),
        loader: inst.loader,
        palette: p,
    };

    div()
        .id(SharedString::from(format!("tile-{}", inst.id)))
        .w(px(112.0))
        .py(px(10.0))
        .px(px(8.0))
        .rounded(px(8.0))
        .bg(if selected { p.bg_elevated } else { gpui_kit::transparent_black() })
        .hover(move |s| s.bg(if selected { p.bg_elevated } else { p.bg_surface }))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.state.select_instance(inst_id_click.clone());
            cx.notify();
        }))
        .on_drag(drag_payload, |drag, _, _, cx| cx.new(|_| drag.clone()))
        .drag_over::<DraggedInstance>(move |style, _, _, _| {
            style.border_l_2().border_color(p.accent_aqua).bg(p.bg_elevated)
        })
        .on_drop(cx.listener(move |this, dragged: &DraggedInstance, _, cx| {
            this.state.move_instance(&dragged.id, &inst_group_drop, Some(&inst_id_drop));
            cx.notify();
        }))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .relative()
                .size(px(48.0))
                .flex()
                .items_center()
                .justify_center()
                .child(render_instance_icon(&inst.icon_key, inst.loader, 48.0))
                .when(is_running || selected, |el| {
                    el.child(
                        div()
                            .absolute()
                            .top(px(-4.0))
                            .right(px(-6.0))
                            .size(px(18.0))
                            .rounded_full()
                            .bg(if is_running { p.status_play } else { p.accent_aqua })
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(p.text_on_accent)
                            .child(Icon::new(IconName::Play).size(px(10.0))),
                    )
                }),
        )
        .child(
            div()
                .w_full()
                .px(px(5.0))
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

fn render_instance_list_row(
    shell: &XcVoxelShell,
    inst: &InstanceRecord,
    mono: SharedString,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = shell.state.palette;
    let selected = shell.state.selected_instance_id.as_deref() == Some(inst.id.as_str());
    let is_running =
        shell.state.instance_runs.get(&inst.id).is_some_and(|r| r.is_running_process());
    let row_h = px(shell.state.row_height_px());
    let inst_id_click = inst.id.clone();
    let inst_id_drop = inst.id.clone();
    let inst_group_drop = inst.group_name.clone();

    let drag_payload = DraggedInstance {
        id: inst.id.clone(),
        name: inst.name.clone(),
        icon_key: inst.icon_key.clone(),
        loader: inst.loader,
        palette: p,
    };

    div()
        .id(SharedString::from(format!("list-row-{}", inst.id)))
        .h(row_h)
        .px(px(10.0))
        .rounded(px(6.0))
        .bg(if selected { p.bg_elevated } else { gpui_kit::transparent_black() })
        .hover(move |s| s.bg(if selected { p.bg_elevated } else { p.bg_surface }))
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| {
            this.state.select_instance(inst_id_click.clone());
            cx.notify();
        }))
        .on_drag(drag_payload, |drag, _, _, cx| cx.new(|_| drag.clone()))
        .drag_over::<DraggedInstance>(move |style, _, _, _| {
            style.border_t_2().border_color(p.accent_aqua)
        })
        .on_drop(cx.listener(move |this, dragged: &DraggedInstance, _, cx| {
            this.state.move_instance(&dragged.id, &inst_group_drop, Some(&inst_id_drop));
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
                .child(render_instance_icon(&inst.icon_key, inst.loader, 22.0))
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(if selected { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                        .text_color(if selected { p.accent_aqua } else { p.text_primary })
                        .child(inst.name.clone()),
                )
                .when(is_running, |el| {
                    el.child(div().size(px(6.0)).rounded_full().bg(p.status_play))
                }),
        )
        .child(
            div()
                .font_family(mono)
                .text_size(px(11.5))
                .text_color(p.text_muted)
                .child(format!("{} · {}", inst.mc_version, inst.loader)),
        )
}

/// Slim right action sidebar (actions, icon picker, group picker, or New Vanilla Instance creator).
fn render_right_sidebar(
    shell: &XcVoxelShell,
    mono: SharedString,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement {
    let p = shell.state.palette;
    let width =
        if shell.state.sidebar_mode == SidebarMode::CreateInstance { px(256.0) } else { px(208.0) };

    div()
        .w(width)
        .h_full()
        .bg(p.bg_surface)
        .border_l_1()
        .border_color(p.border_subtle)
        .flex()
        .flex_col()
        .child(if shell.state.sidebar_mode == SidebarMode::CreateInstance {
            render_sidebar_create_instance(shell, mono, cx).into_any_element()
        } else {
            match shell.state.selected_instance().cloned() {
                Some(inst) => match shell.state.sidebar_mode {
                    SidebarMode::Actions => {
                        render_sidebar_actions(shell, inst, cx).into_any_element()
                    }
                    SidebarMode::IconPicker => {
                        render_sidebar_icon_picker(shell, inst, cx).into_any_element()
                    }
                    SidebarMode::GroupPicker => {
                        render_sidebar_group_picker(shell, inst, cx).into_any_element()
                    }
                    SidebarMode::CreateInstance => unreachable!(),
                },
                None => div()
                    .p(px(16.0))
                    .text_size(px(12.0))
                    .text_color(p.text_muted)
                    .child("Select an instance to launch or edit")
                    .into_any_element(),
            }
        })
}

fn render_sidebar_actions(
    shell: &XcVoxelShell,
    inst: InstanceRecord,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement {
    let p = shell.state.palette;
    let run = shell.state.instance_runs.get(&inst.id).cloned();
    let is_active = run.as_ref().is_some_and(|r| r.is_active());
    let is_running = run.as_ref().is_some_and(|r| r.is_running_process());
    let has_logs = run.as_ref().is_some_and(|r| !r.logs.is_empty());

    let id_launch = inst.id.clone();
    let id_kill = inst.id.clone();
    let id_logs = inst.id.clone();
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
        // Clickable real icon + name (click icon to open Icon Picker)
        .child(
            div()
                .py(px(8.0))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .id("side-icon-btn")
                        .size(px(64.0))
                        .rounded(px(10.0))
                        .hover(move |s| s.bg(p.bg_elevated))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.sidebar_mode = SidebarMode::IconPicker;
                            cx.notify();
                        }))
                        .child(render_instance_icon(&inst.icon_key, inst.loader, 54.0)),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_primary)
                        .text_center()
                        .child(inst.name),
                ),
        )
        // Primary Launch / Preparing / Kill control
        .child(if is_running {
            div()
                .id("side-kill")
                .w_full()
                .h(px(32.0))
                .rounded(px(6.0))
                .bg(p.bg_elevated)
                .border_1()
                .border_color(p.status_danger)
                .hover(move |s| s.bg(p.bg_input))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.status_danger)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.runtime.kill_instance(&id_kill);
                    cx.notify();
                }))
                .child(Icon::new(IconName::Square).size(px(12.0)))
                .child("Kill")
                .into_any_element()
        } else if is_active {
            let stage_label = run.as_ref().map(|r| r.stage.label()).unwrap_or("Preparing...");
            let pct = shell
                .state
                .active_download
                .as_ref()
                .filter(|d| d.total_files > 0)
                .map(|d| (d.completed_files as f32 / d.total_files as f32).clamp(0.0, 1.0))
                .unwrap_or(0.15);

            div()
                .w_full()
                .p(px(8.0))
                .rounded(px(6.0))
                .bg(p.bg_elevated)
                .border_1()
                .border_color(p.border_default)
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.accent_aqua)
                        .child(stage_label),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(4.0))
                        .rounded(px(2.0))
                        .bg(p.bg_base)
                        .overflow_hidden()
                        .child(div().h_full().w(relative(pct)).bg(p.accent_aqua)),
                )
                .into_any_element()
        } else {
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
                    this.start_instance_launch(&id_launch, cx);
                }))
                .child(Icon::new(IconName::Play).size(px(13.0)))
                .child("Launch")
                .into_any_element()
        })
        .child(div().w_full().h(px(1.0)).bg(p.border_subtle))
        // Clean Prism action list
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .when(has_logs || is_active, |list| {
                    list.child(side_action(
                        "side-logs",
                        IconName::Terminal,
                        "Logs",
                        false,
                        p,
                        cx.listener(move |this, _, _, cx| {
                            this.state.viewing_logs_instance_id = Some(id_logs.clone());
                            cx.notify();
                        }),
                    ))
                })
                .child(side_action(
                    "side-edit",
                    IconName::Wrench,
                    "Edit",
                    false,
                    p,
                    cx.listener(|this, _, _, cx| {
                        this.state.status_text = "Instance editor arrives in Phase 2".into();
                        cx.notify();
                    }),
                ))
                .child(side_action(
                    "side-icon",
                    IconName::Image,
                    "Change Icon",
                    false,
                    p,
                    cx.listener(|this, _, _, cx| {
                        this.state.sidebar_mode = SidebarMode::IconPicker;
                        cx.notify();
                    }),
                ))
                .child(side_action(
                    "side-group",
                    IconName::Tag,
                    "Change Group",
                    false,
                    p,
                    cx.listener(|this, _, _, cx| {
                        this.state.sidebar_mode = SidebarMode::GroupPicker;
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
}

fn render_sidebar_create_instance(
    shell: &XcVoxelShell,
    mono: SharedString,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement {
    let p = shell.state.palette;
    let show_snaps = shell.state.show_snapshots;
    let latest_release = shell
        .state
        .mojang_manifest
        .as_ref()
        .map(|m| m.latest.release.clone())
        .unwrap_or_else(|| "26.4.1".to_string());

    let versions: Vec<(String, String)> = match &shell.state.mojang_manifest {
        Some(manifest) => manifest
            .versions
            .iter()
            .filter(|v| {
                if show_snaps {
                    v.version_type == "release" || v.version_type == "snapshot"
                } else {
                    v.version_type == "release"
                }
            })
            .take(40)
            .map(|v| (v.id.clone(), v.version_type.clone()))
            .collect(),
        None => vec![
            ("26.4.1".into(), "release".into()),
            ("26.4".into(), "release".into()),
            ("1.21.11".into(), "release".into()),
            ("1.21.4".into(), "release".into()),
            ("1.20.4".into(), "release".into()),
        ],
    };

    let groups: Vec<String> = if shell.state.groups.is_empty() {
        vec!["Normal Versions".to_string()]
    } else {
        shell.state.groups.iter().map(|g| g.name.clone()).collect()
    };

    div()
        .flex()
        .flex_col()
        .size_full()
        .p(px(12.0))
        .gap(px(10.0))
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
                        .child("New Instance"),
                )
                .child(
                    div()
                        .id("create-inst-cancel")
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .text_size(px(11.5))
                        .text_color(p.text_muted)
                        .hover(move |s| s.bg(p.bg_elevated).text_color(p.text_primary))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.sidebar_mode = SidebarMode::Actions;
                            cx.notify();
                        }))
                        .child("Cancel"),
                ),
        )
        // Name input
        .child(Input::new(&shell.new_instance_name_input).h(px(30.0)))
        // Release / Snapshot filter
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_secondary)
                        .child("Minecraft version"),
                )
                .child(
                    div()
                        .id("toggle-snapshots")
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .bg(if show_snaps { p.bg_elevated } else { p.bg_base })
                        .border_1()
                        .border_color(if show_snaps { p.accent_aqua } else { p.border_subtle })
                        .text_size(px(11.0))
                        .text_color(if show_snaps { p.accent_aqua } else { p.text_muted })
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.show_snapshots = !this.state.show_snapshots;
                            cx.notify();
                        }))
                        .child("Snapshots"),
                ),
        )
        // Live Mojang version picker
        .child(
            div()
                .id("create-version-list")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .rounded(px(6.0))
                .bg(p.bg_base)
                .border_1()
                .border_color(p.border_subtle)
                .p(px(4.0))
                .flex()
                .flex_col()
                .gap(px(2.0))
                .when(shell.state.manifest_loading, |el| {
                    el.child(
                        div()
                            .px(px(8.0))
                            .py(px(6.0))
                            .text_size(px(11.5))
                            .text_color(p.text_muted)
                            .child("Loading Mojang Piston Meta..."),
                    )
                })
                .children(versions.into_iter().map(|(ver, kind)| {
                    let selected = shell.state.create_selected_version == ver;
                    let is_latest = ver == latest_release;
                    let ver_click = ver.clone();
                    div()
                        .id(SharedString::from(format!("pick-ver-{ver}")))
                        .h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(5.0))
                        .bg(if selected { p.bg_elevated } else { gpui_kit::transparent_black() })
                        .border_1()
                        .border_color(if selected {
                            p.accent_aqua
                        } else {
                            gpui_kit::transparent_black()
                        })
                        .hover(move |s| s.bg(p.bg_elevated))
                        .flex()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.create_selected_version = ver_click.clone();
                            cx.notify();
                        }))
                        .child(
                            div()
                                .font_family(mono.clone())
                                .text_size(px(12.0))
                                .text_color(if selected { p.accent_aqua } else { p.text_primary })
                                .child(ver),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(if is_latest { p.status_play } else { p.text_muted })
                                .child(if is_latest { "Latest".to_string() } else { kind }),
                        )
                })),
        )
        // Category selection
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(div().text_size(px(11.5)).text_color(p.text_secondary).child("Category"))
                .child(div().flex().flex_wrap().gap(px(4.0)).children(groups.into_iter().map(
                    |g| {
                        let active = shell.state.create_selected_group == g;
                        let g_click = g.clone();
                        div()
                            .id(SharedString::from(format!("create-grp-{g}")))
                            .px(px(7.0))
                            .py(px(3.0))
                            .rounded(px(4.0))
                            .bg(if active { p.bg_elevated } else { p.bg_base })
                            .border_1()
                            .border_color(if active { p.accent_aqua } else { p.border_subtle })
                            .text_size(px(11.0))
                            .text_color(if active { p.accent_aqua } else { p.text_secondary })
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.state.create_selected_group = g_click.clone();
                                cx.notify();
                            }))
                            .child(g)
                    },
                ))),
        )
        // Confirm button
        .child(
            div()
                .id("create-inst-confirm")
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
                .on_click(cx.listener(|this, _, window, cx| {
                    this.create_instance_from_sidebar(window, cx);
                }))
                .child(Icon::new(IconName::Plus).size(px(13.0)))
                .child(format!("Create {}", shell.state.create_selected_version)),
        )
}

fn render_sidebar_icon_picker(
    shell: &XcVoxelShell,
    inst: InstanceRecord,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement {
    let p = shell.state.palette;
    let inst_id_reset = inst.id.clone();
    let default_key = inst.loader.default_icon_key();

    div()
        .flex()
        .flex_col()
        .size_full()
        .p(px(12.0))
        .gap(px(10.0))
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
                        .child("Choose Icon"),
                )
                .child(
                    div()
                        .id("icon-picker-back")
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .text_size(px(11.5))
                        .text_color(p.accent_aqua)
                        .hover(move |s| s.bg(p.bg_elevated))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.sidebar_mode = SidebarMode::Actions;
                            cx.notify();
                        }))
                        .child("Done"),
                ),
        )
        .child(
            div()
                .id("icon-picker-reset")
                .h(px(26.0))
                .px(px(8.0))
                .rounded(px(5.0))
                .bg(p.bg_elevated)
                .border_1()
                .border_color(p.border_subtle)
                .hover(move |s| s.border_color(p.border_strong))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11.5))
                .text_color(p.text_secondary)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.set_instance_icon(&inst_id_reset, default_key);
                    cx.notify();
                }))
                .child(format!("Reset to {} default", inst.loader)),
        )
        .child(
            div()
                .id("icon-picker-grid")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .flex()
                .flex_wrap()
                .gap(px(6.0))
                .children(BUNDLED_INSTANCE_ICONS.iter().map(|&(key, _label)| {
                    let active = inst.icon_key == key;
                    let inst_id = inst.id.clone();
                    div()
                        .id(SharedString::from(format!("pick-icon-{key}")))
                        .size(px(40.0))
                        .rounded(px(6.0))
                        .bg(if active { p.bg_elevated } else { p.bg_base })
                        .border_1()
                        .border_color(if active { p.accent_aqua } else { p.border_subtle })
                        .hover(move |s| s.bg(p.bg_elevated).border_color(p.border_strong))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.state.set_instance_icon(&inst_id, key);
                            cx.notify();
                        }))
                        .child(render_instance_icon(key, inst.loader, 28.0))
                })),
        )
}

fn render_sidebar_group_picker(
    shell: &XcVoxelShell,
    inst: InstanceRecord,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement {
    let p = shell.state.palette;
    let groups: Vec<InstanceGroupRecord> = shell.state.groups.clone();

    div()
        .flex()
        .flex_col()
        .size_full()
        .p(px(12.0))
        .gap(px(10.0))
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
                        .child("Move to Group"),
                )
                .child(
                    div()
                        .id("group-picker-back")
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(4.0))
                        .text_size(px(11.5))
                        .text_color(p.accent_aqua)
                        .hover(move |s| s.bg(p.bg_elevated))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.state.sidebar_mode = SidebarMode::Actions;
                            cx.notify();
                        }))
                        .child("Done"),
                ),
        )
        .child(div().flex().flex_col().gap(px(4.0)).children(groups.into_iter().map(|g| {
            let active = inst.group_name == g.name;
            let inst_id = inst.id.clone();
            let target_group = g.name.clone();
            div()
                .id(SharedString::from(format!("pick-grp-{}", g.name)))
                .h(px(30.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .bg(if active { p.bg_elevated } else { gpui_kit::transparent_black() })
                .border_1()
                .border_color(if active { p.accent_aqua } else { gpui_kit::transparent_black() })
                .hover(move |s| s.bg(p.bg_elevated))
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(12.0))
                .text_color(if active { p.accent_aqua } else { p.text_primary })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.move_instance(&inst_id, &target_group, None);
                    this.state.sidebar_mode = SidebarMode::Actions;
                    cx.notify();
                }))
                .child(g.name)
                .when(active, |el| {
                    el.child(Icon::new(IconName::Check).size(px(13.0)).text_color(p.accent_aqua))
                })
        })))
        .child(
            div()
                .id("group-picker-new")
                .h(px(28.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .bg(p.bg_elevated)
                .border_1()
                .border_color(p.border_subtle)
                .hover(move |s| s.border_color(p.border_strong))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .text_size(px(12.0))
                .text_color(p.text_secondary)
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.state.create_new_group();
                    cx.notify();
                }))
                .child(Icon::new(IconName::Plus).size(px(13.0)))
                .child("New Group"),
        )
}

fn side_action(
    id: &'static str,
    icon: IconName,
    label: &'static str,
    danger: bool,
    p: XcPalette,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static,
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
