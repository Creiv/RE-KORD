//! A value a person empties in Studio stays empty: over the file's own tags, a
//! rescan, a fetch, a rename, a new database or a backup, until a person (or a
//! fetch they ask for) fills it again. A title goes back to the file's own.

#[path = "http_support/mod.rs"]
mod support;

use axum::http::{Method, StatusCode};
use rekord_core::backup::{build_backup_zip, restore_backup_zip};
use rekord_core::scan::ScanMode;
use serde_json::{json, Value};
use std::fs;
use support::{req, Hub};

const SONG: &str = "Art/Alb/01 - one.mp3";

/// ID3v2.3 MP3 (silent frames) with the given text frames and lyrics.
fn mp3(frames: &[(&str, &str)], lyrics: Option<&str>, audio_frames: usize) -> Vec<u8> {
    let mut body = Vec::new();
    let mut frame = |id: &str, payload: &[u8]| {
        body.extend_from_slice(id.as_bytes());
        body.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        body.extend_from_slice(&[0, 0]);
        body.extend_from_slice(payload);
    };
    for (id, text) in frames {
        frame(id, &[&[0u8], text.as_bytes()].concat());
    }
    if let Some(text) = lyrics {
        frame("USLT", &[b"\0eng\0", text.as_bytes()].concat());
    }
    let size = body.len() as u32;
    let mut out = b"ID3\x03\x00\x00".to_vec();
    out.extend([21, 14, 7, 0].map(|s| ((size >> s) & 0x7f) as u8));
    out.extend_from_slice(&body);
    for _ in 0..audio_frames {
        out.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        out.extend_from_slice(&[0u8; 417 - 4]);
    }
    out
}

/// Title, genre, date, numbers and words in the tags.
fn tagged(audio_frames: usize) -> Vec<u8> {
    let frames = [
        ("TIT2", "Tagged One"),
        ("TCON", "Zydeco"),
        ("TYER", "1994"),
        ("TRCK", "7"),
        ("TPOS", "2"),
        ("TALB", "Tagged Album"),
    ];
    mp3(&frames, Some("words in the file"), audio_frames)
}

async fn hub(tag: &str) -> Hub {
    let hub = Hub::new(tag);
    hub.file(SONG, &tagged(8));
    hub.file(
        "Art/Alb/02 - two.mp3",
        &mp3(&[("TIT2", "Two"), ("TALB", "Tagged Album")], None, 9),
    );
    scan(&hub).await;
    hub
}

async fn scan(hub: &Hub) {
    hub.state
        .run_scan_mode(ScanMode::Incremental)
        .await
        .unwrap();
}

async fn post(hub: &Hub, uri: &str, body: Value) -> Value {
    let r = hub.send(req(Method::POST, uri).json(body).build()).await;
    assert_eq!(r.status, StatusCode::OK, "{uri}: {}", r.json());
    r.json()
}

async fn get(hub: &Hub, uri: &str) -> Value {
    let r = hub.send(req(Method::GET, uri).build()).await;
    assert_eq!(r.status, StatusCode::OK, "{uri}");
    r.json()["data"].clone()
}

async fn save(hub: &Hub, rel: &str, patch: Value) -> Value {
    let body = json!({ "relPath": rel, "patch": patch });
    post(hub, "/api/v1/track-info/save", body).await["data"].clone()
}

async fn save_album(hub: &Hub, patch: Value) -> Value {
    let body = json!({ "albumPath": "Art/Alb", "patch": patch });
    post(hub, "/api/v1/album-info/save", body).await["data"].clone()
}

async fn track(hub: &Hub, rel: &str) -> Value {
    let list = get(hub, "/api/v1/library?limit=50").await;
    let found = list
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["rel_path"] == rel);
    found
        .unwrap_or_else(|| panic!("{rel} not in {list}"))
        .clone()
}

