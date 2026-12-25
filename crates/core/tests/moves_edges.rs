//! Files that move together with something else: a backup restored before the scan, a
//! scan that is stopped or that runs meanwhile, a disk that is away or that cannot
//! be written, new files in the places of the old ones.

#[path = "http_support/mod.rs"]
mod support;

use rekord_core::backup::{build_backup_zip, restore_backup_zip};
use rekord_core::metadata::{album_info_save, track_info_save, AlbumMetaPatch, TrackMetaPatch};
use rekord_core::moves::follow_moves;
use rekord_core::scan::scan_library;
use rekord_core::selection::{read_library_selection, write_library_selection, LibrarySelection};
use rekord_core::user_state::{load_user_state, update_user_state};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};
use support::Hub;

fn date(path: &Path, back: u64) {
    let old = SystemTime::now() - Duration::from_secs(90_000 + back);
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(old)
        .unwrap();
}

fn put(root: &Path, rel: &str, ms: u32) {
    let data = ms * 16;
    let mut out = b"RIFF".to_vec();
    out.extend((36 + data).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    out.extend(8000u32.to_le_bytes());
    out.extend(16000u32.to_le_bytes());
    out.extend(b"\x02\0\x10\0data");
    out.extend(data.to_le_bytes());
    out.extend(vec![0u8; data as usize]);
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, out).unwrap();
    date(&path, u64::from(ms));
}

/// An MP3 with a title and an artist of its own; `pad`: what a tag editor adds.
fn put_mp3(root: &Path, rel: &str, title: &str, artist: &str, frames: usize, pad: usize) {
    let mut tag = Vec::new();
    for (id, s) in [(b"TIT2", title), (b"TPE1", artist)] {
        tag.extend(id);
        tag.extend(((s.len() + 1) as u32).to_be_bytes());
        tag.extend([0, 0, 3]);
        tag.extend(s.as_bytes());
    }
    tag.extend(vec![0u8; pad]);
    let n = tag.len() as u32;
    let mut out = b"ID3\x04\0\0".to_vec();
    out.extend([21, 14, 7, 0].map(|by| (n >> by) as u8 & 0x7f));
    out.extend(tag);
    for _ in 0..frames {
        out.extend([0xFF, 0xF3, 0x10, 0xC0]);
        out.extend([0u8; 22]);
    }
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, out).unwrap();
    date(&path, (frames + pad) as u64);
}

fn mv(root: &Path, a: &str, b: &str) {
    let to = root.join(b);
    fs::create_dir_all(to.parent().unwrap()).unwrap();
    fs::rename(root.join(a), to).unwrap();
}
fn swap(root: &Path, a: &str, b: &str) {
    mv(root, a, "away");
    mv(root, b, a);
    mv(root, "away", b);
}
async fn scan(hub: &Hub) {
    hub.state.run_scan_blocking().await.unwrap();
}
fn title(hub: &Hub, rel: &str, title: &str) {
    let patch = TrackMetaPatch {
        title: Some(title.into()),
        ..Default::default()
    };
    track_info_save(&hub.root, &hub.state.db, rel, patch, true).unwrap();
}
fn titles_in(db: &rekord_core::db::Db) -> Vec<String> {
    db.with_conn(|c| {
        let mut stmt = c.prepare("SELECT rel_path || ' = ' || title FROM tracks WHERE rel_path NOT LIKE 'Fill%' ORDER BY 1")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.flatten().collect())
    })
    .unwrap()
}
fn titles(hub: &Hub) -> Vec<String> {
    titles_in(&hub.state.db)
}
fn sidecar(root: &Path, folder: &str) -> Value {
    let raw = fs::read(root.join(folder).join("kord-trackinfo.json")).unwrap_or(b"{}".to_vec());
    let rows: serde_json::Map<String, Value> = serde_json::from_slice(&raw).unwrap();
    rows.into_iter()
        .map(|(k, v)| (k, v["title"].clone()))
        .collect::<serde_json::Map<_, _>>()
        .into()
}
fn trigger(hub: &Hub, sql: &str) {
    hub.state
        .db
        .with_conn(|c| Ok(c.execute_batch(sql)?))
        .unwrap();
}

