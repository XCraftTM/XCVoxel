//! Dialogs. Each `open` function reads what it needs from the shell and writes back on confirm.

pub mod category;
pub mod change_version;
pub mod data_packs;
pub mod duplicate;
pub mod export;
pub mod export_mods;
pub mod import;
pub mod install;
pub mod licenses;
pub mod lightbox;
pub mod look;
pub mod modpack;
pub mod new_instance;
pub mod palette;
pub mod plugin;
pub mod prompt;
pub mod review;
pub mod server;
pub mod store;
pub mod sync_conflict;
pub mod update;
pub mod world;
pub mod world_tools;

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{ButtonVariant, ButtonVariants as _};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Div, Entity, PathPromptOptions, SharedString, Window, div, px};
use xcvoxel_app::Deletion;
use xcvoxel_core::DEFAULT_GROUP_NAME;

use crate::backend;
use crate::components::{button, checkbox, hint, u};
use crate::shell::XcVoxelShell;

/// Ask before something is removed.
pub fn confirm(
    title: SharedString,
    body: SharedString,
    confirm_label: SharedString,
    cancel_label: SharedString,
    on_confirm: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let labels = [title, body, confirm_label, cancel_label];
    ask(labels, ButtonVariant::Danger, on_confirm, window, cx);
}

/// Ask before something happens that takes nothing away.
pub fn confirm_harmless(
    title: SharedString,
    body: SharedString,
    confirm_label: SharedString,
    cancel_label: SharedString,
    on_confirm: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let labels = [title, body, confirm_label, cancel_label];
    ask(labels, ButtonVariant::Primary, on_confirm, window, cx);
}

fn ask(
    [title, body, confirm_label, cancel_label]: [SharedString; 4],
    variant: ButtonVariant,
    on_confirm: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let on_confirm = std::rc::Rc::new(on_confirm);
    window.open_alert_dialog(cx, move |alert, _, _| {
        let on_confirm = on_confirm.clone();
        alert
            .confirm()
            .title(title.clone())
            .description(body.clone())
            .ok_text(confirm_label.clone())
            .ok_variant(variant)
            .cancel_text(cancel_label.clone())
            .on_ok(move |_, window, cx| {
                on_confirm(window, cx);
                true
            })
    });
}

/// Let the user pick a folder.
pub fn pick_folder(
    window: &Window,
    cx: &App,
    done: impl FnOnce(PathBuf, &mut Window, &mut App) + 'static,
) {
    pick(false, true, false, window, cx, |mut paths, window, cx| {
        if let Some(path) = paths.pop() {
            done(path, window, cx);
        }
    });
}

/// Let the user pick files.
pub fn pick_files(
    several: bool,
    window: &Window,
    cx: &App,
    done: impl FnOnce(Vec<PathBuf>, &mut Window, &mut App) + 'static,
) {
    pick(true, false, several, window, cx, done);
}

fn pick(
    files: bool,
    directories: bool,
    multiple: bool,
    window: &Window,
    cx: &App,
    done: impl FnOnce(Vec<PathBuf>, &mut Window, &mut App) + 'static,
) {
    let options = PathPromptOptions { files, directories, multiple, prompt: None };
    let paths = cx.prompt_for_paths(options);
    window
        .spawn(cx, async move |cx| {
            if let Ok(Ok(Some(paths))) = paths.await {
                let _ = cx.update(|window, cx| done(paths, window, cx));
            }
        })
        .detach();
}

/// Let the user choose where to save a file.
pub fn pick_target(
    folder: &Path,
    name: &str,
    window: &Window,
    cx: &App,
    done: impl FnOnce(PathBuf, &mut Window, &mut App) + 'static,
) {
    let path = cx.prompt_for_new_path(folder, Some(name));
    window
        .spawn(cx, async move |cx| {
            if let Ok(Ok(Some(path))) = path.await {
                let _ = cx.update(|window, cx| done(path, window, cx));
            }
        })
        .detach();
}

