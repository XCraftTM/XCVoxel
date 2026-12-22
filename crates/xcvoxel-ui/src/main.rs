#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod assets;
mod runtime;
mod shell;
mod state;
mod theme_bridge;
mod views;

use std::time::{Duration, Instant};

use gpui_kit::component::TitleBar;
use gpui_kit::{AppContext as _, Bounds, TaskExt as _, WindowBounds, WindowOptions, px, size};
use tracing::{error, info};

use crate::assets::XcVoxelAssets;
use crate::runtime::LauncherRuntime;
use crate::shell::XcVoxelShell;
use crate::state::LauncherState;
use crate::theme_bridge::apply_theme;

fn parse_smoke_exit_ms() -> Option<u64> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--smoke-exit-ms"
            && let Some(val) = args.next()
            && let Ok(ms) = val.parse::<u64>()
        {
            return Some(ms);
        }
    }
    None
}

fn main() {
    let start = Instant::now();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let smoke_exit_ms = parse_smoke_exit_ms();
    let mut state = match LauncherState::load() {
        Ok(state) => state,
        Err(err) => {
            error!(%err, "failed to initialize XCVoxel state");
            std::process::exit(1);
        }
    };

    let runtime = match LauncherRuntime::new(state.paths.clone(), state.config.use_hardlinks) {
        Ok(rt) => rt,
        Err(err) => {
            error!(%err, "failed to initialize XCVoxel async runtime");
            std::process::exit(1);
        }
    };

    let active_theme = state.themes.get(&state.config.theme_id).clone();
    info!(
        data_root = %state.paths.root().display(),
        portable = state.paths.is_portable(),
        theme = %active_theme.id,
        instances = state.instances.len(),
        stores = state.stores.len(),
        accounts = state.accounts.len(),
        init_ms = start.elapsed().as_millis(),
        "XCVoxel core initialized"
    );

    gpui_kit::application().with_assets(XcVoxelAssets).run(move |cx| {
        gpui_kit::init(cx);
        state.palette = apply_theme(&active_theme, cx);

        let bounds = Bounds::centered(None, size(px(1280.0), px(820.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(960.0), px(620.0))),
            ..TitleBar::window_options()
        };

        let shell_state = state;
        gpui_kit::open_window(options, cx, move |window, cx| {
            info!(window_open_ms = start.elapsed().as_millis(), "XCVoxel GPUI window opened");
            cx.new(|cx| XcVoxelShell::new(shell_state, runtime, window, cx))
        })
        .detach_and_log_err(cx);

        if let Some(delay_ms) = smoke_exit_ms {
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_millis(delay_ms)).await;
                info!(total_ms = start.elapsed().as_millis(), "smoke test timer elapsed; exiting");
                cx.update(|cx| cx.quit());
            })
            .detach();
        }
    });
}
