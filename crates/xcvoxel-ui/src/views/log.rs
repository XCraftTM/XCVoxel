//! Log of the running game and older log files.

use std::ops::Range;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::assets::IconName;
use gpui_kit::base::{ElementExt as _, SelectableText, TextSelection};
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::component::scroll::ScrollbarAxis;
use gpui_kit::component::{ActiveTheme as _, WindowExt as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Entity, FocusHandle, ListHorizontalSizingBehavior,
    MouseButton, Pixels, ScrollStrategy, SharedString, Subscription, Task, UniformListScrollHandle,
    Window, div, font, point, px, uniform_list,
};
use xcvoxel_app::{Diagnosis, LogToRead};
use xcvoxel_core::{GraphicsBackend, JvmPreset, Motion};
use xcvoxel_instance::{ContentKind, LogFile, logs};
use xcvoxel_launch::{CrashAction, CrashKind, Header, Level, LogStream, scrub_log, share_log};

use super::diagnosis::{self, Shown};
use crate::backend;
use crate::components::{
    ListScroll as _, Menu, MenuItem, NeedsInternet as _, PAGE_PADDING, button, choice, empty_state,
    icon_button, notice_box, page_width, segmented, small_icon, u,
};
use crate::dialogs::confirm_harmless;
use crate::shell::XcVoxelShell;
use crate::skeleton;
use crate::state::{
    FocusTarget, InstanceRunState, InstanceTab, LauncherState, LogBuffer, NoticeKind,
};

/// Older logs offered in the menu.
const MAX_FILES: usize = 40;
const LINE_PADDING: f32 = 16.0;
const LINE_HEIGHT: f32 = 20.0;
const TEXT_SIZE: f32 = 12.5;
/// How long a log line jumped to from Diagnosis stays highlighted.
const HIGHLIGHT_DURATION: Duration = Duration::from_secs(5);
/// Smooth fade-out at the end of the highlight window.
const HIGHLIGHT_FADE: Duration = Duration::from_millis(600);

/// A line of the log and the part of it that is shown.
type Row = (usize, Range<usize>);

/// What the log tab shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Text,
    Diagnosis,
}

const VIEWS: [(View, &str); 2] = [(View::Text, "log.text"), (View::Diagnosis, "log.diagnosis")];

/// How bad messages have to be to be shown.
const LEVELS: [(Level, &str); 3] = [
    (Level::Info, "log.level_all"),
    (Level::Warning, "log.level_warnings"),
    (Level::Error, "log.level_errors"),
];

/// Tells whether a diagnosis is about the log that is shown: the file, or the start of the game
/// and whether it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Subject {
    File(PathBuf),
    Game(Option<i64>, bool),
}

pub struct LogTab {
    shell: Entity<XcVoxelShell>,
    id: String,
    seen: Option<u64>,
    files: Vec<LogFile>,
    /// Log file that is shown instead of the running game.
    open: Option<(LogFile, LogBuffer)>,
    /// Whether the user chose what is shown.
    chosen: bool,
    /// Text or diagnosis, if the user chose one of them for the open log.
    view: Option<View>,
    diagnosis: Option<(Subject, Option<Diagnosis>)>,
    /// Revision of the files the diagnosis is about.
    diagnosed: u64,
    looking: Option<Task<()>>,
    uses_zgc: bool,
    with_harmless: bool,
    /// Messages below this level are left out.
    level: Level,
    /// Levels of all lines. Those of a stack trace have the one of their message.
    levels: Vec<Level>,
    search: Entity<InputState>,
    use_regex: bool,
    regex_error: Option<String>,
    /// Keep following the bottom of the live log as new lines arrive.
    auto_scroll: bool,
    /// What the rows show, for a log with `counted` lines. `None` while each line has its row.
    rows: Option<Vec<Row>>,
    /// The widest row, which decides how far the log scrolls sideways.
    widest: Option<usize>,
    counted: usize,
    /// Characters in a row while long lines are broken.
    columns: Option<usize>,
    /// Height of the window the rows were counted for.
    height: Pixels,
    /// Line to show once the rows are counted.
    wanted_line: Option<usize>,
    /// Line jumped to from Diagnosis and when its temporary highlight started.
    highlighted: Option<(usize, Instant)>,
    highlight_timer: Option<Task<()>>,
    /// Clear any active window text selection on the next frame (e.g. after switching logs).
    clear_selection: bool,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    scan: Option<Task<()>>,
    reading: Option<Task<()>>,
    _subscription: Subscription,
}

