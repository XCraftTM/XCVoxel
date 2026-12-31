//! Extra world tools: copy to another instance, reset dimensions/world, and managed backups.

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Task, Window, div, px};
use xcvoxel_app::Launcher;
use xcvoxel_instance::WorldInfo;
use xcvoxel_instance::worlds::{self, WorldBackup, WorldResetScope};

use super::{confirm, confirm_harmless, form_body, pick_target};
use crate::backend;
use crate::components::{
    Disableable as _, button, card, card_row, checkbox, choice, empty_state, hint, icon_button,
    segmented, small_icon, u,
};
use crate::format;
use crate::shell::XcVoxelShell;
use crate::skeleton;
use crate::state::NoticeKind;

// ---- Copy world to another instance -------------------------------------------------------------

struct CopyWorldDialog {
    shell: Entity<XcVoxelShell>,
    source_id: String,
    world: WorldInfo,
    /// Ids and names.
    targets: Vec<(String, String)>,
    selected: usize,
}

pub fn open_copy_to_instance(
    shell: &Entity<XcVoxelShell>,
    source_id: &str,
    world: WorldInfo,
    window: &mut Window,
    cx: &mut App,
) {
    let state = &shell.read(cx).state;
    let targets: Vec<(String, String)> = state
        .instances
        .iter()
        .filter(|inst| inst.id != source_id)
        .map(|inst| (inst.id.clone(), format!("{} ({})", inst.name, inst.mc_version)))
        .collect();
    if targets.is_empty() {
        return;
    }
    let title = state.tf("worlds.copy_to_title", &[("name", &world.name)]);
    let view = cx.new(|_| CopyWorldDialog {
        shell: shell.clone(),
        source_id: source_id.to_string(),
        world,
        targets,
        selected: 0,
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title(title.clone()).w(px(460.0)).child(view.clone())
    });
}

impl CopyWorldDialog {
    fn submit(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((target_id, target_label)) = self.targets.get(self.selected).cloned() else {
            return;
        };
        let (world_path, world_name) = (self.world.path.clone(), self.world.name.clone());
        let source_id = self.source_id.clone();
        let shell = self.shell.clone();
        window.close_dialog(cx);
        shell.update(cx, |shell, cx| {
            let title = shell.state.tf("worlds.copying", &[("name", &world_name)]);
            let done_text = shell
                .state
                .tf("worlds.copied_to", &[("name", &world_name), ("instance", &target_label)]);
            let mut job = shell.new_job(title, Some(&source_id));
            job.instances.push(target_id.clone());
            shell.start_job(
                job,
                |launcher, _| async move {
                    launcher.copy_world(&source_id, world_path, &target_id).await
                },
                move |shell, _, _, _| shell.state.notify(NoticeKind::Success, done_text, None),
                window,
                cx,
            );
        });
    }
}

