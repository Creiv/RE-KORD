//! FLAC copies of WMA / AIFF / ALAC with a stand-in for ffmpeg: a conversion
//! outlives the request that asked for it, and does not get in the way.
#![cfg(unix)]

#[path = "http_support/mod.rs"]
mod support;

use axum::http::{Method, StatusCode};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use support::{req, Hub};
use tokio::sync::{Mutex, MutexGuard};

/// Converts by copying, after as many seconds as the file says, and notes in
/// `<source>.log` when it starts and ends.
const FFMPEG: &str = r#"#!/bin/sh
if [ "$1" = "-version" ]; then echo "ffmpeg version 99.0"; exit 0; fi
while [ "$1" != "-i" ]; do shift; done
source="$2"
for out in "$@"; do :; done
echo start >> "$source.log"
cp "$source" "$out"
sleep "$(cat "$source")" || exit 1
echo end >> "$source.log"
"#;

/// The conversions are the process's: one test at a time.
async fn ffmpeg() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::const_new(());
    let one = ONE.lock().await;
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ffmpeg-stand-in");
    if std::env::var_os("REKORD_FFMPEG").as_deref() != Some(path.as_os_str()) {
        std::fs::write(&path, FFMPEG).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("REKORD_FFMPEG", &path);
    }
    one
}

/// Ask for the copy of `name`, and leave after `patience`.
async fn play(hub: &Hub, name: &str, patience: Duration) -> Option<StatusCode> {
    let uri = format!("/api/v1/transcode/A/B/{name}?format=flac");
    let answer = hub.send(req(Method::GET, &uri).build());
    let res = tokio::time::timeout(patience, answer).await.ok()?;
    Some(res.status)
}

fn log(source: &Path) -> String {
    std::fs::read_to_string(source.with_extension("wma.log")).unwrap_or_default()
}

fn cached(hub: &Hub) -> Vec<String> {
    let dir: PathBuf = hub.data.join("cache/transcode");
    let entries = std::fs::read_dir(dir).unwrap();
    entries
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_conversion_goes_on_while_the_player_connects_again() {
    let _one = ffmpeg().await;
    let hub = Hub::new("flac-again");
    let source = hub.file("A/B/long.wma", b"2");
    let gone = play(&hub, "long.wma", Duration::from_millis(700)).await;
    assert_eq!(gone, None, "the player gave up");
    let (a, b) = tokio::join!(
        play(&hub, "long.wma", Duration::from_secs(8)),
        play(&hub, "long.wma", Duration::from_secs(8)),
    );
    assert_eq!((a, b), (Some(StatusCode::OK), Some(StatusCode::OK)));
    assert_eq!(log(&source), "start\nend\n");
    let files = cached(&hub);
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(!files[0].contains(".part."));
}

#[tokio::test(flavor = "multi_thread")]
async fn skipped_tracks_do_not_delay_the_one_that_is_played() {
    let _one = ffmpeg().await;
    let hub = Hub::new("flac-skip");
    let skipped: Vec<_> = (0..5)
        .map(|n| hub.file(&format!("A/B/skip{n}.wma"), b"20"))
        .collect();
    hub.file("A/B/wanted.wma", b"1");
    for n in 0..5 {
        play(&hub, &format!("skip{n}.wma"), Duration::from_millis(300)).await;
    }
    let since = Instant::now();
    let wanted = play(&hub, "wanted.wma", Duration::from_secs(8)).await;
    assert_eq!(wanted, Some(StatusCode::OK));
    assert!(since.elapsed() < Duration::from_secs(5));
    assert!(skipped.iter().all(|s| log(s) == "start\n"));
    // The stopped ones left nothing; the last one skipped is still going on.
    let partial = cached(&hub).iter().filter(|f| f.contains(".part.")).count();
    assert!(partial <= 1, "{:?}", cached(&hub));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_conversion_says_so_and_can_be_tried_again() {
    let _one = ffmpeg().await;
    let hub = Hub::new("flac-fail");
    hub.file("A/B/bad.wma", b"broken");
    let failed = play(&hub, "bad.wma", Duration::from_secs(8)).await;
    assert_eq!(failed, Some(StatusCode::INTERNAL_SERVER_ERROR));
    assert_eq!(cached(&hub), [""; 0]);
    hub.file("A/B/bad.wma", b"0");
    let mended = play(&hub, "bad.wma", Duration::from_secs(8)).await;
    assert_eq!(mended, Some(StatusCode::OK));
}
