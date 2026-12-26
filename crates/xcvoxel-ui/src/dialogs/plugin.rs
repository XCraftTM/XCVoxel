//! Permission review and settings of plugins.

use std::path::Path;

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Window, div, px};
use xcvoxel_app::plugins::read_plugin;
use xcvoxel_app::{AppResult, Launcher};
use xcvoxel_plugin::{InstalledPlugin, PluginManifest, Setting, SettingKind};

use super::{form_body, form_footer, pick_files};
use crate::backend;
use crate::components::{badge, choice, hint, small_icon, switch, u};
use crate::shell::XcVoxelShell;
use crate::state::LauncherState;

/// Let the user pick a plugin file and show what it wants to do.
pub fn install(shell: &Entity<XcVoxelShell>, window: &mut Window, cx: &mut App) {
    let shell = shell.clone();
    pick_files(false, window, cx, move |mut paths, window, cx| {
        if let Some(path) = paths.pop() {
            open_file(&shell, &path, window, cx);
        }
    });
}

/// Show what a plugin wants to do before it is installed.
pub fn open_file(shell: &Entity<XcVoxelShell>, path: &Path, window: &mut Window, cx: &mut App) {
    match read_plugin(path) {
        Ok(package) => {
            let manifest = package.manifest.clone();
            let install = move |launcher: &Launcher| launcher.install_plugin(&package);
            review(shell, manifest, "plugins.install", install, window, cx);
        }
        Err(err) => shell.update(cx, |shell, cx| {
            shell.state.notify_error("plugins.unreadable", &err);
            cx.notify();
        }),
    }
}

/// Ask again after an installed plugin wants to do more than before.
pub fn approve(
    shell: &Entity<XcVoxelShell>,
    plugin: &InstalledPlugin,
    window: &mut Window,
    cx: &mut App,
) {
    let id = plugin.manifest.id.clone();
    let approve = move |launcher: &Launcher| launcher.approve_plugin(&id);
    review(shell, plugin.manifest.clone(), "plugins.allow", approve, window, cx);
}

fn review(
    shell: &Entity<XcVoxelShell>,
    manifest: PluginManifest,
    confirm_key: &'static str,
    accept: impl Fn(&Launcher) -> AppResult<()> + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let title = manifest.name.clone();
    let accept = std::rc::Rc::new(accept);
    let shell = shell.clone();
    window.open_dialog(cx, move |dialog, _, cx| {
        let state = &shell.read(cx).state;
        let (shell, accept) = (shell.clone(), accept.clone());
        dialog.title(title.clone()).w(px(500.0)).child(
            form_body().child(facts(state, &manifest)).child(permissions(state, &manifest)).child(
                form_footer(state.t("action.cancel"), state.t(confirm_key), move |_, cx| {
                    let result = accept(&backend::launcher(cx));
                    shell.update(cx, |shell, cx| shell.stores_changed(result, cx));
                    true
                }),
            ),
        )
    });
}

fn facts(state: &LauncherState, manifest: &PluginManifest) -> impl IntoElement + use<> {
    let p = state.palette;
    let mut line = vec![manifest.version.clone()];
    line.extend((!manifest.authors.is_empty()).then(|| manifest.authors.join(", ")));
    v_flex()
        .gap(u(6.0))
        .child(hint(line.join(" · "), p))
        .when(!manifest.description.is_empty(), |el| el.child(manifest.description.clone()))
}

fn permissions(state: &LauncherState, manifest: &PluginManifest) -> impl IntoElement + use<> {
    let p = state.palette;
    let row = |icon: IconName, text: SharedString, detail: Vec<String>| {
        h_flex()
            .items_start()
            .gap(u(12.0))
            .child(div().pt(u(2.0)).child(small_icon(icon).text_color(p.accent_aqua)))
            .child(
                v_flex().min_w_0().gap(u(4.0)).child(text).child(
                    h_flex()
                        .flex_wrap()
                        .gap(u(6.0))
                        .children(detail.into_iter().map(|text| badge(text, p.text_secondary))),
                ),
            )
    };
    let wanted = &manifest.permissions;
    let hosts: Vec<String> = wanted.net_hosts.iter().cloned().collect();
    let secrets: Vec<String> = wanted
        .secrets
        .iter()
        .map(|key| {
            let setting = manifest.settings.iter().find(|setting| setting.key == *key);
            setting.map_or_else(|| key.clone(), |setting| setting.label.clone())
        })
        .collect();
    v_flex()
        .gap(u(14.0))
        .p(u(16.0))
        .rounded(p.radius_md)
        .bg(p.bg_base)
        .child(div().text_color(p.text_secondary).child(state.t("plugins.permissions")))
        .when(hosts.is_empty() && secrets.is_empty(), |el| {
            el.child(row(IconName::ShieldCheck, state.t("plugins.no_permissions"), Vec::new()))
        })
        .when(!hosts.is_empty(), |el| {
            el.child(row(IconName::Globe, state.t("plugins.may_connect"), hosts))
        })
        .when(!secrets.is_empty(), |el| {
            el.child(row(IconName::Key, state.t("plugins.may_send"), secrets))
        })
        .child(hint(state.t("plugins.sandbox"), p))
}

