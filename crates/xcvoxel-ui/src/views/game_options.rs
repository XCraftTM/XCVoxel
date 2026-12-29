//! Options of games: the launcher's, which apply to all of them, and those an instance has on
//! its own.

use std::collections::BTreeMap;
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::ButtonVariants as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Entity, FontWeight, SharedString, Subscription, Window, div};
use xcvoxel_core::{
    GameOptions, JvmPreset, LinuxOptions, McVersion, OptionGroup, OwnOptions, PlaytimeConfig,
    WindowMode,
};
use xcvoxel_java::probe_java_executable;

use crate::backend;
use crate::components::{
    Disableable as _, NeedsInternet as _, button, card, card_row, choice, hint, icon_button,
    section_title, segmented, setting_row, small_icon, switch, u,
};
use crate::dialogs::pick_files;
use crate::shell::XcVoxelShell;
use crate::state::{LauncherState, NoticeKind, Page, SettingsSection};

const MEMORY_MAX_GB: f32 = 32.0;

const PRESETS: [(JvmPreset, &str); 4] = [
    (JvmPreset::GenerationalZgc, "preset.zgc"),
    (JvmPreset::G1GcBalanced, "preset.g1"),
    (JvmPreset::LowRam, "preset.low_ram"),
    (JvmPreset::Manual, "preset.manual"),
];

/// Versions of Java and what they are needed for.
const JAVA_VERSIONS: [(u32, &str); 4] = [
    (25, "settings.java_for_25"),
    (21, "settings.java_for_21"),
    (17, "settings.java_for_17"),
    (8, "settings.java_for_8"),
];