/// Take instances out of the library, and their folders too if the user wants that.
pub fn confirm_delete_instances(
    shell: &Entity<XcVoxelShell>,
    ids: Vec<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let state = &shell.read(cx).state;
    // The files of a running game cannot be deleted.
    if ids.iter().any(|id| state.is_active(id) || state.is_changing(id)) {
        return;
    }
    let p = state.palette;
    let (title, body, with_files_hint) = match ids.as_slice() {
        [] => return,
        [_] => (
            state.tf("instance.delete_title", &[("name", &shell.read(cx).names_of(&ids))]),
            state.t("instance.delete_body"),
            state.t("instance.delete_files_hint"),
        ),
        several => (
            state.tf("instance.delete_several", &[("n", &several.len().to_string())]),
            state.t("instance.delete_several_body"),
            state.t("instance.delete_several_files_hint"),
        ),
    };
    let with_files_label = state.t("instance.delete_files");
    let (ok, cancel) = (state.t("action.delete"), state.t("action.cancel"));
    let shell = shell.clone();
    let with_files = Rc::new(Cell::new(false));

    window.open_dialog(cx, move |dialog, _, _| {
        let (shell, ids, checked) = (shell.clone(), ids.clone(), with_files.clone());
        dialog.title(title.clone()).w(px(460.0)).child(
            form_body()
                .child(body.clone())
                .child(
                    v_flex()
                        .gap(u(4.0))
                        .child(
                            checkbox("with-files")
                                .label(with_files_label.clone())
                                .checked(checked.get())
                                .on_click(move |on, window, _| {
                                    checked.set(*on);
                                    window.refresh();
                                }),
                        )
                        .child(div().pl(u(24.0)).child(hint(with_files_hint.clone(), p))),
                )
                .child(danger_footer(cancel.clone(), ok.clone(), {
                    let with_files = with_files.clone();
                    move |window, cx| {
                        let files = with_files.get().then_some(Deletion::Recycle);
                        shell.update(cx, |shell, cx| {
                            shell.delete_instances(ids.clone(), files, window, cx);
                        });
                        true
                    }
                })),
        )
    });
}

pub fn confirm_delete_category(
    shell: &Entity<XcVoxelShell>,
    name: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let state = &shell.read(cx).state;
    let title = state.tf("category.delete_title", &[("name", &state.group_label(name))]);
    let target = state.group_label(DEFAULT_GROUP_NAME);
    let body = state.tf("category.delete_body", &[("target", &target)]);
    let (ok, cancel) = (state.t("action.delete"), state.t("action.cancel"));

    // Nothing can get lost with an empty category.
    let is_empty = !state.instances.iter().any(|inst| inst.group_name == name);
    let (shell, name) = (shell.clone(), name.to_string());
    let on_confirm = move |_: &mut Window, cx: &mut App| {
        shell.update(cx, |shell, cx| {
            shell.state.delete_group(&name);
            cx.notify();
        });
    };
    if is_empty {
        on_confirm(window, cx);
    } else {
        confirm(title, body, ok, cancel, on_confirm, window, cx);
    }
}

pub fn confirm_delete_store(
    shell: &Entity<XcVoxelShell>,
    id: &str,
    name: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let state = &shell.read(cx).state;
    let title = state.tf("settings.stores_remove_title", &[("name", name)]);
    let (body, ok, cancel) = (
        state.t("settings.stores_remove_body"),
        state.t("action.remove"),
        state.t("action.cancel"),
    );
    let (shell, id) = (shell.clone(), id.to_string());
    let on_confirm = move |_: &mut Window, cx: &mut App| {
        let result = backend::launcher(cx).delete_store(&id);
        shell.update(cx, |shell, cx| shell.stores_changed(result, cx));
    };
    confirm(title, body, ok, cancel, on_confirm, window, cx);
}

pub fn confirm_remove_account(
    shell: &Entity<XcVoxelShell>,
    id: &str,
    name: &str,
    window: &mut Window,
    cx: &mut App,
) {
    let state = &shell.read(cx).state;
    let title = state.tf("accounts.remove_title", &[("name", name)]);
    let (body, ok, cancel) =
        (state.t("accounts.remove_body"), state.t("action.remove"), state.t("action.cancel"));
    let (shell, id) = (shell.clone(), id.to_string());
    let on_confirm = move |_: &mut Window, cx: &mut App| {
        shell.update(cx, |shell, cx| shell.remove_account(&id, cx));
    };
    confirm(title, body, ok, cancel, on_confirm, window, cx);
}

/// Column for the fields of a form dialog.
pub fn form_body() -> Div {
    v_flex().pt(u(6.0)).gap(u(18.0)).text_size(u(14.0)).line_height(u(20.0))
}

/// Cancel and confirm buttons at the end of a form dialog. `submit` returns whether to close.
fn form_footer(
    cancel_label: SharedString,
    confirm_label: SharedString,
    submit: impl Fn(&mut Window, &mut App) -> bool + 'static,
) -> impl IntoElement {
    footer(cancel_label, confirm_label, ButtonVariant::Primary, submit)
}

fn danger_footer(
    cancel_label: SharedString,
    confirm_label: SharedString,
    submit: impl Fn(&mut Window, &mut App) -> bool + 'static,
) -> impl IntoElement {
    footer(cancel_label, confirm_label, ButtonVariant::Danger, submit)
}

fn footer(
    cancel_label: SharedString,
    confirm_label: SharedString,
    variant: ButtonVariant,
    submit: impl Fn(&mut Window, &mut App) -> bool + 'static,
) -> impl IntoElement {
    h_flex()
        .justify_end()
        .gap(u(8.0))
        .pt(u(8.0))
        .child(
            button("cancel")
                .ghost()
                .label(cancel_label)
                .on_click(|_, window, cx| window.close_dialog(cx)),
        )
        .child(button("confirm").with_variant(variant).label(confirm_label).on_click(
            move |_, window, cx| {
                if submit(window, cx) {
                    window.close_dialog(cx);
                }
            },
        ))
}