enum Field {
    Text(Entity<InputState>),
    Toggle(bool),
    Choice(String),
}

struct SettingsForm {
    shell: Entity<XcVoxelShell>,
    id: String,
    fields: Vec<(Setting, Field)>,
}

pub fn settings(
    shell: &Entity<XcVoxelShell>,
    plugin: &InstalledPlugin,
    window: &mut Window,
    cx: &mut App,
) {
    let launcher = backend::launcher(cx);
    let id = plugin.manifest.id.clone();
    let saved_text = shell.read(cx).state.t("plugins.secret_saved");
    let fields = plugin.manifest.settings.iter().map(|setting| {
        let value = plugin.state.settings.get(&setting.key).unwrap_or(&setting.default).clone();
        let field = match setting.kind {
            SettingKind::Text => {
                Field::Text(cx.new(|cx| InputState::new(window, cx).default_value(value)))
            }
            SettingKind::Secret => Field::Text(cx.new(|cx| {
                let saved = launcher.has_plugin_secret(&id, &setting.key);
                let input = InputState::new(window, cx).masked(true);
                if saved { input.placeholder(saved_text.clone()) } else { input }
            })),
            SettingKind::Toggle => Field::Toggle(value == "true"),
            SettingKind::Choice => Field::Choice(value),
        };
        (setting.clone(), field)
    });
    let fields = fields.collect();
    let title = plugin.manifest.name.clone();
    let form = cx.new(|_| SettingsForm { shell: shell.clone(), id, fields });
    window.open_dialog(cx, move |dialog, _, _| {
        let submit = form.clone();
        dialog
            .title(title.clone())
            .w(px(480.0))
            .on_ok(move |_, _, cx| submit.update(cx, |form, cx| form.submit(cx)))
            .child(form.clone())
    });
}

impl SettingsForm {
    fn submit(&mut self, cx: &mut Context<Self>) -> bool {
        let launcher = backend::launcher(cx);
        let mut result = Ok(());
        for (setting, field) in &self.fields {
            let value = match field {
                Field::Text(input) => input.read(cx).value().to_string(),
                Field::Toggle(on) => on.to_string(),
                Field::Choice(value) => value.clone(),
            };
            // An empty secret means that the saved one stays.
            if setting.kind == SettingKind::Secret && value.trim().is_empty() {
                continue;
            }
            result = result.and(launcher.set_plugin_setting(&self.id, &setting.key, &value));
        }
        self.shell.update(cx, |shell, cx| shell.stores_changed(result, cx));
        true
    }

    fn control(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let (setting, field) = &self.fields[ix];
        match field {
            Field::Text(input) => {
                let input = Input::new(input).aria_label(setting.label.clone());
                if setting.kind == SettingKind::Secret { input.mask_toggle() } else { input }
                    .into_any_element()
            }
            Field::Toggle(on) => switch(("plugin-toggle", ix))
                .accessibility_label(setting.label.clone())
                .checked(*on)
                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                    this.fields[ix].1 = Field::Toggle(*on);
                    cx.notify();
                }))
                .into_any_element(),
            Field::Choice(value) => {
                let options = setting.options.iter().map(|option| option.clone().into()).collect();
                let selected = setting.options.iter().position(|option| option == value);
                let (form, options_of) = (cx.entity(), setting.options.clone());
                choice(("plugin-choice", ix), options, selected, value.clone(), move |n, _, cx| {
                    form.update(cx, |form, cx| {
                        form.fields[ix].1 = Field::Choice(options_of[n].clone());
                        cx.notify();
                    });
                })
                .into_any_element()
            }
        }
    }
}

impl Render for SettingsForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let controls: Vec<AnyElement> =
            (0..self.fields.len()).map(|ix| self.control(ix, cx)).collect();
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let form = cx.entity();
        form_body()
            .children(self.fields.iter().zip(controls).map(|((setting, field), control)| {
                let text = v_flex()
                    .child(div().text_color(p.text_secondary).child(setting.label.clone()))
                    .when(!setting.description.is_empty(), |el| {
                        el.child(hint(setting.description.clone(), p))
                    });
                if matches!(field, Field::Text(_)) {
                    v_flex().gap(u(6.0)).child(text).child(control)
                } else {
                    h_flex().justify_between().gap(u(16.0)).child(text).child(control)
                }
            }))
            .child(form_footer(state.t("action.cancel"), state.t("action.save"), move |_, cx| {
                form.update(cx, |form, cx| form.submit(cx))
            }))
    }
}