/// What commands can use, and what it stands for.
const VARIABLES: [(&str, &str); 7] = [
    ("$INST_NAME", "options.var_name"),
    ("$INST_ID", "options.var_id"),
    ("$INST_DIR", "options.var_dir"),
    ("$INST_MC_DIR", "options.var_game_dir"),
    ("$INST_MC_VER", "options.var_version"),
    ("$INST_JAVA", "options.var_java"),
    ("$INST_JAVA_ARGS", "options.var_java_args"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameSection {
    Game,
    Java,
    Advanced,
}

type Flag = fn(&mut GameOptions) -> &mut bool;
type Library = fn(&mut GameOptions) -> &mut Option<PathBuf>;

struct Fields {
    java_args: Entity<InputState>,
    game_args: Entity<InputState>,
    width: Entity<InputState>,
    height: Entity<InputState>,
    pre_launch: Entity<InputState>,
    wrapper: Entity<InputState>,
    post_exit: Entity<InputState>,
}

impl Fields {
    /// All fields with the text that belongs into them.
    fn texts<'a>(&'a self, options: &GameOptions) -> [(&'a Entity<InputState>, String); 7] {
        let length = |length: Option<u32>| length.map(|n| n.to_string()).unwrap_or_default();
        [
            (&self.java_args, options.arguments.java.clone()),
            (&self.game_args, options.arguments.game.clone()),
            (&self.width, length(options.window.width)),
            (&self.height, length(options.window.height)),
            (&self.pre_launch, options.commands.pre_launch.clone()),
            (&self.wrapper, options.commands.wrapper.clone()),
            (&self.post_exit, options.commands.post_exit.clone()),
        ]
    }
}

/// Row of the table with environment variables.
struct Variable {
    name: Entity<InputState>,
    value: Entity<InputState>,
    _subscriptions: [Subscription; 2],
}

pub struct GameOptionsView {
    shell: Entity<XcVoxelShell>,
    /// `None` for the launcher's options.
    instance: Option<String>,
    section: GameSection,
    /// What applies at the moment.
    options: GameOptions,
    own: OwnOptions,
    /// State of the files `own` was read from.
    seen: Option<u64>,
    memory: Entity<SliderState>,
    fields: Fields,
    variables: Vec<Variable>,
    _subscriptions: Vec<Subscription>,
}

impl GameOptionsView {
    pub fn new(
        shell: Entity<XcVoxelShell>,
        automatic: SharedString,
        instance: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut input = |placeholder: SharedString| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        let fields = Fields {
            java_args: input("".into()),
            game_args: input("".into()),
            width: input(automatic.clone()),
            height: input(automatic),
            pre_launch: input("".into()),
            wrapper: input("".into()),
            post_exit: input("".into()),
        };
        let memory = cx.new(|_| {
            let slider = SliderState::new().min(0.5).max(MEMORY_MAX_GB).step(0.5);
            slider.default_value(0.5..4.0)
        });
        let mut subscriptions = vec![cx.subscribe(&memory, |this, _, event, cx| {
            if let SliderEvent::Release(value) = event {
                let megabytes = |gigabytes: f32| (gigabytes * 1024.0).round() as u32;
                let (min, max) = (megabytes(value.start()), megabytes(value.end()));
                this.change(
                    |options| (options.memory.min_mb, options.memory.max_mb) = (min, max),
                    cx,
                );
            }
            cx.notify();
        })];
        for (field, _) in fields.texts(&GameOptions::default()) {
            subscriptions.push(cx.subscribe(field, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.save_fields(cx);
                }
            }));
        }
        // The options are read when the view is shown.
        Self {
            shell,
            instance,
            section: GameSection::Game,
            options: GameOptions::default(),
            own: OwnOptions::default(),
            seen: None,
            memory,
            fields,
            variables: Vec::new(),
            _subscriptions: subscriptions,
        }
    }

    pub fn show(&mut self, section: GameSection) {
        self.section = section;
    }

    // ---- Data -------------------------------------------------------------------------------

    fn read_own(&self, state: &LauncherState, cx: &Context<Self>) -> OwnOptions {
        let inst = self.instance.as_ref().and_then(|id| state.instance(id));
        let settings = inst.and_then(|inst| backend::launcher(cx).settings(inst).ok());
        settings.unwrap_or_default().game
    }

    /// Take over changes that were made elsewhere.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        let revision = Some(state.files_revision);
        let own = match self.instance.is_some() && self.seen != revision {
            true => self.read_own(state, cx),
            false => self.own.clone(),
        };
        let options = own.over(&state.config.game);
        (self.own, self.seen) = (own, revision);
        if options != self.options {
            self.fill(options, window, cx);
        }
    }

    /// Show these options in the controls that have a state of their own.
    fn fill(&mut self, options: GameOptions, window: &mut Window, cx: &mut Context<Self>) {
        // First, so the fields have nothing new to save when they change.
        self.options = options;
        for (field, text) in self.fields.texts(&self.options) {
            if field.read(cx).value().trim() != text {
                field.update(cx, |field, cx| field.set_value(text, window, cx));
            }
        }
        let gigabytes = |megabytes: u32| megabytes as f32 / 1024.0;
        let memory = &self.options.memory;
        let range = gigabytes(memory.min_mb)..gigabytes(memory.max_mb);
        self.memory.update(cx, |slider, cx| slider.set_value(range, window, cx));
        if self.typed_variables(cx) != self.options.env {
            let env = self.options.env.clone();
            self.variables = env
                .into_iter()
                .map(|(name, value)| Self::variable(name, value, window, cx))
                .collect();
        }
    }

    fn change(&mut self, edit: impl FnOnce(&mut GameOptions), cx: &mut Context<Self>) {
        let mut options = self.options.clone();
        edit(&mut options);
        if options == self.options {
            return;
        }
        self.options = options;
        self.save(cx);
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let options = self.options.clone();
        self.own.store(&options);
        let (instance, own) = (self.instance.clone(), self.own.clone());
        self.shell.update(cx, |shell, _| match &instance {
            Some(id) => shell.state.edit_settings(id, |settings| settings.game = own),
            None => {
                shell.state.config.game = options;
                shell.state.save_config();
            }
        });
        cx.notify();
    }

    /// Give the instance its own values, or let it follow the launcher again.
    fn set_own(&mut self, group: OptionGroup, own: bool, cx: &mut Context<Self>) {
        let launcher = self.shell.read(cx).state.config.game.clone();
        self.own.set_own(group, own, &launcher);
        let (instance, own) = (self.instance.clone(), self.own.clone());
        self.shell.update(cx, |shell, _| {
            if let Some(id) = &instance {
                shell.state.edit_settings(id, |settings| settings.game = own);
            }
        });
        cx.notify();
    }

    fn save_fields(&mut self, cx: &mut Context<Self>) {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        let length = |input| text(input).parse::<u32>().ok().filter(|length| *length > 0);
        let fields = &self.fields;
        let mut options = self.options.clone();
        options.arguments.java = text(&fields.java_args);
        options.arguments.game = text(&fields.game_args);
        options.window.width = length(&fields.width);
        options.window.height = length(&fields.height);
        options.commands.pre_launch = text(&fields.pre_launch);
        options.commands.wrapper = text(&fields.wrapper);
        options.commands.post_exit = text(&fields.post_exit);
        self.change(|old| *old = options, cx);
    }

    fn variable(
        name: String,
        value: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Variable {
        let [name, value] = [(name, "NAME"), (value, "")].map(|(text, placeholder)| {
            cx.new(|cx| InputState::new(window, cx).default_value(text).placeholder(placeholder))
        });
        let _subscriptions = [&name, &value].map(|input| {
            cx.subscribe(input, |this: &mut Self, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.save_variables(cx);
                }
            })
        });
        Variable { name, value, _subscriptions }
    }

    fn typed_variables(&self, cx: &Context<Self>) -> BTreeMap<String, String> {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        let typed = self.variables.iter().map(|one| (text(&one.name), text(&one.value)));
        // These would make every start of the game fail.
        typed.filter(|(name, _)| !name.is_empty() && !name.contains(['=', '\0'])).collect()
    }

    fn save_variables(&mut self, cx: &mut Context<Self>) {
        let env = self.typed_variables(cx);
        self.change(|options| options.env = env, cx);
    }

    // ---- Java -------------------------------------------------------------------------------

    /// Let the user pick the file of a Java and check that it works.
    fn pick_java(
        &self,
        window: &Window,
        cx: &Context<Self>,
        done: impl FnOnce(&mut Self, PathBuf, &mut Context<Self>) + 'static,
    ) {
        let this = cx.entity();
        pick_files(false, window, cx, move |mut paths, _, cx| {
            let Some(path) = paths.pop() else {
                return;
            };
            this.update(cx, |_, cx| {
                let check = move |_| probe_java_executable(&path, false);
                backend::run_blocking(cx, check, |this: &mut Self, java, cx| match java {
                    Some(java) => done(this, java.path, cx),
                    None => this.shell.update(cx, |shell, cx| {
                        let title = shell.state.t("instance.not_java");
                        shell.state.notify(NoticeKind::Error, title, None);
                        cx.notify();
                    }),
                })
                .detach();
            });
        });
    }

    /// Start Java with these options and tell what it says.
    fn test_java(&self, java: PathBuf, cx: &mut Context<Self>) {
        let (launcher, options) = (backend::launcher(cx), self.options.clone());
        let work = async move { launcher.test_java(java, &options).await };
        backend::run(cx, work, |this: &mut Self, result, cx| {
            this.shell.update(cx, |shell, cx| {
                let state = &mut shell.state;
                let (kind, title, text) = match result {
                    Ok(text) => (NoticeKind::Success, "options.java_works", text),
                    Err(err) => (NoticeKind::Error, "options.java_fails", err.to_string()),
                };
                let title = state.t(title);
                state.notify(kind, title, Some(text));
                cx.notify();
            });
        })
        .detach();
    }

    /// Choice between all versions of Java on this computer. `needed` come first.
    fn java_choice(
        &self,
        id: impl Into<gpui_kit::ElementId>,
        needed: u32,
        current: Option<PathBuf>,
        state: &LauncherState,
        cx: &Context<Self>,
        set: fn(&mut Self, u32, Option<PathBuf>, &mut Context<Self>),
    ) -> impl IntoElement {
        let mut javas: Vec<(PathBuf, SharedString)> = Vec::new();
        let (fitting, others): (Vec<_>, Vec<_>) =
            state.java_installations.iter().partition(|java| java.major == needed);
        for java in fitting.into_iter().chain(others) {
            let name = format!("Java {} ({}, {})", java.major, java.version_string, java.vendor);
            javas.push((java.path.clone(), name.into()));
        }
        if let Some(own) = current.as_ref().filter(|own| javas.iter().all(|(path, _)| path != *own))
        {
            javas.push((own.clone(), own.display().to_string().into()));
        }
        let selected = match &current {
            None => Some(0),
            Some(own) => javas.iter().position(|(path, _)| path == own).map(|ix| ix + 1),
        };
        let automatic = state.tf("options.java_auto", &[("n", &needed.to_string())]);
        let mut options = vec![automatic];
        options.extend(javas.iter().map(|(_, name)| name.clone()));
        options.push(state.t("instance.java_pick"));
        let this = cx.entity();
        choice(id, options, selected, "", move |ix, window, cx| {
            this.update(cx, |this, cx| {
                if ix > javas.len() {
                    this.pick_java(window, cx, move |this, path, cx| {
                        set(this, needed, Some(path), cx);
                    });
                    return;
                }
                set(this, needed, ix.checked_sub(1).map(|ix| javas[ix].0.clone()), cx);
            });
        })
    }

    // ---- Interface --------------------------------------------------------------------------

    /// The options of a group. Instances only show them once they have their own.
    fn group(
        &self,
        group: OptionGroup,
        title: &'static str,
        rows: Vec<AnyElement>,
        state: &LauncherState,
        cx: &Context<Self>,
    ) -> AnyElement {
        let p = state.palette;
        if self.instance.is_none() {
            return titled(title, rows, state);
        }
        let own = self.own.has(group);
        let explanation = state.t(if own { "options.own" } else { "options.follows" });
        let switch = switch(title)
            .accessibility_label(state.t(title))
            .checked(own)
            .on_click(cx.listener(move |this, own: &bool, _, cx| this.set_own(group, *own, cx)));
        card(p)
            .child(setting_row(state.t(title), Some(explanation), switch, p))
            .when(own, |card| card.children(rows))
            .into_any_element()
    }

    fn flag(
        &self,
        title: &'static str,
        explanation: Option<&str>,
        field: Flag,
        state: &LauncherState,
        cx: &Context<Self>,
    ) -> AnyElement {
        let on = *field(&mut self.options.clone());
        let switch = switch(title).accessibility_label(state.t(title)).checked(on).on_click(
            cx.listener(move |this, on: &bool, _, cx| {
                this.change(|options| *field(options) = *on, cx);
            }),
        );
        let explanation = explanation.map(|key| state.t(key));
        setting_row(state.t(title), explanation, switch, state.palette).into_any_element()
    }

    /// Field across the whole card, because arguments and commands get long.
    fn text(
        &self,
        title: &str,
        explanation: &str,
        input: &Entity<InputState>,
        state: &LauncherState,
    ) -> AnyElement {
        let p = state.palette;
        let title = state.t(title);
        let texts = v_flex().gap(u(2.0)).child(title.clone()).child(hint(state.t(explanation), p));
        let field = Input::new(input).aria_label(title);
        let field = v_flex().w_full().gap(u(8.0)).child(texts).child(field);
        card_row(p).child(field).into_any_element()
    }

    fn window_group(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        let mut modes = vec![
            (WindowMode::Windowed, "options.windowed"),
            (WindowMode::Maximized, "options.maximized"),
            (WindowMode::Fullscreen, "options.fullscreen"),
        ];
        // Other systems do not let the launcher change windows of the game.
        modes.retain(|(mode, _)| cfg!(windows) || *mode != WindowMode::Maximized);
        let labels = modes.iter().map(|(_, key)| state.t(key));
        let selected = modes.iter().position(|(mode, _)| *mode == self.options.window.mode);
        let this = cx.entity();
        let choices = modes.clone();
        let mode = segmented("window-mode", labels, selected, p, move |ix, _, cx| {
            let mode = choices[*ix].0;
            this.update(cx, |this, cx| this.change(|options| options.window.mode = mode, cx));
        });
        let field = |input, label: &str| {
            div().w(u(110.0)).child(Input::new(input).aria_label(state.t(label)))
        };
        let size = h_flex()
            .gap(u(8.0))
            .child(field(&self.fields.width, "settings.window_width"))
            .child(div().text_color(p.text_muted).child("×"))
            .child(field(&self.fields.height, "settings.window_height"));
        let mut rows =
            vec![setting_row(state.t("options.window_mode"), None, mode, p).into_any_element()];
        if self.options.window.mode == WindowMode::Windowed {
            let explanation = Some(state.t("settings.window_size_hint"));
            let row = setting_row(state.t("settings.window_size"), explanation, size, p);
            rows.push(row.into_any_element());
        }
        rows.push(self.flag(
            "options.hide_launcher",
            Some("options.hide_launcher_hint"),
            |options| &mut options.window.hide_launcher,
            state,
            cx,
        ));
        rows.push(self.flag(
            "options.quit_launcher",
            None,
            |options| &mut options.window.quit_launcher,
            state,
            cx,
        ));
        self.group(OptionGroup::Window, "options.window", rows, state, cx)
    }

    fn log_group(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        const LIMITS: [(usize, Option<&str>); 4] = [
            (10_000, None),
            (50_000, None),
            (100_000, None),
            (0, Some("options.log_max_unlimited")),
        ];
        let flags: [(&'static str, Flag); 3] = [
            ("options.log_on_start", |options| &mut options.log.open_on_start),
            ("options.log_on_crash", |options| &mut options.log.open_on_crash),
            ("options.log_close", |options| &mut options.log.close_on_quit),
        ];
        let mut rows: Vec<AnyElement> =
            flags.map(|(title, field)| self.flag(title, None, field, state, cx)).into();
        let current = self.options.log.max_lines;
        let labels: Vec<SharedString> = LIMITS
            .iter()
            .map(|(n, key)| match key {
                Some(key) => state.t(key),
                None => format!("{n}").into(),
            })
            .collect();
        let selected = LIMITS.iter().position(|(n, _)| *n == current);
        let this = cx.entity();
        let limit_picker = choice("log-max-lines", labels, selected, "", move |ix, _, cx| {
            let max_lines = LIMITS[ix].0;
            this.update(cx, |this, cx| {
                this.change(|options| options.log.max_lines = max_lines, cx);
            });
        });
        rows.push(
            setting_row(
                state.t("options.log_max_lines"),
                Some(state.t("options.log_max_lines_hint")),
                limit_picker,
                state.palette,
            )
            .into_any_element(),
        );
        self.group(OptionGroup::Log, "options.log", rows, state, cx)
    }

    /// What only the launcher as a whole can decide.
    fn playtime_group(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        type Flag = fn(&mut PlaytimeConfig) -> &mut bool;
        let flags: [(&'static str, Flag); 4] = [
            ("options.time_record", |config| &mut config.record),
            ("options.time_show", |config| &mut config.show),
            ("options.time_total", |config| &mut config.show_total),
            ("options.time_hours", |config| &mut config.in_hours),
        ];
        let rows = flags.map(|(title, field)| {
            let on = *field(&mut state.config.playtime.clone());
            let switch = switch(title).accessibility_label(state.t(title)).checked(on).on_click(
                cx.listener(move |this, on: &bool, _, cx| {
                    this.shell.update(cx, |shell, cx| {
                        *field(&mut shell.state.config.playtime) = *on;
                        shell.state.save_config();
                        cx.notify();
                    });
                }),
            );
            setting_row(state.t(title), None, switch, state.palette).into_any_element()
        });
        titled("options.time", rows.into(), state)
    }

    fn java_group(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        let any_version = self.flag(
            "options.java_any",
            Some("options.java_any_hint"),
            |options| &mut options.java.any_version,
            state,
            cx,
        );
        let inst = self.instance.as_ref().and_then(|id| state.instance(id));
        let Some(inst) = inst else {
            let rows = JAVA_VERSIONS.map(|(major, usage)| {
                let current = state.config.java_paths.get(&major.to_string()).cloned();
                let choice = self.java_choice(
                    ("java-for", major),
                    major,
                    current,
                    state,
                    cx,
                    |this, major, path, cx| {
                        this.shell.update(cx, |shell, cx| {
                            let paths = &mut shell.state.config.java_paths;
                            match path {
                                Some(path) => paths.insert(major.to_string(), path),
                                None => paths.remove(&major.to_string()),
                            };
                            shell.state.save_config();
                            cx.notify();
                        });
                    },
                );
                let is_there = state.java_installations.iter().any(|java| java.major == major);
                let installing = state.is_installing_java(major);
                let install = (!is_there).then(|| {
                    button(("install-java", major))
                        .icon(small_icon(IconName::Download))
                        .label(state.t("action.install"))
                        .needs_internet(state)
                        .loading(installing)
                        .disabled(installing)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.shell.update(cx, |shell, cx| {
                                shell.install_java(major, window, cx);
                            });
                        }))
                });
                let control = h_flex().gap(u(8.0)).children(install).child(choice);
                setting_row(state.t(usage), Some(format!("Java {major}").into()), control, p)
                    .into_any_element()
            });
            let rows = rows.into_iter().chain([any_version]).collect();
            return titled("options.java_versions", rows, state);
        };
        let needed =
            inst.mc_version.parse::<McVersion>().map_or(8, |mc| mc.recommended_java_major());
        let current = self.options.java.path.clone();
        let choice =
            self.java_choice("java", needed, current.clone(), state, cx, |this, _, path, cx| {
                this.change(|options| options.java.path = path, cx);
            });
        let explanation = Some(state.t("instance.java_hint"));
        let row = setting_row(state.t("options.java_version"), explanation, choice, p);
        let rows = vec![row.into_any_element(), any_version];
        self.group(OptionGroup::Java, "options.java", rows, state, cx)
    }

    fn memory_group(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        let range = self.memory.read(cx).value();
        let slider = h_flex()
            .w(u(360.0))
            .gap(u(16.0))
            .child(
                div().flex_1().child(
                    Slider::new(&self.memory)
                        .cursor_pointer()
                        .accessibility_label(state.t("settings.memory")),
                ),
            )
            .child(
                div()
                    .flex_none()
                    .w(u(104.0))
                    .text_right()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("{} – {} GB", range.start(), range.end())),
            );
        let explanation = Some(state.t("settings.memory_hint"));
        let rows = vec![
            setting_row(state.t("settings.memory"), explanation, slider, p).into_any_element(),
            self.flag("options.memory_warn", None, |options| &mut options.memory.warn, state, cx),
        ];
        self.group(OptionGroup::Memory, "options.memory", rows, state, cx)
    }

    fn arguments_group(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        let current = self.options.arguments.preset;
        let this = cx.entity();
        let preset = choice(
            "preset",
            PRESETS.map(|(_, key)| state.t(key)).to_vec(),
            PRESETS.iter().position(|(preset, _)| *preset == current),
            "",
            move |ix, _, cx| {
                let preset = PRESETS[ix].0;
                this.update(cx, |this, cx| {
                    this.change(|options| options.arguments.preset = preset, cx);
                });
            },
        );
        let explanation = Some(state.t("settings.preset_hint"));
        let java = self.java_to_test(state);
        let test = java.map(|java| {
            let button = button("test-java")
                .label(state.t("options.test"))
                .on_click(cx.listener(move |this, _, _, cx| this.test_java(java.clone(), cx)));
            let explanation = Some(state.t("options.test_hint"));
            setting_row(state.t("options.test_title"), explanation, button, p).into_any_element()
        });
        let mut rows = vec![
            setting_row(state.t("settings.preset"), explanation, preset, p).into_any_element(),
            self.text("settings.jvm_args", "options.java_args_hint", &self.fields.java_args, state),
            self.text(
                "instance.game_args",
                "instance.game_args_hint",
                &self.fields.game_args,
                state,
            ),
        ];
        rows.extend(test);
        self.group(OptionGroup::Arguments, "options.arguments", rows, state, cx)
    }

    /// The Java the options can be tried with, if one is installed.
    fn java_to_test(&self, state: &LauncherState) -> Option<PathBuf> {
        let inst = self.instance.as_ref().and_then(|id| state.instance(id));
        let needed = inst.map_or(JAVA_VERSIONS[0].0, |inst| {
            inst.mc_version.parse::<McVersion>().map_or(8, |mc| mc.recommended_java_major())
        });
        let installed = || state.java_installations.iter().find(|java| java.major == needed);
        let chosen = self.options.java.path.clone();
        chosen
            .or_else(|| state.config.java_paths.get(&needed.to_string()).cloned())
            .or_else(|| installed().map(|java| java.path.clone()))
    }

    fn commands_group(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        let fields = &self.fields;
        let variables = VARIABLES.map(|(name, key)| {
            h_flex()
                .gap(u(12.0))
                .child(div().flex_none().w(u(150.0)).text_color(p.text_secondary).child(name))
                .child(hint(state.t(key), p))
        });
        let variables = card_row(p).child(
            v_flex()
                .text_size(u(13.0))
                .gap(u(2.0))
                .child(div().pb(u(4.0)).child(state.t("options.variables")))
                .children(variables),
        );
        let rows = vec![
            self.text("instance.pre_launch", "instance.pre_launch_hint", &fields.pre_launch, state),
            self.text("instance.wrapper", "instance.wrapper_hint", &fields.wrapper, state),
            self.text("instance.post_exit", "instance.post_exit_hint", &fields.post_exit, state),
            variables.into_any_element(),
        ];
        self.group(OptionGroup::Commands, "options.commands", rows, state, cx)
    }

    fn env_group(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        let rows = self.variables.iter().enumerate().map(|(ix, variable)| {
            let input = |input, key: &str| Input::new(input).aria_label(state.t(key));
            card_row(p)
                .py(u(8.0))
                .child(div().w(u(220.0)).child(input(&variable.name, "options.env_name")))
                .child(div().flex_1().child(input(&variable.value, "options.env_value")))
                .child(
                    icon_button(("env-remove", ix), state.t("action.remove"), IconName::Trash, p)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.variables.remove(ix);
                            this.save_variables(cx);
                            cx.notify();
                        })),
                )
                .into_any_element()
        });
        let add = button("env-add")
            .icon(small_icon(IconName::Plus))
            .label(state.t("action.add"))
            .on_click(cx.listener(|this, _, window, cx| {
                let empty = Self::variable(String::new(), String::new(), window, cx);
                empty.name.update(cx, |input, cx| input.focus(window, cx));
                this.variables.push(empty);
                cx.notify();
            }));
        let clear = (self.variables.len() > 1).then(|| {
            button("env-clear").label(state.t("options.env_clear")).on_click(cx.listener(
                |this, _, _, cx| {
                    this.variables.clear();
                    this.save_variables(cx);
                    cx.notify();
                },
            ))
        });
        let buttons = card_row(p)
            .justify_between()
            .child(hint(state.t("options.env_hint"), p))
            .child(h_flex().flex_none().gap(u(8.0)).children(clear).child(add));
        let rows = rows.chain([buttons.into_any_element()]).collect();
        self.group(OptionGroup::Env, "instance.env", rows, state, cx)
    }

    fn tweaks_group(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        let old_versions = self.flag(
            "options.old_versions",
            Some("options.old_versions_hint"),
            |options| &mut options.tweaks.old_versions,
            state,
            cx,
        );
        let libraries: [(&'static str, Library); 3] = [
            ("GLFW", |options| &mut options.tweaks.glfw),
            ("OpenAL", |options| &mut options.tweaks.openal),
            ("SDL", |options| &mut options.tweaks.sdl),
        ];
        let libraries = libraries.map(|(name, field)| {
            let path = field(&mut self.options.clone()).clone();
            let explanation = match &path {
                Some(path) => path.display().to_string().into(),
                None => state.t("options.library_hint"),
            };
            let this = cx.entity();
            let pick =
                button(name).label(state.t("action.select")).on_click(move |_, window, cx| {
                    let this = this.clone();
                    pick_files(false, window, cx, move |mut files, _, cx| {
                        let file = files.pop();
                        this.update(cx, |this, cx| {
                            this.change(|options| *field(options) = file, cx);
                        });
                    });
                });
            let clear = path.is_some().then(|| {
                let id = SharedString::from(format!("clear-{name}"));
                icon_button(id, state.t("action.remove"), IconName::X, p).on_click(cx.listener(
                    move |this, _, _, cx| this.change(|options| *field(options) = None, cx),
                ))
            });
            let control = h_flex().gap(u(6.0)).children(clear).child(pick);
            let title = state.tf("options.library", &[("name", name)]);
            setting_row(title, Some(explanation), control, p).into_any_element()
        });
        let rows = [old_versions].into_iter().chain(libraries).collect();
        self.group(OptionGroup::Tweaks, "options.tweaks", rows, state, cx)
    }

    fn linux_group(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        type Field = fn(&mut LinuxOptions) -> &mut bool;
        let options: [(&'static str, &str, Field); 4] = [
            ("GameMode", "linux.gamemode", |linux| &mut linux.gamemode),
            ("MangoHud", "linux.mangohud", |linux| &mut linux.mangohud),
            ("PRIME", "linux.dedicated_gpu", |linux| &mut linux.dedicated_gpu),
            ("Wayland", "linux.wayland", |linux| &mut linux.native_wayland),
        ];
        let rows = options.map(|(name, key, field)| {
            let switch = switch(name)
                .accessibility_label(name)
                .checked(*field(&mut self.options.linux.clone()))
                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                    this.change(|options| *field(&mut options.linux) = *on, cx);
                }));
            setting_row(name, Some(state.t(key)), switch, state.palette).into_any_element()
        });
        self.group(OptionGroup::Linux, "options.linux", rows.into(), state, cx)
    }

    /// Every Java on this computer.
    fn found_java(&self, state: &LauncherState, cx: &Context<Self>) -> AnyElement {
        let p = state.palette;
        let mut rows: Vec<AnyElement> = state
            .java_installations
            .iter()
            .enumerate()
            .map(|(ix, java)| {
                let origin = java.managed.then(|| hint(state.t("settings.java_managed"), p));
                let folder = java.path.parent().map(|dir| dir.to_path_buf());
                let path = java.path.clone();
                let test = button(("java-test", ix))
                    .label(state.t("options.test"))
                    .on_click(cx.listener(move |this, _, _, cx| this.test_java(path.clone(), cx)));
                let open = folder.map(|dir| {
                    button(("java-folder", ix))
                        .icon(small_icon(IconName::FolderOpen))
                        .tooltip(state.t("instance.open_folder"))
                        .on_click(move |_, _, cx| cx.open_with_system(&dir))
                });
                setting_row(
                    format!("{} {}", java.vendor, java.version_string),
                    Some(java.path.display().to_string().into()),
                    h_flex().gap(u(8.0)).children(origin).child(test).children(open),
                    p,
                )
                .into_any_element()
            })
            .collect();
        if rows.is_empty() {
            let none = card_row(p).child(hint(state.t("settings.java_none"), p));
            rows.push(none.into_any_element());
        }
        titled("settings.java_system", rows, state)
    }
}

