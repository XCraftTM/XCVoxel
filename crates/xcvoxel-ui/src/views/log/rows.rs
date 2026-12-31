//! Which rows of a log are shown, and what of it is selected.
//!
//! Lines are named by their number in the log, which stays the same when old ones are dropped.

use std::cmp::Ordering;
use std::collections::VecDeque;
use std::ops::Range;

use gpui_kit::SharedString;
use xcvoxel_launch::{Header, Level, LogStream};

use crate::state::LogBuffer;

/// A line of the log and the part of it that is shown.
pub type Row = (usize, Range<usize>);

/// Everything the rows depend on besides the log.
#[derive(Debug, Default, PartialEq)]
pub struct Filter {
    pub query: String,
    pub use_regex: bool,
    /// Messages below this level are left out.
    pub level: Level,
    /// Characters in a row while long lines are broken.
    pub columns: Option<usize>,
}

#[derive(Default)]
enum Matcher {
    #[default]
    All,
    Plain(String),
    Regex(regex::Regex),
}

impl Matcher {
    /// What matches everything stands for a search that is wrong, next to what is wrong with it.
    fn new(query: &str, use_regex: bool) -> (Self, Option<String>) {
        if query.is_empty() {
            return (Self::All, None);
        }
        if !use_regex {
            return (Self::Plain(query.to_lowercase()), None);
        }
        match regex::RegexBuilder::new(query).case_insensitive(true).size_limit(1 << 20).build() {
            Ok(regex) => (Self::Regex(regex), None),
            Err(err) => (Self::All, Some(err.to_string())),
        }
    }

    fn is_match(&self, line: &str) -> bool {
        match self {
            Self::All => true,
            Self::Plain(needle) => line.to_lowercase().contains(needle),
            Self::Regex(regex) => regex.is_match(line),
        }
    }
}

/// The rows of a log. Only new lines are looked at when it grows.
#[derive(Default)]
pub struct Rows {
    filter: Filter,
    matcher: Matcher,
    pub regex_error: Option<String>,
    /// Lines that were looked at, and the last one of them.
    lines: Range<usize>,
    last: SharedString,
    /// Levels of these lines. Those of a stack trace have the one of their message.
    levels: VecDeque<Level>,
    /// `None` while each line has its row.
    parts: Option<VecDeque<Row>>,
    /// The widest row, which decides how far the log scrolls sideways.
    widest: Option<usize>,
}

impl Rows {
    pub fn len(&self) -> usize {
        self.parts.as_ref().map_or(self.lines.len(), VecDeque::len)
    }

    pub fn get(&self, row: usize) -> Option<Row> {
        match &self.parts {
            Some(parts) => parts.get(row).cloned(),
            None => (row < self.lines.len()).then_some((self.lines.start + row, 0..usize::MAX)),
        }
    }

    /// The first row that shows a line or one after it.
    pub fn row_of(&self, line: usize) -> usize {
        match &self.parts {
            Some(parts) => parts.partition_point(|row| row.0 < line),
            None => line.saturating_sub(self.lines.start),
        }
    }

    pub fn level(&self, line: usize) -> Level {
        let level = line.checked_sub(self.lines.start).and_then(|ix| self.levels.get(ix));
        level.copied().unwrap_or_default()
    }

    pub fn columns(&self) -> Option<usize> {
        self.filter.columns
    }

    pub fn widest(&self) -> Option<usize> {
        self.widest
    }

    /// Whether this is the log the rows are about. The next start of a game begins a new one.
    pub fn knows(&self, log: &LogBuffer) -> bool {
        let last = self.lines.clone().last().and_then(|last| log.get(last));
        last.is_some_and(|(_, line)| *line == self.last)
    }

