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
use crate::smooth_scroll;
use crate::state::LauncherState;
use crate::tray;

type WindowWork = Box<dyn FnOnce(&mut XcVoxelShell, &mut Window, &mut Context<XcVoxelShell>)>;

/// How the window was closed, which says whether the launcher ends as well.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Closing {
    /// It comes back, from the tray or after a game.
    Hidden,
    /// With its button.
    Closed,
    /// For a game the launcher ends with.
    WithGame,
    /// The user wants the launcher to end, not only its window to close.
    Quit,
}

/// Whether the launcher ends, now that its window is closed this way. `is_needed` is true as long
/// as games or jobs run, or a window is open after all.
fn ends(closing: Closing, mode: TrayMode, is_needed: bool, is_macos: bool) -> bool {
    !is_needed
        && match closing {
            Closing::Quit => true,
            Closing::WithGame => mode != TrayMode::AlwaysMinimize,
            // Programs on macOS stay in the dock without a window.
            Closing::Closed => mode != TrayMode::AlwaysMinimize && !is_macos,
            // Without an icon in the tray, nothing would bring it back.
            Closing::Hidden => {
                matches!(mode, TrayMode::OnlyWhilePlaying | TrayMode::Disabled) && !is_macos
            }
        }
}

struct MainWindow {
    /// The same for all windows, because jobs and games report to it while there is none.
    shell: Option<Entity<XcVoxelShell>>,
    window: Option<AnyWindowHandle>,
    opening: bool,
    /// Requests that arrived while the window opens, or before somebody signed in.
    waiting: Vec<StartRequest>,
    /// Waits for a window.
    for_window: Vec<WindowWork>,
    /// New version of the launcher that takes over when this one ends.
    successor: Option<Restart>,
    is_ending: bool,
    /// How the window was closed last.
    closing: Closing,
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
        for_window: Vec::new(),
        successor: None,
        is_ending: false,
        closing: Closing::Closed,
    });
    if cfg!(target_os = "macos") {
        add_menu(&state, cx);
    }
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.global_mut::<MainWindow>().window = None;
            tray::sync(cx);
            quit_if_idle(cx);
        }
    })
    .detach();
    open(Some(state), cx);
}

