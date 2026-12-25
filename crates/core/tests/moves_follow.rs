//! The sidecars and the accounts after files were renamed, moved, deleted and
//! replaced in ways that leave the old names to others.

#[path = "http_support/mod.rs"]
mod support;

use axum::http::Method;
use rekord_core::backup::{build_backup_zip, restore_backup_zip};
use rekord_core::scan::scan_library;
use rekord_core::selection::{read_library_selection, write_library_selection, LibrarySelection};
use rekord_core::user_state::{load_user_state, update_user_state};
use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};
use support::{req, Hub};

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
async fn two_discs_joined_with_new_names() {
    for i in 0..6 {
        let hub = Hub::new(&format!("discs-{i}"));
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
        mv(
            &hub.root,
            &format!("{keep}/01.wav"),
            &format!("{keep}/1-01.wav"),
        );
        mv(
            &hub.root,
            &format!("{other}/01.wav"),
            &format!("{keep}/2-01.wav"),
        );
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
async fn two_discs_joined_and_only_one_typed() {
    for i in 0..8 {
        let hub = Hub::new(&format!("discs-one-{i}"));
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
                    "ArtA/Live/2-01.wav = 01".to_string()
                ]
            ),
            "round {i}"
        );
    }
}

/// Two files (not their folders) change places between two albums.
#[tokio::test]
async fn files_swapped_between_albums() {
    let hub = Hub::new("files-swapped-between-albums");
    for (folder, n) in [("ArtA/One", 0), ("ArtA/Two", 10)] {
        put(&hub.root, &format!("{folder}/01.wav"), 1000 + n);
        put(&hub.root, &format!("{folder}/02.wav"), 2000 + n);
    }
    typed(&hub.root, "ArtA/One", &[("01.wav", "First of One")]);
    scan(&hub).await;
    swap(&hub.root, "ArtA/One/01.wav", "ArtA/Two/01.wav");
    scan(&hub).await;
    assert_eq!(
        titles(&hub.root, "ArtA/Two"),
        json!({ "01.wav": "First of One" })
    );
    assert_eq!(titles(&hub.root, "ArtA/One"), json!({}));
}

/// The catalog after the same: the wrong row is read right away.
#[tokio::test]
async fn files_swapped_between_albums_in_the_catalog() {
    let hub = Hub::new("files-swapped-between-albums");
    for (folder, n) in [("ArtA/One", 0), ("ArtA/Two", 10)] {
        put(&hub.root, &format!("{folder}/01.wav"), 1000 + n);
        put(&hub.root, &format!("{folder}/02.wav"), 2000 + n);
    }
    typed(&hub.root, "ArtA/One", &[("01.wav", "First of One")]);
    scan(&hub).await;
    swap(&hub.root, "ArtA/One/01.wav", "ArtA/Two/01.wav");
    scan(&hub).await;
    let now = catalog(&hub);
    assert!(
        now.contains(&"ArtA/Two/01.wav = First of One".to_string()),
        "{now:#?}"
    );
    assert!(
        !now.contains(&"ArtA/One/01.wav = First of One".to_string()),
        "{now:#?}"
    );
}

/// A file goes to the place another one leaves for a third album.
#[tokio::test]
async fn a_chain_of_files_across_albums() {
    let hub = Hub::new("a-chain-of-files-across-albu");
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
    assert_eq!(
        titles(&hub.root, "ArtA/Three"),
        json!({ "03.wav": "First of Two" })
    );
    assert_eq!(
        titles(&hub.root, "ArtA/Two"),
        json!({ "01.wav": "First of One" })
    );
}

/// The file moves away and a better copy takes its place.
#[tokio::test]
async fn a_file_moved_away_and_another_in_its_place() {
    let hub = Hub::new("a-file-moved-away-and-anothe");
    put(&hub.root, "ArtA/One/01.wav", 1000);
    put(&hub.root, "ArtA/One/02.wav", 2000);
    typed(&hub.root, "ArtA/One", &[("01.wav", "First of One")]);
    scan(&hub).await;
    mv(&hub.root, "ArtA/One/01.wav", "ArtA/Extra/01.wav");
    put(&hub.root, "ArtA/One/01.wav", 3000);
    scan(&hub).await;
    assert_eq!(
        titles(&hub.root, "ArtA/Extra"),
        json!({ "01.wav": "First of One" })
    );
}

