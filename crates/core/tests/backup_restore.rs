//! A backup made here must come back whole on another hub: the legacy data next
//! to the music is not merged a second time, the podcast sources are in it, and
//! neither its size nor what a small ZIP unpacks to is a problem.

#[path = "http_support/mod.rs"]
mod support;

use axum::http::{Method, StatusCode};
use rekord_core::accounts;
use rekord_core::backup::{
    build_backup_zip, legacy_import_pending, restore_backup_zip, sync_legacy_library_data,
    LegacyAccountStatus,
};
use rekord_core::jobs::JobStatus;
use rekord_core::podcasts::store::{self, NewSource, SourceKind};
use rekord_core::user_state;
use serde_json::json;
use std::io::{Cursor, Read, Write};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Duration;
use support::{multipart_file, req, From, Hub};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const ONE: &str = "Artist/Album/01 - One.wav";
const TWO: &str = "Artist/Album/02 - Two.wav";

fn wav() -> Vec<u8> {
    let mut wav = b"RIFF\x24\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
    wav.extend(b"\x44\xac\0\0\x88\x58\x01\0\x02\0\x10\0data\0\0\0\0");
    wav
}

/// A library that came from RE-KORD 4: two favourites, a blocked track and a
/// playlist, next to an account deleted there whose folder stayed.
fn legacy_library(tag: &str) -> Hub {
    let hub = Hub::new(tag);
    hub.file(ONE, &wav());
    hub.file(TWO, &wav());
    let state = |favorites: &[&str]| {
        json!({
            "version": 1,
            "favorites": favorites,
            "playlists": [{ "id": "p1", "name": "Old list", "tracks": [ONE] }],
            "shuffleExcludedTrackRelPaths": [TWO],
        })
        .to_string()
    };
    hub.file(
        ".kord/global_info/accounts.json",
        json!({ "accounts": [{ "id": "default", "name": "Default" }] })
            .to_string()
            .as_bytes(),
    );
    hub.file(
        ".kord/default_info/user-state.json",
        state(&[ONE, TWO]).as_bytes(),
    );
    hub.file(
        ".kord/0b6d1c52-3f7e-4c1a-9d2e-5a8b7c6d4e3f_info/user-state.json",
        state(&[ONE]).as_bytes(),
    );
    hub
}

fn favorites(hub: &Hub) -> Vec<String> {
    let mut v = hub.state.db.export_favorite_rel_paths("default").unwrap();
    v.sort();
    v
}

fn playlists(hub: &Hub) -> usize {
    hub.state.db.list_playlists("default").unwrap().len()
}

#[tokio::test]
async fn what_was_removed_does_not_come_back_after_a_restore() {
    let old = legacy_library("bk-legacy");
    old.state.run_scan_blocking().await.unwrap();
    assert_eq!(favorites(&old), [ONE, TWO], "the legacy import ran");
    let two = old.state.db.track_id_by_rel(TWO).unwrap().unwrap();
    old.state.db.remove_favorite("default", two).unwrap();
    for p in old.state.db.list_playlists("default").unwrap() {
        old.state.db.delete_playlist("default", &p.id).unwrap();
    }
    let (zip, _) = build_backup_zip(&old.state).unwrap();

    // A new data folder, the music where it was.
    let new = Hub::new("bk-legacy-new");
    restore_backup_zip(&new.state, zip).await.unwrap();
    assert_eq!(favorites(&new), [ONE]);
    assert_eq!(playlists(&new), 0);
    let names: Vec<String> = accounts::ensure_accounts(&new.data)
        .unwrap()
        .into_iter()
        .map(|a| a.name)
        .collect();
    assert_eq!(names, ["Default"], "an account deleted long ago is back");

    assert!(!legacy_import_pending(&new.data, &old.root));
    new.state.run_scan_blocking().await.unwrap();
    assert_eq!(
        favorites(&new),
        [ONE],
        "the scan imported the old data again"
    );
    assert_eq!(playlists(&new), 0);

    // By hand too: those files are known, only `force` merges them again.
    let report = sync_legacy_library_data(&new.state.db, &new.data, &old.root).unwrap();
    let default = report
        .accounts
        .iter()
        .find(|a| a.legacy_id == "default")
        .unwrap();
    assert_eq!(default.status, LegacyAccountStatus::Unchanged);
    assert_eq!(favorites(&new), [ONE]);
}

