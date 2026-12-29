//! What an instance is put together from: LWJGL, Minecraft, a mod loader, and what users add.

use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, Context, Div, ExternalPaths, SharedString, Task, Window, div, px,
};
use xcvoxel_app::{Launcher, Part, part_of};
use xcvoxel_core::{InstanceRecord, LoaderKind, McVersion};
use xcvoxel_instance::{Component, JarUse};
use xcvoxel_meta::{LoaderVersion, loader_versions, preferred_version};

use super::SettingsTab;
use crate::backend;
use crate::components::{
    Disableable as _, Menu, MenuItem, NeedsInternet as _, badge, button, card, card_row, choice,
    hint, icon_plate, more_button, pressable, section_title, setting_row, small_icon, switch, u,
};
use crate::dialogs::{change_version, form_body, pick_files, prompt};
use crate::main_window::open_link;
use crate::reorder::successor;
use crate::state::LauncherState;
use crate::theme_bridge::XcPalette;

const OPTIFINE_PAGE: &str = "https://optifine.net/downloads";
const ICON_SIZE: f32 = 34.0;

/// Published builds for the versions an instance uses.
#[derive(Default)]
pub(super) struct Builds {
    /// Minecraft version and loader they belong to.
    of: Option<(String, LoaderKind)>,
    lwjgl: Vec<String>,
    /// The LWJGL this Minecraft brings along.
    usual_lwjgl: Option<String>,
    loader: Vec<LoaderVersion>,
    _task: Option<Task<()>>,
}

/// LiteLoader is the only loader that also runs next to another one.
fn takes_liteloader(inst: &InstanceRecord) -> bool {
    let parse = |version: &str| version.parse::<McVersion>().ok();
    let version = parse(&inst.mc_version);
    inst.loader == LoaderKind::Forge && version >= parse("1.5.2") && version <= parse("1.12.2")
}

impl SettingsTab {
    pub(super) fn load_builds(&mut self, cx: &mut Context<Self>) {
        let Some(inst) = self.shell.read(cx).state.instance(&self.id).cloned() else {
            return;
        };
        let of = Some((inst.mc_version.clone(), inst.loader));
        if self.builds.of == of {
            return;
        }
        let launcher = backend::launcher(cx);
        let work = async move {
            tokio::join!(
                launcher.lwjgl_versions(&inst.mc_version),
                loader_versions(launcher.net(), inst.loader, &inst.mc_version),
            )
        };
        let task = backend::run(cx, work, |this: &mut Self, (lwjgl, loader), _| {
            (this.builds.lwjgl, this.builds.usual_lwjgl) = lwjgl.unwrap_or_default();
            this.builds.loader = loader.unwrap_or_default();
        });
        self.builds = Builds { of, _task: Some(task), ..Builds::default() };
    }

    fn change_loader(&self, loader: LoaderKind, build: Option<String>, cx: &mut Context<Self>) {
        let id = self.id.clone();
        self.shell.update(cx, |shell, cx| {
            let version = shell.state.instance(&id).map(|inst| inst.mc_version.clone());
            shell.change_version(&id, &version.unwrap_or_default(), loader, build, cx);
        });
    }

    fn open_component(&self, component: &Component, cx: &mut Context<Self>) {
        if let Some(inst) = self.shell.read(cx).state.instance(&self.id) {
            let file = backend::launcher(cx).component_file(inst, component);
            cx.open_with_system(&file);
        }
    }

    // ---- Work that may need the network -------------------------------------------------------

