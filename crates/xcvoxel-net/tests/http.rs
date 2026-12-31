//! Client behavior against a local mock server: caching, redirects, retries, checksums.

use std::sync::{Arc, Mutex};

use tempfile::TempDir;
use wiremock::matchers::{header, header_exists, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};
use xcvoxel_core::{ProxyConfig, ProxyKind};
use xcvoxel_net::{
    DownloadProgress, DownloadRequest, ExpectedHash, HashAlgorithm, Headers, NetClient, NetError,
    SECRET_QUERY, from_disk, hash_bytes,
};

/// Nothing listens here.
const NOWHERE: &str = "http://127.0.0.1:9/";

fn client(tmp: &TempDir) -> NetClient {
    NetClient::with_cache_db(Some(tmp.path().join("blobs")), Some(tmp.path().join("t.db")), false)
        .expect("client")
        .with_connection_check(NOWHERE)
}

#[tokio::test]
async fn a_missing_connection_is_told_from_a_server_that_is_down() {
    let tmp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    Mock::given(path("/")).respond_with(ResponseTemplate::new(200)).mount(&server).await;
    let (online, offline) = (client(&tmp).with_connection_check(server.uri()), client(&tmp));
    let answers = tokio::join!(online.get_bytes(NOWHERE), offline.get_bytes(NOWHERE));
    assert!(matches!(answers, (Err(NetError::Http { .. }), Err(NetError::Offline))));
    assert!(online.is_online());
    assert!(!offline.connection_changed(true).await);
    offline.get_bytes(&server.uri()).await.expect("answer");
    assert!(offline.connection_changed(false).await);
}

#[tokio::test]
async fn credentials_stay_on_their_host_after_a_redirect() {
    let tmp = TempDir::new().unwrap();
    let (store, cdn) = (MockServer::start().await, MockServer::start().await);
    Mock::given(method("GET"))
        .and(path("/file"))
        .and(header("authorization", "Bearer secret"))
        .respond_with(
            ResponseTemplate::new(302).insert_header("location", format!("{}/blob", cdn.uri())),
        )
        .mount(&store)
        .await;
    // The CDN fails the request if the token shows up.
    Mock::given(path("/blob"))
        .and(header_exists("authorization"))
        .respond_with(ResponseTemplate::new(400))
        .with_priority(1)
        .mount(&cdn)
        .await;
    Mock::given(path("/blob"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"jar"))
        .mount(&cdn)
        .await;

    let headers: Headers = vec![("Authorization".into(), "Bearer secret".into())];
    let dest = tmp.path().join("mod.jar");
    let request = DownloadRequest::new(format!("{}/file", store.uri()), &dest, "mod")
        .headers(headers)
        .hash(Some(ExpectedHash::sha512(hash_bytes(b"jar", HashAlgorithm::Sha512))));
    client(&tmp).download_file(&request).await.expect("download");
    assert_eq!(std::fs::read(dest).unwrap(), b"jar");
}

