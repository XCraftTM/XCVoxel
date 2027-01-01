//! Play button and action menu shared by the library and the instance page.

use gpui_kit::assets::IconName;
use gpui_kit::component::Disableable as _;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::menu::PopupMenu;
use gpui_kit::component::{Icon, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Div, Entity, SharedString, Stateful, Window, div};
use xcvoxel_app::ShortcutPlace;
use xcvoxel_core::InstanceRecord;
use xcvoxel_launch::{LaunchStage, QuickPlay};

use crate::components::{Menu, MenuItem, button, dot, exact_time, small_icon, u};
use crate::dialogs;
use crate::shell::XcVoxelShell;
use crate::state::{InstanceRunState, LauncherState, Page};
use crate::views::worlds::supports_quick_play;

/// Large labeled button: Play, a spinner while preparing, or Stop.
pub fn play_button(
    state: &LauncherState,
    inst: &InstanceRecord,
    shell: &Entity<XcVoxelShell>,
) -> Div {
    let (shell, id) = (shell.clone(), inst.id.clone());
    let run = state.run(&id);
    let button =
        button(SharedString::from(format!("play-{id}"))).h(u(42.0)).px(u(22.0)).text_size(u(15.0));

    let button = if state.is_changing(&id) {
        button.loading(true).label(state.t("action.busy"))
    } else if state.runs_elsewhere(&id) {
        button.disabled(true).label(state.t("stage.running"))
    } else if run.is_some_and(InstanceRunState::is_active) {
        let running = run.is_some_and(InstanceRunState::is_running);
        let label = if running { state.stop_label(&id) } else { state.t("action.cancel") };
        button
            .map(|button| if running { button.danger() } else { button })
            .icon(Icon::new(IconName::Square))
            .label(label)
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                shell.update(cx, |shell, cx| shell.stop_instance(&id, cx));
            })
    } else {
        button.success().icon(Icon::new(IconName::Play)).label(state.t("action.play")).on_click(
            move |_, _, cx| {
                cx.stop_propagation();
                shell.update(cx, |shell, cx| shell.play_instance(&id, cx));
            },
        )
    };
    // Stop and Cancel are translucent; the backing keeps them readable on the voxel texture.
    let p = state.palette;
    div().rounded(p.radius_sm).bg(p.bg_base).child(button)
}

/// Green dot with what is said about a running game. The mouse shows when it was started.
pub fn running_since(
    id: &str,
    label: SharedString,
    started_at: Option<i64>,
    state: &LauncherState,
) -> Stateful<Div> {
    let color = state.palette.status_play;
    let line = h_flex()
        .id(SharedString::from(format!("running-{id}")))
        .gap(u(8.0))
        .text_color(color)
        .child(dot(color))
        .child(label);
    match started_at {
        Some(at) => exact_time(line, at, state),
        None => line,
    }
}

/// Every action for one instance, or for all marked ones if it is one of them.
pub fn instance_menu(shell: &Entity<XcVoxelShell>, id: &str) -> Menu {
    let (shell, id) = (shell.clone(), id.to_string());
    Menu::new(move |menu, window, cx| {
        let marked = &shell.read(cx).state.marked;
        match marked.len() > 1 && marked.contains(&id) {
            true => actions_for_marked(menu, &shell, marked.clone(), window, cx),
            false => instance_actions(menu, &shell, &id, window, cx),
        }
    })
}

/// Label and icon for pinning instances, or for the opposite.
pub fn pin_look(state: &LauncherState, ids: &[String]) -> (SharedString, IconName) {
    match state.are_pinned(ids) {
        true => (state.t("instance.unpin"), IconName::PinOff),
        false => (state.t("instance.pin"), IconName::Pin),
    }
}

/// Categories to move instances to.
pub fn categories(
    menu: PopupMenu,
    shell: &Entity<XcVoxelShell>,
    ids: &[String],
    cx: &App,
) -> PopupMenu {
    let state = &shell.read(cx).state;
    let is_in =
        |group: &str, id: &String| state.instance(id).is_some_and(|inst| inst.group_name == group);
    state.groups.iter().fold(menu, |menu, group| {
        let (shell, ids, name) = (shell.clone(), ids.to_vec(), group.name.clone());
        let entry = MenuItem::new(state.group_label(&name))
            .checked(ids.iter().all(|id| is_in(&name, id)))
            .on_click(move |_, _, cx| {
                shell.update(cx, |shell, cx| {
                    shell.state.move_to_group(&ids, &name);
                    cx.notify();
                });
            });
        menu.item(entry)
    })
}

