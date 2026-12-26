//! Checks the clients against the real services. Run with
//! `cargo test -p xcvoxel-store-builtin --test live_stores -- --ignored`.

use std::sync::Arc;

use xcvoxel_core::{ContentType, LoaderKind, StoreConfigRecord, StoreKind, StoreTrustTier};
use xcvoxel_net::{DownloadRequest, NetClient};
use xcvoxel_store::{
    FileSource, LocalFile, PackSource, SearchQuery, SortBy, StoreProvider, StoreRegistry, Target,
    plan_install, plan_missing_mods,
};
use xcvoxel_store_builtin::build_store;

fn net() -> NetClient {
    NetClient::new(None, false).expect("client")
}

fn store(net: &NetClient, id: &str, kind: StoreKind) -> Arc<dyn StoreProvider> {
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
    build_store(net, &record, None).expect("store")
}

#[tokio::test]
#[ignore = "uses the real service"]
async fn modrinth() {
    let net = net();
    let store = store(&net, "modrinth", StoreKind::BuiltinModrinth);
    for content in [
        ContentType::Mod,
        ContentType::Modpack,
        ContentType::ResourcePack,
        ContentType::Shader,
        ContentType::DataPack,
        ContentType::Plugin,
    ] {
        let query = SearchQuery { sort: SortBy::Downloads, limit: 3, ..SearchQuery::new(content) };
        let page = store.search(&query).await.expect("search");
        assert_eq!(page.items.len(), 3, "{content:?}");
        println!("{content:?}: {} ({})", page.items[0].title, page.total);
        assert!(!store.filters(content).await.expect("filters").is_empty());
        let versions = store.versions(&page.items[0].id, content, &Target::default()).await;
        assert!(!versions.expect("versions").is_empty(), "{content:?}");
    }

    let target = Target::new("1.21.1", LoaderKind::Fabric);
    let sodium = store.project("sodium").await.expect("project");
    assert_eq!(sodium.summary.title, "Sodium");
    assert!(!sodium.summary.author.is_empty());
    let versions = store.versions(&sodium.summary.id, ContentType::Mod, &target).await.expect("v");
    let newest = versions[0].clone();
    assert!(store.changelog("", &newest.id).await.expect("changelog").is_some());
    let ids = [&versions[0], &versions[1]].map(|v| (v.project_id.clone(), v.id.clone()));
    let found = store.versions_by_id(&ids).await.expect("by id");
    assert!(found.iter().all(|(project, _)| project.title == "Sodium"));
    assert!(ids.iter().all(|(_, id)| found.iter().any(|(_, version)| version.id == *id)));

    // An older file is recognized and gets an update.
    let old = versions.last().expect("version");
    let FileSource::Direct { urls, .. } = &old.files[0].source else { panic!("source") };
    let dir = tempfile::tempdir().expect("dir");
    let path = dir.path().join("old.jar");
    let request = DownloadRequest::new(&urls[0], &path, "old").hash(old.files[0].hashes.best());
    net.download_batch(vec![request], 1, |_| {}).await.expect("download");
    let files = [LocalFile::read(&path).expect("read")];
    assert_eq!(store.identify(&files).await.expect("identify")[&0].id, old.id);
    let latest = store.latest_for(&files, ContentType::Mod, &target).await.expect("latest");
    assert!(latest[&0].published >= old.published);

    let registry = StoreRegistry::new(vec![store.clone()]);
    let iris = store.project("iris").await.expect("iris").summary;
    let version = store.versions(&iris.id, ContentType::Mod, &target).await.expect("v").remove(0);
    let plan = plan_install(&registry, vec![(iris, version)], &target, &[]).await.expect("plan");
    let names: Vec<_> = plan.items.iter().map(|item| item.project.title.as_str()).collect();
    println!("{names:?}, unresolved {:?}", plan.unresolved);
    assert!(names.contains(&"Sodium"));
    let missing = ["fabric-api".to_string(), "cloth-config".to_string()];
    let plan = plan_missing_mods(&registry, &missing, &target).await;
    assert_eq!(plan.items.len(), 2, "{:?}", plan.unresolved);
}

