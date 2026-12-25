//! The library of RE-KORD LITE: folders of a phone, where nobody made one folder
//! per artist, often only readable.

#[path = "http_support/mod.rs"]
mod support;

use axum::http::{Method, StatusCode};
use rekord_core::scan::{finds_changes, ScanMode, ScanOptions, ScanReport, ScanTrigger};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use support::{multipart_file, req, Hub, Resp};

const HEADER: &str = "x-rekord-access-key";

/// A small MP3 with these ID3v2.4 text frames; `size` makes files differ.
fn mp3(frames: &[(&str, &str)], size: usize) -> Vec<u8> {
    let synchsafe = |n: usize| {
        [
            (n >> 21) as u8 & 127,
            (n >> 14) as u8 & 127,
            (n >> 7) as u8 & 127,
            n as u8 & 127,
        ]
    };
    let mut body = Vec::new();
    for (id, text) in frames {
        body.extend_from_slice(id.as_bytes());
        body.extend_from_slice(&synchsafe(text.len() + 1));
        body.extend_from_slice(&[0, 0, 3]);
        body.extend_from_slice(text.as_bytes());
    }
    let mut out = b"ID3\x04\x00\x00".to_vec();
    out.extend_from_slice(&synchsafe(body.len()));
    out.extend_from_slice(&body);
    for _ in 0..20 + size {
        out.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        out.extend_from_slice(&[0u8; 413]);
    }
    out
}

fn song(artist: &str, album: &str, title: &str, size: usize) -> Vec<u8> {
    mp3(&[("TPE1", artist), ("TALB", album), ("TIT2", title)], size)
}

struct Phone {
    hub: Hub,
    key: String,
}

impl Phone {
    /// What one finds on a phone.
    fn new(tag: &str) -> Self {
        let (hub, key) = Hub::lite(tag);
        hub.file(
            "Download/a.mp3",
            &song("Nina Simone", "Pastel Blues", "Sinnerman", 1),
        );
        hub.file(
            "Download/b.mp3",
            &song("Nina Simone", "Pastel Blues", "Strange Fruit", 2),
        );
        hub.file("Download/c.mp3", &song("Low", "Ones and Sixes", "Lies", 3));
        hub.file("Download/Daft Punk - Da Funk.mp3", &mp3(&[], 4));
        hub.file("Low - Trust/01.mp3", &song("Low", "Trust", "Canada", 5));
        hub.file("Low - Trust/folder.jpg", b"\xFF\xD8\xFFtrust");
        Self { hub, key }
    }

    async fn scan(&self, mode: ScanMode) -> ScanReport {
        let opts = ScanOptions {
            mode,
            trigger: ScanTrigger::Manual,
            ..Default::default()
        };
        self.hub.state.run_scan(opts).await.unwrap()
    }

    async fn call(&self, method: Method, uri: &str, body: Option<Value>) -> Resp {
        let mut r = req(method, uri).header(HEADER, &self.key);
        if let Some(body) = body {
            r = r.json(body);
        }
        self.hub.send(r.build()).await
    }

    async fn upload_cover(&self, album: &str) -> Resp {
        let jpeg = [&[0xFF, 0xD8, 0xFF, 0xE0][..], &[7u8; 400]].concat();
        let (content_type, file) = multipart_file("cover.jpg", "image/jpeg", &jpeg);
        let boundary = content_type.split_once("boundary=").unwrap().1;
        let head = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"albumPath\"\r\n\r\n{album}\r\n"
        );
        let body = [head.into_bytes(), file].concat();
        let r = req(Method::POST, "/api/v1/artwork/upload")
            .header(HEADER, &self.key)
            .raw_body(&content_type, body);
        self.hub.send(r.build()).await
    }

    /// Titles by album key.
    fn albums(&self) -> BTreeMap<String, Vec<String>> {
        albums(&self.hub)
    }
}

/// Files the scan had to read.
fn opened(report: &ScanReport) -> u64 {
    report.scanned_files - report.unchanged
}

