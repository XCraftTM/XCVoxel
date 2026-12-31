//! Version requirements in mod metadata: Fabric predicates (`>=1.2 <2`, `~1.4`, `1.2.x`) and
//! Maven ranges (`[1.0,2.0)`), which Forge and NeoForge use. Both have their own order of versions.

use std::cmp::Ordering;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Version {
    numbers: Vec<u64>,
    /// Pre-release identifiers. `None` for a finished release.
    pre: Option<Vec<Identifier>>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Identifier {
    Number(u64),
    Text(String),
}

impl Version {
    fn parse(raw: &str) -> Option<Self> {
        let without_build = raw.trim().split('+').next()?;
        let (main, pre) = match without_build.split_once('-') {
            Some((main, pre)) => (main, Some(pre)),
            None => (without_build, None),
        };
        let numbers: Vec<u64> = main
            .trim_start_matches(['v', 'V'])
            .split('.')
            .map(|part| part.parse().ok())
            .collect::<Option<_>>()?;
        let pre = pre.map(|pre| {
            pre.split(['.', '-'])
                .filter(|part| !part.is_empty())
                .map(|part| match part.parse() {
                    Ok(number) => Identifier::Number(number),
                    Err(_) => Identifier::Text(part.to_ascii_lowercase()),
                })
                .collect()
        });
        Some(Self { numbers, pre })
    }

    fn compare(&self, other: &Self) -> Ordering {
        let len = self.numbers.len().max(other.numbers.len());
        let at = |numbers: &[u64], i: usize| numbers.get(i).copied().unwrap_or(0);
        for i in 0..len {
            let ordering = at(&self.numbers, i).cmp(&at(&other.numbers, i));
            if ordering != Ordering::Equal {
                return ordering;
            }
        }
        match (&self.pre, &other.pre) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(a), Some(b)) => a.cmp(b),
        }
    }
}

/// Whether `version` satisfies `requirement`. Anything that cannot be understood counts as a
/// match, because a wrong warning is worse than a missing one.
pub fn matches(requirement: &str, version: &str) -> bool {
    let requirement = requirement.trim();
    if requirement.is_empty() || requirement == "*" || requirement.contains("${") {
        return true;
    }
    if version == requirement {
        return true;
    }
    if requirement.starts_with(['[', '(']) {
        return maven_ranges_match(requirement, version);
    }
    let Some(version) = Version::parse(version) else {
        return true;
    };
    requirement.split("||").any(|alternative| {
        alternative
            .split([' ', ','])
            .filter(|part| !part.is_empty())
            .all(|part| predicate_matches(part, &version))
    })
}

fn predicate_matches(predicate: &str, version: &Version) -> bool {
    const OPERATORS: [&str; 7] = [">=", "<=", ">", "<", "=", "~", "^"];
    let (operator, operand) = OPERATORS
        .iter()
        .find_map(|op| Some((*op, predicate.strip_prefix(op)?.trim())))
        .unwrap_or(("", predicate));

    // What follows a plus does not count, not even an x at its end.
    let operand = operand.split('+').next().unwrap_or(operand);

    // `1.20.x` and `1.20.*` stand for everything that starts with 1.20.
    if let Some(prefix) = operand.strip_suffix(".x").or_else(|| operand.strip_suffix(".*")) {
        return Version::parse(prefix).is_none_or(|prefix| {
            let is_one = same_prefix(&prefix, version, prefix.numbers.len());
            let ordering = version.compare(&prefix);
            match operator {
                ">=" => is_one || ordering == Ordering::Greater,
                "<=" => is_one || ordering == Ordering::Less,
                ">" => !is_one && ordering == Ordering::Greater,
                "<" => !is_one && ordering == Ordering::Less,
                _ => is_one,
            }
        });
    }
    // Mod authors write `<2.0-` to also exclude pre-releases of 2.0.
    let operand = operand.strip_suffix('-').map_or(operand.to_string(), |base| format!("{base}-0"));
    let Some(wanted) = Version::parse(&operand) else {
        return true;
    };
    let ordering = version.compare(&wanted);
    match operator {
        ">=" => ordering != Ordering::Less,
        "<=" => ordering != Ordering::Greater,
        ">" => ordering == Ordering::Greater,
        "<" => ordering == Ordering::Less,
        // Same minor version / same major version, not older.
        "~" => ordering != Ordering::Less && same_prefix(&wanted, version, 2),
        "^" => ordering != Ordering::Less && same_prefix(&wanted, version, 1),
        _ => ordering == Ordering::Equal,
    }
}