/// Two folders took each other's names, one of them has typed values, and a
/// backup is restored before any scan.
#[tokio::test]
async fn a_restore_after_two_folders_swapped_names() {
    let hub = Hub::new("edge-1");
    put(&hub.root, "ArtA/One/01.wav", 1500);
    put(&hub.root, "ArtA/Two/01.wav", 4000);
    scan(&hub).await;
    title(&hub, "ArtA/One/01.wav", "Typed for One");
    let (zip, _) = build_backup_zip(&hub.state).unwrap();
    swap(&hub.root, "ArtA/One", "ArtA/Two");
    restore_backup_zip(&hub.state, zip).await.unwrap();
    assert_eq!(
        titles(&hub),
        ["ArtA/One/01.wav = 01", "ArtA/Two/01.wav = Typed for One"]
    );
}

/// The files of a folder and its sidecar were put in another one.
#[tokio::test]
async fn a_restore_after_a_folder_was_joined_to_another() {
    let hub = Hub::new("edge-1b");
    put(&hub.root, "ArtA/One/01.wav", 1500);
    put(&hub.root, "ArtA/Two/01.wav", 4000);
    scan(&hub).await;
    title(&hub, "ArtA/One/01.wav", "Typed for One");
    let (zip, _) = build_backup_zip(&hub.state).unwrap();
    mv(&hub.root, "ArtA/One/01.wav", "ArtA/Two/02.wav");
    mv(
        &hub.root,
        "ArtA/One/kord-trackinfo.json",
        "ArtA/Two/kord-trackinfo.json",
    );
    restore_backup_zip(&hub.state, zip).await.unwrap();
    assert_eq!(
        titles(&hub),
        ["ArtA/Two/01.wav = 01", "ArtA/Two/02.wav = Typed for One"]
    );
}

#[tokio::test]
async fn two_folders_that_swapped_names() {
    let hub = Hub::new("edge-1c");
    put(&hub.root, "ArtA/One/01.wav", 1500);
    put(&hub.root, "ArtA/Two/01.wav", 4000);
    scan(&hub).await;
    title(&hub, "ArtA/One/01.wav", "Typed for One");
    swap(&hub.root, "ArtA/One", "ArtA/Two");
    scan(&hub).await;
    assert_eq!(
        titles(&hub),
        ["ArtA/One/01.wav = 01", "ArtA/Two/01.wav = Typed for One"]
    );
}

/// The rows have moved, the files are not read again yet, the hub stops; names
/// change places before the next scan.
#[tokio::test]
async fn names_that_swap_after_a_scan_stopped_half_way() {
    for stopped in [false, true] {
        let hub = Hub::new("edge-2");
        put(&hub.root, "ArtA/One/01.wav", 1500);
        put(&hub.root, "ArtA/One/02.wav", 4000);
        scan(&hub).await;
        title(&hub, "ArtA/One/01.wav", "First");
        title(&hub, "ArtA/One/02.wav", "Second");
        mv(&hub.root, "ArtA/One", "ArtA/Uno");
        if stopped {
            // As a process killed there: nothing after the moves is written.
            trigger(
                &hub,
                "CREATE TRIGGER stop1 BEFORE UPDATE ON files WHEN OLD.mtime < 0 AND NEW.mtime >= 0
                 BEGIN SELECT RAISE(ABORT, 'stop'); END;
                 CREATE TRIGGER stop2 BEFORE UPDATE ON library_meta WHEN NEW.key = 'last_scan_at'
                 BEGIN SELECT RAISE(ABORT, 'stop'); END;",
            );
            assert!(scan_library(&hub.state.db, &hub.root).is_err());
            trigger(&hub, "DROP TRIGGER stop1; DROP TRIGGER stop2;");
        } else {
            scan(&hub).await;
        }
        swap(&hub.root, "ArtA/Uno/01.wav", "ArtA/Uno/02.wav");
        scan(&hub).await;
        assert_eq!(
            titles(&hub),
            ["ArtA/Uno/01.wav = Second", "ArtA/Uno/02.wav = First"],
            "stopped: {stopped}"
        );
    }
}