async fn album(hub: &Hub) -> Value {
    let list = get(hub, "/api/v1/library/albums").await;
    let found = list
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["folder_key"] == "Art/Alb");
    found
        .unwrap_or_else(|| panic!("no album in {list}"))
        .clone()
}

async fn hits(hub: &Hub, q: &str) -> usize {
    let found = get(hub, &format!("/api/v1/library/search?q={q}")).await;
    let tracks = found.get("tracks").unwrap_or(&found);
    tracks.as_array().unwrap_or_else(|| panic!("{found}")).len()
}

/// Another hub on the same music, knowing only what is in the folders.
async fn newcomer(hub: &Hub, tag: &str) -> Hub {
    let other = Hub::new(tag);
    copy_dir(&hub.root, &other.root);
    scan(&other).await;
    other
}

fn copy_dir(from: &std::path::Path, to: &std::path::Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap().flatten() {
        let dest = to.join(e.file_name());
        if e.path().is_dir() {
            copy_dir(&e.path(), &dest);
        } else {
            fs::copy(e.path(), dest).unwrap();
        }
    }
}

fn sidecar(hub: &Hub, name: &str) -> Value {
    let raw = fs::read_to_string(hub.root.join("Art/Alb").join(name)).unwrap();
    serde_json::from_str(&raw).unwrap()
}

/// Every field emptied in [`emptied`] is really gone.
async fn assert_emptied(hub: &Hub, rel: &str, when: &str) {
    let t = track(hub, rel).await;
    for field in [
        "lyrics",
        "genre",
        "release_date",
        "track_number",
        "disc_number",
    ] {
        assert!(t[field].is_null(), "{when}: {field} is back: {t}");
    }
    assert_eq!(t["genres"], json!([]), "{when}");
    let light = get(hub, "/api/v1/library?limit=50&lyrics=0").await;
    let light = light.as_array().unwrap();
    let light = light.iter().find(|t| t["rel_path"] == rel).unwrap();
    assert_eq!(light["lyrics_kind"], "off", "{when}");
    assert_eq!(hits(hub, "Zydeco").await, 0, "{when}: found by genre");
}

async fn emptied(tag: &str) -> Hub {
    let hub = hub(tag).await;
    let t = track(&hub, SONG).await;
    assert_eq!(t["lyrics"], "words in the file");
    assert_eq!(t["genre"], "Zydeco");
    assert_eq!(
        (&t["track_number"], &t["disc_number"]),
        (&json!(7), &json!(2))
    );
    assert_eq!(hits(&hub, "Zydeco").await, 1);
    let nothing = json!({
        "lyrics": "", "genre": "", "releaseDate": "", "trackNumber": 0, "discNumber": 0,
    });
    save(&hub, SONG, nothing).await;
    hub
}

#[tokio::test]
async fn an_emptied_field_is_not_filled_from_the_file_again() {
    let hub = emptied("emptied").await;
    assert_emptied(&hub, SONG, "saved").await;
    assert_eq!(track(&hub, SONG).await["title"], "Tagged One", "untouched");

    scan(&hub).await;
    assert_emptied(&hub, SONG, "scan").await;
    // The file changes on disk: its tags are read again.
    hub.file(SONG, &tagged(11));
    scan(&hub).await;
    assert_emptied(&hub, SONG, "file changed").await;
    hub.state.run_scan_mode(ScanMode::Full).await.unwrap();
    assert_emptied(&hub, SONG, "full scan").await;
}

