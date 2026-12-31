//! Removes private data from logs and uploads them to mclo.gs.

use std::sync::LazyLock;

use regex::Regex;
use serde::Deserialize;
use xcvoxel_net::NetClient;

use crate::error::{LaunchError, LaunchResult};

const UPLOAD_URL: &str = "https://api.mclo.gs/1/log";
// Limits published by the service.
const MAX_BYTES: usize = 10 * 1024 * 1024;
const MAX_LINES: usize = 25_000;

/// `IP` and `BYTE` in a pattern stand for an IPv4 address and one of its numbers.
static RULES: LazyLock<Vec<(Regex, &str)>> = LazyLock::new(|| {
    const BYTE: &str = r"(?:25[0-5]|2[0-4]\d|1\d\d|[1-9]?\d)";
    let address = format!(r"{BYTE}(?:\.{BYTE}){{3}}");
    [
        // Session tokens in every form the game prints them.
        (r"eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]+(\.[A-Za-z0-9_-]*)?", "***"),
        (r"(?i)(--(?:accessToken|session|clientId|xuid)[= ])\S+", "$1***"),
        (r"(?i)(-D(?:https?\.proxyPassword|java\.net\.socks\.password)=)\S+", "$1***"),
        (r"(?i)(token:)[^\s:)]+(:?)", "$1***$2"),
        // Home folders contain the user's name.
        (r"(?i)([a-z]:[\\/]+users[\\/]+)[^\\/\r\n]+", "$1***"),
        (r"(/(?:home|Users)/)[^/\s]+", "$1***"),
        // IPv4 addresses look like version numbers, so something else has to give them away: a
        // port, the words before them, how Java writes them, or a first number versions never have.
        (r"\bIP(:\d+|/\d+)", "***.***.***.***$1"),
        (
            r"(?i)((?:connect\w* (?:to|from|with)|address|host\w*|server|\bip)\W{1,3})IP\b",
            "$1***.***.***.***",
        ),
        (r"(?m)/IP([^/\w.-]|\.?$)", "/***.***.***.***$1"),
        (r"\b(?:25[0-5]|2[0-4]\d|1[013-9]\d|12[0-689])(?:\.BYTE){3}\b", "***.***.***.***"),
        (r"(?i)\b(?:[0-9a-f]{1,4}:){5,7}[0-9a-f]{1,4}\b", "***"),
        // Short IPv6 addresses: public ones, and those of the own network.
        (
            r"(?i)\b(?:[23][0-9a-f]{3}|fe[89ab][0-9a-f]|f[cd][0-9a-f]{2})(?::[0-9a-f]{1,4})*::(?:[0-9a-f]{1,4}(?::[0-9a-f]{1,4})*)?",
            "***",
        ),
        (r"[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+\.[A-Za-z]{2,}", "***@***"),
    ]
    .into_iter()
    .map(|(pattern, replacement)| {
        let pattern = pattern.replace("IP", &address).replace("BYTE", BYTE);
        (Regex::new(&pattern).expect("valid regex"), replacement)
    })
    .collect()
});

/// Remove tokens, user names in paths, addresses and other given secrets.
pub fn scrub_log(log: &str, secrets: &[&str]) -> String {
    let mut text = log.to_string();
    for secret in secrets.iter().filter(|secret| secret.len() >= 4) {
        text = text.replace(secret, "***");
    }
    for (regex, replacement) in RULES.iter() {
        text = regex.replace_all(&text, *replacement).into_owned();
    }
    text
}

/// Keep the end of a log, which is where the problem is.
fn shorten(log: &str) -> &str {
    let mut start = log
        .rmatch_indices('\n')
        .nth(MAX_LINES)
        .map_or(0, |(index, _)| index + 1)
        .max(log.len().saturating_sub(MAX_BYTES));
    while !log.is_char_boundary(start) {
        start += 1;
    }
    &log[start..]
}

#[derive(Deserialize)]
struct UploadAnswer {
    success: bool,
    url: Option<String>,
    error: Option<String>,
}

/// Upload an already scrubbed log and return its public address.
pub async fn share_log(net: &NetClient, scrubbed: &str) -> LaunchResult<String> {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("content", shorten(scrubbed))
        .finish();
    let headers =
        vec![("Content-Type".to_string(), "application/x-www-form-urlencoded".to_string())];
    let (status, _, answer) = net
        .request_raw("POST", UPLOAD_URL, &headers, Some(body.into_bytes()), 64 * 1024, &|_| false)
        .await?;
    let answer: UploadAnswer = serde_json::from_slice(&answer)
        .map_err(|_| LaunchError::LogUpload(format!("HTTP {status}")))?;
    match answer.url {
        Some(url) if answer.success => Ok(url),
        _ => Err(LaunchError::LogUpload(answer.error.unwrap_or_else(|| format!("HTTP {status}")))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_data_is_removed() {
        let log = concat!(
            "--accessToken abc123 --version 26.4.1.5\n",
            "Setting user: Steve (token:eyJhbGciOiJSUzI1NiJ9.eyJ4dWlkIjoiMSJ9.sig-x)\n",
            "Loading C:\\Users\\Jane Doe\\AppData and /home/jane/.local\n",
            "Connecting to 203.0.113.9:25565, mail jane@example.org\n",
            "loader 0.16.9, 1.20.1, my-secret-word\n",
        );
        let clean = scrub_log(log, &["my-secret-word"]);
        for private in [
            "abc123",
            "eyJ4dWlk",
            "Jane Doe",
            "jane",
            "203.0.113.9",
            "my-secret-word",
            "example.org",
        ] {
            assert!(!clean.contains(private), "{private} is still in: {clean}");
        }
        for useful in ["26.4.1.5", "0.16.9", "1.20.1", ":25565", "Steve", r"\AppData"] {
            assert!(clean.contains(useful), "{useful} is missing in: {clean}");
        }
    }

    #[test]
    fn addresses_are_told_from_version_numbers() {
        for private in [
            "Connecting to 93.184.216.34, 25565",
            "Can't resolve address: 93.184.216.34",
            "java.net.UnknownHostException: play.example.org/93.184.216.34",
            "Steve[/93.184.216.34] lost connection",
            "kicked by 203.0.113.9.",
            "Connecting to 2001:db8::1, 25565",
            "Connecting to [2a02:8071:b783::17]:25565",
            "reached fe80::1c2d:3e4f:5a6b:7c8d%12",
        ] {
            let clean = scrub_log(private, &[]);
            assert!(clean.contains("***"), "{clean}");
            for part in ["184.216", "0.113", "db8", "b783", "::1"] {
                assert!(!clean.contains(part), "{clean}");
            }
        }
        for useful in [
            "- create 6.0.4.2",
            "Forge 14.23.5.2859, MCP 9.42",
            "Loading libraries/net/neoforged/neoforge/26.4.1.5/neoforge-26.4.1.5.jar",
            "Bound to 127.0.0.1 at 12:34:56",
            "java.lang.NoSuchMethodError: net.Feed::add",
            "Abc::def 2024:12:31",
        ] {
            assert_eq!(scrub_log(useful, &[]), useful);
        }
    }

    #[test]
    fn long_logs_keep_their_end() {
        let log: String = (0..MAX_LINES + 10).map(|i| format!("ü{i}\n")).collect();
        let short = shorten(&log);
        assert!(short.ends_with(&format!("ü{}\n", MAX_LINES + 9)));
        assert!(short.lines().count() <= MAX_LINES);
        assert_eq!(shorten("short"), "short");
    }
}
