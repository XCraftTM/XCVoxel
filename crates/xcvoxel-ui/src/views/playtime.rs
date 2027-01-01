//! When and how long the user played.

use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, FontWeight, SharedString, Task, Window, div, px, relative,
};
use xcvoxel_core::{PlaySession, day_starts, local_time, month_starts, unix_now};
use xcvoxel_db::DbResult;

use crate::backend;
use crate::components::{
    PAGE_PADDING, bar, button, card, empty_state, hint, icon_plate, list_card, page_title,
    pressable, section_title, segmented, setting_row, title_link, u,
};
use crate::dialogs;
use crate::shell::XcVoxelShell;
use crate::state::LauncherState;
use crate::views::screenshots::MONTHS;

const CHART_HEIGHT: f32 = 180.0;
const WEEKDAYS: [&str; 7] = [
    "weekday.monday",
    "weekday.tuesday",
    "weekday.wednesday",
    "weekday.thursday",
    "weekday.friday",
    "weekday.saturday",
    "weekday.sunday",
];

/// The last days or months.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Period {
    Week,
    Month,
    Year,
}

const PERIODS: [(Period, &str); 3] = [
    (Period::Week, "playtime.week"),
    (Period::Month, "playtime.month"),
    (Period::Year, "playtime.year"),
];

impl Period {
    /// When its days or months start.
    fn starts(self, now: i64) -> Vec<i64> {
        match self {
            Self::Week => day_starts(now, 7),
            Self::Month => day_starts(now, 30),
            Self::Year => month_starts(now, 12),
        }
    }

    /// Text below the day or month at `ix` of `count`.
    fn label(self, start: i64, ix: usize, count: usize, state: &LauncherState) -> SharedString {
        match self {
            Self::Week => weekday(start, state),
            // Not every day has room for one.
            Self::Month if !(count - 1 - ix).is_multiple_of(5) => SharedString::default(),
            Self::Month => local_time(start, &state.t("time.day")).into(),
            Self::Year => month(start, state).chars().take(3).collect::<String>().into(),
        }
    }

    /// The day or month as a whole.
    fn name(self, start: i64, state: &LauncherState) -> String {
        match self {
            Self::Week | Self::Month => {
                format!("{}, {}", weekday(start, state), state.date(start))
            }
            Self::Year => format!("{} {}", month(start, state), local_time(start, "%Y")),
        }
    }
}

fn weekday(at: i64, state: &LauncherState) -> SharedString {
    let day = local_time(at, "%u").parse::<usize>().unwrap_or(1);
    state.t(WEEKDAYS[(day - 1).min(6)])
}

fn month(at: i64, state: &LauncherState) -> SharedString {
    let month = local_time(at, "%-m").parse::<usize>().unwrap_or(1);
    state.t(MONTHS[(month - 1).min(11)])
}

/// Seconds of each instance in each day or month, those played longest first.
fn times(sessions: &[PlaySession], starts: &[i64]) -> Vec<(String, Vec<i64>)> {
    let mut times: Vec<(String, Vec<i64>)> = Vec::new();
    for session in sessions {
        let ends = starts.iter().skip(1).copied().chain([i64::MAX]);
        let parts = starts.iter().zip(ends).map(|(from, to)| session.seconds_between(*from, to));
        let place = times.iter().position(|(id, _)| *id == session.instance_id);
        let place = place.unwrap_or_else(|| {
            times.push((session.instance_id.clone(), vec![0; starts.len()]));
            times.len() - 1
        });
        for (sum, part) in times[place].1.iter_mut().zip(parts) {
            *sum += part;
        }
    }
    let total = |parts: &[i64]| parts.iter().sum::<i64>();
    times.retain(|(_, parts)| total(parts) > 0);
    times.sort_by_key(|(_, parts)| std::cmp::Reverse(total(parts)));
    times
}

