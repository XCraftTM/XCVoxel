//! Calm, human-readable resolution dialog for cross-device sync conflicts.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, FontWeight, SharedString, Window, div, px};
use xcvoxel_app::{ConflictChoice, SyncConflict};

use super::form_body;
use crate::components::{badge, button, card, card_row, hint, u};
use crate::format;
use crate::shell::XcVoxelShell;

/// Open the conflict resolution dialog for the first pending conflict.
pub fn open(shell: &Entity<XcVoxelShell>, window: &mut Window, cx: &mut App) {
    let shell = shell.clone();
    let title = shell.read(cx).state.t("sync.conflict_title");

    window.open_dialog(cx, move |dialog, _, cx| {
        let state = &shell.read(cx).state;
        let p = state.palette;
        let Some(conflict) = state.sync_conflicts.first().cloned() else {
            return dialog.title(title.clone()).w(px(520.0)).child(
                form_body().child(hint(state.t("sync.conflict_none"), p)).child(
                    h_flex().justify_end().child(
                        button("conflict-close")
                            .primary()
                            .label(state.t("card.done"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
                ),
            );
        };
        let remaining = state.sync_conflicts.len();
        let entry_label = state.sync_entry_label(&conflict.key);
        let subtitle: SharedString = if remaining > 1 {
            format!("{} ({})", entry_label, state.tn("sync.conflict_remaining", remaining)).into()
        } else {
            entry_label
        };

        if conflict.is_deletion {
            return dialog
                .title(title.clone())
                .w(px(580.0))
                .child(deleted_elsewhere(&shell, conflict, subtitle, cx));
        }

        let local_newer = conflict.local_time >= conflict.remote_time;
        let local_title =
            state.tf("sync.conflict_this_device", &[("device", &conflict.local_device)]);
        let remote_title =
            state.tf("sync.conflict_other_device", &[("device", &conflict.remote_device)]);
        let local_meta = format!(
            "{} · {}",
            state.relative_time(conflict.local_time),
            format::bytes(conflict.local_size)
        );
        let remote_meta = format!(
            "{} · {}",
            state.relative_time(conflict.remote_time),
            format::bytes(conflict.remote_size)
        );

        let newer_label = state.t("sync.conflict_newer");
        let keep_local_label = state.t("sync.conflict_keep_this");
        let keep_remote_label = state.t("sync.conflict_keep_other");
        let safety_note = state.t("sync.conflict_backup_note");

        let side_card = |id: &'static str,
                         heading: SharedString,
                         meta: String,
                         preview: Option<String>,
                         is_newer: bool,
                         action_label: SharedString,
                         choice: ConflictChoice,
                         conflict: SyncConflict| {
            let for_click = shell.clone();
            let action = if is_newer {
                button(id).primary().label(action_label)
            } else {
                button(id).label(action_label)
            };
            card(p)
                .child(
                    card_row(p)
                        .justify_between()
                        .gap(u(12.0))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(u(2.0))
                                .child(
                                    h_flex()
                                        .gap(u(8.0))
                                        .items_center()
                                        .child(
                                            div().font_weight(FontWeight::SEMIBOLD).child(heading),
                                        )
                                        .when(is_newer, |row| {
                                            row.child(badge(newer_label.clone(), p.accent_aqua))
                                        }),
                                )
                                .child(hint(meta, p)),
                        )
                        .child(action.on_click(move |_, window, cx| {
                            let conflict = conflict.clone();
                            for_click.update(cx, |shell, cx| {
                                shell.resolve_sync_conflicts(vec![conflict], choice, cx);
                            });
                            if remaining <= 1 {
                                window.close_dialog(cx);
                            }
                        })),
                )
                .when_some(preview, |c, text| {
                    c.child(
                        div().px(u(14.0)).pb(u(12.0)).child(
                            div()
                                .id(SharedString::from(format!("{id}-preview")))
                                .max_h(u(110.0))
                                .overflow_y_scrollbar()
                                .p(u(8.0))
                                .rounded(p.radius_sm)
                                .bg(p.bg_void)
                                .text_size(u(12.0))
                                .text_color(p.text_secondary)
                                .child(text),
                        ),
                    )
                })
        };

        // Hundreds of files can differ when two computers with the same instance meet.
        let files: Vec<SyncConflict> =
            state.sync_conflicts.iter().filter(|c| !c.is_deletion).cloned().collect();
        let for_all = (files.len() > 1).then(|| {
            let answer = |id: &'static str, key: &str, choice: ConflictChoice| {
                let (shell, files) = (shell.clone(), files.clone());
                button(id).label(state.tn(key, files.len())).on_click(move |_, window, cx| {
                    let files = files.clone();
                    shell.update(cx, |shell, cx| shell.resolve_sync_conflicts(files, choice, cx));
                    window.close_dialog(cx);
                })
            };
            h_flex()
                .gap(u(8.0))
                .child(answer(
                    "conflict-all-this",
                    "sync.conflict_all_this",
                    ConflictChoice::KeepLocal,
                ))
                .child(answer(
                    "conflict-all-other",
                    "sync.conflict_all_other",
                    ConflictChoice::KeepRemote,
                ))
        });

        dialog.title(title.clone()).w(px(580.0)).child(
            form_body()
                .child(
                    v_flex()
                        .gap(u(4.0))
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(subtitle))
                        .child(hint(state.t("sync.conflict_intro"), p)),
                )
                .child(side_card(
                    "conflict-local",
                    local_title,
                    local_meta,
                    conflict.local_preview.clone(),
                    local_newer,
                    keep_local_label,
                    ConflictChoice::KeepLocal,
                    conflict.clone(),
                ))
                .child(side_card(
                    "conflict-remote",
                    remote_title,
                    remote_meta,
                    conflict.remote_preview.clone(),
                    !local_newer,
                    keep_remote_label,
                    ConflictChoice::KeepRemote,
                    conflict,
                ))
                .child(hint(safety_note, p))
                .child(
                    h_flex()
                        .justify_end()
                        .gap(u(8.0))
                        .child(
                            button("conflict-later")
                                .ghost()
                                .label(state.t("update.later"))
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .children(for_all),
                ),
        )
    });
}

/// Another device deleted an instance. Nothing happens to it here without a yes.
fn deleted_elsewhere(
    shell: &Entity<XcVoxelShell>,
    conflict: SyncConflict,
    name: SharedString,
    cx: &App,
) -> impl IntoElement {
    let state = &shell.read(cx).state;
    let is_last = state.sync_conflicts.len() <= 1;
    let answer = |id: &'static str, key: &str, choice: ConflictChoice| {
        let (shell, conflict) = (shell.clone(), conflict.clone());
        button(id).label(state.t(key)).on_click(move |_, window, cx| {
            let conflicts = vec![conflict.clone()];
            shell.update(cx, |shell, cx| shell.resolve_sync_conflicts(conflicts, choice, cx));
            if is_last {
                window.close_dialog(cx);
            }
        })
    };
    let intro = state.tf("sync.deleted_intro", &[("device", &conflict.remote_device)]);
    form_body()
        .child(
            v_flex()
                .gap(u(4.0))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(name))
                .child(hint(intro, state.palette)),
        )
        .child(
            h_flex()
                .justify_end()
                .gap(u(8.0))
                .child(
                    button("deleted-later")
                        .ghost()
                        .label(state.t("update.later"))
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    answer("deleted-here", "sync.deleted_here", ConflictChoice::KeepRemote)
                        .danger(),
                )
                .child(
                    answer("deleted-keep", "sync.deleted_keep", ConflictChoice::KeepLocal)
                        .primary(),
                ),
        )
}
