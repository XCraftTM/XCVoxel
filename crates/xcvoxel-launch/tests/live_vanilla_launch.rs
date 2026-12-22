//! Live end-to-end verification tests against Mojang Piston Meta v2, local JVM discovery,
//! and real Vanilla Minecraft 26.4.1 preparation + process launch + kill.
//!
//! Marked `#[ignore]` so default CI `cargo test --workspace` stays fast and offline-safe.
//! Run locally with:
//! `cargo test -p xcvoxel-launch --test live_vanilla_launch -- --ignored --nocapture`

use std::time::Duration;

use tempfile::TempDir;
use tokio::sync::mpsc;
use xcvoxel_auth::offline_launch_auth;
use xcvoxel_core::{GraphicsBackend, InstanceRecord, LauncherPaths, LoaderKind};
use xcvoxel_java::detect_installations;
use xcvoxel_launch::{
    JvmPreset, LaunchEvent, PrepareConfig, prepare_vanilla_instance, spawn_prepared_instance,
};
use xcvoxel_meta::MojangMetaClient;
use xcvoxel_net::NetClient;

#[tokio::test]
#[ignore = "live network test against Mojang Piston Meta v2"]
async fn live_piston_meta_parses_26_4_1_and_1_21_11() {
    let tmp = TempDir::new().expect("temp dir");
    let paths = LauncherPaths::from_root(tmp.path(), true);
    paths.ensure_dirs().unwrap();

    let net = NetClient::with_cache_db(Some(paths.blobs_dir()), Some(paths.database_file()), true)
        .expect("net client");

    let meta = MojangMetaClient::new();
    let manifest = meta.fetch_manifest(&net).await.expect("fetch manifest");
    println!(
        "Latest release: {}, snapshot: {}, total versions: {}",
        manifest.latest.release,
        manifest.latest.snapshot,
        manifest.versions.len()
    );
    assert!(manifest.versions.len() > 100);

    let v26 = meta.fetch_version_details(&net, "26.4.1").await.expect("26.4.1 details");
    assert_eq!(v26.required_java_major(), 25);
    assert_eq!(v26.main_class, "net.minecraft.client.main.Main");

    let v121 = meta.fetch_version_details(&net, "1.21.11").await.expect("1.21.11 details");
    assert_eq!(v121.required_java_major(), 21);

    let javas = detect_installations(&paths);
    println!("Detected {} local Java installation(s):", javas.len());
    for j in &javas {
        println!(
            "  Java {} ({}) [{}] -> {}",
            j.major,
            j.version_string,
            j.vendor,
            j.path.display()
        );
    }
    assert!(!javas.is_empty(), "expected at least one local Java installation");
}

#[tokio::test]
#[ignore = "live end-to-end download and launch of real Vanilla Minecraft 26.4.1"]
async fn live_end_to_end_vanilla_26_4_1_prepare_launch_and_kill() {
    // Reuse a stable scratch root under temp so repeated local runs benefit from CAS cache.
    let root = std::env::temp_dir().join("xcvoxel-e2e-26-4-1");
    let paths = LauncherPaths::from_root(&root, true);
    paths.ensure_dirs().unwrap();

    let net = NetClient::with_cache_db(Some(paths.blobs_dir()), Some(paths.database_file()), true)
        .expect("net client");

    let instance = InstanceRecord {
        id: "e2e-26-4-1".into(),
        slug: "e2e-vanilla-26-4-1".into(),
        name: "E2E Vanilla 26.4.1".into(),
        group_name: "Testing".into(),
        sort_order: 0,
        mc_version: "26.4.1".into(),
        loader: LoaderKind::Vanilla,
        loader_version: None,
        graphics_backend: GraphicsBackend::OpenGl,
        icon_key: "grass".into(),
        playtime_secs: 0,
        last_played_at: None,
        created_at: 0,
        updated_at: 0,
        pinned: false,
    };

    let cfg = PrepareConfig {
        instance,
        paths: paths.clone(),
        min_memory_mb: 512,
        max_memory_mb: 2048,
        jvm_preset: JvmPreset::GenerationalZgc,
        max_concurrency: 12,
        custom_java_path: None,
        quick_play_singleplayer: None,
        quick_play_multiplayer: None,
    };

    let prepared = prepare_vanilla_instance(
        &net,
        &cfg,
        |stage| println!("[stage] {}", stage.label()),
        |prog| {
            if prog.completed_files == prog.total_files || prog.completed_files % 100 == 0 {
                println!(
                    "[download] {}/{} files ({:.1} MB)",
                    prog.completed_files,
                    prog.total_files,
                    prog.downloaded_bytes as f64 / (1024.0 * 1024.0)
                );
            }
        },
    )
    .await
    .expect("prepare Vanilla 26.4.1");

    // Verify options.txt OpenGL patch was applied.
    let opts = std::fs::read_to_string(prepared.game_dir.join("options.txt")).expect("options.txt");
    assert!(
        opts.contains("preferredGraphicsBackend:\"opengl\""),
        "expected OpenGL backend patch in options.txt, got: {opts}"
    );

    let auth = offline_launch_auth("XCVoxelSmoke").expect("offline auth");
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut handle = spawn_prepared_instance(prepared, auth, tx).expect("spawn Minecraft 26.4.1");

    let mut saw_minecraft_boot = false;
    let mut saw_exit = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(25);

    while tokio::time::Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_secs(2), rx.recv()).await {
            Ok(Some(LaunchEvent::Started { pid, .. })) => {
                println!("[started] PID={pid:?}");
            }
            Ok(Some(LaunchEvent::LogLine { stream, line })) => {
                println!("[{stream:?}] {line}");
                if line.contains("Setting user: XCVoxelSmoke")
                    || line.contains("Backend library:")
                    || line.contains("Environment:")
                    || line.contains("Created:")
                {
                    saw_minecraft_boot = true;
                    handle.kill();
                }
            }
            Ok(Some(LaunchEvent::Exited { exit_code, duration_secs, crash_hint, .. })) => {
                println!(
                    "[exited] code={exit_code:?} duration={duration_secs}s crash_hint={crash_hint:?}"
                );
                saw_exit = true;
                break;
            }
            Ok(Some(_)) => {}
            Ok(None) => break,
            Err(_) => {
                if saw_minecraft_boot {
                    break;
                }
            }
        }
    }

    if !saw_exit {
        handle.kill();
        let _ = tokio::time::timeout(Duration::from_secs(5), async {
            while let Some(ev) = rx.recv().await {
                if matches!(ev, LaunchEvent::Exited { .. }) {
                    saw_exit = true;
                    break;
                }
            }
        })
        .await;
    }

    assert!(saw_minecraft_boot, "expected Minecraft 26.4.1 to boot and log player/engine startup");
    assert!(saw_exit, "expected clean LaunchEvent::Exited after kill");
}
