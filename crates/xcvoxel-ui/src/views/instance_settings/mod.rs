//! Settings of a single instance.

mod version;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, Focusable as _, FontWeight, SharedString, Subscription, Task,
    Window, div,
};
use xcvoxel_app::InstanceStorage;
use xcvoxel_core::{
    DEFAULT_SYNC_PROFILE_ID, GraphicsBackend, InstanceRecord, InstanceSyncConfig, InstanceSyncMode,
    LoaderKind, McVersion,
};
use xcvoxel_instance::{Component, InstanceSettings};

use self::version::Builds;
use super::game_options::{GameOptionsView, GameSection};
use crate::backend;
use crate::components::{
    Disableable as _, MenuItem, button, card, card_row, choice, hint, icon_button, icon_plate,
    input_row, section_entry, section_list, section_title, segmented, setting_row, small_icon,
    storage_bar, storage_legend, storage_segments, switch, u,
};
use crate::dialogs::new_instance::category_choice;
use crate::dialogs::{self, pick_files, pick_folder};
use crate::format;
use crate::reorder::Reorder;
use crate::shell::XcVoxelShell;
use crate::state::{LauncherState, NoticeKind, Page, SettingsSection};
use crate::views::instance_actions::open_folder;

pub const GRAPHICS_OPTIONS: [(GraphicsBackend, &str); 3] = [
    (GraphicsBackend::Auto, "graphics.auto"),
    (GraphicsBackend::Vulkan, "graphics.vulkan"),
    (GraphicsBackend::OpenGl, "graphics.opengl"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    General,
    Version,
    Game,
    Java,
    Sync,
    Advanced,
}

const SECTIONS: [(Section, &str, IconName); 6] = [
    (Section::General, "instance.general", IconName::SlidersHorizontal),
    (Section::Version, "instance.version", IconName::Boxes),
    (Section::Game, "settings.game", IconName::Gamepad2),
    (Section::Java, "settings.java", IconName::Coffee),
    (Section::Sync, "settings.sync", IconName::RefreshCw),
    (Section::Advanced, "instance.advanced", IconName::Terminal),
];

const SYNC_MODES: [(InstanceSyncMode, &str); 3] = [
    (InstanceSyncMode::Default, "sync.instance_mode_default"),
    (InstanceSyncMode::Profile, "sync.instance_mode_profile"),
    (InstanceSyncMode::Off, "sync.instance_mode_off"),
];

pub struct SettingsTab {
    shell: Entity<XcVoxelShell>,
    id: String,
    section: Section,
    settings: InstanceSettings,
    seen: u64,
    name: Entity<InputState>,
    notes: Entity<TextareaState>,
    options: Entity<GameOptionsView>,
    components: Vec<Component>,
    order: Reorder,
    builds: Builds,
    storage: Option<InstanceStorage>,
    storage_seen: Option<u64>,
    storage_task: Option<Task<()>>,
    _subscriptions: [Subscription; 2],
}

impl SettingsTab {
    pub fn new(
        shell: Entity<XcVoxelShell>,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = &shell.read(cx).state;
        let seen = state.files_revision;
        let automatic = state.t("settings.window_auto");
        let inst = state.instance(&id).cloned();
        let settings = inst.as_ref().and_then(|inst| backend::launcher(cx).settings(inst).ok());
        let settings = settings.unwrap_or_default();
        let components = inst.as_ref().and_then(|inst| backend::launcher(cx).components(inst).ok());
        let components = components.unwrap_or_default();
        let name_text = inst.map(|inst| inst.name).unwrap_or_default();
        let name = cx.new(|cx| InputState::new(window, cx).default_value(name_text));
        let notes =
            cx.new(|cx| TextareaState::new(window, cx).default_value(settings.notes.clone()));
        // Written while the user types, so nothing is lost when the tab closes.
        let subscriptions = [
            cx.subscribe(&name, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.save_name(cx);
                }
            }),
            cx.subscribe(&notes, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.save_notes(cx);
                }
            }),
        ];
        let (handle, instance) = (shell.clone(), Some(id.clone()));
        let options = cx.new(|cx| GameOptionsView::new(handle, automatic, instance, window, cx));
        Self {
            shell,
            id,
            section: Section::General,
            settings,
            seen,
            name,
            notes,
            options,
            components,
            order: Reorder::new("components"),
            builds: Builds::default(),
            storage: None,
            storage_seen: None,
            storage_task: None,
            _subscriptions: subscriptions,
        }
    }

    // ---- Data -------------------------------------------------------------------------------

    /// Change the settings on the disk and read them back.
    fn edit(&mut self, edit: impl FnOnce(&mut InstanceSettings), cx: &mut Context<Self>) {
        let id = self.id.clone();
        self.shell.update(cx, |shell, cx| {
            shell.state.edit_settings(&id, edit);
            cx.notify();
        });
        self.reload(cx);
        cx.notify();
    }

    fn reload(&mut self, cx: &Context<Self>) {
        let state = &self.shell.read(cx).state;
        self.seen = state.files_revision;
        let (launcher, inst) = (backend::launcher(cx), state.instance(&self.id));
        if let Some(settings) = inst.and_then(|inst| launcher.settings(inst).ok()) {
            self.settings = settings;
        }
        if let Some(components) = inst.and_then(|inst| launcher.components(inst).ok()) {
            self.components = components;
        }
    }

    fn save_name(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_string();
        let state = &self.shell.read(cx).state;
        if state.instance(&self.id).is_some_and(|inst| inst.name != name) {
            let id = self.id.clone();
            self.shell.update(cx, |shell, cx| {
                shell.state.rename_instance(&id, &name);
                cx.notify();
            });
        }
    }

    fn save_notes(&mut self, cx: &mut Context<Self>) {
        let notes = self.notes.read(cx).value().trim_end().to_string();
        if notes != self.settings.notes {
            self.edit(|settings| settings.notes = notes, cx);
        }
    }

    /// Show what was changed elsewhere, but not while the user types there.
    fn fill_fields(&self, window: &mut Window, cx: &mut Context<Self>) {
        let inst = self.shell.read(cx).state.instance(&self.id);
        let name = inst.map(|inst| inst.name.clone()).unwrap_or_default();
        self.name.update(cx, |field, cx| {
            if field.value().trim() != name && !field.focus_handle(cx).is_focused(window) {
                field.set_value(name, window, cx);
            }
        });
        self.notes.update(cx, |field, cx| {
            let notes = &self.settings.notes;
            if field.value().trim_end() != notes && !field.focus_handle(cx).is_focused(window) {
                field.set_value(notes.clone(), window, cx);
            }
        });
    }

    fn edit_sync(&mut self, change: impl FnOnce(&mut InstanceSyncConfig), cx: &mut Context<Self>) {
        let mut current = self.settings.effective_sync();
        change(&mut current);
        self.edit(
            |settings| {
                settings.sync = current;
                settings.sync_group = None;
            },
            cx,
        );
    }

    fn load_storage(&mut self, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        if self.storage_seen == Some(state.files_revision) {
            return;
        }
        self.storage_seen = Some(state.files_revision);
        let Some(inst) = state.instance(&self.id).cloned() else {
            return;
        };
        let launcher = backend::launcher(cx);
        self.storage_task = Some(backend::run(
            cx,
            async move { launcher.instance_storage(&inst).await },
            |this: &mut Self, result, _| {
                if let Ok(storage) = result {
                    this.storage = Some(storage);
                }
            },
        ));
    }

    // ---- Sections ---------------------------------------------------------------------------

    fn general(
        &self,
        state: &LauncherState,
        inst: &InstanceRecord,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = state.palette;
        let (for_icon, for_category, for_graphics, for_delete) =
            (self.shell.clone(), self.shell.clone(), self.shell.clone(), self.shell.clone());
        let ids: [String; 4] = std::array::from_fn(|_| self.id.clone());
        let [icon_id, category_id, graphics_id, delete_id] = ids;
        let icon = h_flex()
            .gap(u(12.0))
            .child(icon_plate(&inst.icon_key, &inst.plate, 44.0, p))
            .child(button("change-icon").label(state.t("action.change")).on_click(
                move |_, window, cx| {
                    dialogs::look::open(&for_icon, &icon_id, window, cx);
                },
            ));
        let category = category_choice(state, &inst.group_name, move |name, cx| {
            for_category.update(cx, |shell, cx| {
                shell.state.move_instance(&category_id, &name, None);
                cx.notify();
            });
        });
        let account_row = {
            let mut options = vec![state.t("instance.settings_account_default")];
            let ids: Vec<String> = state.accounts.iter().map(|acc| acc.id.clone()).collect();
            options.extend(state.accounts.iter().map(|acc| acc.username.clone().into()));
            let selected = match self.settings.account_id.as_deref() {
                Some(bound) => {
                    ids.iter().position(|id| id == bound).map_or(Some(0), |ix| Some(ix + 1))
                }
                None => Some(0),
            };
            let this = cx.entity();
            let picker = choice(
                "instance-account",
                options,
                selected,
                state.t("instance.settings_account_default"),
                move |ix, _, cx| {
                    let chosen = ix.checked_sub(1).and_then(|i| ids.get(i).cloned());
                    this.update(cx, |this, cx| {
                        this.edit(|settings| settings.account_id = chosen, cx);
                    });
                },
            );
            setting_row(
                state.t("instance.settings_account"),
                Some(state.t("instance.settings_account_hint")),
                picker,
                p,
            )
        };
        // Older versions only know OpenGL.
        let has_backends =
            inst.mc_version.parse::<McVersion>().is_ok_and(|v| v.supports_vulkan_backend());
        let graphics = has_backends.then(|| {
            let selected =
                GRAPHICS_OPTIONS.iter().position(|(backend, _)| *backend == inst.graphics_backend);
            let options = GRAPHICS_OPTIONS.map(|(_, key)| state.t(key));
            let control = segmented("graphics", options, selected, p, move |ix, _, cx| {
                for_graphics.update(cx, |shell, cx| {
                    shell.state.set_instance_graphics(&graphics_id, GRAPHICS_OPTIONS[*ix].0);
                    cx.notify();
                });
            });
            let explanation = Some(state.t("instance.settings_graphics_hint"));
            setting_row(state.t("instance.settings_graphics"), explanation, control, p)
        });
        let folder = state.game_dir(inst);
        let shown = folder.display().to_string();
        let open = button("open-folder")
            .label(state.t("instance.open_folder"))
            .on_click(move |_, _, cx| open_folder(&folder, cx));
        let storage_card = match &self.storage {
            None => card(p).child(setting_row(
                state.t("storage.breakdown_title"),
                None,
                hint(state.t("settings.counting"), p),
                p,
            )),
            Some(usage) => {
                let segments = storage_segments(usage, state);
                let mut body = v_flex()
                    .w_full()
                    .px(u(18.0))
                    .py(u(14.0))
                    .gap(u(10.0))
                    .child(
                        h_flex()
                            .w_full()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_color(p.text_primary)
                                    .child(state.t("storage.breakdown_title")),
                            )
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.text_primary)
                                    .child(format::bytes(usage.total)),
                            ),
                    )
                    .child(storage_bar("inst-storage", &segments, 10.0, p));
                if segments.is_empty() {
                    body = body.child(hint(state.t("settings.nothing_there"), p));
                } else {
                    body = body.child(storage_legend(&segments, p));
                }
                card(p).child(body)
            }
        };
        let delete = button("delete-instance")
            .danger()
            .label(state.t("instance.delete"))
            .disabled(state.is_active(&self.id) || state.is_changing(&self.id))
            .on_click(move |_, window, cx| {
                dialogs::confirm_delete_instances(&for_delete, vec![delete_id.clone()], window, cx);
            });
        v_flex()
            .gap(u(20.0))
            .child(
                card(p)
                    .child(input_row(
                        state.t("instance.settings_name"),
                        SharedString::default(),
                        &self.name,
                        300.0,
                        p,
                    ))
                    .child(setting_row(state.t("instance.settings_icon"), None, icon, p))
                    .child(setting_row(state.t("instance.settings_category"), None, category, p))
                    .child(account_row)
                    .children(graphics)
                    .child(setting_row(
                        state.t("instance.settings_folder"),
                        Some(shown.into()),
                        open,
                        p,
                    )),
            )
            .child(storage_card)
            .child(v_flex().gap(u(10.0)).child(section_title(state.t("instance.notes"), p)).child(
                Textarea::new(&self.notes).aria_label(state.t("instance.notes")).h(u(120.0)),
            ))
            .child(card(p).child(setting_row(
                state.t("instance.delete"),
                Some(state.t("instance.settings_delete_hint")),
                delete,
                p,
            )))
            .into_any_element()
    }

    /// Options every instance can have on its own.
    fn game_options(&self, section: GameSection, cx: &mut Context<Self>) -> AnyElement {
        self.options.update(cx, |view, _| view.show(section));
        self.options.clone().into_any_element()
    }

    fn sync_section(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        let cfg = &state.local_sync;
        let eff = self.settings.effective_sync();
        let selected_mode = SYNC_MODES.iter().position(|(m, _)| *m == eff.mode);
        let default_pid = cfg.default_profile.clone();
        let mode_control = segmented(
            "inst-sync-mode",
            SYNC_MODES.map(|(_, key)| state.t(key)),
            selected_mode,
            p,
            cx.listener(move |this, ix: &usize, _, cx| {
                let mode = SYNC_MODES[*ix].0;
                let fallback = default_pid.clone();
                this.edit_sync(
                    |sync| {
                        sync.mode = mode;
                        if mode == InstanceSyncMode::Profile && sync.profile.is_none() {
                            sync.profile = Some(fallback);
                        }
                    },
                    cx,
                );
            }),
        );

        let active_profile = match eff.mode {
            InstanceSyncMode::Off => None,
            InstanceSyncMode::Default if cfg.enabled => {
                cfg.profile(&cfg.default_profile).or_else(|| cfg.profile(DEFAULT_SYNC_PROFILE_ID))
            }
            InstanceSyncMode::Default => None,
            InstanceSyncMode::Profile => eff.profile.as_deref().and_then(|id| cfg.profile(id)),
        };

        let status: SharedString = match (eff.mode, active_profile) {
            (InstanceSyncMode::Off, _) => state.t("sync.instance_status_off"),
            (_, Some(profile)) => {
                let label = state.sync_profile_label(profile);
                state.tf("sync.instance_status_active", &[("profile", &label)])
            }
            (InstanceSyncMode::Default, None) => state.t("sync.instance_status_disabled"),
            (InstanceSyncMode::Profile, None) => state.t("sync.instance_status_off"),
        };

        let profile_row = (eff.mode == InstanceSyncMode::Profile).then(|| {
            let ids: Vec<String> = cfg.profiles.iter().map(|prof| prof.id.clone()).collect();
            let labels: Vec<SharedString> =
                cfg.profiles.iter().map(|prof| state.sync_profile_label(prof)).collect();
            let current_id = eff.profile.as_deref().unwrap_or(DEFAULT_SYNC_PROFILE_ID);
            let selected = ids.iter().position(|id| id == current_id);
            let this = cx.entity();
            let picker = choice(
                "inst-sync-profile",
                labels,
                selected,
                state.t("sync.default_profile"),
                move |ix, _, cx| {
                    if let Some(id) = ids.get(ix).cloned() {
                        this.update(cx, |this, cx| {
                            this.edit_sync(|sync| sync.profile = Some(id), cx);
                        });
                    }
                },
            );
            setting_row(state.t("sync.profile"), None, picker, p)
        });

        let for_open = self.shell.clone();
        let open_global = button("open-sync-settings")
            .ghost()
            .label(state.t("sync.open_settings"))
            .on_click(move |_, _, cx| {
                for_open.update(cx, |shell, cx| {
                    shell.open_page(Page::Settings(SettingsSection::Sync), cx);
                });
            });
        let for_now = self.shell.clone();
        let inst_id = self.id.clone();
        let running = state.is_active(&self.id);
        let sync_now = active_profile.is_some().then(|| {
            button("inst-sync-now")
                .label(state.t("sync.instance_sync_now"))
                .disabled(running)
                .on_click(move |_, _, cx| {
                    let id = inst_id.clone();
                    for_now.update(cx, |shell, cx| shell.sync_instance_now(id, cx));
                })
        });
        let footer_actions = h_flex().gap(u(8.0)).child(open_global).children(sync_now);

        let main_card = card(p)
            .child(setting_row(state.t("sync.instance_mode"), Some(status), mode_control, p))
            .children(profile_row)
            .child(setting_row(state.t("sync.instance_actions"), None, footer_actions, p));

        let overrides = active_profile.and_then(|profile| {
            let mut rows: Vec<AnyElement> = Vec::new();
            let mut add = |enabled_in_profile: bool,
                           id: &'static str,
                           key: &'static str,
                           excluded: bool,
                           mutate: fn(&mut InstanceSyncConfig, bool)| {
                if !enabled_in_profile {
                    return;
                }
                let sw = switch(id).accessibility_label(state.t(key)).checked(excluded).on_click(
                    cx.listener(move |this, on: &bool, _, cx| {
                        let on = *on;
                        this.edit_sync(|sync| mutate(sync, on), cx);
                    }),
                );
                rows.push(setting_row(state.t(key), None, sw, p).into_any_element());
            };
            add(
                profile.options.controls,
                "excl-controls",
                "sync.exclude_controls",
                eff.exclude_controls,
                |s, v| s.exclude_controls = v,
            );
            add(
                profile.options.audio,
                "excl-audio",
                "sync.exclude_audio",
                eff.exclude_audio,
                |s, v| s.exclude_audio = v,
            );
            add(
                profile.options.interface_and_chat,
                "excl-interface",
                "sync.exclude_interface",
                eff.exclude_interface_and_chat,
                |s, v| s.exclude_interface_and_chat = v,
            );
            add(
                profile.options.video,
                "excl-video",
                "sync.exclude_video",
                eff.exclude_video,
                |s, v| s.exclude_video = v,
            );
            add(
                profile.servers,
                "excl-servers",
                "sync.exclude_servers",
                eff.exclude_servers,
                |s, v| s.exclude_servers = v,
            );
            add(
                profile.hotbar_and_commands,
                "excl-hotbar",
                "sync.exclude_hotbar",
                eff.exclude_hotbar_and_commands,
                |s, v| s.exclude_hotbar_and_commands = v,
            );
            add(
                profile.resource_packs || profile.shader_packs,
                "excl-packs",
                "sync.exclude_packs",
                eff.exclude_packs,
                |s, v| s.exclude_packs = v,
            );
            add(
                !profile.mod_configs.is_empty(),
                "excl-mod-configs",
                "sync.exclude_mod_configs",
                eff.exclude_mod_configs,
                |s, v| s.exclude_mod_configs = v,
            );
            add(
                !profile.custom_paths.is_empty(),
                "excl-custom-paths",
                "sync.exclude_custom_paths",
                eff.exclude_custom_paths,
                |s, v| s.exclude_custom_paths = v,
            );
            (!rows.is_empty()).then(|| {
                v_flex()
                    .gap(u(12.0))
                    .child(section_title(state.t("sync.instance_overrides_title"), p))
                    .child(card(p).children(rows))
            })
        });

        let device_section = state.device_sync.is_configured().then(|| {
            let toggle = switch("inst-device-sync")
                .accessibility_label(state.t("sync.instance_device_sync"))
                .checked(eff.device_sync)
                .on_click(cx.listener(|this, on: &bool, _, cx| {
                    let on = *on;
                    this.edit_sync(|sync| sync.device_sync = on, cx);
                }));

            let worlds = backend::launcher(cx).instance_world_paths(&self.id);
            let this_world = cx.entity();
            let chosen_paths = eff.device_custom_paths.clone();
            let world_btn = (!worlds.is_empty()).then(|| {
                button("inst-add-world")
                    .label(state.t("sync.add_world"))
                    .dropdown_caret(true)
                    .dropdown_menu(move |mut menu, _, _| {
                        for rel in worlds.clone() {
                            let is_on = chosen_paths.iter().any(|p| p.eq_ignore_ascii_case(&rel));
                            let label = rel.strip_prefix("saves/").unwrap_or(&rel).to_string();
                            let this = this_world.clone();
                            menu = menu.item(MenuItem::new(label).checked(is_on).on_click(
                                move |_, _, cx| {
                                    let rel = rel.clone();
                                    this.update(cx, |this, cx| {
                                        this.edit_sync(
                                            |sync| {
                                                sync.set_device_custom_path(&rel, !is_on);
                                            },
                                            cx,
                                        );
                                    });
                                },
                            ));
                        }
                        menu
                    })
            });

            let this_pick = cx.entity();
            let shell_pick = self.shell.clone();
            let inst_id_pick = self.id.clone();
            let pick_folder_lbl = state.t("sync.pick_custom_folder");
            let pick_file_lbl = state.t("sync.pick_custom_file");
            let add_btn = button("inst-add-custom")
                .icon(small_icon(IconName::Plus))
                .label(state.t("action.add"))
                .dropdown_caret(true)
                .dropdown_menu(move |menu, _, _| {
                    let (t1, s1, id1) =
                        (this_pick.clone(), shell_pick.clone(), inst_id_pick.clone());
                    let (t2, s2, id2) =
                        (this_pick.clone(), shell_pick.clone(), inst_id_pick.clone());
                    menu.item(
                        MenuItem::new(pick_folder_lbl.clone())
                            .icon(small_icon(IconName::Folder))
                            .on_click(move |_, window, cx| {
                                let (t, s, id) = (t1.clone(), s1.clone(), id1.clone());
                                pick_folder(window, cx, move |picked, _, cx| {
                                    let rel = s.read(cx).relative_game_path_from_picker(
                                        &picked,
                                        true,
                                        Some(&id),
                                    );
                                    if let Some(rel) = rel {
                                        t.update(cx, |this, cx| {
                                            this.edit_sync(
                                                |sync| {
                                                    sync.set_device_custom_path(&rel, true);
                                                },
                                                cx,
                                            );
                                        });
                                    } else {
                                        s.update(cx, |shell, cx| {
                                            let title = shell.state.t("sync.pick_inside_instance");
                                            shell.state.notify(NoticeKind::Info, title, None);
                                            cx.notify();
                                        });
                                    }
                                });
                            }),
                    )
                    .item(
                        MenuItem::new(pick_file_lbl.clone())
                            .icon(small_icon(IconName::FileText))
                            .on_click(move |_, window, cx| {
                                let (t, s, id) = (t2.clone(), s2.clone(), id2.clone());
                                pick_files(false, window, cx, move |mut picked, _, cx| {
                                    if let Some(file) = picked.pop() {
                                        let rel = s.read(cx).relative_game_path_from_picker(
                                            &file,
                                            true,
                                            Some(&id),
                                        );
                                        if let Some(rel) = rel {
                                            t.update(cx, |this, cx| {
                                                this.edit_sync(
                                                    |sync| {
                                                        sync.set_device_custom_path(&rel, true);
                                                    },
                                                    cx,
                                                );
                                            });
                                        } else {
                                            s.update(cx, |shell, cx| {
                                                let title =
                                                    shell.state.t("sync.pick_inside_instance");
                                                shell.state.notify(NoticeKind::Info, title, None);
                                                cx.notify();
                                            });
                                        }
                                    }
                                });
                            }),
                    )
                });

            let custom_rows: Vec<AnyElement> = eff
                .device_custom_paths
                .iter()
                .enumerate()
                .map(|(ix, rel)| {
                    let rel_rem = rel.clone();
                    let rem = icon_button(
                        SharedString::from(format!("inst-dev-custom-rem-{ix}")),
                        state.t("action.remove"),
                        IconName::X,
                        p,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let rel = rel_rem.clone();
                        this.edit_sync(
                            |sync| {
                                sync.set_device_custom_path(&rel, false);
                            },
                            cx,
                        );
                    }));
                    setting_row(rel.clone(), None, rem, p).into_any_element()
                })
                .collect();

            v_flex().gap(u(12.0)).child(section_title(state.t("sync.tab_devices"), p)).child(
                card(p)
                    .child(setting_row(
                        state.t("sync.instance_device_sync"),
                        Some(state.t("sync.instance_device_sync_hint")),
                        toggle,
                        p,
                    ))
                    .when(eff.device_sync, |c| {
                        c.child(
                            card_row(p)
                                .justify_between()
                                .gap(u(16.0))
                                .child(
                                    hint(state.t("sync.instance_device_custom_hint"), p)
                                        .flex_1()
                                        .min_w_0(),
                                )
                                .child(
                                    h_flex()
                                        .flex_none()
                                        .gap(u(8.0))
                                        .children(world_btn)
                                        .child(add_btn),
                                ),
                        )
                        .children(custom_rows)
                    }),
            )
        });

        v_flex()
            .gap(u(20.0))
            .child(main_card)
            .children(overrides)
            .children(device_section)
            .into_any_element()
    }

    fn advanced(
        &self,
        state: &LauncherState,
        inst: &InstanceRecord,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if inst.loader == LoaderKind::Vanilla {
            return None;
        }
        let p = state.palette;
        let project = self.settings.dev_project.as_ref();
        let dev_project = {
            let this = cx.entity();
            let pick = button("dev-project").label(state.t("action.select")).on_click(
                move |_, window, cx| {
                    let this = this.clone();
                    pick_folder(window, cx, move |folder, _, cx| {
                        this.update(cx, |this, cx| {
                            this.edit(|settings| settings.dev_project = Some(folder), cx);
                        });
                    });
                },
            );
            let clear = project.is_some().then(|| {
                icon_button("clear-project", state.t("action.remove"), IconName::X, p).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.edit(|settings| settings.dev_project = None, cx);
                    }),
                )
            });
            h_flex().gap(u(6.0)).children(clear).child(pick)
        };
        let project_hint = match project {
            Some(folder) => folder.display().to_string().into(),
            None => state.t("instance.dev_project_hint"),
        };
        Some(
            card(p)
                .child(setting_row(
                    state.t("instance.dev_project"),
                    Some(project_hint),
                    dev_project,
                    p,
                ))
                .into_any_element(),
        )
    }
}

