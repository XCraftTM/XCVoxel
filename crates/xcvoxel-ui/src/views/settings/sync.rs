//! Sync settings: calm 2-tab layout separating Local Cross-Instance Sync from Cross-Device Sync,
//! with inline zero-dialog setup and custom file & folder selection.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::Input;
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Window, div, px};
use xcvoxel_app::SyncBackendConfig;
use xcvoxel_core::{
    DEFAULT_SYNC_PROFILE_ID, KNOWN_CLIENT_CONFIGS, POPULAR_CUSTOM_PATHS, SyncProfile,
    known_client_config, normalize_config_path, normalize_game_path,
};

use crate::components::{
    Disableable as _, MenuItem, badge, button, card, card_row, checkbox, choice, hint, icon_button,
    menu_width, more_button, nav_tabs, notice_box, section_title, segmented, setting_row,
    small_icon, switch, u,
};
use crate::dialogs::prompt::{self, Prompt};
use crate::dialogs::{self, form_body, pick_files, pick_folder};
use crate::shell::XcVoxelShell;
use crate::state::{LauncherState, NoticeKind, SyncBackendChoice, SyncTab};

const TABS: [(SyncTab, IconName, &str); 2] = [
    (SyncTab::Instances, IconName::Layers, "sync.tab_instances"),
    (SyncTab::Devices, IconName::RefreshCw, "sync.tab_devices"),
];

const BACKENDS: [(SyncBackendChoice, &str); 2] = [
    (SyncBackendChoice::Folder, "sync.backend_folder"),
    (SyncBackendChoice::WebDav, "sync.backend_webdav"),
];

pub fn render(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> AnyElement {
    let state = &shell.state;
    let p = state.palette;
    let selected = TABS.iter().position(|(t, ..)| *t == state.sync_tab);
    let tabs = nav_tabs(
        "sync-tabs",
        TABS.map(|(_, icon, key)| (icon, state.t(key))),
        selected,
        p,
        cx.listener(|this, ix: &usize, _, cx| {
            this.state.sync_tab = TABS[*ix].0;
            cx.notify();
        }),
    );

    let body = match state.sync_tab {
        SyncTab::Instances => render_local_sync(shell, cx),
        SyncTab::Devices => render_device_sync(shell, cx),
    };

    v_flex().gap(u(20.0)).child(tabs).child(body).into_any_element()
}

// =============================================================================
// Tab 1: Between instances (Local)
// =============================================================================

fn render_local_sync(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> AnyElement {
    let state = &shell.state;
    let p = state.palette;
    let cfg = &state.local_sync;
    let active_id = state.active_sync_profile.clone();
    let Some(profile) = cfg.profile(&active_id).cloned() else {
        return div().into_any_element();
    };
    let stats = &state.sync_stats;
    let is_default_profile = profile.id == DEFAULT_SYNC_PROFILE_ID;
    let entity = cx.entity();

    let has_instances = !state.instances.is_empty();
    let has_data = stats.has_any_data();
    let enable_profile_id = cfg.default_profile.clone();
    let master_switch = switch("sync-enable")
        .accessibility_label(state.t("sync.enable"))
        .checked(cfg.enabled)
        .on_click(cx.listener(move |this, on: &bool, window, cx| {
            let on = *on;
            this.edit_local_sync(|cfg| cfg.enabled = on, cx);
            if on && !has_data && has_instances {
                let shell = cx.entity();
                let profile_id = enable_profile_id.clone();
                window.defer(cx, move |window, cx| {
                    open_seed_dialog(&shell, profile_id, true, window, cx);
                });
            }
        }));

    let profile_ids: Vec<String> = cfg.profiles.iter().map(|p| p.id.clone()).collect();
    let profile_labels: Vec<SharedString> =
        cfg.profiles.iter().map(|p| state.sync_profile_label(p)).collect();
    let selected_ix = profile_ids.iter().position(|id| *id == active_id);
    let for_pick = entity.clone();
    let picker = choice(
        "sync-profile",
        profile_labels,
        selected_ix,
        state.t("sync.default_profile"),
        move |ix, _, cx| {
            if let Some(id) = profile_ids.get(ix).cloned() {
                for_pick.update(cx, |shell, cx| shell.select_sync_profile(id, cx));
            }
        },
    );

    let for_new = entity.clone();
    let new_profile =
        icon_button("sync-new-profile", state.t("sync.new_profile"), IconName::Plus, p)
            .on_click(move |_, window, cx| open_new_profile_dialog(&for_new, window, cx));

    let delete_profile = (!is_default_profile).then(|| {
        let for_del = entity.clone();
        let del_id = profile.id.clone();
        let del_name = state.sync_profile_label(&profile);
        icon_button("sync-delete-profile", state.t("action.delete"), IconName::Trash, p).on_click(
            move |_, window, cx| {
                let shell = for_del.clone();
                let id = del_id.clone();
                let (title, body, ok, cancel) = {
                    let s = &shell.read(cx).state;
                    (
                        s.tf("sync.delete_profile_title", &[("name", &del_name)]),
                        s.t("sync.delete_profile_body"),
                        s.t("action.delete"),
                        s.t("action.cancel"),
                    )
                };
                dialogs::confirm(
                    title,
                    body,
                    ok,
                    cancel,
                    move |_, cx| {
                        shell.update(cx, |shell, cx| shell.delete_sync_profile(id.clone(), cx));
                    },
                    window,
                    cx,
                );
            },
        )
    });

    let profile_controls =
        h_flex().gap(u(6.0)).child(picker).child(new_profile).children(delete_profile);
    let summary_text = profile_summary(state);

    let for_seed = entity.clone();
    let seed_id = profile.id.clone();
    let seed_btn = button("sync-seed")
        .label(state.t("sync.seed_from"))
        .disabled(!has_instances)
        .on_click(move |_, window, cx| {
            open_seed_dialog(&for_seed, seed_id.clone(), false, window, cx);
        });
    let apply_id = profile.id.clone();
    let apply_btn = button("sync-apply")
        .primary()
        .label(state.t("sync.apply_now"))
        .disabled(!has_data || stats.instance_count == 0)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.apply_sync_profile(apply_id.clone(), cx);
        }));
    let actions_controls = h_flex().gap(u(8.0)).child(seed_btn).child(apply_btn);

    let overview = card(p)
        .child(setting_row(
            state.t("sync.enable"),
            Some(state.t("sync.enable_hint")),
            master_switch,
            p,
        ))
        .child(setting_row(state.t("sync.profile"), Some(summary_text), profile_controls, p))
        .child(setting_row(
            state.t("sync.actions"),
            Some(state.t("sync.actions_hint")),
            actions_controls,
            p,
        ));

    let options_section = v_flex()
        .gap(u(12.0))
        .child(section_title(state.t("sync.categories_title"), p))
        .child(categories_card(state, &profile, cx));

    let mod_configs_section = v_flex()
        .gap(u(12.0))
        .child(section_title(state.t("sync.mod_configs_title"), p))
        .child(mod_configs_card(state, &profile, cx));

    let pid_add = profile.id.clone();
    let pid_rem = profile.id.clone();
    let custom_section = v_flex()
        .gap(u(12.0))
        .child(section_title(state.t("sync.custom_paths_title"), p))
        .child(custom_paths_card(
            "local-custom",
            state,
            &profile.custom_paths,
            false,
            state.t("sync.custom_paths_hint"),
            cx.entity(),
            move |shell, path, cx| {
                let pid = pid_add.clone();
                shell.edit_local_sync(
                    move |cfg| {
                        if let Some(prof) = cfg.profile_mut(&pid) {
                            prof.set_custom_path(&path, true);
                        }
                    },
                    cx,
                );
            },
            move |shell, path, cx| {
                let pid = pid_rem.clone();
                shell.edit_local_sync(
                    move |cfg| {
                        if let Some(prof) = cfg.profile_mut(&pid) {
                            prof.set_custom_path(&path, false);
                        }
                    },
                    cx,
                );
            },
        ));

    v_flex()
        .gap(u(20.0))
        .child(overview)
        .child(options_section)
        .child(mod_configs_section)
        .child(custom_section)
        .into_any_element()
}