/// A track with typed values was deleted some time ago, and the others are now
/// renumbered.
#[tokio::test]
async fn renumbered_after_a_deletion() {
    let hub = Hub::new("renumbered-after-a-deletion");
    for i in 1..=4 {
        put(&hub.root, &format!("ArtA/One/0{i}.wav"), 1000 * i);
    }
    typed(
        &hub.root,
        "ArtA/One",
        &[
            ("02.wav", "Second"),
            ("03.wav", "Third"),
            ("04.wav", "Fourth"),
        ],
    );
    scan(&hub).await;
    fs::remove_file(hub.root.join("ArtA/One/02.wav")).unwrap();
    scan(&hub).await;
    mv(&hub.root, "ArtA/One/03.wav", "ArtA/One/02.wav");
    mv(&hub.root, "ArtA/One/04.wav", "ArtA/One/03.wav");
    scan(&hub).await;
    assert_eq!(
        titles(&hub.root, "ArtA/One"),
        json!({ "02.wav": "Third", "03.wav": "Fourth" })
    );
}

/// The same with nothing typed on the third: does it take the title of the
/// deleted one?
#[tokio::test]
async fn renumbered_after_a_deletion_with_nothing_typed() {
    let hub = Hub::new("renumbered-after-a-deletion-");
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
    assert!(
        !now.contains(&"ArtA/One/02.wav = Second".to_string()),
        "{now:#?}"
    );
}

/// Deleted and renumbered before one scan: catalog.
#[tokio::test]
async fn deleted_and_renumbered_before_one_scan() {
    let hub = Hub::new("deleted-and-renumbered-befor");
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
    assert!(
        now.contains(&"ArtA/One/02.wav = Third".to_string()),
        "{now:#?}"
    );
}

