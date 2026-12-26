//! Microsoft accounts.

use gpui_kit::assets::IconName;
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, div};
use xcvoxel_auth::AccountRecord;

use crate::components::{account_head, badge, button, card, card_row, hint, icon_button, u};
use crate::dialogs;
use crate::shell::XcVoxelShell;
use crate::state::LauncherState;
use crate::views::sign_in::sign_in;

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

    v_flex().gap(u(20.0)).child(accounts).child(sign_in(state, cx)).into_any_element()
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
