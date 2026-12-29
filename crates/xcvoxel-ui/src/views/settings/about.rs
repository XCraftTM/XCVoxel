//! Version of the launcher, updates and licenses.

use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, SharedString};
use xcvoxel_app::display_version;
use xcvoxel_core::UpdateChannel;

use crate::assets::logo;
use crate::backend;
use crate::components::{
    Disableable as _, NeedsInternet as _, button, card, hint, page_title, segmented, setting_row,
    switch, u,
};
use crate::dialogs;
use crate::shell::XcVoxelShell;
use crate::state::{LauncherState, UpdateCheck};

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
/// Whoever publishes the launcher. Mojang wants that to be easy to find.
const CONTACT: &str = "erikselesnev31@gmail.com";

const CHANNELS: [(UpdateChannel, &str); 2] = [
    (UpdateChannel::Stable, "about.channel_stable"),
    (UpdateChannel::Nightly, "about.channel_nightly"),
];

pub fn render(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> AnyElement {
    let state = &shell.state;
    let p = state.palette;
    let version = display_version();

    let head = h_flex().gap(u(16.0)).child(logo(u(56.0))).child(
        v_flex()
            .child(page_title("XCVoxel", p))
            .child(hint(state.tf("about.version", &[("version", &version)]), p)),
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
            if *checked && this.state.update_check == UpdateCheck::NotYet {
                this.look_for_update(cx);
            }
            cx.notify();
        }));

    let auto_download = switch("auto-download-updates")
        .accessibility_label(state.t("about.auto_download"))
        .checked(state.config.auto_download_updates)
        .disabled(!state.config.look_for_updates)
        .on_click(cx.listener(|this, checked: &bool, _, cx| {
            this.set_auto_download_updates(*checked, cx);
        }));

    let channel_row = backend::launcher(cx).has_update_channel(UpdateChannel::Nightly).then(|| {
        let active = state.active_update_channel();
        let control = segmented(
            "update-channel",
            CHANNELS.map(|(_, key)| state.t(key)),
            CHANNELS.iter().position(|(ch, _)| *ch == active),
            p,
            cx.listener(|this, ix: &usize, _, cx| {
                this.set_update_channel(CHANNELS[*ix].0, cx);
            }),
        );
        setting_row(state.t("about.channel"), Some(state.t("about.channel_hint")), control, p)
    });

    let (found, control): (SharedString, AnyElement) = if let Some(staged) = &state.staged_update {
        let version = staged.release.version.to_string();
        let entity = cx.entity();
        let details = button("show-update")
            .ghost()
            .label(state.t("action.details"))
            .on_click(move |_, window, cx| dialogs::update::open(&entity, window, cx));
        let restart = button("restart-update")
            .primary()
            .label(state.t("update.restart"))
            .on_click(cx.listener(|this, _, _, cx| this.apply_staged_update(cx)));
        let controls = h_flex().gap(u(8.0)).child(details).child(restart).into_any_element();
        (state.tf("update.ready_version", &[("version", &version)]), controls)
    } else if let Some(task) = state.launcher_update_task() {
        let show = button("show-update-download")
            .label(state.t("nav.downloads"))
            .on_click(cx.listener(|this, _, _, cx| this.show_downloads(true, cx)))
            .into_any_element();
        (state.task_title(&task.kind), show)
    } else if let Some(new) = &state.update {
        let version = new.release.version.to_string();
        let entity = cx.entity();
        let show = button("show-update")
            .label(state.t("action.show"))
            .on_click(move |_, window, cx| dialogs::update::open(&entity, window, cx))
            .into_any_element();
        (state.tf("update.available", &[("version", &version)]), show)
    } else {
        let checking = state.update_check == UpdateCheck::Running;
        let check = button("check-update")
            .label(state.t("about.check"))
            .needs_internet(state)
            .loading(checking)
            .disabled(checking)
            .on_click(cx.listener(|this, _, _, cx| this.look_for_update(cx)))
            .into_any_element();
        let result = match &state.update_check {
            UpdateCheck::NotYet | UpdateCheck::Running => state.t("about.not_checked"),
            UpdateCheck::Done => state.t("about.up_to_date"),
            UpdateCheck::Failed(error) => state.tf("about.check_failed", &[("error", error)]),
        };
        (result, check)
    };

    card(p)
        .child(setting_row(state.t("about.new_version"), Some(found), control, p))
        .children(channel_row)
        .child(setting_row(
            state.t("about.updates"),
            Some(state.t("about.updates_hint")),
            automatic,
            p,
        ))
        .child(setting_row(
            state.t("about.auto_download"),
            Some(state.t("about.auto_download_hint")),
            auto_download,
            p,
        ))
}
