//! Exporting an instance as a modpack.

use gpui_kit::accesskit::Role;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Input, InputState, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, SharedString, Task, Window, div, px};
use xcvoxel_core::{InstanceRecord, clean_file_name};
use xcvoxel_pack::{ExportFormat, ExportOptions, suggested_files};

use super::{form_body, pick_target};
use crate::backend;
use crate::components::{
    Disableable as _, button, checkbox, hint, icon_button, labeled_input, pressable, segmented,
    small_icon, u,
};
use crate::file_choice::{Choice, FileChoice};
use crate::shell::XcVoxelShell;
use crate::skeleton;
use crate::state::NoticeKind;

struct ExportForm {
    shell: Entity<XcVoxelShell>,
    inst: InstanceRecord,
    format: ExportFormat,
    name: Entity<InputState>,
    version: Entity<InputState>,
    summary: Entity<TextareaState>,
    files: Option<FileChoice>,
    _task: Task<()>,
}

pub fn open(shell: &Entity<XcVoxelShell>, id: &str, window: &mut Window, cx: &mut App) {
    let state = &shell.read(cx).state;
    let Some(inst) = state.instance(id).cloned() else {
        return;
    };
    let title = state.tf("export.title", &[("name", &inst.name)]);
    let game_dir = state.game_dir(&inst);
    let input = |value: String, window: &mut Window, cx: &mut App| {
        cx.new(|cx| InputState::new(window, cx).default_value(value))
    };
    let name = input(inst.name.clone(), window, cx);
    let version = input("1.0.0".into(), window, cx);
    let summary = cx.new(|cx| TextareaState::new(window, cx));
    let form = cx.new(|cx| ExportForm {
        shell: shell.clone(),
        inst,
        format: ExportFormat::Mrpack,
        name,
        version,
        summary,
        files: None,
        _task: backend::run_blocking(
            cx,
            move |_| {
                let entries = suggested_files(&game_dir);
                FileChoice::new(&game_dir, entries)
            },
            |this: &mut ExportForm, files, _| this.files = Some(files),
        ),
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title(title.clone()).w(px(580.0)).child(form.clone())
    });
}

fn format_name(format: ExportFormat) -> &'static str {
    match format {
        ExportFormat::Mrpack => "Modrinth",
        ExportFormat::CurseForge => "CurseForge",
        ExportFormat::XcvPack => "XCVoxel",
        ExportFormat::Prism => "Prism",
        ExportFormat::Packwiz => "packwiz",
    }
}

fn format_hint(format: ExportFormat) -> &'static str {
    match format {
        ExportFormat::Mrpack => "export.about_mrpack",
        ExportFormat::CurseForge => "export.about_curseforge",
        ExportFormat::XcvPack => "export.about_xcvpack",
        ExportFormat::Prism => "export.about_prism",
        ExportFormat::Packwiz => "export.about_packwiz",
    }
}

fn file_name(name: &str, version: &str, format: ExportFormat) -> String {
    let name = clean_file_name(&format!("{name} {version}"));
    format!("{}.{}", if name.is_empty() { "modpack" } else { &name }, format.extension())
}

