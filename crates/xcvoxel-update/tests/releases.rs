//! Looking for a release and installing it, against a local server.

use std::sync::atomic::{AtomicU64, Ordering};

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use ed25519_dalek::{Signer, SigningKey};
use semver::Version;
use tempfile::TempDir;
use wiremock::matchers::path;
use wiremock::{Mock, MockServer, ResponseTemplate};
use xcvoxel_core::ZipBuilder;
use xcvoxel_net::{HashAlgorithm, NetClient, hash_bytes};
use xcvoxel_update::{Installation, PackageKind, Release, ReleaseFile, UpdateError, UpdateSource};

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
async fn announce(release: &Release, signed: &[u8]) -> (MockServer, UpdateSource) {
    let server = MockServer::start().await;
    serve(&server, "/update.json", serde_json::to_vec(release).expect("json")).await;
    let signature = BASE64_STANDARD.encode(key().sign(signed).to_bytes());
    serve(&server, "/update.json.sig", signature).await;
    let public = BASE64_STANDARD.encode(key().verifying_key().as_bytes());
    let source = UpdateSource::new(&format!("{}/update.json", server.uri()), &public);
    (server, source.expect("local addresses are fine"))
}

fn release(version: &str, files: Vec<ReleaseFile>) -> Release {
    Release {
        format_version: 1,
        version: version.parse().expect("version"),
        notes: "Better".into(),
        page: "https://example.org/release".into(),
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
    let installation = Installation::Portable(folder.clone());
    let read = || std::fs::read_to_string(folder.join(&program)).expect("read");

    let elsewhere = release("1.0.0", vec![file("good.zip", &["plan9-mips"])]);
    assert!(!installation.can_install(&elsewhere));
    let result = installation.install(&elsewhere, &work_dir, |_| {}).await;
    assert!(matches!(result, Err(UpdateError::NoFile)));

    let damaged = release("1.0.0", vec![file("broken.zip", &[&here])]);
    assert!(installation.install(&damaged, &work_dir, |_| {}).await.is_err());
    assert_eq!(read(), "old");

    let good = release("1.0.0", vec![file("good.zip", &["plan9-mips", &here])]);
    static LOADED: AtomicU64 = AtomicU64::new(0);
    let on_progress = |p: xcvoxel_net::DownloadProgress| {
        LOADED.store(p.downloaded_bytes, Ordering::Relaxed);
    };
    installation.install(&good, &work_dir, on_progress).await.expect("update");
    assert_eq!(read(), "new");
    assert_eq!(LOADED.load(Ordering::Relaxed), bytes.len() as u64);
}
