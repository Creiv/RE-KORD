//! Changing the music folder: the new one is indexed on its own, the same
//! library in another place keeps playing, a different one replaces the old.

#[path = "http_support/mod.rs"]
mod support;

use axum::http::{Method, StatusCode};
use rekord_core::scan::ScanMode;
use serde_json::json;
use std::path::Path;
use std::time::{Duration, Instant};
use support::{req, Hub};

async fn save_path(hub: &Hub, path: &Path) {
    let res = hub
        .send(
            req(Method::PUT, "/api/v1/library/path")
                .json(json!({ "music_root": path }))
                .build(),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{:?}", res.json());
}

fn rel_paths(hub: &Hub) -> Vec<String> {
    let mut v = hub.state.db.all_track_rel_paths().unwrap();
    v.sort();
    v
}

async fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !ok() {
        assert!(Instant::now() < end, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn indexed_root(hub: &Hub) -> String {
    hub.state
        .db
        .get_meta("music_root")
        .unwrap()
        .unwrap_or_default()
}

async fn media_status(hub: &Hub, rel: &str) -> StatusCode {
    hub.send(req(Method::GET, &format!("/media/{rel}")).build())
        .await
        .status
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dest = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_tree(&e.path(), &dest);
        } else {
            std::fs::copy(e.path(), &dest).unwrap();
            let mtime = e.metadata().unwrap().modified().unwrap();
            std::fs::File::options()
                .write(true)
                .open(&dest)
                .unwrap()
                .set_modified(mtime)
                .unwrap();
        }
    }
}

/// Files directly in an artist folder or in the root have an invented path in
/// the catalog: only the stored real path finds them.
#[tokio::test]
async fn the_same_library_in_another_place_is_followed_and_plays() {
    let hub = Hub::new("root-moved");
    hub.file("ArtA/Album/01.mp3", b"album-bytes");
    hub.file("ArtA/loose.mp3", b"loose-bytes");
    hub.file("flat.mp3", b"flat-bytes");
    hub.state
        .run_scan_mode(ScanMode::Incremental)
        .await
        .unwrap();
    let before = rel_paths(&hub);
    assert_eq!(before.len(), 3);

    let moved = hub.base.join("moved");
    copy_tree(&hub.root, &moved);
    std::fs::remove_dir_all(&hub.root).unwrap();
    save_path(&hub, &moved).await;
    let want = moved.canonicalize().unwrap().to_string_lossy().into_owned();
    wait_for("scan of the new folder", || {
        indexed_root(&hub) == want && !hub.state.is_scanning()
    })
    .await;
    assert_eq!(rel_paths(&hub), before);
    for rel in &before {
        assert_eq!(media_status(&hub, rel).await, StatusCode::OK, "{rel}");
    }
}

/// A smaller library than the old one: the mass-deletion guard must not leave
/// the old tracks in, nobody unmounted anything.
#[tokio::test]
async fn a_different_library_replaces_the_old_one() {
    let hub = Hub::new("root-other");
    for i in 0..30 {
        hub.file(&format!("Old/Album/{i:02}.mp3"), b"x");
    }
    hub.state
        .run_scan_mode(ScanMode::Incremental)
        .await
        .unwrap();
    let id = hub.state.db.track_id_by_rel("Old/Album/00.mp3").unwrap();
    hub.state.db.add_favorite("default", id.unwrap()).unwrap();

    let other = hub.base.join("other");
    std::fs::create_dir_all(other.join("New/Album")).unwrap();
    std::fs::write(other.join("New/Album/01.mp3"), b"x").unwrap();
    save_path(&hub, &other).await;
    wait_for("the new library alone", || {
        rel_paths(&hub) == ["New/Album/01.mp3"]
    })
    .await;

    // Back to the first folder: tracks and favorites are there again.
    save_path(&hub, &hub.root.clone()).await;
    wait_for("the old library back", || rel_paths(&hub).len() == 30).await;
    assert_eq!(hub.state.db.list_favorites("default").unwrap().len(), 1);
}

/// An empty new folder (disk not mounted yet) keeps the old library, and the
/// guard still knows the folder is new when files show up.
#[tokio::test]
async fn an_empty_new_folder_keeps_the_library_until_music_shows_up() {
    let hub = Hub::new("root-empty");
    for i in 0..30 {
        hub.file(&format!("Old/Album/{i:02}.mp3"), b"x");
    }
    hub.state
        .run_scan_mode(ScanMode::Incremental)
        .await
        .unwrap();
    let empty = hub.base.join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    save_path(&hub, &empty).await;
    wait_for("the scan of the empty folder", || {
        !hub.state
            .db
            .get_meta("last_prune_skipped")
            .unwrap()
            .unwrap_or_default()
            .is_empty()
    })
    .await;
    assert_eq!(rel_paths(&hub).len(), 30);

    std::fs::create_dir_all(empty.join("New/Album")).unwrap();
    std::fs::write(empty.join("New/Album/01.mp3"), b"x").unwrap();
    wait_for("idle", || !hub.state.is_scanning()).await;
    hub.state.run_scan_blocking().await.unwrap();
    assert_eq!(rel_paths(&hub), ["New/Album/01.mp3"]);
}

/// Disk unplugged, card taken out: a scan asked meanwhile says so by code.
#[tokio::test]
async fn a_scan_of_a_folder_that_is_not_there_says_which_error_it_is() {
    let hub = Hub::new("root-gone");
    hub.file("Art/Album/01.mp3", b"x");
    hub.state
        .run_scan_mode(ScanMode::Incremental)
        .await
        .unwrap();
    std::fs::remove_dir_all(&hub.root).unwrap();
    let res = hub
        .send(req(Method::POST, "/api/v1/library/scan").build())
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.json()["error"], "music_root_not_directory");
    assert_eq!(rel_paths(&hub).len(), 1);
}

/// The folder can also change while the hub is off (`REKORD_MUSIC_ROOT`,
/// settings file): the start-up check sees it is not the one indexed.
#[tokio::test]
async fn a_folder_changed_while_the_hub_was_off_is_scanned_at_start_up() {
    let hub = Hub::new("root-startup");
    hub.file("Old/Album/01.mp3", b"x");
    hub.state
        .run_scan_mode(ScanMode::Incremental)
        .await
        .unwrap();
    assert!(!hub.state.needs_initial_scan());
    let other = hub.base.join("other");
    std::fs::create_dir_all(other.join("New/Album")).unwrap();
    std::fs::write(other.join("New/Album/01.mp3"), b"x").unwrap();
    hub.state.config.lock().unwrap().music_root = Some(other);
    assert!(hub.state.needs_initial_scan());
}