// =============================================================================
// Tab 2: Between devices (Cross-Device)
// =============================================================================

fn render_device_sync(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> AnyElement {
    let state = &shell.state;
    if !state.device_sync.is_configured() {
        return render_device_setup(shell, cx);
    }
    let p = state.palette;
    let cfg = &state.device_sync;
    let running = state.device_sync_running;
    let entity = cx.entity();

    let target_label: SharedString = match &cfg.backend {
        Some(SyncBackendConfig::Folder { path }) => {
            format!("{} · {}", state.t("sync.backend_folder"), path.display()).into()
        }
        Some(SyncBackendConfig::WebDav { url, .. }) => {
            let short = url.trim_start_matches("https://").trim_start_matches("http://");
            format!("{} · {short}", state.t("sync.backend_webdav")).into()
        }
        None => SharedString::default(),
    };

    let mut meta_parts: Vec<String> = Vec::new();
    if let Some(at) = cfg.last_synced_at {
        meta_parts
            .push(state.tf("sync.last_synced", &[("time", &state.relative_time(at))]).to_string());
    } else {
        meta_parts.push(state.t("sync.never_synced").to_string());
    }
    let other_count = cfg.known_devices.len();
    if other_count > 0 {
        let names: Vec<&str> = cfg.known_devices.iter().map(|d| d.name.as_str()).collect();
        meta_parts.push(names.join(", "));
    }
    let status_sub: SharedString = meta_parts.join(" · ").into();

    let sync_now = button("device-sync-now")
        .primary()
        .label(state.t("sync.device_sync_now"))
        .loading(running)
        .disabled(running)
        .on_click(cx.listener(|this, _, _, cx| this.run_device_sync(true, cx)));

    let for_menu = entity.clone();
    let rename_label = state.t("sync.rename_device");
    let disconnect_label = state.t("sync.disconnect");
    let current_name = cfg.device_name.clone();
    let more = more_button("device-sync-more", state).dropdown_menu(move |menu, _, _| {
        let for_rename = for_menu.clone();
        let for_disc = for_menu.clone();
        let name_val = current_name.clone();
        menu.item(MenuItem::new(rename_label.clone()).icon(small_icon(IconName::Pencil)).on_click(
            move |_, window, cx| {
                open_rename_device_dialog(&for_rename, name_val.clone(), window, cx)
            },
        ))
        .separator()
        .item(
            MenuItem::new(disconnect_label.clone()).icon(small_icon(IconName::Unlink)).on_click(
                move |_, _, cx| {
                    for_disc.update(cx, |shell, cx| shell.disconnect_device_sync(cx));
                },
            ),
        )
    });

    let title_row = h_flex()
        .min_w_0()
        .w_full()
        .gap(u(8.0))
        .items_center()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .truncate()
                .text_size(u(14.0))
                .child(target_label),
        )
        .when(cfg.encrypted, |row| {
            row.child(badge(state.t("sync.encrypted_badge"), p.accent_aqua).flex_none())
        });

    let status_row = card_row(p)
        .justify_between()
        .gap(u(16.0))
        .child(v_flex().flex_1().min_w_0().gap(u(2.0)).child(title_row).child(hint(status_sub, p)))
        .child(h_flex().flex_none().gap(u(8.0)).child(sync_now).child(more));

    let conflict_banner = (!state.sync_conflicts.is_empty()).then(|| {
        let for_resolve = entity.clone();
        let solve = button("open-conflicts")
            .label(state.t("sync.conflict_resolve"))
            .on_click(move |_, window, cx| dialogs::sync_conflict::open(&for_resolve, window, cx));
        let body = v_flex()
            .gap(u(2.0))
            .child(state.tn("sync.conflict_pill", state.sync_conflicts.len()))
            // A deleted instance is explained by its own question.
            .when(state.sync_conflicts.iter().any(|conflict| !conflict.is_deletion), |body| {
                body.child(hint(state.t("sync.conflict_intro"), p))
            });
        div().px(u(14.0)).pb(u(12.0)).child(notice_box(
            IconName::TriangleAlert,
            p.status_warn,
            body,
            Some(solve.into_any_element()),
            p,
        ))
    });

    let error_banner = state.device_sync_error.as_ref().map(|err| {
        div().px(u(14.0)).pb(u(12.0)).child(notice_box(
            IconName::CircleAlert,
            p.status_danger,
            err.clone(),
            None,
            p,
        ))
    });

    let backups_row = (!state.sync_backups.is_empty()).then(|| {
        let backups = state.sync_backups.clone();
        let labels: Vec<SharedString> = backups
            .iter()
            .map(|b| {
                format!(
                    "{} · {}",
                    state.relative_time(b.created_at),
                    state.tn("sync.backup_files", b.file_count)
                )
                .into()
            })
            .collect();
        let for_restore = entity.clone();
        let restore_btn = choice(
            "sync-restore-backup",
            labels,
            None,
            state.t("sync.backup_restore"),
            move |ix, window, cx| {
                if let Some(backup) = backups.get(ix) {
                    let shell = for_restore.clone();
                    let id = backup.id.clone();
                    let (title, body, ok, cancel) = {
                        let s = &shell.read(cx).state;
                        (
                            s.t("sync.backup_restore_title"),
                            s.t("sync.backup_restore_body"),
                            s.t("sync.backup_restore"),
                            s.t("action.cancel"),
                        )
                    };
                    dialogs::confirm_harmless(
                        title,
                        body,
                        ok,
                        cancel,
                        move |_, cx| {
                            shell.update(cx, |shell, cx| shell.restore_sync_backup(id.clone(), cx));
                        },
                        window,
                        cx,
                    );
                }
            },
        );
        setting_row(
            state.t("sync.backups"),
            Some(state.tn("sync.backups_count", state.sync_backups.len())),
            restore_btn,
            p,
        )
    });

    let status_card = card(p)
        .child(status_row)
        .children(conflict_banner)
        .children(error_banner)
        .children(backups_row);

    let dev_toggle = |id: &'static str,
                      title_key: &'static str,
                      hint_key: &'static str,
                      checked: bool,
                      mutate: fn(&mut xcvoxel_app::DeviceSyncConfig, bool),
                      cx: &mut Context<XcVoxelShell>| {
        let control = switch(id).accessibility_label(state.t(title_key)).checked(checked).on_click(
            cx.listener(move |this, on: &bool, _, cx| {
                let on = *on;
                this.edit_device_sync(move |cfg| mutate(cfg, on), cx);
            }),
        );
        setting_row(state.t(title_key), Some(state.t(hint_key)), control, p)
    };

    let categories =
        v_flex().gap(u(12.0)).child(section_title(state.t("sync.device_what"), p)).child(
            card(p)
                .child(dev_toggle(
                    "dev-auto",
                    "sync.device_auto",
                    "sync.device_auto_hint",
                    cfg.auto_sync,
                    |c, on| c.auto_sync = on,
                    cx,
                ))
                .child(dev_toggle(
                    "dev-launcher",
                    "sync.device_cat_launcher",
                    "sync.device_cat_launcher_hint",
                    cfg.categories.launcher,
                    |c, on| c.categories.launcher = on,
                    cx,
                ))
                .child(dev_toggle(
                    "dev-stores",
                    "sync.device_cat_stores",
                    "sync.device_cat_stores_hint",
                    cfg.categories.stores_and_plugins,
                    |c, on| c.categories.stores_and_plugins = on,
                    cx,
                ))
                .child(dev_toggle(
                    "dev-profiles",
                    "sync.device_cat_profiles",
                    "sync.device_cat_profiles_hint",
                    cfg.categories.profiles,
                    |c, on| c.categories.profiles = on,
                    cx,
                ))
                .child(dev_toggle(
                    "dev-instances",
                    "sync.device_cat_instances",
                    "sync.device_cat_instances_hint",
                    cfg.categories.instances,
                    |c, on| c.categories.instances = on,
                    cx,
                ))
                .child(dev_toggle(
                    "dev-playtime",
                    "sync.device_cat_playtime",
                    "sync.device_cat_playtime_hint",
                    cfg.categories.playtime,
                    |c, on| c.categories.playtime = on,
                    cx,
                )),
        );

    let custom_section = v_flex()
        .gap(u(12.0))
        .child(section_title(state.t("sync.custom_paths_title"), p))
        .child(custom_paths_card(
            "device-custom",
            state,
            &cfg.custom_paths,
            true,
            state.t("sync.device_custom_hint"),
            entity,
            |shell, path, cx| {
                shell.edit_device_sync(
                    move |cfg| {
                        cfg.set_custom_path(&path, true);
                    },
                    cx,
                );
            },
            |shell, path, cx| {
                shell.edit_device_sync(
                    move |cfg| {
                        cfg.set_custom_path(&path, false);
                    },
                    cx,
                );
            },
        ));

    v_flex()
        .gap(u(20.0))
        .child(status_card)
        .child(categories)
        .child(custom_section)
        .into_any_element()
}

