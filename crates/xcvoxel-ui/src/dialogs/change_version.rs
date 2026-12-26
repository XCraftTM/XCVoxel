//! Change Minecraft or the mod loader of an instance.

use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt as _;
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, Subscription, Window, px};
use xcvoxel_core::{LoaderKind, McVersion};

use super::{form_body, form_footer};
use crate::components::notice_box;
use crate::shell::XcVoxelShell;
use crate::views::version_picker::{VersionPicked, VersionPicker};

struct ChangeVersion {
    shell: Entity<XcVoxelShell>,
    id: String,
    picker: Entity<VersionPicker>,
    _subscription: Subscription,
}

pub fn open(shell: &Entity<XcVoxelShell>, id: &str, window: &mut Window, cx: &mut App) {
    let state = &shell.read(cx).state;
    let title = state.t("instance.apply_version");
    let Some(inst) = state.instance(id) else {
        return;
    };
    let current = (inst.mc_version.clone(), inst.loader, inst.loader_version.clone());
    let picker = cx.new(|cx| VersionPicker::new(shell, Some(current), window, cx));
    let form = cx.new(|cx| ChangeVersion {
        shell: shell.clone(),
        id: id.to_string(),
        _subscription: cx.subscribe(&picker, |_, _, _: &VersionPicked, cx| cx.notify()),
        picker,
    });
    window.open_dialog(cx, move |dialog, _, _| {
        let submit = form.clone();
        dialog
            .title(title.clone())
            .w(px(580.0))
            .on_ok(move |_, _, cx| submit.update(cx, |form, cx| form.submit(cx)))
            .child(form.clone())
    });
}

impl ChangeVersion {
    fn submit(&self, cx: &mut Context<Self>) -> bool {
        let picker = self.picker.read(cx);
        let Some(version) = picker.version().cloned() else {
            return false;
        };
        let (loader, build) = (picker.loader(), picker.loader_version().cloned());
        self.shell.update(cx, |shell, cx| {
            shell.change_version(&self.id, &version, loader, build, cx);
        });
        true
    }
}

impl Render for ChangeVersion {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let picker = self.picker.read(cx);
        let warning = state.instance(&self.id).zip(picker.version()).and_then(|(inst, version)| {
            let parse = |version: &str| version.parse::<McVersion>().ok();
            let is_other = version.as_ref() != inst.mc_version || picker.loader() != inst.loader;
            if parse(version) < parse(&inst.mc_version) {
                Some((p.status_danger, state.t("instance.older_version")))
            } else if is_other && inst.loader != LoaderKind::Vanilla {
                Some((p.status_warn, state.t("instance.mods_stay")))
            } else {
                None
            }
        });
        let submit = cx.entity();
        form_body()
            .child(self.picker.clone())
            .children(
                warning
                    .map(|(color, text)| notice_box(IconName::TriangleAlert, color, text, None, p)),
            )
            .child(form_footer(state.t("action.cancel"), state.t("action.change"), move |_, cx| {
                submit.update(cx, |form, cx| form.submit(cx))
            }))
    }
}