#[tokio::test]
async fn an_emptied_field_reaches_the_clients() {
    let hub = hub("emptied-delta").await;
    let since = get(&hub, "/api/v1/library/changes").await["revision"].clone();
    let since = since
        .as_str()
        .unwrap()
        .replace(':', "%3A")
        .replace('+', "%2B");
    let saved = save(&hub, SONG, json!({ "lyrics": "", "genre": "" })).await;
    assert_eq!(saved["track"]["rel_path"], SONG, "{saved}");
    assert!(saved["track"]["genre"].is_null());

    let delta = get(&hub, &format!("/api/v1/library/changes?since={since}")).await;
    let row = &delta["updated"][0];
    assert_eq!(row["rel_path"], SONG, "{delta}");
    assert_eq!(row["lyrics_kind"], "off");
    // Clients lay the row over the one they have: what went is spelled out.
    for field in ["lyrics", "genre", "release_date"] {
        let gone = row.as_object().unwrap().get(field);
        if field == "release_date" {
            assert_eq!(gone, Some(&json!("1994")));
        } else {
            assert_eq!(gone, Some(&Value::Null), "{field}: {row}");
        }
    }
    let uri = format!("/api/v1/library/changes?since={since}&lyrics=0");
    let light = get(&hub, &uri).await;
    let light = light["updated"][0].as_object().unwrap();
    assert!(!light.contains_key("lyrics"), "left out, not removed");
}

#[tokio::test]
async fn an_emptied_field_is_in_the_folder_and_in_a_backup() {
    let hub = emptied("emptied-folder").await;
    let row = sidecar(&hub, "kord-trackinfo.json")["01 - one.mp3"].clone();
    assert_eq!(row.get("lyrics"), Some(&Value::Null), "{row}");
    assert!(row["userEdited"]
        .as_array()
        .unwrap()
        .contains(&json!("lyrics")));

    let other = newcomer(&hub, "emptied-new-db").await;
    assert_emptied(&other, SONG, "new database").await;
    scan(&other).await;
    assert_emptied(&other, SONG, "new database, scanned again").await;

    // Restored after the folder lost what the hub wrote in it.
    let (zip, _) = build_backup_zip(&hub.state).unwrap();
    fs::remove_file(hub.root.join("Art/Alb/kord-trackinfo.json")).unwrap();
    let back = Hub::new("emptied-restore");
    restore_backup_zip(&back.state, zip).await.unwrap();
    assert_emptied(&back, SONG, "restored").await;
}

#[tokio::test]
async fn an_emptied_field_follows_a_renamed_file() {
    let hub = emptied("emptied-rename").await;
    save(
        &hub,
        "Art/Alb/02 - two.mp3",
        json!({ "title": "Typed two" }),
    )
    .await;
    let new = "Art/Alb/01 - uno.mp3";
    fs::rename(hub.root.join(SONG), hub.root.join(new)).unwrap();
    scan(&hub).await;
    assert_emptied(&hub, new, "renamed").await;
    let row = sidecar(&hub, "kord-trackinfo.json");
    assert!(row.get("01 - one.mp3").is_none(), "{row}");
    assert_eq!(row["02 - two.mp3"]["title"], "Typed two");
    let other = newcomer(&hub, "emptied-rename-new").await;
    assert_emptied(&other, new, "renamed, new database").await;

    // Into another folder, together with its row.
    let far = "Art/Other/01 - uno.mp3";
    fs::create_dir_all(hub.root.join("Art/Other")).unwrap();
    fs::rename(hub.root.join(new), hub.root.join(far)).unwrap();
    scan(&hub).await;
    assert_emptied(&hub, far, "moved").await;
    assert_eq!(
        sidecar(&hub, "kord-trackinfo.json")
            .as_object()
            .unwrap()
            .len(),
        1
    );
    let other = newcomer(&hub, "emptied-moved-new").await;
    assert_emptied(&other, far, "moved, new database").await;

    // The folder, and the file in it.
    fs::rename(hub.root.join("Art/Other"), hub.root.join("Art/Else")).unwrap();
    let last = "Art/Else/09 - last.mp3";
    fs::rename(hub.root.join("Art/Else/01 - uno.mp3"), hub.root.join(last)).unwrap();
    scan(&hub).await;
    assert_emptied(&hub, last, "folder renamed").await;
    let other = newcomer(&hub, "emptied-folder-new").await;
    assert_emptied(&other, last, "folder renamed, new database").await;
}

