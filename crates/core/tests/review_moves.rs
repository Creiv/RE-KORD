//! TEMPORARY: defects found reviewing merge 6eddc23. Each asserts what is right,
//! so a failure is a proven defect.

#[path = "http_support/mod.rs"]
mod support;

use rekord_core::scan::scan_library;
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};
use support::Hub;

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

fn typed(root: &Path, folder: &str, titles: &[(&str, &str)]) {
    let rows: serde_json::Map<String, Value> = titles
        .iter()
        .map(|(file, title)| {
            let row = json!({ "title": title, "userEdited": ["title"] });
            (file.to_string(), row)
        })
        .collect();
    fs::write(
        root.join(folder).join("kord-trackinfo.json"),
        Value::Object(rows).to_string(),
    )
    .unwrap();
}

fn titles(root: &Path, folder: &str) -> Value {
    let raw = fs::read(root.join(folder).join("kord-trackinfo.json")).unwrap_or(b"{}".to_vec());
    let rows: serde_json::Map<String, Value> = serde_json::from_slice(&raw).unwrap();
    rows.into_iter()
        .map(|(file, row)| (file, row["title"].clone()))
        .collect::<serde_json::Map<_, _>>()
        .into()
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

/// `rel_path = title` of the whole catalog.
fn catalog(hub: &Hub) -> Vec<String> {
    hub.state
        .db
        .with_conn(|c| {
            let mut stmt = c.prepare("SELECT rel_path || ' = ' || title FROM tracks ORDER BY 1")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            Ok(rows.flatten().collect())
        })
        .unwrap()
}

async fn scan(hub: &Hub) {
    hub.state.run_scan_blocking().await.unwrap();
}

/// Two discs, each in a folder of its own, put together in the first one as
/// 1-01, 2-01 (Picard, beets).
#[tokio::test]
async fn r1_two_discs_joined_with_new_names() {
    for i in 0..6 {
        let hub = Hub::new(&format!("r1-{i}"));
        // The folder that stays comes first or last in the alphabet.
        let (keep, other) = if i % 2 == 0 {
            ("ArtA/Live", "ArtA/Live CD2")
        } else {
            ("ArtA/Live", "ArtA/Best CD2")
        };
        put(&hub.root, &format!("{keep}/01.wav"), 1000);
        put(&hub.root, &format!("{other}/01.wav"), 2000);
        typed(&hub.root, keep, &[("01.wav", "Disc one")]);
        typed(&hub.root, other, &[("01.wav", "Disc two")]);
        scan(&hub).await;
        mv(&hub.root, &format!("{keep}/01.wav"), &format!("{keep}/1-01.wav"));
        mv(&hub.root, &format!("{other}/01.wav"), &format!("{keep}/2-01.wav"));
        scan(&hub).await;
        assert_eq!(
            titles(&hub.root, keep),
            json!({ "1-01.wav": "Disc one", "2-01.wav": "Disc two" }),
            "round {i}"
        );
    }
}

/// Only the disc that stays has something typed.
#[tokio::test]
async fn r1b_two_discs_joined_only_one_typed() {
    for i in 0..8 {
        let hub = Hub::new(&format!("r1b-{i}"));
        put(&hub.root, "ArtA/Live/01.wav", 1000);
        put(&hub.root, "ArtA/Live CD2/01.wav", 2000);
        typed(&hub.root, "ArtA/Live", &[("01.wav", "Disc one")]);
        scan(&hub).await;
        mv(&hub.root, "ArtA/Live/01.wav", "ArtA/Live/1-01.wav");
        mv(&hub.root, "ArtA/Live CD2/01.wav", "ArtA/Live/2-01.wav");
        scan(&hub).await;
        assert_eq!(
            (titles(&hub.root, "ArtA/Live"), catalog(&hub)),
            (
                json!({ "1-01.wav": "Disc one" }),
                vec![
                    "ArtA/Live/1-01.wav = Disc one".to_string(),
                    "ArtA/Live/2-01.wav = 2-01".to_string()
                ]
            ),
            "round {i}"
        );
    }
}

/// Two files (not their folders) change places between two albums.
#[tokio::test]
async fn r2_files_swapped_between_albums() {
    let hub = Hub::new("r2");
    for (folder, n) in [("ArtA/One", 0), ("ArtA/Two", 10)] {
        put(&hub.root, &format!("{folder}/01.wav"), 1000 + n);
        put(&hub.root, &format!("{folder}/02.wav"), 2000 + n);
    }
    typed(&hub.root, "ArtA/One", &[("01.wav", "First of One")]);
    scan(&hub).await;
    swap(&hub.root, "ArtA/One/01.wav", "ArtA/Two/01.wav");
    scan(&hub).await;
    println!("{:#?}", catalog(&hub));
    assert_eq!(titles(&hub.root, "ArtA/Two"), json!({ "01.wav": "First of One" }));
    assert_eq!(titles(&hub.root, "ArtA/One"), json!({}));
}

/// The catalog after the same: the wrong row is read right away.
#[tokio::test]
async fn r2b_files_swapped_between_albums_catalog() {
    let hub = Hub::new("r2b");
    for (folder, n) in [("ArtA/One", 0), ("ArtA/Two", 10)] {
        put(&hub.root, &format!("{folder}/01.wav"), 1000 + n);
        put(&hub.root, &format!("{folder}/02.wav"), 2000 + n);
    }
    typed(&hub.root, "ArtA/One", &[("01.wav", "First of One")]);
    scan(&hub).await;
    swap(&hub.root, "ArtA/One/01.wav", "ArtA/Two/01.wav");
    scan(&hub).await;
    let now = catalog(&hub);
    assert!(now.contains(&"ArtA/Two/01.wav = First of One".to_string()), "{now:#?}");
    assert!(!now.contains(&"ArtA/One/01.wav = First of One".to_string()), "{now:#?}");
}

/// A file goes to the place another one leaves for a third album.
#[tokio::test]
async fn r3_chain_across_albums() {
    let hub = Hub::new("r3");
    for (folder, n) in [("ArtA/One", 0), ("ArtA/Two", 10), ("ArtA/Three", 20)] {
        put(&hub.root, &format!("{folder}/01.wav"), 1000 + n);
        put(&hub.root, &format!("{folder}/02.wav"), 2000 + n);
    }
    typed(&hub.root, "ArtA/One", &[("01.wav", "First of One")]);
    typed(&hub.root, "ArtA/Two", &[("01.wav", "First of Two")]);
    scan(&hub).await;
    mv(&hub.root, "ArtA/Two/01.wav", "ArtA/Three/03.wav");
    mv(&hub.root, "ArtA/One/01.wav", "ArtA/Two/01.wav");
    scan(&hub).await;
    assert_eq!(titles(&hub.root, "ArtA/Three"), json!({ "03.wav": "First of Two" }));
    assert_eq!(titles(&hub.root, "ArtA/Two"), json!({ "01.wav": "First of One" }));
}

/// The file moves away and a better copy takes its place.
#[tokio::test]
async fn r3b_moved_away_and_replaced() {
    let hub = Hub::new("r3b");
    put(&hub.root, "ArtA/One/01.wav", 1000);
    put(&hub.root, "ArtA/One/02.wav", 2000);
    typed(&hub.root, "ArtA/One", &[("01.wav", "First of One")]);
    scan(&hub).await;
    mv(&hub.root, "ArtA/One/01.wav", "ArtA/Extra/01.wav");
    put(&hub.root, "ArtA/One/01.wav", 3000);
    scan(&hub).await;
    assert_eq!(titles(&hub.root, "ArtA/Extra"), json!({ "01.wav": "First of One" }));
}

/// A track with typed values was deleted some time ago, and the others are now
/// renumbered.
#[tokio::test]
async fn r4_renumbered_after_a_deletion() {
    let hub = Hub::new("r4");
    for i in 1..=4 {
        put(&hub.root, &format!("ArtA/One/0{i}.wav"), 1000 * i);
    }
    typed(
        &hub.root,
        "ArtA/One",
        &[("02.wav", "Second"), ("03.wav", "Third"), ("04.wav", "Fourth")],
    );
    scan(&hub).await;
    fs::remove_file(hub.root.join("ArtA/One/02.wav")).unwrap();
    scan(&hub).await;
    mv(&hub.root, "ArtA/One/03.wav", "ArtA/One/02.wav");
    mv(&hub.root, "ArtA/One/04.wav", "ArtA/One/03.wav");
    scan(&hub).await;
    println!("{:#?}", catalog(&hub));
    assert_eq!(
        titles(&hub.root, "ArtA/One"),
        json!({ "02.wav": "Third", "03.wav": "Fourth" })
    );
}

/// The same with nothing typed on the third: does it take the title of the
/// deleted one?
#[tokio::test]
async fn r4b_renumbered_after_a_deletion_catalog() {
    let hub = Hub::new("r4b");
    for i in 1..=3 {
        put(&hub.root, &format!("ArtA/One/0{i}.wav"), 1000 * i);
    }
    typed(&hub.root, "ArtA/One", &[("02.wav", "Second")]);
    scan(&hub).await;
    fs::remove_file(hub.root.join("ArtA/One/02.wav")).unwrap();
    scan(&hub).await;
    mv(&hub.root, "ArtA/One/03.wav", "ArtA/One/02.wav");
    scan(&hub).await;
    let now = catalog(&hub);
    assert!(!now.contains(&"ArtA/One/02.wav = Second".to_string()), "{now:#?}");
}

/// Deleted and renumbered before one scan: catalog.
#[tokio::test]
async fn r4c_deleted_and_renumbered_at_once() {
    let hub = Hub::new("r4c");
    for i in 1..=3 {
        put(&hub.root, &format!("ArtA/One/0{i}.wav"), 1000 * i);
    }
    typed(
        &hub.root,
        "ArtA/One",
        &[("02.wav", "Second"), ("03.wav", "Third")],
    );
    scan(&hub).await;
    fs::remove_file(hub.root.join("ArtA/One/02.wav")).unwrap();
    mv(&hub.root, "ArtA/One/03.wav", "ArtA/One/02.wav");
    scan(&hub).await;
    let now = catalog(&hub);
    assert!(now.contains(&"ArtA/One/02.wav = Third".to_string()), "{now:#?}");
}

/// An album of two discs is renamed, and the tracks of a disc change names
/// among themselves.
#[tokio::test]
async fn r5_discs_renamed_and_renumbered() {
    let hub = Hub::new("r5");
    for i in 1..=2 {
        put(&hub.root, &format!("ArtA/One/CD1/0{i}.wav"), 1000 * i);
        put(&hub.root, &format!("ArtA/One/CD2/0{i}.wav"), 1000 * i + 500);
    }
    typed(
        &hub.root,
        "ArtA/One/CD1",
        &[("01.wav", "First"), ("02.wav", "Second")],
    );
    scan(&hub).await;
    swap(&hub.root, "ArtA/One/CD1/01.wav", "ArtA/One/CD1/02.wav");
    mv(&hub.root, "ArtA/One", "ArtA/Two");
    scan(&hub).await;
    assert_eq!(
        titles(&hub.root, "ArtA/Two/CD1"),
        json!({ "01.wav": "Second", "02.wav": "First" })
    );
}

fn album_typed(root: &Path, folder: &str, label: &str) {
    fs::write(
        root.join(folder).join("kord-albuminfo.json"),
        json!({ "label": label, "userEdited": ["label"] }).to_string(),
    )
    .unwrap();
}

fn album_label(root: &Path, folder: &str) -> Option<String> {
    let raw = fs::read(root.join(folder).join("kord-albuminfo.json")).ok()?;
    let v: Value = serde_json::from_slice(&raw).ok()?;
    v["label"].as_str().map(str::to_string)
}

fn labels(hub: &Hub) -> Vec<String> {
    hub.state
        .db
        .with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT folder_key || ' = ' || COALESCE(label, '-') FROM albums ORDER BY 1",
            )?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            Ok(rows.flatten().collect())
        })
        .unwrap()
}