fn albums(hub: &Hub) -> BTreeMap<String, Vec<String>> {
    let keys = hub.state.db.album_keys().unwrap();
    keys.into_iter()
        .map(|a| {
            let tracks = hub.state.db.tracks_by_album_folder(&a.folder_key).unwrap();
            let mut titles: Vec<String> = tracks.into_iter().map(|t| t.title).collect();
            titles.sort();
            (a.folder_key, titles)
        })
        .collect()
}

fn expected() -> BTreeMap<String, Vec<String>> {
    let album = |key: &str, titles: &[&str]| {
        (
            key.to_string(),
            titles.iter().map(|t| t.to_string()).collect(),
        )
    };
    [
        album("Daft Punk/Tracks", &["Da Funk"]),
        album("Low/Ones and Sixes", &["Lies"]),
        album("Low/Trust", &["Canada"]),
        album("Nina Simone/Pastel Blues", &["Sinnerman", "Strange Fruit"]),
    ]
    .into()
}

#[cfg(unix)]
fn set_mode(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// Every folder under the music one, the deepest first.
#[cfg(unix)]
fn listen_only(root: &Path, on: bool) {
    let mut dirs: Vec<_> = walkdir::WalkDir::new(root)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_dir())
        .map(|e| e.into_path())
        .collect();
    dirs.reverse();
    for dir in dirs {
        set_mode(&dir, if on { 0o555 } else { 0o755 });
    }
}

#[tokio::test]
async fn songs_find_their_artist_and_album_in_the_tags() {
    let phone = Phone::new("lite-tags");
    let first = phone.scan(ScanMode::Incremental).await;
    assert_eq!(first.scanned_files, 5);
    assert_eq!(phone.albums(), expected());

    // Nothing changed: nothing is opened, and the look at start-up agrees.
    let again = phone.scan(ScanMode::Incremental).await;
    assert_eq!((opened(&again), again.removed_tracks), (0, 0), "{again:?}");
    let (db, root) = (&phone.hub.state.db, &phone.hub.root);
    assert!(!finds_changes(db, root).unwrap());

    // One more song of an album that is there already, copied elsewhere.
    let more = song("Low", "Ones and Sixes", "Gentle", 6);
    phone.hub.file("Bluetooth/x.mp3", &more);
    assert!(finds_changes(db, root).unwrap());
    let third = phone.scan(ScanMode::Incremental).await;
    assert_eq!(opened(&third), 1, "{third:?}");
    assert_eq!(phone.albums()["Low/Ones and Sixes"], ["Gentle", "Lies"]);

    // A full rescan reads everything and gets to the same place.
    let before = phone.albums();
    phone.scan(ScanMode::Full).await;
    assert_eq!(phone.albums(), before);
}

/// The whole storage as the music folder: the voice messages of other apps are not
/// music. In a real music folder the same name is a band.
#[tokio::test]
async fn what_other_apps_keep_for_themselves_is_left_out() {
    let phone = Phone::new("lite-storage");
    let voice = song("Me", "Voice", "Hello", 9);
    phone.hub.file("Android/media/chat/voice.mp3", &voice);
    phone.scan(ScanMode::Incremental).await;
    assert!(phone.albums().contains_key("Me/Voice"));
    std::fs::create_dir_all(phone.hub.root.join("Android/data")).unwrap();
    phone.scan(ScanMode::Incremental).await;
    assert_eq!(phone.albums(), expected());
}

/// The person has a folder per artist and says so: that wins.
#[tokio::test]
async fn a_layout_of_its_own_wins_over_the_tags() {
    let phone = Phone::new("lite-own-layout");
    let layout = json!({ "layout": "artist-album-tracks" });
    phone
        .hub
        .file(".kord/library-layout.json", layout.to_string().as_bytes());
    phone.scan(ScanMode::Incremental).await;
    assert!(
        phone.albums().contains_key("Download/Tracks"),
        "{:?}",
        phone.albums()
    );
}

