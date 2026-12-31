//! Looking for a release and installing it, against a local server.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use ed25519_dalek::{Signer, SigningKey};
use semver::Version;
use tempfile::TempDir;
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};
use xcvoxel_core::{UpdateChannel, ZipBuilder};
use xcvoxel_net::{HashAlgorithm, NetClient, hash_bytes};
use xcvoxel_update::{
    CurrentBuild, Installation, PackageKind, Release, ReleaseFile, UpdateError, UpdateSource,
    nightly_version,
};

fn key() -> SigningKey {
    SigningKey::from_bytes(&[42; 32])
}

async fn serve(server: &MockServer, name: &str, body: impl Into<Vec<u8>>) {
    Mock::given(path(name))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body.into()))
        .mount(server)
        .await;
}

/// Announce a release whose signature belongs to `signed`.
async fn announce_at(server: &MockServer, endpoint: &str, release: &Release, signed: &[u8]) {
    serve(server, endpoint, serde_json::to_vec(release).expect("json")).await;
    let signature = BASE64_STANDARD.encode(key().sign(signed).to_bytes());
    serve(server, &format!("{endpoint}.sig"), signature).await;
}

async fn announce(release: &Release, signed: &[u8]) -> (MockServer, UpdateSource) {
    let server = MockServer::start().await;
    announce_at(&server, "/update.json", release, signed).await;
    let public = BASE64_STANDARD.encode(key().verifying_key().as_bytes());
    let source = UpdateSource::new(&format!("{}/update.json", server.uri()), &public);
    (server, source.expect("local addresses are fine"))
}

fn release(version: &str, files: Vec<ReleaseFile>) -> Release {
    Release {
        format_version: 1,
        channel: UpdateChannel::Stable,
        version: version.parse().expect("version"),
        commit: None,
        published_at: None,
        notes: "Better".into(),
        page: "https://example.org/release".into(),
        files,
    }
}

fn nightly_release(
    version: &str,
    commit: &str,
    published_at: i64,
    files: Vec<ReleaseFile>,
) -> Release {
    Release {
        format_version: 1,
        channel: UpdateChannel::Nightly,
        version: version.parse().expect("version"),
        commit: Some(commit.into()),
        published_at: Some(published_at),
        notes: "Latest main commit".into(),
        page: "https://example.org/releases/tag/nightly".into(),
        files,
    }
}

#[tokio::test]
async fn only_newer_releases_with_a_valid_signature_count() {
    let net = NetClient::new(None, false).expect("client");
    let current: Version = "0.3.0".parse().expect("version");
    let new = release("0.10.0", Vec::new());
    let raw = serde_json::to_vec(&new).expect("json");

    let (_server, source) = announce(&new, &raw).await;
    assert_eq!(source.newer_release(&net, &current).await.expect("valid"), Some(new.clone()));
    let same = source.newer_release(&net, &new.version).await.expect("valid");
    assert_eq!(same, None);

    let (_server, forged) = announce(&new, b"something else").await;
    assert!(forged.newer_release(&net, &current).await.is_err());

    let later_format = Release { format_version: 2, ..new };
    let raw = serde_json::to_vec(&later_format).expect("json");
    let (_server, source) = announce(&later_format, &raw).await;
    let result = source.newer_release(&net, &current).await;
    assert!(matches!(result, Err(UpdateError::BadRelease(_))));
}

#[test]
fn descriptions_only_come_from_safe_places() {
    for url in ["https://example.org/update.json", "http://127.0.0.1:8080/update.json"] {
        assert!(UpdateSource::new(url, "key").is_some());
    }
    for url in ["http://example.org/update.json", "file:///C:/update.json", "update.json", ""] {
        assert!(UpdateSource::new(url, "key").is_none(), "{url}");
    }
}

#[test]
fn nightly_version_and_auto_derived_channel_urls() {
    // 2026-12-29 03:00:00 UTC
    let version = nightly_version("0.1.0", 1_798_513_200, "24B0A78deadbeef").expect("version");
    assert_eq!(version.to_string(), "0.1.0-nightly.20261229+24b0a78");

    let source = UpdateSource::new(
        "https://github.com/XCraftTM/XCVoxel/releases/latest/download/update.json",
        "key",
    )
    .expect("source");
    assert!(source.has_channel(UpdateChannel::Stable));
    assert!(source.has_channel(UpdateChannel::Nightly));
    assert_eq!(
        source.url_for(UpdateChannel::Nightly),
        Some("https://github.com/XCraftTM/XCVoxel/releases/download/nightly/update.json")
    );
}

