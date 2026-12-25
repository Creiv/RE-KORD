//! What was typed and chosen stays with its songs: backups restored on a library that
//! is not the one of then, and folders that change in ways a scan sees only in part.

#[path = "http_support/mod.rs"]
mod support;

use axum::http::{Method, StatusCode};
use rekord_core::backup::{build_backup_zip, restore_backup_zip};
use rekord_core::scan::ScanMode;
use rekord_core::user_state;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use support::{req, Hub};

const HEADER: &str = "x-rekord-access-key";

fn song(artist: &str, album: &str, title: &str, size: usize) -> Vec<u8> {
    let synchsafe = |n: usize| [21, 14, 7, 0].map(|shift| (n >> shift) as u8 & 127);
    let mut tags = Vec::new();
    for (id, text) in [("TPE1", artist), ("TALB", album), ("TIT2", title)] {
        tags.extend_from_slice(id.as_bytes());
        tags.extend_from_slice(&synchsafe(text.len() + 1));
        tags.extend_from_slice(&[0, 0, 3]);
        tags.extend_from_slice(text.as_bytes());
    }
    let mut out = b"ID3\x04\x00\x00".to_vec();
    out.extend_from_slice(&synchsafe(tags.len()));
    out.extend_from_slice(&tags);
    for _ in 0..40 + size {
        out.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        out.extend_from_slice(&[0u8; 413]);
    }
    out
}

struct Dev {
    hub: Hub,
    key: String,
}

impl Dev {
    fn phone(tag: &str) -> Self {
        let (hub, key) = Hub::lite(tag);
        Self { hub, key }
    }
    fn computer(tag: &str) -> Self {
        Self {
            hub: Hub::new(tag),
            key: String::new(),
        }
    }
    fn put(&self, rel: &str, artist: &str, album: &str, title: &str, size: usize) {
        self.hub.file(rel, &song(artist, album, title, size));
    }
    async fn scan(&self) {
        self.hub
            .state
            .run_scan_mode(ScanMode::Incremental)
            .await
            .unwrap();
    }
    async fn save(&self, uri: &str, body: Value) {
        let mut r = req(Method::POST, uri);
        if !self.key.is_empty() {
            r = r.header(HEADER, &self.key);
        }
        let res = self.hub.send(r.json(body).build()).await;
        assert_eq!(res.status, StatusCode::OK, "{uri}: {}", res.json());
    }
    async fn label(&self, album: &str, label: &str) {
        let body = json!({ "albumPath": album, "patch": { "label": label } });
        self.save("/api/v1/album-info/save", body).await;
    }
    async fn title(&self, rel: &str, title: &str) {
        let body = json!({ "relPath": rel, "patch": { "title": title } });
        self.save("/api/v1/track-info/save", body).await;
    }
    fn mv(&self, from: &str, to: &str) {
        let to = self.hub.root.join(to);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::rename(self.hub.root.join(from), to).unwrap();
    }
    fn all(&self, sql: &str) -> BTreeMap<String, String> {
        let read = |c: &rusqlite::Connection| {
            let mut stmt = c.prepare(sql)?;
            let rows = stmt.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                ))
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        };
        self.hub.state.db.with_conn(read).unwrap()
    }
    fn labels(&self) -> BTreeMap<String, String> {
        self.all("SELECT folder_key, label FROM albums")
    }
    fn titles(&self) -> BTreeMap<String, String> {
        self.all("SELECT rel_path, title FROM tracks")
    }
    fn zip(&self) -> Vec<u8> {
        build_backup_zip(&self.hub.state).unwrap().0
    }
    async fn restore(&self, zip: &[u8]) {
        restore_backup_zip(&self.hub.state, zip).await.unwrap();
    }
    /// The music is not where the backup says it was.
    fn away(&self) {
        std::fs::rename(&self.hub.root, self.hub.base.join("gone")).unwrap();
    }
    fn copy_to(&self, other: &Self) {
        for rel in self.titles().keys() {
            let body = std::fs::read(self.hub.root.join(rel)).unwrap();
            other.hub.file(rel, &body);
        }
    }
    fn like(&self, who: &str, rel: &str) {
        let id = self.hub.state.db.track_id_by_rel(rel).unwrap().unwrap();
        self.hub.state.db.add_favorite(who, id).unwrap();
    }
    fn favorites(&self, who: &str) -> Vec<String> {
        self.hub.state.db.export_favorite_rel_paths(who).unwrap()
    }
    fn count(&self, who: &str, rel: &str, n: u64) {
        user_state::update_user_state(&self.hub.data, who, None, |s| {
            s.play_counts.insert(rel.into(), json!(n));
        })
        .unwrap();
    }
    fn plays(&self, who: &str) -> Value {
        json!(user_state::load_user_state(&self.hub.data, who).play_counts)
    }
}

fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

/// The album of the backup and the one of this phone have a folder with the same name
/// (`Greatest Hits`), each with its own songs and file names.
#[tokio::test]
async fn an_album_of_another_artist_in_a_folder_with_the_same_name() {
    let old = Dev::phone("whose-is-same-folder-old");
    old.put(
        "Music/Greatest Hits/01 Killer Queen.mp3",
        "Queen",
        "Greatest Hits",
        "Killer Queen",
        150,
    );
    old.put(
        "Music/Greatest Hits/02 Bicycle Race.mp3",
        "Queen",
        "Greatest Hits",
        "Bicycle Race",
        350,
    );
    old.scan().await;
    old.label("Queen/Greatest Hits", "EMI (typed)").await;
    let zip = old.zip();
    old.away();
    let phone = Dev::phone("whose-is-same-folder");
    phone.put(
        "Music/Greatest Hits/01 SOS.mp3",
        "Abba",
        "Greatest Hits",
        "SOS",
        550,
    );
    phone.put(
        "Music/Greatest Hits/02 Fernando.mp3",
        "Abba",
        "Greatest Hits",
        "Fernando",
        750,
    );
    phone.scan().await;
    phone.restore(&zip).await;
    assert_eq!(phone.labels(), map(&[("Abba/Greatest Hits", "")]));
    phone.scan().await;
    assert_eq!(phone.labels(), map(&[("Abba/Greatest Hits", "")]));
}

/// The same, and the album of this phone has details of its own.
#[tokio::test]
async fn the_details_typed_here_for_an_album_whose_folder_has_the_same_name() {
    let old = Dev::phone("whose-is-same-folder-b-old");
    old.put(
        "Music/Greatest Hits/01 Killer Queen.mp3",
        "Queen",
        "Greatest Hits",
        "Killer Queen",
        150,
    );
    old.scan().await;
    old.label("Queen/Greatest Hits", "EMI (typed)").await;
    let zip = old.zip();
    old.away();
    let phone = Dev::phone("whose-is-same-folder-b");
    phone.put(
        "Music/Greatest Hits/01 SOS.mp3",
        "Abba",
        "Greatest Hits",
        "SOS",
        550,
    );
    phone.scan().await;
    phone.label("Abba/Greatest Hits", "Polar (typed)").await;
    phone.restore(&zip).await;
    phone.scan().await;
    assert_eq!(
        phone.labels(),
        map(&[("Abba/Greatest Hits", "Polar (typed)")])
    );
    // A hub that only has the music folder.
    let raw = std::fs::read_to_string(
        phone
            .hub
            .root
            .join("Music/Greatest Hits/kord-albuminfo.json"),
    )
    .unwrap();
    assert!(raw.contains("Polar (typed)"), "{raw}");
}

/// 5.4 backup: no songs, no moves_followed.
fn as_5_4(zip: &[u8]) -> Vec<u8> {
    use std::io::{Read, Write};
    let mut from = zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap();
    let mut out = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for i in 0..from.len() {
        let mut f = from.by_index(i).unwrap();
        let name = f.name().unwrap().to_string();
        let mut body = Vec::new();
        f.read_to_end(&mut body).unwrap();
        if name.ends_with("excluded-albums.json")
            || name.starts_with("hub/songs")
            || name.starts_with("hub/podcasts")
        {
            continue;
        }
        if name.ends_with("user-state.json") || name.ends_with("library-selection.json") {
            let mut v: Value = serde_json::from_slice(&body).unwrap();
            let had = v.as_object_mut().unwrap();
            had.remove("moves_followed");
            had.remove("movesFollowed");
            body = serde_json::to_vec(&v).unwrap();
        }
        out.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        out.write_all(&body).unwrap();
    }
    out.finish().unwrap().into_inner()
}

