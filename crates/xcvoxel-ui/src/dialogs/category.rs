//! Name prompt for a new or existing category.

use gpui_kit::{App, Entity, Window};

use super::prompt::{self, Prompt};
use crate::shell::XcVoxelShell;

pub fn open_new(shell: &Entity<XcVoxelShell>, window: &mut Window, cx: &mut App) {
    open(shell, None, window, cx);
}

pub fn open_rename(shell: &Entity<XcVoxelShell>, name: &str, window: &mut Window, cx: &mut App) {
    open(shell, Some(name.to_string()), window, cx);
}

fn open(shell: &Entity<XcVoxelShell>, current: Option<String>, window: &mut Window, cx: &mut App) {
    let state = &shell.read(cx).state;
    let is_new = current.is_none();
    let prompt = Prompt {
        title: state.t(if is_new { "category.new_title" } else { "category.rename_title" }),
        placeholder: state.t("category.name"),
        value: current.as_deref().map(|name| state.group_label(name)).unwrap_or_default(),
        confirm: state.t(if is_new { "action.create" } else { "action.save" }),
        ..Prompt::default()
    };
    let for_submit = shell.clone();
    prompt::open(
        shell,
        prompt,
        move |name, _, cx| {
            for_submit.update(cx, |shell, cx| {
                if shell.state.group_name_taken(name, current.as_deref()) {
                    return Err(shell.state.t("category.exists"));
                }
                match &current {
                    Some(current) => shell.state.rename_group(current, name),
                    None => shell.state.create_group(name),
                }
                cx.notify();
                Ok(())
            })
        },
        window,
        cx,
    );
}
