//! Human-readable times and durations in the active UI language.

use xcvoxel_core::LocaleRegistry;

const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// "3 h ago", "yesterday", "2 weeks ago".
pub fn relative_time(locales: &LocaleRegistry, locale: &str, then: i64, now: i64) -> String {
    let age = (now - then).max(0);
    let days = age / DAY;
    let (key, n) = match age {
        ..MINUTE => ("time.just_now", 0),
        MINUTE..HOUR => ("time.minutes_ago", age / MINUTE),
        HOUR..DAY => ("time.hours_ago", age / HOUR),
        _ => match days {
            1 => ("time.yesterday", 1),
            2..14 => ("time.days_ago", days),
            14..60 => ("time.weeks_ago", days / 7),
            60..730 => ("time.months_ago", days / 30),
            _ => ("time.years_ago", days / 365),
        },
    };
    locales.text_with(locale, key, &[("n", &n.to_string())])
}

/// "2 h 5 min", "3 h", "14 min".
pub fn duration(locales: &LocaleRegistry, locale: &str, secs: i64) -> String {
    let (hours, minutes) = (secs / HOUR, secs % HOUR / MINUTE);
    let key = match (hours, minutes) {
        (0, 0) => "time.under_minute",
        (0, _) => "time.minutes",
        (_, 0) => "time.full_hours",
        _ => "time.hours",
    };
    locales.text_with(locale, key, &[("h", &hours.to_string()), ("m", &minutes.to_string())])
}

/// "1.4 GB", "820 MB", "12 KB".
pub fn bytes(count: u64) -> String {
    const KB: f64 = 1024.0;
    let count = count as f64;
    if count >= KB * KB * KB {
        format!("{:.1} GB", count / (KB * KB * KB))
    } else if count >= KB * KB {
        format!("{:.0} MB", count / (KB * KB))
    } else {
        format!("{:.0} KB", count / KB)
    }
}

/// "1.4M", "820K", "95".
pub fn count(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{}K", n / 1_000),
        1_000_000..10_000_000 => format!("{:.1}M", n as f64 / 1e6),
        _ => format!("{}M", n / 1_000_000),
    }
}

/// "306 380 123".
pub fn exact(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (ix, digit) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix).is_multiple_of(3) {
            // Narrow space that keeps the number in one line.
            out.push('\u{202f}');
        }
        out.push(digit);
    }
    out
}

/// Minecraft versions in a short form, such as "1.21 – 1.21.4". `releases` are all versions,
/// newest first.
pub fn version_ranges(releases: &[String], supported: &[String]) -> Vec<String> {
    let mut ranges: Vec<(&str, &str)> = Vec::new();
    let mut open = false;
    for release in releases {
        let fits = supported.contains(release);
        match ranges.last_mut().filter(|_| open) {
            Some((oldest, _)) if fits => *oldest = release,
            _ if fits => ranges.push((release, release)),
            _ => {}
        }
        open = fits;
    }
    ranges.into_iter().map(version_range).collect()
}

/// "1.21 – 1.21.4", or a single version.
pub fn version_range((oldest, newest): (&str, &str)) -> String {
    match oldest == newest {
        true => oldest.to_string(),
        false => format!("{oldest} – {newest}"),
    }
}

/// Minecraft versions one by one, or "1.21.x" where all of a series fit. `releases` are all
/// versions, newest first.
pub fn version_groups(releases: &[String], supported: &[String]) -> Vec<String> {
    let series = |version: &str| version.split('.').take(2).collect::<Vec<_>>().join(".");
    let mut groups = Vec::new();
    for versions in releases.chunk_by(|a, b| series(a) == series(b)) {
        let fits: Vec<_> = versions.iter().filter(|version| supported.contains(version)).collect();
        match fits.len() == versions.len() && fits.len() > 1 {
            true => groups.push(format!("{}.x", series(&versions[0]))),
            false => groups.extend(fits.into_iter().cloned()),
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_time_picks_the_largest_sensible_unit() {
        let reg = LocaleRegistry::load(None, &[]);
        let ago = |secs| relative_time(&reg, "en", 1_000_000_000 - secs, 1_000_000_000);
        assert_eq!(ago(5), "just now");
        assert_eq!(ago(-30), "just now");
        assert_eq!(ago(3 * MINUTE), "3 min ago");
        assert_eq!(ago(5 * HOUR), "5 h ago");
        assert_eq!(ago(DAY + HOUR), "yesterday");
        assert_eq!(ago(13 * DAY), "13 days ago");
        assert_eq!(ago(14 * DAY), "2 weeks ago");
        assert_eq!(ago(60 * DAY), "2 months ago");
        assert_eq!(ago(800 * DAY), "2 years ago");
    }

    #[test]
    fn durations_and_sizes_are_short() {
        let reg = LocaleRegistry::load(None, &[]);
        assert_eq!(duration(&reg, "en", 20), "less than a minute");
        assert_eq!(duration(&reg, "en", 14 * MINUTE + 3), "14 min");
        assert_eq!(duration(&reg, "en", 3 * HOUR + 20), "3 h");
        assert_eq!(duration(&reg, "de", 2 * HOUR + 5 * MINUTE), "2 Std. 5 Min.");
        assert_eq!(bytes(12 * 1024), "12 KB");
        assert_eq!(bytes(820 * 1024 * 1024), "820 MB");
        assert_eq!(bytes(1_503_238_554), "1.4 GB");
    }

    #[test]
    fn counts_stay_short() {
        assert_eq!(count(950), "950");
        assert_eq!(count(12_345), "12K");
        assert_eq!(count(1_450_000), "1.4M");
        assert_eq!(count(123_000_000), "123M");
        assert_eq!(exact(950), "950");
        assert_eq!(exact(1_234_567), "1\u{202f}234\u{202f}567");
    }

    #[test]
    fn neighbouring_versions_become_a_range() {
        let list = |versions: &[&str]| versions.iter().map(|v| v.to_string()).collect::<Vec<_>>();
        let releases = list(&["26.1", "1.21.1", "1.21", "1.20.6", "1.20.1", "1.20"]);
        let ranges = |supported| version_ranges(&releases, &list(supported));
        assert_eq!(ranges(&["1.20.1", "1.21", "1.21.1"]), ["1.21 – 1.21.1", "1.20.1"]);
        assert_eq!(ranges(&["1.20", "1.20.1", "24w14a"]), ["1.20 – 1.20.1"]);
        assert!(ranges(&[]).is_empty());
        let groups = |supported| version_groups(&releases, &list(supported));
        assert_eq!(groups(&["1.20.1", "1.21", "1.21.1", "26.1"]), ["26.1", "1.21.x", "1.20.1"]);
    }
}
