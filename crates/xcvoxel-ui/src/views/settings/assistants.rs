//! Ways to use the launcher without its window: AI assistants and the command line.

use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, ClipboardItem, Context, SharedString};
use xcvoxel_app::{Assistant, command_line, mcp_entry, set_in_terminals};

use crate::backend;
use crate::components::{button, card, card_row, hint, section_title, setting_row, switch, u};
use crate::shell::XcVoxelShell;
use crate::state::{LauncherState, NoticeKind};

pub fn render(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> AnyElement {
    let state = &shell.state;
    let p = state.palette;

    let others = setting_row(
        state.t("assistants.other"),
        Some(state.t("assistants.other_hint")),
        button("copy-mcp-entry").label(state.t("action.copy")).on_click(cx.listener(
            |this, _, _, cx| {
                if let Some(entry) = this.state.check(mcp_entry()) {
                    this.copy(entry, cx);
                }
            },
        )),
        p,
    );
    let assistants = card(p)
        .when(state.assistants.is_empty(), |card| {
            card.child(card_row(p).child(hint(state.t("assistants.none"), p)))
        })
        .children(state.assistants.iter().map(|assistant| assistant_row(state, assistant, cx)))
        .child(others);

    let command = command_line().unwrap_or_default().join(" ");
    let copied = command.clone();
    let program = setting_row(
        "xcvoxel-cli",
        Some(command.into()),
        button("copy-command-line")
            .label(state.t("action.copy"))
            .on_click(cx.listener(move |this, _, _, cx| this.copy(copied.clone(), cx))),
        p,
    );
    let terminals = state.in_terminals.map(|known| {
        let title = state.t("command_line.terminals");
        let switch = switch("in-terminals")
            .accessibility_label(title.clone())
            .checked(known)
            .on_click(cx.listener(|_, on: &bool, _, cx| {
                let on = *on;
                let work = move |_| set_in_terminals(on);
                backend::run_blocking(cx, work, |shell: &mut XcVoxelShell, done, cx| {
                    if let Err(err) = done {
                        let title = shell.state.t("command_line.failed");
                        shell.state.notify(NoticeKind::Error, title, Some(err.to_string()));
                    }
                    shell.read_assistants(cx);
                })
                .detach();
            }));
        setting_row(title, Some(state.t("command_line.terminals_hint")), switch, p)
    });

    let part = |title: &str, explanation: &str| {
        v_flex()
            .gap(u(4.0))
            .child(section_title(state.t(title), p))
            .child(hint(state.t(explanation), p))
    };
    v_flex()
        .gap(u(28.0))
        .child(
            v_flex()
                .gap(u(12.0))
                .child(part("assistants.title", "assistants.hint"))
                .child(assistants),
        )
        .child(
            v_flex()
                .gap(u(12.0))
                .child(part("command_line.title", "command_line.hint"))
                .child(card(p).child(program).children(terminals)),
        )
        .into_any_element()
}

fn assistant_row(
    state: &LauncherState,
    assistant: &Assistant,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let clicked = assistant.clone();
    let switch = switch(SharedString::from(format!("assistant-{}", assistant.name)))
        .accessibility_label(assistant.name)
        .checked(assistant.connected)
        .on_click(cx.listener(move |_, on: &bool, _, cx| {
            let (on, assistant) = (*on, clicked.clone());
            let name = assistant.name;
            let work = move |_| assistant.connect(on);
            backend::run_blocking(cx, work, move |shell: &mut XcVoxelShell, done, cx| {
                let state = &mut shell.state;
                let name = [("name", name)];
                if let Err(err) = done {
                    let title = state.tf("assistants.failed", &name);
                    state.notify(NoticeKind::Error, title, Some(err.to_string()));
                } else if on {
                    let title = state.tf("assistants.connected", &name);
                    let restart = state.t("assistants.restart").to_string();
                    state.notify(NoticeKind::Success, title, Some(restart));
                }
                shell.read_assistants(cx);
            })
            .detach();
        }));
    setting_row(assistant.name, None, switch, state.palette)
}

impl XcVoxelShell {
    fn copy(&mut self, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let title = self.state.t("card.copied");
        self.state.notify(NoticeKind::Success, title, None);
        cx.notify();
    }
}
