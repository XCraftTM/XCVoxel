use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::{FontWeight, div, px};

use crate::shell::XcVoxelShell;

pub fn render_placeholder(
    shell: &XcVoxelShell,
    icon: IconName,
    page_title: &str,
    empty_heading: &str,
    description: &str,
) -> impl IntoElement {
    let p = shell.state.palette;

    div()
        .w_full()
        .max_w(px(1440.0))
        .p(px(shell.state.page_padding_px()))
        .flex()
        .flex_col()
        .gap(px(20.0))
        .child(
            div()
                .text_size(px(24.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.text_primary)
                .child(page_title.to_string()),
        )
        .child(
            div()
                .p(px(24.0))
                .rounded(px(p.radius_lg))
                .bg(p.bg_surface)
                .border_1()
                .border_color(p.border_subtle)
                .flex()
                .items_center()
                .gap(px(16.0))
                .child(
                    div()
                        .size(px(40.0))
                        .rounded(px(p.radius_md))
                        .bg(p.bg_elevated)
                        .border_1()
                        .border_color(p.border_subtle)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(p.text_secondary)
                        .child(Icon::new(icon).size(px(18.0))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(p.text_primary)
                                .child(empty_heading.to_string()),
                        )
                        .child(
                            div()
                                .text_size(px(13.0))
                                .text_color(p.text_secondary)
                                .child(description.to_string()),
                        ),
                ),
        )
}
