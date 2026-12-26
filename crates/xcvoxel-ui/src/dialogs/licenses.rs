//! Licenses of the launcher and of everything it contains.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Window, px};

use super::form_body;
use crate::components::u;
use crate::rich_text::{RichText, rich_text};
use crate::shell::XcVoxelShell;

const NOTICES: &str = include_str!("../../../../THIRD_PARTY_NOTICES.md");

pub fn open(shell: &Entity<XcVoxelShell>, window: &mut Window, cx: &mut App) {
    let state = &shell.read(cx).state;
    let (title, p) = (state.t("about.licenses"), state.palette);
    // The heading is the title of the dialog already.
    let text = RichText::markdown(NOTICES.split_once('\n').map_or(NOTICES, |(_, rest)| rest));
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title(title.clone()).w(px(720.0)).child(
            form_body().child(
                v_flex()
                    .id("licenses-text")
                    .h(u(460.0))
                    .overflow_y_scrollbar()
                    .child(v_flex().pr(u(14.0)).child(rich_text("text", &text, p))),
            ),
        )
    });
}
