//! System tray icon with quick-launch for pinned instances and running game controls.

use gpui_kit::{App, Global};
use tokio::sync::mpsc;
use tracing::warn;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use xcvoxel_core::TrayMode;

use crate::main_window::{self, Closing};

const TRAY_PNG: &[u8] = include_bytes!("../../../packaging/icons/32x32.png");

const ACTION_SHOW_HIDE: &str = "window:toggle";
const ACTION_QUIT: &str = "app:quit";
const PREFIX_PLAY: &str = "play:";
const PREFIX_OPEN: &str = "open:";
const PREFIX_STOP: &str = "stop:";

#[derive(Debug, Clone)]
enum TrayCommand {
    ShowWindow,
    Menu(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TraySnapshot {
    visible: bool,
    window_open: bool,
    toggle_label: String,
    quit_label: String,
    running: Vec<(String, String, String, String)>,
    pinned: Vec<(String, String)>,
}

struct TrayState {
    enabled: bool,
    icon: Option<TrayIcon>,
    last: Option<TraySnapshot>,
}

impl Global for TrayState {}

/// Initialize the system tray event handlers and background dispatcher.
///
/// Pass `enabled = false` in automated/headless runs (`GPUI_KIT_DRIVER`, `--smoke-exit-ms`).
pub fn init(enabled: bool, cx: &mut App) {
    cx.set_global(TrayState { enabled, icon: None, last: None });
    if !enabled {
        return;
    }

    let (tx, mut rx) = mpsc::unbounded_channel::<TrayCommand>();
    let tx_click = tx.clone();
    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        let activate = matches!(
            event,
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } | TrayIconEvent::DoubleClick { button: MouseButton::Left, .. }
        );
        if activate {
            let _ = tx_click.send(TrayCommand::ShowWindow);
        }
    }));

    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |event: MenuEvent| {
        let _ = tx.send(TrayCommand::Menu(event.id().0.clone()));
    })));

    cx.spawn(async move |cx| {
        while let Some(cmd) = rx.recv().await {
            cx.update(|cx| handle_command(cmd, cx));
        }
    })
    .detach();
}

/// Synchronize the tray icon visibility and menu entries with the current launcher state.
pub fn sync(cx: &mut App) {
    if !cx.has_global::<TrayState>() || !cx.global::<TrayState>().enabled {
        return;
    }
    let Some(snapshot) = build_snapshot(cx) else {
        return;
    };
    if cx.global::<TrayState>().last.as_ref() == Some(&snapshot) {
        return;
    }

    if !snapshot.visible {
        let tray = cx.global_mut::<TrayState>();
        tray.icon = None;
        tray.last = Some(snapshot);
        return;
    }

    let menu = build_menu(&snapshot);
    let tray = cx.global_mut::<TrayState>();
    if let Some(icon) = &tray.icon {
        icon.set_menu(Some(Box::new(menu)));
    } else {
        match create_tray_icon(menu) {
            Ok(icon) => tray.icon = Some(icon),
            Err(err) => warn!(%err, "could not create system tray icon"),
        }
    }
    tray.last = Some(snapshot);
}

/// Remove the system tray icon cleanly before the application exits.
pub fn shutdown(cx: &mut App) {
    if cx.has_global::<TrayState>() {
        let tray = cx.global_mut::<TrayState>();
        tray.icon = None;
        tray.last = None;
    }
}

