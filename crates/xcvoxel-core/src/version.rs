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

    fn sort_key(&self) -> (u8, u16, u16, u16, ReleaseStage, &str) {
        match &self.kind {
            VersionKind::Legacy(s) => (0, 0, 0, 0, ReleaseStage::Snapshot(0), s.as_str()),
            VersionKind::Classic { minor, patch, stage } => (1, 1, *minor, *patch, *stage, ""),
            VersionKind::WeeklySnapshot { year, week, letter } => {
                // Classic snapshots up through 25wXX precede 26.1 year-based drops.
                let bucket = if *year >= 26 { 3 } else { 2 };
                (bucket, *year, *week, u16::from(*letter as u8), ReleaseStage::Snapshot(0), "")
            }
            VersionKind::YearBased { year, drop, patch, stage } => {
                (3, *year, *drop, *patch, *stage, "")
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
                "1.21.11",
                "25w45a",
                "26.1",
                "26.4-snapshot-2",
                "26.4-pre1",
                "26.4-rc-1",
                "26.4",
            ]
        );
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