/// Two album folders swap names; only one has a sidecar.
#[tokio::test]
async fn r6_album_file_when_folders_swap_names() {
    let hub = Hub::new("r6");
    put(&hub.root, "ArtA/One/01.wav", 1000);
    put(&hub.root, "ArtA/Two/01.wav", 2000);
    album_typed(&hub.root, "ArtA/One", "Label of One");
    scan(&hub).await;
    swap(&hub.root, "ArtA/One", "ArtA/Two");
    scan(&hub).await;
    println!("{:?}", labels(&hub));
    assert_eq!(album_label(&hub.root, "ArtA/Two").as_deref(), Some("Label of One"));
    assert_eq!(album_label(&hub.root, "ArtA/One"), None);
    assert_eq!(labels(&hub), ["ArtA/One = -", "ArtA/Two = Label of One"]);
}

/// One album takes the name another one leaves; only the first has a sidecar.
#[tokio::test]
async fn r6b_album_file_when_folder_names_shift() {
    let hub = Hub::new("r6b");
    put(&hub.root, "ArtA/One/01.wav", 1000);
    put(&hub.root, "ArtA/Two/01.wav", 2000);
    album_typed(&hub.root, "ArtA/One", "Label of One");
    scan(&hub).await;
    mv(&hub.root, "ArtA/Two", "ArtA/Three");
    mv(&hub.root, "ArtA/One", "ArtA/Two");
    scan(&hub).await;
    assert_eq!(album_label(&hub.root, "ArtA/Two").as_deref(), Some("Label of One"));
    assert_eq!(album_label(&hub.root, "ArtA/Three"), None);
    assert_eq!(labels(&hub), ["ArtA/Three = -", "ArtA/Two = Label of One"]);
}

