//! Moving through lists with the arrow keys.

use gpui_kit::{App, FocusHandle, KeyDownEvent, Window};

/// Lines that Page Up and Page Down skip.
const PAGE: usize = 8;

/// The entry of a list the arrow keys are at.
///
/// The list has the focus and not its entries, because those of long lists only exist while they
/// are visible.
pub struct ListKeys {
    pub focus: FocusHandle,
    at: Option<usize>,
}

/// What a key did in a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKey {
    /// This entry is the current one now.
    Moved(usize),
    /// Space or Enter on the current entry.
    Pressed(usize),
    /// Up from the first line, where a search field may be.
    Above,
}

impl ListKeys {
    pub fn new(cx: &App) -> Self {
        Self { focus: cx.focus_handle(), at: None }
    }

    /// The current entry, which is the first one until another was chosen.
    pub fn at(&self) -> usize {
        self.at.unwrap_or(0)
    }

    /// Go on from an entry that was clicked, or from the start.
    pub fn set(&mut self, at: Option<usize>) {
        self.at = at;
    }

    /// The entry to highlight: the current one, as long as somebody uses the keyboard. Call it
    /// whenever the list is drawn.
    pub fn highlighted(&mut self, window: &Window) -> Option<usize> {
        let shown = self.focus.is_focused(window) && window.last_input_was_keyboard();
        shown.then(|| *self.at.get_or_insert(0))
    }

    /// Handle a key for a list with `count` entries in lines of `columns`.
    pub fn press(
        &mut self,
        event: &KeyDownEvent,
        count: usize,
        columns: usize,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<ListKey> {
        let stroke = &event.keystroke;
        if count == 0 || stroke.modifiers.modified() {
            return None;
        }
        let key = stroke.key.as_str();
        if matches!(key, "space" | "enter") {
            // Buttons inside of an entry have their own use for these.
            let is_ours = self.focus.is_focused(window) && !event.is_held;
            return is_ours.then(|| ListKey::Pressed(self.at().min(count - 1)));
        }
        let to = match self.at {
            Some(at) => step(key, at.min(count - 1), count, columns)?,
            // The first press only shows where the keyboard starts.
            None => step(key, 0, count, columns)?.map(|to| if key == "end" { to } else { 0 }),
        };
        let Some(to) = to else {
            return Some(ListKey::Above);
        };
        self.at = Some(to);
        self.focus.focus(window, cx);
        Some(ListKey::Moved(to))
    }
}

/// Where a key leads from entry `at`. `None` for keys without a meaning, `Some(None)` for a way
/// out at the top.
fn step(key: &str, at: usize, count: usize, columns: usize) -> Option<Option<usize>> {
    let last = count - 1;
    let to = match key {
        "up" => return Some(at.checked_sub(columns)),
        // The last line may be shorter than the others.
        "down" if at / columns == last / columns => at,
        "down" => at + columns,
        "left" if columns > 1 => at.saturating_sub(1),
        "right" if columns > 1 => at + 1,
        "pageup" => at.saturating_sub(PAGE * columns),
        "pagedown" => at + PAGE * columns,
        "home" => 0,
        "end" => last,
        _ => return None,
    };
    Some(Some(to.min(last)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrows_move_through_rows_and_grids() {
        let to = |key, at, columns| step(key, at, 8, columns).expect("known key");
        assert_eq!((to("down", 0, 1), to("up", 1, 1)), (Some(1), Some(0)));
        assert_eq!((to("down", 7, 1), to("up", 0, 1)), (Some(7), None));
        assert_eq!((to("pagedown", 0, 1), to("home", 5, 1)), (Some(7), Some(0)));
        // Lines of three with two entries in the last one.
        assert_eq!((to("down", 1, 3), to("down", 5, 3)), (Some(4), Some(7)));
        assert_eq!((to("down", 6, 3), to("up", 2, 3)), (Some(6), None));
        assert_eq!((to("right", 2, 3), to("left", 3, 3)), (Some(3), Some(2)));
        // Left and right belong to somebody else in a plain list.
        assert_eq!((step("right", 0, 8, 1), step("a", 0, 8, 3)), (None, None));
    }
}