fn same_prefix(a: &Version, b: &Version, len: usize) -> bool {
    let at = |v: &Version, i: usize| v.numbers.get(i).copied().unwrap_or(0);
    (0..len).all(|i| at(a, i) == at(b, i))
}

/// A part of a version in the order Maven gives them. Everything up to `Snapshot` comes before the
/// finished release, everything after `Release` is newer.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum MavenPart {
    Alpha,
    Beta,
    Milestone,
    Candidate,
    Snapshot,
    Release,
    ServicePack,
    Word(String),
    /// A number after a hyphen or a word.
    Build(u64),
    /// A number after a dot.
    Number(u64),
}

impl MavenPart {
    fn is_nothing(&self) -> bool {
        matches!(self, Self::Release | Self::Build(0) | Self::Number(0))
    }
}

/// Split at dots, hyphens, and between digits and letters. `1.0-rc1` becomes `1`, `rc`, `1`.
fn maven_parts(version: &str) -> Vec<MavenPart> {
    let version = version.trim().to_lowercase();
    let mut parts: Vec<MavenPart> = Vec::new();
    // Zeros in front of a hyphen or a word do not count: `1.0-a` is the same as `1-a`.
    let trim = |parts: &mut Vec<MavenPart>| {
        while parts.last().is_some_and(MavenPart::is_nothing) {
            parts.pop();
        }
    };
    let (mut rest, mut after_dot) = (version.as_str(), true);
    loop {
        let is_number = rest.starts_with(|c: char| c.is_ascii_digit());
        let ends = |c: char| matches!(c, '.' | '-') || c.is_ascii_digit() != is_number;
        let (part, tail) = rest.split_at(rest.find(ends).unwrap_or(rest.len()));
        let number = || part.parse().unwrap_or(if part.is_empty() { 0 } else { u64::MAX });
        if (is_number || part.is_empty()) && after_dot {
            parts.push(MavenPart::Number(number()));
        } else {
            trim(&mut parts);
            let before_number = tail.starts_with(|c: char| c.is_ascii_digit());
            parts.push(match part {
                _ if is_number || part.is_empty() => MavenPart::Build(number()),
                "a" if before_number => MavenPart::Alpha,
                "b" if before_number => MavenPart::Beta,
                "m" if before_number => MavenPart::Milestone,
                "alpha" => MavenPart::Alpha,
                "beta" => MavenPart::Beta,
                "milestone" => MavenPart::Milestone,
                "rc" | "cr" => MavenPart::Candidate,
                "snapshot" => MavenPart::Snapshot,
                "ga" | "final" | "release" => MavenPart::Release,
                "sp" => MavenPart::ServicePack,
                word => MavenPart::Word(word.to_string()),
            });
        }
        if tail.is_empty() {
            trim(&mut parts);
            return parts;
        }
        after_dot = tail.starts_with('.');
        rest = tail.strip_prefix(['.', '-']).unwrap_or(tail);
    }
}

fn maven_order(a: &str, b: &str) -> Ordering {
    let (a, b) = (maven_parts(a), maven_parts(b));
    let beyond = |part: &MavenPart| {
        if part.is_nothing() { Ordering::Equal } else { part.cmp(&MavenPart::Release) }
    };
    let part = |i: usize| match (a.get(i), b.get(i)) {
        (Some(a), Some(b)) => a.cmp(b),
        (Some(a), None) => beyond(a),
        (None, Some(b)) => beyond(b).reverse(),
        (None, None) => Ordering::Equal,
    };
    (0..a.len().max(b.len())).map(part).find(|order| order.is_ne()).unwrap_or(Ordering::Equal)
}