/// The hub starts before the disk is mounted: its folder is there, and empty.
#[tokio::test]
async fn r7_start_with_an_empty_mount_point() {
    let hub = Hub::new("r7");
    put(&hub.root, "ArtA/One/01.wav", 1000);
    typed(&hub.root, "ArtA/One", &[("01.wav", "First")]);
    scan(&hub).await;
    mv(&hub.root, "ArtA/One/01.wav", "ArtA/One/1.wav");
    scan_library(&hub.state.db, &hub.root).unwrap();
    // Stopped here. The disk comes later than the hub.
    let away = hub.base.join("disk");
    fs::rename(&hub.root, &away).unwrap();
    fs::create_dir(&hub.root).unwrap();
    rekord_core::moves::follow_moves(&hub.state.db, &hub.data, Some(&hub.root));
    fs::remove_dir(&hub.root).unwrap();
    fs::rename(&away, &hub.root).unwrap();
    scan(&hub).await;
    assert_eq!(titles(&hub.root, "ArtA/One"), json!({ "1.wav": "First" }));
}

/// The scan was cut short, the folder gets another name while the hub is off.
#[tokio::test]
async fn r8_renamed_again_before_the_hub_starts() {
    let hub = Hub::new("r8");
    put(&hub.root, "ArtA/One/01.wav", 1000);
    typed(&hub.root, "ArtA/One", &[("01.wav", "First")]);
    scan(&hub).await;
    mv(&hub.root, "ArtA/One/01.wav", "ArtA/One/1.wav");
    scan_library(&hub.state.db, &hub.root).unwrap();
    hub.state
        .db
        .set_meta("unfinished_scan", "2021-01-01T00:00:00.000Z")
        .unwrap();
    mv(&hub.root, "ArtA/One", "ArtA/Two");
    // The start, then its scan.
    rekord_core::moves::follow_moves(&hub.state.db, &hub.data, Some(&hub.root));
    scan(&hub).await;
    assert_eq!(titles(&hub.root, "ArtA/Two"), json!({ "1.wav": "First" }));
}