/// Calm, zero-dialog inline setup for Cross-Device Sync (1-click Folder or inline WebDAV).
fn render_device_setup(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> AnyElement {
    let state = &shell.state;
    let p = state.palette;
    let running = state.device_sync_running;
    let selected = BACKENDS.iter().position(|(b, _)| *b == state.sync_backend_choice);
    let backend_pick = segmented(
        "sync-backend-choice",
        BACKENDS.map(|(_, key)| state.t(key)),
        selected,
        p,
        cx.listener(|this, ix: &usize, _, cx| {
            this.state.sync_backend_choice = BACKENDS[*ix].0;
            this.state.device_sync_error = None;
            cx.notify();
        }),
    );

    let backend_body: AnyElement = match state.sync_backend_choice {
        SyncBackendChoice::Folder => {
            let entity = cx.entity();
            let pick_other = button("sync-pick-folder")
                .label(state.t("sync.pick_folder"))
                .disabled(running)
                .on_click(move |_, window, cx| {
                    let shell = entity.clone();
                    pick_folder(window, cx, move |folder, _, cx| {
                        shell.update(cx, |shell, cx| shell.connect_folder_sync(folder, cx));
                    });
                });
            let detected_buttons: Vec<AnyElement> = state
                .detected_cloud_folders
                .iter()
                .enumerate()
                .map(|(ix, cloud)| {
                    let target = cloud.target.clone();
                    let label = state.tf("sync.use_cloud", &[("name", &cloud.label)]);
                    button(SharedString::from(format!("sync-cloud-{ix}")))
                        .primary()
                        .label(label)
                        .loading(running)
                        .disabled(running)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.connect_folder_sync(target.clone(), cx);
                        }))
                        .into_any_element()
                })
                .collect();
            let controls =
                h_flex().flex_wrap().gap(u(8.0)).children(detected_buttons).child(pick_other);
            card_row(p)
                .flex_col()
                .items_start()
                .gap(u(12.0))
                .child(hint(state.t("sync.folder_hint"), p))
                .child(controls)
                .into_any_element()
        }
        SyncBackendChoice::WebDav => v_flex()
            .child(setting_row(
                state.t("sync.webdav_url"),
                None,
                div().w(u(320.0)).child(
                    Input::new(&shell.sync_webdav_url).aria_label(state.t("sync.webdav_url")),
                ),
                p,
            ))
            .child(setting_row(
                state.t("sync.webdav_user"),
                None,
                div().w(u(320.0)).child(
                    Input::new(&shell.sync_webdav_user).aria_label(state.t("sync.webdav_user")),
                ),
                p,
            ))
            .child(setting_row(
                state.t("sync.webdav_pass"),
                Some(state.t("sync.webdav_pass_hint")),
                div().w(u(320.0)).child(
                    Input::new(&shell.sync_webdav_pass)
                        .mask_toggle()
                        .aria_label(state.t("sync.webdav_pass")),
                ),
                p,
            ))
            .into_any_element(),
    };

    let encrypt_switch = switch("sync-encrypt-toggle")
        .accessibility_label(state.t("sync.encrypt"))
        .checked(state.sync_encrypt_setup)
        .on_click(cx.listener(|this, on: &bool, _, cx| {
            this.state.sync_encrypt_setup = *on;
            cx.notify();
        }));

    let passphrase_row = state.sync_encrypt_setup.then(|| {
        let generate =
            button("sync-gen-pass").ghost().label(state.t("sync.passphrase_generate")).on_click(
                cx.listener(|this, _, window, cx| this.fill_generated_passphrase(window, cx)),
            );
        setting_row(
            state.t("sync.passphrase"),
            Some(state.t("sync.passphrase_hint")),
            h_flex().gap(u(8.0)).child(generate).child(
                div().w(u(240.0)).child(
                    Input::new(&shell.sync_passphrase)
                        .mask_toggle()
                        .aria_label(state.t("sync.passphrase")),
                ),
            ),
            p,
        )
    });

    let webdav_connect = (state.sync_backend_choice == SyncBackendChoice::WebDav).then(|| {
        let connect = button("sync-connect-webdav")
            .primary()
            .label(state.t("sync.connect"))
            .loading(running)
            .disabled(running)
            .on_click(cx.listener(|this, _, window, cx| this.connect_webdav_sync(window, cx)));
        card_row(p).justify_end().child(connect)
    });

    let error_banner = state.device_sync_error.as_ref().map(|err| {
        div().px(u(14.0)).pb(u(12.0)).child(notice_box(
            IconName::CircleAlert,
            p.status_danger,
            err.clone(),
            None,
            p,
        ))
    });

    card(p)
        .child(setting_row(
            state.t("sync.device_setup_title"),
            Some(state.t("sync.device_setup_hint")),
            backend_pick,
            p,
        ))
        .child(backend_body)
        .child(setting_row(
            state.t("sync.encrypt"),
            Some(state.t("sync.encrypt_hint")),
            encrypt_switch,
            p,
        ))
        .children(passphrase_row)
        .children(webdav_connect)
        .children(error_banner)
        .into_any_element()
}