impl LogTab {
    pub fn new(
        shell: Entity<XcVoxelShell>,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let placeholder = shell.read(cx).state.t("log.search");
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let subscription = cx.subscribe(&search, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.counted = 0;
                this.clear_selection = true;
                cx.notify();
            }
        });
        let scroll = UniformListScrollHandle::new();
        scroll.scroll_to_bottom();
        Self {
            shell,
            id,
            seen: None,
            files: Vec::new(),
            open: None,
            chosen: false,
            view: None,
            diagnosis: None,
            diagnosed: 0,
            looking: None,
            uses_zgc: false,
            with_harmless: false,
            level: Level::Info,
            levels: Vec::new(),
            search,
            use_regex: false,
            regex_error: None,
            auto_scroll: true,
            rows: None,
            widest: None,
            counted: 0,
            columns: None,
            height: px(0.0),
            wanted_line: None,
            highlighted: None,
            highlight_timer: None,
            clear_selection: false,
            focus: cx.focus_handle(),
            scroll,
            scan: None,
            reading: None,
            _subscription: subscription,
        }
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.clear_selection) {
            TextSelection::clear(window, cx);
        }
        let wanted = self.shell.update(cx, |shell, _| shell.state.focus_request.take());
        if wanted == Some(FocusTarget::Search) {
            self.search.update(cx, |search, cx| search.focus(window, cx));
        }
        let state = &self.shell.read(cx).state;
        if self.seen != Some(state.files_revision) {
            self.seen = Some(state.files_revision);
            if let Some(inst) = state.instance(&self.id).cloned() {
                self.scan = Some(backend::run_blocking(
                    cx,
                    move |launcher| logs::list_logs(&launcher.game_dir(&inst)),
                    |this, files, cx| {
                        this.files = files;
                        this.follow(cx);
                    },
                ));
            }
        }
        self.follow(cx);
        self.count_rows(window, cx);
        if self.view(cx) == View::Diagnosis {
            self.diagnose(cx);
        }
    }

    /// After a crash, its cause is more interesting than the text.
    fn view(&self, cx: &Context<Self>) -> View {
        let run = self.shell.read(cx).state.run(&self.id);
        let is_crash = match &self.open {
            Some((file, _)) => file.crash_report,
            None => run.is_some_and(InstanceRunState::crashed),
        };
        let usual = if is_crash { View::Diagnosis } else { View::Text };
        self.view.unwrap_or(usual)
    }

    /// Look into the shown log, unless that was done already.
    fn diagnose(&mut self, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        let run = state.run(&self.id);
        let subject = match (&self.open, run) {
            (Some((file, _)), _) => Subject::File(file.path.clone()),
            (None, Some(run)) => Subject::Game(run.started_at, run.is_active()),
            (None, None) => return,
        };
        // Mods may have been switched on or off meanwhile.
        let is_same = self.diagnosis.as_ref().is_some_and(|(old, _)| *old == subject);
        if is_same && self.diagnosed == state.files_revision {
            return;
        }
        let (Some(log), Some(inst)) =
            (shown_log(&self.open, state, &self.id), state.instance(&self.id).cloned())
        else {
            return;
        };
        let run = run.filter(|_| self.open.is_none());
        let to_read = LogToRead {
            lines: log.iter().map(|(_, line)| line.to_string()).collect(),
            file: self.open.as_ref().map(|(file, _)| file.clone()),
            exit_code: run.and_then(|run| run.exit_code),
            started_at: run.and_then(|run| run.started_at),
            crashed: run.is_some_and(InstanceRunState::crashed),
        };
        self.diagnosed = state.files_revision;
        let options = self.shell.update(cx, |shell, _| shell.state.game_options(&self.id));
        self.uses_zgc = options.arguments.preset == JvmPreset::GenerationalZgc;
        if !is_same {
            self.diagnosis = Some((subject, None));
        }
        let launcher = backend::launcher(cx);
        let work = async move { launcher.diagnose(&inst, to_read).await };
        self.looking = Some(backend::run(cx, work, |this, result, _| {
            if let (Some((_, found)), Ok(new)) = (&mut this.diagnosis, result) {
                *found = Some(new);
            }
        }));
    }

    fn is_of_running_game(&self) -> bool {
        matches!(self.diagnosis, Some((Subject::Game(_, true), _)))
    }

    pub fn toggle_harmless(&mut self, cx: &mut Context<Self>) {
        self.with_harmless = !self.with_harmless;
        cx.notify();
    }

    /// Show a line of the log in its text and highlight it for 5 seconds.
    pub fn show_line(&mut self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.view = Some(View::Text);
        self.level = Level::Info;
        if !self.search.read(cx).value().is_empty() {
            self.search.update(cx, |input, cx| input.set_value("", window, cx));
        }
        if self.open.is_none() {
            self.auto_scroll = false;
        }
        self.counted = 0;
        self.wanted_line = Some(line);
        self.clear_selection = true;
        let started = Instant::now();
        self.highlighted = Some((line, started));
        let animate_fade = self.shell.read(cx).state.config.motion != Motion::None;
        self.highlight_timer = Some(cx.spawn(async move |this, cx| {
            if animate_fade {
                let hold = HIGHLIGHT_DURATION.saturating_sub(HIGHLIGHT_FADE);
                cx.background_executor().timer(hold).await;
                let step = Duration::from_millis(16);
                while started.elapsed() < HIGHLIGHT_DURATION {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        return;
                    }
                    cx.background_executor().timer(step).await;
                }
            } else {
                cx.background_executor().timer(HIGHLIGHT_DURATION).await;
            }
            let _ = this.update(cx, |this, cx| {
                if this.highlighted.is_some_and(|(_, at)| at == started) {
                    this.highlighted = None;
                    this.highlight_timer = None;
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    /// Unless the user chose a log, show the game that was started last. While there is none
    /// since the launcher was opened, that is the newest file.
    fn follow(&mut self, cx: &mut Context<Self>) {
        if self.chosen {
            return;
        }
        let was_started = self.shell.read(cx).state.run(&self.id).is_some();
        if was_started && self.open.is_some() {
            self.show(None, cx);
        } else if !was_started && self.open.is_none() && self.reading.is_none() {
            let newest = self.files.first().cloned();
            if newest.is_some() {
                self.show(newest, cx);
            }
        }
    }

    /// Follow new lines, and keep the search result and broken lines up to date.
    fn count_rows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let raw_query = self.search.read(cx).value().trim().to_string();
        let state = &self.shell.read(cx).state;
        let columns = state.config.wrap_logs.then(|| columns(window, cx));
        let Some(log) = shown_log(&self.open, state, &self.id) else {
            return;
        };
        let height = window.viewport_size().height;
        let is_same_height = std::mem::replace(&mut self.height, height) == height;
        if log.len() == self.counted && columns == self.columns && is_same_height {
            return;
        }
        // The scroll handle still describes the last drawn state.
        let handle = self.scroll.0.borrow().base_handle.clone();
        let offset = handle.offset();
        let top_row = (-offset.y / u(LINE_HEIGHT).to_pixels(window.rem_size())).max(0.0) as usize;
        let top_line = self.rows.as_ref().and_then(|rows| Some(rows.get(top_row)?.0));

        self.counted = log.len();
        // Usually there are only more lines than before.
        self.levels.truncate(if log.len() < self.levels.len() { 0 } else { usize::MAX });
        for (stream, line) in log.iter().skip(self.levels.len()) {
            let before = self.levels.last().copied().unwrap_or_default();
            self.levels.push(match (stream, Header::parse(line)) {
                (LogStream::Launcher, _) => Level::Info,
                (_, Some(header)) => header.level,
                (LogStream::Stderr, None) => Level::Error,
                (LogStream::Stdout, None) => before,
            });
        }
        let (matcher, regex_err) = build_matcher(&raw_query, self.use_regex);
        self.regex_error = regex_err;
        let is_whole = matcher.matches_all() && self.level == Level::Info;
        self.rows = (!is_whole || columns.is_some()).then(|| {
            let lines = log.iter().zip(&self.levels).enumerate();
            let lines = lines.filter(|(_, (_, level))| **level >= self.level);
            let lines = lines.map(|(ix, ((_, line), _))| (ix, line));
            let found = lines.filter(|(_, line)| matcher.is_match(line));
            let columns = columns.unwrap_or(usize::MAX);
            found.flat_map(|(ix, line)| pieces(line, columns).map(move |part| (ix, part))).collect()
        });
        self.widest = match &self.rows {
            Some(rows) => (0..rows.len()).max_by_key(|ix| rows[*ix].1.len()),
            None => (0..log.len()).max_by_key(|ix| log.get(*ix).map(|(_, line)| line.len())),
        };
        if std::mem::replace(&mut self.columns, columns) != columns {
            // Stay at the same line. Broken lines end at the edge of the window.
            handle.set_offset(point(px(0.0), offset.y));
            let line = top_line.unwrap_or(top_row);
            let row = self.rows.as_ref().map_or(line, |rows| rows.partition_point(|r| r.0 < line));
            self.scroll.scroll_to_item(row, ScrollStrategy::Top);
        }
        if let Some(line) = self.wanted_line.take() {
            let row = self.rows.as_ref().map_or(line, |rows| rows.partition_point(|r| r.0 < line));
            self.scroll.scroll_to_item(row, ScrollStrategy::Center);
        } else if self.auto_scroll && self.open.is_none() {
            self.scroll.scroll_to_bottom();
        }
    }

    fn show(&mut self, file: Option<LogFile>, cx: &mut Context<Self>) {
        self.counted = 0;
        self.levels.clear();
        self.view = None;
        self.highlighted = None;
        self.highlight_timer = None;
        self.clear_selection = true;
        let Some(file) = file else {
            (self.open, self.reading) = (None, None);
            self.scroll.scroll_to_bottom();
            cx.notify();
            return;
        };
        self.reading = Some(backend::run_blocking(
            cx,
            move |_| {
                let text = logs::read_log(&file.path);
                text.map(|text| {
                    let mut lines = LogBuffer::default();
                    for line in text.lines() {
                        lines.push(LogStream::Stdout, line.to_string());
                    }
                    (file, lines)
                })
            },
            |this, result, cx| {
                this.counted = 0;
                this.levels.clear();
                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                match result {
                    Ok(open) => this.open = Some(open),
                    Err(err) => this.shell.update(cx, |shell, cx| {
                        shell.state.check::<()>(Err(err.into()));
                        cx.notify();
                    }),
                }
            },
        ));
    }

    fn text(&self, cx: &Context<Self>) -> Option<String> {
        shown_log(&self.open, &self.shell.read(cx).state, &self.id).map(LogBuffer::text)
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        let state = &self.shell.read(cx).state;
        let text = match (self.view(cx), &self.diagnosis) {
            (View::Diagnosis, Some((_, Some(found)))) => Some(diagnosis::as_text(found, state)),
            _ => self.text(cx),
        };
        let Some(text) = text else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.shell.update(cx, |shell, cx| {
            let title = shell.state.t("log.copied");
            shell.state.notify(NoticeKind::Success, title, None);
            cx.notify();
        });
    }

    /// Upload the log after the user agreed, without private data.
    fn share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = self.text(cx) else {
            return;
        };
        let state = &self.shell.read(cx).state;
        let (title, body, ok, cancel) = (
            state.t("log.share_title"),
            state.t("log.share_body"),
            state.t("log.share_confirm"),
            state.t("action.cancel"),
        );
        let shell = self.shell.clone();
        let on_confirm = move |window: &mut Window, cx: &mut gpui_kit::App| {
            let text = text.clone();
            shell.update(cx, |_, cx| {
                let launcher = backend::launcher(cx);
                let work = async move { share_log(launcher.net(), &scrub_log(&text, &[])).await };
                backend::run_in(window, cx, work, |shell, result, window, cx| match result {
                    Ok(url) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                        let note = Notification::success(url.clone())
                            .title(shell.state.t("log.shared"))
                            .on_click(move |_, _, cx| cx.open_url(&url));
                        window.push_notification(note, cx);
                    }
                    Err(err) => shell.state.notify_error("log.share_failed", &err.into()),
                })
                .detach();
            });
        };
        confirm_harmless(title, body, ok, cancel, on_confirm, window, cx);
    }

    fn toolbar(&self, has_lines: bool, cx: &Context<Self>) -> impl IntoElement {
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let was_started = state.run(&self.id).is_some();
        let mut options: Vec<_> = was_started.then(|| state.t("log.current")).into_iter().collect();
        let first_file = options.len();
        options.extend(self.files.iter().take(MAX_FILES).map(|file| {
            SharedString::from(format!("{} · {}", file.name, state.date_time(file.modified)))
        }));
        let selected = match &self.open {
            Some((open, _)) => {
                self.files.iter().position(|file| file == open).map(|ix| ix + first_file)
            }
            None => was_started.then_some(0),
        };
        let (this, for_view, for_level) = (cx.entity(), cx.entity(), cx.entity());
        let (view, is_text) = (self.view(cx), self.view(cx) == View::Text);
        let views = segmented(
            "log-view",
            VIEWS.map(|(_, key)| state.t(key)),
            VIEWS.iter().position(|(one, _)| *one == view),
            p,
            move |ix, _, cx| {
                for_view.update(cx, |this, cx| {
                    this.view = Some(VIEWS[*ix].0);
                    // A running game has written more by now.
                    if this.is_of_running_game() {
                        this.diagnosis = None;
                    }
                    cx.notify();
                });
            },
        );
        let levels = choice(
            "log-level",
            LEVELS.map(|(_, key)| state.t(key)).to_vec(),
            LEVELS.iter().position(|(level, _)| *level == self.level),
            "",
            move |ix, _, cx| {
                for_level.update(cx, |this, cx| {
                    this.level = LEVELS[ix].0;
                    this.counted = 0;
                    this.clear_selection = true;
                    this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    cx.notify();
                });
            },
        );
        h_flex()
            .flex_none()
            .gap(u(8.0))
            .when(has_lines, |bar| bar.child(views))
            .child(choice(
                "log-file",
                options,
                selected,
                state.t("log.current"),
                move |ix, _, cx| {
                    this.update(cx, |this, cx| {
                        let file = ix.checked_sub(first_file);
                        this.chosen = file.is_some();
                        this.show(file.and_then(|ix| this.files.get(ix).cloned()), cx);
                    });
                },
            ))
            .when(is_text, |bar| {
                let search = Input::new(&self.search)
                    .prefix(small_icon(IconName::Search).text_color(p.text_muted))
                    .cleanable(true);
                let regex_tip = match &self.regex_error {
                    Some(err) => state.tf("log.regex_invalid", &[("error", err)]),
                    None => state.t("log.regex"),
                };
                let regex_btn = icon_button("log-regex", regex_tip, IconName::Regex, p)
                    .aria_selected(self.use_regex)
                    .when(self.regex_error.is_some(), |el| el.text_color(p.status_danger))
                    .when(self.use_regex && self.regex_error.is_none(), |el| {
                        el.text_color(p.accent_aqua)
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.use_regex = !this.use_regex;
                        this.counted = 0;
                        cx.notify();
                    }));
                let search = h_flex()
                    .w_full()
                    .max_w(u(300.0))
                    .gap(u(4.0))
                    .child(div().flex_1().min_w_0().child(search))
                    .child(regex_btn);
                bar.child(levels).child(div().flex_1().min_w_0().child(search))
            })
            .when(!is_text, |bar| bar.child(div().flex_1()))
            .when(has_lines && is_text, |bar| {
                let wraps = state.config.wrap_logs;
                let auto_scroll = self.auto_scroll;
                bar.when(self.open.is_none(), |bar| {
                    bar.child(
                        icon_button(
                            "log-autoscroll",
                            state.t("log.auto_scroll"),
                            IconName::ArrowDownToLine,
                            p,
                        )
                        .aria_selected(auto_scroll)
                        .when(auto_scroll, |el| el.text_color(p.accent_aqua))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.auto_scroll = !this.auto_scroll;
                            if this.auto_scroll {
                                this.scroll.scroll_to_bottom();
                            }
                            cx.notify();
                        })),
                    )
                })
                .child(
                    icon_button("wrap-log", state.t("log.wrap"), IconName::TextWrap, p)
                        .aria_selected(wraps)
                        .when(wraps, |el| el.text_color(p.accent_aqua))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.shell.update(cx, |shell, cx| {
                                shell.state.config.wrap_logs = !wraps;
                                shell.state.save_config();
                                cx.notify();
                            });
                        })),
                )
            })
            .when(!is_text && self.is_of_running_game(), |bar| {
                let label = state.t("servers.refresh");
                bar.child(icon_button("look-again", label, IconName::RefreshCw, p).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.diagnosis = None;
                        cx.notify();
                    }),
                ))
            })
            .when(has_lines, |bar| {
                bar.child(
                    button("copy-log")
                        .ghost()
                        .icon(small_icon(IconName::Copy))
                        .tooltip(state.t("action.copy"))
                        .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                )
                .child(
                    button("share-log")
                        .ghost()
                        .icon(small_icon(IconName::Share))
                        .tooltip(state.t("log.share"))
                        .needs_internet(state)
                        .on_click(cx.listener(|this, _, window, cx| this.share(window, cx))),
                )
            })
    }

    fn lines(&self, log: &LogBuffer, cx: &Context<Self>) -> impl IntoElement + use<> {
        uniform_list(
            "log-lines",
            self.rows.as_ref().map_or(log.len(), Vec::len),
            cx.processor(|this, range: Range<usize>, _, cx| {
                let state = &this.shell.read(cx).state;
                let p = state.palette;
                let fade = state.config.motion != Motion::None;
                let Some(log) = shown_log(&this.open, state, &this.id) else {
                    return Vec::new();
                };
                let highlight = this
                    .highlighted
                    .map(|(line, started)| (line, highlight_strength(started, fade)))
                    .filter(|(_, strength)| *strength > 0.0);
                let row = |row: usize| {
                    let (ix, part) = match &this.rows {
                        Some(rows) => rows.get(row).cloned()?,
                        None => (row, 0..usize::MAX),
                    };
                    let (stream, line) = log.get(ix)?;
                    let level = this.levels.get(ix).copied();
                    let color = match (stream, level) {
                        (LogStream::Launcher, _) => p.accent_aqua,
                        (_, Some(Level::Error)) => p.status_danger,
                        (_, Some(Level::Warning)) => p.status_warn,
                        (_, Some(Level::Info) | None) => p.text_secondary,
                    };
                    let bar_color = match (stream, level) {
                        (LogStream::Launcher, _) => p.accent_aqua,
                        (_, Some(Level::Error)) => p.status_danger,
                        (_, Some(Level::Warning)) => p.status_warn,
                        (_, Some(Level::Info) | None) => p.accent_aqua,
                    };
                    // `None` for lines that are shown as a whole.
                    let text: SharedString = line
                        .get(part)
                        .map(|part| part.to_string().into())
                        .unwrap_or_else(|| line.clone());
                    let strength = highlight.filter(|(target, _)| *target == ix).map(|(_, s)| s);
                    let selectable = SelectableText::new(("log-row", row), text)
                        .document_order(row as u64)
                        .selection_color(p.accent_aqua.alpha(0.32));
                    let el = div()
                        .relative()
                        .px(u(LINE_PADDING))
                        .h(u(LINE_HEIGHT))
                        .whitespace_nowrap()
                        .cursor_text()
                        .text_color(color)
                        .when_some(strength, |el, s| {
                            el.bg(bar_color.alpha(0.20 * s)).child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .top_0()
                                    .bottom_0()
                                    .w(px(3.0))
                                    .bg(bar_color.alpha(0.95 * s)),
                            )
                        })
                        .child(selectable);
                    Some(el)
                };
                range.filter_map(row).collect()
            }),
        )
        .track_scroll(&self.scroll)
        .with_horizontal_sizing_behavior(match self.columns {
            Some(_) => ListHorizontalSizingBehavior::FitList,
            None => ListHorizontalSizingBehavior::Unconstrained,
        })
        .with_width_from_item(self.widest)
        .cursor_text()
        .size_full()
        .py(u(12.0))
    }

    fn log_context_menu(&self, cx: &Context<Self>) -> Menu {
        let (shell, log_tab) = (self.shell.clone(), cx.entity());
        Menu::new(move |menu, window, cx| {
            let selected = TextSelection::selected_text(window, cx);
            let has_selection = !selected.trim().is_empty();
            let state = &shell.read(cx).state;
            let copy_label = state.t("action.copy");
            let copy_all_label = state.t("log.copy_all");
            let (shell_copy, tab_all) = (shell.clone(), log_tab.clone());
            menu.when(has_selection, |menu| {
                let selected = selected.clone();
                menu.item(
                    MenuItem::new(copy_label.clone()).icon(small_icon(IconName::Copy)).on_click(
                        move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(selected.clone()));
                            shell_copy.update(cx, |shell, cx| {
                                let title = shell.state.t("card.copied");
                                shell.state.notify(NoticeKind::Success, title, None);
                                cx.notify();
                            });
                        },
                    ),
                )
            })
            .item(
                MenuItem::new(copy_all_label)
                    .icon(small_icon(IconName::Copy))
                    .on_click(move |_, _, cx| tab_all.update(cx, |this, cx| this.copy(cx))),
            )
        })
    }
}