/// Folder names swapped and the files renamed as well.
#[tokio::test]
async fn r9_folders_swapped_and_files_renamed() {
    let hub = Hub::new("r9");
    put(&hub.root, "ArtA/One/01.wav", 1000);
    put(&hub.root, "ArtA/Two/01.wav", 2000);
    typed(&hub.root, "ArtA/One", &[("01.wav", "First")]);
    typed(&hub.root, "ArtA/Two", &[("01.wav", "Second")]);
    scan(&hub).await;
    swap(&hub.root, "ArtA/One", "ArtA/Two");
    mv(&hub.root, "ArtA/One/01.wav", "ArtA/One/1.wav");
    mv(&hub.root, "ArtA/Two/01.wav", "ArtA/Two/1.wav");
    scan(&hub).await;
    assert_eq!(titles(&hub.root, "ArtA/One"), json!({ "1.wav": "Second" }));
    assert_eq!(titles(&hub.root, "ArtA/Two"), json!({ "1.wav": "First" }));
}

/// A whole album renamed, its tracks renumbered by one.
#[tokio::test]
async fn r10_album_renamed_and_shifted() {
    let hub = Hub::new("r10");
    for i in 1..=3 {
        put(&hub.root, &format!("ArtA/One/0{i}.wav"), 1000 * i);
    }
    typed(
        &hub.root,
        "ArtA/One",
        &[("01.wav", "a"), ("02.wav", "b"), ("03.wav", "c")],
    );
    scan(&hub).await;
    for i in (1..=3).rev() {
        mv(
            &hub.root,
            &format!("ArtA/One/0{i}.wav"),
            &format!("ArtA/One/0{}.wav", i + 1),
        );
    }
    mv(&hub.root, "ArtA/One", "ArtA/Two");
    scan(&hub).await;
    assert_eq!(
        titles(&hub.root, "ArtA/Two"),
        json!({ "02.wav": "a", "03.wav": "b", "04.wav": "c" })
    );
}

