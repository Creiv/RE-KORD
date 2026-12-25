//! Files renamed or moved outside RE-KORD keep what the hub knows of them.

#[path = "http_support/mod.rs"]
mod support;

use axum::http::{Method, StatusCode};
use rekord_core::db::Db;
use rekord_core::scan::{scan_folders, scan_library, scan_subtree};
use rekord_core::selection::{self, LibrarySelection};
use rekord_core::user_state::{load_user_state, update_user_state};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};
use support::{req, Hub};

/// A silent WAV of `ms` milliseconds: its size follows from its length.
fn wav(ms: u32) -> Vec<u8> {
    let data = ms * 16;
    let mut out = b"RIFF".to_vec();
    out.extend((36 + data).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    out.extend(8000u32.to_le_bytes());
    out.extend(16000u32.to_le_bytes());
    out.extend(b"\x02\0\x10\0data");
    out.extend(data.to_le_bytes());
    out.extend(vec![0u8; data as usize]);
    out
}

fn put(root: &Path, rel: &str, ms: u32) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, wav(ms)).unwrap();
    let old = SystemTime::now() - Duration::from_secs(90_000 + u64::from(ms));
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(old)
        .unwrap();
}

struct Lib {
    base: std::path::PathBuf,
    root: std::path::PathBuf,
    db: Db,
}

impl Lib {
    fn new(tag: &str) -> Self {
        let base =
            std::env::temp_dir().join(format!("rekord-moves-{tag}-{}", uuid::Uuid::new_v4()));
        let root = base.join("music");
        fs::create_dir_all(&root).unwrap();
        let db = Db::open(base.join("test.db")).unwrap();
        Self { base, root, db }
    }

    fn id(&self, rel: &str) -> Option<i64> {
        self.db.track_id_by_rel(rel).unwrap()
    }

    fn favorites(&self) -> Vec<String> {
        self.db.export_favorite_rel_paths("default").unwrap()
    }

    fn love(&self, rel: &str) {
        self.db
            .merge_favorites_by_rel_paths("default", &[rel.to_string()])
            .unwrap();
    }

    fn rename(&self, from: &str, to: &str) {
        let to = self.root.join(to);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::rename(self.root.join(from), to).unwrap();
    }

    fn sql(&self, sql: &str) -> Vec<String> {
        self.db
            .with_conn(|c| {
                let mut stmt = c.prepare(sql)?;
                let rows = stmt.query_map([], |r| {
                    r.get::<_, rusqlite::types::Value>(0).map(|v| match v {
                        rusqlite::types::Value::Text(t) => t,
                        rusqlite::types::Value::Integer(i) => i.to_string(),
                        other => format!("{other:?}"),
                    })
                })?;
                Ok(rows.flatten().collect())
            })
            .unwrap()
    }
}