/// Strength in `0.0..=1.0` of the 5-second Diagnosis jump highlight.
fn highlight_strength(started: Instant, fade: bool) -> f32 {
    highlight_strength_at(started.elapsed(), fade)
}

fn highlight_strength_at(elapsed: Duration, fade: bool) -> f32 {
    if elapsed >= HIGHLIGHT_DURATION {
        return 0.0;
    }
    if !fade {
        return 1.0;
    }
    let hold = HIGHLIGHT_DURATION.saturating_sub(HIGHLIGHT_FADE);
    if elapsed <= hold {
        return 1.0;
    }
    let t = (elapsed - hold).as_secs_f32() / HIGHLIGHT_FADE.as_secs_f32();
    (1.0 - t.clamp(0.0, 1.0)).powi(2)
}

enum LogMatcher {
    All,
    Plain(String),
    Regex(regex::Regex),
}

impl LogMatcher {
    fn matches_all(&self) -> bool {
        matches!(self, Self::All)
    }

    fn is_match(&self, line: &str) -> bool {
        match self {
            Self::All => true,
            Self::Plain(needle) => line.to_lowercase().contains(needle),
            Self::Regex(re) => re.is_match(line),
        }
    }
}

fn build_matcher(query: &str, use_regex: bool) -> (LogMatcher, Option<String>) {
    if query.is_empty() {
        return (LogMatcher::All, None);
    }
    if use_regex {
        match regex::RegexBuilder::new(query).case_insensitive(true).size_limit(1 << 20).build() {
            Ok(re) => (LogMatcher::Regex(re), None),
            Err(err) => (LogMatcher::All, Some(err.to_string())),
        }
    } else {
        (LogMatcher::Plain(query.to_lowercase()), None)
    }
}

