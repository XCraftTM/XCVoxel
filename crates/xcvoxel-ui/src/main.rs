#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod assets;
mod backend;
mod chrome;
mod components;
mod dialogs;
mod file_choice;
mod format;
mod keys;
mod list_keys;
mod main_window;
mod middle_scroll;
mod motion;
mod plates;
mod reorder;
mod rich_text;
mod shell;
mod skeleton;
mod smooth_scroll;
mod start_failure;
mod start_window;
mod state;
mod theme_bridge;
mod tray;
mod views;
mod web_image;

use std::io::IsTerminal as _;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use gpui_kit::QuitMode;
use tokio::sync::mpsc;
use tracing::{error, info, warn};
use xcvoxel_app::single::{Claim, Incoming, claim};
use xcvoxel_app::{AppResult, Launcher, Restart, StartRequest, display_version};
use xcvoxel_core::LauncherPaths;

use crate::assets::{XcVoxelAssets, register_fonts};
use crate::state::{LauncherState, NoticeKind};
use crate::theme_bridge::apply_theme;

/// Close after some milliseconds, to check in scripts that the launcher starts.
fn smoke_exit() -> Option<Duration> {
    let mut args = std::env::args().skip_while(|arg| arg != "--smoke-exit-ms");
    args.nth(1)?.parse().ok().map(Duration::from_millis)
}

/// An AppImage starts only one program, so this one makes way for the command line if asked to.
#[cfg(target_os = "linux")]
fn become_command_line() {
    use std::os::unix::process::CommandExt as _;

    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|first| first == "cli")
        && let Ok(program) = std::env::current_exe()
    {
        let err =
            std::process::Command::new(program.with_file_name("xcvoxel-cli")).args(args).exec();
        eprintln!("could not start the command line: {err}");
        std::process::exit(1);
    }
}

fn main() -> ExitCode {
    #[cfg(target_os = "linux")]
    become_command_line();
    let start = Instant::now();
    tracing_subscriber::fmt()
        .with_ansi(std::io::stdout().is_terminal())
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    match run(start) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            error!(%err, "could not start");
            // Nobody would close the window for a script.
            if smoke_exit().is_none() {
                start_failure::show(&err);
            }
            ExitCode::FAILURE
        }
    }
}

fn run(start: Instant) -> AppResult<()> {
    let folder = std::env::current_dir().unwrap_or_default();
    let request = StartRequest::from_args(std::env::args().skip(1), &folder);
    // The old version ends only now.
    let was_updated = std::env::args().any(|arg| arg == Restart::FLAG);
    let wait = Duration::from_secs(if was_updated { 20 } else { 0 });
    let paths = LauncherPaths::detect()?;
    paths.ensure_dirs()?;
    let runtime =
        backend::runtime().map_err(|err| xcvoxel_app::AppError::Other(err.to_string()))?;

    // Files and links that arrive while the launcher runs already.
    let (tx, mut later_requests) = mpsc::unbounded_channel::<Incoming>();
    match runtime.block_on(claim(paths.root(), &request, wait)) {
        Ok(Claim::First(mut requests)) => {
            let tx = tx.clone();
            runtime.spawn(async move { while tx.send(requests.next().await).is_ok() {} });
        }
        Ok(Claim::HandedOver) => {
            info!("the launcher is open already and takes over");
            return Ok(());
        }
        Err(err) => warn!(%err, "another launcher does not answer"),
    }

    let launcher = Launcher::open(paths)?;
    let mut state = LauncherState::new(launcher.clone())?;
    if launcher.config_was_unreadable() {
        let title = state.t("start.config_reset");
        state.notify(NoticeKind::Error, title, Some(state.t("start.config_reset_body").into()));
    }
    state.notice_update(&display_version());
    let active_theme = state.active_theme();
    info!(
        data_root = %state.paths().root().display(),
        portable = state.paths().is_portable(),
        theme = %active_theme.id,
        instances = state.instances.len(),
        stores = state.stores.len(),
        accounts = state.accounts.len(),
        init_ms = start.elapsed().as_millis(),
        "XCVoxel core initialized"
    );

    let assets = XcVoxelAssets { icons_dir: launcher.paths().icons_dir() };
    // Closing the window must not end the launcher while it watches a game.
    let app = gpui_kit::application().with_assets(assets).with_quit_mode(QuitMode::Explicit);
    app.on_reopen(main_window::show);
    app.on_open_urls(move |links| {
        let _ = tx.send(StartRequest::from_args(links, &folder).into());
    });
    app.run(move |cx| {
        // The same name as the installer gives to shortcuts, so they share a taskbar button.
        cx.set_app_identity("dev.xcrafttm.xcvoxel", "XCVoxel");
        gpui_kit::init(cx);
        backend::install(launcher, runtime, cx);
        cx.on_app_quit(|cx| {
            tray::shutdown(cx);
            backend::shut_down(cx);
            main_window::start_successor(cx);
            async {}
        })
        .detach();
        if let Err(err) = register_fonts(cx) {
            error!(%err, "failed to register bundled fonts");
        }
        state.palette = apply_theme(&active_theme, state.config.density, cx);
        motion::set(state.config.motion, cx);
        keys::bind(&state.config, cx);
        let use_tray = std::env::var_os("GPUI_KIT_DRIVER").is_none() && smoke_exit().is_none();
        tray::init(use_tray, cx);
        main_window::start(state, request, cx);
        cx.spawn(async move |cx| {
            while let Some(incoming) = later_requests.recv().await {
                cx.update(|cx| main_window::handle(incoming, cx));
            }
        })
        .detach();

        if let Some(delay) = smoke_exit() {
            cx.spawn(async move |cx| {
                cx.background_executor().timer(delay).await;
                info!(total_ms = start.elapsed().as_millis(), "smoke test timer elapsed; exiting");
                cx.update(|cx| cx.quit());
            })
            .detach();
        }
    });
    Ok(())
}
