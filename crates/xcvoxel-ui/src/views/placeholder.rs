use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::*;
use gpui_kit::{div, px};

use crate::shell::XcVoxelShell;

pub fn render_placeholder(
    shell: &XcVoxelShell,
    icon: IconName,
    title: &str,
    description: &str,
    phase_tag: &str,
) -> impl IntoElement {
    let p = shell.state.palette;
    let scale = shell.state.density_scale();

    div()
        .flex()
        .flex_col()
        .size_full()
        .p(px(22.0 * scale))
        .gap_4()
        .child(
            div()
                .text_size(px(22.0 * scale))
                .font_weight(gpui_kit::FontWeight::BOLD)
                .text_color(p.text_primary)
                .child(title.to_string()),
        )
        .child(
            div()
                .p(px(24.0))
                .rounded(px(p.radius_lg))
                .bg(p.bg_surface)
                .border_1()
                .border_color(p.border_subtle)
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .size(px(44.0))
                        .rounded(px(p.radius_md))
                        .bg(p.accent_aqua_soft)
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(p.accent_aqua)
                        .child(Icon::new(icon).size(px(22.0))),
                )
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(p.text_primary)
                        .child(phase_tag.to_string()),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(p.text_secondary)
                        .child(description.to_string()),
                ),
        )
}