/// Characters that fit next to each other into the window.
fn columns(window: &Window, cx: &App) -> usize {
    let (rem, text) = (window.rem_size(), window.text_system());
    let (font, size) = (font(cx.theme().mono_font_family.clone()), u(TEXT_SIZE).to_pixels(rem));
    let character = text.ch_advance(text.resolve_font(&font), size).unwrap_or(size);
    let fit = u(page_width(window) - 2.0 * LINE_PADDING).to_pixels(rem) / character;
    // Many lines start with a tab, which is as wide as four characters.
    (fit as usize).max(20) - 3
}

/// Cut a line into pieces of at most `columns` characters, between words where possible.
fn pieces(line: &str, columns: usize) -> impl Iterator<Item = Range<usize>> {
    let mut next = Some(0);
    std::iter::from_fn(move || {
        let start = next?;
        let rest = &line[start..];
        // Most lines are short, so there is no need to count their characters.
        let too_long = (rest.len() > columns).then(|| rest.char_indices().nth(columns)).flatten();
        next = too_long.map(|(fits, _)| {
            let space = rest[..fits].rfind(' ').filter(|at| *at > fits / 2);
            start + space.map_or(fits, |at| at + 1)
        });
        Some(start..next.unwrap_or(line.len()))
    })
}

fn shown_log<'a>(
    open: &'a Option<(LogFile, LogBuffer)>,
    state: &'a LauncherState,
    id: &str,
) -> Option<&'a LogBuffer> {
    match open {
        Some((_, log)) => Some(log),
        None => state.run(id).map(|run| &run.logs),
    }
    .filter(|log| !log.is_empty())
}