impl ExportForm {
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(files) = &self.files else {
            return;
        };
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        let name = Some(text(&self.name)).filter(|name| !name.is_empty());
        let options = ExportOptions {
            format: self.format,
            name: name.unwrap_or_else(|| self.inst.name.clone()),
            version: text(&self.version),
            summary: self.summary.read(cx).value().trim().to_string(),
            selected: files.selected(),
        };
        let format = options.format;
        let suggestion = file_name(&options.name, &options.version, format);
        let folder = backend::launcher(cx).download_folder().unwrap_or_default();
        let (shell, inst) = (self.shell.clone(), self.inst.clone());
        pick_target(&folder, &suggestion, window, cx, move |target, window, cx| {
            window.close_dialog(cx);
            shell.update(cx, |shell, cx| {
                let title = shell.state.tf("export.job", &[("name", &inst.name)]);
                let job = shell.new_job(title, Some(&inst.id));
                let shown = target.clone();
                shell.start_job(
                    job,
                    |launcher, _| async move {
                        launcher.export_instance(&inst, options, target).await
                    },
                    move |shell, summary, _, cx| {
                        let title = shell.state.t("export.done");
                        let detail = if format == ExportFormat::CurseForge {
                            let linked = summary.linked.to_string();
                            let embedded = summary.embedded.to_string();
                            let counts = shell.state.tf(
                                "export.cf_summary",
                                &[("linked", &linked), ("embedded", &embedded)],
                            );
                            format!("{counts} · {}", shown.display())
                        } else {
                            shown.display().to_string()
                        };
                        shell.state.notify(NoticeKind::Success, title, Some(detail));
                        cx.reveal_path(&shown);
                    },
                    window,
                    cx,
                );
            });
        });
    }

    fn file_rows(&self, files: &FileChoice, cx: &Context<Self>) -> impl IntoElement + use<> {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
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
                    el.child(icon_button(("open", ix), label, arrow, p).size(u(24.0)).on_click(
                        cx.listener(move |this, _, _, cx| {
                            if let Some(files) = &mut this.files {
                                files.toggle_open(&for_open);
                            }
                            cx.notify();
                        }),
                    ))
                }))
                .child(
                    pressable(("file", ix), name.clone(), p)
                        .role(Role::CheckBox)
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(u(8.0))
                        .rounded(p.radius_sm)
                        .child(
                            checkbox("choice")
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
                            }
                            cx.notify();
                        })),
                )
        });
        v_flex()
            .id("export-files")
            .h(u(230.0))
            .overflow_y_scrollbar()
            .py(u(6.0))
            .rounded(p.radius_md)
            .bg(p.bg_base)
            .children(rows)
    }
}

impl Render for ExportForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let field = |key: &str| {
            v_flex().gap(u(6.0)).child(div().text_color(p.text_secondary).child(state.t(key)))
        };
        let formats = ExportFormat::ALL.map(|format| format_name(format).into());
        let selected = ExportFormat::ALL.iter().position(|format| *format == self.format);
        let form = cx.entity();
        let pick_format = move |ix: &usize, _: &mut Window, cx: &mut App| {
            form.update(cx, |form, cx| {
                form.format = ExportFormat::ALL[*ix];
                cx.notify();
            });
        };
        let can_export = self.files.as_ref().is_some_and(|files| !files.selected().is_empty());
        let files = match &self.files {
            Some(files) => self.file_rows(files, cx).into_any_element(),
            None => div().h(u(230.0)).child(skeleton::rows(5, 44.0, 0.0, p)).into_any_element(),
        };
        let cf_no_key = self.format == ExportFormat::CurseForge
            && !backend::launcher(cx).has_curseforge_store();
        form_body()
            .child(
                v_flex()
                    .items_start()
                    .gap(u(8.0))
                    .child(segmented("format", formats, selected, p, pick_format))
                    .child(hint(state.t(format_hint(self.format)), p))
                    .when(cf_no_key, |el| el.child(hint(state.t("export.cf_no_key_hint"), p))),
            )
            .child(
                h_flex()
                    .gap(u(12.0))
                    .child(
                        labeled_input(state.t("create.name"), Input::new(&self.name), p).flex_1(),
                    )
                    .child(
                        labeled_input(state.t("pack.version"), Input::new(&self.version), p)
                            .w(u(130.0)),
                    ),
            )
            .child(field("export.summary").child(Textarea::new(&self.summary).h(u(64.0))))
            .child(field("export.files").child(files))
            .child(
                h_flex()
                    .justify_end()
                    .gap(u(8.0))
                    .pt(u(8.0))
                    .child(
                        button("cancel")
                            .ghost()
                            .label(state.t("action.cancel"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        button("confirm")
                            .primary()
                            .label(state.t("export.start"))
                            .disabled(!can_export)
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggests_file_names_every_system_accepts() {
        let name = |name, version| file_name(name, version, ExportFormat::Mrpack);
        assert_eq!(name("My Pack", "1.0.0"), "My Pack 1.0.0.mrpack");
        assert_eq!(name("A/B: \"C\"?", "1"), "A-B- -C-- 1.mrpack");
        assert_eq!(name("", ""), "modpack.mrpack");
    }
}