/// The files say where they are, for a player that does without the hub.
#[tokio::test]
async fn the_app_is_told_where_songs_and_covers_are() {
    let phone = Phone::new("lite-files");
    phone.scan(ScanMode::Incremental).await;
    let ask = json!({ "relPaths": ["Low - Trust/01.mp3", "gone.mp3", "Download/a.mp3"] });
    let res = phone
        .call(Method::POST, "/api/v1/library/files", Some(ask.clone()))
        .await;
    assert_eq!(res.status, StatusCode::OK);
    let root = std::fs::canonicalize(&phone.hub.root).unwrap();
    let path = |rel: &str| root.join(rel).to_string_lossy().into_owned();
    let answer = res.json();
    let files = answer["data"]["files"].as_array().unwrap();
    assert_eq!(files.len(), 2, "{files:?}");
    assert_eq!(files[0]["relPath"], "Low - Trust/01.mp3");
    assert_eq!(files[0]["file"], path("Low - Trust/01.mp3"));
    assert_eq!(files[0]["cover"], path("Low - Trust/folder.jpg"));
    assert_eq!(files[1]["file"], path("Download/a.mp3"));
    assert_eq!(files[1]["cover"], Value::Null);

    let full = Hub::new("lite-files-full");
    let r = req(Method::POST, "/api/v1/library/files").json(ask);
    assert_eq!(full.send(r.build()).await.status, StatusCode::NOT_FOUND);
}

/// Access taken back, card out: an empty folder is not an order to forget.
#[tokio::test]
async fn a_folder_that_went_away_keeps_the_library() {
    let phone = Phone::new("lite-gone");
    phone.scan(ScanMode::Incremental).await;
    let aside = phone.hub.base.join("aside");
    std::fs::rename(&phone.hub.root, &aside).unwrap();
    for empty in [false, true] {
        if empty {
            std::fs::create_dir_all(&phone.hub.root).unwrap();
        }
        for mode in [ScanMode::Incremental, ScanMode::Full] {
            let opts = ScanOptions {
                mode,
                ..Default::default()
            };
            let _ = phone.hub.state.run_scan(opts).await;
            assert_eq!(phone.albums(), expected(), "empty: {empty}, {mode:?}");
        }
    }
    std::fs::remove_dir_all(&phone.hub.root).unwrap();
    std::fs::rename(&aside, &phone.hub.root).unwrap();
    let back = phone.scan(ScanMode::Incremental).await;
    assert_eq!((opened(&back), back.removed_tracks), (0, 0), "{back:?}");
}