/// Two files change places and get other tags: the scan is stopped after it has read
/// them, before it has told whose they are.
#[tokio::test]
async fn retagged_files_that_swap_before_a_scan_that_is_stopped() {
    let hub = Hub::new("edge-stop");
    let [one, two] = ["ArtA/One/01.mp3", "ArtA/One/02.mp3"];
    put_mp3(&hub.root, one, "Alpha", "Singer", 60, 0);
    put_mp3(&hub.root, two, "Beta", "Singer", 200, 0);
    scan(&hub).await;
    title(&hub, one, "First");
    title(&hub, two, "Second");
    put_mp3(&hub.root, one, "New Beta", "Singer", 200, 40);
    put_mp3(&hub.root, two, "New Alpha", "Singer", 60, 40);
    trigger(
        &hub,
        "CREATE TRIGGER stop BEFORE INSERT ON library_meta WHEN NEW.key = 'pending_moves'
         BEGIN SELECT RAISE(ABORT, 'stop'); END;",
    );
    assert!(scan_library(&hub.state.db, &hub.root).is_err());
    trigger(&hub, "DROP TRIGGER stop;");
    scan(&hub).await;
    let now = ["ArtA/One/01.mp3 = Second", "ArtA/One/02.mp3 = First"];
    assert_eq!(titles(&hub), now);
}

/// `renamed`: the folder has another name, which this scan finds out.
async fn swap_while_scanning(second_ms: u32, renamed: bool) -> (Vec<String>, Vec<String>) {
    let hub = Hub::new("edge-3");
    for i in 0..500 {
        put(&hub.root, &format!("Fill/Album {i:03}/01.wav"), 1000);
    }
    put(&hub.root, "Zed/One/01.wav", 1500);
    put(&hub.root, "Zed/One/02.wav", second_ms);
    scan(&hub).await;
    title(&hub, "Zed/One/01.wav", "First");
    title(&hub, "Zed/One/02.wav", "Second");
    if renamed {
        mv(&hub.root, "Zed/One", "Zed/Uno");
    }
    let folder = if renamed { "Zed/Uno" } else { "Zed/One" };
    // The disk was listed when a scan notes that it begins to write, or that
    // files have moved.
    let key = if renamed {
        "pending_moves"
    } else {
        "unfinished_scan"
    };
    let (db, root) = (hub.state.db.clone(), hub.root.clone());
    let editor = std::thread::spawn(move || {
        while db.get_meta(key).unwrap().is_none() {
            std::thread::sleep(Duration::from_micros(200));
        }
        swap(
            &root,
            &format!("{folder}/01.wav"),
            &format!("{folder}/02.wav"),
        );
        db.get_meta("unfinished_scan").unwrap().is_some()
    });
    scan(&hub).await;
    assert!(editor.join().unwrap(), "the scan was over before");
    scan(&hub).await;
    let right = [
        format!("{folder}/01.wav = Second"),
        format!("{folder}/02.wav = First"),
    ];
    (titles(&hub), right.to_vec())
}

#[tokio::test(flavor = "multi_thread")]
async fn names_that_swap_while_a_scan_runs() {
    let (is, right) = swap_while_scanning(4000, false).await;
    assert_eq!(is, right);
}

#[tokio::test(flavor = "multi_thread")]
async fn names_that_swap_while_a_scan_runs_with_like_lengths() {
    let (is, right) = swap_while_scanning(2200, false).await;
    assert_eq!(is, right);
}

#[tokio::test(flavor = "multi_thread")]
async fn names_that_swap_in_a_renamed_folder_while_a_scan_runs() {
    let (is, right) = swap_while_scanning(4000, true).await;
    assert_eq!(is, right);
}

