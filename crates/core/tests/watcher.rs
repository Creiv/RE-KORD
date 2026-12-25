//! The folder watcher on real folders: it lets go of a music folder that is
//! gone, comes back with it, and catches up with what it did not see.

#[path = "http_support/mod.rs"]
mod support;

use axum::http::{Method, StatusCode};
use rekord_core::scan::ScanMode;
use rekord_core::watcher::{self, Timing};
use serde_json::json;
use std::fs;
use std::time::{Duration, Instant};
use support::{req, Hub};

const MS: fn(u64) -> Duration = Duration::from_millis;

/// A hub with an indexed library, whose watcher does not wait for seconds.
async fn hub(tag: &str, files: &[&str]) -> Hub {
    let hub = Hub::new(tag);
    hub.state.watcher.set_timing_for_tests(Timing {
        quiet: MS(300),
        root_check: MS(100),
        first_look: MS(300),
        retry: (MS(1500), MS(6000)),
    });
    for rel in files {
        hub.file(rel, b"x");
    }
    hub.state
        .run_scan_mode(ScanMode::Incremental)
        .await
        .unwrap();
    hub
}

fn rel_paths(hub: &Hub) -> Vec<String> {
    let mut v = hub.state.db.all_track_rel_paths().unwrap();
    v.sort();
    v
}

fn scans(hub: &Hub) -> usize {
    let jobs = hub.state.jobs.list();
    jobs.iter().filter(|j| j.kind == "scan").count()
}

fn epoch(hub: &Hub) -> u64 {
    hub.state.db.stats(None).unwrap().index_epoch
}

async fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !ok() {
        assert!(Instant::now() < end, "timed out: {what}");
        tokio::time::sleep(MS(25)).await;
    }
}

async fn watching(hub: &Hub) {
    watcher::start(&hub.state);
    wait_for("the watch", || hub.state.watcher.status(true).running).await;
}

/// Past the first comparison with the disk: from here on only events count.
async fn settled(hub: &Hub) {
    watching(hub).await;
    tokio::time::sleep(MS(700)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn files_changed_while_the_hub_was_off_are_found_at_start_up() {
    let hub = hub("watch-off", &["A/One/01.mp3", "A/Gone/01.mp3"]).await;
    // Not the size of the one that goes: that would be the same file, moved.
    hub.file("B/New/01.mp3", b"new");
    fs::remove_dir_all(hub.root.join("A/Gone")).unwrap();
    assert!(!hub.state.needs_initial_scan());
    watcher::start(&hub.state);
    wait_for("the scan", || {
        rel_paths(&hub) == ["A/One/01.mp3", "B/New/01.mp3"]
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unchanged_library_is_not_scanned_at_start_up() {
    let hub = hub(
        "watch-same",
        &["A/One/01.mp3", "A/One/cover.jpg", "A/loose.mp3", "flat.mp3"],
    )
    .await;
    let before = (scans(&hub), epoch(&hub));
    settled(&hub).await;
    assert_eq!((scans(&hub), epoch(&hub)), before);
}

/// The disk is mounted after the hub started.
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_that_shows_up_late_is_watched_and_indexed() {
    let hub = hub("watch-late", &["A/One/01.mp3"]).await;
    let away = hub.base.join("away");
    fs::rename(&hub.root, &away).unwrap();
    watcher::start(&hub.state);
    wait_for("the missing folder", || {
        hub.state.watcher.status(true).root_missing
    })
    .await;
    assert!(!hub.state.watcher.status(true).running);

    fs::create_dir_all(away.join("A/Two")).unwrap();
    fs::write(away.join("A/Two/01.mp3"), b"two").unwrap();
    fs::rename(&away, &hub.root).unwrap();
    wait_for("the new album", || rel_paths(&hub).len() == 2).await;
    let status = hub.state.watcher.status(true);
    assert!(status.running && !status.root_missing, "{status:?}");
    // And it listens again.
    hub.file("A/Three/01.mp3", b"three");
    wait_for("the next album", || rel_paths(&hub).len() == 3).await;
}

/// Unplugged and plugged in again: another folder is at the same path, and no
/// event says so.
#[tokio::test(flavor = "multi_thread")]
async fn a_disk_that_comes_back_is_watched_again() {
    let hub = hub("watch-replug", &["A/One/01.mp3"]).await;
    settled(&hub).await;
    let disk = hub.base.join("disk");
    fs::rename(&hub.root, &disk).unwrap();
    // What is left of the mount point.
    fs::create_dir_all(&hub.root).unwrap();
    tokio::time::sleep(MS(1000)).await;
    assert_eq!(
        rel_paths(&hub),
        ["A/One/01.mp3"],
        "an empty folder keeps all"
    );

    fs::remove_dir(&hub.root).unwrap();
    fs::create_dir_all(disk.join("B/New")).unwrap();
    fs::write(disk.join("B/New/01.mp3"), b"new").unwrap();
    fs::rename(&disk, &hub.root).unwrap();
    wait_for("the new album", || rel_paths(&hub).len() == 2).await;
    hub.file("B/New/02.mp3", b"second");
    wait_for("the next track", || rel_paths(&hub).len() == 3).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_folder_is_not_scanned_over_and_over() {
    let hub = hub("watch-renamed", &["A/One/01.mp3"]).await;
    settled(&hub).await;
    let before = scans(&hub);
    hub.file("A/One/02.mp3", b"second");
    fs::rename(&hub.root, hub.base.join("renamed")).unwrap();
    tokio::time::sleep(MS(2500)).await;
    assert_eq!(scans(&hub), before);
    let status = hub.state.watcher.status(true);
    assert!(status.root_missing && !status.running, "{status:?}");
    assert!(!status.pending);
    assert_eq!(rel_paths(&hub), ["A/One/01.mp3"]);
}

/// A scan that keeps failing is tried again less and less often.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_failing_scan_is_retried_later() {
    use std::os::unix::fs::PermissionsExt;
    let hub = hub("watch-fails", &["A/One/01.mp3"]).await;
    settled(&hub).await;
    let before = scans(&hub);
    let mode = |m| fs::set_permissions(&hub.root, fs::Permissions::from_mode(m)).unwrap();
    hub.file("A/One/02.mp3", b"second");
    mode(0o311);
    if fs::read_dir(&hub.root).is_ok() {
        return; // root reads everything
    }
    tokio::time::sleep(MS(3000)).await;
    let failed = scans(&hub) - before;
    assert!((1..=2).contains(&failed), "{failed} scans");
    mode(0o755);
    wait_for("the retry", || rel_paths(&hub).len() == 2).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn switching_it_off_stops_it_and_on_catches_up() {
    let hub = hub("watch-switch", &["A/One/01.mp3"]).await;
    settled(&hub).await;
    let switch = |on: bool| {
        hub.send(
            req(Method::PUT, "/api/v1/library/watch")
                .json(json!({ "enabled": on }))
                .build(),
        )
    };
    let off = switch(false).await;
    assert_eq!(off.status, StatusCode::OK);
    assert_eq!(off.json()["data"]["running"], false);
    hub.file("B/New/01.mp3", b"new");
    tokio::time::sleep(MS(800)).await;
    assert_eq!(rel_paths(&hub).len(), 1);
    let on = switch(true).await.json();
    assert_eq!(on["data"]["running"], true, "{on}");
    assert_eq!(on["data"]["rootMissing"], false);
    wait_for("what changed meanwhile", || rel_paths(&hub).len() == 2).await;
}