#[tokio::test]
async fn a_person_fills_it_again() {
    let hub = emptied("emptied-refill").await;
    save(
        &hub,
        SONG,
        json!({ "lyrics": "new words", "genre": "Cumbia", "trackNumber": 3 }),
    )
    .await;
    for when in ["saved", "scanned"] {
        let t = track(&hub, SONG).await;
        assert_eq!(t["lyrics"], "new words", "{when}");
        assert_eq!(t["genre"], "Cumbia", "{when}");
        assert_eq!(t["track_number"], 3, "{when}");
        assert!(t["release_date"].is_null(), "{when}");
        assert_eq!(hits(&hub, "Cumbia").await, 1);
        scan(&hub).await;
    }
    let other = newcomer(&hub, "emptied-refill-new").await;
    let t = track(&other, SONG).await;
    assert_eq!(t["lyrics"], "new words", "typed words win over the file's");
    assert!(t["release_date"].is_null());
}

/// The release date of the album's track list stands in for a provider: no
/// network is touched.
#[tokio::test]
async fn a_fetch_fills_it_only_when_asked_to() {
    let hub = emptied("emptied-fetch").await;
    let list = json!({
        "releaseDate": "1999-05-04", "source": "discogs",
        "expectedTracks": [{ "disc": 1, "position": 1, "title": "Tagged One" }],
    });
    hub.file("Art/Alb/kord-albuminfo.json", list.to_string().as_bytes());
    let uri = "/api/v1/track-info/fetch";
    let r = post(&hub, uri, json!({ "relPath": SONG })).await;
    assert_eq!(r["applied"], json!([]), "{r}");
    assert_emptied(&hub, SONG, "fetched").await;

    let r = post(&hub, uri, json!({ "relPath": SONG, "fillRemoved": true })).await;
    let filled = json!(["trackNumber", "discNumber", "releaseDate"]);
    assert_eq!(r["applied"], filled, "{r}");
    let t = track(&hub, SONG).await;
    assert_eq!(t["release_date"], "1999-05-04");
    assert_eq!(t["track_number"], 1);
    assert!(t["lyrics"].is_null() && t["genre"].is_null(), "not found");
    let other = newcomer(&hub, "emptied-fetch-new").await;
    let t = track(&other, SONG).await;
    assert_eq!(t["release_date"], "1999-05-04");
    assert!(t["lyrics"].is_null() && t["genre"].is_null());
}

/// Only what a person typed is theirs: the rest of the row is still a fetch's
/// to correct, also after a scan has read the sidecar again.
#[tokio::test]
async fn a_typed_title_does_not_lock_the_fetched_date() {
    let hub = hub("emptied-title-only").await;
    let two = "Art/Alb/02 - two.mp3";
    let row = json!({ "02 - two.mp3": { "releaseDate": "1998", "source": "discogs" }});
    hub.file("Art/Alb/kord-trackinfo.json", row.to_string().as_bytes());
    scan(&hub).await;
    save(&hub, two, json!({ "title": "Typed" })).await;
    scan(&hub).await;
    let list = json!({
        "releaseDate": "1998-05-04", "source": "discogs",
        "expectedTracks": [{ "disc": 1, "position": 2, "title": "Two" }],
    });
    hub.file("Art/Alb/kord-albuminfo.json", list.to_string().as_bytes());
    post(&hub, "/api/v1/track-info/fetch", json!({ "relPath": two })).await;
    let t = track(&hub, two).await;
    assert_eq!(t["title"], "Typed");
    assert_eq!(t["release_date"], "1998-05-04");
}

