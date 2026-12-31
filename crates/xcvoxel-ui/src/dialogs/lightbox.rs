//! Large view of a picture with a way to the next one.

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FocusHandle, ImageSource, KeyDownEvent, ObjectFit,
    SharedString, Window, div, img,
};

use crate::components::{icon_button, u};
use crate::shell::XcVoxelShell;

#[derive(Clone)]
pub struct Picture {
    pub source: ImageSource,
    pub title: SharedString,
}

/// Buttons below the picture with the given index.
type Actions = Rc<dyn Fn(usize, &mut Window, &mut App) -> AnyElement>;

struct Lightbox {
    shell: Entity<XcVoxelShell>,
    pictures: Vec<Picture>,
    index: usize,
    actions: Option<Actions>,
    focus: FocusHandle,
}

pub fn open(
    shell: &Entity<XcVoxelShell>,
    pictures: Vec<Picture>,
    index: usize,
    actions: Option<Actions>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| {
        cx.on_release(|this: &mut Lightbox, cx| {
            this.pictures.iter().for_each(|picture| picture.source.remove_asset(cx));
        })
        .detach();
        Lightbox { shell: shell.clone(), pictures, index, actions, focus: cx.focus_handle() }
    });
    let focus = view.read(cx).focus.clone();
    window.open_dialog(cx, move |dialog, window, _| {
        let width = window.viewport_size().width * 0.86;
        dialog.w(width).p(u(16.0)).child(view.clone())
    });
    focus.focus(window, cx);
}

impl Lightbox {
    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.pictures.len();
        let next = |index, forward| if forward { index + 1 } else { index + count - 1 } % count;
        // Large pictures need much memory, so only the way back to the last one stays short.
        let left = next(self.index, !forward);
        self.index = next(self.index, forward);
        if left != self.index {
            self.pictures[left].source.remove_asset(cx);
        }
        cx.notify();
    }
}

impl Render for Lightbox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let actions = self.actions.clone().map(|actions| actions(self.index, window, cx));
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let Some(picture) = self.pictures.get(self.index) else {
            return div().into_any_element();
        };
        let several = self.pictures.len() > 1;
        v_flex()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "left" => this.step(false, cx),
                    "right" => this.step(true, cx),
                    _ => {}
                }
            }))
            .gap(u(12.0))
            .child(
                // Placed absolutely, because the picture would stretch its box otherwise.
                div().relative().h(window.viewport_size().height * 0.72).w_full().child(
                    img(picture.source.clone())
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                ),
            )
            .child(
                h_flex()
                    .gap(u(8.0))
                    .when(several, |bar| {
                        bar.child(
                            icon_button(
                                "previous-picture",
                                state.t("action.previous"),
                                IconName::ChevronLeft,
                                p,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.step(false, cx))),
                        )
                        .child(
                            icon_button(
                                "next-picture",
                                state.t("action.next"),
                                IconName::ChevronRight,
                                p,
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.step(true, cx))),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(p.text_secondary)
                            .child(picture.title.clone()),
                    )
                    .children(actions),
            )
            .into_any_element()
    }
}