    /// Look at new lines, or at all of them after something else changed. Returns how many rows
    /// are gone at the beginning, because the log dropped their lines.
    pub fn update(&mut self, log: &LogBuffer, filter: Filter) -> usize {
        let lines = log.numbers();
        if !self.knows(log) {
            *self = Self { lines: lines.start..lines.start, ..Self::default() };
        }
        let mut new = self.lines.end..lines.end;
        for (stream, line) in new.clone().filter_map(|number| log.get(number)) {
            let before = self.levels.back().copied().unwrap_or_default();
            self.levels.push_back(match (stream, Header::parse(line)) {
                (LogStream::Launcher, _) => Level::Info,
                (_, Some(header)) => header.level,
                (LogStream::Stderr, None) => Level::Error,
                (LogStream::Stdout, None) => before,
            });
        }
        let mut gone = lines.start - self.lines.start;
        self.levels.drain(..gone);

        if filter != self.filter {
            (self.matcher, self.regex_error) = Matcher::new(&filter.query, filter.use_regex);
            let is_whole = matches!(self.matcher, Matcher::All)
                && filter.level == Level::Info
                && filter.columns.is_none();
            self.parts = (!is_whole).then(VecDeque::new);
            (self.filter, self.widest) = (filter, None);
            (new, gone) = (lines.clone(), 0);
        }
        if let Some(parts) = &mut self.parts {
            gone = parts.partition_point(|row| row.0 < lines.start);
            parts.drain(..gone);
        }
        let known = self.parts.as_ref().map_or(new.start - lines.start, VecDeque::len);
        if let Some(parts) = &mut self.parts {
            let columns = self.filter.columns.unwrap_or(usize::MAX);
            for number in new {
                let Some((_, line)) = log.get(number) else { continue };
                let is_shown = self.levels[number - lines.start] >= self.filter.level;
                if is_shown && self.matcher.is_match(line) {
                    parts.extend(pieces(line, columns).map(|part| (number, part)));
                }
            }
        }
        self.last = log.get(lines.end - 1).map(|(_, line)| line.clone()).unwrap_or_default();
        self.lines = lines;

        self.widest = self.widest.and_then(|row| row.checked_sub(gone));
        let from = if self.widest.is_some() { known } else { 0 };
        let candidates = self.widest.into_iter().chain(from..self.len());
        self.widest = candidates.max_by_key(|row| self.width(*row, log));
        gone
    }

    fn width(&self, row: usize, log: &LogBuffer) -> usize {
        match &self.parts {
            Some(parts) => parts[row].1.len(),
            None => log.get(self.lines.start + row).map_or(0, |(_, line)| line.len()),
        }
    }

    /// The selected text. Broken lines are put together again, and those that are filtered out
    /// are not part of it.
    pub fn text(&self, log: &LogBuffer, selected: &Range<Place>) -> String {
        let end = (selected.end.line + 1).min(self.lines.end);
        let mut numbers: Vec<usize> = match &self.parts {
            Some(parts) => {
                let shown = parts.range(self.row_of(selected.start.line)..).map(|row| row.0);
                shown.take_while(|line| *line < end).collect()
            }
            None => (selected.start.line.max(self.lines.start)..end).collect(),
        };
        numbers.dedup();
        let lines = numbers.into_iter().filter_map(|number| {
            let (_, line) = log.get(number)?;
            line.get(selected_part(selected, number, line.len()))
        });
        lines.collect::<Vec<_>>().join("\n")
    }
}

/// A place between two characters of the log.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub line: usize,
    /// Bytes before it in the line.
    pub at: usize,
}

/// What of a line with `len` bytes is selected.
pub fn selected_part(selected: &Range<Place>, line: usize, len: usize) -> Range<usize> {
    let at = |place: Place| match place.line.cmp(&line) {
        Ordering::Less => 0,
        Ordering::Equal => place.at.min(len),
        Ordering::Greater => len,
    };
    at(selected.start)..at(selected.end)
}