fn actions_for_marked(
    menu: PopupMenu,
    shell: &Entity<XcVoxelShell>,
    ids: Vec<String>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let state = &shell.read(cx).state;
    let p = state.palette;
    let blocked = ids.iter().any(|id| state.is_active(id) || state.is_changing(id));
    let (pin_label, pin_icon) = pin_look(state, &ids);
    let (move_label, delete_label) = (state.t("instance.move_to"), state.t("action.delete"));
    let pin = {
        let (shell, ids) = (shell.clone(), ids.clone());
        MenuItem::new(pin_label).icon(small_icon(pin_icon)).on_click(move |_, _, cx| {
            shell.update(cx, |shell, cx| {
                shell.state.toggle_pinned(&ids);
                cx.notify();
            });
        })
    };
    let (for_groups, for_delete, moved) = (shell.clone(), shell.clone(), ids.clone());
    menu.item(pin)
        .submenu_with_icon(
            Some(small_icon(IconName::Folder)),
            move_label,
            window,
            cx,
            move |submenu, _, cx| categories(submenu, &for_groups, &moved, cx),
        )
        .separator()
        .item(
            MenuItem::new(delete_label)
                .icon(small_icon(IconName::Trash))
                .danger(p)
                .disabled(blocked)
                .on_click(move |_, window, cx| {
                    dialogs::confirm_delete_instances(&for_delete, ids.clone(), window, cx);
                }),
        )
}

fn instance_actions(
    menu: PopupMenu,
    shell: &Entity<XcVoxelShell>,
    id: &str,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let state = &shell.read(cx).state;
    let Some(inst) = state.instance(id).cloned() else {
        return menu;
    };
    let active = state.is_active(id);
    let changing = state.is_changing(id);
    let online = state.is_online();
    let running = state.run(id).is_some_and(InstanceRunState::is_running);
    let t = |key: &str| state.t(key);
    let play_label = if running { state.stop_label(id) } else { t("action.play") };
    let play_icon = if running { IconName::Square } else { IconName::Play };
    let (pin_label, pin_icon) = pin_look(state, std::slice::from_ref(&inst.id));
    let (open_label, move_label, icon_label) =
        (t("action.open"), t("instance.move_to"), t("look.title"));
    let (duplicate_label, repair_label, export_label, folder_label, delete_label) = (
        t("instance.duplicate"),
        t("instance.repair"),
        t("instance.export"),
        t("instance.open_folder"),
        t("instance.delete"),
    );
    let (game_dir, p) = (state.game_dir(&inst), state.palette);
    let is_open = matches!(state.page(), Page::Instance(open, _) if *open == inst.id);

    let item = |label: SharedString, icon: IconName| MenuItem::new(label).icon(small_icon(icon));
    // Run `action` on the shell when the entry is chosen.
    let on_shell = {
        let (shell, id) = (shell.clone(), id.to_string());
        move |action: fn(&mut XcVoxelShell, &str, &mut Window, &mut Context<XcVoxelShell>)| {
            let (shell, id) = (shell.clone(), id.clone());
            move |_: &gpui_kit::ClickEvent, window: &mut Window, cx: &mut App| {
                shell.update(cx, |shell, cx| action(shell, &id, window, cx));
            }
        }
    };

    let menu = menu
        .item(item(play_label, play_icon).disabled((active && !running) || changing).on_click(
            on_shell(|shell, id, _, cx| {
                if shell.state.is_active(id) {
                    shell.stop_instance(id, cx);
                } else {
                    shell.play_instance(id, cx);
                }
            }),
        ))
        .map(|menu| play_as_menu(menu, shell, id, window, cx))
        .when(!is_open, |menu| {
            menu.item(
                item(open_label, IconName::PanelTop)
                    .on_click(on_shell(|shell, id, _, cx| shell.open_instance_default(id, cx))),
            )
        })
        .separator()
        .item(item(pin_label, pin_icon).on_click(on_shell(|shell, id, _, cx| {
            shell.state.toggle_pinned(&[id.to_string()]);
            cx.notify();
        })));

    let menu = {
        let (shell, id) = (shell.clone(), id.to_string());
        menu.submenu_with_icon(
            Some(small_icon(IconName::Folder)),
            move_label,
            window,
            cx,
            move |submenu, _, cx| categories(submenu, &shell, std::slice::from_ref(&id), cx),
        )
    };

    menu.item(item(icon_label, IconName::Image).on_click({
        let (shell, id) = (shell.clone(), id.to_string());
        move |_, window, cx| dialogs::look::open(&shell, &id, window, cx)
    }))
    .item(item(duplicate_label, IconName::Copy).disabled(active || changing).on_click({
        let (shell, id) = (shell.clone(), id.to_string());
        move |_, window, cx| dialogs::duplicate::open(&shell, &id, window, cx)
    }))
    .item(item(repair_label, IconName::Wrench).disabled(active || changing || !online).on_click(
        on_shell(|shell, id, window, cx| {
            shell.repair_instance(id, window, cx);
        }),
    ))
    .item(item(export_label, IconName::FolderOutput).on_click({
        let (shell, id) = (shell.clone(), id.to_string());
        move |_, window, cx| dialogs::export::open(&shell, &id, window, cx)
    }))
    .item(
        item(folder_label, IconName::FolderOpen)
            .on_click(move |_, _, cx| open_folder(&game_dir, cx)),
    )
    .map(|menu| shortcut_menu(menu, shell, id, None, window, cx))
    .separator()
    .item(
        item(delete_label, IconName::Trash).danger(p).disabled(active || changing).on_click({
            let (shell, id) = (shell.clone(), id.to_string());
            move |_, window, cx| {
                dialogs::confirm_delete_instances(&shell, vec![id.clone()], window, cx);
            }
        }),
    )
}

