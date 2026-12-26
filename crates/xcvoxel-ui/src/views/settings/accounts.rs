//! Microsoft accounts.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Bounds, ClipboardItem, Context, Pixels, SharedString, Window, black, canvas, div,
    fill, point, px, size, white,
};
use qrcode::{Color, QrCode};
use xcvoxel_auth::{AccountRecord, DeviceCodePrompt};

use crate::components::{
    NeedsInternet as _, account_head, badge, button, card, card_row, hint, icon_button,
    section_title, setting_row, u,
};
use crate::dialogs;
use crate::shell::XcVoxelShell;
use crate::state::LauncherState;

pub fn render(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> AnyElement {
    let state = &shell.state;
    let p = state.palette;
    let active_id = state.active_account().map(|account| account.id.clone());

    let accounts = if state.accounts.is_empty() {
        card(p).child(
            card_row(p).child(
                v_flex()
                    .gap(u(2.0))
                    .child(state.t("accounts.none"))
                    .child(hint(state.t("accounts.none_hint"), p)),
            ),
        )
    } else {
        card(p).children(state.accounts.iter().map(|account| {
            account_row(state, account, active_id.as_ref() == Some(&account.id), cx)
        }))
    };

    let microsoft = if state.auth_in_progress {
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
        button("add-microsoft")
            .primary()
            .label(state.t("accounts.sign_in"))
            .needs_internet(state)
            .on_click(cx.listener(|this, _, _, cx| this.start_microsoft_login(cx)))
            .into_any_element()
    };

    v_flex()
        .gap(u(20.0))
        .child(accounts)
        .children(state.auth_error.clone().map(|error| {
            div()
                .px(u(16.0))
                .py(u(12.0))
                .rounded(p.radius_md)
                .bg(p.status_danger.alpha(0.12))
                .child(error)
        }))
        .children(state.device_code_prompt.as_ref().map(|code| device_code(state, code, cx)))
        .child(card(p).child(setting_row(
            state.t("accounts.add_microsoft"),
            Some(state.t("accounts.add_microsoft_hint")),
            microsoft,
            p,
        )))
        .into_any_element()
}

fn account_row(
    state: &LauncherState,
    account: &AccountRecord,
    active: bool,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = state.palette;
    let (use_id, remove_id, name) =
        (account.id.clone(), account.id.clone(), account.username.clone());
    let entity = cx.entity();

    card_row(p)
        .child(account_head(account, 38.0, p))
        .child(div().flex_1().min_w_0().truncate().child(account.username.clone()))
        .child(if active {
            badge(state.t("accounts.active"), p.accent_aqua).into_any_element()
        } else {
            button(SharedString::from(format!("use-{use_id}")))
                .label(state.t("accounts.use"))
                .on_click(cx.listener(move |this, _, _, cx| this.use_account(&use_id, cx)))
                .into_any_element()
        })
        .child(
            icon_button(
                SharedString::from(format!("remove-{remove_id}")),
                state.t("action.remove"),
                IconName::Trash,
                p,
            )
            .on_click(move |_, window, cx| {
                dialogs::confirm_remove_account(&entity, &remove_id, &name, window, cx);
            }),
        )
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
    let (code, link) = (prompt.user_code.clone(), prompt.link());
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
