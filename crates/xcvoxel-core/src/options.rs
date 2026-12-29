//! How games are started and shown. The launcher has a value for everything. An instance follows
//! it and can have its own values for whole groups.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::model::JvmPreset;

macro_rules! option_groups {
    ($($group:ident $name:ident: $options:ty,)*) => {
        #[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(default)]
        pub struct GameOptions {
            $(pub $name: $options,)*
        }

        /// The groups an instance has on its own.
        #[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(default)]
        pub struct OwnOptions {
            $(#[serde(skip_serializing_if = "Option::is_none")]
            pub $name: Option<$options>,)*
        }

        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum OptionGroup {
            $($group,)*
        }

        impl OwnOptions {
            /// What applies to the instance.
            pub fn over(&self, launcher: &GameOptions) -> GameOptions {
                GameOptions {
                    $($name: self.$name.as_ref().unwrap_or(&launcher.$name).clone(),)*
                }
            }

            pub fn has(&self, group: OptionGroup) -> bool {
                match group {
                    $(OptionGroup::$group => self.$name.is_some(),)*
                }
            }

            /// Start with a copy of the launcher's values, or follow the launcher again.
            pub fn set_own(&mut self, group: OptionGroup, own: bool, launcher: &GameOptions) {
                match group {
                    $(OptionGroup::$group => {
                        self.$name = own.then(|| launcher.$name.clone());
                    })*
                }
            }

            /// Take over changed values, but only into groups the instance has on its own.
            pub fn store(&mut self, options: &GameOptions) {
                $(if let Some(own) = &mut self.$name {
                    own.clone_from(&options.$name);
                })*
            }
        }
    };
}

option_groups! {
    Java java: JavaOptions,
    Memory memory: MemoryOptions,
    Arguments arguments: ArgumentOptions,
    Window window: WindowOptions,
    Log log: LogOptions,
    Tweaks tweaks: TweakOptions,
    Commands commands: LaunchCommands,
    Linux linux: LinuxOptions,
    Env env: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct JavaOptions {
    /// Only for instances. `None` uses what fits the Minecraft version.
    pub path: Option<PathBuf>,
    /// Start the game even if the chosen Java does not fit it.
    pub any_version: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MemoryOptions {
    pub min_mb: u32,
    pub max_mb: u32,
    /// Say so when less memory is free than the game may use.
    pub warn: bool,
}

impl MemoryOptions {
    pub fn up_to(max_mb: u32) -> Self {
        let usual = Self::default();
        Self { min_mb: usual.min_mb.min(max_mb), max_mb, ..usual }
    }
}

impl Default for MemoryOptions {
    fn default() -> Self {
        Self { min_mb: 512, max_mb: 4096, warn: true }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArgumentOptions {
    pub preset: JvmPreset,
    /// More arguments for Java, as typed by the user.
    pub java: String,
    /// The same for the game.
    pub game: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowMode {
    #[default]
    Windowed,
    /// Only possible on Windows.
    Maximized,
    Fullscreen,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowOptions {
    pub mode: WindowMode,
    /// `None` leaves the size to the game.
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Close the launcher's window when the game opens its own.
    pub hide_launcher: bool,
    /// End the launcher together with the game.
    pub quit_launcher: bool,
}

pub const DEFAULT_LOG_MAX_LINES: usize = 100_000;

fn default_log_max_lines() -> usize {
    DEFAULT_LOG_MAX_LINES
}

/// When the page with the game's log opens and closes by itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LogOptions {
    pub open_on_start: bool,
    pub open_on_crash: bool,
    pub close_on_quit: bool,
    /// Maximum number of lines kept in memory for a running game (`0` = unlimited).
    #[serde(default = "default_log_max_lines")]
    pub max_lines: usize,
}

impl Default for LogOptions {
    fn default() -> Self {
        Self {
            open_on_start: false,
            open_on_crash: true,
            close_on_quit: false,
            max_lines: DEFAULT_LOG_MAX_LINES,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TweakOptions {
    /// Repair skins, sounds and servers of versions whose addresses are gone.
    pub old_versions: bool,
    /// Libraries to use instead of those Minecraft comes with.
    pub glfw: Option<PathBuf>,
    pub openal: Option<PathBuf>,
    pub sdl: Option<PathBuf>,
}

/// Commands around the game process. Empty means none.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LaunchCommands {
    pub pre_launch: String,
    /// Program the game is started through, for example a profiler.
    pub wrapper: String,
    pub post_exit: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LinuxOptions {
    pub gamemode: bool,
    pub mangohud: bool,
    /// Render on the dedicated GPU of hybrid laptops.
    pub dedicated_gpu: bool,
    pub native_wayland: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instances_follow_the_launcher_group_by_group() {
        let mut launcher =
            GameOptions { memory: MemoryOptions::up_to(8192), ..GameOptions::default() };
        let mut own = OwnOptions::default();
        own.set_own(OptionGroup::Window, true, &launcher);
        assert!(own.has(OptionGroup::Window) && !own.has(OptionGroup::Memory));

        let mut options = own.over(&launcher);
        assert_eq!(options.memory.max_mb, 8192);
        options.window.width = Some(1280);
        options.memory.max_mb = 1;
        own.store(&options);
        launcher.memory.max_mb = 2048;
        let options = own.over(&launcher);
        assert_eq!((options.window.width, options.memory.max_mb), (Some(1280), 2048));

        own.set_own(OptionGroup::Window, false, &launcher);
        assert_eq!(own, OwnOptions::default());
    }

    #[test]
    fn log_max_lines_preserves_unlimited_and_defaults_old_configs() {
        let old: LogOptions = toml::from_str("open_on_start = true\n").expect("old");
        assert_eq!(old.max_lines, DEFAULT_LOG_MAX_LINES);
        let unlimited = LogOptions { max_lines: 0, ..LogOptions::default() };
        let raw = toml::to_string(&unlimited).expect("serialize");
        let parsed: LogOptions = toml::from_str(&raw).expect("parse");
        assert_eq!(parsed.max_lines, 0);
    }
}