/// Accounts to play with. A running instance can be started once more with them.
fn play_as_menu(
    menu: PopupMenu,
    shell: &Entity<XcVoxelShell>,
    id: &str,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let state = &shell.read(cx).state;
    let runs = state.run(id).is_some_and(|run| run.stage == LaunchStage::Running);
    let is_possible = match runs {
        true => !state.accounts.is_empty(),
        false => state.accounts.len() > 1 && !state.is_active(id),
    };
    if !is_possible || state.is_changing(id) {
        return menu;
    }
    let label = state.t(if runs { "instance.play_again_as" } else { "instance.play_as" });
    let accounts: Vec<_> =
        state.accounts.iter().map(|acc| (acc.id.clone(), acc.username.clone())).collect();
    let (shell, id) = (shell.clone(), id.to_string());
    let icon = Some(small_icon(IconName::Users));
    menu.submenu_with_icon(icon, label, window, cx, move |submenu, _, _| {
        accounts.iter().cloned().fold(submenu, |submenu, (account, name)| {
            let (shell, id) = (shell.clone(), id.clone());
            submenu.item(MenuItem::new(name).on_click(move |_, _, cx| {
                shell.update(cx, |shell, cx| shell.play_as(&id, account.clone(), cx));
            }))
        })
    })
}

/// Key of the text for a place the launcher knows.
pub fn place_label(place: &ShortcutPlace) -> &'static str {
    match place {
        ShortcutPlace::Desktop => "shortcut.desktop",
        ShortcutPlace::Programs if cfg!(windows) => "shortcut.start_menu",
        ShortcutPlace::Programs => "shortcut.programs",
        ShortcutPlace::Folder(_) => "shortcut.other_place",
    }
}

/// Places for a shortcut to an instance, or to a world or server of it with that name.
pub fn shortcut_menu(
    menu: PopupMenu,
    shell: &Entity<XcVoxelShell>,
    id: &str,
    goal: Option<(QuickPlay, String)>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let state = &shell.read(cx).state;
    let is_possible = |inst: &&InstanceRecord| goal.is_none() || supports_quick_play(inst);
    let Some(inst) = state.instance(id).filter(is_possible) else {
        return menu;
    };
    let (goal, name) = match goal {
        Some((goal, name)) => (Some(goal), format!("{name} – {}", inst.name)),
        None => (None, inst.name.clone()),
    };
    let other_place = (state.t("shortcut.other_place"), None);
    let places = [ShortcutPlace::Desktop, ShortcutPlace::Programs]
        .map(|place| (state.t(place_label(&place)), Some(place)));
    let (label, icon) = (state.t("shortcut.create"), small_icon(IconName::SquareArrowUpRight));
    let (shell, id) = (shell.clone(), id.to_string());
    let create = move |place: ShortcutPlace, cx: &mut App| {
        let (goal, name) = (goal.clone(), name.clone());
        shell.update(cx, |shell, cx| shell.create_shortcut(&id, goal, name, place, cx));
    };
    menu.submenu_with_icon(Some(icon), label, window, cx, move |submenu, _, _| {
        places.iter().chain([&other_place]).cloned().fold(submenu, |submenu, (label, place)| {
            let create = create.clone();
            submenu.item(MenuItem::new(label).on_click(move |_, window, cx| match place.clone() {
                Some(place) => create(place, cx),
                None => {
                    let create = create.clone();
                    dialogs::pick_folder(window, cx, move |folder, _, cx| {
                        create(ShortcutPlace::Folder(folder), cx);
                    });
                }
            }))
        })
    })
}

/// Open a folder in the file manager, creating it first if the game has not done so yet.
pub fn open_folder(path: &std::path::Path, cx: &App) {
    let _ = std::fs::create_dir_all(path);
    cx.open_with_system(path);
}
