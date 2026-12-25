//! Queries use pooled read-only connections: they see every committed write
//! and keep working while other threads write.

#[path = "http_support/mod.rs"]
mod support;

use axum::http::{Method, StatusCode};
use rekord_core::db::Db;
use std::sync::Arc;
use std::time::{Duration, Instant};
use support::{req, Hub};

fn temp_db(tag: &str) -> (std::path::PathBuf, Db) {
    let dir = std::env::temp_dir().join(format!("rekord-readpool-{tag}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("rekord.db");
    let db = Db::open(&path).unwrap();
    (dir, db)
}

#[test]
fn reads_see_committed_writes_at_once() {
    let (dir, db) = temp_db("visible");
    assert_eq!(db.get_meta("k").unwrap(), None);
    db.set_meta("k", "one").unwrap();
    assert_eq!(db.get_meta("k").unwrap().as_deref(), Some("one"));
    db.set_meta("k", "two").unwrap();
    assert_eq!(db.get_meta("k").unwrap().as_deref(), Some("two"));
    // More readers than the pool holds, all at once.
    let db = Arc::new(db);
    let readers: Vec<_> = (0..8)
        .map(|_| {
            let db = Arc::clone(&db);
            std::thread::spawn(move || {
                for _ in 0..50 {
                    let v = db.get_meta("k").unwrap();
                    assert!(matches!(v.as_deref(), Some("two") | Some("three")), "{v:?}");
                }
            })
        })
        .collect();
    db.set_meta("k", "three").unwrap();
    for r in readers {
        r.join().unwrap();
    }
    assert_eq!(db.get_meta("k").unwrap().as_deref(), Some("three"));
    assert_eq!(db.count_tracks().unwrap(), 0);
    drop(db);
    let _ = std::fs::remove_dir_all(dir);
}

/// A scan writing its batches does not keep a song (MP3 needs one more look
/// into the catalog than the others) or a playlist waiting.
#[tokio::test(flavor = "multi_thread")]
async fn playing_does_not_wait_for_the_writer() {
    let hub = Hub::new("read-pool");
    hub.file("A/B/01.mp3", b"mp3 bytes");
    hub.file("A/B/02.flac", b"flac bytes");
    let state = &hub.state;
    state.run_scan_blocking().await.unwrap();
    let id = state.db.track_id_by_rel("A/B/01.mp3").unwrap().unwrap();
    let list = state.db.create_playlist("default", "Mix").unwrap().id;
    state.db.add_to_playlist("default", &list, id).unwrap();

    let (started, writing) = std::sync::mpsc::channel();
    let db = state.db.clone();
    let writer = std::thread::spawn(move || {
        db.write_batch(|_| {
            started.send(()).unwrap();
            std::thread::sleep(Duration::from_secs(3));
            Ok(())
        })
        .unwrap();
    });
    writing.recv().unwrap();
    let since = Instant::now();
    for uri in [
        "/media/A/B/02.flac".to_string(),
        "/media/A/B/01.mp3".to_string(),
        format!("/api/v1/playlists/{list}"),
    ] {
        let res = hub.send(req(Method::GET, &uri).build()).await;
        assert_eq!(res.status, StatusCode::OK, "{uri}");
        assert!(since.elapsed() < Duration::from_secs(2), "{uri} waited");
    }
    writer.join().unwrap();
}
