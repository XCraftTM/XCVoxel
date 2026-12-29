//! The launcher's window. It can be closed while a game runs and comes back when it is needed.

use gpui_kit::component::{TitleBar, WindowExt as _};
use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Bounds, Context, Entity, Global, KeyBinding,
    Menu, MenuItem, TitlebarOptions, Window, WindowBounds, WindowOptions, actions, px, size,
};
use tracing::error;
use xcvoxel_app::single::Incoming;
use xcvoxel_app::{Restart, StartRequest, project_of_page};
use xcvoxel_core::{TrayMode, WindowConfig};

use crate::backend;
use crate::chrome::MAC_BUTTONS;
use crate::keys::OpenSettings;
use crate::shell::XcVoxelShell;
use crate::state::LauncherState;
use crate::tray;

struct MainWindow {
    /// Stays after the window was closed, because running games report to it.
    shell: Option<Entity<XcVoxelShell>>,
    window: Option<AnyWindowHandle>,
    opening: bool,
    /// Requests that arrived while the window opens, or before somebody signed in.
    waiting: Vec<StartRequest>,
    /// New version of the launcher that takes over when this one ends.
    successor: Option<Restart>,
    is_ending: bool,
    /// The user wants the launcher to end, not only its window to close.
    quits: bool,
}

impl Global for MainWindow {}

actions!(menu, [Quit, HideAll, CloseWindow]);

/// Open the window for the first time.
pub fn start(mut state: LauncherState, request: StartRequest, cx: &mut App) {
    state.only_for_game = request.launch.is_some();
    cx.set_global(MainWindow {
        shell: None,
        window: None,
        opening: false,
        waiting: vec![request],
        successor: None,
        is_ending: false,
        quits: false,
    });
    if cfg!(target_os = "macos") {
        add_menu(&state, cx);
    }
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.global_mut::<MainWindow>().window = None;
            tray::sync(cx);
            let tray_mode = cx
                .global::<MainWindow>()
                .shell
                .as_ref()
                .map_or(TrayMode::Default, |shell| shell.read(cx).state.config.tray_mode);
            let quits = cx.global::<MainWindow>().quits;
            // Programs on macOS stay in the dock without a window; `AlwaysMinimize` stays in tray.
            let should_quit =
                quits || (cfg!(not(target_os = "macos")) && tray_mode != TrayMode::AlwaysMinimize);
            if should_quit {
                quit_if_idle(cx);
            }
        }
    })
    .detach();
    open(Some(state), cx);
}