impl Drop for Lib {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

#[test]
fn a_renamed_album_folder_is_the_same_album() {
    let lib = Lib::new("album");
    put(&lib.root, "ArtA/Albun/01 - One.wav", 1000);
    put(&lib.root, "ArtA/Albun/02 - Two.wav", 2000);
    scan_library(&lib.db, &lib.root).unwrap();
    let (one, two) = (
        lib.id("ArtA/Albun/01 - One.wav").unwrap(),
        lib.id("ArtA/Albun/02 - Two.wav").unwrap(),
    );
    lib.love("ArtA/Albun/01 - One.wav");
    let list = lib.db.create_playlist("default", "Mix").unwrap();
    lib.db.add_to_playlist("default", &list.id, two).unwrap();
    lib.sql("UPDATE albums SET label = 'Typed', added_at = '2020-01-01T00:00:00.000Z'");
    lib.sql("UPDATE tracks SET added_at = '2020-01-01T00:00:00.000Z'");
    let album = lib.sql("SELECT id FROM albums");

    lib.rename("ArtA/Albun", "ArtA/Album");
    let report = scan_library(&lib.db, &lib.root).unwrap();

    assert_eq!((report.moved_tracks, report.removed_tracks), (2, 0));
    assert_eq!(lib.id("ArtA/Album/01 - One.wav"), Some(one));
    assert_eq!(lib.id("ArtA/Album/02 - Two.wav"), Some(two));
    assert_eq!(lib.favorites(), ["ArtA/Album/01 - One.wav"]);
    assert_eq!(
        lib.db.playlist_tracks("default", &list.id).unwrap().len(),
        1
    );
    assert_eq!(
        lib.sql("SELECT id FROM albums"),
        album,
        "one album, the same"
    );
    assert_eq!(lib.sql("SELECT label FROM albums"), ["Typed"]);
    assert_eq!(
        lib.sql("SELECT name FROM albums"),
        ["Album"],
        "new folder name"
    );
    assert_eq!(
        lib.sql("SELECT DISTINCT substr(added_at, 1, 4) FROM tracks UNION SELECT substr(added_at, 1, 4) FROM albums"),
        ["2020"],
        "not new music"
    );
    assert!(lib
        .sql("SELECT file_path FROM tracks")
        .iter()
        .all(|p| Path::new(p).is_file()));
    assert_eq!(lib.db.parked_user_link_counts().unwrap(), (0, 0));

    let again = scan_library(&lib.db, &lib.root).unwrap();
    assert_eq!((again.moved_tracks, again.unchanged), (0, 2));
}

#[test]
fn a_renamed_artist_and_a_renamed_file_follow_too() {
    let lib = Lib::new("artist");
    for (i, rel) in [
        "Atrist/First/01 - Sogn.wav",
        "Atrist/Second/01 - Other.wav",
        "Atrist/loose.wav",
    ]
    .iter()
    .enumerate()
    {
        put(&lib.root, rel, 1000 + 500 * i as u32);
    }
    scan_library(&lib.db, &lib.root).unwrap();
    let song = lib.id("Atrist/First/01 - Sogn.wav").unwrap();
    lib.love("Atrist/First/01 - Sogn.wav");
    lib.love("Atrist/Tracks/loose.wav");

    lib.rename("Atrist", "Artist");
    lib.rename("Artist/First/01 - Sogn.wav", "Artist/First/01 - Song.wav");
    let report = scan_library(&lib.db, &lib.root).unwrap();

    assert_eq!((report.moved_tracks, report.removed_tracks), (3, 0));
    assert_eq!(lib.id("Artist/First/01 - Song.wav"), Some(song));
    assert_eq!(lib.favorites().len(), 2);
    assert_eq!(lib.sql("SELECT name FROM artists"), ["Artist"]);
    assert_eq!(
        lib.sql(&format!("SELECT title FROM tracks WHERE id = {song}")),
        ["Song"],
        "a title taken from the file name follows it"
    );
    assert_eq!(lib.sql("SELECT COUNT(*) FROM albums"), ["3"]);
}

#[test]
fn a_whole_library_moved_one_folder_down_is_not_a_mass_deletion() {
    let lib = Lib::new("nest");
    for i in 0..40u32 {
        put(&lib.root, &format!("Artist {i}/Album/01.wav"), 100 + i);
    }
    scan_library(&lib.db, &lib.root).unwrap();
    lib.love("Artist 7/Album/01.wav");
    for i in 0..40 {
        lib.rename(&format!("Artist {i}/Album"), &format!("Someone {i}/Album"));
    }
    let report = scan_library(&lib.db, &lib.root).unwrap();
    assert_eq!(report.prune_skipped, None);
    assert_eq!((report.moved_tracks, report.removed_tracks), (40, 0));
    assert_eq!(lib.favorites(), ["Someone 7/Album/01.wav"]);
}

/// Picard and beets rewrite the tags while they rename.
#[test]
fn a_file_retagged_and_renamed_is_recognised_by_its_music() {
    let lib = Lib::new("retag");
    put(&lib.root, "ArtA/Albun/01 - One.wav", 1000);
    put(&lib.root, "ArtA/Albun/02 - Two.wav", 2000);
    scan_library(&lib.db, &lib.root).unwrap();
    let one = lib.id("ArtA/Albun/01 - One.wav").unwrap();
    lib.love("ArtA/Albun/01 - One.wav");
    lib.sql("UPDATE tracks SET genre = 'Typed', edited_fields = 4, user_fields = 4");
    let album = lib.sql("SELECT id FROM albums");

    lib.rename("ArtA/Albun", "ArtA/Album");
    for n in ["01 - One.wav", "02 - Two.wav"] {
        let path = lib.root.join("ArtA/Album").join(n);
        let mut bytes = fs::read(&path).unwrap();
        // A chunk of tags after the audio: same music, another size and date.
        bytes.extend(b"LIST\x0c\0\0\0INFOICMT\0\0\0\0");
        let len = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&len.to_le_bytes());
        fs::write(&path, bytes).unwrap();
    }
    let report = scan_library(&lib.db, &lib.root).unwrap();