pub struct PlaytimePage {
    shell: Entity<XcVoxelShell>,
    period: Period,
    /// The chart only shows this instance.
    chosen: Option<String>,
    seen: Option<u64>,
    /// Every recorded game.
    sessions: Option<Vec<PlaySession>>,
    /// Seconds nobody knows the days of, because they came from another launcher or a copy.
    undated: i64,
    load: Option<Task<()>>,
}

impl PlaytimePage {
    pub fn new(shell: Entity<XcVoxelShell>) -> Self {
        let period = Period::Week;
        Self { shell, period, chosen: None, seen: None, sessions: None, undated: 0, load: None }
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let revision = self.shell.read(cx).state.files_revision;
        if self.seen == Some(revision) {
            return;
        }
        self.seen = Some(revision);
        self.load = Some(backend::run_blocking(
            cx,
            |launcher| {
                let db = launcher.db();
                let sessions = db.play_sessions(0)?;
                let all: i64 = db.list_instances()?.iter().map(|inst| inst.playtime_secs).sum();
                let dated: i64 = sessions.iter().map(|game| game.ended_at - game.started_at).sum();
                Ok((sessions, all - dated))
            },
            |this, result: DbResult<_>, cx| match result {
                Ok((sessions, undated)) => {
                    this.sessions = Some(sessions);
                    this.undated = undated;
                }
                Err(err) => this.shell.update(cx, |shell, cx| {
                    shell.state.notify_error("playtime.failed", &err.into());
                    cx.notify();
                }),
            },
        ));
    }

    /// One bar for each day or month. The longest says how long it is, the others do so under the
    /// mouse.
    fn chart(
        &self,
        starts: &[i64],
        times: &[(String, Vec<i64>)],
        state: &LauncherState,
    ) -> impl IntoElement + use<> {
        let p = state.palette;
        let totals: Vec<i64> =
            (0..starts.len()).map(|ix| times.iter().map(|(_, parts)| parts[ix]).sum()).collect();
        let longest = totals.iter().copied().max().unwrap_or_default();
        let longest_at = totals.iter().rposition(|total| *total == longest);
        let count = starts.len();
        let period = self.period;
        let bars = starts.iter().zip(&totals).enumerate().map(|(ix, (start, total))| {
            let name = period.name(*start, state);
            let time = match total {
                0 => state.t("playtime.nothing"),
                secs => state.duration(*secs),
            };
            let mut lines = vec![format!("{name}: {time}")];
            let parts = times.iter().filter(|(_, parts)| parts[ix] > 0);
            lines.extend(parts.filter(|_| times.len() > 1).map(|(id, parts)| {
                let name = state.instance(id).map_or("", |inst| &inst.name);
                format!("{name}: {}", state.duration(parts[ix]))
            }));
            let share = *total as f32 / longest.max(1) as f32;
            let group = SharedString::from(format!("bar-{ix}"));
            let value = (Some(ix) == longest_at && *total > 0).then(|| {
                h_flex()
                    .w_full()
                    // Often wider than the bar, but it has to stay on the card.
                    .map(|line| match ix {
                        0 => line.justify_start(),
                        ix if ix + 1 == count => line.justify_end(),
                        _ => line.justify_center(),
                    })
                    .text_size(u(12.0))
                    .text_color(p.text_secondary)
                    .whitespace_nowrap()
                    .child(time.clone())
            });
            v_flex()
                .id(("bar", ix))
                .group(group.clone())
                .flex_1()
                .min_w_0()
                .items_center()
                .aria_label(lines[0].clone())
                .tooltip(move |window, cx| {
                    let lines = lines.clone();
                    let text = move |_: &mut Window, _: &mut gpui_kit::App| {
                        v_flex().children(lines.iter().cloned().map(SharedString::from))
                    };
                    Tooltip::element(text).build(window, cx)
                })
                .child(
                    v_flex()
                        .w_full()
                        .h(u(CHART_HEIGHT))
                        .justify_end()
                        .items_center()
                        .gap(u(4.0))
                        .children(value)
                        .when(*total > 0, |column| {
                            column.child(
                                div()
                                    .flex_none()
                                    .w(relative(0.7))
                                    .max_w(u(44.0))
                                    // Leaves room for the text above the longest one.
                                    .h(u((share * (CHART_HEIGHT - 24.0)).max(3.0)))
                                    .rounded_t(px(4.0))
                                    .bg(p.accent_aqua)
                                    .group_hover(group, move |s| s.bg(p.accent_aqua_hover)),
                            )
                        }),
                )
                .child(
                    div()
                        .w_full()
                        .h(u(26.0))
                        .pt(u(6.0))
                        .border_t_1()
                        .border_color(p.border_default)
                        .text_center()
                        .text_size(u(12.0))
                        .text_color(p.text_muted)
                        .whitespace_nowrap()
                        .child(period.label(*start, ix, count, state)),
                )
        });
        div().flex().w_full().children(bars)
    }