impl Render for CopyWorldDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let options: Vec<SharedString> =
            self.targets.iter().map(|(_, label)| label.clone().into()).collect();
        let this = cx.entity();
        let picker = choice(
            "copy-world-target",
            options,
            Some(self.selected),
            state.t("worlds.copy_to_pick"),
            move |ix, _, cx| {
                this.update(cx, |this, cx| {
                    this.selected = ix;
                    cx.notify();
                });
            },
        );
        form_body()
            .child(
                v_flex()
                    .gap(u(6.0))
                    .child(div().text_color(p.text_secondary).child(state.t("worlds.copy_to_pick")))
                    .child(picker),
            )
            .child(hint(state.t("worlds.copy_to_hint"), p))
            .child(
                h_flex()
                    .justify_end()
                    .gap(u(8.0))
                    .pt(u(8.0))
                    .child(
                        button("cancel")
                            .ghost()
                            .label(state.t("action.cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        button("confirm-copy")
                            .primary()
                            .label(state.t("action.copy"))
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

// ---- Reset world or dimensions ------------------------------------------------------------------

const RESET_SCOPES: [(WorldResetScope, &str, &str); 3] = [
    (WorldResetScope::Nether, "worlds.reset_nether", "worlds.reset_nether_hint"),
    (WorldResetScope::End, "worlds.reset_end", "worlds.reset_end_hint"),
    (WorldResetScope::WholeWorld, "worlds.reset_whole", "worlds.reset_whole_hint"),
];

struct ResetWorldDialog {
    shell: Entity<XcVoxelShell>,
    instance_id: String,
    world: WorldInfo,
    scope: WorldResetScope,
    backup_first: bool,
}

pub fn open_reset(
    shell: &Entity<XcVoxelShell>,
    instance_id: &str,
    world: WorldInfo,
    window: &mut Window,
    cx: &mut App,
) {
    let title = shell.read(cx).state.tf("worlds.reset_title", &[("name", &world.name)]);
    let view = cx.new(|_| ResetWorldDialog {
        shell: shell.clone(),
        instance_id: instance_id.to_string(),
        world,
        scope: WorldResetScope::Nether,
        backup_first: true,
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title(title.clone()).w(px(500.0)).child(view.clone())
    });
}

impl ResetWorldDialog {
    fn submit(&self, window: &mut Window, cx: &mut Context<Self>) {
        let (world_path, world_name) = (self.world.path.clone(), self.world.name.clone());
        let (scope, backup_first) = (self.scope, self.backup_first);
        let instance_id = self.instance_id.clone();
        let shell = self.shell.clone();
        window.close_dialog(cx);
        shell.update(cx, |shell, cx| {
            let title = shell.state.tf("worlds.resetting", &[("name", &world_name)]);
            let done_text = shell.state.tf("worlds.reset_done", &[("name", &world_name)]);
            let job = shell.new_job(title, Some(&instance_id));
            shell.start_job(
                job,
                |launcher, _| async move {
                    launcher.reset_world(&instance_id, world_path, scope, backup_first).await
                },
                move |shell, (), _, _| shell.state.notify(NoticeKind::Success, done_text, None),
                window,
                cx,
            );
        });
    }
}

impl Render for ResetWorldDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let selected = RESET_SCOPES.iter().position(|(s, ..)| *s == self.scope);
        let labels = RESET_SCOPES.map(|(_, key, _)| state.t(key));
        let hint_key = RESET_SCOPES[selected.unwrap_or(0)].2;
        let this = cx.entity();
        form_body()
            .child(
                v_flex()
                    .items_start()
                    .gap(u(8.0))
                    .child(segmented("reset-scope", labels, selected, p, move |ix, _, cx| {
                        this.update(cx, |this, cx| {
                            this.scope = RESET_SCOPES[*ix].0;
                            cx.notify();
                        });
                    }))
                    .child(hint(state.t(hint_key), p)),
            )
            .child(
                checkbox("reset-backup-first")
                    .label(state.t("worlds.reset_backup_first"))
                    .checked(self.backup_first)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.backup_first = *checked;
                        cx.notify();
                    })),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap(u(8.0))
                    .pt(u(8.0))
                    .child(
                        button("cancel")
                            .ghost()
                            .label(state.t("action.cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        button("confirm-reset")
                            .danger()
                            .icon(small_icon(IconName::RotateCcw))
                            .label(state.t("worlds.reset_confirm"))
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

// ---- Managed backups & 1-click restore ----------------------------------------------------------

struct WorldBackupsDialog {
    shell: Entity<XcVoxelShell>,
    instance_id: String,
    world: WorldInfo,
    backups: Option<Vec<WorldBackup>>,
    seen: Option<u64>,
    _scan: Option<Task<()>>,
}

pub fn open_backups(
    shell: &Entity<XcVoxelShell>,
    instance_id: &str,
    world: WorldInfo,
    window: &mut Window,
    cx: &mut App,
) {
    let title = shell.read(cx).state.tf("worlds.backups_title", &[("name", &world.name)]);
    let view = cx.new(|_| WorldBackupsDialog {
        shell: shell.clone(),
        instance_id: instance_id.to_string(),
        world,
        backups: None,
        seen: None,
        _scan: None,
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title(title.clone()).w(px(580.0)).child(view.clone())
    });
}

impl WorldBackupsDialog {
    fn game_dir(&self, cx: &App) -> Option<PathBuf> {
        let state = &self.shell.read(cx).state;
        state.instance(&self.instance_id).map(|inst| state.game_dir(inst))
    }

    /// Each job ends with a new revision.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let revision = self.shell.read(cx).state.files_revision;
        if self.seen.replace(revision) == Some(revision) {
            return;
        }
        let Some(game_dir) = self.game_dir(cx) else {
            self.backups = Some(Vec::new());
            return;
        };
        let folder = self.world.folder.clone();
        self._scan = Some(backend::run_blocking(
            cx,
            move |_| worlds::list_world_backups(&game_dir, &folder),
            |this, list, _| this.backups = Some(list),
        ));
    }

    fn create_backup(&self, window: &mut Window, cx: &mut Context<Self>) {
        let (id, world, name) =
            (self.instance_id.clone(), self.world.path.clone(), self.world.name.clone());
        self.shell.update(cx, |shell, cx| {
            let job =
                shell.new_job(shell.state.tf("worlds.backing_up", &[("name", &name)]), Some(&id));
            shell.start_job(
                job,
                |launcher, _| async move { launcher.back_up_world(&id, world).await },
                move |shell, _, _, _| {
                    let done = shell.state.tf("worlds.backed_up", &[("name", &name)]);
                    shell.state.notify(NoticeKind::Success, done, None);
                },
                window,
                cx,
            );
        });
    }

    fn export_zip(&self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        let title = state.tf("worlds.backing_up", &[("name", &self.world.name)]);
        let done_text = state.tf("worlds.backed_up", &[("name", &self.world.name)]);
        let folder = self.game_dir(cx).map(|dir| dir.join("backups")).unwrap_or_default();
        let _ = std::fs::create_dir_all(&folder);
        let (shell, id, world_path) =
            (self.shell.clone(), self.instance_id.clone(), self.world.path.clone());
        pick_target(
            &folder,
            &format!("{}.zip", self.world.folder),
            window,
            cx,
            move |target, window, cx| {
                shell.update(cx, |shell, cx| {
                    let job = shell.new_job(title, Some(&id));
                    let file = target.clone();
                    shell.start_job(
                        job,
                        |launcher, _| async move {
                            launcher.back_up_world_to(&id, world_path, file).await
                        },
                        move |shell, (), _, cx| {
                            let detail = Some(target.display().to_string());
                            shell.state.notify(NoticeKind::Success, done_text, detail);
                            cx.reveal_path(&target);
                        },
                        window,
                        cx,
                    );
                });
            },
        );
    }

    fn restore_backup(&self, backup: WorldBackup, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        let title = state.tf("worlds.restore_title", &[("name", &self.world.name)]);
        let body = state.tf("worlds.restore_body", &[("backup", &backup.name)]);
        let (ok, cancel) = (state.t("worlds.restore"), state.t("action.cancel"));
        let this = cx.entity();
        confirm_harmless(
            title,
            body,
            ok,
            cancel,
            move |window, cx| {
                this.update(cx, |this, cx| this.run_restore(backup.path.clone(), window, cx));
            },
            window,
            cx,
        );
    }

    fn run_restore(&self, backup: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let (id, world, name) =
            (self.instance_id.clone(), self.world.path.clone(), self.world.name.clone());
        self.shell.update(cx, |shell, cx| {
            let job =
                shell.new_job(shell.state.tf("worlds.restoring", &[("name", &name)]), Some(&id));
            shell.start_job(
                job,
                |launcher, _| async move { launcher.restore_world(&id, world, backup).await },
                move |shell, _, _, _| {
                    let done = shell.state.tf("worlds.restored", &[("name", &name)]);
                    shell.state.notify(NoticeKind::Success, done, None);
                },
                window,
                cx,
            );
        });
    }

    fn delete_backup(&self, backup: WorldBackup, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        let title = state.tf("worlds.delete_backup_title", &[("name", &backup.name)]);
        let (body, ok, cancel) = (
            state.t("worlds.delete_backup_body"),
            state.t("action.delete"),
            state.t("action.cancel"),
        );
        let (shell, id) = (self.shell.clone(), self.instance_id.clone());
        confirm(
            title,
            body,
            ok,
            cancel,
            move |_, cx| {
                let (launcher, id, path) = (backend::launcher(cx), id.clone(), backup.path.clone());
                let work = async move {
                    let delete = move |_: &Launcher, _: &dyn Fn() -> bool| {
                        Ok(worlds::delete_world_backup(&path)?)
                    };
                    launcher.change(&id, delete).await
                };
                shell.update(cx, |_, cx| {
                    backend::run(cx, work, |shell: &mut XcVoxelShell, result, cx| {
                        shell.state.check(result);
                        shell.files_changed(cx);
                    })
                    .detach();
                });
            },
            window,
            cx,
        );
    }
}

impl Render for WorldBackupsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh(cx);
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let changing = state.is_changing(&self.instance_id);
        let locked = changing || state.is_active(&self.instance_id);

        let list: AnyElement = match &self.backups {
            None => div().h(u(220.0)).child(skeleton::rows(4, 44.0, 0.0, p)).into_any_element(),
            Some(list) if list.is_empty() => div()
                .h(u(200.0))
                .child(empty_state(
                    IconName::Archive,
                    state.t("worlds.backups_empty"),
                    Some(state.t("worlds.backups_empty_body")),
                    None,
                    p,
                ))
                .into_any_element(),
            Some(list) => {
                let rows = list.iter().enumerate().map(|(ix, backup)| {
                    let when = state.date_time(backup.created_at);
                    let size = format::bytes(backup.size);
                    let for_restore = backup.clone();
                    let for_reveal = backup.path.clone();
                    let for_delete = backup.clone();
                    card_row(p)
                        .id(("world-backup", ix))
                        .gap(u(10.0))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(u(2.0))
                                .child(div().truncate().child(backup.name.clone()))
                                .child(hint(format!("{when} · {size}"), p)),
                        )
                        .child(
                            button(("restore-backup", ix))
                                .small()
                                .icon(small_icon(IconName::RotateCcw))
                                .label(state.t("worlds.restore"))
                                .disabled(locked)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.restore_backup(for_restore.clone(), window, cx);
                                })),
                        )
                        .child(
                            icon_button(
                                ("reveal-backup", ix),
                                state.t("instance.open_folder"),
                                IconName::FolderOpen,
                                p,
                            )
                            .on_click(move |_, _, cx| cx.reveal_path(&for_reveal)),
                        )
                        .child(
                            button(("delete-backup", ix))
                                .ghost()
                                .icon(small_icon(IconName::Trash))
                                .tooltip(state.t("action.delete"))
                                .disabled(locked)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.delete_backup(for_delete.clone(), window, cx);
                                })),
                        )
                });
                div()
                    .id("world-backups-list")
                    .max_h(u(320.0))
                    .overflow_y_scrollbar()
                    .child(card(p).children(rows))
                    .into_any_element()
            }
        };

        form_body()
            .child(
                h_flex()
                    .justify_between()
                    .gap(u(8.0))
                    .child(
                        button("create-managed-backup")
                            .primary()
                            .icon(small_icon(IconName::Archive))
                            .label(state.t("worlds.back_up"))
                            .loading(changing)
                            .disabled(locked)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.create_backup(window, cx);
                            })),
                    )
                    .child(
                        button("export-world-zip")
                            .ghost()
                            .icon(small_icon(IconName::FolderOutput))
                            .label(state.t("worlds.export_zip"))
                            .disabled(locked)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.export_zip(window, cx)),
                            ),
                    ),
            )
            .child(list)
            .child(
                h_flex().justify_end().pt(u(4.0)).child(
                    button("close")
                        .ghost()
                        .label(state.t("action.close"))
                        .on_click(|_, window, cx| window.close_dialog(cx)),
                ),
            )
    }
}
