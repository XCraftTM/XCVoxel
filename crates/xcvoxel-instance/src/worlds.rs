//! Singleplayer worlds: details, players, backups and copies.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use fastnbt::Value;
use xcvoxel_core::{
    ZipBuilder, ZipReader, copy_game_dir, list_files, local_time, safe_join, unix_now,
};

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
    edit_level(world, |data| {
        data.insert("LevelName".to_string(), Value::String(name.trim().to_string()));
        true
    })
}

/// Change the data of a world. `change` says whether there is something to save.
fn edit_level(
    world: &Path,
    change: impl FnOnce(&mut HashMap<String, Value>) -> bool,
) -> InstanceResult<()> {
    let level = world.join("level.dat");
    let mut root = nbt::read_file(&level)?;
    let data = match &mut root {
        Value::Compound(map) => map.get_mut("Data"),
        _ => None,
    };
    let Some(Value::Compound(data)) = data else {
        return Err(InstanceError::Nbt { path: level, message: "no world data".to_string() });
    };
    if !change(data) {
        return Ok(());
    }
    let backup = world.join("level.dat_old");
    fs::copy(&level, &backup).map_err(InstanceError::io(&backup))?;
    nbt::write_file(&level, &root, true)
}

/// Copies leave out links, so a world with links would only be copied in part.
fn refuse_links(dir: &Path) -> InstanceResult<()> {
    for entry in fs::read_dir(dir).map_err(InstanceError::io(dir))? {
        let entry = entry.map_err(InstanceError::io(dir))?;
        let kind = entry.file_type().map_err(InstanceError::io(dir))?;
        if kind.is_symlink() {
            return Err(InstanceError::HasLinks(entry.path()));
        }
        if kind.is_dir() {
            refuse_links(&entry.path())?;
        }
    }
    Ok(())
}

/// Copy a world next to the original.
pub fn clone_world(world: &Path, name: &str) -> InstanceResult<PathBuf> {
    refuse_links(world)?;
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
    refuse_links(world)?;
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
    refuse_links(folder)?;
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

/// Which part of a world to wipe and let Minecraft regenerate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorldResetScope {
    /// Remove the Nether (`DIM-1`).
    Nether,
    /// Remove the End (`DIM1`).
    End,
    /// Regenerate all chunks and reset player progress while keeping seed, rules and data packs.
    WholeWorld,
}

/// A managed backup archive stored under `<game_dir>/backups/<world_folder>/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldBackup {
    pub name: String,
    pub path: PathBuf,
    pub created_at: i64,
    pub size: u64,
}

/// Copy a world into another instance's `saves/` folder.
pub fn copy_world_to_instance(world: &Path, target_game_dir: &Path) -> InstanceResult<PathBuf> {
    import_world_folder(world, target_game_dir)
}

/// Wipe a dimension or regenerate the entire world while keeping its seed, rules and data packs.
pub fn reset_world(world: &Path, scope: WorldResetScope) -> InstanceResult<()> {
    let remove_dir = |rel: &str| -> InstanceResult<()> {
        let path = world.join(rel);
        if path.exists() {
            fs::remove_dir_all(&path).map_err(InstanceError::io(&path))?;
        }
        Ok(())
    };
    // First, because nothing is deleted yet if this fails.
    if scope != WorldResetScope::Nether && world.join("level.dat").is_file() {
        reset_level_dat(world, scope)?;
    }
    match scope {
        WorldResetScope::Nether => {
            remove_dir("DIM-1")?;
            remove_dir("dimensions/minecraft/the_nether")?;
        }
        WorldResetScope::End => {
            remove_dir("DIM1")?;
            remove_dir("dimensions/minecraft/the_end")?;
        }
        WorldResetScope::WholeWorld => {
            for dir in [
                "region",
                "entities",
                "poi",
                "DIM-1",
                "DIM1",
                "dimensions",
                "playerdata",
                "players",
                "stats",
                "advancements",
            ] {
                remove_dir(dir)?;
            }
            let lock = world.join("session.lock");
            if lock.is_file() {
                let _ = fs::remove_file(lock);
            }
            // Clear `data/` except for the seed and the rules, which 26.1 moved there.
            let data_dir = world.join("data");
            if data_dir.is_dir() {
                clean_world_data_dir(&data_dir)?;
            }
        }
    }
    Ok(())
}