/// The word around a place, or what is there instead of one.
pub fn word_at(line: &str, at: usize) -> Range<usize> {
    let kind = |c: char| match c {
        c if c.is_alphanumeric() || c == '_' => 0,
        c if c.is_whitespace() => 1,
        _ => 2,
    };
    // Behind the last character, the last word is meant.
    let (before, after) = line.split_at(at);
    let Some(here) = after.chars().next().or_else(|| before.chars().next_back()).map(kind) else {
        return 0..0;
    };
    let is_other = |c: char| kind(c) != here;
    let start = before.char_indices().rfind(|(_, c)| is_other(*c));
    let start = start.map_or(0, |(ix, c)| ix + c.len_utf8());
    start..at + after.find(is_other).unwrap_or(after.len())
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

#[cfg(test)]
mod tests {
    use super::*;

    fn log(lines: &[&str]) -> LogBuffer {
        let mut log = LogBuffer::default();
        for line in lines {
            log.push_with_limit(LogStream::Stdout, line.to_string(), 0);
        }
        log
    }

    fn search(query: &str) -> Filter {
        Filter { query: query.into(), ..Filter::default() }
    }

    fn place(line: usize, at: usize) -> Place {
        Place { line, at }
    }

    fn shown(rows: &Rows) -> Vec<Row> {
        (0..rows.len()).filter_map(|row| rows.get(row)).collect()
    }

    /// What has to be the same as if all rows were built at once.
    fn state(rows: &Rows, log: &LogBuffer) -> (Vec<Row>, Vec<Level>, Option<usize>) {
        let widest = rows.widest().map(|row| rows.width(row, log));
        (shown(rows), log.numbers().map(|line| rows.level(line)).collect(), widest)
    }

    #[test]
    fn rows_follow_a_log_that_grows_and_drops_lines() {
        let texts = [
            "[10:00:00] [main/INFO]: Started",
            "[10:00:01] [main/WARN]: Slow, and this one is the widest of all",
            "\tat net.minecraft.Main",
            "[10:00:02] [main/ERROR]: Broken",
            "\tat net.minecraft.Other",
        ];
        for filter in [
            || Filter::default(),
            || Filter { level: Level::Warning, ..Filter::default() },
            || Filter { columns: Some(20), ..Filter::default() },
            || Filter { columns: Some(20), ..search("minecraft") },
        ] {
            let (mut log, mut rows) = (LogBuffer::default(), Rows::default());
            for step in 0..60 {
                let (first, before) = (rows.get(0), rows.len());
                for text in texts.iter().cycle().skip(step).take(step % 4 + 1) {
                    log.push_with_limit(LogStream::Stdout, text.to_string(), 20);
                }
                let gone = rows.update(&log, filter());
                let mut fresh = Rows::default();
                fresh.update(&log, filter());
                // A stack trace whose message is gone has no level any more in fresh rows.
                assert_eq!(shown(&rows).last(), shown(&fresh).last());
                let starts_with_message = log.get(log.numbers().start);
                if starts_with_message.is_some_and(|(_, line)| line.starts_with('[')) {
                    assert_eq!(state(&rows, &log), state(&fresh, &log));
                }
                assert!(gone <= before);
                assert_eq!(gone == 0, before == 0 || rows.get(0) == first);
            }
            assert!(log.numbers().start > 0);
        }
    }

    #[test]
    fn another_log_starts_over() {
        let (first, second) = (log(&["[1] [a/ERROR]: x", "y"]), log(&["one", "two", "three"]));
        let mut rows = Rows::default();
        assert!(!rows.knows(&first));
        rows.update(&first, Filter::default());
        assert!(rows.knows(&first) && !rows.knows(&second));
        rows.update(&second, Filter::default());
        assert_eq!((rows.len(), rows.level(0)), (3, Level::Info));
    }

    #[test]
    fn searches_ignore_case() {
        let (plain, _) = Matcher::new("ERROR", false);
        assert!(plain.is_match("[main/error] boom") && !plain.is_match("[main/info] ok"));
        let (regex, _) = Matcher::new(r"chunk\s+\d+", true);
        assert!(regex.is_match("Loaded CHUNK 42") && !regex.is_match("Loaded chunk abc"));
    }

    #[test]
    fn a_wrong_expression_shows_everything_and_says_so() {
        let (log, mut rows) = (log(&["one", "two"]), Rows::default());
        rows.update(&log, Filter { use_regex: true, ..search("t(") });
        assert!(rows.regex_error.is_some() && rows.len() == 2);
        rows.update(&log, Filter { use_regex: true, ..search("^T") });
        assert!(rows.regex_error.is_none());
        assert_eq!(shown(&rows), [(1, 0..3)]);
        assert_eq!((rows.row_of(0), rows.row_of(1), rows.row_of(2)), (0, 0, 1));
    }

    #[test]
    fn selected_text_survives_filters_line_breaks_and_dropped_lines() {
        let mut log = log(&["first line", "second line", "third", "fourth line"]);
        let mut rows = Rows::default();
        rows.update(&log, Filter::default());
        let selected = place(0, 6)..place(3, 6);
        assert_eq!(rows.text(&log, &selected), "line\nsecond line\nthird\nfourth");
        assert_eq!(rows.text(&log, &(place(1, 0)..place(1, 6))), "second");
        rows.update(&log, Filter { columns: Some(4), ..search("line") });
        assert_eq!(rows.text(&log, &selected), "line\nsecond line\nfourth");

        for _ in 0..3 {
            log.push_with_limit(LogStream::Stdout, "new", 5);
        }
        assert_eq!(log.numbers(), 2..7);
        rows.update(&log, Filter::default());
        assert_eq!(rows.text(&log, &selected), "third\nfourth");
        assert_eq!(rows.text(&log, &(place(0, 0)..place(1, 3))), "");
    }

    #[test]
    fn a_double_click_finds_words() {
        let line = "at größe_1, [main]";
        let word = |at: usize| &line[word_at(line, at)];
        assert_eq!((word(0), word(2), word(5)), ("at", " ", "größe_1"));
        assert_eq!((word(line.find(',').unwrap_or(0)), word(line.len())), (",", "]"));
        assert_eq!(word_at("", 0), 0..0);
    }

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
}