/// Stopped after the account's file was written, before that was noted.
#[tokio::test]
async fn an_account_follows_a_round_once() {
    let hub = Hub::new("edge-4");
    put(&hub.root, "ArtA/One/01.wav", 1500);
    put(&hub.root, "ArtA/One/02.wav", 4000);
    scan(&hub).await;
    update_user_state(&hub.data, "default", None, |s| {
        s.play_counts.insert("ArtA/One/01.wav".into(), json!(1));
        s.play_counts.insert("ArtA/One/02.wav".into(), json!(20));
    })
    .unwrap();
    swap(&hub.root, "ArtA/One/01.wav", "ArtA/One/02.wav");
    scan_library(&hub.state.db, &hub.root).unwrap();
    let db = &hub.state.db;
    let rounds = db.get_meta("pending_moves").unwrap().unwrap();
    follow_moves(db, &hub.data, Some(&hub.root));
    let right = json!({ "ArtA/One/01.wav": 20, "ArtA/One/02.wav": 1 });
    assert_eq!(
        json!(load_user_state(&hub.data, "default").play_counts),
        right
    );
    // What was on record at that moment.
    db.set_meta("pending_moves", &rounds).unwrap();
    db.set_meta(
        "pending_moves_followed",
        r#"{"/sidecars":1,"/accounts":1,"default":0}"#,
    )
    .unwrap();
    follow_moves(db, &hub.data, None);
    assert_eq!(
        json!(load_user_state(&hub.data, "default").play_counts),
        right,
        "twice"
    );
}

#[tokio::test]
async fn a_retagged_file_pushed_out_goes_to_another_artist() {
    for (to, retagged) in [("ArtB", false), ("ArtA", true), ("ArtB", true)] {
        let hub = Hub::new("edge-5");
        let (here, there) = ("ArtA/Hits".to_string(), format!("{to}/More"));
        put_mp3(
            &hub.root,
            &format!("{here}/01.mp3"),
            "Alpha",
            "Singer",
            60,
            0,
        );
        put_mp3(
            &hub.root,
            &format!("{there}/01.mp3"),
            "Beta",
            "Other",
            200,
            0,
        );
        scan(&hub).await;
        let patch = TrackMetaPatch {
            genre: Some("Typed".into()),
            ..Default::default()
        };
        track_info_save(
            &hub.root,
            &hub.state.db,
            &format!("{here}/01.mp3"),
            patch,
            true,
        )
        .unwrap();
        hub.state
            .db
            .merge_favorites_by_rel_paths("default", &[format!("{here}/01.mp3")])
            .unwrap();
        if retagged {
            // Something else in the tags: title and artist are the same.
            put_mp3(
                &hub.root,
                &format!("{here}/01.mp3"),
                "Alpha",
                "Singer",
                60,
                40,
            );
        }
        swap(&hub.root, &here, &there);
        scan(&hub).await;
        assert_eq!(
            hub.state.db.export_favorite_rel_paths("default").unwrap(),
            [format!("{there}/01.mp3")],
            "to {to}, retagged {retagged}"
        );
    }
}

/// All the files of A go into B, which keeps its own; half of C goes where A was.
#[tokio::test]
async fn an_album_joined_to_another_leaves_its_folder_to_a_third() {
    let hub = Hub::new("edge-6");
    for (i, rel) in [
        "ArtA/A/01.wav",
        "ArtA/A/02.wav",
        "ArtA/B/01.wav",
        "ArtA/C/01.wav",
        "ArtA/C/02.wav",
    ]
    .iter()
    .enumerate()
    {
        put(&hub.root, rel, 1500 + 2500 * i as u32);
    }
    scan(&hub).await;
    let patch = AlbumMetaPatch {
        title: Some("Typed for A".into()),
        ..Default::default()
    };
    album_info_save(&hub.root, &hub.state.db, "ArtA/A", patch).unwrap();
    mv(&hub.root, "ArtA/A/01.wav", "ArtA/B/11.wav");
    mv(&hub.root, "ArtA/A/02.wav", "ArtA/B/12.wav");
    mv(&hub.root, "ArtA/C/02.wav", "ArtA/A/02.wav");
    scan(&hub).await;
    let names: Vec<String> = hub
        .state
        .db
        .list_albums()
        .unwrap()
        .into_iter()
        .map(|a| format!("{} = {}", a.folder_key, a.name))
        .collect();
    assert!(
        !names.contains(&"ArtA/A = Typed for A".to_string()),
        "{names:?}"
    );
}