impl Render for LogTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh(window, cx);
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let log = shown_log(&self.open, state, &self.id);
        let is_text = self.view(cx) == View::Text;
        let content = match log {
            Some(_) if !is_text => match &self.diagnosis {
                Some((_, Some(found))) => {
                    let name = self.open.as_ref().map(|(file, _)| file.name.clone());
                    let shown = Shown {
                        log: name.unwrap_or_default().into(),
                        state,
                        shell: &self.shell,
                        id: &self.id,
                        uses_zgc: self.uses_zgc,
                        with_harmless: self.with_harmless,
                    };
                    diagnosis::render(found, &shown, cx)
                }
                _ => skeleton::text(p),
            },
            Some(log) => {
                let menu = self.log_context_menu(cx);
                let box_el = div()
                    .id("log-box")
                    .track_focus(&self.focus)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| this.focus.focus(window, cx)),
                    )
                    .relative()
                    .size_full()
                    .rounded(p.radius_md)
                    .bg(p.bg_void)
                    .overflow_hidden()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(u(TEXT_SIZE))
                    .line_height(u(LINE_HEIGHT))
                    .child(
                        div()
                            .size_full()
                            .child(self.lines(log, cx))
                            .contain_text_selection("log-selection"),
                    )
                    .list_scrollbar(&self.scroll, ScrollbarAxis::Both);
                menu.on(box_el).into_any_element()
            }
            None => empty_state(IconName::ScrollText, state.t("log.empty"), None, None, p)
                .into_any_element(),
        };
        let banner = state
            .run(&self.id)
            .filter(|run| self.open.is_none() && (is_text || run.error.is_some()))
            .and_then(|run| crash_banner(state, &self.id, run, &self.shell));
        let has_lines = log.is_some();
        let toolbar = (has_lines || !self.files.is_empty()).then(|| self.toolbar(has_lines, cx));

        v_flex()
            .size_full()
            .px(u(PAGE_PADDING))
            .pt(u(8.0))
            .pb(u(24.0))
            .gap(u(12.0))
            .children(toolbar)
            .children(banner)
            .child(div().flex_1().min_h_0().child(content))
            .into_any_element()
    }
}