/// The page asks when a song does not open: a hub that looks at the folder once a
/// minute would say that all is well.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn whether_the_folder_is_there_is_said_as_of_now() {
    let phone = Phone::new("lite-now");
    let state = &phone.hub.state;
    state.watcher.set_timing(rekord_core::watcher::Timing {
        root_check: std::time::Duration::from_secs(600),
        first_look: std::time::Duration::from_millis(100),
        quiet: std::time::Duration::from_millis(100),
        ..Default::default()
    });
    phone.scan(ScanMode::Full).await;
    rekord_core::watcher::start_and_wait(state).await;
    let missing = || async {
        let status = phone.call(Method::GET, "/api/v1/library/watch", None).await;
        status.json()["data"]["rootMissing"] == true
    };
    assert!(!missing().await);
    // The folder above: no event says that the music went with it.
    let card = phone.hub.base.join("card");
    std::fs::create_dir(&card).unwrap();
    std::fs::rename(&phone.hub.root, card.join("Music")).unwrap();
    std::os::unix::fs::symlink(card.join("Music"), &phone.hub.root).unwrap();
    assert!(!missing().await);
    std::fs::rename(&card, phone.hub.base.join("out")).unwrap();
    assert!(missing().await);
    // Back with one more song: found at once too.
    let out = phone.hub.base.join("out");
    std::fs::write(
        out.join("Music/new.mp3"),
        song("Low", "Hey What", "Days", 6),
    )
    .unwrap();
    std::fs::rename(&out, &card).unwrap();
    assert!(!missing().await);
    for _ in 0..100 {
        if state.db.count_tracks().unwrap() == 6 {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the new song was not found");
}

/// Only listening is allowed: everything can be heard and seen, what would write
/// says why it cannot, and nothing is lost.
#[cfg(unix)]
#[tokio::test]
async fn listening_only_everything_works_but_editing_says_what_is_missing() {
    let phone = Phone::new("lite-listen");
    listen_only(&phone.hub.root, true);
    let report = phone.scan(ScanMode::Incremental).await;
    assert_eq!(report.scanned_files, 5, "{report:?}");
    assert_eq!(phone.albums(), expected());

    let denied = |res: &Resp, what: &str| {
        assert_eq!(res.status, StatusCode::FORBIDDEN, "{what}: {}", res.json());
        assert_eq!(
            res.json()["error"],
            "music_folder_read_only",
            "{what}: {}",
            res.json()
        );
    };
    for (method, uri, body) in [
        (
            Method::PUT,
            "/api/v1/library/layout",
            json!({ "layout": "artist-album-tracks" }),
        ),
        (
            Method::POST,
            "/api/v1/entity-info/save",
            json!({ "artist": "Low", "album": "Trust", "add": [{ "text": "Recorded at home." }] }),
        ),
        (
            Method::POST,
            "/api/v1/track-info/save",
            json!({ "relPath": "Download/c.mp3", "patch": { "title": "Lies (live)" } }),
        ),
        (
            Method::POST,
            "/api/v1/album-info/save",
            json!({ "albumPath": "Low/Ones and Sixes", "patch": { "label": "Sub Pop" } }),
        ),
        (
            Method::POST,
            "/api/v1/fs/delete-audio-relpaths",
            json!({ "relPaths": ["Download/c.mp3"] }),
        ),
        (
            Method::POST,
            "/api/v1/fs/delete-album-folder",
            json!({ "albumPath": "Low/Trust" }),
        ),
    ] {
        let res = phone.call(method, uri, Some(body)).await;
        denied(&res, uri);
    }
    denied(&phone.upload_cover("Low/Ones and Sixes").await, "cover");
    assert_eq!(phone.albums(), expected());
    listen_only(&phone.hub.root, false);
}

/// An album spread over folders has a home of its own for what is added to it.
#[tokio::test]
async fn what_is_added_to_a_spread_album_is_found_again() {
    let phone = Phone::new("lite-homes");
    phone.scan(ScanMode::Incremental).await;
    for (artist, album) in [
        ("Nina Simone", Some("Pastel Blues")),
        ("Low", Some("Trust")),
        ("Low", None),
    ] {
        let mut body =
            json!({ "artist": artist, "add": [{ "text": "Recorded at home.", "lang": "en" }] });
        if let Some(album) = album {
            body["album"] = json!(album);
        }
        let res = phone
            .call(Method::POST, "/api/v1/entity-info/save", Some(body))
            .await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.json());
        let query: String = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(
                [("artist", artist)]
                    .into_iter()
                    .chain(album.map(|a| ("album", a))),
            )
            .finish();
        let res = phone
            .call(Method::GET, &format!("/api/v1/entity-info?{query}"), None)
            .await;
        let answer = res.json();
        assert_eq!(
            answer["data"]["items"][0]["text"], "Recorded at home.",
            "{answer}"
        );
    }
    // Next to the music where the album has a folder of its own.
    let in_folder = |rel: &str| phone.hub.root.join(rel).read_dir().unwrap().count();
    assert_eq!(in_folder("Low - Trust"), 3);
    assert_eq!(in_folder(".kord/library/Nina Simone/Pastel Blues"), 1);
    // Nothing of it looks like a change or an album.
    let again = phone.scan(ScanMode::Incremental).await;
    assert_eq!((opened(&again), again.removed_tracks), (0, 0), "{again:?}");
    assert_eq!(phone.albums(), expected());
}