/// Card below its title.
fn titled(title: &str, rows: Vec<AnyElement>, state: &LauncherState) -> AnyElement {
    let p = state.palette;
    v_flex()
        .gap(u(10.0))
        .child(section_title(state.t(title), p))
        .child(card(p).children(rows))
        .into_any_element()
}

impl Render for GameOptionsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync(window, cx);
        let state = &self.shell.read(cx).state;
        let for_all = self.instance.is_none();
        let groups = match self.section {
            GameSection::Game => vec![
                Some(self.window_group(state, cx)),
                Some(self.log_group(state, cx)),
                for_all.then(|| self.playtime_group(state, cx)),
            ],
            GameSection::Java => vec![
                Some(self.java_group(state, cx)),
                Some(self.memory_group(state, cx)),
                Some(self.arguments_group(state, cx)),
                for_all.then(|| self.found_java(state, cx)),
            ],
            GameSection::Advanced => vec![
                Some(self.commands_group(state, cx)),
                Some(self.env_group(state, cx)),
                Some(self.tweaks_group(state, cx)),
                cfg!(target_os = "linux").then(|| self.linux_group(state, cx)),
            ],
        };
        let gap = if for_all { 28.0 } else { 14.0 };
        let section = match self.section {
            GameSection::Game => SettingsSection::Game,
            GameSection::Java => SettingsSection::Java,
            GameSection::Advanced => SettingsSection::Advanced,
        };
        let to_launcher = (!for_all).then(|| {
            let shell = self.shell.clone();
            button("launcher-options")
                .ghost()
                .icon(small_icon(IconName::Settings))
                .label(state.t("options.open_launcher"))
                .on_click(move |_, _, cx| {
                    shell.update(cx, |shell, cx| shell.open_page(Page::Settings(section), cx));
                })
        });
        v_flex()
            .w_full()
            .gap(u(gap))
            .children(groups.into_iter().flatten())
            .children(to_launcher.map(|button| h_flex().child(button)))
    }
}
