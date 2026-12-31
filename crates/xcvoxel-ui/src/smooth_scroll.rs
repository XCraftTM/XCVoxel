//! The mouse wheel moves everything smoothly instead of in jumps.
//!
//! Each step of the wheel is caught before anything in the window sees it, and handed on in small
//! parts, one for each frame. So whatever can scroll does it this way, without knowing about it.

use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Global, Modifiers, Pixels, PlatformInput, Point, ScrollDelta, ScrollEvent, Window, canvas,
    point,
};

use crate::motion;

/// How fast it follows the wheel: half of the way takes 0.04 seconds, nearly all of it 0.2.
const SPEED: f32 = 17.0;
/// The last bit, in lines, goes at once.
const LAST: f32 = 0.03;

/// What the wheel was turned by and is not scrolled yet, in lines.
#[derive(Default)]
struct Wheel {
    left: Point<f32>,
    position: Point<Pixels>,
    modifiers: Modifiers,
    /// Set while something moves.
    last_frame: Option<Instant>,
    /// The event on its way is one of the small parts.
    is_sending: bool,
}

impl Global for Wheel {}

impl Wheel {
    fn turn(&mut self, lines: Point<f32>) {
        // Turning it back counts at once.
        let add = |left: f32, more: f32| if left * more < 0.0 { more } else { left + more };
        self.left = point(add(self.left.x, lines.x), add(self.left.y, lines.y));
    }

    /// Part of the way for a frame after this time.
    fn step(&mut self, time: Duration) -> Point<f32> {
        let is_last = self.left.x.abs().max(self.left.y.abs()) < LAST;
        let share = if is_last { 1.0 } else { 1.0 - (-SPEED * time.as_secs_f32()).exp() };
        let step = self.left.map(|left| left * share);
        self.left -= step;
        step
    }
}

/// Forget what is left to scroll. A window that closes meanwhile has no more frames for it, and the
/// next one would wait for them.
pub fn reset(cx: &mut App) {
    cx.set_global(Wheel::default());
}

/// Has to be painted before everything that scrolls.
pub fn smooth_wheel() -> impl IntoElement {
    let listen = |window: &mut Window| {
        window.on_mouse_event(|event: &ScrollEvent, phase, window, cx| {
            let ScrollDelta::Lines(lines) = event.delta else {
                return;
            };
            // Touchpads and wheels without steps send small parts themselves.
            let is_step = lines.x.abs().max(lines.y.abs()) >= 1.0;
            if !phase.capture() || !is_step || !motion::moves(cx) {
                return;
            }
            let wheel = cx.default_global::<Wheel>();
            if wheel.is_sending {
                return;
            }
            wheel.turn(lines);
            wheel.position = event.position;
            wheel.modifiers = event.modifiers;
            if wheel.last_frame.is_none() {
                wheel.last_frame = Some(Instant::now());
                follow(window);
            }
            cx.stop_propagation();
        });
    };
    canvas(|_, _, _| {}, move |_, _, window, _| listen(window)).absolute().size_0()
}

fn follow(window: &mut Window) {
    window.on_next_frame(|window, cx| {
        let wheel = cx.default_global::<Wheel>();
        let now = Instant::now();
        let time = wheel.last_frame.map_or(Duration::ZERO, |last| now - last);
        let step = wheel.step(time.min(Duration::from_millis(50)));
        let (position, modifiers) = (wheel.position, wheel.modifiers);
        // Plain `overflow_y_scroll()` containers (such as `PopupMenu`) apply the delta without
        // calling `stop_propagation()`, so do not abort the remaining wheel distance on propagate.
        let _ = scroll(position, step, modifiers, window, cx);
        let wheel = cx.default_global::<Wheel>();
        wheel.last_frame = (wheel.left != Point::default()).then_some(now);
        if wheel.last_frame.is_some() {
            follow(window);
        }
    });
}

/// Scroll whatever is at a place by this many lines, at once. Returns whether something took it.
pub fn scroll(
    position: Point<Pixels>,
    lines: Point<f32>,
    modifiers: Modifiers,
    window: &mut Window,
    cx: &mut App,
) -> bool {
    let delta = ScrollDelta::Lines(lines);
    let event = ScrollEvent { position, delta, modifiers, ..ScrollEvent::default() };
    cx.default_global::<Wheel>().is_sending = true;
    let is_taken = !window.dispatch_event(PlatformInput::Scroll(event), cx).propagate;
    cx.default_global::<Wheel>().is_sending = false;
    is_taken
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_steps_add_up_to_what_the_wheel_was_turned_by() {
        let mut wheel = Wheel::default();
        wheel.turn(point(0.0, -3.0));
        wheel.turn(point(0.0, -3.0));
        let frame = Duration::from_micros(16_667);
        let mut steps = Vec::new();
        while wheel.left.y != 0.0 {
            steps.push(wheel.step(frame).y);
        }
        assert!((steps.iter().sum::<f32>() + 6.0).abs() < 0.001);
        // Fast at first, and over soon.
        assert!(steps[0] < -1.0 && steps[0] < steps[1] && steps.len() < 24);
    }

    #[test]
    fn turning_the_wheel_back_does_not_wait_for_the_rest() {
        let mut wheel = Wheel::default();
        wheel.turn(point(0.0, -9.0));
        wheel.turn(point(0.0, 3.0));
        assert_eq!(wheel.left.y, 3.0);
    }
}