/// Explanation above the log after the game crashed or failed to start.
fn crash_banner(
    state: &LauncherState,
    id: &str,
    run: &InstanceRunState,
    shell: &Entity<XcVoxelShell>,
) -> Option<AnyElement> {
    let p = state.palette;
    let text: SharedString = if let Some(error) = &run.error {
        error.clone().into()
    } else if let Some(hint) = &run.crash_hint {
        crash_text(state, &hint.kind)
    } else if run.crashed() {
        let code = run.exit_code.unwrap_or_default().to_string();
        state.tf("crash.unknown", &[("code", &code)])
    } else {
        return None;
    };
    let action = run.crash_hint.as_ref().and_then(|hint| hint.action());
    let action =
        action.map(|action| fix_button(action, state, id, shell).primary().into_any_element());
    Some(notice_box(IconName::TriangleAlert, p.status_danger, text, action, p).into_any_element())
}

/// Button for what helps against a crash.
pub fn fix_button(
    action: CrashAction,
    state: &LauncherState,
    id: &str,
    shell: &Entity<XcVoxelShell>,
) -> Button {
    let label = state.t(match action {
        CrashAction::UseOpenGl => "log.use_opengl",
        CrashAction::IncreaseMemory => "log.more_memory",
        CrashAction::UseAutomaticJava => "log.automatic_java",
        CrashAction::UseZgc => "log.use_zgc",
        CrashAction::ShowMods => "log.show_mods",
    });
    let (shell, id) = (shell.clone(), id.to_string());
    button("fix-crash").label(label).on_click(move |_, _, cx| {
        shell.update(cx, |shell, cx| shell.fix_crash(&id, &action, cx));
    })
}