    assert_eq!((report.moved_tracks, report.removed_tracks), (2, 0));
    assert_eq!(lib.id("ArtA/Album/01 - One.wav"), Some(one));
    assert_eq!(lib.favorites(), ["ArtA/Album/01 - One.wav"]);
    assert_eq!(lib.sql("SELECT DISTINCT genre FROM tracks"), ["Typed"]);
    assert_eq!(lib.sql("SELECT id FROM albums"), album);
    assert_eq!(scan_library(&lib.db, &lib.root).unwrap().unchanged, 2);
}

/// Moving to another disk: the copy is indexed before the original goes.
#[test]
fn a_copy_indexed_before_the_original_goes_takes_over() {
    let lib = Lib::new("copy");
    put(&lib.root, "ArtA/Album/01.wav", 1000);
    scan_library(&lib.db, &lib.root).unwrap();
    lib.love("ArtA/Album/01.wav");
    lib.sql("UPDATE tracks SET added_at = '2020-01-01T00:00:00.000Z'");
    put(&lib.root, "ArtB/Album/01.wav", 1000);
    scan_library(&lib.db, &lib.root).unwrap();
    assert_eq!(lib.sql("SELECT COUNT(*) FROM tracks"), ["2"]);
    assert_eq!(lib.favorites(), ["ArtA/Album/01.wav"], "nothing moved yet");

    fs::remove_dir_all(lib.root.join("ArtA")).unwrap();
    let report = scan_library(&lib.db, &lib.root).unwrap();
    assert_eq!((report.moved_tracks, report.removed_tracks), (1, 0));
    assert_eq!(lib.favorites(), ["ArtB/Album/01.wav"]);
    assert_eq!(lib.sql("SELECT COUNT(*) FROM tracks"), ["1"]);
    assert_eq!(lib.sql("SELECT folder_key FROM albums"), ["ArtB/Album"]);
}

/// The same file in two albums is two tracks: when one goes (a disk that is
/// not mounted today, perhaps) its favorite waits for it.
#[test]
fn an_old_duplicate_does_not_take_over() {
    let lib = Lib::new("duplicate");
    put(&lib.root, "ArtA/Album/01.wav", 1000);
    put(&lib.root, "ArtA/Best Of/01.wav", 1000);
    scan_library(&lib.db, &lib.root).unwrap();
    lib.love("ArtA/Album/01.wav");
    fs::rename(lib.root.join("ArtA/Album"), lib.base.join("away")).unwrap();
    let report = scan_library(&lib.db, &lib.root).unwrap();
    assert_eq!((report.moved_tracks, report.removed_tracks), (0, 1));
    assert!(lib.favorites().iter().all(|f| f == "ArtA/Album/01.wav"));
    fs::rename(lib.base.join("away"), lib.root.join("ArtA/Album")).unwrap();
    scan_library(&lib.db, &lib.root).unwrap();
    assert_eq!(lib.favorites(), ["ArtA/Album/01.wav"]);
    assert_eq!(lib.db.parked_user_link_counts().unwrap(), (0, 0));
}

