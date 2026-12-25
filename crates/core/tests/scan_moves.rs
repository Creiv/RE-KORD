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

/// `path = genre`, where the genre is the path every track had at first.
fn owners(lib: &Lib) -> Vec<String> {
    lib.sql("SELECT rel_path || ' = ' || COALESCE(genre, '-') FROM tracks ORDER BY 1")
}

fn own_everything(lib: &Lib) {
    lib.sql("UPDATE tracks SET genre = rel_path, edited_fields = 4, user_fields = 4");
}

/// A tag editor that writes the new number in the tags and in the name: every
/// path has a file it knew, and none has the date or the size of before.
#[test]
fn renumbered_and_retagged_files_take_their_own_along() {
    let lib = Lib::new("retag-renumber");
    for n in 1..=4 {
        put(&lib.root, &format!("A/B/0{n}.wav"), 1000 + 1500 * n);
    }
    scan_library(&lib.db, &lib.root).unwrap();
    own_everything(&lib);
    lib.love("A/B/02.wav");
    // The first goes last, the others one up; the third keeps its tags.
    lib.rename("A/B/01.wav", "A/B/x.wav");
    for n in 2..=4 {
        lib.rename(&format!("A/B/0{n}.wav"), &format!("A/B/0{}.wav", n - 1));
    }
    lib.rename("A/B/x.wav", "A/B/04.wav");
    for n in [1, 3, 4] {
        retag(&lib.root.join(format!("A/B/0{n}.wav")));
    }
    let report = scan_library(&lib.db, &lib.root).unwrap();
    assert_eq!((report.moved_tracks, report.removed_tracks), (4, 0));
    let now = ["01.wav = A/B/02", "02.wav = A/B/03", "03.wav = A/B/04"];
    let mut now: Vec<String> = now.iter().map(|n| format!("A/B/{n}.wav")).collect();
    now.push("A/B/04.wav = A/B/01.wav".into());
    assert_eq!(owners(&lib), now);
    assert_eq!(lib.favorites(), ["A/B/01.wav"]);
    assert_eq!(scan_library(&lib.db, &lib.root).unwrap().unchanged, 4);
}

/// Another file takes the name, as it is, of one that was tagged and renamed.
#[test]
fn a_retagged_file_whose_name_was_taken_is_still_found() {
    let lib = Lib::new("retag-pushed");
    put(&lib.root, "A/B/01.wav", 1000);
    put(&lib.root, "A/B/02.wav", 2500);
    put(&lib.root, "A/B/03.wav", 4000);
    scan_library(&lib.db, &lib.root).unwrap();
    own_everything(&lib);
    lib.rename("A/B/03.wav", "A/B/04 - Last.wav");
    lib.rename("A/B/02.wav", "A/B/03.wav");
    lib.rename("A/B/01.wav", "A/B/02.wav");
    retag(&lib.root.join("A/B/04 - Last.wav"));
    let report = scan_library(&lib.db, &lib.root).unwrap();
    assert_eq!((report.moved_tracks, report.removed_tracks), (3, 0));
    assert_eq!(
        owners(&lib),
        [
            "A/B/02.wav = A/B/01.wav",
            "A/B/03.wav = A/B/02.wav",
            "A/B/04 - Last.wav = A/B/03.wav"
        ]
    );
}

/// A longer version in the place of a track is that track again.
#[test]
fn another_version_takes_the_place_of_a_track() {
    let lib = Lib::new("version");
    put(&lib.root, "A/B/01.wav", 1000);
    put(&lib.root, "A/B/02.wav", 2500);
    scan_library(&lib.db, &lib.root).unwrap();
    own_everything(&lib);
    put(&lib.root, "A/B/01.wav", 7000);
    let report = scan_library(&lib.db, &lib.root).unwrap();
    assert_eq!((report.moved_tracks, report.removed_tracks), (0, 0));
    let same = ["A/B/01.wav = A/B/01.wav", "A/B/02.wav = A/B/02.wav"];
    assert_eq!(owners(&lib), same);
}

