//! Export an instance's mod list as Markdown, HTML, plain text or CSV.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, ClipboardItem, Context, Entity, Window, div, px};
use xcvoxel_core::{clean_file_name, write_file_atomic};
use xcvoxel_instance::{ContentItem, ModListFormat, export_mod_list};

use super::{form_body, pick_target};
use crate::backend;
use crate::components::{button, checkbox, segmented, small_icon, u};
use crate::shell::XcVoxelShell;
use crate::state::NoticeKind;

struct ExportModsDialog {
    shell: Entity<XcVoxelShell>,
    instance_name: String,
    items: Vec<ContentItem>,
    format: ModListFormat,
    include_disabled: bool,
}

pub fn open(
    shell: &Entity<XcVoxelShell>,
    instance_name: String,
    items: Vec<ContentItem>,
    window: &mut Window,
    cx: &mut App,
) {
    let title = shell.read(cx).state.t("export_mods.title");
    let view = cx.new(|_| ExportModsDialog {
        shell: shell.clone(),
        instance_name,
        items,
        format: ModListFormat::Markdown,
        include_disabled: false,
    });
    window.open_dialog(cx, move |dialog, _, _| {
        dialog.title(title.clone()).w(px(620.0)).child(view.clone())
    });
}

impl ExportModsDialog {
    fn rendered(&self) -> String {
        export_mod_list(&self.items, self.format, self.include_disabled)
    }

    fn copy(&self, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.rendered()));
        self.shell.update(cx, |shell, cx| {
            let title = shell.state.t("export_mods.copied");
            shell.state.notify(NoticeKind::Success, title, None);
            cx.notify();
        });
    }

    fn save(&self, window: &mut Window, cx: &mut Context<Self>) {
        let base = clean_file_name(&format!("{}-mods", self.instance_name));
        let name =
            format!("{}.{}", if base.is_empty() { "mods" } else { &base }, self.format.extension());
        let folder = backend::launcher(cx).download_folder().unwrap_or_default();
        let text = self.rendered();
        let shell = self.shell.clone();
        pick_target(&folder, &name, window, cx, move |target, _, cx| {
            let result = write_file_atomic(&target, text.as_bytes());
            shell.update(cx, |shell, cx| {
                if shell.state.check(result.map_err(Into::into)).is_some() {
                    let title = shell.state.t("export_mods.saved");
                    let detail = Some(target.display().to_string());
                    shell.state.notify(NoticeKind::Success, title, detail);
                    cx.reveal_path(&target);
                }
                cx.notify();
            });
        });
    }
}

impl Render for ExportModsDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let formats = ModListFormat::ALL.map(|fmt| fmt.label().into());
        let selected = ModListFormat::ALL.iter().position(|fmt| *fmt == self.format);
        let preview = self.rendered();
        let mono = cx.theme().mono_font_family.clone();

        form_body()
            .child(
                h_flex()
                    .justify_between()
                    .gap(u(12.0))
                    .child(segmented(
                        "mod-list-format",
                        formats,
                        selected,
                        p,
                        cx.listener(|this, ix: &usize, _, cx| {
                            this.format = ModListFormat::ALL[*ix];
                            cx.notify();
                        }),
                    ))
                    .child(
                        checkbox("include-disabled-mods")
                            .label(state.t("export_mods.include_disabled"))
                            .checked(self.include_disabled)
                            .on_click(cx.listener(|this, on: &bool, _, cx| {
                                this.include_disabled = *on;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .id("mod-list-preview")
                    .h(u(280.0))
                    .overflow_y_scrollbar()
                    .p(u(12.0))
                    .rounded(p.radius_md)
                    .bg(p.bg_base)
                    .border_1()
                    .border_color(p.border_subtle)
                    .font_family(mono)
                    .text_size(u(12.5))
                    .line_height(u(18.0))
                    .text_color(p.text_secondary)
                    .child(preview),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap(u(8.0))
                    .pt(u(4.0))
                    .child(
                        button("close-export-mods")
                            .ghost()
                            .label(state.t("action.close"))
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        button("save-mod-list")
                            .icon(small_icon(IconName::Download))
                            .label(state.t("export_mods.save_file"))
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    )
                    .child(
                        button("copy-mod-list")
                            .primary()
                            .icon(small_icon(IconName::Copy))
                            .label(state.t("action.copy"))
                            .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                    ),
            )
    }
}