/// A backup of 5.4, then the update, a folder that gets another name, and the restore.
async fn backup_of_5_4(tag: &str, scanned: bool) {
    let hub = Dev::computer(tag);
    hub.put("Low/Trust/01.mp3", "Low", "Trust", "Canada", 150);
    hub.put("Abba/Gold/01.mp3", "Abba", "Gold", "Fernando", 350);
    hub.scan().await;
    hub.like("default", "Low/Trust/01.mp3");
    hub.count("default", "Low/Trust/01.mp3", 7);
    let zip = as_5_4(&hub.zip());
    hub.mv("Low/Trust", "Low/Trust (2002)");
    if scanned {
        hub.scan().await;
        assert_eq!(
            hub.favorites("default"),
            ["Low/Trust (2002)/01.mp3"],
            "before"
        );
    }
    hub.restore(&zip).await;
    hub.scan().await;
    assert_eq!(hub.favorites("default"), ["Low/Trust (2002)/01.mp3"]);
    assert_eq!(hub.plays("default"), json!({"Low/Trust (2002)/01.mp3": 7}));
}
#[tokio::test]
async fn a_backup_of_5_4_after_a_folder_was_renamed() {
    backup_of_5_4("whose-is-54-a", true).await;
}
#[tokio::test]
async fn a_backup_of_5_4_and_a_folder_renamed_just_now() {
    backup_of_5_4("whose-is-54-b", false).await;
}
/// Restored where it was made: all is there, twice.
#[tokio::test]
async fn a_backup_of_5_4_where_it_was_made() {
    let hub = Dev::computer("whose-is-54-c");
    hub.put("Low/Trust/01.mp3", "Low", "Trust", "Canada", 150);
    hub.put("Abba/Gold/01.mp3", "Abba", "Gold", "Fernando", 350);
    hub.scan().await;
    hub.like("default", "Low/Trust/01.mp3");
    hub.count("default", "Low/Trust/01.mp3", 7);
    hub.title("Low/Trust/01.mp3", "Canada (typed)").await;
    hub.label("Low/Trust", "Kranky").await;
    let kid = hub.kid(&["Low/Trust"]);
    let zip = as_5_4(&hub.zip());
    let new = Dev::computer("whose-is-54-c-new");
    std::fs::remove_dir_all(&new.hub.root).unwrap();
    for name in ["Low/Trust/01.mp3", "Abba/Gold/01.mp3"] {
        new.hub
            .file(name, &std::fs::read(hub.hub.root.join(name)).unwrap());
    }
    hub.restore(&zip).await;
    hub.away();
    new.restore(&zip).await;
    new.restore(&zip).await;
    assert_eq!(new.favorites("default"), ["Low/Trust/01.mp3"]);
    assert_eq!(new.plays("default"), json!({"Low/Trust/01.mp3": 7}));
    assert_eq!(
        new.titles(),
        map(&[
            ("Abba/Gold/01.mp3", "Fernando"),
            ("Low/Trust/01.mp3", "Canada (typed)")
        ])
    );
    assert_eq!(
        new.labels(),
        map(&[("Abba/Gold", ""), ("Low/Trust", "Kranky")])
    );
    assert_eq!(new.sees(&kid).await, ["Canada (typed)"]);
}

/// The cover of an album of another phone, in a folder with the same name.
#[tokio::test]
async fn the_cover_of_this_phone_in_a_folder_with_the_same_name() {
    for name in ["01.mp3", "01 SOS.mp3"] {
        let old = Dev::phone("whose-is-cover-old");
        old.put(
            "Music/Greatest Hits/01.mp3",
            "Queen",
            "Greatest Hits",
            "Killer Queen",
            150,
        );
        old.hub
            .file("Music/Greatest Hits/cover.jpg", b"\xFF\xD8\xFFqueen");
        old.scan().await;
        let zip = old.zip();
        old.away();
        let phone = Dev::phone("whose-is-cover");
        phone.put(
            &format!("Music/Greatest Hits/{name}"),
            "Abba",
            "Greatest Hits",
            "SOS",
            550,
        );
        phone
            .hub
            .file("Music/Greatest Hits/cover.jpg", b"\xFF\xD8\xFFabba");
        phone.scan().await;
        phone.restore(&zip).await;
        let cover = std::fs::read(phone.hub.root.join("Music/Greatest Hits/cover.jpg")).unwrap();
        assert_eq!(String::from_utf8_lossy(&cover[3..]), "abba", "{name}");
    }
}