// =============================================================================
// Shared Custom Files & Folders Card (used on both tabs!)
// =============================================================================

#[allow(clippy::too_many_arguments)]
fn custom_paths_card(
    id_prefix: &'static str,
    state: &LauncherState,
    paths: &[String],
    allow_saves: bool,
    explanation: SharedString,
    entity: Entity<XcVoxelShell>,
    on_add: impl Fn(&mut XcVoxelShell, String, &mut Context<XcVoxelShell>) + Clone + 'static,
    on_remove: impl Fn(&mut XcVoxelShell, String, &mut Context<XcVoxelShell>) + Clone + 'static,
) -> AnyElement {
    let p = state.palette;
    let current_paths = paths.to_vec();

    // Quick preset picker (Litematica Schematics, Xaero's Waypoints, Screenshots, etc.)
    let for_preset = entity.clone();
    let add_preset = on_add.clone();
    let rem_preset = on_remove.clone();
    let presets_btn = button(SharedString::from(format!("{id_prefix}-presets")))
        .label(state.t("sync.custom_presets"))
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            for (rel, label) in POPULAR_CUSTOM_PATHS {
                let is_on = current_paths.iter().any(|p| p.eq_ignore_ascii_case(rel));
                let shell = for_preset.clone();
                let add = add_preset.clone();
                let rem = rem_preset.clone();
                let rel_str = (*rel).to_string();
                menu = menu.item(MenuItem::new(*label).checked(is_on).on_click(move |_, _, cx| {
                    let path = rel_str.clone();
                    shell.update(cx, |shell, cx| {
                        if is_on {
                            rem(shell, path, cx);
                        } else {
                            add(shell, path, cx);
                        }
                    });
                }));
            }
            menu
        });

    // Add via native OS folder picker, file picker, or manual path prompt.
    let for_add = entity.clone();
    let add_cb = on_add.clone();
    let pick_folder_label = state.t("sync.pick_custom_folder");
    let pick_file_label = state.t("sync.pick_custom_file");
    let type_path_label = state.t("sync.type_custom_path");
    let add_btn = button(SharedString::from(format!("{id_prefix}-add")))
        .icon(small_icon(IconName::Plus))
        .label(state.t("action.add"))
        .dropdown_caret(true)
        .dropdown_menu(move |menu, _, _| {
            let s_folder = for_add.clone();
            let cb_folder = add_cb.clone();
            let s_file = for_add.clone();
            let cb_file = add_cb.clone();
            let s_type = for_add.clone();
            let cb_type = add_cb.clone();
            menu.item(
                MenuItem::new(pick_folder_label.clone())
                    .icon(small_icon(IconName::Folder))
                    .on_click(move |_, window, cx| {
                        let shell = s_folder.clone();
                        let cb = cb_folder.clone();
                        pick_folder(window, cx, move |picked, _, cx| {
                            shell.update(cx, |shell, cx| {
                                if let Some(rel) =
                                    shell.relative_game_path_from_picker(&picked, allow_saves, None)
                                {
                                    cb(shell, rel, cx);
                                } else {
                                    let title = shell.state.t("sync.pick_inside_instance");
                                    shell.state.notify(NoticeKind::Info, title, None);
                                }
                            });
                        });
                    }),
            )
            .item(
                MenuItem::new(pick_file_label.clone())
                    .icon(small_icon(IconName::FileText))
                    .on_click(move |_, window, cx| {
                        let shell = s_file.clone();
                        let cb = cb_file.clone();
                        pick_files(false, window, cx, move |mut picked, _, cx| {
                            if let Some(file) = picked.pop() {
                                shell.update(cx, |shell, cx| {
                                    if let Some(rel) = shell.relative_game_path_from_picker(
                                        &file,
                                        allow_saves,
                                        None,
                                    ) {
                                        cb(shell, rel, cx);
                                    } else {
                                        let title = shell.state.t("sync.pick_inside_instance");
                                        shell.state.notify(NoticeKind::Info, title, None);
                                    }
                                });
                            }
                        });
                    }),
            )
            .separator()
            .item(
                MenuItem::new(type_path_label.clone()).icon(small_icon(IconName::Pencil)).on_click(
                    move |_, window, cx| {
                        open_add_custom_path_dialog(
                            &s_type,
                            allow_saves,
                            cb_type.clone(),
                            window,
                            cx,
                        );
                    },
                ),
            )
        });

    let header = card_row(p)
        .justify_between()
        .gap(u(16.0))
        .child(hint(explanation, p).flex_1().min_w_0())
        .child(h_flex().flex_none().gap(u(8.0)).child(presets_btn).child(add_btn));

    let rows: Vec<AnyElement> = paths
        .iter()
        .enumerate()
        .map(|(ix, rel)| {
            let shell = entity.clone();
            let rem = on_remove.clone();
            let rel_clone = rel.clone();
            let pretty = POPULAR_CUSTOM_PATHS
                .iter()
                .find(|(p, _)| p.eq_ignore_ascii_case(rel))
                .map(|(_, name)| (*name).to_string());
            let (title, sub) = match pretty {
                Some(name) => (SharedString::from(name), Some(SharedString::from(rel.clone()))),
                None => (SharedString::from(rel.clone()), None),
            };
            let remove = icon_button(
                SharedString::from(format!("{id_prefix}-rem-{ix}")),
                state.t("action.remove"),
                IconName::X,
                p,
            )
            .on_click(move |_, _, cx| {
                let path = rel_clone.clone();
                shell.update(cx, |shell, cx| rem(shell, path, cx));
            });
            setting_row(title, sub, remove, p).into_any_element()
        })
        .collect();

    let empty =
        rows.is_empty().then(|| card_row(p).child(hint(state.t("sync.custom_paths_empty"), p)));

    card(p).child(header).children(rows).children(empty).into_any_element()
}

