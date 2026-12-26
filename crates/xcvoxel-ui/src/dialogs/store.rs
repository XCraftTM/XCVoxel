//! Add an external store by address. The launcher finds out what kind of store it is.

use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Div, Entity, SharedString, Subscription, Task, Window, div, px};
use xcvoxel_core::StoreConfigRecord;
use xcvoxel_store_builtin::{AuthMethod, SecretNeed, secret_need, store_options};

use super::{form_body, form_footer};
use crate::backend;
use crate::components::{Disableable as _, badge, button, hint, labeled_input, segmented, u};
use crate::shell::XcVoxelShell;

const AUTH: [&str; 3] = ["stores.auth_none", "stores.auth_token", "stores.auth_header"];

struct StoreForm {
    shell: Entity<XcVoxelShell>,
    address: Entity<InputState>,
    /// Index into [`AUTH`].
    auth: usize,
    header: Entity<InputState>,
    secret: Entity<InputState>,
    name: Entity<InputState>,
    found: Option<StoreConfigRecord>,
    probe: Option<Task<()>>,
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

/// `address` may be empty.
pub fn open(shell: &Entity<XcVoxelShell>, address: &str, window: &mut Window, cx: &mut App) {
    let title = shell.read(cx).state.t("settings.stores_add");
    let address = cx.new(|cx| {
        InputState::new(window, cx).placeholder("https://").default_value(address.to_string())
    });
    let header = cx.new(|cx| InputState::new(window, cx).default_value("X-Api-Key"));
    let secret = cx.new(|cx| InputState::new(window, cx).masked(true));
    let form = cx.new(|cx| StoreForm {
        shell: shell.clone(),
        auth: 0,
        // What was found no longer counts once something else is typed.
        _subscriptions: [&address, &header, &secret]
            .map(|input| {
                cx.subscribe(input, |this: &mut StoreForm, _, event, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.reset(cx);
                    }
                })
            })
            .into(),
        address: address.clone(),
        header,
        secret,
        name: cx.new(|cx| InputState::new(window, cx)),
        found: None,
        probe: None,
        error: None,
    });

    window.open_dialog(cx, move |dialog, _, _| {
        let submit = form.clone();
        dialog
            .title(title.clone())
            .w(px(520.0))
            .on_ok(move |_, window, cx| submit.update(cx, |form, cx| form.submit(window, cx)))
            .child(form.clone())
    });
    address.update(cx, |input, cx| input.focus(window, cx));
}

impl StoreForm {
    fn reset(&mut self, cx: &mut Context<Self>) {
        self.found = None;
        self.probe = None;
        self.error = None;
        cx.notify();
    }

    fn typed_secret(&self, cx: &App) -> Option<String> {
        let secret = self.secret.read(cx).value().trim().to_string();
        (self.auth > 0 && !secret.is_empty()).then_some(secret)
    }

    /// Look for a store at the address, then add it. Returns whether the dialog is done.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.probe.is_some() {
            return false;
        }
        match self.found.clone() {
            Some(record) => self.add(record, cx),
            None => {
                self.look_up(window, cx);
                false
            }
        }
    }

    fn add(&mut self, mut record: StoreConfigRecord, cx: &mut Context<Self>) -> bool {
        let secret = self.typed_secret(cx);
        if secret.is_none() && secret_need(&record) == SecretNeed::Required {
            self.error = Some(self.shell.read(cx).state.t("stores.secret_needed"));
            cx.notify();
            return false;
        }
        let name = self.name.read(cx).value().trim().to_string();
        if !name.is_empty() {
            record.name = name;
        }
        let result = backend::launcher(cx).add_store(&record, secret.as_deref());
        self.shell.update(cx, |shell, cx| shell.stores_changed(result, cx));
        true
    }

    fn look_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let address = self.address.read(cx).value().trim().to_string();
        if address.is_empty() {
            return;
        }
        let method = match self.auth {
            1 => AuthMethod::Bearer { optional: false },
            _ => AuthMethod::Header {
                name: self.header.read(cx).value().trim().to_string(),
                optional: false,
            },
        };
        let auth = self.typed_secret(cx).map(|secret| (method, secret));
        let launcher = backend::launcher(cx);
        self.error = None;
        self.probe = Some(backend::run_in(
            window,
            cx,
            async move { launcher.probe_store(&address, auth).await },
            |this, result, window, cx| {
                this.probe = None;
                match result {
                    Ok(record) => {
                        let name = record.name.clone();
                        this.name.update(cx, |input, cx| input.set_value(name, window, cx));
                        if secret_need(&record) != SecretNeed::None && this.auth == 0 {
                            this.auth = 1;
                        }
                        this.found = Some(record);
                    }
                    Err(err) => this.error = Some(this.shell.read(cx).state.explain(&err).into()),
                }
            },
        ));
        cx.notify();
    }

    fn found_store(&self, record: &StoreConfigRecord, cx: &Context<Self>) -> Div {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let login = store_options(record).login_url.map(|url| {
            button("get-token")
                .ghost()
                .label(state.t("stores.get_secret"))
                .on_click(move |_, _, cx| cx.open_url(&url))
        });
        v_flex()
            .gap(u(10.0))
            .p(u(14.0))
            .rounded(p.radius_md)
            .bg(p.accent_aqua_soft)
            .child(
                h_flex()
                    .justify_between()
                    .child(state.t("stores.found"))
                    .child(badge(record.kind.badge_label(), p.accent_aqua)),
            )
            .child(Input::new(&self.name).aria_label(state.t("create.name")))
            .children(login)
    }
}

impl Render for StoreForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let field = |key: &str, input: Input| labeled_input(state.t(key), input, p);
        let auth = segmented(
            "store-auth",
            AUTH.map(|key| state.t(key)),
            Some(self.auth),
            p,
            cx.listener(|this, ix: &usize, _, cx| {
                this.auth = *ix;
                cx.notify();
            }),
        );
        let form = cx.entity();
        let confirm = state.t(if self.found.is_some() { "action.add" } else { "stores.look_up" });
        form_body()
            .child(hint(state.t("stores.add_hint"), p))
            .child(field("stores.address", Input::new(&self.address)))
            .child(
                v_flex()
                    .gap(u(6.0))
                    .items_start()
                    .child(div().text_color(p.text_secondary).child(state.t("stores.auth")))
                    .child(auth),
            )
            .when(self.auth == 2, |el| {
                el.child(field("stores.header_name", Input::new(&self.header)))
            })
            .when(self.auth > 0, |el| {
                el.child(field("stores.secret", Input::new(&self.secret).mask_toggle()))
            })
            .children(self.found.as_ref().map(|record| self.found_store(record, cx)))
            .children(
                self.error
                    .clone()
                    .map(|text| div().text_size(u(13.0)).text_color(p.status_danger).child(text)),
            )
            .child(if self.probe.is_some() {
                h_flex()
                    .justify_end()
                    .pt(u(8.0))
                    .child(
                        button("looking")
                            .primary()
                            .label(state.t("stores.looking"))
                            .loading(true)
                            .disabled(true),
                    )
                    .into_any_element()
            } else {
                form_footer(state.t("action.cancel"), confirm, move |window, cx| {
                    form.update(cx, |form, cx| form.submit(window, cx))
                })
                .into_any_element()
            })
    }
}