#[tokio::test]
async fn nightly_same_day_commit_and_channel_switching() {
    let net = NetClient::new(None, false).expect("client");
    let server = MockServer::start().await;
    let public = BASE64_STANDARD.encode(key().verifying_key().as_bytes());

    let stable = release("0.1.0", Vec::new());
    let stable_raw = serde_json::to_vec(&stable).expect("json");
    announce_at(&server, "/releases/latest/download/update.json", &stable, &stable_raw).await;

    let nightly = nightly_release("0.1.0-nightly.20261229+bbbbbbb", "bbbbbbb", 2_000, Vec::new());
    let nightly_raw = serde_json::to_vec(&nightly).expect("json");
    announce_at(&server, "/releases/download/nightly/update.json", &nightly, &nightly_raw).await;

    let source = UpdateSource::new(
        &format!("{}/releases/latest/download/update.json", server.uri()),
        &public,
    )
    .expect("source");

    // Stable user switches to Nightly -> offered nightly build.
    let on_stable = CurrentBuild {
        version: "0.1.0".parse().unwrap(),
        channel: UpdateChannel::Stable,
        commit: Some("aaaaaaa".into()),
        published_at: Some(1_000),
    };
    assert_eq!(source.check(&net, &on_stable, UpdateChannel::Stable).await.unwrap(), None);
    assert_eq!(
        source.check(&net, &on_stable, UpdateChannel::Nightly).await.unwrap(),
        Some(nightly.clone())
    );

    // Nightly user on an earlier same-day commit gets the newer commit.
    let older_nightly = CurrentBuild {
        version: "0.1.0-nightly.20261229+aaaaaaa".parse().unwrap(),
        channel: UpdateChannel::Nightly,
        commit: Some("aaaaaaa".into()),
        published_at: Some(1_500),
    };
    assert_eq!(
        source.check(&net, &older_nightly, UpdateChannel::Nightly).await.unwrap(),
        Some(nightly.clone())
    );

    // Same commit -> up to date.
    let same_nightly = CurrentBuild {
        version: "0.1.0-nightly.20261229+bbbbbbb".parse().unwrap(),
        channel: UpdateChannel::Nightly,
        commit: Some("bbbbbbb".into()),
        published_at: Some(2_000),
    };
    assert_eq!(source.check(&net, &same_nightly, UpdateChannel::Nightly).await.unwrap(), None);

    // Nightly user switches back to Stable -> offered stable release.
    assert_eq!(
        source.check(&net, &same_nightly, UpdateChannel::Stable).await.unwrap(),
        Some(stable)
    );
}