/// A background removed since is not in the backup: the old file next to the
/// music does not take its place.
#[tokio::test]
async fn a_removed_background_does_not_come_back_after_a_restore() {
    let old = legacy_library("bk-background");
    let legacy = old.root.join(".kord/default_info/theme-bg.jpg");
    std::fs::write(&legacy, b"\xff\xd8\xff old").unwrap();
    old.state.run_scan_blocking().await.unwrap();
    assert!(user_state::find_theme_bg_path(&old.data, "default").is_some());
    assert!(user_state::delete_theme_bg(&old.data, "default"));
    let (zip, _) = build_backup_zip(&old.state).unwrap();

    let new = Hub::new("bk-background-new");
    restore_backup_zip(&new.state, zip).await.unwrap();
    new.state.run_scan_blocking().await.unwrap();
    assert_eq!(user_state::find_theme_bg_path(&new.data, "default"), None);
}

fn add_source(hub: &Hub, url: &str, name: &str, count: u32) {
    store::insert(
        &hub.state.db,
        &NewSource {
            url,
            name,
            name_custom: true,
            kind: SourceKind::Rss,
            feed_url: url,
            episode_count: count,
            artwork_url: None,
            episodes: &[],
            validators: &Default::default(),
            fetched_at: Some(1),
        },
    )
    .unwrap();
}

fn sources(hub: &Hub) -> Vec<(String, String, u32)> {
    store::list(&hub.state.db)
        .unwrap()
        .into_iter()
        .map(|s| (s.url, s.name, s.episode_count))
        .collect()
}

#[tokio::test]
async fn podcast_sources_are_in_the_backup() {
    let old = Hub::new("bk-podcasts");
    let on = rekord_core::config::PodcastSettings {
        enabled: true,
        ..Default::default()
    };
    old.state
        .config
        .lock()
        .unwrap()
        .save_podcast_settings(on)
        .unwrap();
    add_source(&old, "https://example.org/a.xml", "Morning news", 5);
    add_source(&old, "https://example.org/b.xml?token=s", "Stories", 2);
    let (zip, _) = build_backup_zip(&old.state).unwrap();

    let new = Hub::new("bk-podcasts-new");
    add_source(&new, "https://example.org/b.xml?token=s", "Mine", 9);
    let report = restore_backup_zip(&new.state, &zip).await.unwrap();
    assert_eq!(report.podcast_sources, 1);
    let expected = [
        (
            "https://example.org/b.xml?token=s".into(),
            "Mine".into(),
            9u32,
        ),
        ("https://example.org/a.xml".into(), "Morning news".into(), 5),
    ];
    assert_eq!(sources(&new), expected, "same address: the one here stays");
    let added = &store::list(&new.state.db).unwrap()[1];
    assert!(added.name_custom);
    assert_eq!(added.fetched_at, None, "fetched when someone looks at it");
    // No restart needed to see them.
    assert!(rekord_core::podcasts::enabled(&new.state));

    // Again: nothing twice.
    let report = restore_backup_zip(&new.state, &zip).await.unwrap();
    assert_eq!(report.podcast_sources, 0);
    assert_eq!(sources(&new), expected);
}