fn build_snapshot(cx: &App) -> Option<TraySnapshot> {
    let shell = main_window::shell(cx)?;
    let state = &shell.read(cx).state;
    let window_open = main_window::is_open(cx);
    let mode = state.config.tray_mode;

    let mut running = Vec::new();
    for inst in &state.instances {
        if state.run(&inst.id).is_some_and(|run| run.is_active()) {
            let open_label = state.tf("tray.running_entry", &[("name", &inst.name)]).to_string();
            let stop_label = state.tf("tray.stop_entry", &[("name", &inst.name)]).to_string();
            running.push((inst.id.clone(), inst.name.clone(), open_label, stop_label));
        }
    }

    let has_running = !running.is_empty();
    let visible = match mode {
        TrayMode::Default | TrayMode::AlwaysMinimize => true,
        TrayMode::OnlyWhilePlaying => has_running,
        TrayMode::Disabled => false,
    };

    let mut pinned = Vec::new();
    for inst in state.pinned_instances() {
        if !state.is_active(&inst.id) {
            let label = state.tf("tray.play_entry", &[("name", &inst.name)]).to_string();
            pinned.push((inst.id.clone(), label));
        }
    }

    let toggle_label = state.t(if window_open { "menu.hide" } else { "tray.show" }).to_string();
    let quit_label = state.t("menu.quit").to_string();
    Some(TraySnapshot { visible, window_open, toggle_label, quit_label, running, pinned })
}

fn build_menu(snapshot: &TraySnapshot) -> Menu {
    let menu = Menu::new();
    let toggle = MenuItem::with_id(ACTION_SHOW_HIDE, &snapshot.toggle_label, true, None);
    let _ = menu.append(&toggle);

    if !snapshot.running.is_empty() {
        let _ = menu.append(&PredefinedMenuItem::separator());
        for (id, _, open_label, stop_label) in &snapshot.running {
            let open = MenuItem::with_id(format!("{PREFIX_OPEN}{id}"), open_label, true, None);
            let stop = MenuItem::with_id(format!("{PREFIX_STOP}{id}"), stop_label, true, None);
            let _ = menu.append(&open);
            let _ = menu.append(&stop);
        }
    }

    if !snapshot.pinned.is_empty() {
        let _ = menu.append(&PredefinedMenuItem::separator());
        for (id, label) in &snapshot.pinned {
            let item = MenuItem::with_id(format!("{PREFIX_PLAY}{id}"), label, true, None);
            let _ = menu.append(&item);
        }
    }

    let _ = menu.append(&PredefinedMenuItem::separator());
    let quit = MenuItem::with_id(ACTION_QUIT, &snapshot.quit_label, true, None);
    let _ = menu.append(&quit);
    menu
}

fn create_tray_icon(menu: Menu) -> Result<TrayIcon, Box<dyn std::error::Error>> {
    let img = image::load_from_memory_with_format(TRAY_PNG, image::ImageFormat::Png)?.to_rgba8();
    let (width, height) = img.dimensions();
    let icon = Icon::from_rgba(img.into_raw(), width, height)?;
    let tray = TrayIconBuilder::new()
        .with_tooltip("XCVoxel")
        .with_icon(icon)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(cfg!(target_os = "macos"))
        .build()?;
    Ok(tray)
}

fn handle_command(cmd: TrayCommand, cx: &mut App) {
    match cmd {
        TrayCommand::ShowWindow => main_window::show(cx),
        TrayCommand::Menu(id) => {
            if id == ACTION_SHOW_HIDE {
                if main_window::is_open(cx) {
                    main_window::hide(Closing::Hidden, cx);
                } else {
                    main_window::show(cx);
                }
            } else if id == ACTION_QUIT {
                main_window::quit(cx);
            } else if let Some(inst_id) = id.strip_prefix(PREFIX_PLAY) {
                let inst_id = inst_id.to_string();
                if let Some(shell) = main_window::shell(cx) {
                    shell.update(cx, |shell, cx| shell.play_instance(&inst_id, cx));
                }
            } else if let Some(inst_id) = id.strip_prefix(PREFIX_OPEN) {
                let inst_id = inst_id.to_string();
                if let Some(shell) = main_window::shell(cx) {
                    shell.update(cx, |shell, cx| shell.open_instance_default(&inst_id, cx));
                }
                main_window::show(cx);
            } else if let Some(inst_id) = id.strip_prefix(PREFIX_STOP) {
                let inst_id = inst_id.to_string();
                if let Some(shell) = main_window::shell(cx) {
                    shell.update(cx, |shell, cx| shell.stop_instance(&inst_id, cx));
                }
            }
        }
    }
}
