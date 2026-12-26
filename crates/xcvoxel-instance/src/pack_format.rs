//! Which Minecraft versions a resource pack or data pack is made for.

use std::cmp::Ordering;
use std::path::Path;
use std::sync::{PoisonError, RwLock};

use serde_json::Value;
use xcvoxel_core::{McVersion, ZipReader};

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

/// A version that is not in the list, because it is newer or no release.
struct Learned {
    version: String,
    is_release: bool,
    formats: (u32, u32),
}

static LEARNED: RwLock<Vec<Learned>> = RwLock::new(Vec::new());

/// The oldest and the newest format a pack says it is made for.
pub type Formats = (u32, u32);

/// Whether a game with these formats of resource packs and data packs takes a pack.
fn takes(game: (u32, u32), kind: ContentKind, (oldest, newest): Formats) -> bool {
    let format = if kind == ContentKind::DataPack { game.1 } else { game.0 };
    (oldest..=newest).contains(&format)
}

/// The oldest and the newest known release that takes a pack.
pub fn releases_for(kind: ContentKind, formats: Formats) -> Option<(String, String)> {
    let learned = LEARNED.read().unwrap_or_else(PoisonError::into_inner);
    let newer = learned.iter().filter(|one| one.is_release);
    let newer = newer.map(|one| (one.version.as_str(), one.version.as_str(), one.formats));
    let listed = RELEASES.iter().map(|(first, last, resource, data)| {
        let formats = (*resource, *data);
        (*first, *last, formats)
    });
    let mut fitting = listed.chain(newer).filter(|(_, _, game)| takes(*game, kind, formats));
    let first = fitting.next()?;
    let last = fitting.next_back().unwrap_or(first);
    Some((first.0.to_string(), last.1.to_string()))
}

/// The formats of a version of Minecraft in the list.
fn listed(mc_version: &str) -> Option<(u32, u32)> {
    let parse = |version: &str| version.parse::<McVersion>().ok();
    let version = parse(mc_version);
    let has = |release: &&(&str, &str, u32, u32)| {
        parse(release.0) <= version && version <= parse(release.1)
    };
    RELEASES.iter().find(has).map(|release| (release.2, release.3))
}

/// Whether a version of Minecraft takes a pack. `None` if its formats are not known.
pub fn fits(kind: ContentKind, formats: Formats, mc_version: &str) -> Option<bool> {
    let game = listed(mc_version).or_else(|| {
        let learned = LEARNED.read().unwrap_or_else(PoisonError::into_inner);
        learned.iter().find(|one| one.version == mc_version).map(|one| one.formats)
    })?;
    Some(takes(game, kind, formats))
}

/// Read the formats of a version that is not in the list from the game's own file, if it has been
/// loaded already.
pub fn learn(mc_version: &str, client_jar: &Path) {
    let is_known = |learned: &[Learned]| learned.iter().any(|one| one.version == mc_version);
    if listed(mc_version).is_some()
        || is_known(&LEARNED.read().unwrap_or_else(PoisonError::into_inner))
    {
        return;
    }
    let read = || {
        let raw = ZipReader::open(client_jar).ok()?.read("version.json").ok()?;
        let about: Value = serde_json::from_slice(&raw).ok()?;
        let packs = &about["pack_version"];
        // The names changed with 1.21.9. Before 1.17 there was a single number.
        let number = |kind: &str| {
            let found = [&packs[format!("{kind}_major")], &packs[kind], packs];
            found.into_iter().find_map(Value::as_u64)?.try_into().ok()
        };
        Some(Learned {
            version: mc_version.to_string(),
            is_release: about["stable"].as_bool()?,
            formats: (number("resource")?, number("data")?),
        })
    };
    let Some(new) = read() else { return };
    let mut learned = LEARNED.write().unwrap_or_else(PoisonError::into_inner);
    if !is_known(&learned) {
        learned.push(new);
        let parse = |one: &Learned| one.version.parse::<McVersion>().ok();
        learned.sort_by(|a, b| parse(a).partial_cmp(&parse(b)).unwrap_or(Ordering::Equal));
    }
}

#[cfg(test)]
mod tests {
    use xcvoxel_core::ZipBuilder;

    use super::*;

    #[test]
    fn formats_tell_the_versions_a_pack_is_made_for() {
        use ContentKind::{DataPack, ResourcePack};
        let releases = |kind, formats| {
            releases_for(kind, formats).map(|(first, last)| format!("{first} – {last}"))
        };
        assert_eq!(releases(ResourcePack, (34, 34)).as_deref(), Some("1.21 – 1.21.1"));
        assert_eq!(releases(ResourcePack, (8, 69)).as_deref(), Some("1.18 – 1.21.10"));
        assert_eq!(releases(ResourcePack, (1, 999)).as_deref(), Some("1.6.1 – 26.4.1"));
        assert_eq!(releases(DataPack, (48, 61)).as_deref(), Some("1.21 – 1.21.4"));
        // Only a snapshot had this one.
        assert_eq!(releases(ResourcePack, (16, 16)), None);

        assert_eq!(fits(ResourcePack, (8, 69), "1.18.2"), Some(true));
        assert_eq!(fits(ResourcePack, (8, 69), "26.3"), Some(false));
        assert_eq!(fits(DataPack, (34, 34), "1.21.1"), Some(false));
        for unknown in ["26.3-snapshot-4", "24w14a", "99.1", "b1.7.3"] {
            assert_eq!(fits(ResourcePack, (8, 69), unknown), None, "{unknown}");
        }
    }
    #[test]
    fn formats_of_new_versions_come_from_the_game() {
        use ContentKind::{DataPack, ResourcePack};
        let tmp = tempfile::tempdir().expect("temp dir");
        let game = |version: &str, about: &str| {
            let file = tmp.path().join(format!("{version}.jar"));
            let mut zip = ZipBuilder::create(&file).expect("create");
            zip.add_bytes("version.json", about.as_bytes()).expect("add");
            zip.finish().expect("finish");
            learn(version, &file);
        };
        let formats = r#""pack_version": {"resource_major": 2001, "data_major": 3001}"#;
        game("98.2", &format!(r#"{{"stable": true, {formats}}}"#));
        game("98.1", r#"{"stable": true, "pack_version": {"resource": 2000, "data": 3000}}"#);
        game("98.3-snapshot-1", r#"{"stable": false, "pack_version": 2002}"#);
        learn("98.4", &tmp.path().join("missing.jar"));

        let both = Some(("98.1".to_string(), "98.2".to_string()));
        assert_eq!(releases_for(ResourcePack, (2000, 2002)), both);
        assert_eq!(fits(DataPack, (3001, 3001), "98.2"), Some(true));
        assert_eq!(fits(DataPack, (3001, 3001), "98.1"), Some(false));
        assert_eq!(fits(ResourcePack, (2002, 2002), "98.3-snapshot-1"), Some(true));
        assert_eq!(fits(ResourcePack, (2002, 2002), "98.4"), None);
    }
}
