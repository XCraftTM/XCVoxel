//! Keyboard shortcuts.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, KeystrokeEvent, Subscription, Window};

use crate::components::{button, card, hint, icon_button, setting_row, u};
use crate::keys::{self, SHORTCUTS};
use crate::shell::XcVoxelShell;
use crate::state::NoticeKind;

/// Waits for the new keys of a shortcut.
pub struct Recording {
    shortcut: usize,
    _listener: Subscription,
}

pub fn render(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> AnyElement {
    let state = &shell.state;
    let p = state.palette;
    let rows = SHORTCUTS.iter().enumerate().map(|(ix, shortcut)| {
        let is_recorded = shell.recording.as_ref().is_some_and(|record| record.shortcut == ix);
        let label = match is_recorded {
            true => state.t("keys.press"),
            false => keys::label(shortcut.keys(&state.config), state, cx),
        };
        let reset = shortcut.is_changed(&state.config).then(|| {
            icon_button(("reset-keys", ix), state.t("keys.reset"), IconName::RotateCcw, p)
                .on_click(cx.listener(move |this, _, _, cx| this.set_shortcut(ix, None, cx)))
        });
        let change = button(shortcut.id)
            .min_w(u(130.0))
            .label(label)
            .when(is_recorded, |button| button.primary())
            .on_click(cx.listener(move |this, _, window, cx| this.record(ix, window, cx)));
        let control = h_flex().h(u(34.0)).gap(u(6.0)).children(reset).child(change);
        setting_row(state.t(shortcut.label), None, control, p)
    });
    let ctrl = if cfg!(target_os = "macos") { "⌘".into() } else { state.t("keys.ctrl") };
    v_flex()
        .gap(u(14.0))
        .child(hint(state.tf("keys.hint", &[("ctrl", &ctrl)]), p))
        .child(card(p).children(rows))
        .into_any_element()
}

impl XcVoxelShell {
    /// Take the next keys for a shortcut instead of doing what they stand for.
    fn record(&mut self, shortcut: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (shell, own_window) = (cx.weak_entity(), window.window_handle());
        let listener = cx.intercept_keystrokes(move |event: &KeystrokeEvent, window, cx| {
            let pressed = &event.keystroke;
            let is_plain = !pressed.modifiers.modified();
            let new = match pressed.key.as_str() {
                "escape" if is_plain => None,
                "backspace" | "delete" if is_plain => Some(String::new()),
                _ => match keys::usable(pressed, cx) {
                    Some(keys) => Some(keys),
                    // It does not work with these, so wait for others.
                    None => return cx.stop_propagation(),
                },
            };
            if window.window_handle() != own_window {
                return;
            }
            cx.stop_propagation();
            let _ = shell.update(cx, |shell, cx| {
                // Not dropped right away, because this runs inside of the listener.
                if let Some(recording) = shell.recording.take() {
                    cx.defer(move |_| drop(recording));
                }
                if let Some(keys) = new {
                    shell.set_shortcut(shortcut, Some(&keys), cx);
                }
                cx.notify();
            });
        });
        self.recording = Some(Recording { shortcut, _listener: listener });
        cx.notify();
    }

    /// Give a shortcut other keys, or its own again.
    fn set_shortcut(&mut self, shortcut: usize, keys: Option<&str>, cx: &mut Context<Self>) {
        let robbed = SHORTCUTS[shortcut].set(keys, &mut self.state.config);
        self.state.save_config();
        keys::bind(&self.state.config, cx);
        if let Some(robbed) = robbed {
            let name = self.state.t(robbed.label);
            let title = self.state.tf("keys.taken", &[("action", &name)]);
            self.state.notify(NoticeKind::Info, title, None);
        }
        cx.notify();
    }
}