/// Into an album whose sidecar has a typed row for a file that is there.
#[tokio::test]
async fn r11_into_an_album_with_the_same_name() {
    let hub = Hub::new("r11");
    put(&hub.root, "ArtA/One/01.wav", 1000);
    put(&hub.root, "ArtA/Two/01.wav", 2000);
    typed(&hub.root, "ArtA/One", &[("01.wav", "First")]);
    typed(&hub.root, "ArtA/Two", &[("01.wav", "Second")]);
    scan(&hub).await;
    mv(&hub.root, "ArtA/One/01.wav", "ArtA/Two/02.wav");
    scan(&hub).await;
    assert_eq!(
        titles(&hub.root, "ArtA/Two"),
        json!({ "01.wav": "Second", "02.wav": "First" })
    );
}

/// Stopped after the sidecars were written and before that was noted: the same
/// rounds again at the next start.
#[tokio::test]
async fn r12_stopped_before_it_was_noted() {
    let hub = Hub::new("r12");
    for i in 1..=2 {
        put(&hub.root, &format!("ArtA/One/0{i}.wav"), 1000 * i);
    }
    typed(&hub.root, "ArtA/One", &[("01.wav", "a"), ("02.wav", "b")]);
    scan(&hub).await;
    mv(&hub.root, "ArtA/One/02.wav", "ArtA/One/03.wav");
    mv(&hub.root, "ArtA/One/01.wav", "ArtA/One/02.wav");
    scan_library(&hub.state.db, &hub.root).unwrap();
    assert!(rekord_core::moves::follow_in_sidecars(&hub.state.db, &hub.root));
    let right = json!({ "02.wav": "a", "03.wav": "b" });
    assert_eq!(titles(&hub.root, "ArtA/One"), right);
    // The note is lost with the power.
    hub.state.db.set_moves_followed(&Default::default()).unwrap();
    rekord_core::moves::follow_moves(&hub.state.db, &hub.data, Some(&hub.root));
    assert_eq!(titles(&hub.root, "ArtA/One"), right);
}

/// An account made while a round waits for the disk never had the old names.
#[tokio::test]
async fn r13_account_made_after_the_moves() {
    let hub = Hub::new("r13");
    for i in 1..=2 {
        put(&hub.root, &format!("ArtA/One/0{i}.wav"), 1000 * i);
    }
    scan(&hub).await;
    swap(&hub.root, "ArtA/One/01.wav", "ArtA/One/02.wav");
    scan_library(&hub.state.db, &hub.root).unwrap();
    // Started with the disk away: the accounts follow, the sidecars wait.
    let away = hub.base.join("not mounted");
    rekord_core::moves::follow_moves(&hub.state.db, &hub.data, Some(&away));
    assert_eq!(hub.state.db.pending_moves().unwrap().0.len(), 1);
    let kid = rekord_core::accounts::create_account(&hub.data, "Kid").unwrap();
    let kid = kid.created_account_id.unwrap();
    rekord_core::user_state::update_user_state(&hub.data, &kid, None, |s| {
        s.play_counts.insert("ArtA/One/01.wav".into(), json!(7));
    })
    .unwrap();
    scan(&hub).await;
    let state = rekord_core::user_state::load_user_state(&hub.data, &kid);
    assert_eq!(json!(state.play_counts), json!({ "ArtA/One/01.wav": 7 }));
}