    /// Do something with the instance that shows up in the downloads.
    fn component_job<T: Send + 'static, F>(
        &self,
        title: impl Into<String>,
        work: impl FnOnce(Launcher, InstanceRecord, backend::ProgressSender) -> F + 'static,
        done: impl FnOnce(T, &mut App) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) where
        F: Future<Output = xcvoxel_app::AppResult<T>> + Send + 'static,
    {
        self.shell.update(cx, |shell, cx| {
            let Some(inst) = shell.state.instance(&self.id).cloned() else {
                return;
            };
            let job = shell.new_job(title, Some(&inst.id));
            shell.start_job(
                job,
                |launcher, progress| work(launcher, inst, progress),
                |_, result, _, cx| done(result, cx),
                window,
                cx,
            );
        });
    }

    fn add_files(&self, files: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        for file in files {
            let title = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
            self.component_job(
                title,
                |launcher, inst, progress| async move {
                    launcher.add_component(&inst, file, progress.callback()).await
                },
                |(), _| {},
                window,
                cx,
            );
        }
    }

    fn customize(&self, part: Part, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.component_job(
            name,
            move |launcher, inst, _| async move { launcher.customize(&inst, part).await },
            |file, cx| cx.open_with_system(&file),
            window,
            cx,
        );
    }

    fn remove(&self, component: &Component, window: &mut Window, cx: &mut Context<Self>) {
        self.shell.update(cx, |shell, cx| {
            let Some(inst) = shell.state.instance(&self.id).cloned() else {
                return;
            };
            let file = component.patch.file.clone();
            let delete = move |launcher: Launcher, deletion| {
                let (inst, file) = (inst.clone(), file.clone());
                async move { launcher.remove_component(&inst, &file, deletion).await }
            };
            shell.delete(component.patch.name.clone(), delete, window, cx);
        });
    }

    // ---- Dialogs ------------------------------------------------------------------------------

    fn pick_files(
        &self,
        several: bool,
        window: &Window,
        cx: &Context<Self>,
        add: fn(&Self, Vec<PathBuf>, &mut Window, &mut Context<Self>),
    ) {
        let this = cx.entity();
        pick_files(several, window, cx, move |files, window, cx| {
            this.update(cx, |this, cx| add(this, files, window, cx));
        });
    }

    fn ask_for_optifine(&self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        let version = state.instance(&self.id).map(|inst| inst.mc_version.clone());
        let body = state.tf("parts.optifine", &[("version", &version.unwrap_or_default())]);
        let (page, pick) = (state.t("parts.optifine_page"), state.t("instance.java_pick"));
        let (p, this) = (state.palette, cx.entity());
        window.open_dialog(cx, move |dialog, _, _| {
            let this = this.clone();
            let buttons = h_flex()
                .justify_end()
                .gap(u(8.0))
                .child(
                    button("optifine-page")
                        .icon(small_icon(IconName::ExternalLink))
                        .label(page.clone())
                        .on_click(|_, window, cx| open_link(OPTIFINE_PAGE, window, cx)),
                )
                .child(button("optifine-file").primary().label(pick.clone()).on_click(
                    move |_, window, cx| {
                        window.close_dialog(cx);
                        this.update(cx, |this, cx| {
                            this.pick_files(false, window, cx, Self::add_files)
                        });
                    },
                ));
            dialog.title("OptiFine").w(px(480.0)).child(
                form_body()
                    .child(div().text_color(p.text_secondary).child(body.clone()))
                    .child(buttons),
            )
        });
    }

    fn ask_for_name(&self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        let prompt = prompt::Prompt {
            title: state.t("parts.empty"),
            explanation: Some(state.t("parts.empty_hint")),
            placeholder: state.t("options.env_name"),
            confirm: state.t("action.create"),
            ..prompt::Prompt::default()
        };
        let this = cx.entity();
        let submit = move |name: &str, _: &mut Window, cx: &mut App| {
            let launcher = backend::launcher(cx);
            this.update(cx, |this, cx| {
                let inst = this.shell.read(cx).state.instance(&this.id).cloned();
                let Some(inst) = inst else { return Ok(()) };
                let file = launcher.new_component(&inst, name).map_err(|err| err.to_string())?;
                this.shell.update(cx, |shell, cx| shell.files_changed(cx));
                cx.open_with_system(&file);
                Ok(())
            })
        };
        prompt::open(&self.shell, prompt, submit, window, cx);
    }

    fn ask_for_argument(&self, component: &Component, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        let prompt = prompt::Prompt {
            title: state.t("instance.agent_argument"),
            value: component.argument.clone().into(),
            confirm: state.t("action.save"),
            ..prompt::Prompt::default()
        };
        let (this, file) = (cx.entity(), component.patch.file.clone());
        let submit = move |argument: &str, _: &mut Window, cx: &mut App| {
            let launcher = backend::launcher(cx);
            this.update(cx, |this, cx| {
                if let Some(inst) = this.shell.read(cx).state.instance(&this.id) {
                    let result = launcher.set_agent_argument(inst, &file, argument);
                    result.map_err(|err| err.to_string())?;
                }
                this.shell.update(cx, |shell, cx| shell.files_changed(cx));
                Ok(())
            })
        };
        prompt::open(&self.shell, prompt, submit, window, cx);
    }

    // ---- Interface ----------------------------------------------------------------------------

    /// LWJGL, Minecraft or the mod loader.
    fn part_row(
        &self,
        part: Part,
        state: &LauncherState,
        inst: &InstanceRecord,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = state.palette;
        let is_blocked = self.is_blocked(state);
        let (name, icon): (SharedString, _) = match part {
            Part::Lwjgl => ("LWJGL".into(), plain_icon(IconName::Layers, p)),
            Part::Minecraft => ("Minecraft".into(), logo(LoaderKind::Vanilla, p)),
            Part::Loader if inst.loader == LoaderKind::Vanilla => {
                (state.t("parts.no_loader"), plain_icon(IconName::Puzzle, p))
            }
            Part::Loader => (inst.loader.display_name().into(), logo(inst.loader, p)),
        };
        let own = self.components.iter().find(|one| part_of(inst, one) == Some(part));
        if let Some(own) = own {
            let (edited, removed) = (own.clone(), own.clone());
            let edit = button((element_name(part), 0_usize))
                .label(state.t("action.edit"))
                .on_click(cx.listener(move |this, _, _, cx| this.open_component(&edited, cx)));
            let reset = button((element_name(part), 1_usize))
                .label(state.t("parts.reset"))
                .disabled(is_blocked)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.remove(&removed, window, cx);
                }));
            let detail = own.version.clone().unwrap_or_default().into();
            return row(icon, name, detail, p)
                .child(badge(state.t("parts.changed"), p.accent_aqua))
                .child(edit)
                .child(reset)
                .into_any_element();
        }

        let change = |key: &str| {
            let (shell, id) = (self.shell.clone(), self.id.clone());
            button((element_name(part), 0_usize))
                .label(state.t(key))
                .disabled(is_blocked)
                .on_click(move |_, window, cx| change_version::open(&shell, &id, window, cx))
        };
        let menu = self.part_menu(part, name.to_string(), state, cx);
        let row = match part {
            Part::Lwjgl => {
                let detail = state.t("instance.lwjgl_hint");
                row(icon, name, detail, p).child(self.lwjgl_choice(state, cx))
            }
            Part::Minecraft => {
                row(icon, name, inst.mc_version.clone().into(), p).child(change("action.change"))
            }
            Part::Loader if inst.loader == LoaderKind::Vanilla => {
                return row(icon, name, state.t("parts.no_loader_hint"), p)
                    .child(change("action.install"))
                    .into_any_element();
            }
            Part::Loader => {
                let newest = preferred_version(&self.builds.loader);
                let detail = match (&inst.loader_version, newest) {
                    (Some(version), _) => version.clone().into(),
                    (None, Some(newest)) => {
                        state.tf("parts.recommended", &[("version", &newest.version)])
                    }
                    (None, None) => state.t("create.recommended_build"),
                };
                let is_newer = |newest: &&LoaderVersion| {
                    let place = |version: &str| {
                        self.builds.loader.iter().position(|build| build.version == version)
                    };
                    let used = inst.loader_version.as_deref();
                    used.is_some_and(|used| place(used) > place(&newest.version))
                };
                let update = newest.filter(is_newer).map(|newest| {
                    let (loader, version) = (inst.loader, newest.version.clone());
                    button("update-loader")
                        .icon(small_icon(IconName::CircleArrowUp))
                        .label(state.tf("parts.update", &[("version", &version)]))
                        .needs_internet(state)
                        .disabled(is_blocked)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.change_loader(loader, Some(version.clone()), cx);
                        }))
                });
                let change_loader = {
                    let (shell, id, builds) =
                        (self.shell.clone(), self.id.clone(), self.builds.loader.clone());
                    button((element_name(part), 0_usize))
                        .label(state.t("action.change"))
                        .disabled(is_blocked)
                        .on_click(move |_, window, cx| {
                            change_version::open_loader(&shell, &id, builds.clone(), window, cx);
                        })
                };
                row(icon, name, detail, p).children(update).child(change_loader)
            }
        };
        let more = more_button((element_name(part), 2_usize), state).disabled(is_blocked);
        let row = row.id(element_name(part)).child(menu.behind(more, Anchor::TopRight));
        menu.on(row).into_any_element()
    }

    fn part_menu(
        &self,
        part: Part,
        name: String,
        state: &LauncherState,
        cx: &Context<Self>,
    ) -> Menu {
        let (this, customize, remove) =
            (cx.entity(), state.t("parts.customize"), state.t("action.remove"));
        let is_blocked = self.is_blocked(state);
        Menu::new(move |menu, _, _| {
            if is_blocked {
                return menu;
            }
            let (for_customize, for_remove, name) = (this.clone(), this.clone(), name.clone());
            let customize = MenuItem::new(customize.clone())
                .icon(small_icon(IconName::Braces))
                .on_click(move |_, window, cx| {
                    for_customize.update(cx, |this, cx| {
                        this.customize(part, name.clone(), window, cx);
                    });
                });
            let remove = MenuItem::new(remove.clone()).icon(small_icon(IconName::Trash)).on_click(
                move |_, _, cx| {
                    for_remove
                        .update(cx, |this, cx| this.change_loader(LoaderKind::Vanilla, None, cx));
                },
            );
            let menu = menu.item(customize);
            if part == Part::Loader { menu.item(remove) } else { menu }
        })
    }

    fn lwjgl_choice(&self, state: &LauncherState, cx: &Context<Self>) -> impl IntoElement + use<> {
        let versions = self.builds.lwjgl.clone();
        let wanted = self.settings.lwjgl_version.clone();
        let automatic = match &self.builds.usual_lwjgl {
            Some(version) => state.tf("parts.automatic", &[("version", version)]),
            None => state.t("instance.lwjgl_default"),
        };
        let mut options = vec![automatic];
        options.extend(versions.iter().map(|version| version.clone().into()));
        let selected = match &wanted {
            Some(wanted) => versions.iter().position(|version| version == wanted).map(|ix| ix + 1),
            None => Some(0),
        };
        let this = cx.entity();
        choice("lwjgl", options, selected, wanted.unwrap_or_default(), move |ix, _, cx| {
            let version = ix.checked_sub(1).and_then(|ix| versions.get(ix).cloned());
            this.update(cx, |this, cx| {
                this.edit(|settings| settings.lwjgl_version = version, cx);
            });
        })
    }

    fn component_row(
        &self,
        component: &Component,
        state: &LauncherState,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = state.palette;
        let (icon, usage) = match component.jar {
            Some(JarUse::InsideGame) => (IconName::Package, Some("parts.inside_game")),
            Some(JarUse::InsteadOfGame) => (IconName::Replace, Some("parts.instead_of_game")),
            Some(JarUse::Agent) => (IconName::Plug, Some("parts.agent")),
            None => (IconName::Braces, None),
        };
        let usage = usage.map(|key| state.t(key).to_string());
        let argument = Some(component.argument.clone()).filter(|argument| !argument.is_empty());
        let facts: Vec<String> =
            [component.version.clone(), usage, argument].into_iter().flatten().collect();
        let detail = match component.broken {
            true => state.t("parts.broken"),
            false if facts.is_empty() => component.patch.file.clone().into(),
            false => facts.join(" · ").into(),
        };
        let (file, name) = (component.patch.file.clone(), component.patch.name.clone());
        let is_blocked = self.is_blocked(state);
        let (this, component) = (cx.entity(), component.clone());
        let labels = ["action.edit", "instance.agent_argument", "action.remove"];
        let [edit, argument, remove] = labels.map(|key| state.t(key));
        let menu = Menu::new(move |menu, _, _| {
            if is_blocked {
                return menu;
            }
            type Action = fn(&SettingsTab, &Component, &mut Window, &mut Context<SettingsTab>);
            let item = |label: &SharedString, icon, action: Action| {
                let (this, component) = (this.clone(), component.clone());
                MenuItem::new(label.clone()).icon(small_icon(icon)).on_click(
                    move |_, window, cx| {
                        this.update(cx, |this, cx| action(this, &component, window, cx));
                    },
                )
            };
            let edit = item(&edit, IconName::Braces, |this, one, _, cx| {
                this.open_component(one, cx);
            });
            let argument = item(&argument, IconName::Pencil, Self::ask_for_argument);
            let menu = menu.item(edit);
            let menu =
                if component.jar == Some(JarUse::Agent) { menu.item(argument) } else { menu };
            menu.item(item(&remove, IconName::Trash, Self::remove))
        });
        let more = more_button(SharedString::from(format!("more-{file}")), state);
        let row = row(plain_icon(icon, p), name.clone().into(), detail, p)
            .id(SharedString::from(format!("component-{file}")))
            .child(menu.behind(more.disabled(is_blocked), Anchor::TopRight))
            .child(
                switch(SharedString::from(format!("use-{file}")))
                    .accessibility_label(name)
                    .checked(self.is_used(&file))
                    .disabled(is_blocked)
                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                        this.edit(
                            |settings| {
                                let mut all = settings.patches.iter_mut();
                                if let Some(patch) = all.find(|patch| patch.file == file) {
                                    patch.enabled = *on;
                                }
                            },
                            cx,
                        );
                    })),
            );
        menu.on(row)
    }

    fn is_used(&self, file: &str) -> bool {
        self.components.iter().any(|one| one.patch.file == file && one.patch.enabled)
    }

    fn is_blocked(&self, state: &LauncherState) -> bool {
        state.is_active(&self.id) || state.is_changing(&self.id)
    }

    /// Put a component into the place of another one.
    fn move_component(&mut self, moved: &str, target: &str, cx: &mut Context<Self>) {
        let order = self.settings.patches.iter().map(|patch| patch.file.as_str());
        let next = successor(order, moved, target).map(str::to_string);
        self.edit(
            |settings| {
                let patches = &mut settings.patches;
                let Some(from) = patches.iter().position(|patch| patch.file == moved) else {
                    return;
                };
                let patch = patches.remove(from);
                let to = next.and_then(|next| patches.iter().position(|one| one.file == next));
                patches.insert(to.unwrap_or(patches.len()), patch);
            },
            cx,
        );
    }

    /// Everything the user can add.
    fn add_button(
        &self,
        state: &LauncherState,
        inst: &InstanceRecord,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        type Action = fn(&SettingsTab, &mut Window, &mut Context<SettingsTab>);
        let mut entries: Vec<(SharedString, IconName, Action)> = Vec::new();
        let runs_optifine = [LoaderKind::Vanilla, LoaderKind::Forge, LoaderKind::LiteLoader];
        if runs_optifine.contains(&inst.loader) {
            entries.push(("OptiFine".into(), IconName::Sparkles, Self::ask_for_optifine));
        }
        if takes_liteloader(inst) {
            entries.push(("LiteLoader".into(), IconName::Puzzle, |this, window, cx| {
                this.component_job(
                    "LiteLoader",
                    |launcher, inst, _| async move { launcher.add_liteloader(&inst).await },
                    |(), _| {},
                    window,
                    cx,
                );
            }));
        }
        entries.push((state.t("parts.add_file"), IconName::Package, |this, window, cx| {
            this.pick_files(true, window, cx, Self::add_files);
        }));
        entries.push((state.t("parts.replace_game"), IconName::Replace, |this, window, cx| {
            this.pick_files(false, window, cx, |this, files, window, cx| {
                let Some(file) = files.into_iter().next() else { return };
                let add = move |launcher: Launcher, inst: InstanceRecord| {
                    launcher.add_jar(&inst, &file, JarUse::InsteadOfGame)
                };
                this.component_job(
                    "Minecraft.jar",
                    |launcher, inst, _| async move { add(launcher, inst) },
                    |(), _| {},
                    window,
                    cx,
                );
            });
        }));
        entries.push((state.t("parts.empty"), IconName::Braces, Self::ask_for_name));

        let this = cx.entity();
        button("add-component")
            .icon(small_icon(IconName::Plus))
            .label(state.t("action.add"))
            .dropdown_caret(true)
            .disabled(self.is_blocked(state))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                entries.iter().fold(menu, |menu, (label, icon, action)| {
                    let (this, action) = (this.clone(), *action);
                    menu.item(MenuItem::new(label.clone()).icon(small_icon(*icon)).on_click(
                        move |_, window, cx| {
                            this.update(cx, |this, cx| action(this, window, cx));
                        },
                    ))
                })
            })
    }

    fn compatible_versions_card(
        &self,
        state: &LauncherState,
        inst: &InstanceRecord,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = state.palette;
        let is_blocked = self.is_blocked(state);
        let (shell, id) = (self.shell.clone(), self.id.clone());
        let edit_btn = button("edit-compat-versions")
            .icon(small_icon(if self.settings.compatible_mc_versions.is_empty() {
                IconName::Plus
            } else {
                IconName::Pencil
            }))
            .label(state.t(if self.settings.compatible_mc_versions.is_empty() {
                "parts.compat_add"
            } else {
                "action.edit"
            }))
            .disabled(is_blocked)
            .on_click(move |_, window, cx| {
                change_version::open_compatible_versions(&shell, &id, window, cx);
            });

        // Quick one-click suggestion for patch versions such as `26.4.1` -> `26.4`.
        let suggested_parent =
            inst.mc_version.rsplit_once('.').map(|(prefix, _)| prefix.to_string()).filter(
                |parent| {
                    parent.contains('.')
                        && !self.settings.compatible_mc_versions.iter().any(|v| v == parent)
                        && state
                            .mojang_manifest
                            .as_ref()
                            .is_none_or(|m| m.versions.iter().any(|v| v.id == *parent))
                },
            );

        let chips: Vec<AnyElement> = self
            .settings
            .compatible_mc_versions
            .iter()
            .enumerate()
            .map(|(ix, version)| {
                let to_remove = version.clone();
                let label: SharedString = version.clone().into();
                let remove_label = state.t("action.remove");
                pressable(
                    SharedString::from(format!("remove-compat-{ix}")),
                    SharedString::from(format!("{label} · {remove_label}")),
                    p,
                )
                .flex()
                .items_center()
                .h(u(28.0))
                .px(u(10.0))
                .gap(u(6.0))
                .rounded(p.radius_sm)
                .bg(p.accent_aqua_soft)
                .text_color(p.accent_aqua)
                .text_size(u(13.0))
                .hover(move |s| s.bg(p.bg_elevated))
                .child(label)
                .child(small_icon(IconName::X))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.is_blocked(&this.shell.read(cx).state) {
                        return;
                    }
                    let version = to_remove.clone();
                    this.edit(
                        |settings| settings.compatible_mc_versions.retain(|v| v != &version),
                        cx,
                    );
                    this.shell.update(cx, |shell, cx| shell.files_changed(cx));
                }))
                .into_any_element()
            })
            .collect();

        let suggestion_chip = suggested_parent.map(|parent| {
            let to_add = parent.clone();
            let label = state.tf("parts.compat_quick_add", &[("version", &parent)]);
            pressable("quick-add-compat", label.clone(), p)
                .flex()
                .items_center()
                .h(u(28.0))
                .px(u(10.0))
                .gap(u(5.0))
                .rounded(p.radius_sm)
                .bg(p.bg_input)
                .text_color(p.text_secondary)
                .text_size(u(13.0))
                .hover(move |s| s.bg(p.bg_elevated).text_color(p.text_primary))
                .child(small_icon(IconName::Plus))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.is_blocked(&this.shell.read(cx).state) {
                        return;
                    }
                    let version = to_add.clone();
                    this.edit(
                        |settings| {
                            if !settings.compatible_mc_versions.iter().any(|v| v == &version) {
                                settings.compatible_mc_versions.push(version);
                            }
                        },
                        cx,
                    );
                    this.shell.update(cx, |shell, cx| shell.files_changed(cx));
                }))
                .into_any_element()
        });

        let has_chips = !chips.is_empty() || suggestion_chip.is_some();
        card(p)
            .child(setting_row(
                state.t("parts.compat_versions"),
                Some(state.t("parts.compat_versions_hint")),
                edit_btn,
                p,
            ))
            .when(has_chips, |el| {
                el.child(
                    card_row(p).flex_wrap().gap(u(8.0)).children(chips).children(suggestion_chip),
                )
            })
            .into_any_element()
    }

    pub(super) fn version(
        &self,
        state: &LauncherState,
        inst: &InstanceRecord,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = state.palette;
        let parts = [Part::Lwjgl, Part::Minecraft, Part::Loader];
        let added = self.components.iter().filter(|one| part_of(inst, one).is_none());
        let rows: Vec<AnyElement> = added
            .map(|component| {
                let (file, target) = (component.patch.file.clone(), component.patch.file.clone());
                let drawn = component.clone();
                let handle = self.order.handle(file.clone(), p, cx, move |this: &Self, cx| {
                    let state = &this.shell.read(cx).state;
                    this.component_row(&drawn, state, cx).into_any_element()
                });
                let entry = handle.child(self.component_row(component, state, cx));
                self.order.slot(file, entry.into_any_element(), p, cx, move |this, moved, cx| {
                    this.move_component(moved, &target, cx);
                })
            })
            .collect();
        let load = button("load-files")
            .label(state.t("action.download"))
            .needs_internet(state)
            .disabled(self.is_blocked(state))
            .on_click(cx.listener(|this, _, window, cx| {
                let name = this.shell.read(cx).state.instance(&this.id).map(|i| i.name.clone());
                this.component_job(
                    name.unwrap_or_default(),
                    |launcher, inst, progress| async move {
                        launcher.load_files(&inst, progress.callback()).await
                    },
                    |(), _| {},
                    window,
                    cx,
                );
            }));

        let repair = {
            let (shell, id) = (self.shell.clone(), self.id.clone());
            button("repair-files")
                .icon(small_icon(IconName::Wrench))
                .label(state.t("instance.repair"))
                .needs_internet(state)
                .disabled(self.is_blocked(state))
                .on_click(move |_, window, cx| {
                    shell.update(cx, |shell, cx| shell.repair_instance(&id, window, cx));
                })
        };

        let compat_card = self.compatible_versions_card(state, inst, cx);

        v_flex()
            .id("parts")
            .gap(u(20.0))
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(p.accent_aqua_soft))
            .on_drop(cx.listener(|this, dropped: &ExternalPaths, window, cx| {
                this.add_files(dropped.paths().to_vec(), window, cx);
            }))
            .child(card(p).children(parts.map(|part| self.part_row(part, state, inst, cx))))
            .child(compat_card)
            .child(
                h_flex()
                    .gap(u(16.0))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(section_title(state.t("parts.added"), p))
                            .child(hint(state.t("parts.added_hint"), p)),
                    )
                    .child(self.add_button(state, inst, cx)),
            )
            .when(!rows.is_empty(), |el| el.child(card(p).children(rows)))
            .child(
                card(p)
                    .child(setting_row(
                        state.t("parts.load"),
                        Some(state.t("parts.load_hint")),
                        load,
                        p,
                    ))
                    .child(setting_row(
                        state.t("instance.repair_title"),
                        Some(state.t("instance.repair_hint")),
                        repair,
                        p,
                    )),
            )
            .into_any_element()
    }
}

fn element_name(part: Part) -> &'static str {
    match part {
        Part::Lwjgl => "part-lwjgl",
        Part::Minecraft => "part-minecraft",
        Part::Loader => "part-loader",
    }
}

fn row(icon: Div, name: SharedString, detail: SharedString, p: XcPalette) -> Div {
    let text = v_flex()
        .flex_1()
        .min_w_0()
        .child(div().truncate().child(name))
        .child(hint(detail, p).truncate());
    card_row(p).child(icon).child(text)
}

fn logo(loader: LoaderKind, p: XcPalette) -> Div {
    icon_plate(loader.default_icon_key(), "", ICON_SIZE, p)
}

fn plain_icon(icon: IconName, p: XcPalette) -> Div {
    h_flex()
        .flex_none()
        .size(u(ICON_SIZE))
        .justify_center()
        .rounded(p.radius_sm)
        .bg(p.bg_input)
        .text_color(p.text_secondary)
        .child(small_icon(icon))
}
