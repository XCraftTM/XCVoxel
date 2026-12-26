//! Data packs of a single world.

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Div, Entity, Subscription, Task, Window, div, px};
use xcvoxel_app::{AppError, AppResult};
use xcvoxel_core::ContentType;
use xcvoxel_instance::content::{import_file, set_enabled};
use xcvoxel_instance::{ContentItem, ContentKind, WorldInfo};

use super::{form_body, pick_files};
use crate::backend;
use crate::components::{
    Disableable as _, button, card, card_row, empty_state, hint, icon_button, local_icon,
    small_icon, switch, u,
};
use crate::shell::XcVoxelShell;
use crate::skeleton;
use crate::state::LauncherState;
use crate::views::content::{made_for, misfit};

struct DataPacks {
    shell: Entity<XcVoxelShell>,
    instance: String,
    world: PathBuf,
    seen: u64,
    packs: Option<Vec<ContentItem>>,
    scan: Task<()>,
    _subscription: Subscription,
}

pub fn open(
    shell: &Entity<XcVoxelShell>,
    instance: &str,
    world: WorldInfo,
    window: &mut Window,
    cx: &mut App,
) {
    let title = shell.read(cx).state.tf("worlds.data_packs_of", &[("name", &world.name)]);
    let view = cx.new(|cx| {
        let mut this = DataPacks {
            shell: shell.clone(),
            instance: instance.to_string(),
            world: world.path,
            seen: 0,
            packs: None,
            scan: Task::ready(()),
            _subscription: cx.observe(shell, |this: &mut DataPacks, shell, cx| {
                if shell.read(cx).state.files_revision != this.seen {
                    this.refresh(cx);
                }
            }),
        };
        this.refresh(cx);
        this
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title(title.clone()).w(px(560.0)).child(view.clone())
    });
}

impl DataPacks {
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        self.seen = state.files_revision;
        let Some(inst) = state.instance(&self.instance).cloned() else {
            return;
        };
        let world = self.world.clone();
        self.scan = backend::run_blocking(
            cx,
            move |launcher| launcher.scan_world_packs(&inst, &world),
            |this, packs, _| this.packs = Some(packs),
        );
    }

    fn done(&self, result: AppResult<()>, cx: &mut Context<Self>) {
        self.shell.update(cx, |shell, cx| {
            shell.state.check(result);
            shell.files_changed(cx);
        });
    }

    fn add(&self, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        let world = self.world.clone();
        let copy = move |_| {
            files.iter().try_for_each(|file| {
                import_file(&world, file, ContentKind::DataPack).map(|_| ()).map_err(AppError::from)
            })
        };
        backend::run_blocking(cx, copy, |this: &mut Self, result, cx| this.done(result, cx))
            .detach();
    }

    fn row(&self, ix: usize, pack: &ContentItem, state: &LauncherState, cx: &Context<Self>) -> Div {
        let p = state.palette;
        // The game has the packs of an open world in use.
        let locked = state.is_active(&self.instance);
        let detail = match &pack.pack {
            Some(meta) if !meta.description.is_empty() => meta.description.replace('\n', " "),
            _ => pack.file_name.clone(),
        };
        let facts: Vec<_> = made_for(pack).into_iter().chain([detail]).collect();
        let inst = state.instance(&self.instance);
        let (path, removed) = (pack.path.clone(), pack.path.clone());
        let name = pack.title().to_string();
        card_row(p)
            .child(local_icon(pack.icon.as_deref(), IconName::Package, 34.0, p))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(pack.title().to_string()))
                    .child(hint(facts.join(" · "), p).truncate()),
            )
            .children(inst.and_then(|inst| misfit(ix, pack, inst, state)))
            .child(
                switch(("data-pack", ix))
                    .accessibility_label(pack.title().to_string())
                    .checked(pack.enabled)
                    .disabled(locked)
                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                        let result = set_enabled(&path, *on).map(|_| ()).map_err(AppError::from);
                        this.done(result, cx);
                    })),
            )
            .when(!locked, |row| {
                row.child(
                    icon_button(
                        ("remove-data-pack", ix),
                        state.t("action.remove"),
                        IconName::Trash,
                        p,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.shell.update(cx, |shell, cx| {
                            shell.delete_files(name.clone(), vec![removed.clone()], window, cx);
                        });
                    })),
                )
            })
    }
}

impl Render for DataPacks {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let list = match &self.packs {
            None => skeleton::rows(3, 56.0, 36.0, p),
            Some(packs) if packs.is_empty() => empty_state(
                IconName::Package,
                state.t("worlds.data_packs_empty"),
                Some(state.t("worlds.data_packs_empty_body")),
                None,
                p,
            )
            .py(u(24.0))
            .into_any_element(),
            Some(packs) => v_flex()
                .max_h(u(380.0))
                .overflow_y_scrollbar()
                .child(card(p).children(
                    packs.iter().enumerate().map(|(ix, pack)| self.row(ix, pack, state, cx)),
                ))
                .into_any_element(),
        };
        let this = cx.entity();
        let (shell, instance) = (self.shell.clone(), self.instance.clone());
        form_body().child(list).child(
            h_flex()
                .gap(u(8.0))
                .justify_end()
                .child(
                    button("add-data-packs")
                        .icon(small_icon(IconName::Plus))
                        .label(state.t("content.add_files"))
                        .disabled(state.is_active(&self.instance))
                        .on_click(move |_, window, cx| {
                            let this = this.clone();
                            pick_files(true, window, cx, move |files, _, cx| {
                                this.update(cx, |this, cx| this.add(files, cx));
                            });
                        }),
                )
                .child(
                    button("browse-data-packs")
                        .icon(small_icon(IconName::Compass))
                        .label(state.t("nav.discover"))
                        .on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            shell.update(cx, |shell, cx| {
                                shell.open_discover(
                                    ContentType::DataPack,
                                    Some(instance.clone()),
                                    cx,
                                );
                            });
                        }),
                ),
        )
    }
}