/// Deleted and renumbered before one scan, nothing typed: what was the deleted
/// track's own must not go to the song that has its name now.
#[tokio::test]
async fn r4d_favorite_of_a_deleted_track() {
    let hub = Hub::new("r4d");
    for i in 1..=3 {
        put(&hub.root, &format!("ArtA/One/0{i}.wav"), 1000 * i);
    }
    scan(&hub).await;
    let db = &hub.state.db;
    db.merge_favorites_by_rel_paths("default", &["ArtA/One/02.wav".into()])
        .unwrap();
    fs::remove_file(hub.root.join("ArtA/One/02.wav")).unwrap();
    mv(&hub.root, "ArtA/One/03.wav", "ArtA/One/02.wav");
    scan(&hub).await;
    assert_eq!(db.export_favorite_rel_paths("default").unwrap(), Vec::<String>::new());
}

// ---------------------------------------------------------------------------
// A way to put it right, tried on the cases above (sidecars only).

mod proposal {
    use rekord_core::metadata::sidecar;
    use rekord_core::moves::MovedFiles;
    use serde_json::Value;
    use std::collections::{BTreeMap, HashMap};
    use std::path::{Path, PathBuf};

    /// The folder of an album was renamed (its sidecars went along), as opposed
    /// to its files being moved one by one: nothing is left at the old name, or
    /// what is there came with another album.
    fn travelled(root: &Path, from: &HashMap<&str, &str>, old: &str) -> bool {
        let mut at = old;
        loop {
            if !root.join(at).exists() {
                return true;
            }
            match from.get(at) {
                None => return false,
                Some(prev) if *prev == old => return true,
                Some(prev) => at = prev,
            }
        }
    }

    pub fn follow(root: &Path, round: &MovedFiles) {
        // new folder → old one
        let from: HashMap<&str, &str> = round
            .albums
            .iter()
            .map(|(a, b)| (b.as_str(), a.as_str()))
            .collect();
        let gone_along: Vec<(&str, &str)> = round
            .albums
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .filter(|(a, _)| travelled(root, &from, a))
            .collect();
        let split = |p: PathBuf| {
            let name = p.file_name().unwrap().to_str().unwrap().to_string();
            (p.parent().unwrap().to_path_buf(), name)
        };
        // Which row goes where, read before anything is written.
        let mut out: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
        let mut into: BTreeMap<PathBuf, Vec<(String, Value)>> = BTreeMap::new();
        for t in &round.tracks {
            if !root.join(&t.new).is_file() {
                continue;
            }
            // Discs inside the album as well: `A/B/CD1`.
            let along = gone_along.iter().find_map(|(a, b)| {
                let rest = t.old.strip_prefix(a)?.strip_prefix('/')?;
                t.new.strip_prefix(b)?.strip_prefix('/')?;
                Some(format!("{b}/{rest}"))
            });
            let (src, old) = split(root.join(along.as_deref().unwrap_or(&t.old)));
            let (dst, new) = split(root.join(&t.new));
            if (&src, &old) == (&dst, &new) {
                continue;
            }
            let rows = sidecar::read_object(&sidecar::track_read_path(&src));
            // Also without a row: one at the new name is of a file that is gone.
            out.entry(dst.clone()).or_default().push(new.clone());
            if let Some(row) = rows.get(&old) {
                out.entry(src).or_default().push(old);
                into.entry(dst).or_default().push((new, row.clone()));
            }
        }
        for (dir, names) in &out {
            if !dir.is_dir() {
                continue;
            }
            sidecar::mutate_tracks(dir, |rows| {
                let before = rows.clone();
                for name in names {
                    rows.remove(name);
                }
                for (name, row) in into.get(dir).into_iter().flatten() {
                    rows.insert(name.clone(), row.clone());
                }
                Ok((*rows != before, ()))
            })
            .unwrap();
        }
        for (old, new) in &round.albums {
            if !gone_along.iter().any(|(a, _)| a == old) {
                sidecar::move_album_file(&root.join(old), &root.join(new)).unwrap();
            }
        }
    }
}

type Rows<'a> = &'a [(&'a str, &'a [(&'a str, &'a str)])];

/// Files (length from the order), typed rows, what is renamed, rows after it.
fn tried(tag: &str, files: &[&str], rows: Rows<'_>, ops: &[(&str, &str)], want: Rows<'_>) {
    let hub = Hub::new(tag);
    for (i, f) in files.iter().enumerate() {
        put(&hub.root, f, 1000 * (i as u32 + 1));
    }
    for (folder, t) in rows {
        typed(&hub.root, folder, t);
    }
    scan_library(&hub.state.db, &hub.root).unwrap();
    for (a, b) in ops {
        match b.is_empty() {
            true => fs::remove_file(hub.root.join(a)).unwrap(),
            false => mv(&hub.root, a, b),
        }
    }
    scan_library(&hub.state.db, &hub.root).unwrap();
    for round in hub.state.db.pending_moves().unwrap().0 {
        proposal::follow(&hub.root, &round);
    }
    for (folder, t) in want {
        let t: serde_json::Map<String, Value> =
            t.iter().map(|(k, v)| (k.to_string(), json!(v))).collect();
        assert_eq!(titles(&hub.root, folder), Value::Object(t), "{tag}: {folder}");
    }
}