pub fn crash_text(state: &LauncherState, kind: &CrashKind) -> SharedString {
    let at =
        |key: &str, name: &str, place: &str| state.tf(key, &[("name", name), ("place", place)]);
    match kind {
        CrashKind::VulkanDriver => state.t("crash.vulkan"),
        CrashKind::GraphicsDriver => state.t("crash.graphics"),
        CrashKind::JavaTooOld { needed } => state.tf("crash.java", &[("n", &needed.to_string())]),
        CrashKind::OutOfMemory => state.t("crash.memory"),
        CrashKind::InvalidMemory => state.t("crash.invalid_memory"),
        CrashKind::InvalidJavaOption { option } => {
            state.tf("crash.java_option", &[("option", option)])
        }
        CrashKind::MissingNatives => state.t("crash.natives"),
        CrashKind::MissingMods { ids } => {
            state.tf("crash.missing_mods", &[("mods", &ids.join(", "))])
        }
        CrashKind::DuplicateMod { id } => state.tf("crash.duplicate_mod", &[("mod", id)]),
        CrashKind::IncompatibleMods { .. } => state.t("crash.incompatible_mods"),
        CrashKind::MixinFailed { mod_id } => state.tf("crash.mixin", &[("mod", mod_id)]),
        CrashKind::ModCrashed { name } => state.tf("crash.mod", &[("mod", name)]),
        CrashKind::WrongVersion { class, used_by, part_of } => match (used_by, part_of) {
            (Some(user), Some(part)) if user == part => {
                state.tf("crash.broken_mod", &[("mod", user), ("class", class)])
            }
            (Some(user), Some(part)) => {
                state.tf("crash.wrong_version", &[("mod", user), ("part", part)])
            }
            (Some(user), None) => state.tf("crash.needs_class", &[("mod", user), ("class", class)]),
            (None, _) => state.tf("crash.wrong_class", &[("class", class)]),
        },
        CrashKind::BrokenEntity { name, place } => at("crash.entity", name, place),
        CrashKind::BrokenBlock { name, place } => at("crash.block", name, place),
        CrashKind::HungAtExit { threads } => {
            state.tf("crash.hung_at_exit", &[("threads", &threads.join(", "))])
        }
        CrashKind::Hung => state.t("crash.hung"),
        CrashKind::DiskFull => state.t("crash.disk_full"),
        CrashKind::NoAccess { path } => state.tf("crash.no_access", &[("path", path)]),
        CrashKind::JavaBroken { in_g1: true } => state.t("crash.java_g1"),
        CrashKind::JavaBroken { in_g1: false } => state.t("crash.java_broken"),
        CrashKind::NativeCode { module } => state.tf("crash.native", &[("module", module)]),
        CrashKind::Vanished => state.t("crash.vanished"),
    }
}