#[tokio::test]
async fn missing_channel_release_404_returns_none() {
    let net = NetClient::new(None, false).expect("client");
    let server = MockServer::start().await;
    Mock::given(path("/releases/download/nightly/update.json"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    let public = BASE64_STANDARD.encode(key().verifying_key().as_bytes());
    let source = UpdateSource::new(
        &format!("{}/releases/latest/download/update.json", server.uri()),
        &public,
    )
    .expect("source");
    let current = CurrentBuild {
        version: "0.1.0".parse().unwrap(),
        channel: UpdateChannel::Stable,
        commit: None,
        published_at: None,
    };
    assert_eq!(source.check(&net, &current, UpdateChannel::Nightly).await.unwrap(), None);
}

#[tokio::test]
async fn a_folder_is_updated_from_the_right_file() {
    let tmp = TempDir::new().expect("temp dir");
    let folder = tmp.path().join("XCVoxel");
    std::fs::create_dir(&folder).expect("dir");
    let program = format!("xcvoxel{}", std::env::consts::EXE_SUFFIX);
    std::fs::write(folder.join(&program), "old").expect("write");
    let zip = tmp.path().join("new.zip");
    let mut builder = ZipBuilder::create(&zip).expect("create");
    builder.add_bytes(&program, b"new").expect("add");
    builder.finish().expect("finish");
    let bytes = std::fs::read(zip).expect("read");

    let server = MockServer::start().await;
    serve(&server, "/good.zip", bytes.clone()).await;
    serve(&server, "/broken.zip", "something else").await;
    let file = |name: &str, targets: &[&str]| ReleaseFile {
        kind: PackageKind::Portable,
        targets: targets.iter().map(ToString::to_string).collect(),
        name: name.into(),
        url: format!("{}/{name}", server.uri()),
        size: bytes.len() as u64,
        sha256: hash_bytes(&bytes, HashAlgorithm::Sha256),
    };
    let here = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let work_dir = tmp.path().join("work");
    let net = NetClient::new(Some(tmp.path().join("blobs")), false).expect("client");
    let installation = Installation::Portable(folder.clone());
    let read = || std::fs::read_to_string(folder.join(&program)).expect("read");

    let elsewhere = release("1.0.0", vec![file("good.zip", &["plan9-mips"])]);
    assert!(!installation.can_install(&elsewhere));
    let result = installation.install(&net, &elsewhere, &work_dir, |_| {}).await;
    assert!(matches!(result, Err(UpdateError::NoFile)));

    let damaged = release("1.0.0", vec![file("broken.zip", &[&here])]);
    assert!(installation.install(&net, &damaged, &work_dir, |_| {}).await.is_err());
    assert_eq!(read(), "old");

    let good = release("1.0.0", vec![file("good.zip", &["plan9-mips", &here])]);
    static LOADED: AtomicU64 = AtomicU64::new(0);
    let on_progress = |p: xcvoxel_net::DownloadProgress| {
        LOADED.store(p.downloaded_bytes, Ordering::Relaxed);
    };
    installation.install(&net, &good, &work_dir, on_progress).await.expect("update");
    assert_eq!(read(), "new");
    assert_eq!(LOADED.load(Ordering::Relaxed), bytes.len() as u64);
    assert!(!tmp.path().join("blobs").exists(), "no other instance needs a copy");
}

#[tokio::test]
async fn staged_download_leaves_running_files_untouched_until_applied() {
    let tmp = TempDir::new().expect("temp dir");
    let folder = tmp.path().join("XCVoxel");
    std::fs::create_dir(&folder).expect("dir");
    let program = format!("xcvoxel{}", std::env::consts::EXE_SUFFIX);
    std::fs::write(folder.join(&program), "old").expect("write");
    let zip = tmp.path().join("staged.zip");
    let mut builder = ZipBuilder::create(&zip).expect("create");
    builder.add_bytes(&program, b"staged-new").expect("add");
    builder.finish().expect("finish");
    let bytes = std::fs::read(zip).expect("read");

    let server = MockServer::start().await;
    Mock::given(path("/staged.zip"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(bytes.clone()))
        .expect(1)
        .mount(&server)
        .await;

    let here = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
    let good = release(
        "1.1.0",
        vec![ReleaseFile {
            kind: PackageKind::Portable,
            targets: vec![here],
            name: "staged.zip".into(),
            url: format!("{}/staged.zip", server.uri()),
            size: bytes.len() as u64,
            sha256: hash_bytes(&bytes, HashAlgorithm::Sha256),
        }],
    );
    let work_dir = tmp.path().join("work");
    let net = NetClient::new(Some(tmp.path().join("blobs")), false).expect("client");
    let installation = Installation::Portable(folder.clone());

    let staged = installation.download(&net, &good, &work_dir, |_| {}).await.expect("download");
    assert!(staged.package_path().is_file());
    assert_eq!(std::fs::read_to_string(folder.join(&program)).expect("read"), "old");

    // Calling download again reuses the already verified file without another HTTP request.
    static REUSED_EVENTS: AtomicUsize = AtomicUsize::new(0);
    let staged_again = installation
        .download(&net, &good, &work_dir, |_| {
            REUSED_EVENTS.fetch_add(1, Ordering::Relaxed);
        })
        .await
        .expect("reused download");
    assert_eq!(REUSED_EVENTS.load(Ordering::Relaxed), 1);

    // If the staged package is tampered with on disk, apply() rejects it.
    std::fs::write(staged_again.package_path(), b"tampered").expect("tamper");
    assert!(staged_again.apply().is_err());
    assert_eq!(std::fs::read_to_string(folder.join(&program)).expect("read"), "old");

    // Restore valid bytes and apply cleanly.
    std::fs::write(staged.package_path(), &bytes).expect("restore");
    staged.apply().expect("apply");
    assert_eq!(std::fs::read_to_string(folder.join(&program)).expect("read"), "staged-new");
}