#[tokio::test]
async fn an_emptied_title_is_the_files_own() {
    let hub = hub("emptied-title").await;
    save(&hub, SONG, json!({ "title": "Typed" })).await;
    save(
        &hub,
        "Art/Alb/02 - two.mp3",
        json!({ "title": "Typed two" }),
    )
    .await;
    assert_eq!(hits(&hub, "Typed").await, 2);
    let saved = save(&hub, SONG, json!({ "title": " " })).await;
    assert_eq!(saved["track"]["title"], "Tagged One", "{saved}");
    for when in ["saved", "scanned"] {
        let t = track(&hub, SONG).await;
        assert_eq!(t["title"], "Tagged One", "{when}");
        assert_eq!(hits(&hub, "Typed").await, 1, "{when}");
        assert_eq!(hits(&hub, "Tagged%20One").await, 1, "{when}");
        scan(&hub).await;
    }
    // From now on it follows the file.
    let retitled = mp3(&[("TIT2", "Retagged")], None, 12);
    hub.file(SONG, &retitled);
    scan(&hub).await;
    assert_eq!(track(&hub, SONG).await["title"], "Retagged");
    let other = newcomer(&hub, "emptied-title-new").await;
    assert_eq!(track(&other, SONG).await["title"], "Retagged");
}

#[tokio::test]
async fn an_emptied_album_field_stays_empty() {
    let hub = hub("emptied-album").await;
    let typed = json!({
        "title": "Typed Album", "releaseDate": "2001", "label": "Lab", "country": "IT",
    });
    save_album(&hub, typed).await;
    let a = album(&hub).await;
    assert_eq!(
        (&a["name"], &a["label"]),
        (&json!("Typed Album"), &json!("Lab"))
    );
    assert_eq!(hits(&hub, "Typed%20Album").await, 2, "tracks found by it");

    let nothing = json!({
        "title": "", "releaseDate": "", "label": "", "country": "", "genre": "",
        "musicbrainzReleaseId": "",
    });
    let saved = save_album(&hub, nothing).await;
    assert_eq!(saved["libraryAlbum"]["name"], "Tagged Album", "{saved}");
    async fn check(hub: &Hub, when: &str) {
        let a = album(hub).await;
        assert_eq!(a["name"], "Tagged Album", "{when}");
        for field in ["release_date", "label", "country", "genre"] {
            assert!(a[field].is_null(), "{when}: {field} is back: {a}");
        }
        assert_eq!(hits(hub, "Typed%20Album").await, 0, "{when}");
        assert_eq!(hits(hub, "Tagged%20Album").await, 2, "{when}");
        assert!(track(hub, SONG).await["genre"].is_null(), "{when}");
        assert_eq!(track(hub, SONG).await["release_date"], "1994", "{when}");
    }
    check(&hub, "saved").await;
    hub.file(SONG, &tagged(11));
    scan(&hub).await;
    check(&hub, "scanned").await;
    check(&newcomer(&hub, "emptied-album-new").await, "new database").await;

    // What a fetch finds for the album does not come in by itself.
    let found = rekord_core::metadata::providers::FetchedAlbumMeta {
        ok: true,
        label: Some("Fetched".into()),
        country: Some("DE".into()),
        release_date: Some("1995".into()),
        source: Some("deezer".into()),
        ..Default::default()
    };
    hub.state.db.apply_album_meta("Art/Alb", &found).unwrap();
    check(&hub, "fetched").await;
    save_album(&hub, json!({ "label": "Again" })).await;
    assert_eq!(album(&hub).await["label"], "Again");
}

/// Old and new editors send every field with each save.
#[tokio::test]
async fn an_empty_field_that_was_empty_is_left_alone() {
    let hub = hub("emptied-nothing").await;
    let two = "Art/Alb/02 - two.mp3";
    save(
        &hub,
        two,
        json!({ "title": "Typed", "lyrics": "", "genre": "" }),
    )
    .await;
    let row = sidecar(&hub, "kord-trackinfo.json")["02 - two.mp3"].clone();
    assert!(row.get("lyrics").is_none(), "{row}");
    assert_eq!(row["userEdited"], json!(["title"]));
    // Tagged later on: the genre comes in.
    hub.file(
        two,
        &mp3(&[("TIT2", "Two"), ("TCON", "Zydeco")], Some("la"), 13),
    );
    scan(&hub).await;
    let t = track(&hub, two).await;
    assert_eq!(
        (&t["genre"], &t["lyrics"]),
        (&json!("Zydeco"), &json!("la"))
    );
    assert_eq!(t["title"], "Typed");
}