/// One of the two files of an album goes into another, the other one gets other tags
/// and another name: it is found after the first, and the album is still that one.
#[tokio::test]
async fn an_album_with_a_retagged_file_left_in_it() {
    for more in 1..=3 {
        let hub = Hub::new("edge-left");
        for i in 1..=more {
            put(&hub.root, &format!("ArtA/A/0{i}.wav"), 1000 * i);
        }
        put_mp3(&hub.root, "ArtA/A/09 Duna.mp3", "Duna", "Singer", 60, 0);
        put(&hub.root, "ArtA/B/01.wav", 9000);
        scan(&hub).await;
        let patch = AlbumMetaPatch {
            title: Some("Typed for A".into()),
            ..Default::default()
        };
        album_info_save(&hub.root, &hub.state.db, "ArtA/A", patch).unwrap();
        for i in 1..=more {
            let to = format!("ArtA/B/1{i}.wav");
            mv(&hub.root, &format!("ArtA/A/0{i}.wav"), &to);
        }
        fs::remove_file(hub.root.join("ArtA/A/09 Duna.mp3")).unwrap();
        put_mp3(&hub.root, "ArtA/A/05 Duna.mp3", "Duna", "Singer", 60, 40);
        scan(&hub).await;
        let albums = hub.state.db.list_albums().unwrap().into_iter();
        let mut now: Vec<String> = albums
            .map(|a| format!("{} = {}", a.folder_key, a.name))
            .collect();
        now.sort();
        assert_eq!(now, ["ArtA/A = Typed for A", "ArtA/B = B"], "{more}");
    }
}

/// The hub is stopped right after a scan, and starts without one of the two disks.
/// Few tracks are taken out of the catalog when they are not there: what was typed
/// for them is then only in the sidecar, by the names of before: it is not read for
/// another song, nor erased.
#[tokio::test]
async fn the_sidecars_of_one_of_two_disks_wait_for_it() {
    for others in [0, 25] {
        let hub = Hub::new("two-disks");
        // ArtB is a mount point: an empty folder without its disk.
        let (disk, away) = (hub.root.join("ArtB"), hub.base.join("unplugged"));
        for (i, folder) in ["ArtA/One", "ArtB/One"].iter().enumerate() {
            put(
                &hub.root,
                &format!("{folder}/01.wav"),
                1500 + 5000 * i as u32,
            );
            put(
                &hub.root,
                &format!("{folder}/02.wav"),
                4000 + 5000 * i as u32,
            );
        }
        for i in 0..others {
            put(&hub.root, &format!("ArtB/Fill/{i:02}.wav"), 1000);
        }
        scan(&hub).await;
        title(&hub, "ArtB/One/01.wav", "First");
        title(&hub, "ArtB/One/02.wav", "Second");
        swap(&hub.root, "ArtA/One/01.wav", "ArtA/One/02.wav");
        swap(&hub.root, "ArtB/One/01.wav", "ArtB/One/02.wav");
        scan_library(&hub.state.db, &hub.root).unwrap();
        fs::rename(&disk, &away).unwrap();
        fs::create_dir(&disk).unwrap();
        scan(&hub).await;
        fs::remove_dir(&disk).unwrap();
        fs::rename(&away, &disk).unwrap();
        scan(&hub).await;
        let mut now = titles(&hub);
        now.retain(|t| t.starts_with("ArtB/One"));
        if others == 0 {
            assert_eq!(now, ["ArtB/One/01.wav = 01", "ArtB/One/02.wav = 02"]);
            assert_eq!(
                sidecar(&hub.root, "ArtB/One"),
                json!({ "01.wav": "First", "02.wav": "Second" })
            );
        } else {
            assert_eq!(now, ["ArtB/One/01.wav = Second", "ArtB/One/02.wav = First"]);
            assert_eq!(
                sidecar(&hub.root, "ArtB/One"),
                json!({ "01.wav": "Second", "02.wav": "First" })
            );
        }
        // It is read by name again.
        title(&hub, "ArtB/One/01.wav", "Later");
        scan(&hub).await;
        assert!(titles(&hub).contains(&"ArtB/One/01.wav = Later".to_string()));
        let behind = hub.state.db.get_meta("sidecars_behind").unwrap();
        assert!(behind.is_none_or(|behind| behind == "[]"));
    }
}

