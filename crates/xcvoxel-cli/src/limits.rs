//! What AI assistants may not do. They read texts of strangers, which can try to talk them into
//! something. The user can do all of it in the launcher or in a terminal.

use std::path::{Component, Path, PathBuf, Prefix};

use xcvoxel_app::{AppResult, Launcher};
use xcvoxel_instance::settings::split_command_line;
use xcvoxel_launch::QuickPlay;

use crate::actions::{Configure, error, find_world};

/// Switches of Java for memory and garbage collection, besides those of single collectors.
const SWITCHES: [&str; 21] = [
    "AlwaysPreTouch",
    "DisableExplicitGC",
    "ExplicitGCInvokesConcurrent",
    "ParallelRefProcEnabled",
    "PerfDisableSharedMem",
    "UnlockDiagnosticVMOptions",
    "UnlockExperimentalVMOptions",
    "UseAdaptiveSizePolicy",
    "UseCompactObjectHeaders",
    "UseCompressedClassPointers",
    "UseCompressedOops",
    "UseConcMarkSweepGC",
    "UseG1GC",
    "UseLargePages",
    "UseNUMA",
    "UseParallelGC",
    "UseSerialGC",
    "UseShenandoahGC",
    "UseStringDeduplication",
    "UseTransparentHugePages",
    "UseZGC",
];
/// The same with a number.
const NUMBERS: [&str; 24] = [
    "ConcGCThreads",
    "GCPauseIntervalMillis",
    "GCTimeRatio",
    "InitialHeapSize",
    "InitialRAMPercentage",
    "InitiatingHeapOccupancyPercent",
    "LargePageSizeInBytes",
    "MaxDirectMemorySize",
    "MaxGCPauseMillis",
    "MaxHeapFreeRatio",
    "MaxHeapSize",
    "MaxMetaspaceSize",
    "MaxNewSize",
    "MaxRAMPercentage",
    "MaxTenuringThreshold",
    "MetaspaceSize",
    "MinHeapFreeRatio",
    "MinRAMPercentage",
    "NewRatio",
    "NewSize",
    "ParallelGCThreads",
    "ReservedCodeCacheSize",
    "SoftMaxHeapSize",
    "SurvivorRatio",
];
/// Most properties can load files or send the user's token somewhere. These cannot.
const PROPERTIES: [&str; 6] = [
    "file.encoding",
    "fml.readTimeout",
    "java.net.preferIPv4Stack",
    "sun.rmi.dgc.server.gcInterval",
    "user.country",
    "user.language",
];
/// Mod loaders take other options, some of which load mods from anywhere.
const GAME_OPTIONS: [&str; 7] =
    ["--demo", "--disableChat", "--fullscreen", "--height", "--port", "--server", "--width"];

/// Numbers like `512`, `4G` or `12.5`.
fn is_number(text: &str) -> bool {
    let digits = text.strip_suffix(['k', 'K', 'm', 'M', 'g', 'G', 't', 'T']).unwrap_or(text);
    digits.starts_with(|c: char| c.is_ascii_digit())
        && digits.chars().all(|c| c.is_ascii_digit() || c == '.')
}

