//! Name and address of a multiplayer server.

use std::rc::Rc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Window, px};
use xcvoxel_instance::ServerEntry;

use super::{form_body, form_footer};
use crate::components::labeled_input;
use crate::shell::XcVoxelShell;

pub fn open(
    shell: &Entity<XcVoxelShell>,
    entry: Option<ServerEntry>,
    save: impl Fn(String, String, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let state = &shell.read(cx).state;
    let is_new = entry.is_none();
    let title = state.t(if is_new { "servers.add" } else { "servers.edit" });
    let labels = [state.t("servers.name"), state.t("servers.address")];
    let (cancel, confirm) = (state.t("action.cancel"), state.t("action.save"));
    let p = state.palette;
    let (old_name, old_address) =
        entry.map(|entry| (entry.name, entry.address)).unwrap_or_default();
    let name = cx.new(|cx| {
        InputState::new(window, cx).placeholder("Minecraft Server").default_value(old_name)
    });
    let address = cx.new(|cx| {
        InputState::new(window, cx).placeholder("play.example.org").default_value(old_address)
    });
    let first = if is_new { address.clone() } else { name.clone() };

    let submit = {
        let (name, address) = (name.clone(), address.clone());
        Rc::new(move |_: &mut Window, cx: &mut App| {
            let address = address.read(cx).value().trim().to_string();
            if address.is_empty() || address.contains(char::is_whitespace) {
                return false;
            }
            let name = match name.read(cx).value().trim() {
                "" => address.clone(),
                name => name.to_string(),
            };
            save(name, address, cx);
            true
        })
    };
    window.open_dialog(cx, move |dialog, _, _| {
        let field = |label, input: &Entity<InputState>| labeled_input(label, Input::new(input), p);
        let [name_label, address_label] = labels.clone();
        let (on_ok, on_click) = (submit.clone(), submit.clone());
        dialog
            .title(title.clone())
            .w(px(440.0))
            .on_ok(move |_, window, cx| on_ok(window, cx))
            .child(
                form_body()
                    .child(field(address_label, &address))
                    .child(field(name_label, &name))
                    .child(form_footer(cancel.clone(), confirm.clone(), move |window, cx| {
                        on_click(window, cx)
                    })),
            )
    });
    first.update(cx, |input, cx| input.focus(window, cx));
}