// =============================================================================
// Local Sync Helpers & Minimal Dialogs
// =============================================================================

fn profile_summary(state: &LauncherState) -> SharedString {
    let stats = &state.sync_stats;
    let mut parts: Vec<String> = Vec::new();
    parts.push(state.tn("sync.used_by", stats.instance_count).to_string());
    if stats.server_count > 0 {
        parts.push(state.tn("sync.servers_count", stats.server_count).to_string());
    }
    if stats.saved_configs > 0 {
        parts.push(state.tn("sync.configs_count", stats.saved_configs).to_string());
    }
    if !stats.has_any_data() {
        parts.push(state.t("sync.not_seeded").to_string());
    }
    parts.join(" · ").into()
}

fn categories_card(
    state: &LauncherState,
    profile: &SyncProfile,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = state.palette;
    let stats = &state.sync_stats;
    let pid = profile.id.clone();

    let toggle_row = |id: &'static str,
                      title_key: &'static str,
                      hint_key: &'static str,
                      checked: bool,
                      mutate: fn(&mut SyncProfile, bool),
                      cx: &mut Context<XcVoxelShell>| {
        let pid = pid.clone();
        let control = switch(id).accessibility_label(state.t(title_key)).checked(checked).on_click(
            cx.listener(move |this, on: &bool, _, cx| {
                let on = *on;
                let pid = pid.clone();
                this.edit_local_sync(
                    move |cfg| {
                        if let Some(prof) = cfg.profile_mut(&pid) {
                            mutate(prof, on);
                        }
                    },
                    cx,
                );
            }),
        );
        setting_row(state.t(title_key), Some(state.t(hint_key)), control, p)
    };

    let pack_row = |id: &'static str,
                    open_id: &'static str,
                    title_key: &'static str,
                    hint_key: &'static str,
                    checked: bool,
                    count: usize,
                    shaders: bool,
                    cx: &mut Context<XcVoxelShell>| {
        let pid_toggle = pid.clone();
        let pid_open = pid.clone();
        let sw = switch(id).accessibility_label(state.t(title_key)).checked(checked).on_click(
            cx.listener(move |this, on: &bool, _, cx| {
                let on = *on;
                let pid = pid_toggle.clone();
                this.edit_local_sync(
                    move |cfg| {
                        if let Some(prof) = cfg.profile_mut(&pid) {
                            if shaders {
                                prof.shader_packs = on;
                            } else {
                                prof.resource_packs = on;
                            }
                        }
                    },
                    cx,
                );
            }),
        );
        let open = checked.then(|| {
            button(open_id).label(state.t("sync.open_pool")).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.open_shared_packs(pid_open.clone(), shaders, cx);
                },
            ))
        });
        let description: SharedString = if count > 0 {
            format!("{} · {}", state.t(hint_key), state.tn("sync.packs_count", count)).into()
        } else {
            state.t(hint_key)
        };
        let control = h_flex().gap(u(10.0)).children(open).child(sw);
        setting_row(state.t(title_key), Some(description), control, p)
    };

    card(p)
        .child(toggle_row(
            "sync-controls",
            "sync.controls",
            "sync.controls_hint",
            profile.options.controls,
            |prof, on| prof.options.controls = on,
            cx,
        ))
        .child(toggle_row(
            "sync-audio",
            "sync.audio",
            "sync.audio_hint",
            profile.options.audio,
            |prof, on| prof.options.audio = on,
            cx,
        ))
        .child(toggle_row(
            "sync-interface",
            "sync.interface",
            "sync.interface_hint",
            profile.options.interface_and_chat,
            |prof, on| prof.options.interface_and_chat = on,
            cx,
        ))
        .child(toggle_row(
            "sync-video",
            "sync.video",
            "sync.video_hint",
            profile.options.video,
            |prof, on| prof.options.video = on,
            cx,
        ))
        .child(toggle_row(
            "sync-servers",
            "sync.servers",
            "sync.servers_hint",
            profile.servers,
            |prof, on| prof.servers = on,
            cx,
        ))
        .child(toggle_row(
            "sync-hotbar",
            "sync.hotbar",
            "sync.hotbar_hint",
            profile.hotbar_and_commands,
            |prof, on| prof.hotbar_and_commands = on,
            cx,
        ))
        .child(pack_row(
            "sync-resource-packs",
            "open-shared-resource-packs",
            "sync.resource_packs",
            "sync.resource_packs_hint",
            profile.resource_packs,
            stats.resource_packs,
            false,
            cx,
        ))
        .child(pack_row(
            "sync-shader-packs",
            "open-shared-shader-packs",
            "sync.shader_packs",
            "sync.shader_packs_hint",
            profile.shader_packs,
            stats.shader_packs,
            true,
            cx,
        ))
}