/// An album left out of the shuffle, on a hub that found the albums in another order.
#[tokio::test]
async fn an_album_left_out_of_the_shuffle_on_a_new_hub() {
    let old = Dev::computer("whose-is-excluded-old");
    old.put("Low/Trust/01.mp3", "Low", "Trust", "Canada", 150);
    old.scan().await;
    old.put("Abba/Gold/01.mp3", "Abba", "Gold", "Fernando", 350);
    old.scan().await;
    let id_of = |dev: &Dev, key: &str| {
        let list = dev.hub.state.db.list_albums().unwrap();
        list.iter().find(|a| a.folder_key == key).unwrap().id
    };
    let trust = id_of(&old, "Low/Trust");
    user_state::update_user_state(&old.hub.data, "default", None, |s| {
        s.excluded_album_ids = vec![trust];
    })
    .unwrap();
    let zip = old.zip();
    // One of before does not say which album the number is: here it is another.
    let new = Dev::computer("whose-is-excluded-5-4");
    old.copy_to(&new);
    let gone = old.hub.base.join("gone");
    old.away();
    new.restore(&as_5_4(&zip)).await;
    let state = user_state::load_user_state(&new.hub.data, "default");
    assert!(state.excluded_album_ids.is_empty());
    std::fs::rename(gone, &old.hub.root).unwrap();

    let new = Dev::computer("whose-is-excluded-new");
    std::fs::remove_dir_all(&new.hub.root).unwrap();
    std::fs::rename(&old.hub.root, &new.hub.root).unwrap();
    new.scan().await;
    new.restore(&zip).await;
    let state = user_state::load_user_state(&new.hub.data, "default");
    let list = new.hub.state.db.list_albums().unwrap();
    let out: Vec<&str> = list
        .iter()
        .filter(|a| state.excluded_album_ids.contains(&a.id))
        .map(|a| a.folder_key.as_str())
        .collect();
    assert_eq!(out, ["Low/Trust"]);
}