#[tokio::test]
async fn new_files_in_the_folder_of_an_album_that_moved_tagged_again() {
    for (names, retagged) in [("0", 0), ("1", 0), ("0", 3), ("1", 3), ("1", 2)] {
        let hub = Hub::new("edge-8");
        for i in 1..=3 {
            put_mp3(
                &hub.root,
                &format!("ArtA/One/0{i}.mp3"),
                &format!("Song {i}"),
                "Singer",
                60 * i,
                0,
            );
        }
        scan(&hub).await;
        let patch = AlbumMetaPatch {
            title: Some("Typed for One".into()),
            ..Default::default()
        };
        album_info_save(&hub.root, &hub.state.db, "ArtA/One", patch).unwrap();
        mv(&hub.root, "ArtA/One", "ArtA/Uno");
        for i in 1..=retagged {
            put_mp3(
                &hub.root,
                &format!("ArtA/Uno/0{i}.mp3"),
                &format!("Song {i}"),
                "Singer",
                60 * i,
                40,
            );
        }
        for i in 1..=2 {
            put_mp3(
                &hub.root,
                &format!("ArtA/One/{names}{i}.mp3"),
                &format!("New {i}"),
                "Singer",
                60 * i + 300,
                0,
            );
        }
        scan(&hub).await;
        let albums = hub.state.db.list_albums().unwrap().into_iter();
        let mut now: Vec<String> = albums
            .map(|a| format!("{} = {}", a.folder_key, a.name))
            .collect();
        now.sort();
        assert_eq!(
            now,
            ["ArtA/One = One", "ArtA/Uno = Typed for One"],
            "names {names}, retagged {retagged}"
        );
    }
}

#[tokio::test]
async fn an_album_joined_to_another_and_its_folder_taken() {
    for (two_scans, all) in [(true, false), (true, true), (false, true), (false, false)] {
        let hub = Hub::new("edge-6b");
        for (i, rel) in [
            "ArtA/A/01.wav",
            "ArtA/A/02.wav",
            "ArtA/B/01.wav",
            "ArtA/C/01.wav",
            "ArtA/C/02.wav",
        ]
        .iter()
        .enumerate()
        {
            put(&hub.root, rel, 1500 + 2500 * i as u32);
        }
        scan(&hub).await;
        let patch = AlbumMetaPatch {
            title: Some("Typed for A".into()),
            ..Default::default()
        };
        album_info_save(&hub.root, &hub.state.db, "ArtA/A", patch).unwrap();
        mv(&hub.root, "ArtA/A/01.wav", "ArtA/B/11.wav");
        mv(&hub.root, "ArtA/A/02.wav", "ArtA/B/12.wav");
        if two_scans {
            scan(&hub).await;
        }
        mv(&hub.root, "ArtA/C/02.wav", "ArtA/A/02.wav");
        if all {
            mv(&hub.root, "ArtA/C/01.wav", "ArtA/A/01.wav");
        }
        scan(&hub).await;
        let albums = hub.state.db.list_albums().unwrap().into_iter();
        let now: Vec<String> = albums
            .map(|a| format!("{} = {}", a.folder_key, a.name))
            .collect();
        let of_a = now.iter().any(|a| a.ends_with("Typed for A"));
        assert!(!of_a, "two scans {two_scans}, all {all}: {now:?}");
    }
}