/// Parts of a recording cut every so many minutes: the length says nothing.
#[test]
fn files_all_of_a_length_are_not_told_apart_by_it() {
    let lib = Lib::new("parts");
    for n in 1..=3 {
        put(&lib.root, &format!("A/B/0{n}.wav"), 3000);
    }
    scan_library(&lib.db, &lib.root).unwrap();
    own_everything(&lib);
    fs::remove_file(lib.root.join("A/B/02.wav")).unwrap();
    put(&lib.root, "A/B/09.wav", 3000);
    retag(&lib.root.join("A/B/09.wav"));
    let report = scan_library(&lib.db, &lib.root).unwrap();
    assert_eq!((report.moved_tracks, report.removed_tracks), (0, 1));
    assert_eq!(owners(&lib)[2], "A/B/09.wav = -");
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

/// Only the new place was looked at: what else moved is not to be seen from
/// there, and a scan of the library does it all.
#[test]
fn a_folder_scan_leaves_what_came_from_elsewhere_to_the_library() {
    let lib = Lib::new("subtree");
    put(&lib.root, "ArtA/Albun/01.wav", 1000);
    put(&lib.root, "ArtA/Other/01.wav", 1500);
    scan_library(&lib.db, &lib.root).unwrap();
    let id = lib.id("ArtA/Albun/01.wav").unwrap();
    lib.love("ArtA/Albun/01.wav");
    lib.rename("ArtA/Albun", "ArtA/Album");
    let report = scan_subtree(&lib.db, &lib.root, "ArtA/Album", &Default::default()).unwrap();
    assert!(report.left_to_library);
    assert_eq!(lib.id("ArtA/Albun/01.wav"), Some(id));
    let report = scan_library(&lib.db, &lib.root).unwrap();
    assert_eq!((report.moved_tracks, report.left_to_library), (1, false));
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
    assert!(hub.state.db.pending_moves().unwrap().0.is_empty());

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

/// The hub was stopped after a scan had moved the rows and before the accounts
/// followed; nothing changes on disk any more, so no scan would tell them.
#[tokio::test]
async fn accounts_left_behind_follow_when_the_hub_starts() {
    let hub = Hub::new("moves-restart");
    put(&hub.root, "ArtA/Albun/01.wav", 1000);
    scan_library(&hub.state.db, &hub.root).unwrap();
    update_user_state(&hub.data, "default", None, |s| {
        s.play_counts.insert("ArtA/Albun/01.wav".into(), json!(3));
    })
    .unwrap();
    fs::rename(hub.root.join("ArtA/Albun"), hub.root.join("ArtA/Album")).unwrap();
    scan_library(&hub.state.db, &hub.root).unwrap();
    for _ in 0..2 {
        let opts = rekord_core::HubOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            data_dir: hub.data.clone(),
            client_ui_dir: None,
            admin_ui_dir: None,
        };
        rekord_core::prepare_hub_state(&opts, None, None).unwrap();
        let counts = load_user_state(&hub.data, "default").play_counts;
        assert_eq!(json!(counts), json!({ "ArtA/Album/01.wav": 3 }));
    }
}

/// Stopped after the rows had moved, before the files were read: the track is
/// still in its old album, where an account that follows now would look for it.
#[tokio::test]
async fn accounts_wait_for_a_scan_that_was_interrupted() {
    let hub = Hub::new("moves-half");
    put(&hub.root, "ArtA/One/01.wav", 1000);
    put(&hub.root, "ArtA/One/02.wav", 2000);
    scan_library(&hub.state.db, &hub.root).unwrap();
    let kid = kid(
        &hub,
        LibrarySelection {
            include_all: false,
            albums: vec!["ArtA/One".into()],
            ..Default::default()
        },
    );
    fs::create_dir_all(hub.root.join("ArtA/Two")).unwrap();
    fs::rename(
        hub.root.join("ArtA/One/02.wav"),
        hub.root.join("ArtA/Two/02.wav"),
    )
    .unwrap();
    scan_library(&hub.state.db, &hub.root).unwrap();
    hub.state
        .db
        .with_conn(|c| {
            c.execute_batch(
                "UPDATE tracks SET album_id = (SELECT id FROM albums WHERE folder_key = 'ArtA/One');
                 UPDATE files SET mtime = -1 WHERE rel_path = 'ArtA/Two/02.wav';",
            )?;
            Ok(())
        })
        .unwrap();
    hub.state
        .db
        .set_meta("unfinished_scan", "2021-01-01T00:00:00.000Z")
        .unwrap();

    rekord_core::moves::follow_moves(&hub.state.db, &hub.data, Some(&hub.root));
    scan_library(&hub.state.db, &hub.root).unwrap();
    rekord_core::moves::follow_moves(&hub.state.db, &hub.data, Some(&hub.root));
    assert_eq!(
        visible(&hub, &kid).await,
        ["ArtA/One/01.wav", "ArtA/Two/02.wav"]
    );
}

/// Tracks an account sees, by path.
async fn visible(hub: &Hub, account: &str) -> Vec<String> {
    let uri = format!("/api/v1/library/tracks-page?accountId={account}");
    let res = hub.send(req(Method::GET, &uri).build()).await;
    let mut rels: Vec<String> = res.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["rel_path"].as_str().unwrap().to_string())
        .collect();
    rels.sort();
    rels
}

