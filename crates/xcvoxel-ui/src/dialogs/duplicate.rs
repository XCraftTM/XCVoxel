//! Selective instance duplication dialog with quick categories and granular file picker.

use gpui_kit::accesskit::Role;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Task, Window, div, px};
use xcvoxel_app::{DuplicateGroup, DuplicateOptions, duplicate_entries};
use xcvoxel_core::InstanceRecord;

use super::new_instance::category_choice;
use super::{form_body, form_footer};
use crate::backend;
use crate::components::{
    button, checkbox, hint, icon_button, labeled_input, pressable, small_icon, u,
};
use crate::file_choice::{Choice, FileChoice};
use crate::shell::XcVoxelShell;
use crate::skeleton;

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
    show_files: bool,
    files_customized: bool,
    files: Option<FileChoice>,
    _task: Task<()>,
}

pub fn open(shell: &Entity<XcVoxelShell>, id: &str, window: &mut Window, cx: &mut App) {
    let state = &shell.read(cx).state;
    let Some(inst) = state.instance(id).cloned() else {
        return;
    };
    let title = state.tf("duplicate.title", &[("name", &inst.name)]);
    let default_name = state.tf("instance.copy_name", &[("name", &inst.name)]).to_string();
    let group = inst.group_name.clone();
    let game_dir = state.game_dir(&inst);
    let name = cx.new(|cx| InputState::new(window, cx).default_value(default_name));
    let form = cx.new(|cx| DuplicateForm {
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
        show_files: false,
        files_customized: false,
        files: None,
        _task: backend::run_blocking(
            cx,
            move |_| {
                let entries = duplicate_entries(&game_dir);
                FileChoice::new(&game_dir, entries)
            },
            |this: &mut DuplicateForm, mut files, _| {
                this.apply_groups_to(&mut files);
                this.files = Some(files);
            },
        ),
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title(title.clone()).w(px(500.0)).child(form.clone())
    });
}

impl DuplicateForm {
    fn group_flag(&self, group: DuplicateGroup) -> bool {
        match group {
            DuplicateGroup::ModsAndConfigs => self.mods_and_configs,
            DuplicateGroup::Worlds => self.worlds,
            DuplicateGroup::Packs => self.packs,
            DuplicateGroup::Screenshots => self.screenshots,
            DuplicateGroup::Logs => self.logs,
        }
    }

    fn set_group_flag(&mut self, group: DuplicateGroup, on: bool) {
        match group {
            DuplicateGroup::ModsAndConfigs => self.mods_and_configs = on,
            DuplicateGroup::Worlds => self.worlds = on,
            DuplicateGroup::Packs => self.packs = on,
            DuplicateGroup::Screenshots => self.screenshots = on,
            DuplicateGroup::Logs => self.logs = on,
        }
        if let Some(files) = &mut self.files {
            Self::apply_one_group(files, group, on);
        }
    }

    fn apply_groups_to(&self, files: &mut FileChoice) {
        for group in [
            DuplicateGroup::ModsAndConfigs,
            DuplicateGroup::Worlds,
            DuplicateGroup::Packs,
            DuplicateGroup::Screenshots,
            DuplicateGroup::Logs,
        ] {
            Self::apply_one_group(files, group, self.group_flag(group));
        }
    }

    fn apply_one_group(files: &mut FileChoice, group: DuplicateGroup, on: bool) {
        let names = files.top_level_names();
        for name in names {
            if group.matches(&name) {
                files.set_selected(&name, on);
            }
        }
    }

    fn group_choice(&self, group: DuplicateGroup) -> Choice {
        if let Some(files) = &self.files
            && let Some(choice) = files.group_choice(|name| group.matches(name))
        {
            return choice;
        }
        if self.group_flag(group) { Choice::All } else { Choice::None }
    }

    fn submit(&self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let typed = self.name.read(cx).value().trim().to_string();
        let name = if typed.is_empty() { self.inst.name.clone() } else { typed };
        let selected_files =
            self.files.as_ref().filter(|_| self.files_customized).map(FileChoice::selected);
        let options = DuplicateOptions {
            name,
            group: Some(self.group.clone()),
            mods_and_configs: self.mods_and_configs,
            worlds: self.worlds,
            packs: self.packs,
            screenshots: self.screenshots,
            logs: self.logs,
            copy_playtime: self.copy_playtime,
            selected_files,
        };
        let id = self.inst.id.clone();
        self.shell.update(cx, |shell, cx| {
            shell.duplicate_instance_with(&id, options, window, cx);
        });
        true
    }

