use std::cmp::Ordering;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::CoreError;

/// Parsed Minecraft: Java Edition version supporting both classic `1.x.y` releases,
/// legacy snapshots (`25w45a`), and Mojang's 2026+ year-based scheme (`26.1`, `26.4-rc-1`,
/// `26.4-snapshot-2`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct McVersion {
    raw: String,
    kind: VersionKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
enum VersionKind {
    /// Year-based 2026+ drop format: e.g. `26.1`, `26.4.1`, `26.4-snapshot-2`, `26.4-rc-1`.
    YearBased { year: u16, drop: u16, patch: u16, stage: ReleaseStage },
    /// Classic `1.minor.patch` release format: e.g. `1.21.11`, `1.21.4-rc1`, `1.21.4-pre2`.
    Classic { minor: u16, patch: u16, stage: ReleaseStage },
    /// Classic weekly snapshot: e.g. `25w45a`.
    WeeklySnapshot { year: u16, week: u16, letter: char },
    /// Pre-1.0 or custom version strings (Alpha, Beta, Infdev, custom builds).
    Legacy(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
enum ReleaseStage {
    Snapshot(u16),
    PreRelease(u16),
    ReleaseCandidate(u16),
    Stable,
}

/// The releases that weekly snapshots led to, as year and week of the last snapshot, and the
/// second and third number of the release.
const SNAPSHOTS: [((u16, u16), u16, u16); 42] = [
    ((12, 1), 1, 0),
    ((12, 8), 2, 1),
    ((12, 30), 3, 1),
    ((12, 42), 4, 2),
    ((12, 50), 4, 6),
    ((13, 10), 5, 0),
    ((13, 12), 5, 1),
    ((13, 26), 6, 1),
    ((13, 43), 7, 2),
    ((13, 49), 7, 4),
    ((14, 34), 8, 0),
    ((16, 7), 9, 0),
    ((16, 15), 9, 3),
    ((16, 21), 10, 0),
    ((16, 44), 11, 0),
    ((16, 50), 11, 1),
    ((17, 18), 12, 0),
    ((17, 31), 12, 1),
    ((18, 22), 13, 0),
    ((18, 33), 13, 1),
    ((19, 14), 14, 0),
    ((19, 46), 15, 0),
    ((20, 22), 16, 0),
    ((20, 30), 16, 2),
    ((21, 20), 17, 0),
    ((21, 44), 18, 0),
    ((22, 7), 18, 2),
    ((22, 19), 19, 0),
    ((22, 24), 19, 1),
    ((22, 46), 19, 3),
    ((23, 7), 19, 4),
    ((23, 18), 20, 0),
    ((23, 35), 20, 2),
    ((23, 46), 20, 3),
    ((24, 14), 20, 5),
    ((24, 21), 21, 0),
    ((24, 40), 21, 2),
    ((24, 46), 21, 4),
    ((25, 10), 21, 5),
    ((25, 21), 21, 6),
    ((25, 37), 21, 9),
    ((25, 46), 21, 11),
];

impl McVersion {
    pub fn raw(&self) -> &str {
        &self.raw
    }

    pub fn is_stable(&self) -> bool {
        match &self.kind {
            VersionKind::YearBased { stage, .. } | VersionKind::Classic { stage, .. } => {
                *stage == ReleaseStage::Stable
            }
            VersionKind::WeeklySnapshot { .. } | VersionKind::Legacy(_) => false,
        }
    }

    /// Returns the recommended minimum Java major version for this Minecraft release.
    pub fn recommended_java_major(&self) -> u32 {
        match &self.kind {
            VersionKind::YearBased { year, .. } if *year >= 26 => 25,
            VersionKind::YearBased { .. } => 21,
            VersionKind::Classic { minor, patch, .. } => {
                if *minor > 20 || (*minor == 20 && *patch >= 5) {
                    21
                } else if *minor >= 17 {
                    17
                } else {
                    8
                }
            }
            VersionKind::WeeklySnapshot { year, week, .. } => {
                if *year >= 26 {
                    25
                } else if *year > 24 || (*year == 24 && *week >= 14) {
                    21
                } else if *year >= 21 {
                    17
                } else {
                    8
                }
            }
            VersionKind::Legacy(_) => 8,
        }
    }

    /// Returns true if this Minecraft release supports Vulkan/OpenGL graphics backend selection.
    pub fn supports_vulkan_backend(&self) -> bool {
        matches!(self.kind, VersionKind::YearBased { year, .. } if year >= 26)
    }

    /// Whether the game can join a world or server right after the start (1.20 and newer).
    pub fn supports_quick_play(&self) -> bool {
        match &self.kind {
            VersionKind::YearBased { .. } => true,
            VersionKind::Classic { minor, .. } => *minor >= 20,
            VersionKind::WeeklySnapshot { year, week, .. } => (*year, *week) >= (23, 14),
            VersionKind::Legacy(_) => false,
        }
    }

    /// The three numbers of the release, how close to it this is, and the order of weekly
    /// snapshots and old versions.
    fn sort_key(&self) -> ([u16; 3], ReleaseStage, (u16, u16, char), &str) {
        let no_week = (0, 0, ' ');
        match &self.kind {
            VersionKind::Legacy(s) => ([0; 3], ReleaseStage::Snapshot(0), no_week, s),
            VersionKind::Classic { minor, patch, stage } => {
                ([1, *minor, *patch], *stage, no_week, "")
            }
            VersionKind::WeeklySnapshot { year, week, letter } => {
                let release = SNAPSHOTS.iter().find(|(last, ..)| (*year, *week) <= *last);
                // Those without a release are newer than all of 1.x.
                let numbers =
                    release.map_or([*year, 0, 0], |(_, minor, patch)| [1, *minor, *patch]);
                (numbers, ReleaseStage::Snapshot(0), (*year, *week, *letter), "")
            }
            VersionKind::YearBased { year, drop, patch, stage } => {
                ([*year, *drop, *patch], *stage, no_week, "")
            }
        }
    }
}

impl Ord for McVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        self.sort_key().cmp(&other.sort_key())
    }
}