#[tokio::test]
async fn p1_the_proposal_puts_them_all_right() {
    let (a1, a2, b1, b2) = ("A/One/1.wav", "A/One/2.wav", "A/Two/1.wav", "A/Two/2.wav");
    let one: (&str, &[(&str, &str)]) = ("A/One", &[("1.wav", "a1")]);
    let two: (&str, &[(&str, &str)]) = ("A/Two", &[("1.wav", "b1")]);
    let four = [a1, a2, b1, b2];
    tried(
        "r1",
        &[a1, b1],
        &[one, two],
        &[(a1, "A/One/1-1.wav"), (b1, "A/One/2-1.wav")],
        &[("A/One", &[("1-1.wav", "a1"), ("2-1.wav", "b1")])],
    );
    tried(
        "r1 the other way",
        &[a1, b1],
        &[one, two],
        &[(a1, "A/Two/1-1.wav"), (b1, "A/Two/2-1.wav")],
        &[("A/Two", &[("1-1.wav", "a1"), ("2-1.wav", "b1")])],
    );
    tried(
        "r2",
        &four,
        &[one],
        &[(a1, "x.wav"), (b1, a1), ("x.wav", b1)],
        &[("A/One", &[]), ("A/Two", &[("1.wav", "a1")])],
    );
    tried(
        "r3",
        &[a1, a2, b1, b2, "A/Z/1.wav"],
        &[one, two],
        &[(b1, "A/Z/3.wav"), (a1, b1)],
        &[
            ("A/One", &[]),
            ("A/Two", &[("1.wav", "a1")]),
            ("A/Z", &[("3.wav", "b1")]),
        ],
    );
    tried(
        "r5",
        &["A/One/CD1/1.wav", "A/One/CD1/2.wav"],
        &[("A/One/CD1", &[("1.wav", "a"), ("2.wav", "b")])],
        &[
            ("A/One/CD1/1.wav", "A/One/CD1/x"),
            ("A/One/CD1/2.wav", "A/One/CD1/1.wav"),
            ("A/One/CD1/x", "A/One/CD1/2.wav"),
            ("A/One", "A/Two"),
        ],
        &[("A/Two/CD1", &[("1.wav", "b"), ("2.wav", "a")])],
    );
    tried(
        "folders swapped",
        &[a1, b1],
        &[one, two],
        &[("A/One", "x"), ("A/Two", "A/One"), ("x", "A/Two")],
        &[("A/One", &[("1.wav", "b1")]), ("A/Two", &[("1.wav", "a1")])],
    );
    tried(
        "r9",
        &[a1, b1],
        &[one, two],
        &[
            ("A/One", "x"),
            ("A/Two", "A/One"),
            ("x", "A/Two"),
            (a1, "A/One/01.wav"),
            (b1, "A/Two/01.wav"),
        ],
        &[("A/One", &[("01.wav", "b1")]), ("A/Two", &[("01.wav", "a1")])],
    );
    tried(
        "r10",
        &[a1, a2],
        &[("A/One", &[("1.wav", "a"), ("2.wav", "b")])],
        &[(a2, "A/One/3.wav"), (a1, a2), ("A/One", "A/Two")],
        &[("A/Two", &[("2.wav", "a"), ("3.wav", "b")])],
    );
    tried(
        "file by file into a new folder",
        &[a1, a2],
        &[("A/One", &[("1.wav", "a"), ("2.wav", "b")])],
        &[(a1, "A/New/2.wav"), (a2, "A/New/3.wav")],
        &[("A/New", &[("2.wav", "a"), ("3.wav", "b")]), ("A/One", &[])],
    );
    tried(
        "names shift from folder to folder",
        &[a1, b1],
        &[one, two],
        &[("A/Two", "A/Z"), ("A/One", "A/Two")],
        &[("A/Two", &[("1.wav", "a1")]), ("A/Z", &[("1.wav", "b1")])],
    );
}

