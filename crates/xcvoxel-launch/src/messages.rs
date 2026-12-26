//! Reads the log of a game: its messages, how bad they are, and which of them are alike.

use std::collections::HashMap;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    #[default]
    Info,
    Warning,
    Error,
}

/// The beginning of a message, such as `[12:00:00] [main/WARN] (sodium) Text`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header<'a> {
    pub level: Level,
    /// Who wrote it, if the log says so.
    pub logger: Option<&'a str>,
    pub text: &'a str,
}

fn level(name: &str) -> Option<Level> {
    match name {
        "TRACE" | "DEBUG" | "INFO" | "FINE" | "CONFIG" => Some(Level::Info),
        "WARN" | "WARNING" => Some(Level::Warning),
        "ERROR" | "FATAL" | "SEVERE" => Some(Level::Error),
        _ => None,
    }
}

impl<'a> Header<'a> {
    /// `None` for lines that go on with the message before, such as those of a stack trace.
    pub fn parse(line: &'a str) -> Option<Self> {
        // Before 1.7: `2013-07-10 12:00:00 [INFO] [STDOUT] Text`.
        if line.as_bytes().first()?.is_ascii_digit() {
            let (date, rest) = line.split_once(" [")?;
            let (name, text) = rest.split_once(']')?;
            let level = level(name).filter(|_| date.len() == 19)?;
            return Some(Self { level, logger: None, text: text.trim_start() });
        }
        let (_, rest) = line.strip_prefix('[')?.split_once("] [")?;
        let (thread, rest) = rest.split_once(']')?;
        let level = level(thread.rsplit_once('/')?.1)?;
        let rest = rest.trim_start();
        // Forge: `[logger/MARKER]: Text`, Fabric: `(logger) Text`, Minecraft: `: Text`.
        let (logger, text) = match rest.chars().next() {
            Some('[') => rest[1..].split_once("]: ").unwrap_or(("", rest)),
            Some('(') => rest[1..].split_once(") ").unwrap_or(("", rest)),
            _ => ("", rest),
        };
        let logger = logger.split('/').next().filter(|name| !name.is_empty());
        Some(Self { level, logger, text: text.trim_start_matches([':', ' ']) })
    }
}

/// Messages that say the same about different things.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageGroup {
    pub level: Level,
    /// The first of them.
    pub text: String,
    pub logger: Option<String>,
    /// Lines below the first one, such as a stack trace.
    pub details: Vec<String>,
    pub count: usize,
    /// Where the first one is in the log.
    pub line: usize,
    /// Almost every game writes it, and nothing is wrong.
    pub is_harmless: bool,
}

/// Parts of messages that are no reason to worry.
const HARMLESS: [&str; 34] = [
    "you can ignore this message",
    "cancelled mixin",
    "force-disabling mixin",
    "force disabled",
    "@mixin target",
    "error loading class: ",
    "missing sound for event",
    "unable to load font",
    "program match for ",
    "does not provide recipes to jei",
    "has a broken icon",
    "invalid mod icon",
    "force-reloading texture",
    "found in namespace directory, rejecting",
    "using jvm pipeline",
    "unable to play empty soundevent",
    "ignoring player info update",
    "limits mip level",
    "client disconnected with reason",
    "can't ping",
    "missing block model",
    "missing model for variant",
    "ambiguity between arguments",
    "update check",
    "this is not necessarily an issue",
    "applied one or more workarounds",
    "error reading pack metadata, attempting fallback",
    "assets url",
    "no key layers in maplike",
    "failed to fetch user properties",
    "failed to retrieve profile key pair",
    "could not authorize you against realms",
    "couldn't connect to realms",
    "is missing a language",
];

/// Text without what differs between similar messages: names, paths and numbers.
fn shape(text: &str) -> String {
    let is_name = |word: &str| {
        let inner = word.trim_end_matches(['.', ',', ':', ';', ')', '!']);
        inner.contains(['.', '/', '\\', ':', '_', '\'', '"', '$', '@', '#', '=', '['])
            || inner.bytes().any(|byte| byte.is_ascii_digit())
            || inner.chars().skip(1).any(char::is_uppercase)
    };
    let words = text.split_whitespace().take(24);
    let words: Vec<&str> = words.map(|word| if is_name(word) { "*" } else { word }).collect();
    words.join(" ")
}

/// Whether only a single word is different, such as the name of a mod.
fn is_alike(one: &str, other: &str) -> bool {
    const ENOUGH_WORDS: usize = 5;
    let (one, other): (Vec<&str>, Vec<&str>) =
        (one.split(' ').collect(), other.split(' ').collect());
    one.len() == other.len()
        && one.len() >= ENOUGH_WORDS
        && one.iter().zip(&other).filter(|(a, b)| a != b).count() <= 1
}

