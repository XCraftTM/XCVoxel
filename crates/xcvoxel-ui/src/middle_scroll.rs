//! Scrolling with the middle mouse button, as in browsers: the farther the mouse is away from where
//! the button was pressed, the faster.

use std::time::Instant;

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, CursorStyle, DispatchPhase, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, PlatformInput, Point, ScrollDelta, ScrollEvent, Subscription, Window,
    anchored, canvas, deferred, div, point,
};

use crate::components::{small_icon, u};

/// Nothing moves while the mouse is this close to where the button was pressed.
const DEAD_ZONE: f32 = 14.0;
const MARK_SIZE: f32 = 32.0;

struct Scrolling {
    /// Where the button was pressed. What is there scrolls.
    start: Point<Pixels>,
    mouse: Point<Pixels>,
    last_frame: Instant,
    _keys: Subscription,
}

/// Lies above everything else while something scrolls this way.
pub struct MiddleScroll {
    /// Where the button was pressed, until it is clear what that was meant for.
    pressed: Option<Point<Pixels>>,
    /// The button that is held down ended the scrolling. Its release means nothing else.
    is_ending: bool,
    scrolling: Option<Scrolling>,
    _window: Subscription,
}

/// Pixels per second, with the same feel as in Chrome.
fn speed(distance: f32) -> f32 {
    match distance.abs() {
        far if far > DEAD_ZONE => 0.008 * far.powf(2.2) * distance.signum(),
        _ => 0.0,
    }
}

/// Pixels per second in both directions.
fn way(start: Point<Pixels>, mouse: Point<Pixels>) -> Point<f32> {
    (start - mouse).map(|away| speed(f32::from(away)))
}

/// Turn the mouse wheel at a place. Returns whether something took it.
fn scroll(at: Point<Pixels>, by: Point<f32>, window: &mut Window, cx: &mut App) -> bool {
    let line = f32::from(window.line_height());
    let delta = ScrollDelta::Lines(point(by.x / line, by.y / line));
    let event = ScrollEvent { position: at, delta, ..ScrollEvent::default() };
    !window.dispatch_event(PlatformInput::Scroll(event), cx).propagate
}

impl MiddleScroll {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let _window = cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.stop(window, cx);
            }
        });
        Self { pressed: None, is_ending: false, scrolling: None, _window }
    }

    fn on_press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.is_ending = self.scrolling.is_some();
        if self.is_ending {
            cx.stop_propagation();
            self.stop(window, cx);
        } else {
            self.pressed = (event.button == MouseButton::Middle).then_some(event.position);
        }
    }

    fn on_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(scrolling) = &mut self.scrolling {
            scrolling.mouse = event.position;
        } else if event.pressed_button == Some(MouseButton::Middle)
            && self.pressed.is_some_and(|at| way(at, event.position) != Point::default())
        {
            self.start(event.position, window, cx);
        }
    }

    fn on_release(
        &mut self,
        event: &MouseUpEvent,
        phase: DispatchPhase,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if std::mem::take(&mut self.is_ending) {
            // Links would open now.
            cx.stop_propagation();
        } else if event.button == MouseButton::Middle {
            if self.scrolling.is_some() {
                self.stop(window, cx);
            } else if phase.bubble() {
                // No link took the click, so it scrolls until the next one.
                self.start(event.position, window, cx);
            }
        }
    }

    /// Begin where the button was pressed, if something can scroll up or down there.
    fn start(&mut self, mouse: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(start) = self.pressed.take() else {
            return;
        };
        let this = cx.entity();
        // The event of the mouse has to come to its end first.
        window.defer(cx, move |window, cx| {
            if !scroll(start, point(0.0, -0.1), window, cx)
                && !scroll(start, point(0.0, 0.1), window, cx)
            {
                return;
            }
            this.update(cx, |this, cx| {
                let entity = cx.entity();
                let _keys = cx.intercept_keystrokes(move |event, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                    }
                    entity.update(cx, |this, cx| this.stop(window, cx));
                });
                let last_frame = Instant::now();
                this.scrolling = Some(Scrolling { start, mouse, last_frame, _keys });
                cx.notify();
                Self::follow(window, cx);
            });
        });
    }

    /// Scroll a bit in every frame.
    fn follow(window: &mut Window, cx: &Context<Self>) {
        cx.on_next_frame(window, |this, window, cx| {
            let Some(scrolling) = &mut this.scrolling else {
                return;
            };
            let now = Instant::now();
            let seconds = now.duration_since(scrolling.last_frame).as_secs_f32().min(0.1);
            scrolling.last_frame = now;
            let start = scrolling.start;
            let way = way(start, scrolling.mouse).map(|speed| speed * seconds);
            window.defer(cx, move |window, cx| {
                // What scrolls in both directions only takes one of them at a time.
                if way.y != 0.0 {
                    scroll(start, point(0.0, way.y), window, cx);
                }
                if way.x != 0.0 {
                    // Lists that only go up and down would take this direction for theirs.
                    scroll(start, point(way.x, f32::MIN_POSITIVE), window, cx);
                }
            });
            Self::follow(window, cx);
        });
    }

    fn stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(scrolling) = self.scrolling.take() else {
            return;
        };
        cx.notify();
        // Until now, the window took the start for the place of the mouse.
        window.defer(cx, move |window, cx| {
            let moved = MouseMoveEvent { position: scrolling.mouse, ..MouseMoveEvent::default() };
            window.dispatch_event(PlatformInput::MouseMove(moved), cx);
        });
    }
}

impl Render for MiddleScroll {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let listen = move |window: &mut Window| {
            let (for_move, for_release) = (this.clone(), this.clone());
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if phase.capture() {
                    this.update(cx, |this, cx| this.on_press(event, window, cx));
                }
            });
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                if phase.capture() {
                    for_move.update(cx, |this, cx| this.on_move(event, window, cx));
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                for_release.update(cx, |this, cx| this.on_release(event, phase, window, cx));
            });
        };
        let theme = cx.theme();
        let cover = self.scrolling.as_ref().map(|scrolling| {
            let half = u(MARK_SIZE / 2.0).to_pixels(window.rem_size());
            let mark = h_flex()
                .size(u(MARK_SIZE))
                .justify_center()
                .rounded_full()
                .border_1()
                .border_color(theme.input)
                .bg(theme.popover)
                .text_color(theme.tab_foreground)
                .child(small_icon(IconName::ChevronsUpDown));
            let mark = anchored().position(scrolling.start - point(half, half)).child(mark);
            let cover = div()
                .absolute()
                .inset_0()
                .block_mouse_except_scroll()
                .cursor(CursorStyle::ResizeUpDown)
                .child(mark.snap_to_window());
            deferred(cover).with_priority(usize::MAX)
        });
        let listener = canvas(|_, _, _| {}, move |_, _, window, _| listen(window));
        div().absolute().inset_0().child(listener.absolute().size_0()).children(cover)
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::px;

    use super::*;

    #[test]
    fn it_gets_faster_with_the_distance_in_both_directions() {
        assert_eq!((speed(0.0), speed(DEAD_ZONE), speed(-DEAD_ZONE)), (0.0, 0.0, 0.0));
        assert!(speed(20.0) > 0.0 && speed(20.0) < 20.0);
        assert!(speed(200.0) > 4.0 * speed(100.0));
        assert_eq!(speed(-150.0), -speed(150.0));
        // Below the start, the content goes up.
        let start = point(px(50.0), px(50.0));
        let way = way(start, start + point(px(5.0), px(100.0)));
        assert!(way.x == 0.0 && way.y < 0.0);
    }
}
