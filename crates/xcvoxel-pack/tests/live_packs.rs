//! Installs real packs into temporary folders. Run with
//! `cargo test -p xcvoxel-pack --test live_packs -- --ignored --nocapture`.

use std::path::Path;

use xcvoxel_core::{LoaderKind, StoreConfigRecord, StoreKind, StoreTrustTier, list_files};
use xcvoxel_instance::{ContentIndex, ContentKind};
use xcvoxel_net::NetClient;
use xcvoxel_pack::{
    InstallRequest, InstalledPack, PreparedPack, download_pack, find_instances, prepare_store_pack,
    read_pack_url,
};
use xcvoxel_store::{InstanceDirs, StoreRegistry};
use xcvoxel_store_builtin::build_store;

fn setup() -> (NetClient, StoreRegistry) {
    let net = NetClient::new(None, false).expect("client");
    let stores = [
        ("modrinth", StoreKind::BuiltinModrinth),
        ("ftb", StoreKind::BuiltinFtb),
        ("atlauncher", StoreKind::BuiltinAtLauncher),
        ("technic", StoreKind::BuiltinTechnic),
    ];
    let stores = stores
        .into_iter()
        .map(|(id, kind)| {
            let record = StoreConfigRecord {
                id: id.into(),
                name: id.into(),
                kind,
                base_url: None,
                enabled: true,
                priority: 1,
                trust_tier: StoreTrustTier::BuiltIn,
                accent_color: String::new(),
                config_json: String::new(),
                created_at: 0,
            };
            build_store(&net, &record, None).expect("store")
        })
        .collect();
    (net, StoreRegistry::new(stores))
}

async fn install(net: &NetClient, pack: PreparedPack, dir: &Path) -> InstalledPack {
    let (game_dir, staging) = (dir.join("minecraft"), dir.join("staging"));
    let name = pack.plan.name.clone();
    let request = InstallRequest {
        net,
        dirs: InstanceDirs { instance: dir, game: &game_dir, staging: &staging },
        concurrency: 12,
        declined: pack.declined_by_default(),
        is_update: false,
    };
    let downloaded = download_pack(request, pack, |_| {}).await.expect("download");
    let installed = downloaded.install(&|| true).expect("install");
    let files = list_files(&game_dir).expect("files");
    let tracked = ContentIndex::new(dir).list(ContentKind::Mod).len();
    println!(
        "{name}: {} {:?} {:?}, {} files, {tracked} known mods, {} by hand",
        installed.mc_version,
        installed.loader,
        installed.loader_version,
        files.len(),
        installed.manual.len()
    );
    assert!(files.iter().any(|(path, _)| path.starts_with("mods/")), "no mods");
    installed
}

async fn install_from_store(store: &str, project: &str) -> InstalledPack {
    let (net, registry) = setup();
    let provider = registry.get(store).expect("store");
    let versions = provider
        .versions(project, xcvoxel_core::ContentType::Modpack, &xcvoxel_store::Target::default())
        .await
        .expect("versions");
    let version = versions.first().expect("a version");
    let pack =
        prepare_store_pack(&registry, &net, store, project, &version.id).await.expect("pack");
    let dir = tempfile::tempdir().expect("temp dir");
    install(&net, pack, dir.path()).await
}

#[tokio::test]
#[ignore = "downloads a real pack"]
async fn modrinth() {
    let installed = install_from_store("modrinth", "BYN9yKrV").await;
    assert_eq!(installed.loader, LoaderKind::Fabric);
}

#[tokio::test]
#[ignore = "downloads a real pack"]
async fn technic() {
    let installed = install_from_store("technic", "tc-redux").await;
    println!("{installed:?}");
}

#[tokio::test]
#[ignore = "downloads a real pack"]
async fn atlauncher() {
    install_from_store("atlauncher", &std::env::var("ATL_PACK").unwrap_or("80".into())).await;
}

#[tokio::test]
#[ignore = "downloads a real pack"]
async fn ftb() {
    install_from_store("ftb", &std::env::var("FTB_PACK").unwrap_or("4".into())).await;
}

#[tokio::test]
#[ignore = "downloads a real pack"]
async fn packwiz() {
    let (net, registry) = setup();
    let url = "https://raw.githubusercontent.com/skywardmc/adrenaline/main/versions/fabric/1.21.1/pack.toml";
    let pack = read_pack_url(url, &net, &registry).await.expect("pack");
    let dir = tempfile::tempdir().expect("temp dir");
    install(&net, pack, dir.path()).await;
}

/// Only looks at what is installed on this computer.
#[test]
#[ignore = "depends on the installed launchers"]
fn other_launchers() {
    for found in find_instances() {
        println!(
            "{}: {} [{}] {} {:?} {:?} icon:{} played:{}s patches:{}",
            found.launcher.display_name(),
            found.name,
            found.group.as_deref().unwrap_or("-"),
            found.mc_version,
            found.loader,
            found.loader_version,
            found.icon.is_some(),
            found.playtime_secs,
            found.settings.patches.len()
        );
    }
}