/// `[1.0,2.0)`, `[1.0,)`, `[1.0]` and unions such as `[1,2),[3,)`.
fn maven_ranges_match(raw: &str, version: &str) -> bool {
    if version.trim().is_empty() || version.contains("${") {
        return true;
    }
    let mut rest = raw;
    while let Some(start) = rest.find(['[', '(']) {
        let Some(len) = rest[start..].find([']', ')']) else {
            return true;
        };
        let body = &rest[start + 1..start + len];
        let (inclusive_low, inclusive_high) =
            (rest[start..].starts_with('['), rest[start + len..].starts_with(']'));
        let (low, high) = body.split_once(',').unwrap_or((body, body));
        let is_open = |end: &str| end.trim().is_empty() || end.contains("${");
        let above = is_open(low)
            || match maven_order(version, low) {
                Ordering::Greater => true,
                Ordering::Equal => inclusive_low,
                Ordering::Less => false,
            };
        let below = is_open(high)
            || match maven_order(version, high) {
                Ordering::Less => true,
                Ordering::Equal => inclusive_high,
                Ordering::Greater => false,
            };
        if above && below {
            return true;
        }
        rest = &rest[start + len + 1..];
    }
    false
}

#[cfg(test)]
mod tests {
    use super::{matches, maven_order};

    #[test]
    fn fabric_predicates() {
        for (requirement, version, expected) in [
            ("*", "1.0", true),
            (">=0.16.0", "0.20.1", true),
            (">=0.16.0", "0.15.11", false),
            (">=1.21 <1.21.5", "1.21.4", true),
            (">=1.21 <1.21.5", "1.21.5", false),
            ("~1.20.1", "1.20.6", true),
            ("~1.20.1", "1.21", false),
            ("^2.0", "2.9.1", true),
            ("^2.0", "3.0", false),
            ("1.20.x", "1.20.4", true),
            ("1.20.x", "1.21", false),
            (">=1.20.x", "1.21", true),
            (">=1.20.x", "1.19.4", false),
            ("<=1.20.x", "1.20.4", true),
            (">1.20.x", "1.20.4", false),
            ("<1.20.x", "1.19.4", true),
            (">=2.3.1+26.3.x", "2.3.2+26.3.x", true),
            (">=2.3.1+26.3.x", "2.3.0+26.3.x", false),
            ("1.21.1", "1.21.1+build.7", true),
            ("<0.6.0", "0.6.0-beta.1", true),
            ("<0.6.0-", "0.6.0-beta.1", false),
            ("26.4", "26.4.1", false),
            (">=26.4-", "26.4-rc-1", true),
        ] {
            assert_eq!(matches(requirement, version), expected, "{requirement} vs {version}");
        }
    }

    #[test]
    fn maven_ranges() {
        for (requirement, version, expected) in [
            ("[1.20.1,1.21)", "1.20.4", true),
            ("[1.20.1,1.21)", "1.21", false),
            ("[47,)", "47.4.0", true),
            ("(1.0,2.0]", "1.0", false),
            ("(1.0,2.0]", "2.0", true),
            ("[1.0]", "1.0", true),
            ("[1.0]", "1.1", false),
            ("[1,2),[3,)", "3.5", true),
            ("[1,2),[3,)", "2.5", false),
            ("[0.6.11,0.6.12)", "0.6.11-13", true),
            ("[2.0.4,)", "2.0.4-forge", true),
            ("[2.0.4,)", "2.0.4-beta.1", false),
            ("[2.0.4,)", "2.0.4+mc1.21.1", true),
            ("[21.1,)", "21.1.5-beta", true),
            ("[26.4,)", "26.4.1", true),
            ("[1.0,)", "", true),
        ] {
            assert_eq!(matches(requirement, version), expected, "{requirement} vs {version}");
        }
    }

    #[test]
    fn maven_has_its_own_order_of_versions() {
        let ordered = [
            "1-alpha",
            "1-a1",
            "1-beta",
            "1-b2",
            "1-m1",
            "1-rc",
            "1-cr2",
            "1-snapshot",
            "1",
            "1-sp",
            "1-forge",
            "1-neo",
            "1-2",
            "1-13",
            "1.1",
            "1.2",
            "1.10",
        ];
        for pair in ordered.windows(2) {
            assert!(maven_order(pair[0], pair[1]).is_lt(), "{} < {}", pair[0], pair[1]);
        }
        for (a, b) in
            [("1", "1.0.0"), ("1.0-ga", "1"), ("1.0.0-foo", "1-foo"), ("1.0-RC1", "1-cr1")]
        {
            assert!(maven_order(a, b).is_eq(), "{a} = {b}");
        }
    }

    #[test]
    fn unknown_formats_never_warn() {
        assert!(matches("${loader_range}", "1.0"));
        assert!(matches(">=1.0", "mc1.20-3"));
        assert!(matches("something", "1.0"));
    }
}