fn kid(hub: &Hub, sel: LibrarySelection) -> String {
    let kid = rekord_core::accounts::create_account(&hub.data, "Kid").unwrap();
    let kid = kid.created_account_id.unwrap();
    selection::write_library_selection(&hub.data, &kid, &sel).unwrap();
    kid
}

#[tokio::test]
async fn two_albums_merged_into_one_show_only_the_chosen_tracks() {
    let hub = Hub::new("moves-merge");
    put(&hub.root, "ArtA/Kids/01.wav", 1000);
    put(&hub.root, "ArtA/Grown/02.wav", 1500);
    hub.state.run_scan_blocking().await.unwrap();
    let kid = kid(
        &hub,
        LibrarySelection {
            albums: vec!["ArtA/Kids".into()],
            ..Default::default()
        },
    );
    assert_eq!(visible(&hub, &kid).await, ["ArtA/Kids/01.wav"]);
    fs::create_dir_all(hub.root.join("ArtA/All")).unwrap();
    for (from, to) in [
        ("Kids/01.wav", "All/01.wav"),
        ("Grown/02.wav", "All/02.wav"),
    ] {
        fs::rename(
            hub.root.join("ArtA").join(from),
            hub.root.join("ArtA").join(to),
        )
        .unwrap();
    }
    fs::remove_dir(hub.root.join("ArtA/Kids")).unwrap();
    fs::remove_dir(hub.root.join("ArtA/Grown")).unwrap();
    hub.state.run_scan_blocking().await.unwrap();
    assert_eq!(visible(&hub, &kid).await, ["ArtA/All/01.wav"]);
}

#[tokio::test]
async fn a_renamed_album_with_new_files_in_it_shows_only_the_old_ones() {
    let hub = Hub::new("moves-extra");
    put(&hub.root, "ArtA/Kids/01.wav", 1000);
    hub.state.run_scan_blocking().await.unwrap();
    let kid = kid(
        &hub,
        LibrarySelection {
            albums: vec!["ArtA/Kids".into()],
            ..Default::default()
        },
    );
    fs::rename(hub.root.join("ArtA/Kids"), hub.root.join("ArtA/All")).unwrap();
    put(&hub.root, "ArtA/All/02.wav", 1500);
    hub.state.run_scan_blocking().await.unwrap();
    assert_eq!(visible(&hub, &kid).await, ["ArtA/All/01.wav"]);
}