/// Letters and digits, but nothing a path or an address needs.
fn is_word(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

fn is_harmless_for_java(argument: &str) -> bool {
    let of_collector = |name: &str| {
        ["G1", "Shenandoah", "Z"].iter().any(|start| name.starts_with(start)) && is_word(name)
    };
    let sizes = ["-Xms", "-Xmx", "-Xmn", "-Xss"];
    if let Some(size) = sizes.iter().find_map(|option| argument.strip_prefix(option)) {
        return is_number(size);
    }
    if let Some(flag) = argument.strip_prefix("-XX:") {
        return match (flag.strip_prefix(['+', '-']), flag.split_once('=')) {
            (Some(name), None) => SWITCHES.contains(&name) || of_collector(name),
            (None, Some((name, value))) => {
                (NUMBERS.contains(&name) || of_collector(name)) && is_number(value)
            }
            _ => false,
        };
    }
    let property = argument.strip_prefix("-D").and_then(|property| property.split_once('='));
    property.is_some_and(|(name, value)| PROPERTIES.contains(&name) && is_word(value))
}

fn is_harmless_for_game(argument: &str) -> bool {
    let name = argument.split_once('=').map_or(argument, |(name, _)| name);
    !argument.starts_with('-') || GAME_OPTIONS.contains(&name)
}

/// Check arguments, except for those the user had there already.
fn check_arguments(before: &str, after: &str, is_harmless: fn(&str) -> bool) -> AppResult<()> {
    let (before, after) = (split_command_line(before), split_command_line(after));
    let new = after.strip_prefix(before.as_slice()).unwrap_or(&after);
    match new.iter().find(|argument| !is_harmless(argument)) {
        Some(argument) => Err(error(format!(
            "assistants may not set '{argument}'. The user can add it in the instance's settings in \
             the launcher"
        ))),
        None => Ok(()),
    }
}

/// Check the parts of a change that decide what is executed.
pub async fn check_change(launcher: &Launcher, name: &str, change: &Configure) -> AppResult<()> {
    let inst = launcher.find_instance(name)?;
    let config = launcher.config();
    let now = launcher.settings(&inst)?.game.over(&config.game);
    if let Some(arguments) = &change.jvm_arguments {
        check_arguments(&now.arguments.java, arguments, is_harmless_for_java)?;
    }
    if let Some(arguments) = &change.game_arguments {
        check_arguments(&now.arguments.game, arguments, is_harmless_for_game)?;
    }
    if let Some(java) = change.java.as_ref().filter(|java| !java.is_empty()) {
        // Only compared as text: looking at a path in the network already signs in there.
        let found = launcher.java_installations().await?.into_iter().map(|java| java.path);
        let known: Vec<PathBuf> =
            found.chain(config.java_paths.into_values()).chain(now.java.path).collect();
        if !known.iter().any(|known| known == Path::new(java)) {
            let known: Vec<_> = known.iter().map(|path| path.display().to_string()).collect();
            return Err(error(format!(
                "assistants may only choose a Java the launcher found: {}. The user can pick \
                 another one in the instance's settings in the launcher",
                known.join(", ")
            )));
        }
    }
    Ok(())
}

/// Modpacks come from a store or from a drive of this computer.
pub fn check_pack_source(launcher: &Launcher, source: &str) -> AppResult<()> {
    let store = source.split_once(':').map(|(store, _)| store);
    let path = Path::new(source);
    let is_local = match path.components().next() {
        Some(Component::Prefix(prefix)) => matches!(prefix.kind(), Prefix::Disk(_)),
        _ => true,
    };
    if store.is_some_and(|store| launcher.registry().get(store).is_ok())
        || (path.is_absolute() && is_local)
    {
        return Ok(());
    }
    Err(error(
        "assistants may only install modpacks as store:project, or from the full path of a file or \
         folder on this computer. The user can import everything else in the launcher",
    ))
}

/// Where the game goes right away. The game must not mistake it for one of its options.
pub fn quick_play(
    launcher: &Launcher,
    instance: &str,
    world: Option<String>,
    server: Option<String>,
) -> AppResult<Option<QuickPlay>> {
    if let Some(world) = world {
        let world = find_world(launcher, &launcher.find_instance(instance)?, &world)?.folder;
        if world.starts_with('-') {
            return Err(error(format!("the world '{world}' cannot be opened right away")));
        }
        return Ok(Some(QuickPlay::World(world)));
    }
    let is_address = |server: &String| {
        !server.starts_with('-')
            && server.chars().all(|c| c.is_alphanumeric() || ".-_:[]".contains(c))
    };
    match server.filter(|server| !server.is_empty()) {
        Some(server) if !is_address(&server) => {
            Err(error(format!("'{server}' is not the address of a server")))
        }
        server => Ok(server.map(QuickPlay::Server)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_java_arguments_are_harmless() {
        for fine in [
            "-Xmx8G",
            "-XX:+UseG1GC",
            "-XX:-UseCompressedOops",
            "-XX:G1NewSizePercent=30",
            "-XX:+ZGenerational",
            "-XX:MaxRAMPercentage=62.5",
            "-Dfile.encoding=UTF-8",
        ] {
            assert!(is_harmless_for_java(fine), "{fine}");
        }
        for risky in [
            "-javaagent:a.jar",
            "@arguments",
            "a.Main",
            "",
            "-cp",
            "-Xbootclasspath/a:a.jar",
            "-Xmx",
            "-Xlog:gc:file",
            "-XX:OnError=calc",
            "-XX:OnOutOfMemoryError=1",
            "-XX:+HeapDumpOnOutOfMemoryError",
            "-XX:Flags=a",
            "-XX:ZPath=a",
            "-XX:+UseG1GC=1",
            "-Dfabric.addMods=a.jar",
            "-Dminecraft.api.session.host=https://example.org",
            "-Duser.language=../a",
        ] {
            assert!(!is_harmless_for_java(risky), "{risky}");
        }
    }

    #[test]
    fn arguments_of_the_user_may_stay() {
        let own = "-javaagent:mine.jar -Xmx4G";
        let check = |after: &str| check_arguments(own, after, is_harmless_for_java);
        check("-javaagent:mine.jar -Xmx4G -XX:+UseZGC").expect("added");
        check("-Xmx6G").expect("replaced");
        assert!(check("-Xmx4G -javaagent:other.jar").is_err());
        assert!(check("\"-javaagent:mine.jar -Xmx4G\"").is_err());

        // A value for an option of the user that loads mods.
        let game =
            |after: &str| check_arguments("--fabric.addMods a.jar", after, is_harmless_for_game);
        game("--fabric.addMods a.jar --width 1280 --height=720").expect("added");
        assert!(game("--fabric.addMods b.jar").is_err());
        assert!(check_arguments("", "--tweakClass a.B", is_harmless_for_game).is_err());
    }
}
