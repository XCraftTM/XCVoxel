//! Create an instance: name, icon, version, loader and category.

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{WindowExt as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, Subscription, Window, div, px};
use xcvoxel_app::NewInstance;
use xcvoxel_core::{DEFAULT_GROUP_NAME, LoaderKind};

use super::{form_body, form_footer, look};
use crate::components::{choice, icon_plate, labeled_input, pressable, u};
use crate::shell::XcVoxelShell;
use crate::state::{InstanceTab, LauncherState};
use crate::views::version_picker::{VersionPicked, VersionPicker};

struct NewInstanceForm {
    shell: Entity<XcVoxelShell>,
    name: Entity<InputState>,
    picker: Entity<VersionPicker>,
    group: String,
    /// `None` follows the loader.
    icon: Option<String>,
    _subscription: Subscription,
}

pub fn open(
    shell: &Entity<XcVoxelShell>,
    group: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let state = &shell.read(cx).state;
    let title = state.t("create.title");
    let group = group
        .or_else(|| state.groups.first().map(|g| g.name.clone()))
        .unwrap_or_else(|| DEFAULT_GROUP_NAME.to_string());

    let name = cx.new(|cx| InputState::new(window, cx));
    let picker = cx.new(|cx| VersionPicker::new(shell, None, window, cx));
    let form = cx.new(|cx| NewInstanceForm {
        shell: shell.clone(),
        name: name.clone(),
        group,
        icon: None,
        _subscription: cx.subscribe_in(
            &picker,
            window,
            |this: &mut NewInstanceForm, _, _: &VersionPicked, window, cx| {
                this.update_name_placeholder(window, cx);
            },
        ),
        picker,
    });
    form.update(cx, |form, cx| form.update_name_placeholder(window, cx));

    window.open_dialog(cx, move |dialog, _, _| {
        let submit = form.clone();
        dialog
            .title(title.clone())
            .w(px(580.0))
            .on_ok(move |_, _, cx| submit.update(cx, |form, cx| form.submit(cx)))
            .child(form.clone())
    });
    name.update(cx, |input, cx| input.focus(window, cx));
}

impl NewInstanceForm {
    /// Without a name the instance is called after its version, so show that name.
    fn update_name_placeholder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picker = self.picker.read(cx);
        let kind = match picker.loader() {
            LoaderKind::Vanilla => "Minecraft",
            loader => loader.display_name(),
        };
        let text = picker.version().map(|v| format!("{kind} {v}")).unwrap_or_default();
        self.name.update(cx, |input, cx| input.set_placeholder(text, window, cx));
        cx.notify();
    }

    fn icon_key(&self, cx: &App) -> String {
        let loader = self.picker.read(cx).loader();
        self.icon.clone().unwrap_or_else(|| loader.default_icon_key().to_string())
    }

    fn submit(&mut self, cx: &mut Context<Self>) -> bool {
        let picker = self.picker.read(cx);
        let Some(version) = picker.version() else {
            return false;
        };
        let new = NewInstance {
            name: self.name.read(cx).value().to_string(),
            mc_version: version.to_string(),
            loader: picker.loader(),
            loader_version: picker.loader_version().cloned(),
            group: self.group.clone(),
            icon_key: self.icon.clone().unwrap_or_default(),
            graphics: None,
        };
        self.shell.update(cx, |shell, cx| {
            if let Some(inst) = shell.state.create_instance(new) {
                shell.open_instance(&inst.id, InstanceTab::Overview, cx);
            }
            cx.notify();
        });
        true
    }

    fn icon_button(&self, state: &LauncherState, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (p, icon) = (state.palette, self.icon_key(cx));
        let plate = icon_plate(&icon, "", 64.0, p);
        pressable("choose-icon", state.t("look.title"), p)
            .rounded(p.radius_md)
            .hover(move |s| s.border_color(p.accent_aqua))
            .child(plate)
            .on_click(cx.listener(move |this, _, window, cx| {
                let form = cx.entity();
                let pick = move |icon, cx: &mut App| {
                    form.update(cx, |form, cx| {
                        form.icon = Some(icon);
                        cx.notify();
                    });
                };
                look::open_for_new(&this.shell, icon.clone(), pick, window, cx);
            }))
    }
}

impl Render for NewInstanceForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.shell.read(cx).state;
        let icon = self.icon_button(state, cx);
        let p = state.palette;
        let label = |key: &str| div().text_color(p.text_secondary).child(state.t(key));
        let form = cx.entity();
        let category = category_choice(state, &self.group, move |name, cx| {
            form.update(cx, |form, cx| {
                form.group = name;
                cx.notify();
            });
        });

        let submit = cx.entity();
        form_body()
            .child(
                h_flex().gap(u(16.0)).child(icon).child(
                    labeled_input(state.t("create.name"), Input::new(&self.name), p).flex_1(),
                ),
            )
            .child(self.picker.clone())
            .child(h_flex().justify_between().child(label("create.category")).child(category))
            .child(form_footer(state.t("action.cancel"), state.t("action.create"), move |_, cx| {
                submit.update(cx, |form, cx| form.submit(cx))
            }))
    }
}

/// Button to pick one of the library's categories.
pub fn category_choice(
    state: &LauncherState,
    current: &str,
    on_pick: impl Fn(String, &mut App) + 'static,
) -> AnyElement {
    let mut names: Vec<String> = state.groups.iter().map(|group| group.name.clone()).collect();
    if names.is_empty() {
        names.push(current.to_string());
    }
    let labels = names.iter().map(|name| state.group_label(name)).collect();
    let selected = names.iter().position(|name| name == current);
    let placeholder = state.group_label(current);
    choice("category", labels, selected, placeholder, move |ix, _, cx| {
        on_pick(names[ix].clone(), cx);
    })
    .into_any_element()
}