fn clean_world_data_dir(data_dir: &Path) -> InstanceResult<()> {
    let Ok(entries) = fs::read_dir(data_dir) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if name == "minecraft" && path.is_dir() {
            if let Ok(sub) = fs::read_dir(&path) {
                for item in sub.flatten() {
                    let name = item.file_name();
                    if name == "world_gen_settings.dat" || name == "game_rules.dat" {
                        continue;
                    }
                    let p = item.path();
                    if p.is_dir() {
                        fs::remove_dir_all(&p).map_err(InstanceError::io(&p))?;
                    } else {
                        fs::remove_file(&p).map_err(InstanceError::io(&p))?;
                    }
                }
            }
        } else if path.is_dir() {
            fs::remove_dir_all(&path).map_err(InstanceError::io(&path))?;
        } else {
            fs::remove_file(&path).map_err(InstanceError::io(&path))?;
        }
    }
    Ok(())
}

fn reset_level_dat(world: &Path, scope: WorldResetScope) -> InstanceResult<()> {
    edit_level(world, |data| {
        // A new End gets its dragon only if the old fight is forgotten. Before 1.16 it was saved
        // with the dimension, since 26.1 it is outside of this file.
        let mut has_changed = data.remove("DragonFight").is_some();
        if let Some(Value::Compound(dimensions)) = data.get_mut("DimensionData")
            && let Some(Value::Compound(end)) = dimensions.get_mut("1")
        {
            has_changed |= end.remove("DragonFight").is_some();
        }
        if scope == WorldResetScope::WholeWorld {
            data.insert("Time".to_string(), Value::Long(0));
            data.insert("DayTime".to_string(), Value::Long(0));
            data.remove("Player");
            data.remove("WanderingTraderId");
            has_changed = true;
        }
        has_changed
    })
}

/// Folder holding managed backups for one world: `<game_dir>/backups/<world_folder>/`.
pub fn world_backups_dir(game_dir: &Path, world_folder: &str) -> InstanceResult<PathBuf> {
    Ok(safe_join(&game_dir.join("backups"), world_folder)?)
}

/// List managed backups of a world, newest first.
pub fn list_world_backups(game_dir: &Path, world_folder: &str) -> Vec<WorldBackup> {
    let Ok(dir) = world_backups_dir(game_dir, world_folder) else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut list: Vec<WorldBackup> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip"))
        })
        .filter_map(|path| {
            let meta = fs::metadata(&path).ok()?;
            let created_at = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64);
            let name = path.file_name()?.to_string_lossy().into_owned();
            Some(WorldBackup { name, path, created_at, size: meta.len() })
        })
        .collect();
    list.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| b.name.cmp(&a.name)));
    list
}

/// Create a timestamped ZIP backup inside `<game_dir>/backups/<world_folder>/`.
pub fn create_managed_backup(
    world: &Path,
    game_dir: &Path,
    tag: Option<&str>,
) -> InstanceResult<WorldBackup> {
    let folder = folder_name(world);
    let dir = world_backups_dir(game_dir, &folder)?;
    fs::create_dir_all(&dir).map_err(InstanceError::io(&dir))?;
    let now = unix_now();
    let stamp = local_time(now, "%Y-%m-%d_%H-%M-%S");
    let stem = match tag.filter(|t| !t.is_empty()) {
        Some(tag) => format!("{stamp}-{tag}"),
        None => stamp,
    };
    let mut file_name = format!("{stem}.zip");
    let mut n = 1;
    while dir.join(&file_name).exists() {
        file_name = format!("{stem}-{n}.zip");
        n += 1;
    }
    let target = dir.join(&file_name);
    backup_world(world, &target)?;
    let size = fs::metadata(&target).map_or(0, |meta| meta.len());
    Ok(WorldBackup { name: file_name, path: target, created_at: now, size })
}