impl Dev {
    fn kid(&self, albums: &[&str]) -> String {
        use rekord_core::selection::{write_library_selection, LibrarySelection};
        let kid = rekord_core::accounts::create_account(&self.hub.data, "Kid").unwrap();
        let kid = kid.created_account_id.unwrap();
        let chosen = LibrarySelection {
            albums: albums.iter().map(|a| a.to_string()).collect(),
            ..Default::default()
        };
        write_library_selection(&self.hub.data, &kid, &chosen).unwrap();
        kid
    }
    /// Titles of what an account sees.
    async fn sees(&self, who: &str) -> Vec<String> {
        let uri = format!("/api/v1/library/tracks-page?limit=100&accountId={who}");
        let mut r = req(Method::GET, &uri);
        if !self.key.is_empty() {
            r = r.header(HEADER, &self.key);
        }
        let res = self.hub.send(r.build()).await;
        assert_eq!(res.status, StatusCode::OK, "{}", res.json());
        let page = res.json();
        let mut out: Vec<String> = page["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["title"].as_str().unwrap().to_string())
            .collect();
        out.sort();
        out
    }
}

/// Two albums swap names after the backup; one of them is all that an account may see.
async fn swapped_with_a_choice(tag: &str, files: [&str; 2], scanned: bool) {
    let hub = Dev::computer(tag);
    hub.put(
        &format!("Mix/Kids/{}", files[0]),
        "Low",
        "Kids",
        "Lullaby",
        150,
    );
    hub.put(
        &format!("Mix/Grown/{}", files[1]),
        "Abba",
        "Grown",
        "Explicit",
        350,
    );
    hub.scan().await;
    let kid = hub.kid(&["Mix/Kids"]);
    assert_eq!(hub.sees(&kid).await, ["Lullaby"]);
    let zip = hub.zip();
    hub.mv("Mix/Kids", "away");
    hub.mv("Mix/Grown", "Mix/Kids");
    hub.mv("away", "Mix/Grown");
    if scanned {
        hub.scan().await;
        assert_eq!(hub.sees(&kid).await, ["Lullaby"], "after the scan");
    }
    hub.restore(&zip).await;
    assert_eq!(hub.sees(&kid).await, ["Lullaby"], "after the restore");
}

#[tokio::test]
async fn a_choice_and_albums_that_swapped_names() {
    for files in [["01.mp3", "01.mp3"], ["01 Lullaby.mp3", "01 Explicit.mp3"]] {
        for scanned in [true, false] {
            swapped_with_a_choice("choice-swap", files, scanned).await;
        }
    }
}

/// Another album has the name since, and the chosen one is elsewhere.
#[tokio::test]
async fn a_choice_whose_folder_is_another_album_since() {
    let hub = Dev::computer("whose-is-choice-e");
    hub.put("Mix/Kids/01 Lullaby.mp3", "Low", "Kids", "Lullaby", 150);
    hub.scan().await;
    let kid = hub.kid(&["Mix/Kids"]);
    let zip = hub.zip();
    hub.mv("Mix/Kids", "Mix/Kids (old)");
    hub.scan().await;
    hub.put("Mix/Kids/01 Explicit.mp3", "Abba", "Grown", "Explicit", 350);
    hub.scan().await;
    assert_eq!(hub.sees(&kid).await, ["Lullaby"], "before");
    hub.restore(&zip).await;
    assert_eq!(hub.sees(&kid).await, ["Lullaby"], "after");
}

/// The library copied to the phone as it is on the computer, where the folder of an
/// album has the year in its name.
#[tokio::test]
async fn a_chosen_album_on_a_phone_with_the_same_folders() {
    let old = Dev::computer("whose-is-choice-pc");
    old.put(
        "Low/2002 - Trust/01 Canada.mp3",
        "Low",
        "Trust",
        "Canada",
        150,
    );
    old.put("Abba/Gold/01 SOS.mp3", "Abba", "Gold", "SOS", 350);
    old.scan().await;
    let kid = old.kid(&["Low/2002 - Trust"]);
    let zip = old.zip();
    let phone = Dev::phone("whose-is-choice-phone");
    std::fs::remove_dir_all(&phone.hub.root).unwrap();
    std::fs::rename(&old.hub.root, &phone.hub.root).unwrap();
    phone.scan().await;
    phone.restore(&zip).await;
    assert_eq!(phone.sees(&kid).await, ["Canada"]);
}

/// Same, in another folder of the phone; then back to the computer.
#[tokio::test]
async fn a_chosen_album_to_a_phone_and_back() {
    let old = Dev::computer("whose-is-choice-pc2");
    old.put(
        "Low/2002 - Trust/01 Canada.mp3",
        "Low",
        "Trust",
        "Canada",
        150,
    );
    old.put("Abba/Gold/01 SOS.mp3", "Abba", "Gold", "SOS", 350);
    old.scan().await;
    let kid = old.kid(&["Low/2002 - Trust"]);
    let zip = old.zip();
    let gone = old.hub.base.join("gone");
    let phone = Dev::phone("whose-is-choice-phone2");
    for rel in ["Low/2002 - Trust/01 Canada.mp3", "Abba/Gold/01 SOS.mp3"] {
        let body = std::fs::read(old.hub.root.join(rel)).unwrap();
        phone.hub.file(&format!("Music/{rel}"), &body);
    }
    old.away();
    phone.restore(&zip).await;
    assert_eq!(phone.sees(&kid).await, ["Canada"], "on the phone");
    let zip = phone.zip();
    phone.away();
    std::fs::rename(gone, &old.hub.root).unwrap();
    old.restore(&zip).await;
    assert_eq!(old.sees(&kid).await, ["Canada"], "back on the computer");
}

/// Two albums with details swap names, are scanned, and an older backup is restored.
#[tokio::test]
async fn details_and_cover_of_albums_that_swapped_names() {
    for files in [["01.mp3", "01.mp3"], ["01 Lullaby.mp3", "01 Explicit.mp3"]] {
        let hub = Dev::computer("whose-is-swap-details");
        hub.put(
            &format!("Mix/One/{}", files[0]),
            "Low",
            "One",
            "Lullaby",
            150,
        );
        hub.put(
            &format!("Mix/Two/{}", files[1]),
            "Abba",
            "Two",
            "Explicit",
            350,
        );
        hub.hub.file("Mix/One/cover.jpg", b"\xFF\xD8\xFFone");
        hub.hub.file("Mix/Two/cover.jpg", b"\xFF\xD8\xFFtwo");
        hub.scan().await;
        hub.label("Mix/One", "Label of One").await;
        let zip = hub.zip();
        hub.mv("Mix/One", "away");
        hub.mv("Mix/Two", "Mix/One");
        hub.mv("away", "Mix/Two");
        hub.scan().await;
        assert_eq!(
            hub.labels(),
            map(&[("Mix/One", ""), ("Mix/Two", "Label of One")]),
            "before, {files:?}"
        );
        hub.restore(&zip).await;
        let cover = |dir: &str| {
            String::from_utf8_lossy(
                &std::fs::read(hub.hub.root.join(dir).join("cover.jpg")).unwrap()[3..],
            )
            .into_owned()
        };
        assert_eq!(
            hub.labels(),
            map(&[("Mix/One", ""), ("Mix/Two", "Label of One")]),
            "after, {files:?}"
        );
        assert_eq!(
            (cover("Mix/One"), cover("Mix/Two")),
            ("two".into(), "one".into()),
            "{files:?}"
        );
    }
}

/// The hub is set up again (new data folder) on the same music folder, which has
/// changed since the backup.
async fn set_up_again(tag: &str, scanned: bool, files: [&str; 2]) {
    let old = Dev::computer(&format!("{tag}-old"));
    old.put(
        &format!("Mix/One/{}", files[0]),
        "Low",
        "One",
        "Lullaby",
        150,
    );
    old.put(
        &format!("Mix/Two/{}", files[1]),
        "Abba",
        "Two",
        "Explicit",
        350,
    );
    old.scan().await;
    old.label("Mix/One", "Label of One").await;
    old.label("Mix/Two", "Label of Two").await;
    old.title(&format!("Mix/One/{}", files[0]), "Typed of One")
        .await;
    old.title(&format!("Mix/Two/{}", files[1]), "Typed of Two")
        .await;
    let zip = old.zip();
    // Since then: a song more, with a title typed, and two folders that swap names.
    old.put("Mix/One/05.mp3", "Low", "One", "Late", 550);
    old.scan().await;
    old.title("Mix/One/05.mp3", "Typed later").await;
    old.mv("Mix/One", "away");
    old.mv("Mix/Two", "Mix/One");
    old.mv("away", "Mix/Two");
    old.scan().await;
    let (labels, titles) = (old.labels(), old.titles());
    assert_eq!(
        labels,
        map(&[("Mix/One", "Label of Two"), ("Mix/Two", "Label of One")])
    );
    let new = Dev::computer(&format!("{tag}-new"));
    std::fs::remove_dir_all(&new.hub.root).unwrap();
    std::fs::rename(&old.hub.root, &new.hub.root).unwrap();
    if scanned {
        new.scan().await;
        assert_eq!(
            (new.labels(), new.titles()),
            (labels.clone(), titles.clone()),
            "before"
        );
    }
    new.restore(&zip).await;
    assert_eq!((new.labels(), new.titles()), (labels, titles), "after");
}

#[tokio::test]
async fn a_hub_that_is_set_up_again_on_a_library_that_changed() {
    for files in [["01.mp3", "01.mp3"], ["01 Lullaby.mp3", "01 Explicit.mp3"]] {
        for scanned in [true, false] {
            set_up_again("set-up-again", scanned, files).await;
        }
    }
}

/// Nothing moved: only a song added after the backup, with a title typed, and the hub
/// set up again (`--restore-zip` on an empty data folder).
#[tokio::test]
async fn what_was_typed_after_the_backup_for_a_new_song_on_an_empty_hub() {
    let old = Dev::computer("whose-is-later-old");
    old.put("Mix/One/01.mp3", "Low", "One", "Lullaby", 150);
    old.scan().await;
    old.title("Mix/One/01.mp3", "Typed").await;
    let zip = old.zip();
    old.put("Mix/One/05.mp3", "Low", "One", "Late", 550);
    old.scan().await;
    old.title("Mix/One/05.mp3", "Typed later").await;
    let new = Dev::computer("whose-is-later-new");
    std::fs::remove_dir_all(&new.hub.root).unwrap();
    std::fs::rename(&old.hub.root, &new.hub.root).unwrap();
    new.restore(&zip).await;
    assert_eq!(
        new.titles(),
        map(&[
            ("Mix/One/01.mp3", "Typed"),
            ("Mix/One/05.mp3", "Typed later")
        ])
    );
}

#[cfg(unix)]
fn mode(root: &std::path::Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let mut dirs = vec![root.to_path_buf()];
    let mut all = Vec::new();
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            if e.path().is_dir() {
                dirs.push(e.path());
            }
        }
        all.push(d);
    }
    for d in all {
        std::fs::set_permissions(d, std::fs::Permissions::from_mode(mode)).unwrap();
    }
}