#[tokio::test]
async fn an_album_that_takes_the_name_of_the_chosen_one_is_not_chosen() {
    let hub = Hub::new("moves-take");
    put(&hub.root, "ArtA/Best/01 - Kids.wav", 1000);
    put(&hub.root, "ArtA/Other/01 - Grown.wav", 1500);
    hub.state.run_scan_blocking().await.unwrap();
    let kid = kid(
        &hub,
        LibrarySelection {
            albums: vec!["ArtA/Best".into()],
            ..Default::default()
        },
    );
    fs::rename(hub.root.join("ArtA/Best"), hub.root.join("ArtA/Best 1")).unwrap();
    fs::rename(hub.root.join("ArtA/Other"), hub.root.join("ArtA/Best")).unwrap();
    hub.state.run_scan_blocking().await.unwrap();
    assert_eq!(visible(&hub, &kid).await, ["ArtA/Best 1/01 - Kids.wav"]);
}

/// 01 becomes 02 while 02 becomes 03.
#[test]
fn names_that_shift_by_one_stay_with_their_file() {
    let lib = Lib::new("shift");
    put(&lib.root, "A/B/01.wav", 1000);
    put(&lib.root, "A/B/02.wav", 2000);
    scan_library(&lib.db, &lib.root).unwrap();
    let (one, two) = (lib.id("A/B/01.wav"), lib.id("A/B/02.wav"));
    lib.love("A/B/02.wav");
    lib.rename("A/B/02.wav", "A/B/03.wav");
    lib.rename("A/B/01.wav", "A/B/02.wav");
    let report = scan_library(&lib.db, &lib.root).unwrap();
    assert_eq!((lib.id("A/B/02.wav"), lib.id("A/B/03.wav")), (one, two));
    assert_eq!(lib.favorites(), ["A/B/03.wav"]);
    assert_eq!((report.moved_tracks, report.removed_tracks), (2, 0));
}

#[test]
fn two_files_that_swap_names_keep_their_own() {
    let lib = Lib::new("swap");
    put(&lib.root, "A/B/01.wav", 1000);
    put(&lib.root, "A/B/02.wav", 2000);
    scan_library(&lib.db, &lib.root).unwrap();
    let (one, two) = (lib.id("A/B/01.wav"), lib.id("A/B/02.wav"));
    lib.love("A/B/02.wav");
    lib.rename("A/B/02.wav", "A/B/x.wav");
    lib.rename("A/B/01.wav", "A/B/02.wav");
    lib.rename("A/B/x.wav", "A/B/01.wav");
    scan_library(&lib.db, &lib.root).unwrap();
    assert_eq!((lib.id("A/B/02.wav"), lib.id("A/B/01.wav")), (one, two));
    assert_eq!(lib.favorites(), ["A/B/01.wav"]);
}

/// One track deleted together with the rename: still the same album.
#[test]
fn an_album_renamed_with_a_track_less_keeps_its_details() {
    let lib = Lib::new("less");
    put(&lib.root, "A/B/01.wav", 1000);
    put(&lib.root, "A/B/02.wav", 2000);
    scan_library(&lib.db, &lib.root).unwrap();
    lib.sql("UPDATE albums SET label = 'Typed', added_at = '2020-01-01T00:00:00.000Z'");
    let album = lib.sql("SELECT id FROM albums");
    lib.rename("A/B", "A/C");
    fs::remove_file(lib.root.join("A/C/02.wav")).unwrap();
    scan_library(&lib.db, &lib.root).unwrap();
    assert_eq!(lib.sql("SELECT id FROM albums"), album);
    assert_eq!(lib.sql("SELECT label FROM albums"), ["Typed"]);
}

/// Untitled rips are all called alike: not the same song.
#[test]
fn track_01_of_another_album_is_another_track() {
    let lib = Lib::new("untitled");
    put(&lib.root, "Unknown/One/Track 01.wav", 1000);
    put(&lib.root, "Unknown/Keep/Track 09.wav", 9000);
    scan_library(&lib.db, &lib.root).unwrap();
    lib.love("Unknown/One/Track 01.wav");
    fs::remove_dir_all(lib.root.join("Unknown/One")).unwrap();
    put(&lib.root, "Unknown/Two/Track 01.wav", 1700);
    let report = scan_library(&lib.db, &lib.root).unwrap();
    assert_eq!(report.moved_tracks, 0);
    assert_eq!(lib.db.parked_user_link_counts().unwrap(), (1, 0));
}

