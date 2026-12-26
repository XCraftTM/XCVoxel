//! Which Minecraft versions a resource pack or data pack is made for.

use xcvoxel_core::McVersion;

use crate::content::ContentKind;

/// Releases with the same formats: the oldest, the newest, and the formats of resource packs and
/// data packs. The game has them in its `version.json`, and all of them are listed on
/// <https://minecraft.wiki/w/Pack_format>.
const RELEASES: [(&str, &str, u32, u32); 28] = [
    ("1.6.1", "1.8.9", 1, 0),
    ("1.9", "1.10.2", 2, 0),
    ("1.11", "1.12.2", 3, 0),
    ("1.13", "1.14.4", 4, 4),
    ("1.15", "1.16.1", 5, 5),
    ("1.16.2", "1.16.5", 6, 6),
    ("1.17", "1.17.1", 7, 7),
    ("1.18", "1.18.1", 8, 8),
    ("1.18.2", "1.18.2", 8, 9),
    ("1.19", "1.19.2", 9, 10),
    ("1.19.3", "1.19.3", 12, 10),
    ("1.19.4", "1.19.4", 13, 12),
    ("1.20", "1.20.1", 15, 15),
    ("1.20.2", "1.20.2", 18, 18),
    ("1.20.3", "1.20.4", 22, 26),
    ("1.20.5", "1.20.6", 32, 41),
    ("1.21", "1.21.1", 34, 48),
    ("1.21.2", "1.21.3", 42, 57),
    ("1.21.4", "1.21.4", 46, 61),
    ("1.21.5", "1.21.5", 55, 71),
    ("1.21.6", "1.21.6", 63, 80),
    ("1.21.7", "1.21.8", 64, 81),
    ("1.21.9", "1.21.10", 69, 88),
    ("1.21.11", "1.21.11", 75, 94),
    ("26.1", "26.1.2", 84, 101),
    ("26.2", "26.2", 88, 107),
    ("26.3", "26.3", 97, 121),
    ("26.4", "26.4.1", 104, 129),
];

/// The oldest and the newest format a pack says it is made for.
pub type Formats = (u32, u32);

fn takes(release: &(&str, &str, u32, u32), kind: ContentKind, (oldest, newest): Formats) -> bool {
    let format = if kind == ContentKind::DataPack { release.3 } else { release.2 };
    (oldest..=newest).contains(&format)
}

/// The oldest and the newest known release that takes a pack.
pub fn releases_for(kind: ContentKind, formats: Formats) -> Option<(&'static str, &'static str)> {
    let mut fitting = RELEASES.iter().filter(|release| takes(release, kind, formats));
    let first = fitting.next()?;
    let last = fitting.next_back().unwrap_or(first);
    Some((first.0, last.1))
}

/// Whether a version of Minecraft takes a pack. `None` if its format is not known, for example
/// because it is a snapshot.
pub fn fits(kind: ContentKind, formats: Formats, mc_version: &str) -> Option<bool> {
    let parse = |version: &str| version.parse::<McVersion>().ok();
    let version = parse(mc_version);
    let has = |release: &&(&str, &str, u32, u32)| {
        parse(release.0) <= version && version <= parse(release.1)
    };
    RELEASES.iter().find(has).map(|release| takes(release, kind, formats))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_tell_the_versions_a_pack_is_made_for() {
        use ContentKind::{DataPack, ResourcePack};
        assert_eq!(releases_for(ResourcePack, (34, 34)), Some(("1.21", "1.21.1")));
        assert_eq!(releases_for(ResourcePack, (8, 69)), Some(("1.18", "1.21.10")));
        assert_eq!(releases_for(ResourcePack, (1, 999)), Some(("1.6.1", "26.4.1")));
        assert_eq!(releases_for(DataPack, (48, 61)), Some(("1.21", "1.21.4")));
        // Only a snapshot had this one.
        assert_eq!(releases_for(ResourcePack, (16, 16)), None);

        assert_eq!(fits(ResourcePack, (8, 69), "1.18.2"), Some(true));
        assert_eq!(fits(ResourcePack, (8, 69), "26.3"), Some(false));
        assert_eq!(fits(DataPack, (34, 34), "1.21.1"), Some(false));
        for unknown in ["26.3-snapshot-4", "24w14a", "99.1", "b1.7.3"] {
            assert_eq!(fits(ResourcePack, (8, 69), unknown), None, "{unknown}");
        }
    }
}