fn mod_configs_card(
    state: &LauncherState,
    profile: &SyncProfile,
    cx: &mut Context<XcVoxelShell>,
) -> impl IntoElement + use<> {
    let p = state.palette;
    let entity = cx.entity();
    let pid = profile.id.clone();

    let for_known = entity.clone();
    let pid_known = pid.clone();
    let enabled_paths = profile.mod_configs.clone();
    let choose_mod = button("sync-choose-mod")
        .label(state.t("sync.choose_mod"))
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, window, _| {
            menu = menu
                .min_w(menu_width(200.0, window))
                .scrollable(true)
                .max_h(menu_width(360.0, window));
            for known in KNOWN_CLIENT_CONFIGS {
                let is_on = known
                    .paths
                    .iter()
                    .all(|path| enabled_paths.iter().any(|e| e.eq_ignore_ascii_case(path)));
                let shell = for_known.clone();
                let pid = pid_known.clone();
                let paths: Vec<String> = known.paths.iter().map(|s| (*s).to_string()).collect();
                menu = menu.item(MenuItem::new(known.name).checked(is_on).on_click(
                    move |_, _, cx| {
                        let pid = pid.clone();
                        let paths = paths.clone();
                        shell.update(cx, |shell, cx| {
                            shell.edit_local_sync(
                                move |cfg| {
                                    if let Some(prof) = cfg.profile_mut(&pid) {
                                        for path in &paths {
                                            prof.set_mod_config(path, !is_on);
                                        }
                                    }
                                },
                                cx,
                            );
                        });
                    },
                ));
            }
            menu
        });

    let for_custom = entity.clone();
    let pid_custom = pid.clone();
    let add_custom = button("sync-add-config")
        .icon(small_icon(IconName::Plus))
        .label(state.t("sync.add_config"))
        .on_click(move |_, window, cx| {
            open_add_config_dialog(&for_custom, pid_custom.clone(), window, cx)
        });

    let header = card_row(p)
        .justify_between()
        .gap(u(16.0))
        .child(hint(state.t("sync.mod_configs_hint"), p).flex_1().min_w_0())
        .child(h_flex().flex_none().gap(u(8.0)).child(choose_mod).child(add_custom));

    let mut rows: Vec<AnyElement> = Vec::new();
    for detected in &state.detected_client_configs {
        let is_enabled = detected.paths.iter().all(|path| profile.has_mod_config(path));
        if detected.found_in_instances == 0 && !is_enabled {
            continue;
        }
        let pid = pid.clone();
        let paths = detected.paths.clone();
        let sw = switch(SharedString::from(format!("mod-cfg-{}", detected.id)))
            .accessibility_label(detected.name.clone())
            .checked(is_enabled)
            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                let on = *on;
                let pid = pid.clone();
                let paths = paths.clone();
                this.edit_local_sync(
                    move |cfg| {
                        if let Some(prof) = cfg.profile_mut(&pid) {
                            for path in &paths {
                                prof.set_mod_config(path, on);
                            }
                        }
                    },
                    cx,
                );
            }));
        let path_hint = detected.paths.join(", ");
        let found_badge = (detected.found_in_instances > 0)
            .then(|| badge(state.tn("sync.found_in", detected.found_in_instances), p.accent_aqua));
        let label = h_flex()
            .gap(u(8.0))
            .items_center()
            .child(div().text_size(u(14.0)).child(detected.name.clone()))
            .children(found_badge);
        rows.push(
            card_row(p)
                .justify_between()
                .gap(u(16.0))
                .child(
                    v_flex().flex_1().min_w_0().gap(u(2.0)).child(label).child(hint(path_hint, p)),
                )
                .child(sw)
                .into_any_element(),
        );
    }

    for (ix, rel) in profile.mod_configs.iter().enumerate() {
        if known_client_config(rel).is_some() {
            continue;
        }
        let pid = pid.clone();
        let rel_remove = rel.clone();
        let remove = icon_button(
            SharedString::from(format!("remove-custom-cfg-{ix}")),
            state.t("action.remove"),
            IconName::X,
            p,
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            let pid = pid.clone();
            let path = rel_remove.clone();
            this.edit_local_sync(
                move |cfg| {
                    if let Some(prof) = cfg.profile_mut(&pid) {
                        prof.set_mod_config(&path, false);
                    }
                },
                cx,
            );
        }));
        rows.push(
            setting_row(rel.clone(), Some(state.t("sync.custom_config_hint")), remove, p)
                .into_any_element(),
        );
    }

    let empty =
        rows.is_empty().then(|| card_row(p).child(hint(state.t("sync.mod_configs_empty"), p)));

    card(p).child(header).children(rows).children(empty).into_any_element()
}

