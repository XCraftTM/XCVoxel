//! Moving entries of a list or grid with the mouse. The entry itself follows the pointer, and the
//! others glide aside right away to make room for it.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::panic::Location;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Bounds, Context, Div, DragMoveEvent, ElementId, Entity, GlobalElementId,
    InspectorElementId, LayoutId, Pixels, Point, SharedString, Size, Stateful, Window, div, px,
};

use crate::assets::UI_FONT;
use crate::theme_bridge::XcPalette;

const GLIDE: Duration = Duration::from_millis(180);
/// Taller entries are cut off below the pointer.
const TALLEST: f32 = 420.0;

/// Entries the user can bring into another order.
#[derive(Clone)]
pub struct Reorder(Rc<Shared>);

struct Shared {
    /// Tells lists on the same page apart.
    list: &'static str,
    /// The entry that is moved, and where the pointer holds it.
    moving: RefCell<Option<(SharedString, Point<Pixels>)>>,
    sizes: RefCell<HashMap<SharedString, Size<Pixels>>>,
    /// Where the gap for it is, if it is drawn.
    gap: Cell<Option<Bounds<Pixels>>>,
    /// Slot or area it was moved to last.
    over: RefCell<SharedString>,
    /// Whether the list was drawn since the last move. The places are out of date before that.
    ready: Cell<bool>,
    /// Goes up with every move, so entries can tell moves from scrolling.
    moves: Cell<usize>,
}

/// What the pointer carries.
struct Moved {
    list: &'static str,
    id: SharedString,
}

impl Reorder {
    pub fn new(list: &'static str) -> Self {
        Self(Rc::new(Shared {
            list,
            moving: RefCell::default(),
            sizes: RefCell::default(),
            gap: Cell::default(),
            over: RefCell::default(),
            ready: Cell::new(true),
            moves: Cell::new(0),
        }))
    }

