//! Version of the launcher, updates and licenses.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString};
use xcvoxel_app::VERSION;

use crate::assets::logo;
use crate::backend;
use crate::components::{
    Disableable as _, NeedsInternet as _, button, card, hint, page_title, setting_row, switch, u,
};
use crate::dialogs;
use crate::shell::XcVoxelShell;
use crate::state::{LauncherState, UpdateCheck};

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
/// Whoever publishes the launcher. Mojang wants that to be easy to find.
const CONTACT: &str = "erikselesnev31@gmail.com";

pub fn render(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> AnyElement {
    let state = &shell.state;
    let p = state.palette;

    let head = h_flex().gap(u(16.0)).child(logo(u(56.0))).child(
        v_flex()
            .child(page_title("XCVoxel", p))
            .child(hint(state.tf("about.version", &[("version", VERSION)]), p)),
    );

    let link = |id: &'static str, key: &str, address: String| {
        let shown =
            address.trim_start_matches("https://").trim_start_matches("mailto:").to_string();
        let open = button(id)
            .label(state.t("action.open"))
            .on_click(move |_, _, cx| cx.open_url(&address));
        setting_row(state.t(key), Some(shown.into()), open, p)
    };
    let entity = cx.entity();
    let licenses = button("licenses")
        .label(state.t("action.show"))
        .on_click(move |_, window, cx| dialogs::licenses::open(&entity, window, cx));

    v_flex()
        .gap(u(20.0))
        .child(head)
        .when(backend::launcher(cx).knows_releases(), |page| page.child(updates(state, cx)))
        .child(
            card(p)
                .child(link("source", "about.source", REPOSITORY.to_string()))
                .child(link("issues", "about.issues", format!("{REPOSITORY}/issues")))
                .child(link("contact", "about.contact", format!("mailto:{CONTACT}")))
                .child(setting_row(
                    state.t("about.licenses"),
                    Some(state.t("about.licenses_hint")),
                    licenses,
                    p,
                )),
        )
        .child(hint(state.t("about.disclaimer"), p))
        .into_any_element()
}

fn updates(state: &LauncherState, cx: &mut Context<XcVoxelShell>) -> impl IntoElement + use<> {
    let p = state.palette;
    let automatic = switch("look-for-updates")
        .accessibility_label(state.t("about.updates"))
        .checked(state.config.look_for_updates)
        .on_click(cx.listener(|this, checked: &bool, _, cx| {
            this.state.config.look_for_updates = *checked;
            this.state.save_config();
            cx.notify();
        }));

    let (found, control): (SharedString, _) = if let Some(new) = &state.update {
        let version = new.release.version.to_string();
        let entity = cx.entity();
        let show = button("show-update")
            .label(state.t("action.show"))
            .on_click(move |_, window, cx| dialogs::update::open(&entity, window, cx));
        (state.tf("update.available", &[("version", &version)]), show)
    } else {
        let checking = state.update_check == UpdateCheck::Running;
        let check = button("check-update")
            .label(state.t("about.check"))
            .needs_internet(state)
            .loading(checking)
            .disabled(checking)
            .on_click(cx.listener(|this, _, _, cx| this.look_for_update(cx)));
        let result = match &state.update_check {
            UpdateCheck::NotYet | UpdateCheck::Running => state.t("about.not_checked"),
            UpdateCheck::Done => state.t("about.up_to_date"),
            UpdateCheck::Failed(error) => state.tf("about.check_failed", &[("error", error)]),
        };
        (result, check)
    };
    card(p).child(setting_row(state.t("about.new_version"), Some(found), control, p)).child(
        setting_row(state.t("about.updates"), Some(state.t("about.updates_hint")), automatic, p),
    )
}