/// The sidecars were written before (or by another hub), the folder is mounted
/// read-only (`:ro` in docker-compose.yml), the files are renumbered elsewhere.
#[cfg(unix)]
#[tokio::test]
async fn a_sidecar_that_cannot_be_written_gives_nothing_to_other_tracks() {
    use std::os::unix::fs::PermissionsExt;
    let mut wrong = Vec::new();
    for case in [
        "deleted and renumbered",
        "swapped",
        "a new one in its place",
    ] {
        for writable in [true, false] {
            let hub = Hub::new("edge-9");
            put(&hub.root, "ArtA/One/01.wav", 1500);
            put(&hub.root, "ArtA/One/02.wav", 4000);
            fs::write(
                hub.root.join("ArtA/One/kord-trackinfo.json"),
                json!({"01.wav": {"title": "First", "userEdited": ["title"]}}).to_string(),
            )
            .unwrap();
            scan(&hub).await;
            assert_eq!(
                titles(&hub),
                ["ArtA/One/01.wav = First", "ArtA/One/02.wav = 02"]
            );
            let right = match case {
                "swapped" => {
                    swap(&hub.root, "ArtA/One/01.wav", "ArtA/One/02.wav");
                    vec!["ArtA/One/01.wav = 01", "ArtA/One/02.wav = First"]
                }
                "deleted and renumbered" => {
                    fs::remove_file(hub.root.join("ArtA/One/01.wav")).unwrap();
                    mv(&hub.root, "ArtA/One/02.wav", "ArtA/One/01.wav");
                    vec!["ArtA/One/01.wav = 01"]
                }
                _ => {
                    mv(&hub.root, "ArtA/One/01.wav", "ArtA/One/03.wav");
                    put(&hub.root, "ArtA/One/01.wav", 6000);
                    vec![
                        "ArtA/One/01.wav = 01",
                        "ArtA/One/02.wav = 02",
                        "ArtA/One/03.wav = First",
                    ]
                }
            };
            let one = hub.root.join("ArtA/One");
            let allow = |mode| fs::set_permissions(&one, fs::Permissions::from_mode(mode)).unwrap();
            if !writable {
                allow(0o555);
            }
            scan(&hub).await;
            scan(&hub).await;
            allow(0o755);
            if titles(&hub) != right {
                wrong.push(format!("{case}, writable {writable}: {:?}", titles(&hub)));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A backup of such a folder says what the hub knows, not what it could not write.
#[cfg(unix)]
#[tokio::test]
async fn a_backup_of_a_folder_that_cannot_be_written_has_the_names_of_now() {
    use std::os::unix::fs::PermissionsExt;
    let hub = Hub::new("edge-backup");
    put(&hub.root, "ArtA/One/01.wav", 1500);
    put(&hub.root, "ArtA/One/02.wav", 4000);
    scan(&hub).await;
    title(&hub, "ArtA/One/01.wav", "First");
    swap(&hub.root, "ArtA/One/01.wav", "ArtA/One/02.wav");
    let one = hub.root.join("ArtA/One");
    let allow = |mode| fs::set_permissions(&one, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o555);
    scan(&hub).await;
    let (zip, _) = build_backup_zip(&hub.state).unwrap();
    allow(0o755);
    assert_eq!(sidecar(&hub.root, "ArtA/One"), json!({ "01.wav": "First" }));
    let other = Hub::new("edge-restored");
    restore_backup_zip(&other.state, zip).await.unwrap();
    assert_eq!(sidecar(&hub.root, "ArtA/One"), json!({ "02.wav": "First" }));
    let now = ["ArtA/One/01.wav = 01", "ArtA/One/02.wav = First"];
    assert_eq!(titles(&other), now);
}

/// The same when another album has taken the name, and gets a new file as well.
#[tokio::test]
async fn an_album_tagged_again_whose_name_another_took_and_a_new_file() {
    let mut wrong = Vec::new();
    for retagged in [0, 2, 4, 5] {
        for new_file in [false, true] {
            let hub = Hub::new("edge-8b");
            for i in 1..=5 {
                put_mp3(
                    &hub.root,
                    &format!("ArtA/One/0{i}.mp3"),
                    &format!("Song {i}"),
                    "Singer",
                    60 * i,
                    0,
                );
            }
            for i in 1..=2 {
                put_mp3(
                    &hub.root,
                    &format!("ArtB/Two/0{i}.mp3"),
                    &format!("Other {i}"),
                    "Other",
                    60 * i + 400,
                    0,
                );
            }
            scan(&hub).await;
            for (folder, name) in [("ArtA/One", "Typed for One"), ("ArtB/Two", "Typed for Two")] {
                let patch = AlbumMetaPatch {
                    title: Some(name.into()),
                    ..Default::default()
                };
                album_info_save(&hub.root, &hub.state.db, folder, patch).unwrap();
            }
            mv(&hub.root, "ArtA/One", "ArtA/Uno");
            mv(&hub.root, "ArtB/Two", "ArtA/One");
            for i in 6 - retagged..=5 {
                put_mp3(
                    &hub.root,
                    &format!("ArtA/Uno/0{i}.mp3"),
                    &format!("Song {i}"),
                    "Singer",
                    60 * i,
                    40,
                );
            }
            if new_file {
                put_mp3(&hub.root, "ArtA/One/19.mp3", "New", "Other", 900, 0);
            }
            scan(&hub).await;
            let albums = hub.state.db.list_albums().unwrap().into_iter();
            let mut now: Vec<String> = albums
                .map(|a| format!("{} = {}", a.folder_key, a.name))
                .collect();
            now.sort();
            if now != ["ArtA/One = Typed for Two", "ArtA/Uno = Typed for One"] {
                wrong.push(format!("retagged {retagged}, new file {new_file}: {now:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Other title, other name, never the same file: only the album and the length
/// to the millisecond are the same.
#[tokio::test]
async fn a_new_track_as_long_as_the_deleted_one_is_not_it() {
    let mut wrong = Vec::new();
    for folder in ["ArtA/One", "ArtA/Bonus"] {
        for (what, length) in [("as long", 300), ("longer", 340)] {
            let hub = Hub::new("edge-10");
            for i in 1..=5 {
                put_mp3(
                    &hub.root,
                    &format!("ArtA/One/0{i}.mp3"),
                    &format!("Song {i}"),
                    "Singer",
                    60 * i,
                    0,
                );
            }
            scan(&hub).await;
            title(&hub, "ArtA/One/05.mp3", "Typed for Song 5");
            fs::remove_file(hub.root.join("ArtA/One/05.mp3")).unwrap();
            put_mp3(
                &hub.root,
                &format!("{folder}/09 - Another.mp3"),
                "Another",
                "Singer",
                length,
                500,
            );
            scan(&hub).await;
            if let Some(t) = titles(&hub).iter().find(|t| t.contains("Typed")) {
                wrong.push(format!("{folder}, {what}: {t}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// One file of an album is tagged again and put in a folder of its own, and the
/// folder of the others gets another name, or changes it with another one: the album
/// is where the others are, and who had chosen it still sees all of them.
#[tokio::test]
async fn an_album_renamed_and_one_retagged_file_gone_elsewhere() {
    for swapped in [false, true] {
        let hub = Hub::new("edge-split");
        let rel = |folder: &str, n: usize| format!("{folder}/0{n}.mp3");
        for n in 1..=4 {
            let title = format!("Song {n}");
            put_mp3(
                &hub.root,
                &rel("ArtA/One", n),
                &title,
                "ArtA",
                40 + n * 9,
                0,
            );
        }
        put(&hub.root, "ArtA/Two/01.wav", 2500);
        scan(&hub).await;
        let patch = AlbumMetaPatch {
            title: Some("Typed for One".into()),
            ..Default::default()
        };
        album_info_save(&hub.root, &hub.state.db, "ArtA/One", patch).unwrap();
        let kid = rekord_core::accounts::create_account(&hub.data, "Kid").unwrap();
        let kid = kid.created_account_id.unwrap();
        let chosen = LibrarySelection {
            include_all: false,
            albums: vec!["ArtA/One".into()],
            ..Default::default()
        };
        write_library_selection(&hub.data, &kid, &chosen).unwrap();

        fs::remove_file(hub.root.join("ArtA/One/04.mp3")).unwrap();
        put_mp3(
            &hub.root,
            "ArtA/Six/02.mp3",
            "Song 4",
            "ArtA",
            40 + 4 * 9,
            300,
        );
        let mut albums = vec!["ArtA/Six = Six".to_string()];
        if swapped {
            swap(&hub.root, "ArtA/One", "ArtA/Two");
            albums.insert(0, "ArtA/One = One".into());
            albums.push("ArtA/Two = Typed for One".into());
        } else {
            mv(&hub.root, "ArtA/One", "ArtA/Ten");
            albums.push("ArtA/Ten = Typed for One".into());
            albums.push("ArtA/Two = Two".into());
        }
        scan(&hub).await;
        let now = hub.state.db.list_albums().unwrap().into_iter();
        let mut now: Vec<String> = now
            .map(|a| format!("{} = {}", a.folder_key, a.name))
            .collect();
        now.sort();
        assert_eq!(now, albums);
        let mut sel = read_library_selection(&hub.data, &kid).unwrap();
        sel.albums.sort();
        let home = if swapped { "ArtA/Two" } else { "ArtA/Ten" };
        assert_eq!(
            (sel.albums, sel.tracks),
            (vec!["ArtA/Six".into(), home.into()], vec![])
        );
    }
}
