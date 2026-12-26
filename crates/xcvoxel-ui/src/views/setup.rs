//! The setup: language, theme and sign-in. It is shown instead of the launcher until somebody is
//! signed in.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString, div, px};

use crate::assets::{backdrop, logo};
use crate::components::{HoverUnless as _, button, hint, page_title, pressable, small_icon, u};
use crate::plates::Backdrop;
use crate::shell::XcVoxelShell;
use crate::state::{LauncherState, SetupStep};
use crate::views::settings::theme_cards;
use crate::views::sign_in::sign_in;

/// Color of the blocks next to the steps.
const BLOCKS: &str = "#0a6c86";

pub fn render(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> AnyElement {
    use SetupStep::{Account, Language, Theme};
    let state = &shell.state;
    let p = state.palette;
    let step = state.setup;
    let (title, explanation, content) = match step {
        Language => ("setup.language", "setup.language_hint", languages(state, cx)),
        Theme => ("setup.theme", "setup.theme_hint", theme_cards(state, cx).into_any_element()),
        Account => ("setup.account", "setup.account_hint", account(state, cx)),
    };

    let go = |id: &'static str, label: &str, to: SetupStep, cx: &mut Context<XcVoxelShell>| {
        button(id).label(state.t(label)).on_click(cx.listener(move |this, _, _, cx| {
            this.state.setup = to;
            cx.notify();
        }))
    };
    let (back, next) = match step {
        Language => (None, Some(Theme)),
        Theme => (Some(Language), Some(Account)),
        Account => (Some(Theme), None),
    };
    let dots = [Language, Theme, Account].map(|one| {
        let is_open = one == step;
        let color = if is_open { p.accent_aqua } else { p.border_strong };
        div().h(u(6.0)).w(u(if is_open { 20.0 } else { 6.0 })).rounded_full().bg(color)
    });
    let footer = h_flex()
        .flex_none()
        .h(u(72.0))
        .px(u(48.0))
        .gap(u(10.0))
        .child(h_flex().flex_1().gap(u(6.0)).children(dots))
        .children(back.map(|to| go("setup-back", "nav.back", to, cx)))
        .children(next.map(|to| go("setup-next", "action.next", to, cx).primary()));

    let brand = v_flex()
        .relative()
        .flex_none()
        .w(u(320.0))
        .h_full()
        .items_center()
        .justify_center()
        .child(backdrop(Backdrop::Plate, BLOCKS, "", px(0.0)))
        .child(div().relative().child(logo(u(120.0))));
    let page = v_flex().id(title).flex_1().min_h_0().overflow_y_scrollbar().child(
        v_flex()
            .w_full()
            .max_w(u(700.0))
            .px(u(48.0))
            .pt(u(56.0))
            .pb(u(24.0))
            .gap(u(24.0))
            .child(
                v_flex()
                    .gap(u(6.0))
                    .child(page_title(state.t(title), p))
                    .child(hint(state.t(explanation), p)),
            )
            .child(content),
    );
    h_flex()
        .flex_1()
        .min_h_0()
        .items_start()
        .bg(p.bg_base)
        .child(brand)
        .child(v_flex().flex_1().min_w_0().h_full().child(page).child(footer))
        .into_any_element()
}

fn languages(state: &LauncherState, cx: &mut Context<XcVoxelShell>) -> AnyElement {
    let p = state.palette;
    let entries = state.locales.list().iter().map(|locale| {
        let (code, name) = (locale.code.clone(), SharedString::from(locale.name.clone()));
        let selected = code == state.config.locale;
        pressable(SharedString::from(format!("language-{code}")), name.clone(), p)
            .aria_selected(selected)
            .flex()
            .items_center()
            .justify_between()
            .h(u(56.0))
            .px(u(18.0))
            .rounded(p.radius_md)
            .bg(p.bg_surface)
            .border_2()
            .when(selected, |el| el.border_color(p.accent_aqua))
            .hover_unless(selected, move |s| s.border_color(p.border_strong))
            .child(name)
            .when(selected, |el| el.child(small_icon(IconName::Check).text_color(p.accent_aqua)))
            .on_click(cx.listener(move |this, _, window, cx| this.set_locale(&code, window, cx)))
    });
    v_flex().gap(u(10.0)).children(entries).into_any_element()
}

fn account(state: &LauncherState, cx: &mut Context<XcVoxelShell>) -> AnyElement {
    let look_around = state.not_approved.then(|| {
        h_flex()
            .gap(u(14.0))
            .child(
                button("look-around")
                    .label(state.t("setup.look_around"))
                    .on_click(cx.listener(|this, _, _, cx| this.look_around(cx))),
            )
            .child(hint(state.t("setup.look_around_hint"), state.palette))
    });
    v_flex().gap(u(20.0)).child(sign_in(state, cx)).children(look_around).into_any_element()
}