/// What 5.x wrote for an empty box says nothing about the field.
#[tokio::test]
async fn an_empty_text_in_an_old_sidecar_removes_nothing() {
    let hub = hub("emptied-old").await;
    let old = json!({ "01 - one.mp3": {
        "title": "Typed", "genre": "", "lyrics": "", "source": "manual",
        "userEdited": ["title", "genre", "lyrics"],
    }});
    hub.file("Art/Alb/kord-trackinfo.json", old.to_string().as_bytes());
    scan(&hub).await;
    let t = track(&hub, SONG).await;
    assert_eq!(t["title"], "Typed");
    assert_eq!(t["genre"], "Zydeco");
    assert_eq!(t["lyrics"], "words in the file");
}

/// The form of the clients up to 5.4 sends every box with each save, and its
/// tracks may come from the queue of the last session, kept without the words.
#[tokio::test]
async fn blank_words_in_the_whole_form_of_an_old_client_remove_nothing() {
    let hub = hub("emptied-old-form").await;
    let form = json!({
        "title": "Typed", "genre": "Zydeco", "releaseDate": "1994", "lyrics": "",
    });
    save(&hub, SONG, form).await;
    let t = track(&hub, SONG).await;
    assert_eq!(t["title"], "Typed");
    assert_eq!(t["lyrics"], "words in the file");
    // Their words are emptied in a dialog of their own.
    save(&hub, SONG, json!({ "lyrics": "" })).await;
    assert!(track(&hub, SONG).await["lyrics"].is_null());
}

/// 5.x listed the words as typed whenever another field was: the copy it left
/// does not come back over the ones the file has got since.
#[tokio::test]
async fn an_old_copy_of_the_words_does_not_replace_the_files() {
    let hub = hub("emptied-old-copy").await;
    save(&hub, SONG, json!({ "title": "Typed", "genre": "Polka" })).await;
    let old = json!({ "01 - one.mp3": {
        "title": "Typed", "genre": "Polka", "lyrics": "older words", "source": "manual",
        "userEdited": ["title", "genre", "lyrics"],
    }});
    hub.file("Art/Alb/kord-trackinfo.json", old.to_string().as_bytes());
    scan(&hub).await;
    let t = track(&hub, SONG).await;
    assert_eq!(t["title"], "Typed");
    assert_eq!(t["lyrics"], "words in the file");
    // A new catalog has only the folder to go by.
    let other = newcomer(&hub, "emptied-old-copy-new").await;
    assert_eq!(track(&other, SONG).await["lyrics"], "older words");
}