/// Replace `world` with the contents of `backup_zip`. Always saves a safety backup of the
/// current world first and swaps atomically so a failed extract never loses the existing world.
pub fn restore_world_backup(
    world: &Path,
    game_dir: &Path,
    backup_zip: &Path,
) -> InstanceResult<WorldBackup> {
    let mut zip = ZipReader::open(backup_zip)?;
    let level = zip
        .files()
        .filter(|name| *name == "level.dat" || name.ends_with("/level.dat"))
        .min_by_key(|name| name.matches('/').count())
        .map(str::to_string)
        .ok_or_else(|| InstanceError::Nbt {
            path: backup_zip.to_path_buf(),
            message: "the archive contains no world".to_string(),
        })?;
    let prefix = level.trim_end_matches("level.dat").to_string();

    let safety = create_managed_backup(world, game_dir, Some("before-restore"))?;
    let saves = world.parent().unwrap_or(world);
    // Both versions lie deeper than worlds do, so that neither the game nor the launcher lists them
    // if the computer stops meanwhile. The next restore of this world cleans up then.
    let work_root = saves.join(".xcv-restore");
    let work = work_root.join(folder_name(world));
    if work.exists() {
        fs::remove_dir_all(&work).map_err(InstanceError::io(&work))?;
    }
    let (staging, displaced) = (work.join("new"), work.join("old"));
    let swapped = zip
        .extract_tree(&prefix, &staging, |relative| relative != "session.lock")
        .map_err(InstanceError::from)
        .and_then(|_| fs::rename(world, &displaced).map_err(InstanceError::io(world)))
        .and_then(|()| {
            fs::rename(&staging, world).map_err(|err| {
                let _ = fs::rename(&displaced, world);
                InstanceError::io(world)(err)
            })
        });
    // The old world only stays here if it could not be put back.
    if world.exists() {
        let _ = fs::remove_dir_all(&work);
        let _ = fs::remove_dir(&work_root);
    }
    swapped.map(|()| safety)
}