#[tokio::test]
async fn cached_answers_survive_an_outage_but_not_a_404() {
    let tmp = TempDir::new().unwrap();
    // Built directly instead of taken from the pool, so dropping it really stops it.
    let server = MockServer::builder().start().await;
    let url = format!("{}/meta.json", server.uri());
    Mock::given(path("/meta.json"))
        .respond_with(ResponseTemplate::new(200).set_body_string("[1,2]"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    let net = client(&tmp);
    let first: Vec<u8> = net.get_json_cached(&url, 0, None).await.expect("first");
    assert_eq!(first, [1, 2]);

    // Nothing is mounted any more, so the server answers 404.
    let gone = net.get_json_cached::<Vec<u8>>(&url, 0, None).await;
    assert!(matches!(gone, Err(NetError::HttpStatus { status: 404, .. })));

    drop(server);
    let offline: Vec<u8> = net.get_json_cached(&url, 0, None).await.expect("offline");
    assert_eq!(offline, [1, 2]);
}

#[tokio::test]
async fn whoever_asked_too_often_gets_the_old_answer() {
    let tmp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    let url = format!("{}/repo", server.uri());
    let first = ResponseTemplate::new(200).set_body_string("old");
    Mock::given(path("/repo")).respond_with(first).up_to_n_times(1).mount(&server).await;
    let limited = ResponseTemplate::new(403).insert_header("x-ratelimit-remaining", "0");
    Mock::given(path("/repo")).respond_with(limited).mount(&server).await;
    let net = client(&tmp);
    for _ in 0..2 {
        let answer = net.get_bytes_cached_with(&url, &Headers::new(), 0).await;
        assert_eq!(answer.expect("answer"), b"old");
    }
    let other = net.get_bytes(&url).await;
    assert!(matches!(other, Err(NetError::HttpStatus { status: 429, .. })));
}

#[tokio::test]
async fn old_answers_come_from_the_disk_without_a_request() {
    let tmp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    let answer = ResponseTemplate::new(200).set_body_string("old");
    Mock::given(path("/project")).respond_with(answer).expect(1).mount(&server).await;
    let net = client(&tmp);
    let url = format!("{}/project", server.uri());
    // Already too old when it arrives.
    let ask = |url: String| {
        let net = net.clone();
        async move { net.get_bytes_cached_with(&url, &Headers::new(), 0).await }
    };

    assert!(matches!(from_disk(ask(url.clone())).await, Err(NetError::Offline)));
    ask(url.clone()).await.expect("answer");
    assert_eq!(from_disk(ask(url.clone())).await.expect("from the disk"), b"old");
    assert!(matches!(from_disk(net.get_bytes(&url)).await, Err(NetError::Offline)));
    assert!(net.is_online());
}

#[tokio::test]
async fn damaged_downloads_are_retried_and_never_kept() {
    let tmp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    Mock::given(path("/lib.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"broken"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(path("/lib.jar"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(b"correct"))
        .mount(&server)
        .await;
    let dest = tmp.path().join("lib.jar");
    let request = DownloadRequest::new(format!("{}/lib.jar", server.uri()), &dest, "lib")
        .hash(Some(ExpectedHash::sha1(hash_bytes(b"correct", HashAlgorithm::Sha1))));
    client(&tmp).download_file(&request).await.expect("second try works");
    assert_eq!(std::fs::read(dest).unwrap(), b"correct");
}

#[tokio::test]
async fn large_files_report_progress_while_they_load() {
    let tmp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    let body = vec![7_u8; 3 * 1024 * 1024];
    Mock::given(path("/big.zip"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(body.clone()))
        .mount(&server)
        .await;
    let request = |name: &str| {
        DownloadRequest::new(format!("{}/big.zip", server.uri()), tmp.path().join(name), "big")
    };
    let size = body.len() as u64;
    let reports = Arc::new(Mutex::new(Vec::new()));
    let seen = reports.clone();
    let files = vec![request("a.zip").size(Some(size)), request("b.zip").size(Some(size))];
    let on_progress = move |progress| seen.lock().unwrap().push(progress);
    client(&tmp).download_batch(files, 1, on_progress).await.expect("download");

    let reports = std::mem::take(&mut *reports.lock().unwrap());
    let numbers: Vec<_> = reports.iter().map(|r| (r.downloaded_bytes, r.completed_files)).collect();
    assert!(numbers.iter().any(|(bytes, done)| (1..size).contains(bytes) && *done == 0));
    assert!(numbers.is_sorted(), "{numbers:?}");
    assert_eq!(numbers.last(), Some(&(2 * size, 2)));
    assert!(reports.iter().all(|r| r.total_bytes == 2 * size));

    // One file of unknown size makes the sum useless.
    let unknown = Arc::new(Mutex::new(0));
    let seen = unknown.clone();
    let files = vec![request("c.zip")];
    let on_progress = move |p: DownloadProgress| *seen.lock().unwrap() += p.total_bytes;
    client(&tmp).download_batch(files, 1, on_progress).await.expect("download");
    assert_eq!(*unknown.lock().unwrap(), 0);
}

#[tokio::test]
async fn raw_requests_obey_the_redirect_rule_and_size_limit() {
    let tmp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    Mock::given(path("/away"))
        .respond_with(ResponseTemplate::new(302).insert_header("location", "http://127.0.0.1:1/x"))
        .mount(&server)
        .await;
    Mock::given(path("/big"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0_u8; 4096]))
        .mount(&server)
        .await;
    let net = client(&tmp);
    let deny = |_: &url::Url| false;
    let away =
        net.request_raw("GET", &format!("{}/away", server.uri()), &vec![], None, 1024, &deny).await;
    assert!(matches!(away, Err(NetError::BlockedRedirect(_))));
    let big =
        net.request_raw("GET", &format!("{}/big", server.uri()), &vec![], None, 1024, &deny).await;
    assert!(matches!(big, Err(NetError::TooLarge { .. })));
}

#[tokio::test]
async fn keys_in_the_address_are_neither_saved_nor_shown() {
    let tmp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    Mock::given(path("/packs"))
        .and(query_param("k", "geheim"))
        .respond_with(ResponseTemplate::new(200).set_body_string("mine"))
        .mount(&server)
        .await;
    let net = client(&tmp);
    let headers: Headers = vec![(format!("{SECRET_QUERY}k"), "geheim".into())];
    let packs = format!("{}/packs?page=1", server.uri());
    let answer = net.get_bytes_cached_with(&packs, &headers, 60).await.expect("answer");
    assert_eq!(answer, b"mine");

    let cache = net.get_bytes_cached_with(&packs, &headers, 60);
    assert_eq!(from_disk(cache).await.expect("saved"), b"mine");
    let without = Headers::new();
    let other = net.get_bytes_cached_with(&packs, &without, 60);
    assert!(from_disk(other).await.is_err(), "somebody without the key does not see the answer");
    for file in std::fs::read_dir(tmp.path()).unwrap().flatten() {
        let raw = std::fs::read(file.path()).unwrap();
        assert!(!raw.windows(6).any(|part| part == b"geheim"), "{:?}", file.path());
    }

    // Down, but this computer is online.
    let net = net.with_connection_check(server.uri());
    for address in [format!("{}/other", server.uri()), format!("{NOWHERE}packs")] {
        let err = net.get_bytes_with(&address, &headers).await.expect_err(&address);
        assert!(!format!("{err} {err:?}").contains("geheim"), "{err:?}");
    }
}

#[tokio::test]
async fn a_manual_proxy_gets_everything_but_this_computer() {
    let tmp = TempDir::new().unwrap();
    let server = MockServer::start().await;
    Mock::given(path("/file"))
        .respond_with(ResponseTemplate::new(200).set_body_string("file"))
        .mount(&server)
        .await;
    let proxy = |port| ProxyConfig {
        kind: ProxyKind::Http,
        host: "127.0.0.1".into(),
        port,
        ..ProxyConfig::default()
    };
    let net = client(&tmp);
    net.apply_proxy(&proxy(server.address().port()), None).expect("proxy");
    let far_away = net.get_bytes("http://store.invalid/file").await.expect("through the proxy");
    assert_eq!(far_away, b"file");

    net.apply_proxy(&proxy(9), None).expect("proxy");
    let port = server.address().port();
    for host in ["127.0.0.1", "localhost"] {
        let here = net.get_bytes(&format!("http://{host}:{port}/file")).await;
        assert_eq!(here.expect("without the proxy"), b"file");
    }
}
