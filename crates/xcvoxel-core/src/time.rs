//! Points in time as Unix seconds, and as the user's clock shows them.

use std::time::{SystemTime, UNIX_EPOCH};

use jiff::civil::DateTime;
use jiff::fmt::strtime;
use jiff::tz::TimeZone;
use jiff::{Span, Timestamp, ToSpan as _};

pub fn unix_now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_secs() as i64)
}

/// Unix seconds of an RFC 3339 timestamp such as `2026-12-08T17:00:43.9+01:00`. Some stores
/// leave out the time zone and mean UTC.
pub fn parse_rfc3339(raw: &str) -> Option<i64> {
    let time = raw.parse::<Timestamp>().or_else(|_| format!("{raw}Z").parse());
    Some(time.ok()?.as_second())
}

/// Date and time where the user is, in a format like `%Y-%m-%d %H:%M`. Empty if the format makes
/// no sense.
pub fn local_time(unix: i64, format: &str) -> String {
    let time = Timestamp::from_second(unix).unwrap_or_default();
    strtime::format(format, &time.to_zoned_datetime(TimeZone::system())).unwrap_or_default()
}

/// Date and time in UTC, in a format like `%Y%m%d`. Empty if the format makes no sense.
pub fn utc_time(unix: i64, format: &str) -> String {
    let time = Timestamp::from_second(unix).unwrap_or_default();
    strtime::format(format, &time.to_zoned_datetime(TimeZone::UTC)).unwrap_or_default()
}

/// Unix seconds of a date and time where the user is, in a format like `%Y-%m-%d %H:%M`.
pub fn parse_local_time(raw: &str, format: &str) -> Option<i64> {
    let time = DateTime::strptime(format, raw).ok()?;
    Some(time.to_zoned_datetime(TimeZone::system()).ok()?.timestamp().as_second())
}

/// When the last days began where the user is, the oldest first and today at the end.
pub fn day_starts(now: i64, count: usize) -> Vec<i64> {
    starts(now, count, false, |ago| ago.days())
}

/// When the last months began where the user is, the oldest first and this one at the end.
pub fn month_starts(now: i64, count: usize) -> Vec<i64> {
    starts(now, count, true, |ago| ago.months())
}

fn starts(now: i64, count: usize, of_month: bool, span: fn(i64) -> Span) -> Vec<i64> {
    let zone = TimeZone::system();
    let today =
        Timestamp::from_second(now).unwrap_or_default().to_zoned_datetime(zone.clone()).date();
    let last = if of_month { today.first_of_month() } else { today };
    let start = |ago: usize| {
        let day = last.checked_sub(span(ago as i64)).ok()?;
        Some(day.to_zoned_datetime(zone.clone()).ok()?.timestamp().as_second())
    };
    (0..count).rev().filter_map(start).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_store_timestamps() {
        assert_eq!(parse_rfc3339("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339("2026-12-08T17:00:43.905879+00:00"), Some(1_796_749_243));
        assert_eq!(parse_rfc3339("2026-12-08T18:00:43+01:00"), Some(1_796_749_243));
        assert_eq!(parse_rfc3339("2024-02-29T00:00:00"), Some(1_709_164_800));
        for broken in ["", "yesterday", "2026-13-01T00:00:00Z", "2026-12-08"] {
            assert_eq!(parse_rfc3339(broken), None, "{broken}");
        }
    }

    #[test]
    fn local_times_go_both_ways() {
        let format = "%Y-%m-%d_%H.%M.%S";
        let time = parse_local_time("2026-12-23_15.41.22", format).expect("time");
        assert_eq!(local_time(time, format), "2026-12-23_15.41.22");
        assert_eq!(local_time(time, "%d.%m.%Y"), "23.12.2026");
        assert_eq!(parse_local_time("2026-12-23", format), None);
        assert_eq!(local_time(time, "%Y %!"), "");
    }

    #[test]
    fn days_and_months_start_at_midnight() {
        let format = "%Y-%m-%d %H:%M";
        let now = parse_local_time("2026-03-01 00:30", format).expect("time");
        let shown = |starts: Vec<i64>| -> Vec<String> {
            starts.into_iter().map(|start| local_time(start, format)).collect()
        };
        assert_eq!(shown(day_starts(now, 2)), ["2026-02-28 00:00", "2026-03-01 00:00"]);
        let months = ["2026-01-01 00:00", "2026-02-01 00:00", "2026-03-01 00:00"];
        assert_eq!(shown(month_starts(now, 3)), months);
        let year = day_starts(now, 365);
        assert!(year.len() == 365 && year.is_sorted());
    }
}