impl Render for SettingsTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.seen != self.shell.read(cx).state.files_revision {
            self.reload(cx);
        }
        self.fill_fields(window, cx);
        if self.section == Section::General {
            self.load_storage(cx);
        }
        if self.section == Section::Version {
            self.load_builds(cx);
        }
        let options = match self.section {
            Section::Java => Some(self.game_options(GameSection::Java, cx)),
            Section::Game => Some(self.game_options(GameSection::Game, cx)),
            Section::Advanced => Some(self.game_options(GameSection::Advanced, cx)),
            Section::General | Section::Version | Section::Sync => None,
        };
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let Some(inst) = state.instance(&self.id) else {
            return div().into_any_element();
        };
        let nav = section_list(p).w(u(204.0)).pl(u(28.0)).pt(u(8.0)).children(SECTIONS.map(
            |(section, key, icon)| {
                section_entry(key, state.t(key), icon, section == self.section, p).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.section = section;
                        cx.notify();
                    }),
                )
            },
        ));
        let body = match self.section {
            Section::General => self.general(state, inst, cx),
            Section::Version => self.version(state, inst, cx),
            Section::Java | Section::Game => v_flex().children(options).into_any_element(),
            Section::Sync => self.sync_section(state, cx),
            Section::Advanced => v_flex()
                .gap(u(20.0))
                .children(options)
                .children(self.advanced(state, inst, cx))
                .into_any_element(),
        };
        let id = SECTIONS.iter().find(|(s, ..)| *s == self.section).map_or("", |(_, key, _)| key);
        div()
            .flex()
            .size_full()
            .child(nav)
            .child(v_flex().flex_1().min_w_0().h_full().overflow_y_scrollbar().id(id).child(
                div().w_full().max_w(u(800.0)).px(u(24.0)).pt(u(8.0)).pb(u(40.0)).child(body),
            ))
            .into_any_element()
    }
}