    fn file_rows(&self, files: &FileChoice, cx: &Context<Self>) -> AnyElement {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        if files.is_empty() {
            return v_flex()
                .id("dup-files")
                .h(u(96.0))
                .items_center()
                .justify_center()
                .rounded(p.radius_md)
                .bg(p.bg_base)
                .child(hint(state.t("duplicate.files_empty"), p))
                .into_any_element();
        }
        let rows = files.rows().into_iter().enumerate().map(|(ix, row)| {
            let choice = files.choice(&row.path);
            let name = SharedString::from(row.name);
            let (for_toggle, for_open) = (row.path.clone(), row.path);
            let arrow = if row.open { IconName::ChevronDown } else { IconName::ChevronRight };
            let label = state.t(if row.open { "action.collapse" } else { "action.expand" });
            h_flex()
                .h(u(28.0))
                .pl(u(6.0 + 20.0 * row.depth as f32))
                .gap(u(6.0))
                .child(div().w(u(24.0)).flex_none().when(row.folder, |el| {
                    el.child(icon_button(("dup-open", ix), label, arrow, p).size(u(24.0)).on_click(
                        cx.listener(move |this, _, _, cx| {
                            if let Some(files) = &mut this.files {
                                files.toggle_open(&for_open);
                            }
                            cx.notify();
                        }),
                    ))
                }))
                .child(
                    pressable(("dup-file", ix), name.clone(), p)
                        .role(Role::CheckBox)
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(u(8.0))
                        .rounded(p.radius_sm)
                        .child(
                            checkbox("dup-choice")
                                .checked(choice == Choice::All)
                                .indeterminate(choice == Choice::Some)
                                .tab_stop(false),
                        )
                        .child(
                            small_icon(if row.folder { IconName::Folder } else { IconName::File })
                                .text_color(p.text_muted),
                        )
                        .child(div().min_w_0().truncate().child(name))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(files) = &mut this.files {
                                files.toggle(&for_toggle);
                                this.files_customized = true;
                            }
                            cx.notify();
                        })),
                )
        });
        v_flex()
            .id("dup-files")
            .h(u(200.0))
            .overflow_y_scrollbar()
            .py(u(6.0))
            .rounded(p.radius_md)
            .bg(p.bg_base)
            .children(rows)
            .into_any_element()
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

        let group_toggle = |id: &'static str, key: &str, group: DuplicateGroup| {
            let choice = self.group_choice(group);
            checkbox(id)
                .label(state.t(key))
                .checked(choice == Choice::All)
                .indeterminate(choice == Choice::Some)
                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                    this.set_group_flag(group, *on);
                    cx.notify();
                }))
        };

        let checks = v_flex()
            .gap(u(8.0))
            .child(div().text_color(p.text_secondary).child(state.t("duplicate.include")))
            .child(
                div()
                    .grid()
                    .grid_cols(2)
                    .gap_x(u(14.0))
                    .gap_y(u(8.0))
                    .child(group_toggle(
                        "dup-mods",
                        "duplicate.mods",
                        DuplicateGroup::ModsAndConfigs,
                    ))
                    .child(group_toggle("dup-worlds", "duplicate.worlds", DuplicateGroup::Worlds))
                    .child(group_toggle("dup-packs", "duplicate.packs", DuplicateGroup::Packs))
                    .child(group_toggle(
                        "dup-shots",
                        "duplicate.screenshots",
                        DuplicateGroup::Screenshots,
                    ))
                    .child(group_toggle("dup-logs", "duplicate.logs", DuplicateGroup::Logs))
                    .child(
                        checkbox("dup-playtime")
                            .label(state.t("duplicate.playtime"))
                            .checked(self.copy_playtime)
                            .on_click(cx.listener(|this, on: &bool, _, cx| {
                                this.copy_playtime = *on;
                                cx.notify();
                            })),
                    ),
            );

        let disclosure_arrow =
            if self.show_files { IconName::ChevronDown } else { IconName::ChevronRight };
        let disclosure_label = state.t("duplicate.custom_files");
        let count_hint = self.files.as_ref().filter(|f| !f.is_empty()).map(|files| {
            let n = files.selected().len().to_string();
            hint(state.tf("duplicate.selected_count", &[("n", &n)]), p)
        });
        let bulk_actions = (self.show_files && self.files.as_ref().is_some_and(|f| !f.is_empty()))
            .then(|| {
                h_flex()
                    .gap(u(4.0))
                    .child(
                        button("dup-select-all")
                            .xsmall()
                            .ghost()
                            .label(state.t("duplicate.select_all"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(files) = &mut this.files {
                                    files.select_all();
                                    this.files_customized = true;
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        button("dup-select-none")
                            .xsmall()
                            .ghost()
                            .label(state.t("duplicate.select_none"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(files) = &mut this.files {
                                    files.clear_all();
                                    this.files_customized = true;
                                }
                                cx.notify();
                            })),
                    )
            });

        let custom_section = v_flex()
            .gap(u(8.0))
            .pt(u(4.0))
            .border_t_1()
            .border_color(p.border_subtle)
            .child(
                h_flex()
                    .items_center()
                    .gap(u(8.0))
                    .child(
                        pressable("dup-toggle-files", disclosure_label.clone(), p)
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(u(6.0))
                            .py(u(4.0))
                            .rounded(p.radius_sm)
                            .text_color(p.text_secondary)
                            .hover(move |s| s.text_color(p.text_primary))
                            .child(small_icon(disclosure_arrow))
                            .child(div().truncate().child(disclosure_label))
                            .children(count_hint)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.show_files = !this.show_files;
                                cx.notify();
                            })),
                    )
                    .children(bulk_actions),
            )
            .when(self.show_files, |el| {
                let picker = match &self.files {
                    Some(files) => self.file_rows(files, cx).into_any_element(),
                    None => {
                        div().h(u(200.0)).child(skeleton::rows(4, 44.0, 0.0, p)).into_any_element()
                    }
                };
                el.child(picker)
            });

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
            .child(custom_section)
            .child(form_footer(cancel, ok, move |window, cx| {
                submit_form.update(cx, |form, cx| form.submit(window, cx))
            }))
    }
}