/// An album of two discs is renamed, and the tracks of a disc change names
/// among themselves.
#[tokio::test]
async fn discs_renamed_and_renumbered() {
    let hub = Hub::new("discs-renamed-and-renumbered");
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

/// Other tags, and so another size and date.
fn retag(root: &Path, rel: &str) {
    let path = root.join(rel);
    let mut bytes = fs::read(&path).unwrap();
    bytes.extend(b"LIST\x0c\0\0\0INFOICMT\0\0\0\0");
    let len = (bytes.len() - 8) as u32;
    bytes[4..8].copy_from_slice(&len.to_le_bytes());
    fs::write(&path, bytes).unwrap();
}

/// An album gets another name, and few or most of its files other tags: they are
/// recognised one after the other, and it is still that album.
#[tokio::test]
async fn an_album_renamed_and_partly_tagged_again() {
    for tagged in 0..=4 {
        let hub = Hub::new(&format!("partly-{tagged}"));
        for i in 1..=4 {
            put(&hub.root, &format!("ArtA/One/0{i}.wav"), 1500 * i);
        }
        put(&hub.root, "ArtA/Two/01.wav", 9000);
        typed(&hub.root, "ArtA/One", &[("01.wav", "a"), ("04.wav", "d")]);
        album_typed(&hub.root, "ArtA/One", "Label of One");
        scan(&hub).await;
        let kid = rekord_core::accounts::create_account(&hub.data, "Kid").unwrap();
        let kid = kid.created_account_id.unwrap();
        let chosen = LibrarySelection {
            albums: vec!["ArtA/One".into()],
            ..Default::default()
        };
        write_library_selection(&hub.data, &kid, &chosen).unwrap();
        mv(&hub.root, "ArtA/One", "ArtA/Uno");
        for i in 1..=tagged {
            retag(&hub.root, &format!("ArtA/Uno/0{i}.wav"));
        }
        scan(&hub).await;
        assert_eq!(
            labels(&hub),
            ["ArtA/Two = -", "ArtA/Uno = Label of One"],
            "{tagged}"
        );
        let label = album_label(&hub.root, "ArtA/Uno");
        assert_eq!(label.as_deref(), Some("Label of One"), "{tagged}");
        let now = read_library_selection(&hub.data, &kid).unwrap();
        assert_eq!(
            (now.albums, now.tracks, now.artists),
            (vec!["ArtA/Uno".to_string()], vec![], vec![]),
            "{tagged}"
        );
    }
}

/// Files of another album come into the folder of one whose own files all got
/// other names: it is still that one's.
#[tokio::test]
async fn an_album_joined_by_another_and_renumbered() {
    for theirs in 1..=4 {
        let hub = Hub::new(&format!("joined-{theirs}"));
        for i in 1..=3 {
            put(&hub.root, &format!("ArtA/One/0{i}.wav"), 1500 * i);
        }
        for i in 1..=theirs {
            put(&hub.root, &format!("ArtA/Two/0{i}.wav"), 1500 * (i + 3));
        }
        album_typed(&hub.root, "ArtA/One", "Label of One");
        album_typed(&hub.root, "ArtA/Two", "Label of Two");
        scan(&hub).await;
        for i in 1..=3 {
            let (old, new) = (format!("ArtA/One/0{i}.wav"), format!("ArtA/One/2-0{i}.wav"));
            mv(&hub.root, &old, &new);
        }
        for i in 1..=theirs {
            let (old, new) = (format!("ArtA/Two/0{i}.wav"), format!("ArtA/One/1-0{i}.wav"));
            mv(&hub.root, &old, &new);
        }
        scan(&hub).await;
        assert_eq!(labels(&hub), ["ArtA/One = Label of One"], "{theirs}");
        let label = album_label(&hub.root, "ArtA/One");
        assert_eq!(label.as_deref(), Some("Label of One"), "{theirs}");
    }
}

/// Half of the files of an album go to a new one, and the others get other
/// names: the album is the one that stays.
#[tokio::test]
async fn an_album_cut_in_half_and_renumbered() {
    for new in ["ArtA/Best", "ArtA/Zero"] {
        let hub = Hub::new(&format!("half-{}", &new[5..]));
        put(&hub.root, "ArtA/One/01.wav", 1500);
        put(&hub.root, "ArtA/One/02.wav", 3000);
        album_typed(&hub.root, "ArtA/One", "Label of One");
        scan(&hub).await;
        mv(&hub.root, "ArtA/One/01.wav", &format!("{new}/01.wav"));
        mv(&hub.root, "ArtA/One/02.wav", "ArtA/One/01.wav");
        scan(&hub).await;
        let mut now = [format!("{new} = -"), "ArtA/One = Label of One".into()];
        now.sort();
        assert_eq!(labels(&hub), now);
        let label = album_label(&hub.root, "ArtA/One");
        assert_eq!(label.as_deref(), Some("Label of One"));
        assert_eq!(album_label(&hub.root, new), None);
    }
}

/// Most of an album goes elsewhere, and what stays gets other tags and another
/// name: it is looked for where it was, not where the album went.
#[tokio::test]
async fn a_retagged_file_left_behind_by_its_album() {
    let hub = Hub::new("left-behind");
    for (i, name) in ["01", "02", "03 Duna"].into_iter().enumerate() {
        put(
            &hub.root,
            &format!("ArtA/One/{name}.wav"),
            1500 * (i as u32 + 1),
        );
    }
    put(&hub.root, "ArtB/Two/01.wav", 9000);
    typed(&hub.root, "ArtA/One", &[("03 Duna.wav", "Third")]);
    scan(&hub).await;
    mv(&hub.root, "ArtA/One/01.wav", "ArtB/New/01.wav");
    mv(&hub.root, "ArtA/One/02.wav", "ArtB/New/02.wav");
    mv(&hub.root, "ArtA/One/03 Duna.wav", "ArtA/One/07 Duna.wav");
    retag(&hub.root, "ArtA/One/07 Duna.wav");
    scan(&hub).await;
    let now = [
        "ArtA/One/07 Duna.wav = Third",
        "ArtB/New/01.wav = 01",
        "ArtB/New/02.wav = 02",
        "ArtB/Two/01.wav = 01",
    ];
    assert_eq!(catalog(&hub), now);
}

/// Two albums swap folder names, and in the place of a deleted file there is one
/// of the other with other tags: it does not hold the album where it was.
#[tokio::test]
async fn folders_swapped_over_a_deleted_file_with_a_retagged_one() {
    let hub = Hub::new("swapped-over");
    for i in 1..=3 {
        put(&hub.root, &format!("ArtA/One/0{i}.wav"), 1500 * i);
    }
    put(&hub.root, "ArtA/Two/01.wav", 6000);
    put(&hub.root, "ArtA/Two/07.wav", 9000);
    album_typed(&hub.root, "ArtA/Two", "Label of Two");
    scan(&hub).await;
    fs::remove_file(hub.root.join("ArtA/Two/01.wav")).unwrap();
    swap(&hub.root, "ArtA/One", "ArtA/Two");
    retag(&hub.root, "ArtA/Two/01.wav");
    scan(&hub).await;
    assert_eq!(labels(&hub), ["ArtA/One = Label of Two", "ArtA/Two = -"]);
    let label = album_label(&hub.root, "ArtA/One");
    assert_eq!(label.as_deref(), Some("Label of Two"));
    assert_eq!(album_label(&hub.root, "ArtA/Two"), None);
}

/// An album gets another name and all its files other tags, as a tag editor does,
/// and another album takes the name it had.
#[tokio::test]
async fn an_album_tagged_again_whose_name_another_one_took() {
    let hub = Hub::new("name-taken");
    for i in 1..=3 {
        put(&hub.root, &format!("ArtA/One/0{i}.wav"), 1500 * i);
        put(&hub.root, &format!("ArtA/Two/1{i}.wav"), 1500 * i + 6000);
    }
    album_typed(&hub.root, "ArtA/One", "Label of One");
    album_typed(&hub.root, "ArtA/Two", "Label of Two");
    scan(&hub).await;
    mv(&hub.root, "ArtA/One", "ArtA/Uno");
    mv(&hub.root, "ArtA/Two", "ArtA/One");
    for i in 1..=3 {
        retag(&hub.root, &format!("ArtA/Uno/0{i}.wav"));
    }
    scan(&hub).await;
    let now = ["ArtA/One = Label of Two", "ArtA/Uno = Label of One"];
    assert_eq!(labels(&hub), now);
    let one = album_label(&hub.root, "ArtA/Uno");
    assert_eq!(one.as_deref(), Some("Label of One"));
    let two = album_label(&hub.root, "ArtA/One");
    assert_eq!(two.as_deref(), Some("Label of Two"));
}

/// The same when its files are not found: the album goes with them.
#[tokio::test]
async fn an_album_that_is_gone_and_whose_name_another_one_took() {
    let hub = Hub::new("name-taken-gone");
    for i in 1..=3 {
        put(&hub.root, &format!("ArtA/One/0{i}.wav"), 1500 * i);
        put(&hub.root, &format!("ArtA/Two/1{i}.wav"), 1500 * i + 6000);
    }
    album_typed(&hub.root, "ArtA/One", "Label of One");
    album_typed(&hub.root, "ArtA/Two", "Label of Two");
    scan(&hub).await;
    fs::remove_dir_all(hub.root.join("ArtA/One")).unwrap();
    mv(&hub.root, "ArtA/Two", "ArtA/One");
    scan(&hub).await;
    assert_eq!(labels(&hub), ["ArtA/One = Label of Two"]);
}

/// Two scans followed together: a sidecar left in a folder that the files only
/// went through has nothing for the ones that come later.
#[tokio::test]
async fn a_folder_the_files_only_went_through() {
    let hub = Hub::new("through");
    for i in 1..=3 {
        put(&hub.root, &format!("ArtA/One/0{i}.wav"), 1500 * i);
    }
    typed(
        &hub.root,
        "ArtA/One",
        &[("01.wav", "First"), ("02.wav", "Second")],
    );
    scan(&hub).await;
    for file in ["01.wav", "02.wav", "kord-trackinfo.json"] {
        mv(
            &hub.root,
            &format!("ArtA/One/{file}"),
            &format!("ArtA/Two/{file}"),
        );
    }
    scan_library(&hub.state.db, &hub.root).unwrap();
    for file in ["01.wav", "02.wav"] {
        mv(
            &hub.root,
            &format!("ArtA/Two/{file}"),
            &format!("ArtA/Three/{file}"),
        );
    }
    scan(&hub).await;
    let theirs = json!({ "01.wav": "First", "02.wav": "Second" });
    assert_eq!(titles(&hub.root, "ArtA/Three"), theirs);
    assert_eq!(titles(&hub.root, "ArtA/Two"), json!({}));
    put(&hub.root, "ArtA/Two/01.wav", 9000);
    scan(&hub).await;
    assert!(catalog(&hub).contains(&"ArtA/Two/01.wav = 01".to_string()));
}

/// The hub was stopped after a scan, and two folders swapped names while it was
/// off: the sidecars are of the disk of now, and wait for a scan of all of it.
#[tokio::test]
async fn files_that_changed_again_while_the_hub_was_off() {
    for start in [false, true] {
        let hub = Hub::new(&format!("off-{start}"));
        for i in 1..=2 {
            put(&hub.root, &format!("ArtA/One/0{i}.wav"), 1500 * i);
            put(&hub.root, &format!("ArtA/Two/0{i}.wav"), 1500 * i + 6000);
        }
        put(&hub.root, "ArtB/Three/01.wav", 12_000);
        typed(
            &hub.root,
            "ArtA/One",
            &[("01.wav", "First"), ("02.wav", "Second")],
        );
        typed(&hub.root, "ArtA/Two", &[("01.wav", "Other")]);
        scan(&hub).await;
        mv(&hub.root, "ArtA/One/02.wav", "ArtA/One/03.wav");
        mv(&hub.root, "ArtA/One/01.wav", "ArtA/One/02.wav");
        scan_library(&hub.state.db, &hub.root).unwrap();
        swap(&hub.root, "ArtA/One", "ArtA/Two");
        if start {
            let opts = rekord_core::HubOptions {
                bind: "127.0.0.1:0".parse().unwrap(),
                data_dir: hub.data.clone(),
                client_ui_dir: None,
                admin_ui_dir: None,
            };
            let hub = rekord_core::prepare_hub_state(&opts, None, None).unwrap();
            assert!(hub.needs_initial_scan());
            hub.run_scan_blocking().await.unwrap();
            assert!(!hub.needs_initial_scan());
        } else {
            hub.state.rescan_path("ArtB/Three").await.unwrap();
            hub.state.rescan_after_change().await.unwrap();
        }
        let one = json!({ "02.wav": "First", "03.wav": "Second" });
        assert_eq!(titles(&hub.root, "ArtA/Two"), one, "{start}");
        let two = json!({ "01.wav": "Other" });
        assert_eq!(titles(&hub.root, "ArtA/One"), two, "{start}");
    }
}

/// The hub was stopped after a scan, and the files changed again: a sidecar that
/// was put over another says nothing to the files that come later.
#[tokio::test]
async fn a_row_of_a_file_that_left_before_waits_for_nobody() {
    let hub = Hub::new("left-before");
    for i in 1..=3 {
        put(&hub.root, &format!("ArtA/One/0{i}.wav"), 1500 * i);
    }
    put(&hub.root, "ArtA/Two/07.wav", 9000);
    typed(
        &hub.root,
        "ArtA/One",
        &[("01.wav", "First"), ("03.wav", "Third")],
    );
    scan(&hub).await;
    mv(&hub.root, "ArtA/One/03.wav", "ArtB/Three/03.wav");
    scan_library(&hub.state.db, &hub.root).unwrap();
    for file in ["01.wav", "02.wav", "kord-trackinfo.json"] {
        mv(
            &hub.root,
            &format!("ArtA/One/{file}"),
            &format!("ArtA/Two/{file}"),
        );
    }
    hub.state.rescan_path("ArtB/Three").await.unwrap();
    scan(&hub).await;
    assert_eq!(titles(&hub.root, "ArtA/Two"), json!({ "01.wav": "First" }));
    assert_eq!(
        titles(&hub.root, "ArtB/Three"),
        json!({ "03.wav": "Third" })
    );
}

/// Two album folders swap names; only one has a sidecar.
#[tokio::test]
async fn the_file_of_an_album_when_folders_swap_names() {
    let hub = Hub::new("the-file-of-an-album-when-fo");
    put(&hub.root, "ArtA/One/01.wav", 1000);
    put(&hub.root, "ArtA/Two/01.wav", 2000);
    album_typed(&hub.root, "ArtA/One", "Label of One");
    scan(&hub).await;
    swap(&hub.root, "ArtA/One", "ArtA/Two");
    scan(&hub).await;
    assert_eq!(
        album_label(&hub.root, "ArtA/Two").as_deref(),
        Some("Label of One")
    );
    assert_eq!(album_label(&hub.root, "ArtA/One"), None);
    assert_eq!(labels(&hub), ["ArtA/One = -", "ArtA/Two = Label of One"]);
}

/// One album takes the name another one leaves; only the first has a sidecar.
#[tokio::test]
async fn the_file_of_an_album_when_folder_names_shift() {
    let hub = Hub::new("the-file-of-an-album-when-fo");
    put(&hub.root, "ArtA/One/01.wav", 1000);
    put(&hub.root, "ArtA/Two/01.wav", 2000);
    album_typed(&hub.root, "ArtA/One", "Label of One");
    scan(&hub).await;
    mv(&hub.root, "ArtA/Two", "ArtA/Three");
    mv(&hub.root, "ArtA/One", "ArtA/Two");
    scan(&hub).await;
    assert_eq!(
        album_label(&hub.root, "ArtA/Two").as_deref(),
        Some("Label of One")
    );
    assert_eq!(album_label(&hub.root, "ArtA/Three"), None);
    assert_eq!(labels(&hub), ["ArtA/Three = -", "ArtA/Two = Label of One"]);
}

/// The hub starts before the disk is mounted: its folder is there, and empty.
#[tokio::test]
async fn an_empty_mount_point_is_a_disk_that_is_away() {
    let hub = Hub::new("an-empty-mount-point-is-a-di");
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
async fn a_scan_cut_short_is_not_followed_yet() {
    let hub = Hub::new("a-scan-cut-short-is-not-foll");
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
async fn folders_swapped_and_files_renamed() {
    let hub = Hub::new("folders-swapped-and-files-re");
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
async fn an_album_renamed_and_renumbered() {
    let hub = Hub::new("an-album-renamed-and-renumbe");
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
async fn into_an_album_with_a_file_of_the_same_name() {
    let hub = Hub::new("into-an-album-with-a-file-of");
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
async fn following_twice_changes_nothing() {
    let hub = Hub::new("following-twice-changes-noth");
    for i in 1..=2 {
        put(&hub.root, &format!("ArtA/One/0{i}.wav"), 1000 * i);
    }
    typed(&hub.root, "ArtA/One", &[("01.wav", "a"), ("02.wav", "b")]);
    scan(&hub).await;
    mv(&hub.root, "ArtA/One/02.wav", "ArtA/One/03.wav");
    mv(&hub.root, "ArtA/One/01.wav", "ArtA/One/02.wav");
    scan_library(&hub.state.db, &hub.root).unwrap();
    assert!(rekord_core::moves::follow_in_sidecars(
        &hub.state.db,
        &hub.root
    ));
    let right = json!({ "02.wav": "a", "03.wav": "b" });
    assert_eq!(titles(&hub.root, "ArtA/One"), right);
    // The note is lost with the power.
    hub.state
        .db
        .set_moves_followed(&Default::default())
        .unwrap();
    rekord_core::moves::follow_moves(&hub.state.db, &hub.data, Some(&hub.root));
    assert_eq!(titles(&hub.root, "ArtA/One"), right);
}

/// An account made while a round waits for the disk never had the old names.
#[tokio::test]
async fn an_account_made_after_the_moves_has_nothing_to_follow() {
    let hub = Hub::new("an-account-made-after-the-mo");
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
    update_user_state(&hub.data, &kid, None, |s| {
        s.play_counts.insert("ArtA/One/01.wav".into(), json!(7));
    })
    .unwrap();
    scan(&hub).await;
    let state = load_user_state(&hub.data, &kid);
    assert_eq!(json!(state.play_counts), json!({ "ArtA/One/01.wav": 7 }));
}

/// The same when it was the scan that did not finish.
#[tokio::test]
async fn an_account_made_after_a_scan_cut_short_has_nothing_to_follow() {
    let hub = Hub::new("an-account-made-after-a-cut");
    for i in 1..=2 {
        put(&hub.root, &format!("ArtA/One/0{i}.wav"), 1000 * i);
    }
    scan(&hub).await;
    let plays = |account: &str| {
        update_user_state(&hub.data, account, None, |s| {
            s.play_counts.insert("ArtA/One/01.wav".into(), json!(7));
        })
        .unwrap();
    };
    plays("default");
    swap(&hub.root, "ArtA/One/01.wav", "ArtA/One/02.wav");
    scan_library(&hub.state.db, &hub.root).unwrap();
    let unfinished = "2021-01-01T00:00:00.000Z";
    hub.state
        .db
        .set_meta("unfinished_scan", unfinished)
        .unwrap();
    rekord_core::moves::follow_moves(&hub.state.db, &hub.data, Some(&hub.root));
    let kid = rekord_core::accounts::create_account(&hub.data, "Kid").unwrap();
    let kid = kid.created_account_id.unwrap();
    plays(&kid);
    scan(&hub).await;
    let now = |account: &str| json!(load_user_state(&hub.data, account).play_counts);
    assert_eq!(now("default"), json!({ "ArtA/One/02.wav": 7 }));
    assert_eq!(now(&kid), json!({ "ArtA/One/01.wav": 7 }));
}

/// Deleted and renumbered before one scan, nothing typed: what was the deleted
/// track's own must not go to the song that has its name now.
#[tokio::test]
async fn the_favorite_of_a_deleted_track_does_not_pass_on() {
    let hub = Hub::new("the-favorite-of-a-deleted-tr");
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
    assert_eq!(
        db.export_favorite_rel_paths("default").unwrap(),
        Vec::<String>::new()
    );
}

/// The same, in the sidecar.
#[tokio::test]
async fn nothing_is_left_of_the_deleted_track() {
    let hub = Hub::new("nothing-is-left-of-the-delet");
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
async fn fetched_values_of_a_deleted_track_do_not_hold_its_place() {
    let hub = Hub::new("fetched-values-of-a-deleted-");
    for i in 1..=3 {
        put(&hub.root, &format!("ArtA/One/0{i}.wav"), 1000 * i);
    }
    let rows = json!({
        "02.wav": { "genre": "Jazz", "source": "deezer" },
        "03.wav": { "title": "Third", "userEdited": ["title"] },
    });
    fs::write(
        hub.root.join("ArtA/One/kord-trackinfo.json"),
        rows.to_string(),
    )
    .unwrap();
    scan(&hub).await;
    let id = hub.state.db.track_id_by_rel("ArtA/One/03.wav").unwrap();
    fs::remove_file(hub.root.join("ArtA/One/02.wav")).unwrap();
    mv(&hub.root, "ArtA/One/03.wav", "ArtA/One/02.wav");
    scan(&hub).await;
    assert_eq!(hub.state.db.track_id_by_rel("ArtA/One/02.wav").unwrap(), id);
}

/// The sidecars of a backup go by the names of when it was made.
#[tokio::test]
async fn a_restore_that_finds_the_files_under_other_names() {
    let hub = Hub::new("restore-from");
    let back = Hub::new("restore-to");
    for hub in [&hub, &back] {
        put(&hub.root, "ArtA/One/01.wav", 1000);
        put(&hub.root, "ArtA/One/02.wav", 2000);
    }
    typed(&hub.root, "ArtA/One", &[("01.wav", "a"), ("02.wav", "b")]);
    scan(&hub).await;
    scan(&back).await;
    let db = &hub.state.db;
    let first = "ArtA/One/01.wav".to_string();
    db.merge_favorites_by_rel_paths("default", std::slice::from_ref(&first))
        .unwrap();
    let mix = db.create_playlist("default", "Mix").unwrap().id;
    let id = db.track_id_by_rel(&first).unwrap().unwrap();
    db.add_to_playlist("default", &mix, id).unwrap();
    update_user_state(&hub.data, "default", None, |s| {
        s.play_counts.insert(first.clone(), json!(7));
    })
    .unwrap();
    let (zip, _) = build_backup_zip(&hub.state).unwrap();
    // The hub was set up again on the music folder of the backup.
    swap(&hub.root, "ArtA/One/01.wav", "ArtA/One/02.wav");
    restore_backup_zip(&back.state, zip).await.unwrap();
    assert_eq!(
        titles(&hub.root, "ArtA/One"),
        json!({ "01.wav": "b", "02.wav": "a" })
    );
    assert_eq!(
        catalog(&back),
        ["ArtA/One/01.wav = b", "ArtA/One/02.wav = a"]
    );
    let state = load_user_state(&back.data, "default");
    assert_eq!(json!(state.play_counts), json!({ "ArtA/One/02.wav": 7 }));
    let db = &back.state.db;
    assert_eq!(
        db.export_favorite_rel_paths("default").unwrap(),
        ["ArtA/One/02.wav"]
    );
    let playlists = db.export_playlists_backup("default").unwrap();
    assert_eq!(playlists[0].tracks[0].rel_path, "ArtA/One/02.wav");
}

/// Only one of two folders whose files changed places is looked at: a download
/// that ends there.
#[tokio::test]
async fn a_scan_of_one_folder_leaves_what_came_from_another_to_the_library() {
    let ways: [&[(&str, &str)]; 3] = [
        // Changed places.
        &[("One/01", "away"), ("Two/01", "One/01"), ("away", "Two/01")],
        // Its own went on to a third.
        &[("One/01", "Three/09"), ("Two/01", "One/01")],
        // The one that came is replaced where it was.
        &[("Two/01", "One/09"), ("Two/02", "Two/01")],
    ];
    for (i, way) in ways.into_iter().enumerate() {
        let hub = Hub::new(&format!("one-folder-{i}"));
        for (folder, n) in [("One", 0), ("Two", 100), ("Three", 200)] {
            put(&hub.root, &format!("ArtA/{folder}/01.wav"), 1000 + n);
            put(&hub.root, &format!("ArtA/{folder}/02.wav"), 3000 + n);
            let (first, second) = (format!("{folder} 1"), format!("{folder} 2"));
            let rows = [("01.wav", first.as_str()), ("02.wav", second.as_str())];
            typed(&hub.root, &format!("ArtA/{folder}"), &rows);
        }
        scan(&hub).await;
        let mut want: std::collections::BTreeMap<String, String> = catalog(&hub)
            .iter()
            .map(|row| row.split_once(" = ").unwrap())
            .map(|(rel, title)| (rel.to_string(), title.to_string()))
            .collect();
        for (from, to) in way {
            let (from, to) = (format!("ArtA/{from}.wav"), format!("ArtA/{to}.wav"));
            mv(&hub.root, &from, &to);
            let title = want.remove(&from).unwrap();
            want.insert(to, title);
        }
        hub.state.rescan_path("ArtA/One").await.unwrap();
        hub.state.rescan_after_change().await.unwrap();
        let want: Vec<String> = want.iter().map(|(rel, t)| format!("{rel} = {t}")).collect();
        assert_eq!(catalog(&hub), want, "{way:?}");
    }
}

/// The same when the file that came is one nobody knows, and the one it took the
/// place of went where another was deleted.
#[tokio::test]
async fn a_scan_of_one_folder_gives_no_track_to_another_recording() {
    let hub = Hub::new("one-folder-new-file");
    put(&hub.root, "ArtA/One/01.wav", 1000);
    put(&hub.root, "ArtA/One/02.wav", 3000);
    put(&hub.root, "ArtA/Two/01.wav", 5000);
    typed(&hub.root, "ArtA/One", &[("01.wav", "First")]);
    scan(&hub).await;
    mv(&hub.root, "ArtA/One/01.wav", "ArtA/Two/01.wav");
    put(&hub.root, "ArtA/One/01.wav", 7000);
    hub.state.rescan_path("ArtA/One").await.unwrap();
    hub.state.rescan_after_change().await.unwrap();
    let now = [
        "ArtA/One/01.wav = 01",
        "ArtA/One/02.wav = 02",
        "ArtA/Two/01.wav = First",
    ];
    assert_eq!(catalog(&hub), now);
}

async fn moved(hub: &Hub, rel: &str) -> Value {
    let body = json!({ "relPaths": [rel] });
    let uri = "/api/v1/library/moved?accountId=default";
    let res = hub.send(req(Method::POST, uri).json(body).build()).await;
    res.json()["data"]["moved"].clone()
}

#[tokio::test]
async fn where_a_file_went_is_forgotten_when_another_takes_its_place() {
    let hub = Hub::new("moved-stale");
    put(&hub.root, "ArtA/One/01.wav", 1000);
    put(&hub.root, "ArtA/One/02.wav", 3000);
    scan(&hub).await;
    mv(&hub.root, "ArtA/One/01.wav", "ArtA/One/1.wav");
    scan(&hub).await;
    let went = json!({ "ArtA/One/01.wav": "ArtA/One/1.wav" });
    assert_eq!(moved(&hub, "ArtA/One/01.wav").await, went);
    put(&hub.root, "ArtA/One/01.wav", 5000);
    scan(&hub).await;
    fs::remove_file(hub.root.join("ArtA/One/01.wav")).unwrap();
    scan(&hub).await;
    assert_eq!(moved(&hub, "ArtA/One/01.wav").await, json!({}));
}

/// Rounds of another version of the hub, or broken ones.
#[tokio::test]
async fn rounds_that_cannot_be_read_do_not_hold_the_next_ones() {
    for (i, rounds) in [
        "not json",
        r#"{ "tracks": 1 }"#,
        r#"[{ "tracks": [{ "old": "X/Y/1.wav", "new": "X/Y/2.wav", "album": "", "artist": "" }] }]"#,
    ]
    .into_iter()
    .enumerate()
    {
        let hub = Hub::new(&format!("rounds-{i}"));
        put(&hub.root, "ArtA/One/01.wav", 1000);
        typed(&hub.root, "ArtA/One", &[("01.wav", "First")]);
        scan(&hub).await;
        update_user_state(&hub.data, "default", None, |s| {
            s.play_counts.insert("ArtA/One/01.wav".into(), json!(7));
        })
        .unwrap();
        let db = &hub.state.db;
        db.set_meta("pending_moves", rounds).unwrap();
        let followed = r#"{ "default": 1, "/sidecars": 1 }"#;
        db.set_meta("pending_moves_followed", followed).unwrap();
        mv(&hub.root, "ArtA/One/01.wav", "ArtA/One/1.wav");
        scan(&hub).await;
        assert_eq!(titles(&hub.root, "ArtA/One"), json!({ "1.wav": "First" }));
        let state = load_user_state(&hub.data, "default");
        assert_eq!(json!(state.play_counts), json!({ "ArtA/One/1.wav": 7 }));
        assert!(db.pending_moves().unwrap().0.is_empty());
    }
}

/// A folder renamed with all in it has the right sidecar already.
#[tokio::test]
async fn a_folder_with_another_name_is_not_written_again() {
    let hub = Hub::new("untouched");
    put(&hub.root, "ArtA/One/01.wav", 1000);
    typed(&hub.root, "ArtA/One", &[("01.wav", "First")]);
    album_typed(&hub.root, "ArtA/One", "Label");
    scan(&hub).await;
    let stamp = |folder: &str| {
        ["kord-trackinfo.json", "kord-albuminfo.json"].map(|name| {
            let path = hub.root.join(folder).join(name);
            (fs::read(&path).unwrap(), modified(&path))
        })
    };
    let before = stamp("ArtA/One");
    mv(&hub.root, "ArtA/One", "ArtA/Two");
    scan(&hub).await;
    assert!(before == stamp("ArtA/Two"));
    assert_eq!(catalog(&hub), ["ArtA/Two/01.wav = First"]);
}

fn modified(path: &Path) -> SystemTime {
    fs::metadata(path).unwrap().modified().unwrap()
}

/// Music the hub may only read: nothing to wait for.
#[cfg(unix)]
#[tokio::test]
async fn a_folder_that_cannot_be_written_does_not_hold_the_others() {
    use std::os::unix::fs::PermissionsExt;
    let hub = Hub::new("read-only");
    put(&hub.root, "ArtA/One/01.wav", 1000);
    put(&hub.root, "ArtA/Two/01.wav", 2000);
    typed(&hub.root, "ArtA/One", &[("01.wav", "First")]);
    typed(&hub.root, "ArtA/Two", &[("01.wav", "Second")]);
    scan(&hub).await;
    mv(&hub.root, "ArtA/One/01.wav", "ArtA/One/1.wav");
    mv(&hub.root, "ArtA/Two/01.wav", "ArtA/Two/1.wav");
    let one = hub.root.join("ArtA/One");
    let allow = |mode| fs::set_permissions(&one, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o555);
    scan(&hub).await;
    allow(0o755);
    assert_eq!(titles(&hub.root, "ArtA/Two"), json!({ "1.wav": "Second" }));
    assert!(hub.state.db.pending_moves().unwrap().0.is_empty());
}