/// A chunk of tags after the audio: same music, another size and date.
fn retag(path: &Path) {
    let mut bytes = fs::read(path).unwrap();
    bytes.extend(b"LIST\x0c\0\0\0INFOICMT\0\0\0\0");
    let len = (bytes.len() - 8) as u32;
    bytes[4..8].copy_from_slice(&len.to_le_bytes());
    fs::write(path, bytes).unwrap();
}

/// The hub is stopped after the new files were read and before the old rows
/// were dropped: the next scan still knows which are which.
#[test]
fn an_interrupted_scan_is_finished_by_the_next() {
    let lib = Lib::new("interrupted");
    put(&lib.root, "A/B/01 - One.wav", 1000);
    scan_library(&lib.db, &lib.root).unwrap();
    let id = lib.id("A/B/01 - One.wav");
    lib.love("A/B/01 - One.wav");
    lib.sql("UPDATE tracks SET added_at = '2020-01-01T00:00:00.000Z'");
    let away = lib.base.join("one.wav");
    put(&lib.root, "A/C/01 - One.wav", 1000);
    retag(&lib.root.join("A/C/01 - One.wav"));
    scan_library(&lib.db, &lib.root).unwrap();
    lib.db
        .set_meta("unfinished_scan", "2021-01-01T00:00:00.000Z")
        .unwrap();
    fs::rename(lib.root.join("A/B/01 - One.wav"), away).unwrap();

    let report = scan_library(&lib.db, &lib.root).unwrap();
    assert_eq!((report.moved_tracks, report.removed_tracks), (1, 0));
    assert_eq!(lib.id("A/C/01 - One.wav"), id);
    assert_eq!(lib.favorites(), ["A/C/01 - One.wav"]);
    assert_eq!(lib.db.get_meta("unfinished_scan").unwrap(), None);
}

/// Edited in place, with a copy of the original beside it.
#[test]
fn an_edited_file_does_not_move_to_its_backup() {
    let lib = Lib::new("backup");
    put(&lib.root, "A/B/01.wav", 1000);
    scan_library(&lib.db, &lib.root).unwrap();
    let id = lib.id("A/B/01.wav");
    put(&lib.root, "A/B/01 copy.wav", 1000);
    let date = fs::metadata(lib.root.join("A/B/01.wav"))
        .unwrap()
        .modified();
    fs::File::options()
        .write(true)
        .open(lib.root.join("A/B/01 copy.wav"))
        .unwrap()
        .set_modified(date.unwrap())
        .unwrap();
    retag(&lib.root.join("A/B/01.wav"));
    let report = scan_library(&lib.db, &lib.root).unwrap();
    assert_eq!(report.moved_tracks, 0);
    assert_eq!(lib.id("A/B/01.wav"), id);
}

/// Two albums that swap their names, with the same file names inside.
#[test]
fn albums_that_swap_names_keep_their_details() {
    let lib = Lib::new("albums");
    put(&lib.root, "A/One/01.wav", 1000);
    put(&lib.root, "A/Two/01.wav", 2000);
    scan_library(&lib.db, &lib.root).unwrap();
    lib.sql("UPDATE albums SET label = folder_key, user_fields = 0");
    lib.sql("UPDATE tracks SET genre = rel_path, edited_fields = 4, user_fields = 4");
    lib.rename("A/One", "A/x");
    lib.rename("A/Two", "A/One");
    lib.rename("A/x", "A/Two");
    let report = scan_library(&lib.db, &lib.root).unwrap();
    assert_eq!((report.moved_tracks, report.removed_tracks), (2, 0));
    assert_eq!(
        lib.sql("SELECT folder_key || ' was ' || label FROM albums ORDER BY 1"),
        ["A/One was A/Two", "A/Two was A/One"]
    );
    assert_eq!(
        lib.sql("SELECT rel_path || ' was ' || genre FROM tracks ORDER BY 1"),
        [
            "A/One/01.wav was A/Two/01.wav",
            "A/Two/01.wav was A/One/01.wav"
        ]
    );
    assert_eq!(
        lib.sql("SELECT COUNT(*) FROM track_tombstones"),
        ["0"],
        "both paths are still there"
    );
}

