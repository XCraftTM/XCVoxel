//! Files shared between instances of a sync group, and builds copied from a mod project.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use xcvoxel_core::write_file_atomic;

use crate::error::{LaunchError, LaunchResult};

const OPTIONS: &str = "options.txt";
const SERVERS: &str = "servers.dat";

/// Options that belong to one instance: data version, last server, renderer and packs.
const PRIVATE_OPTIONS: [&str; 6] = [
    "version",
    "lastServer",
    "preferredGraphicsBackend",
    "resourcePacks",
    "incompatibleResourcePacks",
    "startedCleanly",
];

/// Copy the group's settings into an instance before it starts.
pub fn pull_shared_files(group_dir: &Path, game_dir: &Path) -> LaunchResult<()> {
    merge_options(&group_dir.join(OPTIONS), &game_dir.join(OPTIONS))?;
    copy_if_present(&group_dir.join(SERVERS), &game_dir.join(SERVERS))
}

/// Store an instance's settings for the group after it was closed.
pub fn push_shared_files(group_dir: &Path, game_dir: &Path) -> LaunchResult<()> {
    merge_options(&game_dir.join(OPTIONS), &group_dir.join(OPTIONS))?;
    copy_if_present(&game_dir.join(SERVERS), &group_dir.join(SERVERS))
}

fn copy_if_present(source: &Path, target: &Path) -> LaunchResult<()> {
    if source.is_file() {
        let bytes = fs::read(source).map_err(LaunchError::io(source))?;
        write_file_atomic(target, &bytes)?;
    }
    Ok(())
}

/// Take over options from `source`. Options only one side knows stay, because Minecraft
/// versions differ in what they support.
fn merge_options(source: &Path, target: &Path) -> LaunchResult<()> {
    if !source.is_file() {
        return Ok(());
    }
    let read = |path: &Path| -> LaunchResult<Vec<(String, String)>> {
        if !path.is_file() {
            return Ok(Vec::new());
        }
        let raw = fs::read_to_string(path).map_err(LaunchError::io(path))?;
        Ok(raw
            .lines()
            .filter_map(|line| line.split_once(':'))
            .map(|(key, value)| (key.to_string(), value.to_string()))
            .collect())
    };
    let incoming = read(source)?;
    let mut merged = read(target)?;
    // Minecraft 1.13 renamed all keys, so key bindings only fit versions on the same side of it.
    let named_keys = |options: &[(String, String)]| {
        let binding = options.iter().find(|(key, _)| key.starts_with("key_"));
        binding.map(|(_, value)| value.starts_with("key."))
    };
    let target_keys = named_keys(&merged);
    let keys_fit = target_keys.is_none() || named_keys(&incoming) == target_keys;

    for (key, value) in incoming {
        if PRIVATE_OPTIONS.contains(&key.as_str()) || (key.starts_with("key_") && !keys_fit) {
            continue;
        }
        match merged.iter_mut().find(|(existing, _)| *existing == key) {
            Some(entry) => entry.1 = value,
            None => merged.push((key, value)),
        }
    }
    let text: String = merged.iter().map(|(key, value)| format!("{key}:{value}\n")).collect();
    Ok(write_file_atomic(target, text.as_bytes())?)
}

/// Copy the newest JAR of a Gradle project into `mods`, replacing the previous one.
/// Returns the file name, or `None` when the project has not been built.
pub fn install_dev_build(project: &Path, game_dir: &Path) -> LaunchResult<Option<String>> {
    let mut newest: Option<(SystemTime, PathBuf)> = None;
    // Multi-loader projects keep one `build` folder per loader; the chosen folder is that one.
    for entry in fs::read_dir(project.join("build/libs")).into_iter().flatten().flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        let extra = ["-sources.jar", "-javadoc.jar", "-dev.jar", "-dev-shadow.jar", "-all-dev.jar"];
        if !name.ends_with(".jar") || extra.iter().any(|suffix| name.ends_with(suffix)) {
            continue;
        }
        let modified = entry.metadata().and_then(|meta| meta.modified());
        let modified = modified.map_err(LaunchError::io(&path))?;
        if newest.as_ref().is_none_or(|(time, _)| modified > *time) {
            newest = Some((modified, path));
        }
    }
    let Some((_, source)) = newest else { return Ok(None) };
    let name = source.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mods = game_dir.join("mods");
    fs::create_dir_all(&mods).map_err(LaunchError::io(&mods))?;

    let marker = mods.join(".xcvoxel-dev");
    if let Ok(previous) = fs::read_to_string(&marker)
        && previous != name
        && let Ok(old) = xcvoxel_core::safe_join(&mods, previous.trim())
        && old.is_file()
    {
        fs::remove_file(&old).map_err(LaunchError::io(&old))?;
    }
    let target = mods.join(&name);
    fs::copy(&source, &target).map_err(LaunchError::io(&source))?;
    write_file_atomic(&marker, name.as_bytes())?;
    Ok(Some(name))
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;

    #[test]
    fn groups_share_options_but_not_private_ones() {
        let tmp = TempDir::new().expect("temp dir");
        let (group, a, b) = (tmp.path().join("g"), tmp.path().join("a"), tmp.path().join("b"));
        fs::create_dir_all(&a).expect("a");
        fs::create_dir_all(&b).expect("b");
        fs::write(a.join(OPTIONS), "version:5136\nfov:0.5\nkey_key.jump:key.keyboard.space\n")
            .expect("a options");
        fs::write(a.join(SERVERS), b"servers").expect("servers");
        fs::write(b.join(OPTIONS), "version:1\nfov:0.0\nkey_key.jump:57\nonlyB:1\n").expect("b");

        pull_shared_files(&group, &b).expect("empty group changes nothing");
        push_shared_files(&group, &a).expect("push");
        pull_shared_files(&group, &b).expect("pull");
        assert_eq!(
            fs::read_to_string(b.join(OPTIONS)).expect("read"),
            "version:1\nfov:0.5\nkey_key.jump:57\nonlyB:1\n",
            "old key codes stay, everything else follows the group"
        );
        assert_eq!(fs::read(b.join(SERVERS)).expect("read"), b"servers");
    }

    #[test]
    fn dev_builds_replace_each_other() {
        let tmp = TempDir::new().expect("temp dir");
        let (project, game) = (tmp.path().join("mod"), tmp.path().join("game"));
        assert_eq!(install_dev_build(&project, &game).expect("not built"), None);
        let libs = project.join("build/libs");
        fs::create_dir_all(&libs).expect("libs");
        fs::write(libs.join("m-1.0.jar"), b"1").expect("jar");
        fs::write(libs.join("m-1.0-sources.jar"), b"s").expect("sources");
        assert_eq!(install_dev_build(&project, &game).expect("one").as_deref(), Some("m-1.0.jar"));

        fs::remove_file(libs.join("m-1.0.jar")).expect("clean");
        fs::write(libs.join("m-1.1.jar"), b"2").expect("jar");
        fs::write(game.join("mods/other.jar"), b"o").expect("other");
        install_dev_build(&project, &game).expect("two");
        assert!(!game.join("mods/m-1.0.jar").exists());
        assert!(game.join("mods/m-1.1.jar").is_file() && game.join("mods/other.jar").is_file());
    }
}