/// A music folder that can only be read, where the hub has seen files change names;
/// then a backup of another hub with the same music and what was typed there.
#[cfg(unix)]
#[tokio::test]
async fn details_of_a_backup_where_nothing_can_be_written() {
    for moved in [false, true] {
        let old = Dev::computer("whose-is-ro-old");
        for (name, title, n) in [
            ("01.mp3", "Lullaby", 150),
            ("02.mp3", "Night", 350),
            ("03.mp3", "Dawn", 550),
        ] {
            old.put(&format!("Low/Trust/{name}"), "Low", "Trust", title, n);
        }
        old.scan().await;
        // A row of before the hub that can only read.
        old.title("Low/Trust/03.mp3", "Dawn (typed)").await;
        let new = Dev::computer("whose-is-ro-new");
        for name in ["01.mp3", "02.mp3", "03.mp3", "kord-trackinfo.json"] {
            let body = std::fs::read(old.hub.root.join("Low/Trust").join(name)).unwrap();
            new.hub.file(&format!("Low/Trust/{name}"), &body);
        }
        new.scan().await;
        if moved {
            // On both, the same change of names.
            for dev in [&old, &new] {
                dev.mv("Low/Trust/03.mp3", "Low/Trust/04.mp3");
            }
        }
        mode(&new.hub.root, 0o555);
        new.scan().await;
        old.scan().await;
        old.title("Low/Trust/01.mp3", "Lullaby (typed)").await;
        old.label("Low/Trust", "Kranky (typed)").await;
        let zip = old.zip();
        old.away();
        let done = restore_backup_zip(&new.hub.state, &zip).await;
        let (titles, labels) = (new.titles(), new.labels());
        new.scan().await;
        let after = (new.titles(), new.labels());
        mode(&new.hub.root, 0o755);
        done.unwrap();
        let last = if moved {
            "Low/Trust/04.mp3"
        } else {
            "Low/Trust/03.mp3"
        };
        let want = (
            map(&[
                ("Low/Trust/01.mp3", "Lullaby (typed)"),
                ("Low/Trust/02.mp3", "Night"),
                (last, "Dawn (typed)"),
            ]),
            map(&[("Low/Trust", "Kranky (typed)")]),
        );
        assert_eq!((titles, labels), want, "moved {moved}");
        assert_eq!(after, want, "moved {moved}, after a scan");
    }
}