impl PartialOrd for McVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for McVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.raw)
    }
}

impl FromStr for McVersion {
    type Err = CoreError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let trimmed = input.trim();
        if trimmed.is_empty() {
            return Err(CoreError::InvalidVersion(input.to_string()));
        }

        if let Some(weekly) = parse_weekly_snapshot(trimmed) {
            return Ok(Self { raw: trimmed.to_string(), kind: weekly });
        }

        if let Some(parsed) = parse_dotted_version(trimmed) {
            return Ok(Self { raw: trimmed.to_string(), kind: parsed });
        }

        Ok(Self { raw: trimmed.to_string(), kind: VersionKind::Legacy(trimmed.to_string()) })
    }
}

fn parse_weekly_snapshot(s: &str) -> Option<VersionKind> {
    let lower = s.to_ascii_lowercase();
    let (year_str, rest) = lower.split_once('w')?;
    if year_str.len() != 2 || rest.len() < 2 {
        return None;
    }
    let letter = rest.chars().last()?;
    if !letter.is_ascii_alphabetic() {
        return None;
    }
    let week_str = &rest[..rest.len() - 1];
    let year: u16 = year_str.parse().ok()?;
    let week: u16 = week_str.parse().ok()?;
    Some(VersionKind::WeeklySnapshot { year, week, letter })
}

fn parse_dotted_version(s: &str) -> Option<VersionKind> {
    let (core, suffix) = match s.split_once('-') {
        Some((head, tail)) => (head, Some(tail)),
        None => (s, None),
    };

    let mut parts = core.split('.');
    let major: u16 = parts.next()?.parse().ok()?;
    let minor: u16 = parts.next()?.parse().ok()?;
    let patch: u16 = match parts.next() {
        Some(p) => p.parse().ok()?,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }

    let stage = match suffix {
        None => ReleaseStage::Stable,
        Some(tail) => parse_stage(tail)?,
    };

    if major == 1 {
        Some(VersionKind::Classic { minor, patch, stage })
    } else if major >= 26 {
        Some(VersionKind::YearBased { year: major, drop: minor, patch, stage })
    } else {
        None
    }
}

fn parse_stage(suffix: &str) -> Option<ReleaseStage> {
    let lower = suffix.to_ascii_lowercase();
    let parse_num = |rest: &str| -> Option<u16> {
        let digits = rest.trim_start_matches(['-', '_', ' ']);
        if digits.is_empty() { Some(1) } else { digits.parse().ok() }
    };

    if let Some(rest) = lower.strip_prefix("snapshot") {
        Some(ReleaseStage::Snapshot(parse_num(rest)?))
    } else if let Some(rest) = lower.strip_prefix("pre") {
        Some(ReleaseStage::PreRelease(parse_num(rest)?))
    } else if let Some(rest) = lower.strip_prefix("rc") {
        Some(ReleaseStage::ReleaseCandidate(parse_num(rest)?))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_classic_and_2026_versions_chronologically() {
        let mut versions: Vec<McVersion> = [
            "26.4",
            "1.21.11",
            "26.1",
            "1.7.10",
            "26.4-rc-1",
            "26.4-snapshot-2",
            "1.20.4",
            "25w45a",
            "b1.7.3",
            "26.4-pre1",
        ]
        .into_iter()
        .map(|s| s.parse().expect("parse version"))
        .collect();

        versions.sort();
        let ordered: Vec<&str> = versions.iter().map(McVersion::raw).collect();
        assert_eq!(
            ordered,
            vec![
                "b1.7.3",
                "1.7.10",
                "1.20.4",
                "25w45a",
                "1.21.11",
                "26.1",
                "26.4-snapshot-2",
                "26.4-pre1",
                "26.4-rc-1",
                "26.4",
            ]
        );
    }

    #[test]
    fn snapshots_come_right_before_their_release() {
        let ordered = [
            "1.12.2",
            "17w43a",
            "18w22c",
            "1.13-pre1",
            "1.13",
            "1.20.4",
            "23w51a",
            "24w14a",
            "1.20.5-pre1",
            "1.20.5",
            "24w21a",
            "24w21b",
            "1.21",
            "25w41a",
            "1.21.11",
            "26.1",
        ];
        for pair in ordered.windows(2) {
            let parse = |raw: &str| raw.parse::<McVersion>().expect("version");
            assert!(parse(pair[0]) < parse(pair[1]), "{} < {}", pair[0], pair[1]);
        }
    }

    #[test]
    fn java_and_vulkan_recommendations_match_minecraft_requirements() {
        let v1_12: McVersion = "1.12.2".parse().unwrap();
        assert_eq!(v1_12.recommended_java_major(), 8);
        assert!(!v1_12.supports_vulkan_backend());

        let v1_20_4: McVersion = "1.20.4".parse().unwrap();
        assert_eq!(v1_20_4.recommended_java_major(), 17);

        let v1_21_1: McVersion = "1.21.1".parse().unwrap();
        assert_eq!(v1_21_1.recommended_java_major(), 21);
        assert!(!v1_21_1.supports_vulkan_backend());
        assert!(v1_21_1.supports_quick_play() && !v1_12.supports_quick_play());

        let v26_4: McVersion = "26.4".parse().unwrap();
        assert_eq!(v26_4.recommended_java_major(), 25);
        assert!(v26_4.supports_vulkan_backend());
    }
}
