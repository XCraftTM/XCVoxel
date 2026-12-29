//! Singleplayer worlds: details, players, backups and copies.

use std::fs;
use std::path::{Path, PathBuf};

use fastnbt::Value;
use xcvoxel_core::{ZipBuilder, ZipReader, copy_game_dir, list_files};

use crate::error::{InstanceError, InstanceResult};
use crate::nbt::{self, get, get_bool, get_i64, get_str};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameMode {
    Survival,
    Creative,
    Adventure,
    Spectator,
}

impl GameMode {
    fn from_id(id: i64) -> Option<Self> {
        match id {
            0 => Some(Self::Survival),
            1 => Some(Self::Creative),
            2 => Some(Self::Adventure),
            3 => Some(Self::Spectator),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Difficulty {
    Peaceful,
    Easy,
    Normal,
    Hard,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldInfo {
    /// Folder name below `saves/`, which is also what Quick Play expects.
    pub folder: String,
    pub path: PathBuf,
    /// Name shown in the game, without formatting codes.
    pub name: String,
    pub icon: Option<PathBuf>,
    /// Unix time in seconds.
    pub last_played: Option<i64>,
    pub mc_version: Option<String>,
    pub game_mode: Option<GameMode>,
    pub difficulty: Option<Difficulty>,
    pub hardcore: bool,
    pub cheats: bool,
    pub seed: Option<i64>,
    /// Played time of the world in game ticks (20 per second).
    pub ticks: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlayerInfo {
    pub uuid: String,
    pub game_mode: Option<GameMode>,
    pub dimension: Option<String>,
    pub position: Option<[f64; 3]>,
    pub health: Option<f64>,
    pub level: i64,
    pub items: usize,
}

/// All worlds of a game folder, most recently played first.
pub fn list_worlds(game_dir: &Path) -> Vec<WorldInfo> {
    let Ok(entries) = fs::read_dir(game_dir.join("saves")) else {
        return Vec::new();
    };
    let mut worlds: Vec<WorldInfo> =
        entries.flatten().filter_map(|entry| read_world(&entry.path()).ok()).collect();
    worlds.sort_by(|a, b| b.last_played.cmp(&a.last_played).then_with(|| a.name.cmp(&b.name)));
    worlds
}

/// Read one world. A damaged `level.dat` falls back to the game's own `level.dat_old`.
pub fn read_world(path: &Path) -> InstanceResult<WorldInfo> {
    let root = nbt::read_file(&path.join("level.dat"))
        .or_else(|err| nbt::read_file(&path.join("level.dat_old")).map_err(|_| err))?;
    let null = Value::Compound(Default::default());
    let data = get(&root, &["Data"]).unwrap_or(&null);
    let folder = folder_name(path);

    // 26.x moved the generator settings into their own file.
    let seed = get_i64(data, &["WorldGenSettings", "seed"])
        .or_else(|| get_i64(data, &["RandomSeed"]))
        .or_else(|| {
            let file = path.join("data/minecraft/world_gen_settings.dat");
            get_i64(&nbt::read_file(&file).ok()?, &["data", "seed"])
        });
    let difficulty = match get(data, &["difficulty_settings", "difficulty"]) {
        Some(Value::String(name)) => match name.as_str() {
            "peaceful" => Some(Difficulty::Peaceful),
            "easy" => Some(Difficulty::Easy),
            "normal" => Some(Difficulty::Normal),
            "hard" => Some(Difficulty::Hard),
            _ => None,
        },
        _ => get_i64(data, &["Difficulty"]).and_then(|id| match id {
            0 => Some(Difficulty::Peaceful),
            1 => Some(Difficulty::Easy),
            2 => Some(Difficulty::Normal),
            3 => Some(Difficulty::Hard),
            _ => None,
        }),
    };
    let name = get_str(data, &["LevelName"])
        .map(crate::mod_meta::strip_formatting)
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| folder.clone());

    Ok(WorldInfo {
        name,
        icon: Some(path.join("icon.png")).filter(|icon| icon.is_file()),
        last_played: get_i64(data, &["LastPlayed"]).filter(|ms| *ms > 0).map(|ms| ms / 1000),
        mc_version: get_str(data, &["Version", "Name"]).map(str::to_string),
        game_mode: get_i64(data, &["GameType"]).and_then(GameMode::from_id),
        difficulty,
        hardcore: get_bool(data, &["difficulty_settings", "hardcore"])
            .or_else(|| get_bool(data, &["hardcore"]))
            .unwrap_or(false),
        cheats: get_bool(data, &["allowCommands"]).unwrap_or(false),
        seed,
        ticks: get_i64(data, &["Time"]).unwrap_or(0),
        path: path.to_path_buf(),
        folder,
    })
}

/// Everyone who has played in the world.
pub fn read_players(world: &Path) -> Vec<PlayerInfo> {
    // `players/data` since 26.x, `playerdata` before.
    let dir =
        [world.join("players/data"), world.join("playerdata")].into_iter().find(|dir| dir.is_dir());
    let Some(entries) = dir.and_then(|dir| fs::read_dir(dir).ok()) else {
        return Vec::new();
    };
    let mut players: Vec<PlayerInfo> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "dat"))
        .filter_map(|path| {
            let data = nbt::read_file(&path).ok()?;
            Some(player_info(path.file_stem()?.to_string_lossy().into_owned(), &data))
        })
        .collect();
    players.sort_by(|a, b| a.uuid.cmp(&b.uuid));
    players
}

fn player_info(uuid: String, data: &Value) -> PlayerInfo {
    let position = match get(data, &["Pos"]) {
        Some(Value::List(list)) => {
            let numbers: Vec<f64> = list.iter().filter_map(Value::as_f64).collect();
            <[f64; 3]>::try_from(numbers).ok()
        }
        _ => None,
    };
    let dimension = match get(data, &["Dimension"]) {
        Some(Value::String(id)) => Some(id.clone()),
        Some(Value::Int(-1)) => Some("minecraft:the_nether".to_string()),
        Some(Value::Int(0)) => Some("minecraft:overworld".to_string()),
        Some(Value::Int(1)) => Some("minecraft:the_end".to_string()),
        _ => None,
    };
    let items = match get(data, &["Inventory"]) {
        Some(Value::List(list)) => list.len(),
        _ => 0,
    };
    PlayerInfo {
        uuid,
        game_mode: get_i64(data, &["playerGameType"]).and_then(GameMode::from_id),
        dimension,
        position,
        health: get(data, &["Health"]).and_then(Value::as_f64),
        level: get_i64(data, &["XpLevel"]).unwrap_or(0),
        items,
    }
}

/// Change the name shown in the game. The folder keeps its name, like in the game itself.
pub fn rename_world(world: &Path, name: &str) -> InstanceResult<()> {
    let level = world.join("level.dat");
    let mut root = nbt::read_file(&level)?;
    let data = match &mut root {
        Value::Compound(map) => map.get_mut("Data"),
        _ => None,
    };
    let Some(Value::Compound(data)) = data else {
        return Err(InstanceError::Nbt { path: level, message: "no world data".to_string() });
    };
    data.insert("LevelName".to_string(), Value::String(name.trim().to_string()));
    let backup = world.join("level.dat_old");
    fs::copy(&level, &backup).map_err(InstanceError::io(&backup))?;
    nbt::write_file(&level, &root, true)
}

/// Copy a world next to the original.
pub fn clone_world(world: &Path, name: &str) -> InstanceResult<PathBuf> {
    let saves = world.parent().unwrap_or(world);
    let target = saves.join(free_folder(saves, name));
    let copied = copy_game_dir(world, &target).map_err(InstanceError::from).and_then(|()| {
        let _ = fs::remove_file(target.join("session.lock"));
        rename_world(&target, name)
    });
    all_or_nothing(target, copied)
}

/// Half a world is worse than none.
fn all_or_nothing(world: PathBuf, result: InstanceResult<()>) -> InstanceResult<PathBuf> {
    if result.is_err() {
        let _ = fs::remove_dir_all(&world);
    }
    result.map(|()| world)
}

/// Pack a world into a ZIP with the world folder at the top.
pub fn backup_world(world: &Path, target: &Path) -> InstanceResult<()> {
    let folder = folder_name(world);
    let mut zip = ZipBuilder::create(target)?;
    for (relative, path) in list_files(world)? {
        // The game holds a lock on this file while the world is open.
        if relative != "session.lock" {
            zip.add_file(&format!("{folder}/{relative}"), &path)?;
        }
    }
    Ok(zip.finish()?)
}

/// Whether `path` points to a Minecraft world directory or a ZIP archive containing `level.dat`.
pub fn is_world_path(path: &Path) -> bool {
    if path.is_dir() {
        return path.join("level.dat").is_file();
    }
    if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("zip")) {
        return false;
    }
    let Ok(zip) = ZipReader::open(path) else {
        return false;
    };
    zip.files().any(|name| name == "level.dat" || name.ends_with("/level.dat"))
}

/// Copy an unzipped world folder containing `level.dat` into `saves/`. Returns its folder.
pub fn import_world_folder(folder: &Path, game_dir: &Path) -> InstanceResult<PathBuf> {
    if !folder.is_dir() || !folder.join("level.dat").is_file() {
        return Err(InstanceError::Nbt {
            path: folder.to_path_buf(),
            message: "the folder contains no world".to_string(),
        });
    }
    let wanted = folder_name(folder);
    let saves = game_dir.join("saves");
    let target = saves.join(free_folder(&saves, &wanted));
    let copied = copy_game_dir(folder, &target).map_err(InstanceError::from).map(|()| {
        let _ = fs::remove_file(target.join("session.lock"));
    });
    all_or_nothing(target, copied)
}

/// Unpack or copy a world from a ZIP backup or an unzipped folder into `saves/`. Returns its folder.
pub fn import_world(archive: &Path, game_dir: &Path) -> InstanceResult<PathBuf> {
    if archive.is_dir() {
        return import_world_folder(archive, game_dir);
    }
    let mut zip = ZipReader::open(archive)?;
    let level = zip
        .files()
        .filter(|name| *name == "level.dat" || name.ends_with("/level.dat"))
        .min_by_key(|name| name.matches('/').count())
        .map(str::to_string)
        .ok_or_else(|| InstanceError::Nbt {
            path: archive.to_path_buf(),
            message: "the archive contains no world".to_string(),
        })?;
    let prefix = level.trim_end_matches("level.dat").to_string();
    let wanted = prefix
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .map(str::to_string)
        .or_else(|| archive.file_stem().map(|stem| stem.to_string_lossy().into_owned()))
        .unwrap_or_default();
    let saves = game_dir.join("saves");
    let target = saves.join(free_folder(&saves, &wanted));
    let unpacked = zip.extract_tree(&prefix, &target, |relative| relative != "session.lock");
    all_or_nothing(target, unpacked.map(|_| ()).map_err(InstanceError::from))
}

pub fn world_size(world: &Path) -> u64 {
    list_files(world)
        .unwrap_or_default()
        .iter()
        .filter_map(|(_, path)| fs::metadata(path).ok())
        .map(|meta| meta.len())
        .sum()
}

fn folder_name(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A folder name that works on every system and is not taken yet.
fn free_folder(parent: &Path, wanted: &str) -> String {
    let cleaned: String = wanted
        .trim()
        .chars()
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim_matches(['.', ' ']);
    let base = if cleaned.is_empty() { "World" } else { cleaned };
    let mut candidate = base.to_string();
    let mut number = 1;
    while parent.join(&candidate).exists() {
        candidate = format!("{base} ({number})");
        number += 1;
    }
    candidate
}

#[cfg(test)]
mod tests {
    use fastnbt::nbt;
    use tempfile::TempDir;

    use super::*;

    fn world(game_dir: &Path, folder: &str, data: Value) -> PathBuf {
        let path = game_dir.join("saves").join(folder);
        nbt::write_file(&path.join("level.dat"), &nbt!({ "Data": data }), true).expect("level");
        path
    }

    #[test]
    fn reads_old_and_new_world_formats() {
        let tmp = TempDir::new().expect("temp dir");
        world(
            tmp.path(),
            "old",
            nbt!({"LevelName": "§4Old", "LastPlayed": 5000i64, "GameType": 1, "hardcore": 1i8,
                  "Difficulty": 3i8, "RandomSeed": 42i64, "allowCommands": 1i8}),
        );
        let new = world(
            tmp.path(),
            "new",
            nbt!({"LevelName": "New", "LastPlayed": 9000i64, "GameType": 0,
                  "Version": {"Name": "26.4"},
                  "difficulty_settings": {"difficulty": "easy", "hardcore": 0i8}}),
        );
        nbt::write_file(
            &new.join("data/minecraft/world_gen_settings.dat"),
            &nbt!({"data": {"seed": -7i64}}),
            true,
        )
        .expect("settings");
        nbt::write_file(
            &new.join("players/data/abc.dat"),
            &nbt!({"playerGameType": 1, "Pos": [1.0, 2.5, -3.0], "Health": 20.0f32,
                   "Dimension": "minecraft:the_end", "Inventory": [{"id": "x"}]}),
            true,
        )
        .expect("player");
        fs::create_dir_all(tmp.path().join("saves/broken")).expect("dir");

        let worlds = list_worlds(tmp.path());
        assert_eq!(worlds.len(), 2);
        let (new, old) = (&worlds[0], &worlds[1]);
        assert_eq!((new.name.as_str(), new.seed), ("New", Some(-7)));
        assert_eq!(new.difficulty, Some(Difficulty::Easy));
        assert_eq!(new.mc_version.as_deref(), Some("26.4"));
        assert_eq!((old.name.as_str(), old.seed, old.hardcore), ("Old", Some(42), true));
        assert_eq!((old.game_mode, old.cheats), (Some(GameMode::Creative), true));

        let players = read_players(&new.path);
        assert_eq!(players[0].position, Some([1.0, 2.5, -3.0]));
        assert_eq!((players[0].items, players[0].health), (1, Some(20.0)));
    }

    #[test]
    fn damaged_level_data_falls_back_to_the_previous_save() {
        let tmp = TempDir::new().expect("temp dir");
        let path = world(tmp.path(), "a", nbt!({"LevelName": "A"}));
        fs::copy(path.join("level.dat"), path.join("level.dat_old")).expect("copy");
        fs::write(path.join("level.dat"), b"garbage").expect("damage");
        assert_eq!(read_world(&path).expect("world").name, "A");
    }

    #[test]
    fn backup_rename_clone_and_restore() {
        let tmp = TempDir::new().expect("temp dir");
        let original = world(tmp.path(), "Home", nbt!({"LevelName": "Home", "Time": 5i64}));
        fs::write(original.join("session.lock"), b"x").expect("lock");
        rename_world(&original, "Base: 1").expect("rename");
        assert_eq!(read_world(&original).expect("world").name, "Base: 1");
        assert_eq!(read_world(&original).expect("world").ticks, 5, "other values stay");

        let copy = clone_world(&original, "Base: 1").expect("clone");
        assert_eq!(folder_name(&copy), "Base_ 1");
        assert!(!copy.join("session.lock").exists());

        let zip = tmp.path().join("backups/home.zip");
        backup_world(&original, &zip).expect("backup");
        let restored = import_world(&zip, tmp.path()).expect("restore");
        assert_eq!(folder_name(&restored), "Home (1)");
        assert_eq!(read_world(&restored).expect("world").name, "Base: 1");
        assert!(world_size(&restored) > 0);
    }

    #[test]
    fn archives_without_a_world_are_refused() {
        let tmp = TempDir::new().expect("temp dir");
        let zip = tmp.path().join("x.zip");
        let mut builder = ZipBuilder::create(&zip).expect("create");
        builder.add_bytes("readme.txt", b"x").expect("add");
        builder.finish().expect("finish");
        assert!(!is_world_path(&zip));
        assert!(import_world(&zip, tmp.path()).is_err());
        assert!(!tmp.path().join("saves").exists());
    }

    #[test]
    fn unzipped_world_folders_are_detected_and_imported() {
        let tmp = TempDir::new().expect("temp dir");
        let src = tmp.path().join("DroppedWorld");
        nbt::write_file(&src.join("level.dat"), &nbt!({"Data": {"LevelName": "Dropped"}}), true)
            .expect("level");
        fs::write(src.join("session.lock"), b"lock").expect("lock");
        assert!(is_world_path(&src));

        let game = tmp.path().join("game");
        let imported = import_world(&src, &game).expect("import folder");
        assert_eq!(folder_name(&imported), "DroppedWorld");
        assert_eq!(read_world(&imported).expect("read").name, "Dropped");
        assert!(!imported.join("session.lock").exists());
    }
}
