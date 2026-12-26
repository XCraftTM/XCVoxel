//! Dialog that asks for a single line of text.

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, SharedString, Subscription, Window, div, px};

use super::{form_body, form_footer};
use crate::components::{button, hint, small_icon, u};
use crate::shell::XcVoxelShell;

#[derive(Default)]
pub struct Prompt {
    pub title: SharedString,
    pub explanation: Option<SharedString>,
    pub placeholder: SharedString,
    pub value: SharedString,
    /// Label and address of a page that helps.
    pub link: Option<(SharedString, SharedString)>,
    /// Hide what is typed.
    pub secret: bool,
    pub confirm: SharedString,
}

type Submit = Rc<dyn Fn(&str, &mut Window, &mut App) -> Result<(), SharedString>>;

struct PromptForm {
    shell: Entity<XcVoxelShell>,
    title: SharedString,
    explanation: Option<SharedString>,
    link: Option<(SharedString, SharedString)>,
    confirm: SharedString,
    input: Entity<InputState>,
    submit: Submit,
    error: Option<SharedString>,
    _subscription: Subscription,
}

/// Ask for a text. `submit` gets it without spaces around it and never empty; its error is shown
/// below the field.
pub fn open(
    shell: &Entity<XcVoxelShell>,
    prompt: Prompt,
    submit: impl Fn(&str, &mut Window, &mut App) -> Result<(), SharedString> + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let Prompt { title, explanation, placeholder, value, link, secret, confirm } = prompt;
    let input = cx.new(|cx| {
        InputState::new(window, cx).placeholder(placeholder).default_value(value).masked(secret)
    });
    let form = cx.new(|cx| PromptForm {
        shell: shell.clone(),
        title: title.clone(),
        explanation,
        link,
        confirm,
        input: input.clone(),
        submit: Rc::new(submit),
        error: None,
        _subscription: cx.subscribe(&input, |this: &mut PromptForm, _, event, cx| {
            if matches!(event, InputEvent::Change) && this.error.take().is_some() {
                cx.notify();
            }
        }),
    });

    window.open_dialog(cx, move |dialog, _, _| {
        let form = form.clone();
        let submit = form.clone();
        dialog
            .title(title.clone())
            .w(px(440.0))
            .on_ok(move |_, window, cx| submit_form(&submit, window, cx))
            .child(form)
    });
    input.update(cx, |input, cx| {
        input.focus(window, cx);
        input.select_all(window, cx);
    });
}

/// Runs outside of the form's update, so `submit` may do anything. Returns whether to close.
fn submit_form(form: &Entity<PromptForm>, window: &mut Window, cx: &mut App) -> bool {
    let (text, submit) = {
        let form = form.read(cx);
        (form.input.read(cx).value().trim().to_string(), form.submit.clone())
    };
    if text.is_empty() {
        return false;
    }
    let result = submit(&text, window, cx);
    let done = result.is_ok();
    form.update(cx, |form, cx| {
        form.error = result.err();
        cx.notify();
    });
    done
}

impl Render for PromptForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let form = cx.entity();
        form_body()
            .gap(u(10.0))
            .children(self.explanation.clone().map(|text| hint(text, p)))
            .children(self.link.clone().map(|(label, url)| {
                div().flex().child(
                    button("open-link")
                        .label(label)
                        .icon(small_icon(IconName::ExternalLink))
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
            }))
            .child(Input::new(&self.input).aria_label(self.title.clone()))
            .children(
                self.error
                    .clone()
                    .map(|text| div().text_size(u(13.0)).text_color(p.status_danger).child(text)),
            )
            .child(form_footer(
                state.t("action.cancel"),
                self.confirm.clone(),
                move |window, cx| submit_form(&form, window, cx),
            ))
    }
}
