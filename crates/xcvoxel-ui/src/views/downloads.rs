//! Downloads: running and finished background tasks.

use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, FontWeight, SharedString, div};

use crate::components::{
    card, card_row, empty_state, hint, icon_button, icon_plate, progress_bar, section_title,
    small_icon, time_ago, u,
};
use crate::format;
use crate::motion;
use crate::shell::XcVoxelShell;
use crate::state::{ActiveTask, FinishedTask, LauncherState, TaskKind};

pub fn render(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> AnyElement {
    let state = &shell.state;
    let p = state.palette;
    if state.tasks.is_empty() && state.finished_tasks.is_empty() {
        return empty_state(
            IconName::Download,
            state.t("downloads.idle_title"),
            Some(state.t("downloads.idle_body")),
            None,
            p,
        )
        .into_any_element();
    }

    v_flex()
        .id("downloads")
        .size_full()
        .overflow_y_scrollbar()
        .child(
            v_flex()
                .px(u(28.0))
                .py(u(28.0))
                .max_w(u(876.0))
                .gap(u(28.0))
                .when(!state.tasks.is_empty(), |el| {
                    let rows = state.tasks.iter().enumerate();
                    el.child(
                        v_flex()
                            .gap(u(12.0))
                            .child(section_title(state.t("downloads.active"), p))
                            .child(card(p).children(rows.map(|(ix, task)| {
                                let row = div().child(active_row(state, ix, task, cx));
                                motion::enter_later(row, ("task-in", ix), (0.0, -8.0), cx)
                            }))),
                    )
                })
                .when(!state.finished_tasks.is_empty(), |el| {
                    let rows = state.finished_tasks.iter();
                    el.child(
                        v_flex()
                            .gap(u(12.0))
                            .child(section_title(state.t("downloads.finished"), p))
                            .child(card(p).children(
                                rows.enumerate().map(|(ix, task)| finished_row(state, ix, task)),
                            )),
                    )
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