/// Covers and details typed on the phone stay with their album, and a new
/// catalog finds them again next to the music.
#[tokio::test]
async fn what_is_typed_survives_a_new_catalog() {
    let phone = Phone::new("lite-typed");
    phone.scan(ScanMode::Incremental).await;
    let cover = phone.upload_cover("Low/Ones and Sixes").await;
    assert_eq!(cover.status, StatusCode::OK, "{}", cover.json());
    for (uri, body) in [
        (
            "/api/v1/album-info/save",
            json!({ "albumPath": "Low/Ones and Sixes", "patch": { "label": "Sub Pop" } }),
        ),
        (
            "/api/v1/album-info/save",
            json!({ "albumPath": "Low/Trust", "patch": { "label": "Kranky" } }),
        ),
        (
            "/api/v1/track-info/save",
            json!({ "relPath": "Download/c.mp3", "patch": { "title": "Lies (live)" } }),
        ),
    ] {
        let res = phone.call(Method::POST, uri, Some(body)).await;
        assert_eq!(res.status, StatusCode::OK, "{uri}: {}", res.json());
    }
    let check = |hub: &Hub, when: &str| {
        let one = |sql: &str| -> Option<String> {
            let read = |c: &rusqlite::Connection| Ok(c.query_row(sql, [], |r| r.get(0))?);
            hub.state.db.with_conn(read).unwrap()
        };
        let of = |key: &str, what: &str| {
            one(&format!(
                "SELECT {what} FROM albums WHERE folder_key = '{key}'"
            ))
        };
        assert_eq!(
            of("Low/Ones and Sixes", "label").as_deref(),
            Some("Sub Pop"),
            "{when}"
        );
        assert_eq!(
            of("Low/Trust", "label").as_deref(),
            Some("Kranky"),
            "{when}"
        );
        let cover = of("Low/Ones and Sixes", "cover_path").unwrap_or_default();
        assert!(
            cover.contains("/.kord/library/Low/Ones and Sixes/"),
            "{when}: {cover}"
        );
        let title = one("SELECT title FROM tracks WHERE rel_path = 'Download/c.mp3'");
        assert_eq!(title.as_deref(), Some("Lies (live)"), "{when}");
    };
    phone.scan(ScanMode::Incremental).await;
    check(&phone.hub, "after a scan");

    // The same music under a new hub.
    let other = Phone::new("lite-typed-again");
    std::fs::remove_dir_all(&other.hub.root).unwrap();
    std::fs::rename(&phone.hub.root, &other.hub.root).unwrap();
    other.scan(ScanMode::Incremental).await;
    let read = other
        .call(Method::POST, "/api/v1/library/sync-legacy-meta", None)
        .await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.json());
    check(&other.hub, "in a new catalog");
}

/// Deleting an album deletes its songs and not the ones next to them.
#[tokio::test]
async fn deleting_an_album_leaves_its_neighbours() {
    let phone = Phone::new("lite-delete");
    phone.scan(ScanMode::Incremental).await;
    let delete = |album: &str| {
        phone.call(
            Method::POST,
            "/api/v1/fs/delete-album-folder",
            Some(json!({ "albumPath": album })),
        )
    };
    let res = delete("Nina Simone/Pastel Blues").await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json());
    let there = |rel: &str| phone.hub.root.join(rel).exists();
    assert!(!there("Download/a.mp3") && !there("Download/b.mp3"));
    assert!(there("Download/c.mp3") && there("Download/Daft Punk - Da Funk.mp3"));
    let mut left = expected();
    left.remove("Nina Simone/Pastel Blues");
    assert_eq!(phone.albums(), left);

    let res = delete("Low/Trust").await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json());
    assert!(!there("Low - Trust"));
}
