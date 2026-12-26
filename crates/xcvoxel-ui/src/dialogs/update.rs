//! A new version of the launcher.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity, Window, px};

use super::form_body;
use crate::components::{Disableable as _, button, hint, u};
use crate::rich_text::{RichText, rich_text};
use crate::shell::XcVoxelShell;

pub fn open(shell: &Entity<XcVoxelShell>, window: &mut Window, cx: &mut App) {
    let state = &shell.read(cx).state;
    let Some(new) = state.update.clone() else {
        return;
    };
    let title = state.tf("update.title", &[("version", &new.release.version.to_string())]);
    let (later, install, page) =
        (state.t("update.later"), state.t("update.install"), state.t("update.page"));
    let (managed, busy_hint) = (state.t("update.managed"), state.t("update.busy"));
    let p = state.palette;
    let shell = shell.clone();
    let notes = RichText::markdown(&new.release.notes);

    window.open_dialog(cx, move |dialog, _, cx| {
        let busy = shell.read(cx).is_busy(cx);
        let address = new.release.page.clone();
        let show_page = button("update-page").label(page.clone()).on_click(move |_, _, cx| {
            if address.starts_with("https://") {
                cx.open_url(&address);
            }
        });
        let shell = shell.clone();
        let update =
            button("update-install").primary().label(install.clone()).disabled(busy).on_click(
                move |_, window, cx| {
                    window.close_dialog(cx);
                    shell.update(cx, |shell, cx| shell.install_update(window, cx));
                },
            );
        dialog.title(title.clone()).w(px(560.0)).child(
            form_body()
                .child(
                    v_flex()
                        .id("update-notes")
                        .max_h(u(340.0))
                        .overflow_y_scrollbar()
                        .child(v_flex().pr(u(12.0)).child(rich_text("notes", &notes, p))),
                )
                .when(!new.can_install, |body| body.child(hint(managed.clone(), p)))
                .when(new.can_install && busy, |body| body.child(hint(busy_hint.clone(), p)))
                .child(
                    h_flex()
                        .justify_end()
                        .gap(u(8.0))
                        .child(
                            button("update-later")
                                .ghost()
                                .label(later.clone())
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(show_page)
                        .when(new.can_install, |footer| footer.child(update)),
                ),
        )
    });
}