/// A disk that is not mounted, behind a link: its tracks have not moved into
/// the folder that was just downloaded.
#[cfg(unix)]
#[test]
fn a_folder_scan_leaves_an_unmounted_disk_alone() {
    let lib = Lib::new("unmounted");
    let disk = lib.base.join("disk");
    put(&lib.base, "disk/Album/01.wav", 1000);
    std::os::unix::fs::symlink(&disk, lib.root.join("ArtA")).unwrap();
    scan_library(&lib.db, &lib.root).unwrap();
    let id = lib.id("ArtA/Album/01.wav");
    assert!(id.is_some());
    fs::rename(&disk, lib.base.join("unplugged")).unwrap();
    put(&lib.root, "ArtB/Album/01.wav", 1000);
    let report = scan_subtree(&lib.db, &lib.root, "ArtB/Album", &Default::default()).unwrap();
    assert_eq!(report.moved_tracks, 0);
    assert_eq!(lib.id("ArtA/Album/01.wav"), id);
}

/// Loose tracks have a path of their own ("Tracks") that is not on the disk.
#[test]
fn loose_tracks_move_in_and_out_of_albums() {
    let lib = Lib::new("loose");
    put(&lib.root, "A/one.wav", 1000);
    put(&lib.root, "A/two.wav", 1500);
    scan_library(&lib.db, &lib.root).unwrap();
    let ids = (lib.id("A/Tracks/one.wav"), lib.id("A/Tracks/two.wav"));
    lib.rename("A/one.wav", "A/Album/01 one.wav");
    let report = scan_library(&lib.db, &lib.root).unwrap();
    assert_eq!((report.moved_tracks, report.removed_tracks), (1, 0));
    assert_eq!(lib.id("A/Album/01 one.wav"), ids.0);
    assert_eq!(lib.id("A/Tracks/two.wav"), ids.1);
    lib.rename("A/Album/01 one.wav", "A/one.wav");
    scan_library(&lib.db, &lib.root).unwrap();
    assert_eq!(lib.id("A/Tracks/one.wav"), ids.0);
    assert!(lib
        .sql("SELECT file_path FROM tracks")
        .iter()
        .all(|p| Path::new(p).is_file()));
}

