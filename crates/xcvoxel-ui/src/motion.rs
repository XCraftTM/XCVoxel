//! Everything that moves. All of it is short and small: it shows where things come from, and nobody
//! has to wait for it. Nothing moves forever either, because the launcher often stays open next to
//! a game.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationElement, AnimationExt as _, AnyElement, App, BorderStyle, Bounds, Corners,
    Edges, Element, ElementId, Global, GlobalElementId, HitboxBehavior, Hsla, Img,
    InspectorElementId, LayoutId, MouseMoveEvent, Pixels, SharedString, SpringAnimation,
    SpringConfig, Styled, Window, canvas, fill, point, px, quad,
};
use xcvoxel_core::Motion;

use crate::web_image::PictureLoader;

/// How long something takes to appear.
const ENTER: Duration = Duration::from_millis(190);
/// Pause between one entry of a grid and the next, for the first ones.
const NEXT: Duration = Duration::from_millis(24);
const IN_TURN: u32 = 10;
/// Entries that are drawn later than this were scrolled to and are just there.
const FRESH: Duration = Duration::from_millis(440);
const GLIDE: Duration = Duration::from_millis(210);
const FADE: Duration = Duration::from_millis(160);

/// Quick, without swinging.
const SPRING: SpringConfig = SpringConfig::new(420.0, 38.0, 1.0);

struct Moving {
    level: Motion,
    /// Goes up with each page that is opened.
    page: usize,
    opened: Instant,
    /// Places of the selected entries, by group.
    places: HashMap<SharedString, Bounds<Pixels>>,
    glides: HashMap<SharedString, Glide>,
}

impl Default for Moving {
    fn default() -> Self {
        Self {
            level: Motion::Full,
            page: 0,
            opened: Instant::now(),
            places: HashMap::new(),
            glides: HashMap::new(),
        }
    }
}

impl Global for Moving {}

/// Follow the choice of the user.
pub fn set(level: Motion, cx: &mut App) {
    cx.default_global::<Moving>().level = level;
    // This also counts for everything the library moves.
    cx.set_reduce_motion(level == Motion::None);
}

fn moving(cx: &App) -> Option<&Moving> {
    cx.try_global::<Moving>()
}

/// Whether things change their place, and do not only fade.
pub fn moves(cx: &App) -> bool {
    moving(cx).is_none_or(|moving| moving.level == Motion::Full)
}

/// Another page is open.
pub fn page_opened(cx: &mut App) {
    let moving = cx.default_global::<Moving>();
    moving.page += 1;
    moving.opened = Instant::now();
}

/// Number of the open page.
pub fn page(cx: &App) -> usize {
    moving(cx).map_or(0, |moving| moving.page)
}

/// When the open page was opened.
pub fn opened(cx: &App) -> Instant {
    moving(cx).map_or_else(Instant::now, |moving| moving.opened)
}

fn ease_out(time: f32) -> f32 {
    1.0 - (1.0 - time).powi(3)
}

/// Let something appear while it moves to its place, from this many pixels to the right and below.
/// It has to be placed relative to its surroundings.
pub fn enter<E: Styled + IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
    (right, below): (f32, f32),
    cx: &App,
) -> AnimationElement<E> {
    let distance = if moves(cx) { 1.0 } else { 0.0 };
    element.with_animation(id, Animation::new(ENTER).with_easing(ease_out), move |el, shown| {
        let left = distance * (1.0 - shown);
        el.relative().left(px(right * left)).top(px(below * left)).opacity(shown)
    })
}

/// The same for a part of a page, unless it comes with the page itself.
pub fn enter_later<E: Styled + IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
    from: (f32, f32),
    cx: &App,
) -> AnyElement {
    let id = id.into();
    match opened(cx).elapsed() < FRESH {
        true => at_once(element, id).into_any_element(),
        false => enter(element, id, from, cx).into_any_element(),
    }
}

/// Has the same place among the elements as an animation, so that nothing inside starts over.
fn at_once<E: Styled + IntoElement + 'static>(element: E, id: ElementId) -> AnimationElement<E> {
    element.with_animation(id, Animation::new(Duration::from_nanos(1)), |el, _| el.relative())
}

/// Entries of a grid appear one after the other when their page opens, or whatever else they are
/// there `since`.
pub fn enter_in_turn<E: Styled + IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
    ix: usize,
    since: Instant,
    cx: &App,
) -> AnimationElement<E> {
    if since.elapsed() >= FRESH {
        return at_once(element, id.into());
    }
    let distance = if moves(cx) { 10.0 } else { 0.0 };
    let pause = NEXT * (ix as u32).min(IN_TURN);
    let total = pause + ENTER;
    let (share, start) =
        (ENTER.as_secs_f32() / total.as_secs_f32(), pause.as_secs_f32() / total.as_secs_f32());
    let easing = move |time: f32| ease_out(((time - start) / share).clamp(0.0, 1.0));
    element.with_animation(id, Animation::new(total).with_easing(easing), move |el, shown| {
        el.relative().top(px(distance * (1.0 - shown))).opacity(shown)
    })
}

