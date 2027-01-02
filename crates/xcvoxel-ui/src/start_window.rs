//! Small window that shows how far the start of a game is. Shortcuts and the tray open it instead
//! of the whole launcher. It closes as soon as the game has its own window.

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, Context, Entity, FontWeight, Subscription, Window, WindowBounds, WindowOptions,
    div, size,
};
use tracing::error;
use xcvoxel_core::InstanceRecord;

use crate::components::{button, hint, icon_button, icon_plate, progress_bar, u};
use crate::main_window;
use crate::shell::XcVoxelShell;
use crate::state::{ActiveTask, NoticeKind};

const WIDTH: f32 = 420.0;
const HEIGHT: f32 = 150.0;

struct StartWindow {
    shell: Entity<XcVoxelShell>,
    inst: InstanceRecord,
    _shell_changed: Subscription,
}

/// Open the window. `shell` starts the game, or already did.
pub fn open(
    inst: InstanceRecord,
    cx: &mut App,
    shell: impl FnOnce(&mut Window, &mut App) -> Entity<XcVoxelShell> + 'static,
) {
    let scaled = |length| cx.theme().font_size * (length / 16.0);
    let bounds = Bounds::centered(None, size(scaled(WIDTH), scaled(HEIGHT)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        is_resizable: false,
        app_id: Some("xcvoxel".into()),
        ..TitleBar::window_options()
    };
    let opened = gpui_kit::open_window(options, cx, move |window, cx| {
        window.set_window_title(&inst.name);
        let shell = shell(window, cx);
        // The start goes on without the window.
        window.on_window_should_close(cx, |_, _| true);
        cx.new(|cx| StartWindow {
            _shell_changed: cx.observe_in(&shell, window, StartWindow::follow),
            shell,
            inst,
        })
    });
    cx.spawn(async move |cx| {
        if let Err(err) = opened.await {
            error!(%err, "could not open the window for the start of a game");
            cx.update(main_window::show);
        }
    })
    .detach();
}

impl StartWindow {
    fn follow(&mut self, shell: Entity<XcVoxelShell>, window: &mut Window, cx: &mut Context<Self>) {
        let run = shell.read(cx).state.run(&self.inst.id);
        if run.is_none_or(|run| run.has_window || !run.is_active()) {
            window.remove_window();
        }
        cx.notify();
    }
}

impl Render for StartWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = &self.shell.read(cx).state;
        let (p, id) = (state.palette, &self.inst.id);
        let stage = match state.run(id) {
            Some(run) if run.started_at.is_some() => state.t("stage.window"),
            Some(run) => state.stage_label(run.stage),
            None => "".into(),
        };
        let percent = state.launch_task(id).and_then(ActiveTask::percent);
        // The launcher's own window would show what is wrong, such as too little memory.
        let problem = state.notices.iter().rfind(|notice| notice.kind != NoticeKind::Success);
        let problem = problem.map(|notice| hint(notice.title.clone(), p).truncate());
        let close = icon_button("close", state.t("action.close"), IconName::X, p)
            .occlude()
            .on_click(|_, window, _| window.remove_window());
        let cancel = button("cancel").small().label(state.t("action.cancel")).on_click(
            cx.listener(|this, _, _, cx| {
                this.shell.update(cx, |shell, cx| shell.stop_instance(&this.inst.id, cx));
            }),
        );
        v_flex()
            .size_full()
            .bg(p.bg_base)
            .text_color(p.text_primary)
            .text_sm()
            .child(
                TitleBar::new().window_controls(false).h(u(36.0)).pr(u(4.0)).child(
                    h_flex()
                        .size_full()
                        .justify_end()
                        .when(!cfg!(target_os = "macos"), |bar| bar.child(close)),
                ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .px(u(20.0))
                    .pb(u(16.0))
                    .gap(u(16.0))
                    .child(icon_plate(&self.inst.icon_key, &self.inst.plate, 64.0, p))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(u(8.0))
                            .child(
                                h_flex()
                                    .gap(u(12.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .truncate()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(self.inst.name.clone()),
                                    )
                                    .child(cancel),
                            )
                            .child(progress_bar("start", percent).small())
                            .child(hint(stage, p).truncate())
                            .children(problem),
                    ),
            )
    }
}