/// Legacy sidecars and the legacy database still have the old values.
#[tokio::test]
async fn a_legacy_library_does_not_bring_it_back() {
    let hub = hub("emptied-legacy").await;
    let old = json!({ "01 - one.mp3": {
        "title": "Legacy title", "genre": "Polka", "lyrics": "legacy words", "date": "1950",
    }});
    hub.file("Art/Alb/wpp-trackinfo.json", old.to_string().as_bytes());
    fs::create_dir_all(hub.root.join(".kord")).unwrap();
    let legacy = rusqlite::Connection::open(hub.root.join(".kord/rekord.db")).unwrap();
    legacy
        .execute_batch(
            r#"
            CREATE TABLE albums(folder_rel_path TEXT, name TEXT, release_date TEXT, genre TEXT,
              label TEXT, country TEXT, musicbrainz_release_id TEXT, user_edited INTEGER);
            CREATE TABLE tracks(rel_path TEXT, title TEXT, genre TEXT, release_date TEXT,
              lyrics TEXT, source TEXT, url TEXT, track_number INTEGER, disc_number INTEGER,
              user_edited INTEGER);
            INSERT INTO albums VALUES ('Art/Alb', 'Legacy album', '1950', 'Polka', 'Old Lab',
              'FR', NULL, 1);
            INSERT INTO tracks VALUES ('Art/Alb/01 - one.mp3', 'Legacy title', 'Polka', '1950',
              'legacy words', NULL, NULL, 44, 4, 1);
            "#,
        )
        .unwrap();
    drop(legacy);
    let sync = |hub: &Hub| {
        rekord_core::backup::sync_restored_library_metadata(&hub.state.db, &hub.root).unwrap()
    };
    sync(&hub);
    let t = track(&hub, SONG).await;
    assert_eq!(t["title"], "Legacy title");
    assert_eq!(t["lyrics"], "words in the file");
    assert_eq!(album(&hub).await["label"], "Old Lab");

    let nothing = json!({
        "title": "", "lyrics": "", "genre": "", "releaseDate": "", "trackNumber": 0,
        "discNumber": 0,
    });
    save(&hub, SONG, nothing).await;
    save_album(
        &hub,
        json!({ "title": "", "label": "", "country": "", "genre": "" }),
    )
    .await;
    let other = newcomer(&hub, "emptied-legacy-new").await;
    for (hub, when) in [(&hub, "same hub"), (&other, "new database")] {
        sync(hub);
        scan(hub).await;
        assert_emptied(hub, SONG, when).await;
        assert_eq!(track(hub, SONG).await["title"], "Tagged One", "{when}");
        let a = album(hub).await;
        assert_eq!(a["name"], "Tagged Album", "{when}");
        for field in ["label", "country", "genre"] {
            assert!(a[field].is_null(), "{when}: {field} is back: {a}");
        }
        assert_eq!(a["release_date"], "1950", "{when}: not touched");
    }
}

/// Every file of an album moved to a new folder, without what else was there.
#[tokio::test]
async fn an_album_moved_file_by_file_takes_its_values_along() {
    let hub = hub("emptied-album-move").await;
    save_album(&hub, json!({ "title": "Typed Album", "releaseDate": "" })).await;
    fs::create_dir_all(hub.root.join("Art/New")).unwrap();
    for name in ["01 - one.mp3", "02 - two.mp3"] {
        let from = hub.root.join("Art/Alb").join(name);
        fs::rename(from, hub.root.join("Art/New").join(name)).unwrap();
    }
    scan(&hub).await;
    let other = newcomer(&hub, "emptied-album-move-new").await;
    for (hub, when) in [(&hub, "moved"), (&other, "new database")] {
        let list = get(hub, "/api/v1/library/albums").await;
        assert_eq!(list.as_array().unwrap().len(), 1, "{when}: {list}");
        assert_eq!(list[0]["name"], "Typed Album", "{when}");
        assert!(list[0]["release_date"].is_null(), "{when}: {list}");
    }
}

/// The same file name in two folders: each row goes with its own track.
#[tokio::test]
async fn two_discs_put_together_keep_their_own_values() {
    let hub = Hub::new("emptied-discs");
    let (one, two) = ("Art/Alb CD1/01.mp3", "Art/Alb CD2/01.mp3");
    let song = |title: &str, n: usize| mp3(&[("TIT2", title), ("TALB", "Alb")], None, n);
    hub.file(one, &song("One", 8));
    hub.file(two, &song("Two", 12));
    scan(&hub).await;
    save(&hub, one, json!({ "title": "Typed", "genre": "Polka" })).await;
    let (new_one, new_two) = ("Art/Alb CD1/01 - One.mp3", "Art/Alb CD1/11 - Two.mp3");
    for (from, to) in [(one, new_one), (two, new_two)] {
        fs::rename(hub.root.join(from), hub.root.join(to)).unwrap();
    }
    fs::remove_dir(hub.root.join("Art/Alb CD2")).unwrap();
    scan(&hub).await;
    let other = newcomer(&hub, "emptied-discs-new").await;
    for hub in [&hub, &other] {
        let (one, two) = (track(hub, new_one).await, track(hub, new_two).await);
        assert_eq!(
            (&one["title"], &one["genre"]),
            (&json!("Typed"), &json!("Polka"))
        );
        assert_eq!(
            (&two["title"], &two["genre"]),
            (&json!("Two"), &Value::Null)
        );
    }
}