    /// Surface around an entry, or around its top, with which it can be moved. `draw` draws the
    /// entry below the pointer.
    pub fn handle<V: 'static>(
        &self,
        id: impl Into<SharedString>,
        p: XcPalette,
        cx: &Context<V>,
        draw: impl Fn(&V, &mut Context<V>) -> AnyElement + 'static,
    ) -> Stateful<Div> {
        let (id, shared) = (id.into(), self.0.clone());
        let (view, draw, list) = (cx.entity(), Rc::new(draw), shared.list);
        let name = SharedString::from(format!("{list}-handle-{id}"));
        div().id(name).w_full().min_w_0().on_drag(Moved { list, id }, move |moved, grip, _, cx| {
            let size = shared.sizes.borrow().get(&moved.id).copied().unwrap_or_default();
            shared.moving.replace(Some((moved.id.clone(), grip)));
            shared.over.take();
            shared.gap.set(None);
            let ghost = Ghost { view: view.clone(), draw: draw.clone(), size, p };
            cx.new(|_| ghost)
        })
    }

    /// Place of an entry. `enter` puts the entry with the given id into this place.
    pub fn slot<V: 'static>(
        &self,
        id: impl Into<SharedString>,
        entry: AnyElement,
        p: XcPalette,
        cx: &Context<V>,
        enter: impl Fn(&mut V, &str, &mut Context<V>) + 'static,
    ) -> AnyElement {
        let (id, shared) = (id.into(), &self.0);
        let is_moved = shared.moving.borrow().as_ref().is_some_and(|(moved, _)| *moved == id);
        let is_gap = is_moved && cx.has_active_drag();
        // The user let go of it, so it lands here.
        let let_go = if is_moved && !is_gap { shared.moving.take() } else { None };
        let gap = || {
            let height = shared.sizes.borrow().get(&id).map_or(px(0.0), |size| size.height);
            div()
                .w_full()
                .h(height)
                .rounded(p.radius_md)
                .border_1()
                .border_dashed()
                .border_color(p.accent_aqua.alpha(0.4))
                .bg(p.accent_aqua.alpha(0.05))
                .into_any_element()
        };
        let glide = Glide {
            child: if is_gap { gap() } else { entry },
            shared: shared.clone(),
            id: id.clone(),
            is_gap,
            grip: let_go.map(|(_, grip)| grip).filter(|_| shared.gap.get().is_some()),
        };
        let own = id.clone();
        let is_over = move |shared: &Shared, moved: &str, pointer, place| {
            *moved != *own && is_passed(shared.gap.get(), pointer, place)
        };
        self.watch(id, cx, is_over, enter).child(glide).into_any_element()
    }

    /// Surface that is no entry itself, but takes one in when it is moved over it.
    pub fn area<V: 'static>(
        &self,
        id: impl Into<SharedString>,
        cx: &Context<V>,
        enter: impl Fn(&mut V, &str, &mut Context<V>) + 'static,
    ) -> Stateful<Div> {
        let id = id.into();
        let own = id.clone();
        self.watch(id, cx, move |shared, _, _, _| *shared.over.borrow() != own, enter)
    }

    fn watch<V: 'static>(
        &self,
        id: SharedString,
        cx: &Context<V>,
        is_over: impl Fn(&Shared, &str, Point<Pixels>, Bounds<Pixels>) -> bool + 'static,
        enter: impl Fn(&mut V, &str, &mut Context<V>) + 'static,
    ) -> Stateful<Div> {
        let shared = self.0.clone();
        let name = SharedString::from(format!("{}-{id}", shared.list));
        div().id(name).w_full().min_w_0().on_drag_move(cx.listener(
            move |view, event: &DragMoveEvent<Moved>, _, cx| {
                let (pointer, place) = (event.event.position, event.bounds);
                let moved = event.drag(cx);
                if moved.list != shared.list
                    || !shared.ready.get()
                    || !place.contains(&pointer)
                    || !is_over(&shared, &moved.id, pointer, place)
                {
                    return;
                }
                let moved = moved.id.clone();
                shared.ready.set(false);
                shared.gap.set(None);
                shared.over.replace(id.clone());
                shared.moves.set(shared.moves.get() + 1);
                enter(view, &moved, cx);
                cx.notify();
            },
        ))
    }
}

/// Whether the pointer is far enough into a place to move the gap there. A taller entry only
/// swaps once its middle is passed, or it would jump back and forth.
fn is_passed(gap: Option<Bounds<Pixels>>, pointer: Point<Pixels>, place: Bounds<Pixels>) -> bool {
    match gap {
        Some(gap) if place.size.height > gap.size.height => match gap.top() < place.top() {
            true => pointer.y > place.center().y,
            false => pointer.y < place.center().y,
        },
        _ => true,
    }
}

/// What `moved` has to go in front of to take the place of `target`. `None` is the end.
pub fn successor<'a>(
    order: impl IntoIterator<Item = &'a str>,
    moved: &str,
    target: &str,
) -> Option<&'a str> {
    let order: Vec<&str> = order.into_iter().collect();
    let place = |name: &str| order.iter().position(|one| *one == name);
    let to = place(target)?;
    match place(moved) {
        Some(from) if from < to => order.get(to + 1).copied(),
        _ => Some(order[to]),
    }
}

/// The moved entry below the pointer.
struct Ghost<V, D> {
    view: Entity<V>,
    draw: Rc<D>,
    size: Size<Pixels>,
    p: XcPalette,
}

impl<V: 'static, D: Fn(&V, &mut Context<V>) -> AnyElement + 'static> Render for Ghost<V, D> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let draw = self.draw.clone();
        let entry = self.view.update(cx, |view, cx| draw(view, cx));
        // It is drawn outside of the window's root, which sets the font otherwise.
        div()
            .font_family(UI_FONT)
            .text_sm()
            .text_color(self.p.text_primary)
            .w(self.size.width)
            .h(self.size.height.min(px(TALLEST)))
            .overflow_hidden()
            .rounded(self.p.radius_md)
            .bg(self.p.bg_elevated)
            .shadow_lg()
            .opacity(0.95)
            .child(entry)
    }
}