/// Put together all warnings and errors that are alike. The worst come first, then the most
/// frequent, and at the end those nobody has to care about.
pub fn group_messages<'a>(lines: impl IntoIterator<Item = &'a str>) -> Vec<MessageGroup> {
    const MAX_DETAILS: usize = 40;
    // A log with more kinds of messages than that is only slow to read.
    const MAX_COMPARED: usize = 300;
    let mut groups: Vec<MessageGroup> = Vec::new();
    let mut shapes: Vec<(Level, String)> = Vec::new();
    let mut known: HashMap<(Level, String), usize> = HashMap::new();
    // The group of the last message, as long as it is its first one and may have more lines.
    let mut open: Option<usize> = None;
    for (line, text) in lines.into_iter().enumerate() {
        let Some(header) = Header::parse(text) else {
            if let Some(group) = open.map(|ix| &mut groups[ix])
                && group.details.len() < MAX_DETAILS
            {
                group.details.push(text.to_string());
            }
            continue;
        };
        open = None;
        if header.level == Level::Info {
            continue;
        }
        let key = (header.level, shape(header.text));
        let same = known.get(&key).copied().or_else(|| {
            let mut others = shapes.iter().take(MAX_COMPARED);
            others.position(|(level, other)| *level == header.level && is_alike(other, &key.1))
        });
        known.entry(key.clone()).or_insert(same.unwrap_or(groups.len()));
        if let Some(ix) = same {
            groups[ix].count += 1;
            continue;
        }
        let lower = header.text.to_lowercase();
        shapes.push(key);
        open = Some(groups.len());
        groups.push(MessageGroup {
            level: header.level,
            text: header.text.to_string(),
            logger: header.logger.map(str::to_string),
            details: Vec::new(),
            count: 1,
            line,
            is_harmless: HARMLESS.iter().any(|part| lower.contains(part)),
        });
    }
    groups.sort_by_key(|group| {
        (group.is_harmless, std::cmp::Reverse((group.level, group.count)), group.line)
    });
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_of_all_loaders_and_ages_are_understood() {
        let read = |line| Header::parse(line).map(|one| (one.level, one.logger, one.text));
        let cases = [
            ("[19:37:22] [main/WARN]: Reference map", (Level::Warning, None, "Reference map")),
            ("[19:37:22] [main/INFO] (sodium) Loaded", (Level::Info, Some("sodium"), "Loaded")),
            (
                "[06Aug2026 12:00:00.123] [Render thread/ERROR] [mixin/APPLY]: Failed",
                (Level::Error, Some("mixin"), "Failed"),
            ),
            (
                "[12:00:00] [Netty IO #1/FATAL] [FML]: Bad [thing]: x",
                (Level::Error, Some("FML"), "Bad [thing]: x"),
            ),
            ("2013-07-10 12:00:00 [SEVERE] Oh no", (Level::Error, None, "Oh no")),
        ];
        for (line, expected) in cases {
            assert_eq!(read(line), Some(expected), "{line}");
        }
        for line in ["", "\tat a.B.c(D.java:1)", "[CHAT] hi", "java.lang.Error: x", "1 [WARN] x"] {
            assert_eq!(read(line), None, "{line}");
        }
    }

    #[test]
    fn similar_messages_are_put_together() {
        let log = "[1:00] [main/WARN]: Reference map 'a.json' for a.mixins.json could not be read. If this is a development environment you can ignore this message
[1:00] [main/WARN]: Reference map 'b.json' for b.mixins.json could not be read. If this is a development environment you can ignore this message
[1:01] [main/INFO]: Fine
[1:02] [main/WARN]: Chunk 12 is slow
[1:02] [main/ERROR]: Could not save world
java.io.IOException: disk
\tat a.B.c(D.java:1)
[1:03] [main/WARN]: Chunk 13 is slow
\tnot part of the first one";
        let groups = group_messages(log.lines());
        let shown: Vec<_> = groups
            .iter()
            .map(|group| (group.line, group.count, group.details.len(), group.is_harmless))
            .collect();
        assert_eq!(shown, [(4, 1, 2, false), (3, 2, 0, false), (0, 2, 0, true)]);

        // Each one is like the first, but not like all others.
        let words = ["a stone", "b stone", "b sand", "a sand"];
        let log = words.map(|words| format!("[1:00] [main/WARN]: Recipe for {words} is gone"));
        let groups = group_messages(log.iter().map(String::as_str));
        assert_eq!(groups.iter().map(|one| one.count).collect::<Vec<_>>(), [3, 1]);
    }
}