/// Moves between two states, 0 and 1, whenever `on` changes.
pub fn switch_over<E: IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
    on: bool,
    cx: &App,
    look: impl FnOnce(E, f32) -> E + 'static,
) -> AnyElement {
    let target = if on { 1.0 } else { 0.0 };
    if !moves(cx) {
        return look(element, target).into_any_element();
    }
    let spring = SpringAnimation::new(SPRING).to(target);
    element.with_spring(id, spring, move |el, at: f32| look(el, at)).into_any_element()
}

// ---- Highlights -----------------------------------------------------------------------------

/// The way of a highlight from one entry to the next, stored relative to its group's origin so
/// scrolling or slight font-weight width changes do not cancel the glide.
struct Glide {
    group_height: Pixels,
    page: usize,
    from: Bounds<Pixels>,
    to: Bounds<Pixels>,
    since: Instant,
}

impl Glide {
    fn at(&self, now: Instant) -> (Bounds<Pixels>, bool) {
        let time = (now - self.since).as_secs_f32() / GLIDE.as_secs_f32();
        if time >= 1.0 {
            return (self.to, false);
        }
        let way = ease_out(time);
        let mix = |from: Pixels, to: Pixels| from + (to - from) * way;
        let (from, to) = (self.from, self.to);
        let place = Bounds {
            origin: point(mix(from.origin.x, to.origin.x), mix(from.origin.y, to.origin.y)),
            size: gpui_kit::size(
                mix(from.size.width, to.size.width),
                mix(from.size.height, to.size.height),
            ),
        };
        (place, true)
    }

    fn update(
        &mut self,
        group_height: Pixels,
        page: usize,
        local_to: Bounds<Pixels>,
        glides: bool,
        now: Instant,
    ) {
        if !glides || self.page != page || (self.group_height - group_height).abs() > px(4.0) {
            *self = Self { group_height, page, from: local_to, to: local_to, since: now - GLIDE };
        } else if self.to != local_to {
            let from = self.at(now).0;
            *self = Self { group_height, page, from, to: local_to, since: now };
        }
    }
}

/// Goes into the selected entry of a group with a [`highlight`].
pub fn selected(group: impl Into<SharedString>) -> impl IntoElement {
    let group = group.into();
    let tell = move |place: Bounds<Pixels>, _: &mut Window, cx: &mut App| {
        cx.default_global::<Moving>().places.insert(group, place);
    };
    // Entries have a border, which belongs to them.
    canvas(tell, |_, _, _, _| {}).absolute().inset(px(-1.0))
}

/// Background that glides to whichever entry of a group is [`selected`]. It has to be the first
/// child of what holds the entries. `stays` is for groups that are the same on every page.
pub fn highlight(
    group: impl Into<SharedString>,
    color: Hsla,
    corners: impl Into<Corners<Pixels>>,
    stays: bool,
) -> impl IntoElement {
    tab_highlight(group, color, gpui_kit::transparent_black(), corners, stays)
}

/// Gliding highlight with an optional 1px hairline border for segmented switches.
pub fn tab_highlight(
    group: impl Into<SharedString>,
    fill_color: Hsla,
    border_color: Hsla,
    corners: impl Into<Corners<Pixels>>,
    stays: bool,
) -> impl IntoElement {
    let (group, corners) = (group.into(), corners.into());
    let paint = move |bounds: Bounds<Pixels>, _: (), window: &mut Window, cx: &mut App| {
        let Some((place, is_moving)) = next_glide(&group, bounds, stays, cx) else {
            return;
        };
        if border_color.a > 0.0 {
            window.paint_quad(quad(
                place,
                corners,
                fill_color,
                Edges::all(px(1.0)),
                border_color,
                BorderStyle::Solid,
            ));
        } else {
            window.paint_quad(fill(place, fill_color).corner_radii(corners));
        }
        if is_moving {
            window.request_animation_frame();
        }
    };
    canvas(|_, _, _| {}, paint).absolute().inset_0()
}

/// Gliding 2px bottom indicator for open underline navigation tabs.
pub fn underline_highlight(
    group: impl Into<SharedString>,
    color: Hsla,
    stays: bool,
) -> impl IntoElement {
    let group = group.into();
    let paint = move |bounds: Bounds<Pixels>, _: (), window: &mut Window, cx: &mut App| {
        let Some((place, is_moving)) = next_glide(&group, bounds, stays, cx) else {
            return;
        };
        let bar_h = px(2.0);
        let bar = Bounds {
            origin: point(place.origin.x, place.origin.y + place.size.height - bar_h),
            size: gpui_kit::size(place.size.width, bar_h),
        };
        window.paint_quad(fill(bar, color).corner_radii(Corners::all(px(1.0))));
        if is_moving {
            window.request_animation_frame();
        }
    };
    canvas(|_, _, _| {}, paint).absolute().inset_0()
}

