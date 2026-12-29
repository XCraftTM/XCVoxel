//! Local cross-instance sync profiles, granular options categories, shared packs, and client
//! mod config selection.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::menu::DropdownMenu as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, Context, Entity, SharedString, Window, div, px};
use xcvoxel_core::{
    DEFAULT_SYNC_PROFILE_ID, KNOWN_CLIENT_CONFIGS, SyncProfile, known_client_config,
    normalize_config_path,
};

use crate::components::{
    Disableable as _, MenuItem, badge, button, card, card_row, checkbox, choice, hint, icon_button,
    section_title, setting_row, small_icon, switch, u,
};
use crate::dialogs::prompt::{self, Prompt};
use crate::dialogs::{self, form_body};
use crate::shell::XcVoxelShell;
use crate::state::LauncherState;

pub fn render(shell: &XcVoxelShell, cx: &mut Context<XcVoxelShell>) -> AnyElement {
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

    // Master enable switch (with first-time seed onboarding when enabling on a blank profile).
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

    // Profile picker + create + delete controls.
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

    // Import from instance + Apply now buttons.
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

    v_flex()
        .gap(u(20.0))
        .child(overview)
        .child(options_section)
        .child(mod_configs_section)
        .into_any_element()
}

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

    // Dropdown menu listing all curated client mods so any of them can be toggled in 1 click.
    let for_known = entity.clone();
    let pid_known = pid.clone();
    let enabled_paths = profile.mod_configs.clone();
    let choose_mod = button("sync-choose-mod")
        .label(state.t("sync.choose_mod"))
        .dropdown_caret(true)
        .dropdown_menu(move |mut menu, _, _| {
            menu = menu.scrollable(true).max_h(px(360.0));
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

    // Visible rows: every curated mod found in the user's instances OR currently enabled.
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

    // Custom user-added config paths (not in KNOWN_CLIENT_CONFIGS).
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

    card(p).child(header).children(rows).children(empty)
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
        // Most recently played instance is the most likely baseline.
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
