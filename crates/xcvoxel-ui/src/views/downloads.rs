//! Downloads: running and finished background tasks, behind a button of the rail.

use std::f32::consts::TAU;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::popover::Popover;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, Animation, AnimationExt as _, AnyElement, Bounds, Context, FontWeight, Hsla,
    PathBuilder, Pixels, SharedString, Window, canvas, div, point, px,
};

use crate::components::{
    button, card_row, empty_state, hint, icon_button, icon_plate, progress_bar, small_icon,
    time_ago, u,
};
use crate::format;
use crate::motion;
use crate::shell::XcVoxelShell;
use crate::state::{ActiveTask, FinishedTask, LauncherState, TaskKind};

/// Button that shows how far the downloads are, and opens the list of them.
pub fn rail_button(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> impl IntoElement {
    let state = &shell.state;
    let p = state.palette;
    let busy = !state.tasks.is_empty();
    // The ring is full while it goes away.
    let percent = if busy { state.progress() } else { Some(100.0) };
    let color = if busy || shell.downloads_open { p.accent_aqua } else { p.text_secondary };

    let icon = div().relative().flex().items_center().justify_center().size(u(34.0));
    let icon = motion::switch_over(icon, "downloads-ring", busy, cx, move |el, shown| {
        el.text_color(color)
            .when(shown > 0.01, |el| el.child(ring(percent, p.accent_aqua.opacity(shown))))
            .child(Icon::new(IconName::Download).size(u(21.0 - 6.0 * shown)))
    });
    let label = state.t("nav.downloads");
    let entity = cx.entity();
    Popover::new("downloads-list")
        .anchor(Anchor::LeftCenter)
        .offset(px(16.0))
        .open(shell.downloads_open)
        .on_open_change(cx.listener(|this, open, _, cx| this.show_downloads(*open, cx)))
        .trigger(
            button("downloads")
                .ghost()
                .size(u(44.0))
                .p(px(0.0))
                .rounded(p.radius_md)
                .accessibility_label(label.clone())
                .tooltip(label)
                .child(icon),
        )
        .p(px(0.0))
        .content(move |_, _, cx| entity.update(cx, |shell, cx| list(shell, cx)))
}

/// Circle that fills up. It turns while nobody knows how much there is to do.
fn ring(percent: Option<f32>, color: Hsla) -> AnyElement {
    let circle = move |from: f32, share: f32| {
        let paint = move |bounds: Bounds<Pixels>, _: (), window: &mut Window, _: &mut _| {
            paint_arc(bounds, 0.0, 1.0, color.opacity(0.22), window);
            paint_arc(bounds, from, share, color, window);
        };
        canvas(|_, _, _| {}, paint).absolute().inset_0()
    };
    let Some(percent) = percent else {
        let turning = Animation::new(Duration::from_millis(1100)).repeat();
        return div()
            .absolute()
            .inset_0()
            .with_animation("turning", turning, move |el, turn| el.child(circle(turn, 0.28)))
            .into_any_element();
    };
    circle(0.0, percent / 100.0).into_any_element()
}

/// Part of a circle, both counted in turns from the top.
fn paint_arc(bounds: Bounds<Pixels>, from: f32, share: f32, color: Hsla, window: &mut Window) {
    const STROKE: f32 = 2.5;
    if share <= 0.0 {
        return;
    }
    let radius = (bounds.size.width - px(STROKE)) / 2.0;
    let at = |turn: f32| {
        let (sin, cos) = (turn * TAU).sin_cos();
        bounds.center() + point(radius * sin, -radius * cos)
    };
    let mut path = PathBuilder::stroke(px(STROKE));
    path.move_to(at(from));
    // Two halves, because an arc cannot end where it starts.
    for half in [0.5, 1.0] {
        let to = at(from + share * half);
        path.arc_to(point(radius, radius), px(0.0), false, true, to);
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn list(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> AnyElement {
    let state = &shell.state;
    let p = state.palette;
    let panel = v_flex().w(u(400.0));
    if state.tasks.is_empty() && state.finished_tasks.is_empty() {
        let (title, body) = (state.t("downloads.idle_title"), state.t("downloads.idle_body"));
        let empty = empty_state(IconName::Download, title, Some(body), None, p);
        return panel.h(u(230.0)).child(empty).into_any_element();
    }

    let title = |label: &str| {
        div()
            .px(u(18.0))
            .pt(u(14.0))
            .pb(u(8.0))
            .text_size(u(13.0))
            .text_color(p.text_muted)
            .child(state.t(label))
    };
    let running = state.tasks.iter().enumerate().map(|(ix, task)| active_row(state, ix, task, cx));
    let running: Vec<_> = running.collect();
    let finished = state.finished_tasks.iter().enumerate();
    panel
        .child(
            v_flex()
                .id("downloads")
                .max_h(u(440.0))
                .overflow_y_scrollbar()
                .pb(u(4.0))
                .when(!running.is_empty(), |el| {
                    el.child(title("downloads.active")).children(running)
                })
                .when(!state.finished_tasks.is_empty(), |el| {
                    el.child(title("downloads.finished"))
                        .children(finished.map(|(ix, task)| finished_row(state, ix, task)))
                }),
        )
        .into_any_element()
}

fn task_icon(state: &LauncherState, kind: &TaskKind, instances: &[String]) -> AnyElement {
    let p = state.palette;
    match instances.first().and_then(|id| state.instance(id)) {
        Some(inst) => icon_plate(&inst.icon_key, &inst.plate, 40.0, p).into_any_element(),
        None => div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(u(40.0))
            .rounded(p.radius_sm)
            .bg(p.bg_input)
            .text_color(p.text_secondary)
            .child(small_icon(match kind {
                TaskKind::Java { .. } => IconName::Coffee,
                TaskKind::Launch { .. } | TaskKind::Job { .. } => IconName::Package,
                TaskKind::Deletion { .. } => IconName::Trash,
                TaskKind::Update { .. } => IconName::CircleArrowUp,
            }))
            .into_any_element(),
    }
}

fn active_row(
    state: &LauncherState,
    ix: usize,
    task: &ActiveTask,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = state.palette;
    let progress = &task.progress;
    let files = if progress.total_files > 0 {
        let (done, total) =
            (progress.completed_files.to_string(), progress.total_files.to_string());
        state.tf("downloads.files", &[("done", &done), ("total", &total)])
    } else {
        SharedString::default()
    };
    let size = if progress.total_bytes > 0 {
        let (done, total) =
            (format::bytes(progress.downloaded_bytes), format::bytes(progress.total_bytes));
        format!("{done} / {total}")
    } else {
        String::new()
    };
    let percent = task.percent();
    let kind = task.kind.clone();

    card_row(p)
        .child(task_icon(state, &task.kind, &task.instances))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(u(6.0))
                .child(
                    h_flex()
                        .justify_between()
                        .gap(u(16.0))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(state.task_title(&task.kind)),
                        )
                        .children(percent.map(|percent| {
                            div()
                                .flex_none()
                                .text_color(p.text_secondary)
                                .child(format!("{percent:.0} %"))
                        })),
                )
                .child(progress_bar(("task", ix), percent))
                .child(h_flex().justify_between().child(hint(files, p)).child(hint(size, p))),
        )
        .when(!matches!(kind, TaskKind::Deletion { .. }), |row| {
            row.child(
                icon_button(("cancel-task", ix), state.t("action.cancel"), IconName::X, p)
                    .on_click(cx.listener(move |shell, _, _, cx| shell.cancel_task(&kind, cx))),
            )
        })
}

fn finished_row(state: &LauncherState, ix: usize, task: &FinishedTask) -> impl IntoElement + use<> {
    let p = state.palette;
    let error = task.error.clone();
    card_row(p)
        .child(task_icon(state, &task.kind, &task.instances))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().truncate().child(state.task_title(&task.kind)))
                .children(error.map(|error| hint(error, p).text_color(p.status_danger))),
        )
        .child(time_ago(("finished", ix), task.finished_at, state))
}