fn next_glide(
    group: &SharedString,
    bounds: Bounds<Pixels>,
    stays: bool,
    cx: &mut App,
) -> Option<(Bounds<Pixels>, bool)> {
    let now = Instant::now();
    let glides = moves(cx);
    let moving = cx.default_global::<Moving>();
    let page = if stays { 0 } else { moving.page };
    // Whoever is selected now has told its place before anything is painted.
    let Some(to) = moving.places.remove(group) else {
        moving.glides.remove(group);
        return None;
    };
    let local_to = Bounds { origin: to.origin - bounds.origin, size: to.size };
    let since = now - GLIDE;
    let there =
        Glide { group_height: bounds.size.height, page, from: local_to, to: local_to, since };
    let glide = moving.glides.entry(group.clone()).or_insert(there);
    glide.update(bounds.size.height, page, local_to, glides, now);
    let (local, is_moving) = glide.at(now);
    let place = Bounds { origin: bounds.origin + local.origin, size: local.size };
    Some((place, is_moving))
}

// ---- Under the mouse ------------------------------------------------------------------------

/// Rises a little while the mouse is over it.
pub struct Lift {
    id: ElementId,
    child: AnyElement,
}

pub fn lift(id: impl Into<ElementId>, child: impl IntoElement) -> Lift {
    Lift { id: id.into(), child: child.into_any_element() }
}

/// How far a [`Lift`] is, from 0 to 1.
#[derive(Clone, Copy)]
struct Height {
    at: f32,
    drawn: Instant,
    hovered: bool,
}

const LIFT: f32 = 4.0;

impl Element for Lift {
    type RequestLayoutState = ();
    type PrepaintState = gpui_kit::Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> gpui_kit::Hitbox {
        // The place it has at rest, or it would escape from the mouse at its lower edge.
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let moves = moves(cx);
        let id = id.expect("has an id");
        let at = window.with_element_state(id, |height: Option<Height>, window| {
            let now = Instant::now();
            let mut height = height.unwrap_or(Height { at: 0.0, drawn: now, hovered: false });
            let target = if height.hovered && moves { 1.0 } else { 0.0 };
            // A window that was not drawn for a while has only been standing still.
            let time = (now - height.drawn).min(Duration::from_millis(34)).as_secs_f32();
            height.at += (target - height.at) * (1.0 - (-time * 20.0).exp());
            if (target - height.at).abs() < 0.02 {
                height.at = target;
            } else {
                window.request_animation_frame();
            }
            height.drawn = now;
            (height.at, height)
        });
        let up = point(px(0.0), px(-LIFT * at));
        window.with_element_offset(up, |window| self.child.prepaint(window, cx));
        hitbox
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        hitbox: &mut gpui_kit::Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        let hovered = hitbox.is_hovered(window);
        let id = id.expect("has an id");
        window.with_element_state(id, |height: Option<Height>, window| {
            let mut height = height.expect("set before");
            if height.hovered != hovered {
                (height.hovered, height.drawn) = (hovered, Instant::now());
                window.request_animation_frame();
            }
            ((), height)
        });
        let (hitbox, view) = (hitbox.clone(), window.current_view());
        window.on_mouse_event(move |_: &MouseMoveEvent, _, window, cx| {
            if hitbox.is_hovered(window) != hovered {
                cx.notify(view);
            }
        });
        self.child.paint(window, cx);
    }
}

// ---- Pictures -------------------------------------------------------------------------------

/// Picture that fades in once it is loaded.
pub struct Arriving {
    picture: Option<Img>,
    load: PictureLoader,
}

pub fn arriving(picture: Img, load: PictureLoader) -> Arriving {
    Arriving { picture: Some(picture), load }
}

impl Element for Arriving {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, AnyElement) {
        let mut picture = self.picture.take().expect("drawn once");
        if let Some(Ok(loaded)) = (self.load)(window, cx)
            && !cx.reduce_motion()
        {
            let time = crate::web_image::shown_for(&loaded, cx).as_secs_f32() / FADE.as_secs_f32();
            if time < 1.0 {
                picture = picture.opacity(ease_out(time));
                window.request_animation_frame();
            }
        }
        let mut picture = picture.into_any_element();
        (picture.request_layout(window, cx), picture)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        picture: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        picture.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        picture: &mut AnyElement,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        picture.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::size;

    use super::*;

    #[test]
    fn highlights_start_where_they_were_and_end_at_the_entry() {
        let place = |left: f32, width: f32| {
            Bounds::new(point(px(left), px(0.0)), size(px(width), px(28.0)))
        };
        let since = Instant::now();
        let mut glide = Glide {
            group_height: px(38.0),
            page: 1,
            from: place(0.0, 60.0),
            to: place(0.0, 60.0),
            since: since - GLIDE,
        };
        // Switching to a wider tab starts gliding even if the outer container width shifts.
        glide.update(px(38.0), 1, place(100.0, 90.0), true, since);
        assert_eq!(glide.at(since), (place(0.0, 60.0), true));
        let (between, is_moving) = glide.at(since + GLIDE / 2);
        assert!(is_moving && between.origin.x > px(50.0) && between.origin.x < px(100.0));
        assert_eq!(glide.at(since + GLIDE), (place(100.0, 90.0), false));
    }

    #[test]
    fn everything_in_turn_is_there_before_it_counts_as_old() {
        assert!(NEXT * IN_TURN + ENTER <= FRESH);
    }
}