/// Moves its child to a new place instead of letting it jump there.
struct Glide {
    child: AnyElement,
    shared: Rc<Shared>,
    id: SharedString,
    is_gap: bool,
    /// Where the pointer held the entry, if it was let go just now.
    grip: Option<Point<Pixels>>,
}

/// Where an entry is, and where it comes from.
struct Place {
    origin: Point<Pixels>,
    moves: usize,
    from: Point<Pixels>,
    since: Option<Instant>,
}

impl Place {
    /// How far away from its place the entry is drawn.
    fn offset(&self, now: Instant) -> Point<Pixels> {
        let Some(since) = self.since else {
            return Point::default();
        };
        let left = 1.0 - (now - since).as_secs_f32() / GLIDE.as_secs_f32();
        self.from * left.clamp(0.0, 1.0).powi(3)
    }
}

impl Element for Glide {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some("glide".into())
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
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
    ) {
        self.shared.sizes.borrow_mut().insert(self.id.clone(), bounds.size);
        self.shared.ready.set(true);
        if self.is_gap {
            self.shared.gap.set(Some(bounds));
        }
        let (now, moves) = (Instant::now(), self.shared.moves.get());
        let let_go = self.grip.map(|grip| window.mouse_position() - grip);
        let calm = cx.reduce_motion();
        let offset = id.map_or_else(Point::default, |id| {
            window.with_element_state(id, |place: Option<Place>, window| {
                let start =
                    Place { origin: bounds.origin, moves, from: Point::default(), since: None };
                let mut place = place.unwrap_or(start);
                let drawn_at = match let_go {
                    Some(at) => Some(at),
                    None => (place.moves != moves).then(|| place.origin + place.offset(now)),
                };
                if let Some(at) = drawn_at.filter(|_| !calm) {
                    place.from = at - bounds.origin;
                    place.since = Some(now);
                }
                (place.origin, place.moves) = (bounds.origin, moves);
                let offset = place.offset(now);
                match offset == Point::default() {
                    true => place.since = None,
                    false => window.request_animation_frame(),
                }
                (offset, place)
            })
        });
        window.with_element_offset(offset, |window| self.child.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{point, size};

    use super::*;

    #[test]
    fn a_moved_entry_takes_the_place_of_another() {
        let order = ["a", "b", "c", "d"];
        assert_eq!(successor(order, "a", "b"), Some("c"));
        assert_eq!(successor(order, "a", "d"), None);
        assert_eq!(successor(order, "d", "b"), Some("b"));
        assert_eq!(successor(order, "from elsewhere", "b"), Some("b"));
        assert_eq!(successor(order, "a", "gone"), None);
    }

    #[test]
    fn tall_entries_do_not_jump_back_and_forth() {
        let place = |x: f32, y: f32, height: f32| {
            Bounds::new(point(px(x), px(y)), size(px(200.0), px(height)))
        };
        let pointer = |y: f32| point(px(50.0), px(y));
        // A short entry above a tall one.
        let (gap, tall) = (place(0.0, 0.0, 100.0), place(0.0, 120.0, 600.0));
        assert!(!is_passed(Some(gap), pointer(200.0), tall));
        assert!(is_passed(Some(gap), pointer(421.0), tall));
        // Now the tall one is on top. The pointer is still inside of it.
        let (tall, gap) = (place(0.0, 0.0, 600.0), place(0.0, 620.0, 100.0));
        assert!(!is_passed(Some(gap), pointer(421.0), tall));
        // Others swap right away.
        assert!(is_passed(Some(gap), pointer(730.0), place(0.0, 740.0, 100.0)));
    }
}
