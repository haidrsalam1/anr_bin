//! Release listing and downloads against a local server.
#![cfg(unix)]
mod common;
use anr_core::Error;
use anr_core::fsutil::sha256_bytes;
use anr_core::package::Kind;
use anr_core::releases::{DownloadProgress, Release};
use common::server::{Server, asset};
use std::sync::Mutex;

const FULL: &str = "anr-fg-V.B1-full.zip";

fn content() -> Vec<u8> {
    (0..200_000u32).flat_map(u32::to_le_bytes).collect()
}

async fn setup(sums: &str) -> (Server, Release) {
    let server = Server::start().await;
    server.put(FULL, content());
    server.put("SHA256SUMS.txt", sums.as_bytes().to_vec());
    let release = Release {
        tag_name: "FG-V.B1".into(),
        name: None,
        prerelease: false,
        draft: false,
        published_at: None,
        body: None,
        assets: vec![asset(&server, FULL, content().len()), asset(&server, "SHA256SUMS.txt", sums.len())],
    };
    (server, release)
}

fn good_sums() -> String {
    format!("{}  {FULL}\n", sha256_bytes(&content()))
}

#[tokio::test]
async fn downloads_verifies_and_reuses() {
    let (server, release) = setup(&good_sums()).await;
    let dir = tempfile::tempdir().unwrap();
    let steps = Mutex::new(vec![]);
    let log = |p| steps.lock().unwrap().push(p);
    let file = server.client().download(&release, Kind::Full, dir.path(), &log).await.unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), content());
    assert!(steps.lock().unwrap().contains(&DownloadProgress::Verifying));
    server.client().download(&release, Kind::Full, dir.path(), &log).await.unwrap();
    assert_eq!(steps.lock().unwrap().last(), Some(&DownloadProgress::Cached));
    assert_eq!(server.requests(FULL).len(), 1, "an intact file is not downloaded again");

    std::fs::write(&file, "damaged").unwrap();
    server.client().download(&release, Kind::Full, dir.path(), &log).await.unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), content(), "a damaged file is replaced");
}

#[tokio::test]
async fn continues_an_interrupted_download() {
    let (server, release) = setup(&good_sums()).await;
    let dir = tempfile::tempdir().unwrap();
    server.cut_next(FULL, 100_000);
    assert!(server.client().download(&release, Kind::Full, dir.path(), &|_| ()).await.is_err());
    assert!(!dir.path().join(FULL).exists());
    server.client().download(&release, Kind::Full, dir.path(), &|_| ()).await.unwrap();
    let requests = server.requests(FULL);
    assert!(requests[1].to_lowercase().contains("range: bytes="), "{requests:?}");
    assert_eq!(std::fs::read(dir.path().join(FULL)).unwrap(), content());
}

#[tokio::test]
async fn a_wrong_checksum_deletes_the_file() {
    let (server, release) = setup(&format!("{}  {FULL}\n", "0".repeat(64))).await;
    let dir = tempfile::tempdir().unwrap();
    let error = server.client().download(&release, Kind::Full, dir.path(), &|_| ()).await.unwrap_err();
    assert!(matches!(error, Error::Checksum { .. }), "{error}");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn missing_or_contradicting_checksums_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (server, release) = setup("nothing here").await;
    assert!(server.client().download(&release, Kind::Full, dir.path(), &|_| ()).await.is_err());
    let (server, mut release) = setup(&good_sums()).await;
    release.assets[0].digest = Some(format!("sha256:{}", "0".repeat(64)));
    assert!(server.client().download(&release, Kind::Full, dir.path(), &|_| ()).await.is_err());
    release.assets[0].digest = None;
    release.assets[0].browser_download_url = "http://127.0.0.1:1/elsewhere.zip".into();
    let error = server.client().download(&release, Kind::Full, dir.path(), &|_| ()).await.unwrap_err();
    assert!(error.to_string().contains("not from the official"));
    assert!(server.requests(FULL).is_empty());
}

#[tokio::test]
async fn release_list_is_cached() {
    let (server, release) = setup(&good_sums()).await;
    server.put("api", serde_json::to_vec(&[&release]).unwrap());
    let cache = tempfile::tempdir().unwrap();
    let cache = cache.path().join("releases.json");
    for _ in 0..2 {
        assert_eq!(server.client().releases(&cache, false).await.unwrap()[0].version(), "V.B1");
    }
    assert_eq!(server.requests("api").len(), 1);
    server.client().releases(&cache, true).await.unwrap();

    // An old list is used if the server does not answer properly, but not when a new one is asked for.
    let mut old: serde_json::Value = serde_json::from_str(&common::read(&cache)).unwrap();
    old["fetched"] = "2020-01-01T00:00:00Z".into();
    common::write(&cache, old.to_string());
    let broken = Server::start().await;
    assert_eq!(broken.client().releases(&cache, false).await.unwrap()[0].version(), "V.B1");
    assert!(broken.client().releases(&cache, true).await.is_err());
    assert_eq!(server.requests("api").len(), 2);
}
