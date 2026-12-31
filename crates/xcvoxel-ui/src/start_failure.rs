//! What the user sees when the launcher cannot start. Most of them have no console that would show
//! it.

use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Bounds, Context, QuitMode, SharedString, TitlebarOptions, Window, WindowBounds, WindowOptions,
    px, size,
};
use tracing::error;
use xcvoxel_app::{AppError, system_language};
use xcvoxel_core::{LauncherConfig, LauncherPaths, LocaleRegistry, ThemeRegistry, UiDensity};
use xcvoxel_db::DbError;

use crate::assets::register_fonts;
use crate::components::{button, hint, page_title, u};
use crate::theme_bridge::{XcPalette, apply_theme};

struct StartFailure {
    title: SharedString,
    message: SharedString,
    close: SharedString,
    palette: XcPalette,
}

impl Render for StartFailure {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        v_flex()
            .size_full()
            .bg(p.bg_base)
            .p(u(28.0))
            .gap(u(12.0))
            .child(page_title(self.title.clone(), p))
            .child(hint(self.message.clone(), p).flex_1())
            .child(h_flex().justify_end().child(
                button("close").primary().label(self.close.clone()).on_click(|_, _, cx| cx.quit()),
            ))
    }
}

fn language() -> Option<String> {
    let config = LauncherPaths::detect().ok()?.config_file();
    let saved = config.exists().then(|| LauncherConfig::load_or_default(&config).ok()).flatten();
    saved.map(|config| config.locale).or_else(system_language)
}

/// Show why the launcher did not start, until the user closes the window.
pub fn show(err: &AppError) {
    let locales = LocaleRegistry::load(None, &[]);
    let language = language().unwrap_or_default();
    let t = |key| SharedString::from(locales.text(&language, key).to_string());
    let (title, close) = (t("start.failed"), t("action.close"));
    let message = match err {
        AppError::Db(DbError::Newer) => t("start.newer_data"),
        err => err.to_string().into(),
    };
    let app = gpui_kit::application().with_quit_mode(QuitMode::LastWindowClosed);
    app.run(move |cx| {
        gpui_kit::init(cx);
        if let Err(err) = register_fonts(cx) {
            error!(%err, "failed to register bundled fonts");
        }
        let themes = ThemeRegistry::load(None, &[]);
        let theme = themes.get(&LauncherConfig::default().theme_id);
        let palette = apply_theme(theme, UiDensity::Default, cx);
        let bounds = Bounds::centered(None, size(px(560.0), px(280.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("XCVoxel".into()),
                ..TitlebarOptions::default()
            }),
            app_id: Some("xcvoxel".into()),
            ..WindowOptions::default()
        };
        let opened = gpui_kit::open_window(options, cx, move |_, cx| {
            cx.new(|_| StartFailure { title, message, close, palette })
        });
        cx.spawn(async move |cx| {
            if let Err(err) = opened.await {
                error!(%err, "could not open the window");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
        cx.activate(true);
    });
}