/// The menu at the top of the screen, which every program on macOS has.
fn add_menu(state: &LauncherState, cx: &mut App) {
    cx.on_action(|_: &HideAll, cx| cx.hide());
    cx.on_action(|_: &CloseWindow, cx| {
        if is_open(cx) {
            close(Closing::Closed, cx);
        }
    });
    cx.on_action(|_: &Quit, cx| quit(cx));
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

/// Close the window as soon as it is there, but ask first if unfinished work would be lost.
fn close(closing: Closing, cx: &mut App) {
    in_window(cx, move |shell, window, cx| {
        if shell.may_close(closing, window, cx) {
            window.remove_window();
        }
    });
}

/// Whether the launcher would end with the window, once nothing runs any more.
pub fn ends_with_window(closing: Closing, mode: TrayMode) -> bool {
    ends(closing, mode, false, cfg!(target_os = "macos"))
}

/// Remember how the window is closed right after this.
pub fn set_closing(closing: Closing, cx: &mut App) {
    cx.global_mut::<MainWindow>().closing = closing;
}

/// Do something that needs the window: right after this, or once there is one again.
pub fn in_window(
    cx: &mut App,
    work: impl FnOnce(&mut XcVoxelShell, &mut Window, &mut Context<XcVoxelShell>) + 'static,
) {
    cx.global_mut::<MainWindow>().for_window.push(Box::new(work));
    cx.defer(do_window_work);
}

fn do_window_work(cx: &mut App) {
    let main = cx.global_mut::<MainWindow>();
    let (Some(window), Some(shell)) = (main.window, main.shell.clone()) else {
        return;
    };
    let mut waiting = std::mem::take(&mut main.for_window);
    let _ = window.update(cx, |_, window, cx| {
        shell.update(cx, |shell, cx| {
            for work in waiting.drain(..) {
                work(shell, window, cx);
                cx.notify();
            }
        });
    });
    // Still there if the window is just closing.
    cx.global_mut::<MainWindow>().for_window.append(&mut waiting);
}

/// `state` is `None` to go on with the shell of the window that was closed.
fn open(state: Option<LauncherState>, cx: &mut App) {
    let window_cfg = state
        .as_ref()
        .map(|s| s.config.window)
        .or_else(|| {
            cx.global::<MainWindow>().shell.as_ref().map(|s| s.read(cx).state.config.window)
        })
        .unwrap_or_default();
    cx.global_mut::<MainWindow>().opening = true;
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
        // What the last window did not scroll any more.
        smooth_scroll::reset(cx);
        if let Some(shell) = cx.global::<MainWindow>().shell.clone() {
            shell.update(cx, |shell, cx| shell.move_to(window, cx));
            return shell;
        }
        let state = state.expect("the first window gets a state");
        let shell = cx.new(|cx| XcVoxelShell::new(state, window, cx));
        cx.global_mut::<MainWindow>().shell = Some(shell.clone());
        shell.update(cx, |shell, cx| shell.start(cx));
        shell
    });
    cx.spawn(async move |cx| {
        let opened = opened.await;
        cx.update(|cx| match opened {
            Ok((window, _)) => {
                let main = cx.global_mut::<MainWindow>();
                (main.window, main.opening) = (Some(window), false);
                tray::sync(cx);
                do_window_work(cx);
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

/// Whether the user wants the launcher to end and it only waits for a game.
pub fn is_quitting(cx: &App) -> bool {
    let main = cx.global::<MainWindow>();
    main.window.is_none() && main.closing == Closing::Quit
}

/// End the launcher, once running games are over. The user is asked about unfinished jobs, in a
/// window where that is seen.
pub fn quit(cx: &mut App) {
    let main = cx.global::<MainWindow>();
    let has_jobs = main.shell.as_ref().is_some_and(|shell| shell.read(cx).has_jobs());
    if has_jobs {
        show(cx);
    }
    if has_jobs || is_open(cx) || cx.global::<MainWindow>().opening {
        close(Closing::Quit, cx);
    } else {
        set_closing(Closing::Quit, cx);
        quit_if_idle(cx);
    }
}

/// Close the window without a question, because everything goes on without it.
pub fn hide(closing: Closing, cx: &mut App) {
    set_closing(closing, cx);
    let main = cx.global::<MainWindow>();
    let (Some(window), shell) = (main.window, main.shell.clone()) else {
        return quit_if_idle(cx);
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

/// End the launcher with a game, unless there is another one or somebody just called for it.
pub fn quit_after_game(cx: &mut App) {
    if !cx.global::<MainWindow>().opening && !backend::launcher(cx).has_games() {
        hide(Closing::WithGame, cx);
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

/// End the launcher if nothing needs it any more. Everything that may be the last thing it waited
/// for calls this.
pub fn quit_if_idle(cx: &mut App) {
    let main = cx.global::<MainWindow>();
    let Some(shell) = main.shell.as_ref().map(|shell| shell.read(cx)) else {
        return;
    };
    let is_needed = main.window.is_some()
        || main.opening
        || shell.has_jobs()
        || backend::launcher(cx).has_games();
    let mode = shell.state.config.tray_mode;
    if ends(main.closing, mode, is_needed, cfg!(target_os = "macos")) {
        end(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_launcher_only_ends_when_it_should() {
        use Closing::{Closed, Hidden, Quit, WithGame};
        use TrayMode::{AlwaysMinimize, Default, Disabled, OnlyWhilePlaying};

        let all_ways = [Hidden, Closed, WithGame, Quit];
        let all_modes = [Default, OnlyWhilePlaying, AlwaysMinimize, Disabled];
        let ending = |mode, is_macos| {
            all_ways.map(|closing| {
                assert!(!ends(closing, mode, true, is_macos), "something still needs it");
                ends(closing, mode, false, is_macos)
            })
        };
        //                                           hidden closed game  quit
        assert_eq!(ending(Default, false), [false, true, true, true]);
        assert_eq!(ending(AlwaysMinimize, false), [false, false, false, true]);
        // The icon in the tray is gone after the game, or never was there.
        assert_eq!(ending(OnlyWhilePlaying, false), [true, true, true, true]);
        assert_eq!(ending(Disabled, false), [true, true, true, true]);
        for mode in all_modes {
            // It stays in the dock.
            let with_game = mode != AlwaysMinimize;
            assert_eq!(ending(mode, true), [false, false, with_game, true]);
        }
    }
}