/// A file replaced by another copy of the song, whose words were emptied.
#[tokio::test]
async fn a_move_onto_a_track_with_emptied_words_leaves_them_empty() {
    let hub = Hub::new("emptied-onto");
    let (a, b) = ("Art/Alb/01 - one.mp3", "Art/Best/01 - one.mp3");
    hub.file(a, &tagged(8));
    scan(&hub).await;
    hub.file(b, &tagged(8));
    let date = fs::metadata(hub.root.join(a)).unwrap().modified().unwrap();
    let copy = fs::File::options()
        .write(true)
        .open(hub.root.join(b))
        .unwrap();
    copy.set_modified(date).unwrap();
    hub.state
        .db
        .with_conn(|c| Ok(c.execute("UPDATE tracks SET added_at = '2020-01-01T00:00:00Z'", [])?))
        .unwrap();
    scan(&hub).await;
    save(&hub, b, json!({ "lyrics": "" })).await;
    fs::remove_dir_all(hub.root.join("Art/Alb")).unwrap();
    scan(&hub).await;
    let list = get(&hub, "/api/v1/library?limit=50").await;
    assert_eq!(list.as_array().unwrap().len(), 1, "{list}");
    assert!(track(&hub, b).await["lyrics"].is_null());
}

async fn tags_read(hub: &Hub) {
    for _ in 0..200 {
        let s = get(hub, "/api/v1/library/embedded").await;
        if s["running"] == false && s["pendingTracks"] == 0 {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the tags are still being read");
}

/// "Re-read and replace Studio values too": what the tags have takes the place
/// of what was typed or emptied, not just until the next scan.
#[tokio::test]
async fn the_tags_asked_to_replace_everything_do_so_for_good() {
    let hub = emptied("emptied-reread").await;
    save(&hub, SONG, json!({ "title": "Typed" })).await;
    let two = "Art/Alb/02 - two.mp3";
    save(&hub, two, json!({ "genre": "Typed genre" })).await;
    let settings = json!({ "priority": "embedded" });
    let put = req(Method::PUT, "/api/v1/library/embedded").json(settings);
    assert_eq!(hub.send(put.build()).await.status, StatusCode::OK);
    tags_read(&hub).await;
    assert_emptied(&hub, SONG, "priority to the tags").await;
    assert_eq!(track(&hub, SONG).await["title"], "Typed");

    let uri = "/api/v1/library/embedded/reread";
    post(&hub, uri, json!({ "overrideStudio": true })).await;
    tags_read(&hub).await;
    let check = |t: Value, when: &str| {
        assert_eq!(t["title"], "Tagged One", "{when}");
        assert_eq!(t["genre"], "Zydeco", "{when}");
        assert_eq!(t["lyrics"], "words in the file", "{when}");
        assert_eq!(t["track_number"], 7, "{when}");
    };
    check(track(&hub, SONG).await, "read");
    scan(&hub).await;
    check(track(&hub, SONG).await, "scan");
    hub.state.run_scan_mode(ScanMode::Full).await.unwrap();
    check(track(&hub, SONG).await, "full scan");
    let genre = track(&hub, two).await["genre"].clone();
    assert_eq!(genre, "Typed genre", "the file has none");
}
