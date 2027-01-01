//! Bringing instances over from other launchers.

use std::collections::HashSet;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, Task, Window, div, px};
use xcvoxel_net::DownloadProgress;
use xcvoxel_pack::{FoundInstance, find_instances, scan_folder};

use super::{form_body, pick_folder};
use crate::backend;
use crate::components::{
    Disableable as _, button, checkbox, hint, icon_plate, list_item, local_icon, u,
};
use crate::shell::XcVoxelShell;
use crate::skeleton;
use crate::state::NoticeKind;
use crate::views::library::version_label;

struct ImportForm {
    shell: Entity<XcVoxelShell>,
    /// `None` while the disk is searched. Grouped by launcher.
    found: Option<Vec<FoundInstance>>,
    /// Indices into `found`.
    selected: HashSet<usize>,
    /// Other launchers only know how long somebody played, not when. So it is not taken over unless
    /// the user wants that.
    playtime: bool,
    /// The user picked a folder, but nothing was in it.
    nothing_in_folder: bool,
    _task: Task<()>,
}

pub fn open(shell: &Entity<XcVoxelShell>, window: &mut Window, cx: &mut App) {
    let title = shell.read(cx).state.t("library.import_launcher");
    let form = cx.new(|cx| ImportForm {
        shell: shell.clone(),
        found: None,
        selected: HashSet::new(),
        playtime: false,
        nothing_in_folder: false,
        _task: backend::run_blocking(
            cx,
            |_| find_instances(),
            |this: &mut ImportForm, found, _| this.found = Some(found),
        ),
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title(title.clone()).w(px(560.0)).child(form.clone())
    });
}

impl ImportForm {
    fn scan(&mut self, folder: std::path::PathBuf, cx: &mut Context<Self>) {
        self._task = backend::run_blocking(
            cx,
            move |_| scan_folder(&folder),
            |this, new, _| {
                this.nothing_in_folder = new.is_empty();
                let found = this.found.get_or_insert_default();
                for inst in new {
                    let ix = found.iter().position(|known| known.game_dir == inst.game_dir);
                    this.selected.insert(ix.unwrap_or(found.len()));
                    if ix.is_none() {
                        found.push(inst);
                    }
                }
            },
        );
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut chosen = self.found.take().unwrap_or_default();
        let mut ix = 0;
        chosen.retain(|_| {
            ix += 1;
            self.selected.contains(&(ix - 1))
        });
        if !self.playtime {
            chosen.iter_mut().for_each(|inst| inst.playtime_secs = 0);
        }
        self.shell.update(cx, |shell, cx| {
            let title = match chosen.as_slice() {
                [one] => shell.state.tf("import.job_one", &[("name", &one.name)]),
                all => shell.state.tf("import.job", &[("n", &all.len().to_string())]),
            };
            let job = shell.new_job(title, None);
            shell.start_job(
                job,
                |launcher, progress| async move {
                    let (mut done, mut failed) = (0, Vec::new());
                    for found in chosen {
                        let name = found.name.clone();
                        let (progress, label) = (progress.clone(), name.clone());
                        let on_progress = move |completed_files, total_files| {
                            progress.send(DownloadProgress {
                                completed_files,
                                total_files,
                                current_label: label.clone(),
                                ..DownloadProgress::default()
                            });
                        };
                        // One broken instance should not keep the others from coming over.
                        match launcher.import_instance(found, on_progress).await {
                            Ok(_) => done += 1,
                            Err(err) => failed.push(format!("{name}: {err}")),
                        }
                    }
                    Ok((done, failed))
                },
                |shell, (done, failed): (usize, Vec<String>), _, cx| {
                    shell.draw_missing_pictures(cx);
                    let state = &mut shell.state;
                    if done > 0 {
                        let title = state.tf("import.done", &[("n", &done.to_string())]);
                        state.notify(NoticeKind::Success, title, None);
                    }
                    if !failed.is_empty() {
                        let title = state.tf("import.failed", &[("n", &failed.len().to_string())]);
                        state.notify(NoticeKind::Error, title, Some(failed.join("\n")));
                    }
                },
                window,
                cx,
            );
        });
        window.close_dialog(cx);
    }