#[tokio::test]
async fn p2_the_proposal_and_the_rows_of_deleted_files() {
    let hub = Hub::new("p2");
    for i in 1..=4 {
        put(&hub.root, &format!("ArtA/One/0{i}.wav"), 1000 * i);
    }
    typed(
        &hub.root,
        "ArtA/One",
        &[("02.wav", "Second"), ("03.wav", "Third"), ("04.wav", "Fourth")],
    );
    scan(&hub).await;
    fs::remove_file(hub.root.join("ArtA/One/02.wav")).unwrap();
    scan(&hub).await;
    mv(&hub.root, "ArtA/One/03.wav", "ArtA/One/02.wav");
    mv(&hub.root, "ArtA/One/04.wav", "ArtA/One/03.wav");
    scan_library(&hub.state.db, &hub.root).unwrap();
    for round in hub.state.db.pending_moves().unwrap().0 {
        proposal::follow(&hub.root, &round);
    }
    assert_eq!(
        titles(&hub.root, "ArtA/One"),
        json!({ "02.wav": "Third", "03.wav": "Fourth" })
    );
}

/// Album files: only one of the two has one.
#[tokio::test]
async fn p3_the_proposal_and_the_album_files() {
    for shift in [false, true] {
        let hub = Hub::new("p3");
        put(&hub.root, "ArtA/One/01.wav", 1000);
        put(&hub.root, "ArtA/Two/01.wav", 2000);
        album_typed(&hub.root, "ArtA/One", "Label of One");
        scan(&hub).await;
        if shift {
            mv(&hub.root, "ArtA/Two", "ArtA/Three");
            mv(&hub.root, "ArtA/One", "ArtA/Two");
        } else {
            swap(&hub.root, "ArtA/One", "ArtA/Two");
        }
        scan_library(&hub.state.db, &hub.root).unwrap();
        for round in hub.state.db.pending_moves().unwrap().0 {
            proposal::follow(&hub.root, &round);
        }
        assert_eq!(album_label(&hub.root, "ArtA/Two").as_deref(), Some("Label of One"));
        assert_eq!(album_label(&hub.root, "ArtA/One"), None);
        assert_eq!(album_label(&hub.root, "ArtA/Three"), None);
    }
}

/// As r4c, and what is left of the typed title anywhere.
#[tokio::test]
async fn r4e_deleted_and_renumbered_at_once_nothing_left() {
    let hub = Hub::new("r4e");
    for i in 1..=3 {
        put(&hub.root, &format!("ArtA/One/0{i}.wav"), 1000 * i);
    }
    typed(
        &hub.root,
        "ArtA/One",
        &[("02.wav", "Second"), ("03.wav", "Third")],
    );
    scan(&hub).await;
    fs::remove_file(hub.root.join("ArtA/One/02.wav")).unwrap();
    mv(&hub.root, "ArtA/One/03.wav", "ArtA/One/02.wav");
    scan(&hub).await;
    assert_eq!(titles(&hub.root, "ArtA/One"), json!({ "02.wav": "Third" }));
}

/// The deleted track had only values that were fetched, the other a typed one.
#[tokio::test]
async fn r4f_a_fetched_value_of_a_deleted_track_is_enough() {
    let hub = Hub::new("r4f");
    for i in 1..=3 {
        put(&hub.root, &format!("ArtA/One/0{i}.wav"), 1000 * i);
    }
    let rows = json!({
        "02.wav": { "genre": "Jazz", "source": "deezer" },
        "03.wav": { "title": "Third", "userEdited": ["title"] },
    });
    fs::write(hub.root.join("ArtA/One/kord-trackinfo.json"), rows.to_string()).unwrap();
    scan(&hub).await;
    let id = hub.state.db.track_id_by_rel("ArtA/One/03.wav").unwrap();
    fs::remove_file(hub.root.join("ArtA/One/02.wav")).unwrap();
    mv(&hub.root, "ArtA/One/03.wav", "ArtA/One/02.wav");
    scan(&hub).await;
    println!("{:?} {}", catalog(&hub), titles(&hub.root, "ArtA/One"));
    assert_eq!(hub.state.db.track_id_by_rel("ArtA/One/02.wav").unwrap(), id);
}
