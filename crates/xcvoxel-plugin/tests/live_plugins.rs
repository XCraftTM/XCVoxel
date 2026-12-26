//! Runs the example plugins against the real servers. Run with
//! `cargo test -p xcvoxel-plugin --test live_plugins -- --ignored --nocapture`.

use std::path::Path;
use std::sync::Arc;

use xcvoxel_core::{ContentType, LoaderKind};
use xcvoxel_net::{DownloadRequest, NetClient};
use xcvoxel_plugin::{PluginHost, PluginPackage, plugin_store, store_record};
use xcvoxel_store::{FileSource, SearchQuery, Target};

async fn try_plugin(folder: &str, project: &str, target: Target) {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins").join(folder);
    let tmp = tempfile::tempdir().expect("temp dir");
    let plugin = PluginPackage::read(&source).expect("read").install(tmp.path()).expect("install");
    let net = NetClient::new(None, false).expect("client");
    let host = PluginHost::new(&plugin, &net, Arc::new(|_| None)).expect("host");
    let record = store_record(&plugin.manifest);
    let store = plugin_store(&net, &record, &plugin.manifest, Arc::new(host));

    let page = store.search(&SearchQuery::new(ContentType::Mod)).await.expect("search");
    assert!(page.total >= 2);
    let details = store.project(project).await.expect("project");
    let versions = store.versions(project, ContentType::Mod, &target).await.expect("versions");
    let version = versions.first().expect("a version");
    let file = &version.files[0];
    println!("{}: {} ({} versions)", details.summary.title, version.name, versions.len());
    let FileSource::Direct { urls, .. } = &file.source else { panic!("no link") };
    let request = DownloadRequest::new(&urls[0], tmp.path().join("file.jar"), &file.file_name)
        .hash(file.hashes.best());
    net.download_batch(vec![request], 1, |_| {}).await.expect("download");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses the real service"]
async fn geyser() {
    try_plugin("geyser-downloads", "geyser", Target::new("26.4", LoaderKind::Fabric)).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "uses the real service"]
async fn maven() {
    try_plugin("maven-mods", "fabric-api", Target::new("26.4.1", LoaderKind::Fabric)).await;
}