#[tokio::test]
async fn podcast_sources_stop_at_the_limit_of_a_hub() {
    let old = Hub::new("bk-podcasts-many");
    for i in 0..3 {
        add_source(&old, &format!("https://example.org/{i}.xml"), "x", 3);
    }
    let (zip, _) = build_backup_zip(&old.state).unwrap();
    let new = Hub::new("bk-podcasts-full");
    let max = rekord_core::podcasts::MAX_SOURCES;
    for i in 0..max - 1 {
        add_source(&new, &format!("https://example.net/{i}.xml"), "y", 3);
    }
    let report = restore_backup_zip(&new.state, &zip).await.unwrap();
    assert_eq!(report.podcast_sources, 1);
    assert_eq!(store::count(&new.state.db).unwrap(), max);
}

/// A ZIP of `(name, content)` entries.
fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, body) in entries {
        zip.start_file(*name, SimpleFileOptions::default()).unwrap();
        zip.write_all(body).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

async fn upload(hub: &Hub, from: From, zip: &[u8]) -> support::Resp {
    let (ct, body) = multipart_file("x.zip", "application/zip", zip);
    hub.send(
        req(Method::POST, "/api/v1/backup/kord-restore")
            .from(from)
            .raw_body(&ct, body)
            .build(),
    )
    .await
}

fn scratch_files(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains("scratch"))
        .collect()
}

#[tokio::test]
async fn a_backup_goes_down_and_up_through_the_panel() {
    let old = Hub::new("bk-http");
    old.file(ONE, &wav());
    let cover: Vec<u8> = (0..200_000u32)
        .map(|i| (i.wrapping_mul(2654435761) >> 24) as u8)
        .collect();
    old.file("Artist/Album/cover.jpg", &cover);
    old.state.run_scan_blocking().await.unwrap();

    let res = old
        .send(req(Method::GET, "/api/v1/backup/kord-data").build())
        .await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(
        res.header("content-length").unwrap(),
        res.body.len().to_string()
    );
    assert_eq!(scratch_files(&old.data), Vec::<String>::new());

    let mut archive = ZipArchive::new(Cursor::new(res.body.clone())).unwrap();
    let mut entry = archive
        .by_name("libraries/shared/Artist/Album/cover.jpg")
        .unwrap();
    assert_eq!(entry.compression(), CompressionMethod::Stored);
    let mut back = Vec::new();
    entry.read_to_end(&mut back).unwrap();
    assert_eq!(back, cover);
    drop(entry);
    let manifest = archive.by_name("config/manifest.json").unwrap();
    assert_eq!(manifest.compression(), CompressionMethod::Deflated);
    drop(manifest);

    std::fs::remove_file(old.root.join("Artist/Album/cover.jpg")).unwrap();
    let new = Hub::new("bk-http-new");
    let up = upload(&new, From::Local, &res.body).await;
    assert_eq!(up.status, StatusCode::OK, "{}", up.json());
    assert_eq!(
        std::fs::read(old.root.join("Artist/Album/cover.jpg")).unwrap(),
        cover
    );
    assert_eq!(scratch_files(&new.data), Vec::<String>::new());
    assert!(!new.state.is_scanning());
}

/// The limit of a theme is not for the owner's backup.
#[tokio::test]
async fn a_full_restore_has_no_limit() {
    let hub = Hub::new("bk-large");
    let root = hub.root.to_string_lossy();
    let manifest = json!({ "kordBackup": 3, "createdAt": "", "libraryRoot": root }).to_string();
    let cover = vec![7u8; 40 * 1024 * 1024];
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let stored = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for (name, body) in [
        ("config/manifest.json", manifest.as_bytes()),
        ("libraries/shared/Artist/Album/cover.jpg", &cover),
    ] {
        zip.start_file(name, stored).unwrap();
        zip.write_all(body).unwrap();
    }
    let zip = zip.finish().unwrap().into_inner();
    let res = upload(&hub, From::Local, &zip).await;
    assert_eq!(res.status, StatusCode::OK, "{}", res.json());
    let back = std::fs::metadata(hub.root.join("Artist/Album/cover.jpg")).unwrap();
    assert_eq!(back.len(), cover.len() as u64);
}