/// The menu at the top of the screen, which every program on macOS has.
fn add_menu(state: &LauncherState, cx: &mut App) {
    cx.on_action(|_: &HideAll, cx| cx.hide());
    cx.on_action(|_: &CloseWindow, cx| close(cx));
    cx.on_action(|_: &Quit, cx| {
        cx.global_mut::<MainWindow>().quits = true;
        close(cx);
        quit_if_idle(cx);
    });
    cx.bind_keys([
        KeyBinding::new("cmd-h", HideAll, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-q", Quit, None),
    ]);
    cx.set_menus([Menu::new("XCVoxel").items([
        MenuItem::action(state.t("nav.settings"), OpenSettings),
        MenuItem::separator(),
        MenuItem::action(state.t("menu.hide"), HideAll),
        MenuItem::action(state.t("menu.quit"), Quit),
    ])]);
}

/// Close the window like its button does, which asks first if something is not finished.
fn close(cx: &mut App) {
    let main = cx.global::<MainWindow>();
    let (Some(window), Some(shell)) = (main.window, main.shell.clone()) else {
        return;
    };
    let _ = window.update(cx, |_, window, cx| {
        if shell.update(cx, |shell, cx| shell.may_close(window, cx)) {
            window.remove_window();
        }
    });
}

/// `state` is `None` to go on with the state of the window that was closed.
fn open(state: Option<LauncherState>, cx: &mut App) {
    let window_cfg = state
        .as_ref()
        .map(|s| s.config.window)
        .or_else(|| {
            cx.global::<MainWindow>().shell.as_ref().map(|s| s.read(cx).state.config.window)
        })
        .unwrap_or_default();
    let main = cx.global_mut::<MainWindow>();
    (main.opening, main.quits) = (true, false);
    let max_bounds = cx.primary_display().map(|display| {
        let visible = display.visible_bounds().size;
        (
            visible.width.as_f32().floor().max(1.0) as u32,
            visible.height.as_f32().floor().max(1.0) as u32,
        )
    });
    let (width, height) = window_cfg.restore_size(max_bounds);
    let bounds = Bounds::centered(None, size(px(width as f32), px(height as f32)), cx);
    let window_bounds = if window_cfg.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    };
    let options = WindowOptions {
        window_bounds: Some(window_bounds),
        window_min_size: Some(size(
            px(WindowConfig::MIN_WIDTH as f32),
            px(WindowConfig::MIN_HEIGHT as f32),
        )),
        // Name of the desktop entry on Linux.
        app_id: Some("xcvoxel".into()),
        titlebar: Some(TitlebarOptions {
            traffic_light_position: Some(MAC_BUTTONS),
            ..TitleBar::title_bar_options()
        }),
        ..TitleBar::window_options()
    };
    let opened = gpui_kit::open_window(options, cx, move |window, cx| {
        // Taskbars and Alt+Tab show it.
        window.set_window_title("XCVoxel");
        let old = cx.global::<MainWindow>().shell.clone();
        let state = state
            .or_else(|| old.map(|old| old.update(cx, |old, cx| old.take_state(cx))))
            .expect("the first window gets a state, later ones take the old one");
        let shell = cx.new(|cx| XcVoxelShell::new(state, window, cx));
        cx.global_mut::<MainWindow>().shell = Some(shell.clone());
        shell
    });
    cx.spawn(async move |cx| {
        let opened = opened.await;
        cx.update(|cx| match opened {
            Ok((window, _)) => {
                let main = cx.global_mut::<MainWindow>();
                (main.window, main.opening) = (Some(window), false);
                tray::sync(cx);
                hand_out(cx);
            }
            Err(err) => {
                error!(%err, "could not open the window");
                end(cx);
            }
        });
    })
    .detach();
}

/// Bring the window to the front, or open it again.
pub fn show(cx: &mut App) {
    let main = cx.global::<MainWindow>();
    if main.opening {
        return;
    }
    let shown = main.window.is_some_and(|window| {
        let brought = window.update(cx, |_, window, _| {
            // Windows simulates a key press for this, which an active window would react to.
            if !window.is_window_active() {
                window.activate_window();
            }
        });
        brought.is_ok()
    });
    if shown {
        cx.activate(true);
    } else {
        open(None, cx);
    }
}

/// Access the root shell entity, even while the window is hidden in the tray.
pub fn shell(cx: &App) -> Option<Entity<XcVoxelShell>> {
    cx.try_global::<MainWindow>().and_then(|main| main.shell.clone())
}

/// Whether the main window is currently open.
pub fn is_open(cx: &App) -> bool {
    cx.try_global::<MainWindow>().is_some_and(|main| main.window.is_some())
}

/// Whether the user explicitly requested quitting the entire application.
pub fn is_quitting(cx: &App) -> bool {
    cx.try_global::<MainWindow>().is_some_and(|main| main.quits)
}

/// Quit XCVoxel from the system tray menu.
pub fn quit_from_tray(cx: &mut App) {
    cx.global_mut::<MainWindow>().quits = true;
    if is_open(cx) {
        close(cx);
    } else if !backend::launcher(cx).has_games() {
        end(cx);
    } else {
        show(cx);
    }
}

/// Close the window while a game runs.
pub fn hide(cx: &mut App) {
    let main = cx.global::<MainWindow>();
    let (Some(window), shell) = (main.window, main.shell.clone()) else {
        return;
    };
    let _ = window.update(cx, |_, window, cx| {
        if let Some(shell) = shell {
            shell.update(cx, |shell, cx| {
                shell.remember_window_bounds(window, cx);
                shell.flush_pending_config();
            });
        }
        window.remove_window();
    });
}

