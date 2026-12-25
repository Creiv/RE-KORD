//! `lyrics=0`: lists say what lyrics a track has without carrying the words.
//! Without it (clients before 6.0) nothing changes.

#[path = "http_support/mod.rs"]
mod support;

use axum::http::{Method, StatusCode};
use rekord_core::db::LyricsKind;
use rekord_core::scan::ScanMode;
use serde_json::{json, Value};
use support::{req, Hub};

const LRC: &str = "[00:01.00]First line\n[00:05.20]Second line";

async fn get(hub: &Hub, uri: &str) -> Value {
    let res = hub.send(req(Method::GET, uri).build()).await;
    assert_eq!(res.status, StatusCode::OK, "{uri}");
    res.json()["data"].clone()
}

/// The tracks of an answer, wherever it keeps them.
fn tracks(answer: &Value) -> &Vec<Value> {
    ["items", "updated", "tracks"]
        .iter()
        .find_map(|k| answer[*k].as_array())
        .unwrap_or_else(|| answer.as_array().unwrap())
}

#[tokio::test]
async fn lists_can_leave_the_words_out() {
    let hub = Hub::new("lyrics-lists");
    for n in 1..=3 {
        hub.file(&format!("Artist/Album/0{n}.mp3"), b"x");
    }
    hub.file(
        "Artist/Album/kord-trackinfo.json",
        json!({
            "01.mp3": { "title": "Song one", "lyrics": LRC },
            "02.mp3": { "title": "Song two", "lyrics": "Just [some] words" },
            "03.mp3": { "title": "Song three" },
        })
        .to_string()
        .as_bytes(),
    );
    hub.state
        .run_scan_mode(ScanMode::Incremental)
        .await
        .unwrap();
    let db = &hub.state.db;
    let id = |n: i64| {
        let rel = format!("Artist/Album/0{n}.mp3");
        db.track_id_by_rel(&rel).unwrap().unwrap()
    };
    let album = db.list_albums().unwrap()[0].id;
    let mix = db.create_playlist("default", "Mix").unwrap().id;
    for n in 1..=3 {
        db.add_favorite("default", id(n)).unwrap();
        db.add_to_playlist("default", &mix, id(n)).unwrap();
    }
    for uri in [
        "/api/v1/library?limit=10".to_string(),
        "/api/v1/library/tracks-page?limit=10".into(),
        "/api/v1/library/changes?since=2000-01-01".into(),
        "/api/v1/library/search?q=song".into(),
        "/api/v1/library/search?q=song&scope=all".into(),
        format!("/api/v1/library/albums/{album}/tracks?x=1"),
        "/api/v1/favorites?x=1".into(),
        format!("/api/v1/playlists/{mix}?x=1"),
    ] {
        for (extra, words) in [("", true), ("&lyrics=0", false)] {
            let uri = format!("{uri}{extra}");
            let answer = get(&hub, &uri).await;
            let list = tracks(&answer);
            assert_eq!(list.len(), 3, "{uri}");
            for t in list {
                let (kind, text) = match t["title"].as_str().unwrap() {
                    "Song one" => ("lrc", json!(LRC)),
                    "Song two" => ("plain", json!("Just [some] words")),
                    _ => ("off", Value::Null),
                };
                assert_eq!(t["lyrics_kind"], kind, "{uri}");
                let expected = if words { text } else { Value::Null };
                assert_eq!(t["lyrics"], expected, "{uri}");
            }
        }
    }
    // The track itself always has them.
    let one = get(&hub, &format!("/api/v1/library/tracks/{}?lyrics=0", id(1))).await;
    assert_eq!(one["lyrics"], LRC);
}

#[test]
fn the_kind_follows_the_rule_of_the_client() {
    for (text, kind) in [
        ("", LyricsKind::Off),
        (" \n\t", LyricsKind::Off),
        ("words", LyricsKind::Plain),
        ("[Chorus]\nla la [x2]", LyricsKind::Plain),
        ("[123:45] no", LyricsKind::Plain),
        ("[1:2] no", LyricsKind::Plain),
        ("[1:23] yes", LyricsKind::Lrc),
        ("[ar:Someone]\n[00:12.34]yes", LyricsKind::Lrc),
        ("[è:00] [", LyricsKind::Plain),
    ] {
        assert_eq!(LyricsKind::of(text), kind, "{text:?}");
    }
}

/// A client that edits a track whose words it does not have leaves them out.
#[tokio::test]
async fn saving_a_track_without_its_words_keeps_them() {
    let hub = Hub::new("lyrics-save");
    hub.file("Artist/Album/01.mp3", b"x");
    let meta = json!({ "01.mp3": { "title": "Old", "lyrics": LRC } });
    hub.file(
        "Artist/Album/kord-trackinfo.json",
        meta.to_string().as_bytes(),
    );
    hub.state
        .run_scan_mode(ScanMode::Incremental)
        .await
        .unwrap();
    let rel = "Artist/Album/01.mp3";
    let id = hub.state.db.track_id_by_rel(rel).unwrap().unwrap();
    let body = json!({ "relPath": rel, "patch": { "title": "New", "genre": "Rock" } });
    let save = req(Method::POST, "/api/v1/track-info/save")
        .json(body)
        .build();
    assert_eq!(hub.send(save).await.status, StatusCode::OK);
    let t = get(&hub, &format!("/api/v1/library/tracks/{id}")).await;
    assert_eq!((&t["title"], &t["lyrics"]), (&json!("New"), &json!(LRC)));
}