    /// Says why the library shows more time than this page, and removes that time.
    fn undated(&self, state: &LauncherState, cx: &Context<Self>) -> impl IntoElement + use<> {
        let time = state.duration(self.undated);
        let title = state.tf("playtime.undated", &[("time", &time)]);
        let labels = [
            state.tf("playtime.undated_remove", &[("time", &time)]),
            state.t("playtime.undated_remove_hint"),
            state.t("action.remove"),
            state.t("action.cancel"),
        ];
        let shell = self.shell.clone();
        let remove = button("remove-undated").label(state.t("action.remove")).on_click(
            cx.listener(move |_, _, window, cx| {
                let [title, body, ok, cancel] = labels.clone();
                let shell = shell.clone();
                let forget = move |_: &mut Window, cx: &mut gpui_kit::App| {
                    shell.update(cx, |shell, cx| {
                        shell.state.forget_undated_playtime();
                        cx.notify();
                    });
                };
                dialogs::confirm(title, body, ok, cancel, forget, window, cx);
            }),
        );
        let explanation = Some(state.t("playtime.undated_hint"));
        card(state.palette).child(setting_row(title, explanation, remove, state.palette))
    }

    /// The instances with their share of the time. A click shows only one of them in the chart.
    fn instances(
        &self,
        times: &[(String, Vec<i64>)],
        state: &LauncherState,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = state.palette;
        let total = |parts: &[i64]| parts.iter().sum::<i64>();
        let longest = times.first().map_or(1, |(_, parts)| total(parts));
        let rows = times.iter().enumerate().filter_map(|(ix, (id, parts))| {
            let inst = state.instance(id)?;
            let (name, time) = (SharedString::from(inst.name.clone()), total(parts));
            let marked = self.chosen.as_ref() == Some(id);
            let (for_title, for_row) = (id.clone(), id.clone());
            let title = title_link(("played-title", ix), name.clone(), p).on_click(cx.listener(
                move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.shell.update(cx, |shell, cx| {
                        shell.open_instance_default(&for_title, cx);
                    });
                },
            ));
            let share = div().w_full().h(u(6.0)).rounded_full().bg(p.bg_input).child(
                div()
                    .h_full()
                    .rounded_full()
                    .w(relative(time as f32 / longest as f32))
                    .bg(p.accent_aqua),
            );
            let row = bar(pressable(("played", ix), name, p), marked, p)
                .aria_selected(marked)
                .h(u(54.0))
                .child(icon_plate(&inst.icon_key, &inst.plate, 36.0, p))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(u(6.0))
                        .child(h_flex().child(title))
                        .child(share),
                )
                .child(
                    h_flex()
                        .flex_none()
                        .w(u(130.0))
                        .justify_end()
                        .text_color(p.text_secondary)
                        .child(state.duration(time)),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let chosen = this.chosen.take().filter(|id| *id == for_row);
                    this.chosen = chosen.is_none().then(|| for_row.clone());
                    cx.notify();
                }));
            Some(row)
        });
        list_card(p).children(rows)
    }
}