/// Remove a single managed backup archive.
pub fn delete_world_backup(backup_zip: &Path) -> InstanceResult<()> {
    fs::remove_file(backup_zip).map_err(InstanceError::io(backup_zip))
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

    #[test]
    fn copy_reset_and_managed_backup_restore_work_safely() {
        let tmp = TempDir::new().expect("temp dir");
        let game_a = tmp.path().join("inst-a");
        let game_b = tmp.path().join("inst-b");
        let w = world(
            &game_a,
            "Survival",
            nbt!({
                "LevelName": "Survival",
                "RandomSeed": 123456i64,
                "Time": 9999i64,
                "DayTime": 5000i64,
                "Player": {"Health": 20.0f32},
                "DragonFight": {"DragonKilled": 1i8},
                "DimensionData": {"1": {"DragonFight": {"DragonKilled": 1i8}, "Other": 1i8}}
            }),
        );
        fs::create_dir_all(w.join("region")).expect("region");
        fs::write(w.join("region/r.0.0.mca"), b"overworld").expect("mca");
        fs::create_dir_all(w.join("DIM-1/region")).expect("nether");
        fs::write(w.join("DIM-1/region/r.0.0.mca"), b"nether").expect("nether mca");
        fs::create_dir_all(w.join("DIM1/region")).expect("end");
        fs::write(w.join("DIM1/region/r.0.0.mca"), b"end").expect("end mca");
        fs::create_dir_all(w.join("datapacks/my_dp")).expect("dp");
        fs::write(w.join("datapacks/my_dp/pack.mcmeta"), b"{}").expect("dp file");
        fs::create_dir_all(w.join("data/minecraft")).expect("data");
        fs::write(w.join("data/minecraft/world_gen_settings.dat"), b"seed-file").expect("wg");
        fs::write(w.join("data/minecraft/game_rules.dat"), b"rules").expect("rules");
        fs::write(w.join("data/raids.dat"), b"raids").expect("raids");

        // Copy to another instance.
        let copied = copy_world_to_instance(&w, &game_b).expect("copy");
        assert!(copied.join("region/r.0.0.mca").is_file());
        assert_eq!(read_world(&copied).expect("copied").seed, Some(123456));

        // Create managed backup before any reset.
        let first = create_managed_backup(&w, &game_a, None).expect("backup");
        assert_eq!(list_world_backups(&game_a, "Survival").len(), 1);

        // Reset Nether only.
        reset_world(&w, WorldResetScope::Nether).expect("reset nether");
        assert!(!w.join("DIM-1").exists());
        assert!(w.join("DIM1/region/r.0.0.mca").is_file());
        assert!(w.join("region/r.0.0.mca").is_file());

        // Reset End only.
        reset_world(&w, WorldResetScope::End).expect("reset end");
        assert!(!w.join("DIM1").exists());
        assert!(w.join("region/r.0.0.mca").is_file());
        let level = nbt::read_file(&w.join("level.dat")).expect("level");
        assert!(get(&level, &["Data", "DragonFight"]).is_none());
        assert!(get(&level, &["Data", "DimensionData", "1", "DragonFight"]).is_none());
        assert!(get(&level, &["Data", "DimensionData", "1", "Other"]).is_some());
        assert!(get(&level, &["Data", "Player"]).is_some(), "only the fight is forgotten");

        // Reset whole world: seed, datapacks, and world_gen_settings.dat survive; terrain & Time reset.
        reset_world(&w, WorldResetScope::WholeWorld).expect("reset whole");
        assert!(!w.join("region").exists());
        assert!(!w.join("data/raids.dat").exists());
        assert!(w.join("data/minecraft/world_gen_settings.dat").is_file());
        assert!(w.join("data/minecraft/game_rules.dat").is_file());
        assert!(w.join("datapacks/my_dp/pack.mcmeta").is_file());
        let after_reset = read_world(&w).expect("read after reset");
        assert_eq!(after_reset.seed, Some(123456));
        assert_eq!(after_reset.ticks, 0);

        // Something is left of a restore that was interrupted.
        let left = game_a.join("saves/.xcv-restore/Survival/new");
        fs::create_dir_all(&left).expect("left");
        fs::copy(w.join("level.dat"), left.join("level.dat")).expect("left");
        assert_eq!(list_worlds(&game_a).len(), 1);

        // Restore first backup: terrain and Nether come back, plus a safety backup was created.
        let safety = restore_world_backup(&w, &game_a, &first.path).expect("restore");
        assert!(safety.name.contains("before-restore"));
        assert!(w.join("region/r.0.0.mca").is_file());
        assert!(w.join("DIM-1/region/r.0.0.mca").is_file());
        assert_eq!(read_world(&w).expect("restored").ticks, 9999);
        assert_eq!(list_world_backups(&game_a, "Survival").len(), 2);
        assert!(!game_a.join("saves/.xcv-restore").exists());

        delete_world_backup(&safety.path).expect("delete backup");
        assert_eq!(list_world_backups(&game_a, "Survival").len(), 1);
    }
    #[test]
    fn worlds_with_links_are_not_copied_in_part() {
        let tmp = TempDir::new().expect("temp dir");
        let linked = world(tmp.path(), "Linked", nbt!({"LevelName": "Linked"}));
        let elsewhere = tmp.path().join("elsewhere");
        fs::create_dir_all(&elsewhere).expect("dir");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&elsewhere, linked.join("region")).expect("link");
        #[cfg(windows)]
        junction::create(&elsewhere, linked.join("region")).expect("link");

        let zip = tmp.path().join("backup.zip");
        assert!(matches!(backup_world(&linked, &zip), Err(InstanceError::HasLinks(_))));
        assert!(!zip.exists());
        assert!(clone_world(&linked, "Copy").is_err());
        assert!(import_world(&linked, &tmp.path().join("other")).is_err());
        assert_eq!(list_worlds(tmp.path()).len(), 1);
    }
}