impl XcVoxelShell {
    /// Apply what the crash analysis suggests and start again, or show where to look.
    fn fix_crash(&mut self, id: &str, action: &CrashAction, cx: &mut Context<Self>) {
        match action {
            CrashAction::UseOpenGl => {
                self.state.set_instance_graphics(id, GraphicsBackend::OpenGl);
            }
            CrashAction::ShowMods => {
                return self.open_instance(id, InstanceTab::Content(ContentKind::Mod), cx);
            }
            CrashAction::IncreaseMemory => {
                let mut memory = self.state.game_options(id).memory;
                memory.max_mb += 2048;
                self.state.edit_settings(id, |settings| settings.game.memory = Some(memory));
            }
            CrashAction::UseZgc => {
                let mut arguments = self.state.game_options(id).arguments;
                arguments.preset = JvmPreset::GenerationalZgc;
                self.state.edit_settings(id, |settings| settings.game.arguments = Some(arguments));
            }
            CrashAction::UseAutomaticJava => {
                self.state.edit_settings(id, |settings| settings.game.java = None);
            }
        }
        self.play_instance(id, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_lines_are_broken_between_words() {
        let cut = |line: &str, columns| -> Vec<String> {
            pieces(line, columns).map(|part| line[part].to_string()).collect()
        };
        assert_eq!(cut("", 5), [""]);
        assert_eq!(cut("short", 5), ["short"]);
        assert_eq!(cut("one two three", 9), ["one two ", "three"]);
        // Not after the first few characters, and never inside one.
        assert_eq!(cut("at com.example.Game", 9), ["at com.ex", "ample.Gam", "e"]);
        assert_eq!(cut("äöüäöü", 4), ["äöüä", "öü"]);
    }

    #[test]
    fn regex_and_plain_log_matchers_handle_valid_and_invalid_patterns() {
        let (plain, err) = build_matcher("ERROR", false);
        assert!(err.is_none());
        assert!(plain.is_match("[main/error] boom"));
        assert!(!plain.is_match("[main/info] ok"));

        let (re, err) = build_matcher(r"chunk\s+\d+", true);
        assert!(err.is_none());
        assert!(re.is_match("Loaded CHUNK 42"));
        assert!(!re.is_match("Loaded chunk abc"));

        let (bad, err) = build_matcher(r"[unclosed", true);
        assert!(err.is_some());
        assert!(bad.matches_all());
    }

    #[test]
    fn diagnosis_jump_highlight_holds_then_fades_over_five_seconds() {
        assert_eq!(highlight_strength_at(Duration::ZERO, true), 1.0);
        assert_eq!(highlight_strength_at(Duration::from_secs(4), true), 1.0);
        let fading = highlight_strength_at(Duration::from_millis(4700), true);
        assert!(fading > 0.0 && fading < 1.0, "expected partial fade, got {fading}");
        assert_eq!(highlight_strength_at(Duration::from_secs(5), true), 0.0);

        // With motion disabled, holds at full strength for 5s and snaps off cleanly.
        assert_eq!(highlight_strength_at(Duration::from_millis(4999), false), 1.0);
        assert_eq!(highlight_strength_at(Duration::from_secs(5), false), 0.0);
    }
}