impl Dev {
    /// `Low/Trust`: four songs, each with a typed title, and a label.
    async fn with_trust(tag: &str, lite: bool) -> Self {
        let dev = if lite {
            Self::phone(tag)
        } else {
            Self::computer(tag)
        };
        for n in 1..=4 {
            let rel = format!("Low/Trust/{n:02}.mp3");
            dev.put(&rel, "Low", "Trust", &format!("Song {n}"), 100 * n);
        }
        // Without other music an empty folder looks like a disk that is away.
        for n in 5..=7 {
            let rel = format!("Abba/Gold/{n:02}.mp3");
            dev.put(&rel, "Abba", "Gold", &format!("Song {n}"), 100 * n);
        }
        dev.scan().await;
        for n in 1..=4 {
            let rel = format!("Low/Trust/{n:02}.mp3");
            dev.title(&rel, &format!("Typed {n}")).await;
        }
        dev.label("Low/Trust", "Kranky").await;
        dev
    }
    fn json(&self, rel: &str) -> Value {
        let raw = std::fs::read(self.hub.root.join(rel)).unwrap_or_default();
        serde_json::from_slice(&raw).unwrap_or_default()
    }
}

/// A better copy, in another format and some milliseconds longer: the title is in no
/// tag.
#[tokio::test]
async fn a_better_copy_of_a_song_with_a_typed_title() {
    let dev = Dev::with_trust("better-copy", false).await;
    dev.like("default", "Low/Trust/01.mp3");
    std::fs::remove_file(dev.hub.root.join("Low/Trust/01.mp3")).unwrap();
    dev.put("Low/Trust/01.aac", "Low", "Trust", "Song 1", 101);
    dev.scan().await;
    assert_eq!(dev.favorites("default"), ["Low/Trust/01.aac"]);
    assert_eq!(dev.titles()["Low/Trust/01.aac"], "Typed 1");
}

/// Another song, that has the name of the one it takes the place of.
#[tokio::test]
async fn another_song_in_another_format_is_no_copy() {
    let dev = Dev::with_trust("no-copy", false).await;
    dev.like("default", "Low/Trust/01.mp3");
    std::fs::remove_file(dev.hub.root.join("Low/Trust/01.mp3")).unwrap();
    dev.put("Low/Trust/01.aac", "Low", "Trust", "Else", 260);
    dev.scan().await;
    assert_eq!(dev.titles()["Low/Trust/01.aac"], "Else");
}

/// Big files going to another folder, and a scan in the middle.
#[tokio::test]
async fn an_album_that_moves_across_two_scans() {
    let dev = Dev::with_trust("two-scans", false).await;
    for half in [[1, 2], [3, 4]] {
        for n in half {
            let name = format!("{n:02}.mp3");
            dev.mv(&format!("Low/Trust/{name}"), &format!("Low/New/{name}"));
        }
        dev.scan().await;
    }
    assert_eq!(dev.titles()["Low/New/01.mp3"], "Typed 1");
    assert_eq!(dev.labels()["Low/New"], "Kranky");
    assert_eq!(dev.json("Low/New/kord-albuminfo.json")["label"], "Kranky");
}

/// The same, but the new folder has got a label of its own meanwhile.
#[tokio::test]
async fn an_album_that_moves_into_one_with_details() {
    let dev = Dev::with_trust("two-scans-own", false).await;
    dev.mv("Low/Trust/01.mp3", "Low/New/01.mp3");
    dev.scan().await;
    dev.label("Low/New", "Mine").await;
    for n in 2..=4 {
        let name = format!("{n:02}.mp3");
        dev.mv(&format!("Low/Trust/{name}"), &format!("Low/New/{name}"));
    }
    dev.scan().await;
    assert_eq!(dev.labels()["Low/New"], "Mine");
}

