//! Signing in with Microsoft, in the setup and in the settings.

use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Bounds, ClipboardItem, Context, Pixels, Window, black, canvas, div, fill, point, px, size,
    white,
};
use qrcode::{Color, QrCode};
use xcvoxel_auth::DeviceCodePrompt;

use crate::components::{NeedsInternet as _, button, card, hint, section_title, setting_row, u};
use crate::motion;
use crate::shell::XcVoxelShell;
use crate::state::LauncherState;

pub fn sign_in(state: &LauncherState, cx: &mut Context<XcVoxelShell>) -> impl IntoElement + use<> {
    let p = state.palette;
    let browser_waiting = state.auth_in_progress && state.device_code_prompt.is_none();
    let microsoft = if browser_waiting {
        let reopen = state.auth_browser_url.clone().map(|url| {
            button("reopen-browser-auth")
                .small()
                .ghost()
                .label(state.t("accounts.open_browser_again"))
                .on_click(move |_, _, cx| cx.open_url(&url))
        });
        h_flex()
            .flex_wrap()
            .gap(u(10.0))
            .child(Spinner::new())
            .child(hint(state.t("accounts.waiting_browser"), p))
            .children(reopen)
            .child(
                button("switch-to-code")
                    .small()
                    .ghost()
                    .label(state.t("accounts.use_code_instead"))
                    .needs_internet(state)
                    .on_click(cx.listener(|this, _, _, cx| this.start_microsoft_login(cx))),
            )
            .child(
                button("cancel-microsoft")
                    .label(state.t("action.cancel"))
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_microsoft_login(cx))),
            )
            .into_any_element()
    } else if state.auth_in_progress {
        h_flex()
            .gap(u(12.0))
            .child(Spinner::new())
            .child(hint(state.t("accounts.waiting"), p))
            .child(
                button("cancel-microsoft")
                    .label(state.t("action.cancel"))
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_microsoft_login(cx))),
            )
            .into_any_element()
    } else {
        h_flex()
            .gap(u(8.0))
            .child(
                button("add-microsoft")
                    .primary()
                    .label(state.t("accounts.sign_in"))
                    .needs_internet(state)
                    .on_click(cx.listener(|this, _, _, cx| this.start_browser_microsoft_login(cx))),
            )
            .child(
                button("add-microsoft-code")
                    .label(state.t("accounts.sign_in_code"))
                    .needs_internet(state)
                    .on_click(cx.listener(|this, _, _, cx| this.start_microsoft_login(cx))),
            )
            .into_any_element()
    };

    let suggest_code = state.auth_suggest_code && !state.auth_in_progress;
    v_flex()
        .w_full()
        .gap(u(20.0))
        .children(state.auth_error.clone().map(|error| {
            let error = v_flex()
                .gap(u(10.0))
                .px(u(16.0))
                .py(u(12.0))
                .rounded(p.radius_md)
                .bg(p.status_danger.alpha(0.12))
                .child(error)
                .when(suggest_code, |el| {
                    el.child(
                        h_flex().child(
                            button("fallback-code")
                                .small()
                                .label(state.t("accounts.use_code_instead"))
                                .needs_internet(state)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.start_microsoft_login(cx)),
                                ),
                        ),
                    )
                });
            motion::enter(error, "auth-error", (0.0, -10.0), cx)
        }))
        .children(state.device_code_prompt.as_ref().map(|code| {
            let code = div().child(device_code(state, code, cx));
            motion::enter(code, "device-code", (0.0, -10.0), cx)
        }))
        .child(card(p).child(setting_row(
            state.t("accounts.add_microsoft"),
            Some(state.t("accounts.add_microsoft_hint")),
            microsoft,
            p,
        )))
}

/// Side of the QR code with its white border: five pixels for each of the 37 squares.
const QR_SIZE: f32 = 185.0;

/// Ways to Microsoft's page, on this computer or on a phone.
fn device_code(
    state: &LauncherState,
    prompt: &DeviceCodePrompt,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement {
    let p = state.palette;
    let (code, link) = (prompt.user_code.clone(), prompt.verification_uri.clone());
    let page = prompt.verification_uri.trim_start_matches("https://www.");
    let here = v_flex()
        .flex_1()
        .min_w(u(260.0))
        .gap(u(12.0))
        .child(section_title(state.t("accounts.code_title"), p))
        .child(hint(state.tf("accounts.code_hint", &[("page", page)]), p))
        .child(
            div()
                .font_family(cx.theme().mono_font_family.clone())
                .text_size(u(28.0))
                .line_height(u(36.0))
                .text_color(p.accent_aqua)
                .child(code.clone()),
        )
        .child(h_flex().child(
            button("open-code-page").primary().label(state.t("accounts.code_open")).on_click({
                let link = link.clone();
                move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
                    cx.open_url(&link);
                }
            }),
        ));
    h_flex()
        .flex_wrap()
        .gap(u(24.0))
        .p(u(20.0))
        .rounded(p.radius_md)
        .bg(p.accent_aqua_soft)
        .children(qr_code(&link))
        .child(here)
}

/// Picture of a link that phones can read. Always dark on white, because many cannot read the
/// opposite.
fn qr_code(link: &str) -> Option<impl IntoElement + use<>> {
    /// Phones need some white around the code.
    const BORDER: usize = 4;
    let code = QrCode::new(link).ok()?;
    let count = code.width() + 2 * BORDER;
    let paint = move |bounds: Bounds<Pixels>, window: &mut Window| {
        // Whole pixels, or there would be thin lines between the squares.
        let scale = window.scale_factor();
        let whole = |length: Pixels| px((f32::from(length) * scale).floor() / scale);
        let side = whole(bounds.size.width / count as f32);
        let free = (bounds.size.width - side * count as f32) / 2.0;
        let start = bounds.origin.map(|at| whole(at + free));
        for (ix, color) in code.to_colors().into_iter().enumerate() {
            if color == Color::Dark {
                let at = |ix: usize| side * (ix + BORDER) as f32;
                let corner = start + point(at(ix % code.width()), at(ix / code.width()));
                window.paint_quad(fill(Bounds::new(corner, size(side, side)), black()));
            }
        }
    };
    let squares = canvas(|_, _, _| {}, move |bounds, _, window, _| paint(bounds, window));
    Some(div().flex_none().size(u(QR_SIZE)).rounded(u(8.0)).bg(white()).child(squares.size_full()))
}
