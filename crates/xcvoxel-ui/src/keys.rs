//! Keyboard shortcuts for actions of the launcher. The user can change all of them.

use std::cell::RefCell;

use gpui_kit::component::kbd::Kbd;
use gpui_kit::{
    Action, App, KeyBinding, KeyBindingContextPredicate, Keystroke, NoAction, SharedString, actions,
};
use xcvoxel_core::LauncherConfig;

use crate::state::LauncherState;

/// Where they work: everywhere but in dialogs.
pub const KEY_CONTEXT: &str = "XcVoxel";

actions!(
    xcvoxel,
    [
        FocusSearch,
        OpenPalette,
        NewInstance,
        GoBack,
        GoForward,
        OpenLibrary,
        OpenDiscover,
        OpenSkins,
        OpenScreenshots,
        OpenDownloads,
        OpenSettings
    ]
);

pub struct Shortcut {
    /// Name in the configuration.
    pub id: &'static str,
    pub label: &'static str,
    keys: &'static str,
    keys_on_mac: &'static str,
    action: fn() -> Box<dyn Action>,
}

macro_rules! shortcut {
    ($id:literal, $label:literal, $keys:literal, $keys_on_mac:literal, $action:expr) => {
        Shortcut {
            id: $id,
            label: $label,
            keys: $keys,
            keys_on_mac: $keys_on_mac,
            action: || Box::new($action),
        }
    };
}

pub const SHORTCUTS: [Shortcut; 11] = [
    shortcut!("search", "keys.search", "ctrl-f", "cmd-f", FocusSearch),
    shortcut!("palette", "keys.palette", "ctrl-k", "cmd-k", OpenPalette),
    shortcut!("new_instance", "library.new_instance", "ctrl-n", "cmd-n", NewInstance),
    shortcut!("back", "nav.back", "alt-left", "cmd-[", GoBack),
    shortcut!("forward", "nav.forward", "alt-right", "cmd-]", GoForward),
    shortcut!("library", "nav.library", "ctrl-1", "cmd-1", OpenLibrary),
    shortcut!("discover", "nav.discover", "ctrl-2", "cmd-2", OpenDiscover),
    shortcut!("skins", "nav.skins", "ctrl-3", "cmd-3", OpenSkins),
    shortcut!("screenshots", "nav.screenshots", "ctrl-5", "cmd-5", OpenScreenshots),
    shortcut!("downloads", "nav.downloads", "ctrl-4", "cmd-4", OpenDownloads),
    shortcut!("settings", "nav.settings", "ctrl-,", "cmd-,", OpenSettings),
];

impl Shortcut {
    fn default_keys(&self) -> &'static str {
        if cfg!(target_os = "macos") { self.keys_on_mac } else { self.keys }
    }

    /// The keys for it, which are empty if the user wants none.
    pub fn keys<'a>(&self, config: &'a LauncherConfig) -> &'a str {
        config.keys.get(self.id).map_or(self.default_keys(), String::as_str)
    }

    pub fn is_changed(&self, config: &LauncherConfig) -> bool {
        config.keys.contains_key(self.id)
    }

    /// Use other keys, or its own again. Returns another shortcut that had them until now.
    pub fn set(&self, keys: Option<&str>, config: &mut LauncherConfig) -> Option<&'static Self> {
        let keys = keys.unwrap_or(self.default_keys());
        let other = SHORTCUTS
            .iter()
            .find(|other| other.id != self.id && !keys.is_empty() && other.keys(config) == keys);
        for (shortcut, keys) in [(Some(self), keys), (other, "")] {
            match shortcut {
                Some(shortcut) if shortcut.default_keys() == keys => {
                    config.keys.remove(shortcut.id);
                }
                Some(shortcut) => drop(config.keys.insert(shortcut.id.into(), keys.into())),
                None => {}
            }
        }
        other
    }
}

/// Make the shortcuts work. Call it again after they were changed.
pub fn bind(config: &LauncherConfig, cx: &mut App) {
    thread_local! {
        static BOUND: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }
    let wanted = SHORTCUTS.iter().map(|shortcut| (shortcut.keys(config), (shortcut.action)()));
    let wanted: Vec<_> = wanted.filter(|(keys, _)| !keys.is_empty()).collect();
    let now = wanted.iter().map(|(keys, _)| keys.to_string()).collect();
    let before = BOUND.replace(now);
    // Bindings cannot be removed, but later ones take their place.
    let none = before.iter().map(|keys| (keys.as_str(), Box::new(NoAction {}) as Box<dyn Action>));
    let context = KeyBindingContextPredicate::parse(KEY_CONTEXT).ok().map(Into::into);
    let bindings: Vec<_> = none
        .chain(wanted)
        // Whoever writes nonsense into the file gets no shortcut.
        .filter_map(|(keys, action)| {
            KeyBinding::load(keys, action, context.clone(), false, None, cx).ok()
        })
        .collect();
    cx.bind_keys(bindings);
}

/// Pressed keys as they are saved. `None` for those that somebody needs to type or to move
/// around.
pub fn usable(pressed: &Keystroke, cx: &App) -> Option<String> {
    let held = pressed.modifiers;
    let is_function_key =
        pressed.key.strip_prefix('f').is_some_and(|number| number.parse::<u8>().is_ok());
    let has_modifier = held.control || held.alt || held.platform;
    // Closes the window.
    let is_taken = held.alt && pressed.key == "f4";
    ((is_function_key || has_modifier) && !is_taken).then(|| pressed.unparse(cx.platform_info().os))
}

/// Keys as they are printed on the keyboard, such as "Strg+F".
pub fn label(keys: &str, state: &LauncherState, cx: &App) -> SharedString {
    let stroke = Keystroke::parse_with_os(keys, cx.platform_info().os).ok();
    let Some(stroke) = stroke.filter(|_| !keys.is_empty()) else {
        return state.t("keys.none");
    };
    let text = Kbd::format(&stroke);
    let part = |part: &str| match part {
        "Ctrl" => state.t("keys.ctrl"),
        "Shift" => state.t("keys.shift"),
        "Left" => "←".into(),
        "Right" => "→".into(),
        "Up" => "↑".into(),
        "Down" => "↓".into(),
        other => other.to_string().into(),
    };
    let parts: Vec<_> = text.split('+').map(part).collect();
    parts.join("+").into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shortcut(id: &str) -> &'static Shortcut {
        SHORTCUTS.iter().find(|shortcut| shortcut.id == id).expect("shortcut")
    }

    #[test]
    fn two_actions_never_share_their_keys() {
        let mut config = LauncherConfig::default();
        let (search, back) = (shortcut("search"), shortcut("back"));
        assert!(search.set(Some("ctrl-shift-x"), &mut config).is_none());
        assert_eq!(search.keys(&config), "ctrl-shift-x");

        // Another one takes them away.
        let robbed = back.set(Some("ctrl-shift-x"), &mut config).expect("taken");
        assert_eq!((robbed.id, search.keys(&config)), ("search", ""));
        // Its own keys are free, so it can have them back.
        assert!(search.set(None, &mut config).is_none() && !search.is_changed(&config));
        assert!(back.set(Some(""), &mut config).is_none());
        assert_eq!((back.keys(&config), config.keys.len()), ("", 1));

        for (ix, one) in SHORTCUTS.iter().enumerate() {
            let same = |other: &Shortcut| other.keys == one.keys || other.id == one.id;
            assert!(!SHORTCUTS[ix + 1..].iter().any(same), "{}", one.id);
        }
    }
}
