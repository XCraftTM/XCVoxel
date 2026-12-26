//! Outlines of what is about to appear, in its shape, for as long as it loads.

use std::time::Duration;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Animation, AnimationExt as _, AnyElement, Div, bounce, div, ease_in_out, relative};

use crate::components::{appear_late, card, u};
use crate::theme_bridge::XcPalette;

/// Lengths of lines, so they look like text.
const LENGTHS: [f32; 5] = [0.42, 0.31, 0.5, 0.36, 0.27];

/// In the place of a picture or a button.
pub fn block(width: f32, height: f32, p: XcPalette) -> Div {
    div().flex_none().w(u(width)).h(u(height)).rounded(p.radius_sm).bg(p.bg_elevated)
}

/// In the place of a line of text that takes this share of the width.
pub fn line(share: f32, height: f32, p: XcPalette) -> Div {
    div().flex_none().w(relative(share)).h(u(height)).rounded_full().bg(p.bg_elevated)
}

/// Title and something below it. `ix` makes the lines of a list different from each other.
pub fn lines(ix: usize, p: XcPalette) -> Div {
    let length = LENGTHS[ix % LENGTHS.len()];
    v_flex()
        .flex_1()
        .min_w_0()
        .gap(u(8.0))
        .child(line(length, 12.0, p))
        .child(line((length * 1.7).min(0.8), 10.0, p).opacity(0.7))
}

/// Show an outline after a moment, and let it breathe until the real thing is there.
pub fn outline(shape: Div) -> AnyElement {
    let breathe = Animation::new(Duration::from_millis(1600)).repeat();
    let shape =
        shape.with_animation("breathe", breathe.with_easing(bounce(ease_in_out)), |shape, out| {
            shape.opacity(1.0 - 0.35 * out)
        });
    appear_late(div().w_full().max_h_full().overflow_hidden().child(shape)).into_any_element()
}

/// Outline of a list. Entries get fainter towards its end, because nobody knows how many there are.
pub fn rows(count: usize, height: f32, picture: f32, p: XcPalette) -> AnyElement {
    // Room for a single line of text.
    let is_low = height < 40.0;
    let row = |ix: usize| {
        h_flex()
            .h(u(height))
            .px(u(14.0))
            .gap(u(14.0))
            .opacity(fainter(ix, count))
            .when(picture > 0.0, |el| el.child(block(picture, picture, p)))
            .map(|el| match is_low {
                true => el
                    .justify_between()
                    .child(line(LENGTHS[ix % LENGTHS.len()], 11.0, p))
                    .child(block(64.0, 11.0, p)),
                false => el.child(lines(ix, p)).child(block(64.0, 24.0, p)),
            })
    };
    outline(card(p).py(u(4.0)).children((0..count).map(row)))
}

/// Outline of a longer text.
pub fn text(p: XcPalette) -> AnyElement {
    let lengths = [0.35, 0.92, 0.97, 0.88, 0.6, 0.94, 0.9, 0.45];
    outline(v_flex().gap(u(14.0)).py(u(4.0)).children(lengths.map(|share| line(share, 11.0, p))))
}

/// How visible an entry is among as many as this.
pub fn fainter(ix: usize, count: usize) -> f32 {
    1.0 - ix as f32 / count as f32
}