fn open_new_profile_dialog(shell: &Entity<XcVoxelShell>, window: &mut Window, cx: &mut App) {
    let prompt_cfg = {
        let s = &shell.read(cx).state;
        Prompt {
            title: s.t("sync.new_profile_title"),
            explanation: Some(s.t("sync.new_profile_hint")),
            placeholder: s.t("sync.new_profile_placeholder"),
            confirm: s.t("action.create"),
            ..Prompt::default()
        }
    };
    let target = shell.clone();
    prompt::open(
        shell,
        prompt_cfg,
        move |name, _, cx| {
            target.update(cx, |shell, cx| shell.create_sync_profile(name, cx));
            Ok(())
        },
        window,
        cx,
    );
}

fn open_rename_device_dialog(
    shell: &Entity<XcVoxelShell>,
    current: String,
    window: &mut Window,
    cx: &mut App,
) {
    let prompt_cfg = {
        let s = &shell.read(cx).state;
        Prompt {
            title: s.t("sync.rename_device"),
            placeholder: s.t("sync.rename_device"),
            value: current.into(),
            confirm: s.t("action.save"),
            ..Prompt::default()
        }
    };
    let target = shell.clone();
    prompt::open(
        shell,
        prompt_cfg,
        move |name, _, cx| {
            let name = name.to_string();
            target.update(cx, |shell, cx| {
                shell.edit_device_sync(move |cfg| cfg.device_name = name, cx);
            });
            Ok(())
        },
        window,
        cx,
    );
}

