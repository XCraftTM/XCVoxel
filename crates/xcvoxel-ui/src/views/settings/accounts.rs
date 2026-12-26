//! Microsoft and offline accounts.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::Input;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, ClipboardItem, Context, SharedString, div};
use xcvoxel_auth::{AccountKind, AccountRecord, DeviceCodePrompt};

use crate::components::{
    NeedsInternet as _, account_head, badge, button, card, card_row, hint, icon_button, input_row,
    setting_row, u,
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

    let offline = h_flex()
        .gap(u(8.0))
        .child(
            div().w(u(200.0)).child(
                Input::new(&shell.offline_name_input)
                    .aria_label(state.t("accounts.offline_placeholder")),
            ),
        )
        .child(
            button("add-offline")
                .label(state.t("action.add"))
                .on_click(cx.listener(|this, _, window, cx| this.add_offline_account(window, cx))),
        );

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
        .child(
            card(p)
                .child(setting_row(
                    state.t("accounts.add_microsoft"),
                    Some(state.t("accounts.add_microsoft_hint")),
                    microsoft,
                    p,
                ))
                .child(setting_row(
                    state.t("accounts.add_offline"),
                    Some(state.t("accounts.add_offline_hint")),
                    offline,
                    p,
                )),
        )
        .child(card(p).child(input_row(
            state.t("accounts.client_id"),
            state.t("accounts.client_id_hint"),
            &shell.client_id_input,
            320.0,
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
    let kind = state.t(match account.kind {
        AccountKind::Microsoft => "accounts.microsoft",
        AccountKind::Offline => "accounts.offline",
        AccountKind::AuthlibInjector { .. } => "accounts.custom",
    });
    let entity = cx.entity();

    card_row(p)
        .child(account_head(account, 38.0, p))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().truncate().child(account.username.clone()))
                .child(hint(kind, p)),
        )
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

/// Code the user has to enter on Microsoft's website to finish signing in.
fn device_code(
    state: &LauncherState,
    prompt: &DeviceCodePrompt,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement {
    let p = state.palette;
    let (code, url) = (prompt.user_code.clone(), prompt.verification_uri.clone());
    v_flex()
        .items_center()
        .gap(u(12.0))
        .p(u(24.0))
        .rounded(p.radius_md)
        .bg(p.accent_aqua_soft)
        .child(state.t("accounts.code_title"))
        .child(
            div()
                .font_family(cx.theme().mono_font_family.clone())
                .text_size(u(32.0))
                .line_height(u(40.0))
                .text_color(p.accent_aqua)
                .child(prompt.user_code.clone()),
        )
        .child(button("open-code-page").primary().label(state.t("accounts.code_open")).on_click(
            move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(code.clone()));
                cx.open_url(&url);
            },
        ))
        .child(hint(prompt.verification_uri.clone(), p))
}