    fn list(&self, found: &[FoundInstance], cx: &Context<Self>) -> impl IntoElement + use<> {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let mut rows = Vec::new();
        let mut launcher = None;
        for (ix, inst) in found.iter().enumerate() {
            if launcher != Some(inst.launcher) {
                launcher = Some(inst.launcher);
                let heading = hint(inst.launcher.display_name(), p)
                    .px(u(9.0))
                    .pt(u(if rows.is_empty() { 0.0 } else { 14.0 }))
                    .pb(u(4.0));
                rows.push(heading.into_any_element());
            }
            let toggle = cx.listener(move |this: &mut Self, _: &gpui_kit::ClickEvent, _, cx| {
                if !this.selected.remove(&ix) {
                    this.selected.insert(ix);
                }
                cx.notify();
            });
            let version = version_label(inst.loader, &inst.mc_version);
            rows.push(
                list_item(("found", ix), inst.name.clone(), p)
                    .py(u(6.0))
                    .child(
                        checkbox(("pick", ix))
                            .accessibility_label(inst.name.clone())
                            .checked(self.selected.contains(&ix))
                            .tab_stop(false),
                    )
                    .child(match &inst.icon {
                        Some(own) => local_icon(Some(own), IconName::Box, 34.0, p),
                        None => {
                            let default = inst.loader.default_icon_key();
                            icon_plate(inst.icon_key.as_deref().unwrap_or(default), "", 34.0, p)
                        }
                    })
                    .child(
                        v_flex()
                            .min_w_0()
                            .child(div().truncate().child(inst.name.clone()))
                            .child(hint(version, p)),
                    )
                    .on_click(toggle)
                    .into_any_element(),
            );
        }
        v_flex().id("found").max_h(u(400.0)).overflow_y_scrollbar().children(rows)
    }
}

impl Render for ImportForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let form = cx.entity();
        let body = match &self.found {
            None => skeleton::rows(3, 56.0, 36.0, p),
            Some(found) if found.is_empty() => {
                let key = if self.nothing_in_folder { "import.not_here" } else { "import.empty" };
                hint(state.t(key), p).into_any_element()
            }
            Some(found) => v_flex()
                .gap(u(14.0))
                .child(hint(state.t("import.hint"), p))
                .when(self.nothing_in_folder, |el| {
                    let text = state.t("import.not_here");
                    el.child(div().text_color(p.status_warn).child(text))
                })
                .child(self.list(found, cx))
                .when(found.iter().any(|inst| inst.playtime_secs > 0), |el| {
                    el.child(
                        checkbox("import-playtime")
                            .label(state.t("import.playtime"))
                            .checked(self.playtime)
                            .on_click(cx.listener(|this, on: &bool, _, cx| {
                                this.playtime = *on;
                                cx.notify();
                            })),
                    )
                })
                .into_any_element(),
        };
        let count = self.selected.len();
        let all = self.found.as_ref().map_or(0, Vec::len);
        form_body().child(body).child(
            h_flex()
                .gap(u(8.0))
                .pt(u(8.0))
                .child(
                    button("other-folder")
                        .label(state.t("import.other_folder"))
                        .disabled(self.found.is_none())
                        .on_click(move |_, window, cx| {
                            let form = form.clone();
                            pick_folder(window, cx, move |folder, _, cx| {
                                form.update(cx, |form, cx| form.scan(folder, cx));
                            });
                        }),
                )
                .when(all > 1 && count < all, |row| {
                    row.child(
                        button("select-all").ghost().label(state.t("action.select_all")).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.selected = (0..all).collect();
                                cx.notify();
                            }),
                        ),
                    )
                })
                .child(div().flex_1())
                .child(
                    button("cancel")
                        .ghost()
                        .label(state.t("action.cancel"))
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                )
                .child(
                    button("confirm")
                        .primary()
                        .label(state.t("import.start"))
                        .disabled(count == 0)
                        .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                ),
        )
    }
}