fn open_add_config_dialog(
    shell: &Entity<XcVoxelShell>,
    profile_id: String,
    window: &mut Window,
    cx: &mut App,
) {
    let (prompt_cfg, invalid_msg) = {
        let s = &shell.read(cx).state;
        (
            Prompt {
                title: s.t("sync.add_config_title"),
                explanation: Some(s.t("sync.add_config_hint")),
                placeholder: "sodium-options.json".into(),
                confirm: s.t("action.add"),
                ..Prompt::default()
            },
            s.t("sync.add_config_invalid"),
        )
    };
    let target = shell.clone();
    prompt::open(
        shell,
        prompt_cfg,
        move |raw, _, cx| {
            let Some(norm) = normalize_config_path(raw) else {
                return Err(invalid_msg.clone());
            };
            let pid = profile_id.clone();
            target.update(cx, |shell, cx| {
                shell.edit_local_sync(
                    move |cfg| {
                        if let Some(prof) = cfg.profile_mut(&pid) {
                            prof.set_mod_config(&norm, true);
                        }
                    },
                    cx,
                );
            });
            Ok(())
        },
        window,
        cx,
    );
}

fn open_add_custom_path_dialog(
    shell: &Entity<XcVoxelShell>,
    allow_saves: bool,
    on_add: impl Fn(&mut XcVoxelShell, String, &mut Context<XcVoxelShell>) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let (prompt_cfg, invalid_msg) = {
        let s = &shell.read(cx).state;
        (
            Prompt {
                title: s.t("sync.add_custom_title"),
                explanation: Some(s.t("sync.add_custom_hint")),
                placeholder: "schematics".into(),
                confirm: s.t("action.add"),
                ..Prompt::default()
            },
            s.t("sync.add_custom_invalid"),
        )
    };
    let target = shell.clone();
    let on_add = Rc::new(on_add);
    prompt::open(
        shell,
        prompt_cfg,
        move |raw, _, cx| {
            let Some(norm) = normalize_game_path(raw, allow_saves) else {
                return Err(invalid_msg.clone());
            };
            let cb = on_add.clone();
            target.update(cx, |shell, cx| cb(shell, norm, cx));
            Ok(())
        },
        window,
        cx,
    );
}

fn open_seed_dialog(
    shell: &Entity<XcVoxelShell>,
    profile_id: String,
    onboarding: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let (instances, has_packs, title, body, instance_label, packs_label, ok, cancel, p) = {
        let s = &shell.read(cx).state;
        let mut list: Vec<(String, SharedString, i64)> = s
            .instances
            .iter()
            .map(|inst| {
                (inst.id.clone(), inst.name.clone().into(), inst.last_played_at.unwrap_or(0))
            })
            .collect();
        list.sort_by_key(|a| std::cmp::Reverse(a.2));
        let has_packs = s
            .local_sync
            .profile(&profile_id)
            .is_some_and(|prof| prof.resource_packs || prof.shader_packs);
        (
            list,
            has_packs,
            s.t(if onboarding { "sync.seed_first_title" } else { "sync.seed_title" }),
            s.t("sync.seed_body"),
            s.t("sync.seed_instance"),
            s.t("sync.seed_packs"),
            s.t("sync.seed_confirm"),
            s.t(if onboarding { "sync.seed_skip" } else { "action.cancel" }),
            s.palette,
        )
    };
    if instances.is_empty() {
        return;
    }

    let picked = Rc::new(Cell::new(0usize));
    let include_packs = Rc::new(Cell::new(false));
    let shell = shell.clone();

    window.open_dialog(cx, move |dialog, _, _| {
        let names: Vec<SharedString> = instances.iter().map(|(_, n, _)| n.clone()).collect();
        let current_ix = picked.get().min(names.len().saturating_sub(1));
        let picked_set = picked.clone();
        let picker = choice("seed-instance", names, Some(current_ix), "", move |ix, window, _| {
            picked_set.set(ix);
            window.refresh();
        });
        let packs_flag = include_packs.clone();
        let shell_ok = shell.clone();
        let pid_ok = profile_id.clone();
        let instances_ok = instances.clone();
        let picked_ok = picked.clone();
        let packs_ok = include_packs.clone();

        dialog.title(title.clone()).w(px(480.0)).child(
            form_body()
                .child(hint(body.clone(), p))
                .child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .gap(u(16.0))
                        .child(div().text_size(u(14.0)).child(instance_label.clone()))
                        .child(picker),
                )
                .when(has_packs, |el| {
                    el.child(
                        checkbox("seed-include-packs")
                            .label(packs_label.clone())
                            .checked(packs_flag.get())
                            .on_click(move |on, window, _| {
                                packs_flag.set(*on);
                                window.refresh();
                            }),
                    )
                })
                .child(
                    h_flex()
                        .justify_end()
                        .gap(u(8.0))
                        .pt(u(8.0))
                        .child(
                            button("seed-cancel")
                                .ghost()
                                .label(cancel.clone())
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        )
                        .child(button("seed-confirm").primary().label(ok.clone()).on_click(
                            move |_, window, cx| {
                                if let Some((inst_id, ..)) = instances_ok.get(picked_ok.get()) {
                                    let pid = pid_ok.clone();
                                    let iid = inst_id.clone();
                                    let packs = packs_ok.get();
                                    shell_ok.update(cx, |shell, cx| {
                                        shell.seed_sync_profile(pid, iid, packs, cx);
                                    });
                                }
                                window.close_dialog(cx);
                            },
                        )),
                ),
        )
    });
}