/// With one album per folder, a renamed album takes its discs with it.
#[test]
fn discs_that_are_albums_follow_a_renamed_folder() {
    let lib = Lib::new("deep");
    let layout = lib.root.join(".kord/library-layout.json");
    fs::create_dir_all(layout.parent().unwrap()).unwrap();
    fs::write(layout, r#"{"deepScan": true}"#).unwrap();
    put(&lib.root, "A/B/01.wav", 1000);
    put(&lib.root, "A/B/CD2/01.wav", 1500);
    scan_library(&lib.db, &lib.root).unwrap();
    lib.sql("UPDATE albums SET label = folder_key");
    assert_eq!(lib.sql("SELECT COUNT(*) FROM albums"), ["2"]);
    lib.rename("A/B", "A/C");
    let report = scan_library(&lib.db, &lib.root).unwrap();
    assert_eq!((report.moved_tracks, report.removed_tracks), (2, 0));
    assert_eq!(
        lib.sql("SELECT folder_key || ' was ' || label FROM albums ORDER BY 1"),
        ["A/C was A/B", "A/C/CD2 was A/B/CD2"]
    );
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

fn typed(hub: &Hub, folder: &str, titles: &[(&str, &str)]) {
    let rows: serde_json::Map<String, Value> = titles
        .iter()
        .map(|(file, title)| {
            let row = json!({ "title": title, "userEdited": ["title"] });
            (file.to_string(), row)
        })
        .collect();
    let file = hub.root.join(folder).join("kord-trackinfo.json");
    fs::write(file, Value::Object(rows).to_string()).unwrap();
}

/// File names and typed titles in the sidecar of a folder.
fn titles(hub: &Hub, folder: &str) -> Value {
    let raw = fs::read(hub.root.join(folder).join("kord-trackinfo.json")).unwrap();
    let rows: serde_json::Map<String, Value> = serde_json::from_slice(&raw).unwrap();
    rows.into_iter()
        .map(|(file, row)| (file, row["title"].clone()))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

fn swap(root: &Path, a: &str, b: &str) {
    fs::rename(root.join(a), root.join("away")).unwrap();
    fs::rename(root.join(b), root.join(a)).unwrap();
    fs::rename(root.join("away"), root.join(b)).unwrap();
}

#[tokio::test]
async fn typed_values_in_the_folder_follow_names_that_go_round() {
    let hub = Hub::new("moves-sidecar-round");
    put(&hub.root, "ArtA/One/01.wav", 1000);
    put(&hub.root, "ArtA/One/02.wav", 2000);
    typed(
        &hub,
        "ArtA/One",
        &[("01.wav", "First"), ("02.wav", "Second")],
    );
    hub.state.run_scan_blocking().await.unwrap();

    swap(&hub.root, "ArtA/One/01.wav", "ArtA/One/02.wav");
    let swapped = json!({ "01.wav": "Second", "02.wav": "First" });
    for _ in 0..2 {
        hub.state.run_scan_blocking().await.unwrap();
        assert_eq!(titles(&hub, "ArtA/One"), swapped, "once");
    }

    // The folder gets another name as well, and takes its sidecar along.
    swap(&hub.root, "ArtA/One/01.wav", "ArtA/One/02.wav");
    fs::rename(hub.root.join("ArtA/One"), hub.root.join("ArtA/Two")).unwrap();
    hub.state.run_scan_blocking().await.unwrap();
    assert_eq!(
        titles(&hub, "ArtA/Two"),
        json!({ "01.wav": "First", "02.wav": "Second" })
    );
}

#[tokio::test]
async fn folders_that_swap_names_keep_their_own_typed_values() {
    let hub = Hub::new("moves-sidecar-swap");
    put(&hub.root, "ArtA/One/01.wav", 1000);
    put(&hub.root, "ArtA/Two/01.wav", 2000);
    typed(&hub, "ArtA/One", &[("01.wav", "First")]);
    typed(&hub, "ArtA/Two", &[("01.wav", "Second")]);
    hub.state.run_scan_blocking().await.unwrap();
    swap(&hub.root, "ArtA/One", "ArtA/Two");
    hub.state.run_scan_blocking().await.unwrap();
    assert_eq!(titles(&hub, "ArtA/One"), json!({ "01.wav": "Second" }));
    assert_eq!(titles(&hub, "ArtA/Two"), json!({ "01.wav": "First" }));
}

/// The accounts can follow with the disk away, what is on the disk cannot.
#[tokio::test]
async fn typed_values_in_the_folder_wait_for_the_disk() {
    let hub = Hub::new("moves-sidecar-away");
    put(&hub.root, "ArtA/One/01.wav", 1000);
    typed(&hub, "ArtA/One", &[("01.wav", "First")]);
    hub.state.run_scan_blocking().await.unwrap();
    fs::rename(
        hub.root.join("ArtA/One/01.wav"),
        hub.root.join("ArtA/One/1.wav"),
    )
    .unwrap();
    scan_library(&hub.state.db, &hub.root).unwrap();
    let follow = |root: &Path| {
        rekord_core::moves::follow_moves(&hub.state.db, &hub.data, Some(root));
    };
    follow(&hub.root.join("not mounted"));
    assert_eq!(titles(&hub, "ArtA/One"), json!({ "01.wav": "First" }));
    follow(&hub.root);
    assert_eq!(titles(&hub, "ArtA/One"), json!({ "1.wav": "First" }));
    assert!(hub.state.db.pending_moves().unwrap().0.is_empty());
}