async fn check_packs(store: Arc<dyn StoreProvider>, text: &str) {
    let popular = store.search(&SearchQuery::new(ContentType::Modpack)).await.expect("popular");
    assert!(!popular.items.is_empty());
    let query = SearchQuery { text: text.into(), ..SearchQuery::new(ContentType::Modpack) };
    let page = store.search(&query).await.expect("search");
    println!(
        "{} popular, found {:?}",
        popular.total,
        page.items.iter().map(|p| &p.title).collect::<Vec<_>>()
    );
    let project = &page.items[0];
    let details = store.project(&project.id).await.expect("project");
    assert_eq!(details.summary.title, project.title);
    let versions = store
        .versions(&project.id, ContentType::Modpack, &Target::default())
        .await
        .expect("versions");
    let newest = &versions[0];
    let pack = store.modpack(&project.id, &newest.id).await.expect("pack");
    let PackSource::Plan(plan) = pack else { panic!("expected a plan") };
    println!(
        "{} {}: {} {:?} {:?}, {} files, {} archives, {} jar mods",
        plan.name,
        plan.version,
        plan.mc_version,
        plan.loader,
        plan.loader_version,
        plan.files.len(),
        plan.archives.len(),
        plan.jar_mods.len()
    );
    assert!(!plan.mc_version.is_empty());
    assert!(plan.files.len() + plan.archives.len() > 0);
}

#[tokio::test]
#[ignore = "uses the real service"]
async fn ftb() {
    let net = net();
    let ftb = store(&net, "ftb", StoreKind::BuiltinFtb);
    let direwolf = ftb.project("126").await.expect("pack");
    assert_eq!(direwolf.loaders, [LoaderKind::NeoForge]);
    let versions = ftb.versions("126", ContentType::Modpack, &Target::default()).await.expect("v");
    println!("{:?}", ftb.changelog("126", &versions[0].id).await.expect("changelog").is_some());
    check_packs(ftb, "sky").await;
}

#[tokio::test]
#[ignore = "uses the real service"]
async fn atlauncher() {
    let net = net();
    let atl = store(&net, "atlauncher", StoreKind::BuiltinAtLauncher);
    check_packs(atl.clone(), "sevtech").await;
    check_packs(atl, "moonquest").await;
}

#[tokio::test]
#[ignore = "uses the real service"]
async fn technic() {
    let net = net();
    let technic = store(&net, "technic", StoreKind::BuiltinTechnic);
    check_packs(technic.clone(), "tekkit legends").await;
    check_packs(technic, "https://www.technicpack.net/modpack/tekkitmain.552547").await;
}

#[tokio::test]
#[ignore = "uses the real service"]
async fn hangar() {
    let net = net();
    let hangar = store(&net, "hangar", StoreKind::BuiltinHangar);
    let query = SearchQuery { text: "viaversion".into(), ..SearchQuery::new(ContentType::Plugin) };
    let page = hangar.search(&query).await.expect("search");
    let project = &page.items[0];
    let details = hangar.project(&project.id).await.expect("project");
    println!("{:?} {:?} {:?}", details.summary, details.links, details.license);
    let versions =
        hangar.versions(&project.id, ContentType::Plugin, &Target::default()).await.expect("v");
    assert!(versions[0].files[0].hashes.sha256.is_some());
}

#[tokio::test]
#[ignore = "uses the real service"]
async fn github() {
    let net = net();
    let github = store(&net, "github", StoreKind::BuiltinGitHub);
    let page = github.search(&SearchQuery::new(ContentType::Mod)).await.expect("search");
    println!("{:?}", page.items.iter().map(|p| &p.id).collect::<Vec<_>>());
    let query = SearchQuery {
        text: "https://github.com/FabricMC/fabric".into(),
        ..SearchQuery::new(ContentType::Mod)
    };
    let page = github.search(&query).await.expect("repo");
    let id = &page.items[0].id;
    let details = github.project(id).await.expect("project");
    println!("{:?} {}", details.summary, details.license.unwrap_or_default());
    let versions = github.versions(id, ContentType::Mod, &Target::default()).await.expect("v");
    for version in versions.iter().take(4) {
        println!("{} {:?} {:?}", version.files[0].file_name, version.mc_versions, version.loaders);
    }
    assert!(!versions.is_empty());
}