/// Deleting an album while another one arrives is not a rename.
#[test]
fn different_music_is_never_taken_for_a_rename() {
    let lib = Lib::new("other");
    put(&lib.root, "ArtA/Old/01 - One.wav", 1000);
    put(&lib.root, "Keep/Album/01.wav", 700);
    scan_library(&lib.db, &lib.root).unwrap();
    lib.love("ArtA/Old/01 - One.wav");
    fs::remove_dir_all(lib.root.join("ArtA/Old")).unwrap();
    put(&lib.root, "ArtA/New/01 - Two.wav", 3000);
    let report = scan_library(&lib.db, &lib.root).unwrap();
    assert_eq!((report.moved_tracks, report.removed_tracks), (0, 1));
    assert_eq!(
        lib.db.parked_user_link_counts().unwrap(),
        (1, 0),
        "still parked"
    );
}

/// The folder scan after a download also meets a renamed folder.
#[test]
fn a_folder_scan_finds_the_row_left_elsewhere() {
    let lib = Lib::new("subtree");
    put(&lib.root, "ArtA/Albun/01.wav", 1000);
    put(&lib.root, "ArtA/Other/01.wav", 1500);
    scan_library(&lib.db, &lib.root).unwrap();
    let id = lib.id("ArtA/Albun/01.wav").unwrap();
    lib.love("ArtA/Albun/01.wav");
    lib.rename("ArtA/Albun", "ArtA/Album");
    let report = scan_subtree(&lib.db, &lib.root, "ArtA/Album", &Default::default()).unwrap();
    assert_eq!(report.moved_tracks, 1);
    assert_eq!(lib.id("ArtA/Album/01.wav"), Some(id));
    assert_eq!(lib.favorites(), ["ArtA/Album/01.wav"]);
    assert!(lib.id("ArtA/Other/01.wav").is_some());
}

/// Only the old place was looked at: the rows wait for a scan that sees the
/// new one.
#[test]
fn a_folder_scan_does_not_drop_what_may_have_moved() {
    let lib = Lib::new("subtree-gone");
    put(&lib.root, "ArtA/Old/01.wav", 1000);
    put(&lib.root, "ArtA/Old/02.wav", 1500);
    scan_library(&lib.db, &lib.root).unwrap();
    let id = lib.id("ArtA/Old/01.wav").unwrap();
    lib.love("ArtA/Old/01.wav");
    lib.rename("ArtA/Old/01.wav", "ArtB/New/01.wav");
    let report = scan_subtree(&lib.db, &lib.root, "ArtA/Old", &Default::default()).unwrap();
    assert_eq!((report.missing_tracks, report.removed_tracks), (1, 0));
    let report = scan_library(&lib.db, &lib.root).unwrap();
    assert_eq!((report.moved_tracks, report.removed_tracks), (1, 0));
    assert_eq!(lib.id("ArtB/New/01.wav"), Some(id));
    assert_eq!(lib.favorites(), ["ArtB/New/01.wav"]);
}

/// Both sides of a move between folders, whatever their order.
#[test]
fn a_scan_of_several_folders_sees_moves_between_them() {
    let lib = Lib::new("folders");
    put(&lib.root, "ArtA/One/01.wav", 1000);
    put(&lib.root, "ArtA/One/02.wav", 1200);
    put(&lib.root, "ArtB/Two/01.wav", 1500);
    scan_library(&lib.db, &lib.root).unwrap();
    let ids = ["ArtA/One/01.wav", "ArtB/Two/01.wav"].map(|r| lib.id(r));
    lib.rename("ArtA/One/01.wav", "ArtB/Two/09.wav");
    lib.rename("ArtB/Two/01.wav", "ArtA/One/09.wav");
    let folders = ["ArtB/Two/", "ArtA/One", "ArtA/One/CD1", "ArtA/Nothing"].map(String::from);
    let report = scan_folders(&lib.db, &lib.root, &folders, &Default::default()).unwrap();
    assert_eq!((report.moved_tracks, report.missing_tracks), (2, 0));
    assert_eq!(report.unchanged + report.indexed_tracks, 3);
    assert_eq!(
        ["ArtB/Two/09.wav", "ArtA/One/09.wav"].map(|r| lib.id(r)),
        ids
    );
}

