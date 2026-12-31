//! Starts real Minecraft versions with real mod loaders and ends them once they run.
//!
//! These tests need the network, a display and some gigabytes of disk space, so they only run on
//! request:
//!
//! ```text
//! cargo test -p xcvoxel-launch --test live_launch -- --ignored --nocapture fabric
//! ```

use std::time::Duration;

use tokio::sync::mpsc;
use xcvoxel_auth::LaunchAuth;
use xcvoxel_core::{
    GraphicsBackend, InstanceRecord, LauncherConfig, LauncherPaths, LoaderKind, MemoryOptions,
    OwnOptions, TweakOptions, WindowOptions,
};
use xcvoxel_instance::InstanceSettings;
use xcvoxel_launch::{LaunchEvent, PrepareConfig, prepare_instance, start_prepared_instance};
use xcvoxel_net::NetClient;

/// Lines that only appear once the game has opened its window, so its libraries fit the computer.
const RUNNING_MARKERS: [&str; 4] =
    ["Backend library: LWJGL", "LWJGL Version", "LWJGL version", "Starting up SoundSystem"];

/// Prepare and start an instance, wait until the game runs, end it. Returns the log.
async fn launch(loader: LoaderKind, mc_version: &str, loader_marker: &str) -> Vec<String> {
    // Shared between runs, so that repeated tests do not download everything again.
    let root = std::env::temp_dir().join("xcvoxel-e2e");
    let paths = LauncherPaths::from_root(&root, true);
    paths.ensure_dirs().expect("folders");
    let net =
        NetClient::with_cache_db(Some(paths.blobs_dir()), Some(paths.http_cache_file()), true)
            .expect("net client");

    let slug = format!("{loader:?}-{mc_version}").to_lowercase();
    let cfg = PrepareConfig {
        instance: InstanceRecord {
            id: slug.clone(),
            name: slug.clone(),
            slug: slug.clone(),
            group_name: "Tests".into(),
            sort_order: 0,
            mc_version: mc_version.into(),
            loader,
            loader_version: None,
            graphics_backend: GraphicsBackend::Auto,
            icon_key: "minecraft:grass_block".into(),
            plate: String::new(),
            banner: String::new(),
            playtime_secs: 0,
            last_played_at: None,
            created_at: 0,
            updated_at: 0,
            pinned: false,
        },
        settings: InstanceSettings {
            game: OwnOptions {
                memory: Some(MemoryOptions::up_to(2048)),
                window: Some(WindowOptions {
                    width: Some(854),
                    height: Some(480),
                    ..WindowOptions::default()
                }),
                tweaks: Some(TweakOptions { old_versions: true, ..TweakOptions::default() }),
                ..OwnOptions::default()
            },
            ..InstanceSettings::default()
        },
        launcher: LauncherConfig::default(),
        paths,
        quick_play: None,
        proxy_password: None,
        repair: false,
    };
    let prepared = prepare_instance(
        &net,
        &cfg,
        |stage| println!("[{}] {}", cfg.instance.slug, stage.label()),
        |_| {},
    )
    .await
    .unwrap_or_else(|err| panic!("{slug}: {err}"));
    println!(
        "[{slug}] loader {:?}, Java {}",
        prepared.loader_version, prepared.java.version_string
    );
    // Let a second run prove that everything is reused.
    // Nobody signs in on a test computer. The game notices and stays in its main menu.
    let auth = LaunchAuth {
        username: "XCVoxelTest".into(),
        uuid: "00000000-0000-4000-8000-000000000001".into(),
        access_token: "0".into(),
    };
    let (tx, mut events) = mpsc::unbounded_channel();
    let mut handle = start_prepared_instance(prepared, auth, tx).await.expect("start");

    let mut log = Vec::new();
    let mut running = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(150);
    while let Ok(Some(event)) = tokio::time::timeout_at(deadline, events.recv()).await {
        match event {
            LaunchEvent::LogLine { line, .. } => {
                if !running && RUNNING_MARKERS.iter().any(|marker| line.contains(marker)) {
                    running = true;
                    println!("[{slug}] running: {line}");
                }
                log.push(line);
                let loader_seen =
                    loader_marker.is_empty() || log.iter().any(|line| line.contains(loader_marker));
                if running && loader_seen {
                    handle.kill();
                }
            }
            LaunchEvent::Exited { exit_code, crash_hint, killed, .. } => {
                assert!(
                    killed,
                    "{slug} ended on its own with {exit_code:?}, hint {crash_hint:?}\n{}",
                    log[log.len().saturating_sub(60)..].join("\n")
                );
                return log;
            }
            _ => {}
        }
    }
    handle.kill();
    panic!("{slug} did not start in time\n{}", log[log.len().saturating_sub(60)..].join("\n"));
}

macro_rules! live_tests {
    ($($name:ident: $loader:ident $version:literal, $marker:literal;)*) => {$(
        #[tokio::test]
        #[ignore = "downloads and starts Minecraft"]
        async fn $name() {
            launch(LoaderKind::$loader, $version, $marker).await;
        }
    )*};
}

live_tests! {
    vanilla_26_4_1: Vanilla "26.4.1", "";
    vanilla_1_5_2: Vanilla "1.5.2", "";
    vanilla_1_7_10: Vanilla "1.7.10", "";
    fabric_26_4: Fabric "26.4", "Loading Minecraft 26.4 with Fabric Loader";
    quilt_1_21_1: Quilt "1.21.1", "Quilt Loader";
    neoforge_1_21_1: NeoForge "1.21.1", "NeoForge";
    neoforge_26_4: NeoForge "26.4.1", "NeoForge";
    forge_1_20_1: Forge "1.20.1", "ModLauncher";
    forge_1_12_2: Forge "1.12.2", "Forge Mod Loader";
    forge_1_7_10: Forge "1.7.10", "Forge Mod Loader";
    forge_1_6_4: Forge "1.6.4", "Forge Mod Loader";
    forge_1_5_2: Forge "1.5.2", "Forge Mod Loader";
    legacy_fabric_1_8_9: LegacyFabric "1.8.9", "Fabric Loader";
    babric_b1_7_3: Babric "b1.7.3", "Fabric Loader";
    ornithe_1_7_10: Ornithe "1.7.10", "Fabric Loader";
    liteloader_1_12_2: LiteLoader "1.12.2", "LiteLoader";
    cleanroom_1_12_2: Cleanroom "1.12.2", "Cleanroom";
}