/// A row of RE-KORD 4 (`source: manual`, and no list of what is typed) gets what was
/// found since: that is not typed.
#[tokio::test]
async fn what_was_found_does_not_become_typed_in_an_old_row() {
    let dev = Dev::computer("old-row");
    dev.put("Low/Trust/01.mp3", "Low", "Trust", "Canada", 150);
    dev.scan().await;
    let rows = json!({ "01.mp3": { "title": "Mine", "source": "manual" } });
    let at = "Low/Trust/kord-trackinfo.json";
    dev.hub.file(at, rows.to_string().as_bytes());
    dev.scan().await;
    let found = |c: &rusqlite::Connection| {
        let sql = "UPDATE tracks SET genre = 'Rock', edited_fields = edited_fields | ?1";
        Ok(c.execute(sql, [rekord_core::db::field::GENRE])?)
    };
    dev.hub.state.db.with_conn(found).unwrap();
    dev.mv("Low/Trust", "Low/Trust (2002)");
    dev.scan().await;
    let row = dev.json("Low/Trust (2002)/kord-trackinfo.json")["01.mp3"].clone();
    assert_eq!(row["genre"], "Rock");
    let typed = |field| rekord_core::metadata::sidecar::row_user_edited(&row, field);
    assert!(typed("title") && !typed("genre"), "{row}");
}

/// Songs get other names where the hub cannot write, and the folder is away for a
/// scan: the catalog forgets what was typed, and the files next to the music, with the
/// names of before, are all there is of it.
#[cfg(unix)]
#[tokio::test]
async fn what_the_catalog_forgot_is_not_erased_from_the_folder() {
    for lite in [false, true] {
        let dev = Dev::with_trust("forgotten", lite).await;
        dev.mv("Low/Trust/04.mp3", "Low/Trust/05.mp3");
        let folder = dev.hub.root.join("Low/Trust");
        mode(&folder, 0o555);
        dev.scan().await;
        mode(&folder, 0o755);
        assert_eq!(dev.titles()["Low/Trust/05.mp3"], "Typed 4");
        let away = dev.hub.base.join("away");
        std::fs::rename(dev.hub.root.join("Low"), &away).unwrap();
        dev.scan().await;
        assert_eq!(dev.titles().len(), 3, "lite: {lite}");
        std::fs::rename(&away, dev.hub.root.join("Low")).unwrap();
        dev.scan().await;
        dev.scan().await;
        let rows = dev.json("Low/Trust/kord-trackinfo.json");
        for n in 1..=4 {
            let title = &rows[format!("{n:02}.mp3")]["title"];
            assert_eq!(title, &format!("Typed {n}"), "lite: {lite}, {rows}");
        }
        let album = dev.json("Low/Trust/kord-albuminfo.json");
        assert_eq!(album["label"], "Kranky", "lite: {lite}");
    }
}

/// The songs go to a folder for each disc where the hub cannot write; then it can.
#[cfg(unix)]
#[tokio::test]
async fn an_album_split_in_discs_where_nothing_can_be_written() {
    for lite in [false, true] {
        let dev = Dev::with_trust("split", lite).await;
        for (from, to) in [(1, "CD1/01"), (2, "CD1/02"), (3, "CD2/01"), (4, "CD2/02")] {
            let to = format!("Low/Trust/{to}.mp3");
            dev.mv(&format!("Low/Trust/{from:02}.mp3"), &to);
        }
        let folder = dev.hub.root.join("Low/Trust");
        mode(&folder, 0o555);
        dev.scan().await;
        let titles = dev.titles();
        assert_eq!(titles["Low/Trust/CD2/01.mp3"], "Typed 3", "lite: {lite}");
        mode(&folder, 0o755);
        dev.scan().await;
        assert_eq!(dev.json("Low/Trust/kord-trackinfo.json"), json!({}));
        let behind = dev.hub.state.db.get_meta("sidecars_behind").unwrap();
        assert_eq!(behind.as_deref(), Some("[]"), "lite: {lite}");
        // And in a folder that comes back.
        let away = dev.hub.base.join("away");
        std::fs::rename(dev.hub.root.join("Low"), &away).unwrap();
        dev.scan().await;
        std::fs::rename(&away, dev.hub.root.join("Low")).unwrap();
        dev.scan().await;
        assert_eq!(dev.titles(), titles, "lite: {lite}");
        assert_eq!(dev.labels()["Low/Trust"], "Kranky", "lite: {lite}");
    }
}