/// Files in the root, and in the artist folder, have an invented path under
/// the artist: a scan of that folder must not take them for lost.
#[test]
fn a_folder_scan_leaves_loose_tracks_alone() {
    let lib = Lib::new("loose");
    put(&lib.root, "flat.wav", 1000);
    put(&lib.root, "Varie/loose.wav", 1200);
    put(&lib.root, "Varie/Tracks/01.wav", 1500);
    scan_library(&lib.db, &lib.root).unwrap();
    let all = lib.sql("SELECT rel_path FROM tracks ORDER BY rel_path");
    assert_eq!(all.len(), 3, "{all:?}");
    put(&lib.root, "Varie/Album/01.wav", 1700);
    for folder in ["Varie/Album", "Varie/Tracks", "Varie"] {
        let report = scan_subtree(&lib.db, &lib.root, folder, &Default::default()).unwrap();
        assert_eq!(report.missing_tracks, 0, "{folder}");
        let now = lib.sql("SELECT rel_path FROM tracks ORDER BY rel_path");
        assert_eq!(now.len(), 4, "{folder}: {now:?}");
    }
    let epoch = lib.db.index_epoch().unwrap();
    let report = scan_subtree(&lib.db, &lib.root, "notes.txt", &Default::default()).unwrap();
    assert_eq!(report.index_epoch, epoch, "nothing to do, nothing to say");
}

#[tokio::test]
async fn play_counts_queue_and_selection_follow_and_clients_hear_of_it() {
    let hub = Hub::new("moves-http");
    let root = hub.root.clone();
    put(&root, "ArtA/Albun/01.wav", 1000);
    put(&root, "ArtB/Album/01.wav", 1500);
    hub.state.run_scan_blocking().await.unwrap();
    let data = hub.data.clone();
    let old = "ArtA/Albun/01.wav";
    let new = "ArtA/Album/01.wav";
    let kid = rekord_core::accounts::create_account(&data, "Kid").unwrap();
    let kid = kid.created_account_id.unwrap();
    for account in ["default", kid.as_str()] {
        update_user_state(&data, account, None, |s| {
            s.play_counts.insert(old.into(), json!(3));
            s.excluded_rel_paths = vec![old.into()];
            s.settings
                .insert("queue".into(), json!({ "relPaths": [old], "relPath": old }));
        })
        .unwrap();
    }
    let chosen = LibrarySelection {
        albums: vec!["ArtA/Albun".into()],
        ..Default::default()
    };
    selection::write_library_selection(&data, &kid, &chosen).unwrap();
    let changes = |query: String| {
        let uri = format!("/api/v1/library/changes{query}");
        hub.send(req(Method::GET, &uri).build())
    };
    let cursor = changes(String::new()).await.json();
    let since = cursor["data"]["revision"].as_str().unwrap().to_string();
    let revision = load_user_state(&data, "default").revision;

    fs::rename(root.join("ArtA/Albun"), root.join("ArtA/Album")).unwrap();
    hub.state.run_scan_blocking().await.unwrap();

    for account in ["default", kid.as_str()] {
        let s = load_user_state(&data, account);
        assert_eq!(json!(s.play_counts), json!({ new: 3 }));
        assert_eq!(s.excluded_rel_paths, [new]);
        assert_eq!(s.settings["queue"]["relPaths"], json!([new]));
    }
    assert!(
        load_user_state(&data, "default").revision > revision,
        "clients pull"
    );
    let sel = selection::read_library_selection(&data, &kid).unwrap();
    assert_eq!(sel.albums, ["ArtA/Album"]);
    assert!(hub.state.db.pending_moves().unwrap().is_empty());

    let since = since.replace(':', "%3A").replace('+', "%2B");
    let res = changes(format!("?since={since}")).await;
    assert_eq!(res.status, StatusCode::OK);
    let delta = res.json();
    let updated: Vec<&Value> = delta["data"]["updated"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| &t["rel_path"])
        .collect();
    assert_eq!(updated, [new]);
    assert_eq!(delta["data"]["removed"], json!([old]));
}