/// Games that run right now are played as well, but only saved at their end.
fn running(state: &LauncherState, now: i64) -> impl Iterator<Item = PlaySession> {
    let is_recorded = state.config.playtime.record;
    let runs = state.runs.iter().filter(move |(_, run)| is_recorded && run.is_running());
    runs.filter_map(move |(id, run)| {
        let started_at = run.started_at?;
        Some(PlaySession { instance_id: id.clone(), started_at, ended_at: now })
    })
}

impl Render for PlaytimePage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh(cx);
        let state = &self.shell.read(cx).state;
        let p = state.palette;
        let Some(sessions) = &self.sessions else {
            return div().into_any_element();
        };
        let now = unix_now();
        let sessions: Vec<_> = sessions.iter().cloned().chain(running(state, now)).collect();
        let starts = self.period.starts(now);
        let times = times(&sessions, &starts);
        // It may not have been played in another period.
        let chosen = times.iter().find(|(id, _)| self.chosen.as_ref() == Some(id));
        let shown = chosen.map_or(times.as_slice(), std::slice::from_ref);

        let total = shown.iter().flat_map(|(_, parts)| parts).sum::<i64>();
        let played = (0..starts.len()).filter(|ix| shown.iter().any(|(_, parts)| parts[*ix] > 0));
        let numbers = [played.count().to_string(), starts.len().to_string()];
        let key = if self.period == Period::Year { "playtime.months" } else { "playtime.days" };
        let mut facts = vec![state.tf(key, &[("n", &numbers[0]), ("all", &numbers[1])])];
        let name = chosen.and_then(|(id, _)| state.instance(id)).map(|inst| inst.name.clone());
        facts.splice(0..0, name.map(SharedString::from));

        let this = cx.entity();
        let periods = segmented(
            "playtime-period",
            PERIODS.map(|(_, key)| state.t(key)),
            PERIODS.iter().position(|(period, _)| *period == self.period),
            p,
            move |ix, _, cx| {
                this.update(cx, |this, cx| {
                    this.period = PERIODS[*ix].0;
                    cx.notify();
                });
            },
        );
        let undated = (self.undated > 0).then(|| self.undated(state, cx));
        let body: AnyElement = match times.is_empty() {
            true => {
                let recorded = state.config.playtime.record;
                let key = if recorded { "playtime.empty" } else { "playtime.off" };
                let empty = empty_state(IconName::ChartColumn, state.t(key), None, None, p);
                v_flex().child(div().h(u(320.0)).child(empty)).children(undated).into_any_element()
            }
            false => v_flex()
                .gap(u(28.0))
                .child(
                    card(p)
                        .p(u(20.0))
                        .gap(u(18.0))
                        .child(
                            v_flex()
                                .child(
                                    div()
                                        .text_size(u(26.0))
                                        .line_height(u(34.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(state.duration(total)),
                                )
                                .child(hint(facts.join(" · "), p)),
                        )
                        .child(self.chart(&starts, shown, state)),
                )
                .children(undated)
                .child(
                    v_flex()
                        .gap(u(12.0))
                        .child(section_title(state.t("playtime.instances"), p))
                        .child(self.instances(&times, state, cx)),
                )
                .into_any_element(),
        };
        v_flex()
            .id("playtime")
            .size_full()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .px(u(PAGE_PADDING))
                    .pt(u(24.0))
                    .pb(u(32.0))
                    .gap(u(20.0))
                    .child(
                        h_flex()
                            .justify_between()
                            .child(page_title(state.t("nav.playtime"), p))
                            .child(periods),
                    )
                    .child(body),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_is_added_up_by_day_and_instance() {
        let played = |id: &str, started_at, ended_at| PlaySession {
            instance_id: id.into(),
            started_at,
            ended_at,
        };
        let sessions = [
            played("a", 50, 120),
            played("b", 110, 160),
            played("a", 180, 230),
            played("b", 230, 400),
            // Before all of it.
            played("c", 10, 90),
        ];
        let expected = [("b".to_string(), vec![50, 170]), ("a".to_string(), vec![40, 30])];
        assert_eq!(times(&sessions, &[100, 200]), expected);
        assert!(times(&[], &[100]).is_empty());
    }
}
