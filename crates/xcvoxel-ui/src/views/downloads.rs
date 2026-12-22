use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::*;
use gpui_kit::{Context, FontWeight, SharedString, div, px, relative};

use crate::shell::XcVoxelShell;

/// Live download queue and transfer progress view (assets, libraries, Java runtimes).
pub fn render_downloads(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> impl IntoElement {
    let p = shell.state.palette;
    let mono = cx.theme().mono_font_family.clone();

    div()
        .flex()
        .flex_col()
        .size_full()
        .min_w_0()
        .min_h_0()
        .child(
            div()
                .h(px(40.0))
                .px(px(16.0))
                .bg(p.bg_surface)
                .border_b_1()
                .border_color(p.border_subtle)
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.text_primary)
                        .child(shell.state.t("nav.downloads").to_string()),
                )
                .child(
                    div()
                        .font_family(mono.clone())
                        .text_size(px(11.5))
                        .text_color(p.text_muted)
                        .child(format!(
                            "Concurrency: {} · CAS Hardlinks: {}",
                            shell.state.config.max_concurrent_downloads,
                            if shell.state.config.use_hardlinks { "On" } else { "Off" }
                        )),
                ),
        )
        .child(
            div()
                .id("downloads-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(16.0))
                .child(if shell.state.active_download.is_none() && shell.state.recent_downloads.is_empty() {
                    div()
                        .size_full()
                        .py(px(72.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(8.0))
                        .child(
                            Icon::new(IconName::Download)
                                .size(px(28.0))
                                .text_color(p.text_muted),
                        )
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child("No active downloads"),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(p.text_muted)
                                .child("Minecraft assets, libraries, and Java runtimes appear here while installing"),
                        )
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(14.0))
                        .when_some(shell.state.active_download.clone(), |el, active| {
                            let pct = if active.total_files > 0 {
                                (active.completed_files as f32 / active.total_files as f32)
                                    .clamp(0.0, 1.0)
                            } else {
                                0.0
                            };
                            let mb_done = active.downloaded_bytes as f64 / (1024.0 * 1024.0);
                            let mb_total = active.total_bytes as f64 / (1024.0 * 1024.0);

                            el.child(
                                div()
                                    .p(px(14.0))
                                    .rounded(px(8.0))
                                    .bg(p.bg_surface)
                                    .border_1()
                                    .border_color(p.border_default)
                                    .flex()
                                    .flex_col()
                                    .gap(px(10.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_size(px(13.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(p.text_primary)
                                                    .child(active.title),
                                            )
                                            .child(
                                                div()
                                                    .font_family(mono.clone())
                                                    .text_size(px(11.5))
                                                    .text_color(p.accent_aqua)
                                                    .child(format!(
                                                        "{} / {} files · {:.1} / {:.1} MB",
                                                        active.completed_files,
                                                        active.total_files,
                                                        mb_done,
                                                        mb_total
                                                    )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(6.0))
                                            .rounded(px(3.0))
                                            .bg(p.bg_base)
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .h_full()
                                                    .w(relative(pct))
                                                    .bg(p.accent_aqua),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .font_family(mono.clone())
                                            .text_size(px(11.0))
                                            .text_color(p.text_muted)
                                            .child(active.current_label),
                                    ),
                            )
                        })
                        .when(!shell.state.recent_downloads.is_empty(), |el| {
                            el.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(p.text_secondary)
                                            .child("Recent activity"),
                                    )
                                    .child(
                                        div()
                                            .rounded(px(6.0))
                                            .bg(p.bg_surface)
                                            .border_1()
                                            .border_color(p.border_subtle)
                                            .flex()
                                            .flex_col()
                                            .children(
                                                shell.state.recent_downloads.iter().enumerate().map(
                                                    |(idx, item)| {
                                                        div()
                                                            .id(SharedString::from(format!(
                                                                "dl-hist-{idx}"
                                                            )))
                                                            .px(px(12.0))
                                                            .py(px(8.0))
                                                            .when(idx > 0, |r| {
                                                                r.border_t_1()
                                                                    .border_color(p.border_subtle)
                                                            })
                                                            .flex()
                                                            .items_center()
                                                            .justify_between()
                                                            .child(
                                                                div()
                                                                    .text_size(px(12.0))
                                                                    .text_color(p.text_primary)
                                                                    .child(item.clone()),
                                                            )
                                                            .child(
                                                                Icon::new(IconName::Check)
                                                                    .size(px(13.0))
                                                                    .text_color(p.status_play),
                                                            )
                                                    },
                                                ),
                                            ),
                                    ),
                            )
                        })
                        .into_any_element()
                }),
        )
}