/// A restore goes on when the page that asked for it leaves: Jobs says how it
/// ended, not that it was interrupted.
#[tokio::test]
async fn a_restore_whose_page_left_is_still_followed() {
    let hub = Hub::new("bk-left");
    let (zip, _) = build_backup_zip(&hub.state).unwrap();
    let job = || hub.state.jobs.list().into_iter().next();
    {
        let asked = upload(&hub, From::Local, &zip);
        let started = async {
            while job().is_none() {
                tokio::task::yield_now().await;
            }
        };
        tokio::select! {
            biased;
            () = started => {}
            res = asked => panic!("answered already: {}", res.json()),
        }
    }
    for _ in 0..200 {
        if job().unwrap().status != JobStatus::Running {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let ended = job().unwrap();
    assert_eq!(ended.status, JobStatus::Done, "{ended:?}");
}

/// From another device only a theme may be sent, up to 32 MB: more is refused
/// as too large, not as a broken request.
#[tokio::test]
async fn an_upload_past_the_limit_says_so() {
    let hub = Hub::new("bk-limit");
    let mut big = b"PK\x03\x04".to_vec();
    for size in [32 * 1024 * 1024 + 10, 40 * 1024 * 1024] {
        big.resize(size, 7);
        let res = upload(&hub, From::Lan, &big).await;
        assert_eq!(res.status, StatusCode::PAYLOAD_TOO_LARGE, "{size}");
        assert_eq!(res.json()["error"], "file_too_large");
    }
    // Cut short on the way.
    let (ct, body) = multipart_file("x.zip", "application/zip", b"PK\x03\x04 and more");
    let cut = body[..body.len() - 20].to_vec();
    let res = hub
        .send(
            req(Method::POST, "/api/v1/backup/kord-restore")
                .raw_body(&ct, cut)
                .build(),
        )
        .await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST);
    assert_eq!(res.json()["error"], "invalid_request");
    assert_eq!(scratch_files(&hub.data), Vec::<String>::new());
}

/// Anyone who reaches the hub may send a theme: what it unpacks to is limited
/// too, not only the upload.
#[tokio::test]
async fn a_theme_that_unpacks_to_too_much_is_refused() {
    let hub = Hub::new("bk-bomb");
    let mut theme = json!({ "kind": "rekord-theme", "version": 1, "theme": "custom" })
        .to_string()
        .into_bytes();
    let ok = zip_of(&[("rekord-theme/rekord-theme.json", &theme)]);
    assert_eq!(upload(&hub, From::Tunnel, &ok).await.status, StatusCode::OK);
    theme.resize(4 * 1024 * 1024, b' ');
    let bomb = zip_of(&[("rekord-theme/rekord-theme.json", &theme)]);
    assert!(bomb.len() < 64 * 1024);
    let res = upload(&hub, From::Tunnel, &bomb).await;
    assert_eq!(res.status, StatusCode::PAYLOAD_TOO_LARGE, "{}", res.json());
    assert_eq!(res.json()["error"], "file_too_large");

    let theme = json!({
        "kind": "rekord-theme", "theme": "custom",
        "customTheme": { "bgMode": "image" }, "backgroundFile": "bg.png",
    });
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.resize(33 * 1024 * 1024, 0);
    let bomb = zip_of(&[
        ("rekord-theme.json", theme.to_string().as_bytes()),
        ("bg.png", &png),
    ]);
    let res = upload(&hub, From::Tunnel, &bomb).await;
    assert_eq!(res.status, StatusCode::PAYLOAD_TOO_LARGE, "{}", res.json());
    assert_eq!(res.json()["error"], "file_too_large");
}

/// What cannot be restored is found before the first write.
#[tokio::test]
async fn a_backup_that_reaches_outside_the_library_changes_nothing() {
    let hub = Hub::new("bk-outside");
    let before = std::fs::read_to_string(hub.data.join("settings.json")).unwrap();
    let root = hub.root.to_string_lossy();
    let zip = zip_of(&[
        (
            "config/manifest.json",
            json!({ "kordBackup": 3, "createdAt": "", "libraryRoot": root })
                .to_string()
                .as_bytes(),
        ),
        (
            "config/settings.json",
            json!({ "music_root": root, "watch_library": false })
                .to_string()
                .as_bytes(),
        ),
        ("libraries/shared/Artist/Album/cover.jpg", b"new"),
        ("libraries/shared/../../outside.txt", b"x"),
    ]);
    let res = upload(&hub, From::Local, &zip).await;
    assert_eq!(res.status, StatusCode::BAD_REQUEST, "{}", res.json());
    assert_eq!(res.json()["error"], "restore_invalid");
    let after = std::fs::read_to_string(hub.data.join("settings.json")).unwrap();
    assert_eq!(before, after);
    assert!(!hub.root.join("Artist").exists());
    assert!(!hub.base.join("outside.txt").exists());
}

/// Favorites as the pages list them, newest first.
fn listed_favorites(hub: &Hub) -> Vec<String> {
    let list = hub.state.db.list_favorites("default").unwrap();
    list.into_iter().map(|t| t.track.rel_path).collect()
}

const THREE: &str = "Artist/Album/03 - Three.wav";

#[tokio::test]
async fn favorites_come_back_in_their_order() {
    let old = Hub::new("bk-fav-order");
    for rel in [ONE, TWO, THREE] {
        old.file(rel, &wav());
    }
    old.state.run_scan_blocking().await.unwrap();
    for rel in [TWO, THREE, ONE] {
        let id = old.state.db.track_id_by_rel(rel).unwrap().unwrap();
        old.state.db.add_favorite("default", id).unwrap();
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    assert_eq!(listed_favorites(&old), [ONE, THREE, TWO]);
    let (zip, _) = build_backup_zip(&old.state).unwrap();

    let new = Hub::new("bk-fav-order-new");
    restore_backup_zip(&new.state, &zip).await.unwrap();
    assert_eq!(listed_favorites(&new), [ONE, THREE, TWO]);
    // And in the backup of that hub.
    let again = new.state.db.export_favorite_rel_paths("default").unwrap();
    assert_eq!(again, [ONE, THREE, TWO]);
}

/// RE-KORD 4 added the newest at the end of its list.
#[tokio::test]
async fn legacy_favorites_are_listed_newest_first() {
    let hub = legacy_library("bk-fav-legacy");
    hub.state.run_scan_blocking().await.unwrap();
    assert_eq!(listed_favorites(&hub), [TWO, ONE]);
}

/// ID3v2.3 MP3 with a genre (silent audio frames).
fn mp3(genre: &str) -> Vec<u8> {
    let mut body = b"TCON".to_vec();
    body.extend_from_slice(&(genre.len() as u32 + 1).to_be_bytes());
    body.extend_from_slice(b"\0\0\0");
    body.extend_from_slice(genre.as_bytes());
    let size = body.len() as u32;
    let mut out = b"ID3\x03\0\0".to_vec();
    out.extend([21, 14, 7, 0].map(|shift| ((size >> shift) & 0x7f) as u8));
    out.extend_from_slice(&body);
    for _ in 0..8 {
        out.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        out.extend_from_slice(&[0u8; 417 - 4]);
    }
    out
}

/// The genre typed on an album is also the one of its songs, and the backup has it
/// with the album: on another hub it goes back to them all, except the songs with a
/// genre of their own.
#[tokio::test]
async fn the_genre_typed_on_an_album_comes_back_to_its_songs() {
    const SONG: &str = "Artist/Album/01 - One.mp3";
    const OWN: &str = "Artist/Album/02 - Two.mp3";
    const LATER: &str = "Artist/Album/03 - Three.mp3";
    let genre = |hub: &Hub, rel: &str| {
        let track = hub.state.db.track_by_rel(rel).unwrap().unwrap();
        track.genre.unwrap()
    };
    let old = Hub::new("bk-album-genre");
    for rel in [SONG, OWN] {
        old.file(rel, &mp3("Rock"));
    }
    old.state.run_scan_blocking().await.unwrap();
    for (path, body) in [
        (
            "/api/v1/album-info/save",
            json!({ "albumPath": "Artist/Album", "patch": { "genre": "Jazz; Bossa" } }),
        ),
        (
            "/api/v1/track-info/save",
            json!({ "relPath": OWN, "patch": { "genre": "Dub" } }),
        ),
    ] {
        let save = req(Method::POST, path).from(From::Local).json(body);
        assert_eq!(old.send(save.build()).await.status, StatusCode::OK);
    }
    let (zip, _) = build_backup_zip(&old.state).unwrap();

    let new = Hub::new("bk-album-genre-new");
    for rel in [SONG, OWN] {
        new.file(rel, &mp3("Rock"));
    }
    new.state.run_scan_blocking().await.unwrap();
    std::fs::remove_dir_all(&old.root).unwrap();
    restore_backup_zip(&new.state, &zip).await.unwrap();
    assert_eq!(genre(&new, SONG), "Jazz; Bossa");
    assert_eq!(genre(&new, OWN), "Dub");

    // A song that joined the album later has the genre of its tags, also after a
    // backup is restored on the hub where it was made.
    new.file(LATER, &mp3("Ska"));
    new.state.run_scan_blocking().await.unwrap();
    let (zip, _) = build_backup_zip(&new.state).unwrap();
    restore_backup_zip(&new.state, &zip).await.unwrap();
    assert_eq!(genre(&new, SONG), "Jazz; Bossa");
    assert_eq!(genre(&new, LATER), "Ska");
}

/// How the library is read and followed comes back with the backup at once, not at
/// the next start.
#[tokio::test]
async fn library_settings_are_used_at_once_after_a_restore() {
    use rekord_core::embedded::{EmbeddedPriority, EmbeddedSettings};
    let asked_again = |hub: &Hub| hub.state.embedded_reread_gen.load(Ordering::SeqCst);
    let settings = EmbeddedSettings {
        priority: EmbeddedPriority::Embedded,
        embed_downloads: false,
        ..Default::default()
    };
    let old = Hub::new("bk-library-settings");
    {
        let mut cfg = old.state.config.lock().unwrap();
        cfg.save_embedded_settings(settings).unwrap();
        cfg.save_watch_library(false).unwrap();
    }
    let (zip, _) = build_backup_zip(&old.state).unwrap();
    std::fs::remove_dir_all(&old.root).unwrap();

    let new = Hub::new("bk-library-settings-new");
    new.file(ONE, &wav());
    new.state.run_scan_blocking().await.unwrap();
    restore_backup_zip(&new.state, &zip).await.unwrap();
    // The songs it already had were read with the other priority.
    assert_eq!(asked_again(&new), 1);
    {
        let cfg = new.state.config.lock().unwrap();
        assert_eq!(cfg.embedded, settings);
        assert!(!cfg.watch_library);
    }
    assert!(new.state.db.prefers_embedded());
    restore_backup_zip(&new.state, &zip).await.unwrap();
    assert_eq!(asked_again(&new), 1, "nothing changed this time");

    // On a phone there is no switch for these: a computer's must not get there.
    let (phone, _) = Hub::lite("bk-library-settings-lite");
    restore_backup_zip(&phone.state, &zip).await.unwrap();
    let cfg = phone.state.config.lock().unwrap();
    assert_eq!(cfg.embedded, EmbeddedSettings::default());
    assert!(cfg.watch_library);
}