/// Plectr records as the clients keep them, one track played on two levels.
fn records(rel: &str, easy: u32, hard: u32, at: &str) -> Value {
    let best = |score: u32, level: &str| json!({ "score": score, "accuracy": 0.9, "hits": 10, "difficulty": level, "updatedAt": at });
    let top = if easy > hard {
        best(easy, "easy")
    } else {
        best(hard, "hard")
    };
    json!({
        "version": 2, "runs": 3, "resetAt": null,
        "bests": { rel: top },
        "byDifficulty": { rel: { "easy": best(easy, "easy"), "hard": best(hard, "hard") } },
    })
}

async fn moved(hub: &Hub, account: &str, paths: &[&str]) -> Value {
    let uri = format!("/api/v1/library/moved?accountId={account}");
    let body = json!({ "relPaths": paths });
    let res = hub.send(req(Method::POST, &uri).json(body).build()).await;
    assert_eq!(res.status, StatusCode::OK);
    res.json()["data"]["moved"].clone()
}

#[tokio::test]
async fn plectr_records_follow_and_a_client_closed_meanwhile_can_ask() {
    let hub = Hub::new("moves-plectr");
    let root = hub.root.clone();
    let (old, mid, new) = ("ArtA/Albun/01.wav", "ArtA/Album/01.wav", "ArtA/Best/1.wav");
    let other = "ArtB/Album/01.wav";
    put(&root, old, 1000);
    put(&root, other, 1500);
    hub.state.run_scan_blocking().await.unwrap();
    let kid = rekord_core::accounts::create_account(&hub.data, "Kid").unwrap();
    let kid = kid.created_account_id.unwrap();
    let chosen = LibrarySelection {
        artists: vec!["ArtB".into()],
        ..Default::default()
    };
    selection::write_library_selection(&hub.data, &kid, &chosen).unwrap();
    update_user_state(&hub.data, "default", None, |s| {
        s.settings.insert(
            "plectr".into(),
            records(old, 500, 900, "2026-01-01T00:00:00.000Z"),
        );
        // Looks like a path, and is the name of something else.
        s.settings.insert("notes".into(), json!({ old: 1 }));
    })
    .unwrap();
    assert_eq!(
        moved(&hub, "default", &[old]).await,
        json!({}),
        "still there"
    );

    let rename = |from: &str, to: &str| {
        let to = root.join(to);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::rename(root.join(from), to).unwrap();
    };
    rename(old, mid);
    hub.state.run_scan_blocking().await.unwrap();
    let state = load_user_state(&hub.data, "default");
    assert_eq!(
        state.settings["plectr"],
        records(mid, 500, 900, "2026-01-01T00:00:00.000Z")
    );
    assert_eq!(state.settings["notes"], json!({ old: 1 }));
    assert_eq!(
        moved(&hub, "default", &[old, other, "no/such.wav"]).await,
        json!({ old: mid })
    );

    rename(mid, new);
    hub.state.run_scan_blocking().await.unwrap();
    assert_eq!(
        moved(&hub, "default", &[old, mid]).await,
        json!({ old: new, mid: new }),
        "where it is now"
    );
    assert_eq!(
        moved(&hub, &kid, &[old]).await,
        json!({}),
        "not in their library"
    );

    // Another song takes the old name: it is not the one that left.
    put(&root, old, 3000);
    hub.state.run_scan_blocking().await.unwrap();
    assert_eq!(
        moved(&hub, "default", &[old, mid]).await,
        json!({ mid: new })
    );
}
