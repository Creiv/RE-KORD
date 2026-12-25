//! "Delete from disk" through the API: the file that goes is the one that
//! plays, also when the path of the track is made up.

#[path = "http_support/mod.rs"]
mod support;

use axum::http::{Method, StatusCode};
use rekord_core::scan::ScanMode;
use serde_json::{json, Value};
use support::{req, Hub};

async fn delete(hub: &Hub, rels: &[&str]) -> Value {
    let res = hub
        .send(
            req(Method::POST, "/api/v1/fs/delete-audio-relpaths")
                .json(json!({ "relPaths": rels }))
                .build(),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK, "{:?}", res.json());
    res.json()["data"].clone()
}

fn rel_paths(hub: &Hub) -> Vec<String> {
    let mut v = hub.state.db.all_track_rel_paths().unwrap();
    v.sort();
    v
}

#[tokio::test]
async fn loose_tracks_are_deleted_from_disk() {
    let hub = Hub::new("delete-loose");
    let loose = hub.file("Artist/loose.mp3", b"x");
    let flat = hub.file("flat.mp3", b"x");
    let album = hub.file("Artist/Album/01.mp3", b"x");
    let stays = hub.file("Artist/Album/02.mp3", b"x");
    hub.state
        .run_scan_mode(ScanMode::Incremental)
        .await
        .unwrap();
    let asked = [
        "Artist/Tracks/loose.mp3",
        "Varie/Tracks/flat.mp3",
        "Artist/Album/01.mp3",
        "Artist/Tracks/never.mp3",
    ];
    let report = delete(&hub, &asked).await;
    assert_eq!(report["deleted"], json!(asked[..3]));
    assert_eq!(report["skipped"], json!([asked[3]]));
    assert!(!loose.exists() && !flat.exists() && !album.exists());
    assert!(stays.exists());
    assert_eq!(rel_paths(&hub), ["Artist/Album/02.mp3"]);
}

/// The catalog is not a way out of the music folder.
#[tokio::test]
async fn a_file_outside_the_library_is_never_deleted() {
    let hub = Hub::new("delete-outside");
    hub.file("Artist/loose.mp3", b"x");
    hub.state
        .run_scan_mode(ScanMode::Incremental)
        .await
        .unwrap();
    let outside = hub.base.join("outside.mp3");
    std::fs::write(&outside, b"x").unwrap();
    let path = outside.to_string_lossy().into_owned();
    hub.state
        .db
        .with_conn(|c| Ok(c.execute("UPDATE tracks SET file_path = ?1", [&path])?))
        .unwrap();
    let report = delete(&hub, &["Artist/Tracks/loose.mp3"]).await;
    assert_eq!(report["deleted"], json!([]));
    assert!(outside.exists());
}