/// End the launcher, unless there is another game or somebody just called for it.
pub fn quit_after_game(cx: &mut App) {
    if !cx.global::<MainWindow>().opening && !backend::launcher(cx).has_games() {
        end(cx);
    }
}

/// Do what another start of the launcher, a link or a file asks for.
pub fn handle(incoming: Incoming, cx: &mut App) {
    if cx.global::<MainWindow>().is_ending {
        return;
    }
    let request = incoming.take();
    let shell = cx.global::<MainWindow>().shell.clone();
    if let Some(shell) = shell.filter(|_| request.launch.is_none()) {
        shell.update(cx, |shell, _| shell.state.only_for_game = false);
    }
    show(cx);
    pass_on(request, cx);
}

/// Do what had to wait.
pub fn hand_out(cx: &mut App) {
    for request in std::mem::take(&mut cx.global_mut::<MainWindow>().waiting) {
        pass_on(request, cx);
    }
}

fn pass_on(request: StartRequest, cx: &mut App) {
    let main = cx.global_mut::<MainWindow>();
    let (Some(window), Some(shell)) = (main.window, main.shell.clone()) else {
        main.waiting.push(request);
        return;
    };
    if shell.read(cx).state.needs_setup() {
        cx.global_mut::<MainWindow>().waiting.push(request);
        return;
    }
    let _ = window.update(cx, |_, window, cx| {
        shell.update(cx, |shell, cx| shell.handle(request, window, cx));
    });
}

/// Open a link of a text: projects here, everything else in the browser.
pub fn open_link(address: &str, window: &mut Window, cx: &mut App) {
    let is_set_up =
        |(store, _): &(String, String)| backend::launcher(cx).registry().get(store).is_ok();
    let project = project_of_page(address).filter(is_set_up);
    match (project, cx.global::<MainWindow>().shell.clone()) {
        (Some(project), Some(shell)) => {
            window.close_all_dialogs(cx);
            shell.update(cx, |shell, cx| shell.open_project(project, cx));
        }
        _ if address.starts_with("https://") || address.starts_with("http://") => {
            cx.open_url(address);
        }
        _ => {}
    }
}

/// Update the shell, no matter whether its window is open.
pub fn update_shell(
    cx: &mut AsyncApp,
    update: impl FnOnce(&mut XcVoxelShell, &mut Context<XcVoxelShell>),
) {
    cx.update(|cx| {
        if let Some(shell) = cx.global::<MainWindow>().shell.clone() {
            shell.update(cx, update);
        }
    });
}

/// End this launcher and start the new version.
pub fn restart(successor: Restart, cx: &mut App) {
    cx.global_mut::<MainWindow>().successor = Some(successor);
    end(cx);
}

fn end(cx: &mut App) {
    let (window, shell) = {
        let main = cx.global_mut::<MainWindow>();
        main.is_ending = true;
        (main.window, main.shell.clone())
    };
    if let Some(shell) = shell {
        if let Some(window) = window {
            let _ = window.update(cx, |_, window, cx| {
                shell.update(cx, |shell, cx| {
                    shell.remember_window_bounds(window, cx);
                    shell.flush_pending_config();
                });
            });
        } else {
            shell.update(cx, |shell, _| shell.flush_pending_config());
        }
    }
    cx.quit();
}

/// Has to be called when the launcher ends.
pub fn start_successor(cx: &mut App) {
    if let Some(successor) = cx.global_mut::<MainWindow>().successor.take()
        && let Err(err) = successor.start()
    {
        error!(%err, "could not start the new version");
    }
}

/// Without a window, the launcher only waits for the games that are still running.
pub fn quit_if_idle(cx: &mut App) {
    if cx.global::<MainWindow>().window.is_none() {
        quit_after_game(cx);
    }
}
