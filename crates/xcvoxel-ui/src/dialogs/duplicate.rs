//! Selective instance duplication dialog.

use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, SharedString, Window, div, px};
use xcvoxel_app::DuplicateOptions;
use xcvoxel_core::InstanceRecord;

use super::new_instance::category_choice;
use super::{form_body, form_footer};
use crate::components::{checkbox, labeled_input, u};
use crate::shell::XcVoxelShell;

struct DuplicateForm {
    shell: Entity<XcVoxelShell>,
    inst: InstanceRecord,
    name: Entity<InputState>,
    group: String,
    mods_and_configs: bool,
    worlds: bool,
    packs: bool,
    screenshots: bool,
    logs: bool,
    copy_playtime: bool,
}

pub fn open(shell: &Entity<XcVoxelShell>, id: &str, window: &mut Window, cx: &mut App) {
    let state = &shell.read(cx).state;
    let Some(inst) = state.instance(id).cloned() else {
        return;
    };
    let title = state.tf("duplicate.title", &[("name", &inst.name)]);
    let default_name = state.tf("instance.copy_name", &[("name", &inst.name)]).to_string();
    let group = inst.group_name.clone();
    let name = cx.new(|cx| InputState::new(window, cx).default_value(default_name));
    let form = cx.new(|_| DuplicateForm {
        shell: shell.clone(),
        inst,
        name,
        group,
        mods_and_configs: true,
        worlds: true,
        packs: true,
        screenshots: true,
        logs: false,
        copy_playtime: false,
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title(title.clone()).w(px(460.0)).child(form.clone())
    });
}

impl DuplicateForm {
    fn submit(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let typed = self.name.read(cx).value().trim().to_string();
        let name = if typed.is_empty() { self.inst.name.clone() } else { typed };
        let options = DuplicateOptions {
            name,
            group: Some(self.group.clone()),
            mods_and_configs: self.mods_and_configs,
            worlds: self.worlds,
            packs: self.packs,
            screenshots: self.screenshots,
            logs: self.logs,
            copy_playtime: self.copy_playtime,
        };
        let id = self.inst.id.clone();
        self.shell.update(cx, |shell, cx| {
            shell.duplicate_instance_with(&id, options, window, cx);
        });
        true
    }
}

impl Render for DuplicateForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let this = cx.entity();
        let category = category_choice(state, &self.group, move |group, cx| {
            this.update(cx, |form, cx| {
                form.group = group;
                cx.notify();
            });
        });

        let toggle = |id: &'static str, key: &str, checked: bool, set: fn(&mut Self, bool)| {
            checkbox(id).label(state.t(key)).checked(checked).on_click(cx.listener(
                move |this, on: &bool, _, cx| {
                    set(this, *on);
                    cx.notify();
                },
            ))
        };

        let checks = v_flex()
            .gap(u(8.0))
            .child(div().text_color(p.text_secondary).child(state.t("duplicate.include")))
            .child(toggle("dup-mods", "duplicate.mods", self.mods_and_configs, |f, v| {
                f.mods_and_configs = v;
            }))
            .child(toggle("dup-worlds", "duplicate.worlds", self.worlds, |f, v| f.worlds = v))
            .child(toggle("dup-packs", "duplicate.packs", self.packs, |f, v| f.packs = v))
            .child(toggle("dup-shots", "duplicate.screenshots", self.screenshots, |f, v| {
                f.screenshots = v;
            }))
            .child(toggle("dup-logs", "duplicate.logs", self.logs, |f, v| f.logs = v))
            .child(toggle("dup-playtime", "duplicate.playtime", self.copy_playtime, |f, v| {
                f.copy_playtime = v;
            }));

        let submit_form = cx.entity();
        let (cancel, ok): (SharedString, SharedString) =
            (state.t("action.cancel"), state.t("instance.duplicate"));

        form_body()
            .child(labeled_input(state.t("create.name"), Input::new(&self.name), p))
            .child(
                v_flex()
                    .gap(u(6.0))
                    .child(
                        div()
                            .text_color(p.text_secondary)
                            .child(state.t("instance.settings_category")),
                    )
                    .child(category),
            )
            .child(checks)
            .child(form_footer(cancel, ok, move |window, cx| {
                submit_form.update(cx, |form, cx| form.submit(window, cx))
            }))
    }
}
