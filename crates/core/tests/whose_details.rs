//! Whose the details are: what was typed or fetched for a song or an album goes with it,
//! and to nobody else, when others come to its folder or to its path.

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
        if text.is_empty() {
            continue;
        }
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

struct Phone {
    hub: Hub,
    key: String,
}

impl Phone {
    fn empty(tag: &str) -> Self {
        let (hub, key) = Hub::lite(tag);
        Self { hub, key }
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
        let r = req(Method::POST, uri).header(HEADER, &self.key).json(body);
        let res = self.hub.send(r.build()).await;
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

    fn genres(&self) -> BTreeMap<String, String> {
        self.all("SELECT rel_path, genre FROM tracks")
    }

    /// The same music folder in a hub that knows nothing else.
    async fn again(self, tag: &str) -> Phone {
        let (hub, key) = Hub::lite(&format!("{tag}-again"));
        std::fs::remove_dir_all(&hub.root).unwrap();
        std::fs::rename(&self.hub.root, &hub.root).unwrap();
        let other = Phone { hub, key };
        other.scan().await;
        other
    }
}

fn map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

/// What a metadata fetch leaves for an album: nothing typed.
fn fetched(label: &str) -> Vec<u8> {
    json!({
        "fetchedTitle": "Trust", "releaseDate": "2002-09-24", "genre": "Slowcore",
        "label": label, "country": "US", "source": "discogs", "discogsReleaseId": "123",
        "expectedTracks": [],
    })
    .to_string()
    .into_bytes()
}

/// Two songs of Low/Trust with fetched details, alone in `Trust`; one of Abba in `Hits`.
async fn two_albums(tag: &str) -> Phone {
    let phone = Phone::empty(tag);
    phone.put("Trust/01.mp3", "Low", "Trust", "Canada", 150);
    phone.put("Trust/02.mp3", "Low", "Trust", "Tonight", 200);
    phone.put("Hits/01.mp3", "Abba", "Gold", "Fernando", 250);
    phone
        .hub
        .file("Trust/kord-albuminfo.json", &fetched("Kranky"));
    phone.scan().await;
    assert_eq!(
        phone.labels(),
        map(&[("Abba/Gold", ""), ("Low/Trust", "Kranky")])
    );
    phone
}

#[tokio::test]
async fn a_guest_does_not_get_the_fetched_details_of_the_album() {
    let phone = two_albums("whose-guest").await;
    phone.mv("Hits/01.mp3", "Trust/03.mp3");
    phone.scan().await;
    phone.scan().await;
    assert_eq!(
        phone.labels(),
        map(&[("Abba/Gold", ""), ("Low/Trust", "Kranky")])
    );
}

#[tokio::test]
async fn an_album_that_joins_another_one_in_a_shared_folder() {
    let phone = two_albums("whose-join").await;
    phone.mv("Trust/01.mp3", "Hits/02.mp3");
    phone.scan().await;
    phone.scan().await;
    assert_eq!(
        phone.labels(),
        map(&[("Abba/Gold", ""), ("Low/Trust", "Kranky")])
    );
}

#[tokio::test]
async fn two_albums_swap_folders_file_by_file() {
    let phone = two_albums("whose-swap").await;
    phone.mv("Trust/01.mp3", "x/01.mp3");
    phone.mv("Trust/02.mp3", "x/02.mp3");
    phone.mv("Hits/01.mp3", "Trust/01.mp3");
    phone.mv("x/01.mp3", "Hits/01.mp3");
    phone.mv("x/02.mp3", "Hits/02.mp3");
    phone.scan().await;
    phone.scan().await;
    let want = map(&[("Abba/Gold", ""), ("Low/Trust", "Kranky")]);
    assert_eq!(phone.labels(), want);
    assert_eq!(
        phone.again("whose-swap").await.labels(),
        want,
        "in a new catalog"
    );
}

/// The details of an album that nothing happened to are deleted from its folder.
#[tokio::test]
async fn details_of_an_album_that_did_not_move() {
    let phone = two_albums("whose-other").await;
    phone.label("Low/Trust", "Kranky (typed)").await;
    // A new song of Abba is put with those of Low, then goes away again; in
    // between a song of Abba gets another name in another folder.
    phone.put("Trust/new.mp3", "Abba", "Gold", "SOS", 300);
    phone.scan().await;
    phone.mv("Hits/01.mp3", "Hits/02.mp3");
    phone.scan().await;
    std::fs::remove_file(phone.hub.root.join("Trust/new.mp3")).unwrap();
    phone.scan().await;
    let want = map(&[("Abba/Gold", ""), ("Low/Trust", "Kranky (typed)")]);
    assert_eq!(phone.labels(), want);
    assert_eq!(
        phone.again("whose-other").await.labels(),
        want,
        "in a new catalog"
    );
}

/// The same without the rename.
#[tokio::test]
async fn a_song_of_another_album_comes_and_goes() {
    let phone = two_albums("whose-other-b").await;
    phone.label("Low/Trust", "Kranky (typed)").await;
    phone.put("Trust/new.mp3", "Abba", "Gold", "SOS", 300);
    phone.scan().await;
    std::fs::remove_file(phone.hub.root.join("Trust/new.mp3")).unwrap();
    phone.scan().await;
    let want = map(&[("Abba/Gold", ""), ("Low/Trust", "Kranky (typed)")]);
    assert_eq!(
        phone.again("whose-other-b").await.labels(),
        want,
        "in a new catalog"
    );
}

/// A folder right in the music folder gets another name, with all there is in it.
#[tokio::test]
async fn fetched_details_of_songs_go_with_their_folder() {
    let phone = Phone::empty("whose-folder");
    phone.put("Trust/01.mp3", "Low", "Trust", "Canada", 150);
    phone.put("Trust/02.mp3", "Low", "Trust", "Tonight", 200);
    let rows = json!({
        "01.mp3": { "genre": "Slowcore", "lyrics": "la la", "source": "lrclib", "userEdited": [] },
        "02.mp3": { "genre": "Slowcore", "releaseDate": "2002", "source": "deezer" },
    });
    phone
        .hub
        .file("Trust/kord-trackinfo.json", rows.to_string().as_bytes());
    phone.scan().await;
    phone.mv("Trust", "Low - Trust");
    phone.scan().await;
    let want = map(&[
        ("Low - Trust/01.mp3", "Slowcore"),
        ("Low - Trust/02.mp3", "Slowcore"),
    ]);
    assert_eq!(phone.genres(), want);
    assert_eq!(
        phone.again("whose-folder").await.genres(),
        want,
        "in a new catalog"
    );
}

/// Two songs trade places between two folders, the others stay where they are: the two
/// folders pass for two that swapped their names. A song that stays, with the name of
/// one that left the other folder, loses what was fetched for it.
#[tokio::test]
async fn two_songs_trade_places() {
    trade_places("whose-trade", "Download", "Trust").await;
}

#[tokio::test]
async fn two_songs_trade_places_two_levels_down() {
    trade_places("whose-trade-b", "Phone/Download", "Phone/Trust").await;
}

/// A song goes from a folder to the music folder itself and another the other way: the
/// music folder passes for one that got another name.
#[tokio::test]
async fn a_trade_with_the_music_folder_itself() {
    let phone = Phone::empty("whose-trade-root");
    phone.put("a.mp3", "Abba", "Gold", "Fernando", 100);
    phone.put("b.mp3", "Abba", "Gold", "Waterloo", 130);
    phone.put("Phone/Download/c.mp3", "Low", "Trust", "Canada", 160);
    let row = json!({ "c.mp3": { "genre": "Slowcore", "source": "deezer", "userEdited": [] } });
    phone.hub.file(
        "Phone/Download/kord-trackinfo.json",
        row.to_string().as_bytes(),
    );
    phone.scan().await;
    phone.mv("a.mp3", "Phone/Download/a.mp3");
    phone.mv("Phone/Download/c.mp3", "c.mp3");
    phone.scan().await;
    assert_eq!(phone.genres()["c.mp3"], "Slowcore");
    assert_eq!(
        phone.again("whose-trade-root").await.genres()["c.mp3"],
        "Slowcore",
        "in a new catalog"
    );
}

async fn trade_places(name: &str, a: &str, b: &str) {
    let phone = Phone::empty(name);
    let at = |folder: &str, file: &str| format!("{folder}/{file}");
    phone.put(&at(a, "01.mp3"), "Abba", "Gold", "Fernando", 100);
    phone.put(&at(a, "02.mp3"), "Abba", "Gold", "Waterloo", 130);
    phone.put(&at(b, "01.mp3"), "Low", "Trust", "Canada", 160);
    phone.put(&at(b, "02.mp3"), "Low", "Trust", "Tonight", 190);
    let row = |genre: &str| json!({ "genre": genre, "source": "deezer", "userEdited": [] });
    let rows = json!({ "01.mp3": row("Pop 1"), "02.mp3": row("Pop 2") }).to_string();
    phone
        .hub
        .file(&at(a, "kord-trackinfo.json"), rows.as_bytes());
    let rows = json!({ "01.mp3": row("Slow 1"), "02.mp3": row("Slow 2") }).to_string();
    phone
        .hub
        .file(&at(b, "kord-trackinfo.json"), rows.as_bytes());
    phone.scan().await;
    phone.mv(&at(a, "01.mp3"), &at(b, "03.mp3"));
    phone.mv(&at(b, "02.mp3"), &at(a, "03.mp3"));
    phone.scan().await;
    let of = |folder: &str| {
        let raw = std::fs::read_to_string(phone.hub.root.join(folder).join("kord-trackinfo.json"));
        let rows: Value = serde_json::from_str(&raw.unwrap_or_default()).unwrap_or_default();
        let names = ["01.mp3", "02.mp3", "03.mp3"];
        names
            .map(|file| rows[file]["genre"].as_str().unwrap_or("-").to_string())
            .join(", ")
    };
    assert_eq!(
        [of(a), of(b)],
        ["-, Pop 2, Slow 2", "Slow 1, -, Pop 1"],
        "in the two folders"
    );
}

/// As in a library in order.
#[tokio::test]
async fn fetched_details_go_with_a_folder_two_levels_down() {
    let phone = Phone::empty("whose-folder-b");
    phone.put("Low/Trust/01.mp3", "Low", "Trust", "Canada", 150);
    phone.put("Low/Trust/02.mp3", "Low", "Trust", "Tonight", 200);
    let rows = json!({
        "01.mp3": { "genre": "Slowcore", "lyrics": "la la", "source": "lrclib", "userEdited": [] },
        "02.mp3": { "genre": "Slowcore", "releaseDate": "2002", "source": "deezer" },
    });
    phone
        .hub
        .file("Low/Trust/kord-trackinfo.json", rows.to_string().as_bytes());
    phone.scan().await;
    phone.mv("Low/Trust", "Low/Trust (2002)");
    phone.scan().await;
    let want = map(&[
        ("Low/Trust (2002)/01.mp3", "Slowcore"),
        ("Low/Trust (2002)/02.mp3", "Slowcore"),
    ]);
    assert_eq!(phone.genres(), want);
    assert_eq!(
        phone.again("whose-folder-b").await.genres(),
        want,
        "in a new catalog"
    );
}

#[cfg(unix)]
fn mode(root: &std::path::Path, dirs: &[&str], mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    for dir in dirs {
        std::fs::set_permissions(root.join(dir), std::fs::Permissions::from_mode(mode)).unwrap();
    }
}

/// The folder cannot be written; songs in it get other names, the file with what was
/// typed on the computer they come from stays as it is.
#[cfg(unix)]
#[tokio::test]
async fn names_that_go_round_in_a_folder_that_can_only_be_read() {
    let phone = Phone::empty("whose-ro");
    phone.put("Trust/01.mp3", "Low", "Trust", "Canada", 150);
    phone.put("Trust/02.mp3", "Low", "Trust", "Tonight", 200);
    let rows = json!({ "02.mp3": { "title": "Tonight (typed)", "userEdited": ["title"] } });
    phone
        .hub
        .file("Trust/kord-trackinfo.json", rows.to_string().as_bytes());
    phone.scan().await;
    phone.mv("Trust/02.mp3", "Trust/03.mp3");
    phone.mv("Trust/01.mp3", "Trust/02.mp3");
    mode(&phone.hub.root, &["Trust", ""], 0o555);
    phone.scan().await;
    phone.scan().await;
    let titles = phone.titles();
    mode(&phone.hub.root, &["Trust", ""], 0o755);
    assert_eq!(
        titles,
        map(&[
            ("Trust/02.mp3", "Canada"),
            ("Trust/03.mp3", "Tonight (typed)")
        ])
    );
}

/// The same in a restore: what is read aside goes by the names of before the scan.
#[cfg(unix)]
#[tokio::test]
async fn a_restore_where_the_folder_can_only_be_read() {
    let old = Phone::empty("whose-ro-old");
    old.put("Trust/01.mp3", "Low", "Trust", "Canada", 150);
    old.put("Trust/02.mp3", "Low", "Trust", "Tonight", 200);
    old.scan().await;
    old.title("Trust/02.mp3", "Tonight (typed)").await;
    let (zip, _) = build_backup_zip(&old.hub.state).unwrap();

    let phone = Phone::empty("whose-ro-new");
    for name in ["01.mp3", "02.mp3"] {
        let from = old.hub.root.join("Trust").join(name);
        std::fs::create_dir_all(phone.hub.root.join("Trust")).unwrap();
        std::fs::copy(from, phone.hub.root.join("Trust").join(name)).unwrap();
    }
    std::fs::rename(&old.hub.root, old.hub.base.join("gone")).unwrap();
    phone.scan().await;
    phone.mv("Trust/02.mp3", "Trust/03.mp3");
    phone.mv("Trust/01.mp3", "Trust/02.mp3");
    mode(&phone.hub.root, &["Trust", ""], 0o555);
    let report = restore_backup_zip(&phone.hub.state, zip).await;
    let titles = phone.titles();
    mode(&phone.hub.root, &["Trust", ""], 0o755);
    report.unwrap();
    assert_eq!(
        titles,
        map(&[
            ("Trust/02.mp3", "Canada"),
            ("Trust/03.mp3", "Tonight (typed)")
        ])
    );
}

/// A backup made there says what the hub knows by now, also of the album, which here
/// has another name than its folder.
#[cfg(unix)]
#[tokio::test]
async fn a_backup_where_the_folder_can_only_be_read() {
    let old = Phone::empty("whose-ro-backup");
    old.put("Trust me/01.mp3", "Low", "Trust", "Canada", 150);
    old.put("Trust me/02.mp3", "Low", "Trust", "Tonight", 200);
    old.scan().await;
    old.title("Trust me/02.mp3", "Tonight (typed)").await;
    old.label("Low/Trust", "Mine").await;
    old.mv("Trust me/02.mp3", "Trust me/03.mp3");
    old.mv("Trust me/01.mp3", "Trust me/02.mp3");
    mode(&old.hub.root, &["Trust me"], 0o555);
    old.scan().await;
    let (zip, _) = build_backup_zip(&old.hub.state).unwrap();
    mode(&old.hub.root, &["Trust me"], 0o755);

    let phone = Phone::empty("whose-ro-backup-new");
    std::fs::create_dir_all(phone.hub.root.join("Trust me")).unwrap();
    for name in ["Trust me/02.mp3", "Trust me/03.mp3"] {
        std::fs::copy(old.hub.root.join(name), phone.hub.root.join(name)).unwrap();
    }
    std::fs::rename(&old.hub.root, old.hub.base.join("gone")).unwrap();
    restore_backup_zip(&phone.hub.state, zip).await.unwrap();
    assert_eq!(phone.labels(), map(&[("Low/Trust", "Mine")]));
    assert_eq!(
        phone.titles(),
        map(&[
            ("Trust me/02.mp3", "Canada"),
            ("Trust me/03.mp3", "Tonight (typed)")
        ])
    );
}

/// Plectr keeps its records by path: they are looked for like the rest.
#[tokio::test]
async fn plectr_records_are_found_in_other_folders() {
    let old = Hub::new("whose-plectr-old");
    old.file("Low/Trust/01.mp3", &song("Low", "Trust", "Canada", 150));
    old.file("Low/Trust/02.mp3", &song("Low", "Trust", "Tonight", 200));
    old.state.run_scan_mode(ScanMode::Full).await.unwrap();
    let best = json!({ "score": 900, "accuracy": 97.5, "updatedAt": "2026-12-01T10:00:00Z" });
    user_state::update_user_state(&old.data, "default", None, |s| {
        s.play_counts.insert("Low/Trust/02.mp3".into(), json!(3));
        s.settings.insert(
            "plectr".into(),
            json!({
                "bests": { "Low/Trust/01.mp3": best, "Low/Trust/02.mp3": best },
                "byDifficulty": { "Low/Trust/01.mp3": { "hard": best } },
            }),
        );
    })
    .unwrap();
    let (zip, _) = build_backup_zip(&old.state).unwrap();
    let phone = Phone::empty("whose-plectr");
    for name in ["01.mp3", "02.mp3"] {
        std::fs::create_dir_all(phone.hub.root.join("Download")).unwrap();
        let from = old.root.join("Low/Trust").join(name);
        std::fs::copy(from, phone.hub.root.join("Download").join(name)).unwrap();
    }
    std::fs::rename(&old.root, old.base.join("gone")).unwrap();
    restore_backup_zip(&phone.hub.state, zip).await.unwrap();
    let state = user_state::load_user_state(&phone.hub.data, "default");
    assert_eq!(json!(state.play_counts), json!({ "Download/02.mp3": 3 }));
    let bests = state.settings["plectr"]["bests"].as_object().unwrap();
    let paths: Vec<&String> = bests.keys().collect();
    assert_eq!(paths, ["Download/01.mp3", "Download/02.mp3"]);
}

fn like(hub: &Hub, who: &str, rel: &str) {
    let id = hub.state.db.track_id_by_rel(rel).unwrap().unwrap();
    hub.state.db.add_favorite(who, id).unwrap();
}

fn favorites(hub: &Hub, who: &str) -> Vec<String> {
    let mut list = hub.state.db.export_favorite_rel_paths(who).unwrap();
    list.sort();
    list
}

fn plays(hub: &Hub, who: &str) -> Value {
    json!(user_state::load_user_state(&hub.data, who).play_counts)
}

fn count(hub: &Hub, who: &str, rel: &str, n: u64) {
    user_state::update_user_state(&hub.data, who, None, |s| {
        s.play_counts.insert(rel.into(), json!(n));
    })
    .unwrap();
}

/// A backup of another phone, whose `Download/01.mp3` is a song by Low.
async fn another_phone(tag: &str) -> (Phone, Vec<u8>) {
    let old = Phone::empty(tag);
    old.put("Download/01.mp3", "Low", "Trust", "Canada", 150);
    old.scan().await;
    like(&old.hub, "default", "Download/01.mp3");
    count(&old.hub, "default", "Download/01.mp3", 7);
    let (zip, _) = build_backup_zip(&old.hub.state).unwrap();
    std::fs::rename(&old.hub.root, old.hub.base.join("gone")).unwrap();
    (old, zip)
}

/// The song is here as `Music/x.mp3`. `Download/01.mp3` of this phone was another
/// one, and has got another name since the last scan.
#[tokio::test]
async fn a_name_of_another_phone_is_not_one_of_this_phone() {
    let (_old, zip) = another_phone("whose-else-old").await;
    let phone = Phone::empty("whose-else");
    phone.put("Music/x.mp3", "Low", "Trust", "Canada", 150);
    phone.put("Download/01.mp3", "Abba", "Gold", "Fernando", 250);
    phone.scan().await;
    phone.mv("Download/01.mp3", "Download/02.mp3");
    restore_backup_zip(&phone.hub.state, zip).await.unwrap();
    assert_eq!(favorites(&phone.hub, "default"), ["Music/x.mp3"]);
    assert_eq!(plays(&phone.hub, "default"), json!({ "Music/x.mp3": 7 }));
}

/// The same when the phone was scanned after the change (nothing to follow).
#[tokio::test]
async fn nor_when_the_phone_has_seen_its_own_song_move() {
    let (_old, zip) = another_phone("whose-else-b-old").await;
    let phone = Phone::empty("whose-else-b");
    phone.put("Music/x.mp3", "Low", "Trust", "Canada", 150);
    phone.put("Download/01.mp3", "Abba", "Gold", "Fernando", 250);
    phone.scan().await;
    phone.mv("Download/01.mp3", "Download/02.mp3");
    phone.scan().await;
    restore_backup_zip(&phone.hub.state, zip).await.unwrap();
    assert_eq!(favorites(&phone.hub, "default"), ["Music/x.mp3"]);
    assert_eq!(plays(&phone.hub, "default"), json!({ "Music/x.mp3": 7 }));
}

/// The same path is another song here, and the backup says which one it means.
#[tokio::test]
async fn the_same_path_is_another_song() {
    let (_old, zip) = another_phone("whose-else-c-old").await;
    let phone = Phone::empty("whose-else-c");
    phone.put("Music/x.mp3", "Low", "Trust", "Canada", 150);
    phone.put("Download/01.mp3", "Abba", "Gold", "Fernando", 250);
    phone.scan().await;
    restore_backup_zip(&phone.hub.state, zip).await.unwrap();
    assert_eq!(favorites(&phone.hub, "default"), ["Music/x.mp3"]);
}

/// What was typed for a song of the other phone goes to no other song.
#[tokio::test]
async fn typed_details_of_the_same_path_on_another_phone() {
    let old = Phone::empty("whose-else-d-old");
    old.put("Download/01.mp3", "Low", "Trust", "Canada", 150);
    old.scan().await;
    old.title("Download/01.mp3", "Canada (typed)").await;
    let (zip, _) = build_backup_zip(&old.hub.state).unwrap();
    std::fs::rename(&old.hub.root, old.hub.base.join("gone")).unwrap();
    let phone = Phone::empty("whose-else-d");
    phone.put("Download/01.mp3", "Abba", "Gold", "Fernando", 250);
    phone.scan().await;
    restore_backup_zip(&phone.hub.state, zip).await.unwrap();
    assert_eq!(phone.titles(), map(&[("Download/01.mp3", "Fernando")]));
}

/// The same backup twice on a computer whose files have other names since.
#[tokio::test]
async fn the_same_backup_restored_twice() {
    let hub = Hub::new("whose-twice");
    hub.file("Low/Trust/01.mp3", &song("Low", "Trust", "Canada", 150));
    hub.file("Low/Trust/02.mp3", &song("Low", "Trust", "Tonight", 200));
    hub.state.run_scan_mode(ScanMode::Full).await.unwrap();
    like(&hub, "default", "Low/Trust/01.mp3");
    count(&hub, "default", "Low/Trust/01.mp3", 7);
    let (zip, _) = build_backup_zip(&hub.state).unwrap();
    let at = |name: &str| hub.root.join("Low/Trust").join(name);
    std::fs::rename(at("02.mp3"), at("03.mp3")).unwrap();
    std::fs::rename(at("01.mp3"), at("02.mp3")).unwrap();
    for time in ["first", "second"] {
        restore_backup_zip(&hub.state, zip.clone()).await.unwrap();
        assert_eq!(favorites(&hub, "default"), ["Low/Trust/02.mp3"], "{time}");
        assert_eq!(
            plays(&hub, "default"),
            json!({ "Low/Trust/02.mp3": 7 }),
            "{time}"
        );
    }
}

/// A song of another album is put in the folder of an album: a new catalog.
#[tokio::test]
async fn a_new_song_in_the_folder_of_an_album() {
    let phone = two_albums("whose-new").await;
    phone.label("Low/Trust", "Kranky (typed)").await;
    phone.put("Trust/new.mp3", "Abba", "Gold", "SOS", 300);
    phone.scan().await;
    phone.scan().await;
    let want = map(&[("Abba/Gold", ""), ("Low/Trust", "Kranky (typed)")]);
    assert_eq!(phone.labels(), want);
    assert_eq!(
        phone.again("whose-new").await.labels(),
        want,
        "in a new catalog"
    );
}

/// The other album of a shared folder is deleted, then the label is corrected.
#[tokio::test]
async fn the_other_songs_of_a_folder_are_deleted() {
    let phone = Phone::empty("whose-del");
    phone.put("Download/a.mp3", "Low", "Trust", "Canada", 150);
    phone.put("Download/b.mp3", "Abba", "Gold", "Fernando", 250);
    phone.scan().await;
    phone.label("Low/Trust", "Old").await;
    std::fs::remove_file(phone.hub.root.join("Download/b.mp3")).unwrap();
    phone.scan().await;
    phone.label("Low/Trust", "New").await;
    let want = map(&[("Low/Trust", "New")]);
    assert_eq!(phone.labels(), want);
    assert_eq!(
        phone.again("whose-del").await.labels(),
        want,
        "in a new catalog"
    );
}

/// A full hub, names that go round in a folder that can only be read.
#[cfg(unix)]
#[tokio::test]
async fn names_that_go_round_on_a_computer_in_a_folder_that_can_only_be_read() {
    let hub = Hub::new("whose-ro-full");
    hub.file("Low/Trust/01.mp3", &song("Low", "Trust", "Canada", 150));
    hub.file("Low/Trust/02.mp3", &song("Low", "Trust", "Tonight", 200));
    let rows = json!({ "02.mp3": { "title": "Tonight (typed)", "userEdited": ["title"] } });
    hub.file("Low/Trust/kord-trackinfo.json", rows.to_string().as_bytes());
    hub.state
        .run_scan_mode(ScanMode::Incremental)
        .await
        .unwrap();
    let at = |name: &str| hub.root.join("Low/Trust").join(name);
    std::fs::rename(at("02.mp3"), at("03.mp3")).unwrap();
    std::fs::rename(at("01.mp3"), at("02.mp3")).unwrap();
    mode(&hub.root, &["Low/Trust"], 0o555);
    hub.state
        .run_scan_mode(ScanMode::Incremental)
        .await
        .unwrap();
    mode(&hub.root, &["Low/Trust"], 0o755);
    let title = |rel: &str| {
        let id = hub.state.db.track_id_by_rel(rel).unwrap().unwrap();
        hub.state.db.get_track(id).unwrap().unwrap().title
    };
    assert_eq!(title("Low/Trust/03.mp3"), "Tonight (typed)");
    assert_eq!(title("Low/Trust/02.mp3"), "Canada");
}

/// A backup, then the folder of an album gets another name, the hub sees it, and the
/// backup is restored: once.
#[tokio::test]
async fn a_backup_older_than_a_renamed_folder() {
    let hub = Hub::new("whose-older");
    hub.file("Low/Trust/01.mp3", &song("Low", "Trust", "Canada", 150));
    hub.file("Abba/Gold/01.mp3", &song("Abba", "Gold", "Fernando", 200));
    hub.state.run_scan_mode(ScanMode::Full).await.unwrap();
    like(&hub, "default", "Low/Trust/01.mp3");
    count(&hub, "default", "Low/Trust/01.mp3", 7);
    let (zip, _) = build_backup_zip(&hub.state).unwrap();
    std::fs::rename(
        hub.root.join("Low/Trust"),
        hub.root.join("Low/Trust (2002)"),
    )
    .unwrap();
    hub.state.run_scan_mode(ScanMode::Full).await.unwrap();
    restore_backup_zip(&hub.state, zip).await.unwrap();
    assert_eq!(favorites(&hub, "default"), ["Low/Trust (2002)/01.mp3"]);
    assert_eq!(
        plays(&hub, "default"),
        json!({ "Low/Trust (2002)/01.mp3": 7 })
    );
}

/// The folder can be written again: what is in it catches up.
#[cfg(unix)]
#[tokio::test]
async fn a_folder_that_can_be_written_again_catches_up() {
    let phone = Phone::empty("whose-again");
    phone.put("Trust/01.mp3", "Low", "Trust", "Canada", 150);
    phone.put("Trust/02.mp3", "Low", "Trust", "Tonight", 200);
    phone.scan().await;
    phone.title("Trust/02.mp3", "Tonight (typed)").await;
    phone.label("Low/Trust", "Kranky (typed)").await;
    phone.mv("Trust/02.mp3", "Trust/03.mp3");
    phone.mv("Trust/01.mp3", "Trust/02.mp3");
    mode(&phone.hub.root, &["Trust"], 0o555);
    phone.scan().await;
    mode(&phone.hub.root, &["Trust"], 0o755);
    phone.scan().await;
    let want = map(&[
        ("Trust/02.mp3", "Canada"),
        ("Trust/03.mp3", "Tonight (typed)"),
    ]);
    assert_eq!(phone.titles(), want);
    let new = phone.again("whose-again").await;
    assert_eq!(new.titles(), want, "in a new catalog");
    assert_eq!(new.labels(), map(&[("Low/Trust", "Kranky (typed)")]));
}

/// The songs of an album are deleted and others are put in its folder: what was typed
/// for it waits for them, and is not of the others.
#[tokio::test]
async fn the_folder_of_a_deleted_album_is_another_ones() {
    let phone = Phone::empty("whose-deleted");
    phone.put("Trust/01.mp3", "Low", "Trust", "Canada", 150);
    phone.put("Hits/01.mp3", "Abba", "Gold", "Fernando", 250);
    phone.scan().await;
    phone.label("Low/Trust", "Kranky (typed)").await;
    let canada = std::fs::read(phone.hub.root.join("Trust/01.mp3")).unwrap();
    std::fs::remove_file(phone.hub.root.join("Trust/01.mp3")).unwrap();
    phone.mv("Hits/01.mp3", "Trust/02.mp3");
    phone.scan().await;
    phone.scan().await;
    assert_eq!(phone.labels(), map(&[("Abba/Gold", "")]));
    phone.hub.file("Download/x.mp3", &canada);
    phone.scan().await;
    let want = map(&[("Abba/Gold", ""), ("Low/Trust", "Kranky (typed)")]);
    assert_eq!(phone.labels(), want);
}

/// A file with typed details comes along with new music.
#[tokio::test]
async fn details_that_come_with_new_music_are_read() {
    let phone = two_albums("whose-new").await;
    phone.put("New/01.mp3", "Nina", "Blues", "Strange Fruit", 300);
    let row = json!({ "label": "Philips", "userEdited": ["label"] });
    phone
        .hub
        .file("New/kord-albuminfo.json", row.to_string().as_bytes());
    phone.put("Hits/02.mp3", "Abba", "Gold", "SOS", 320);
    phone.mv("Hits/01.mp3", "Hits/03.mp3");
    phone.scan().await;
    let want = map(&[
        ("Abba/Gold", ""),
        ("Low/Trust", "Kranky"),
        ("Nina/Blues", "Philips"),
    ]);
    assert_eq!(phone.labels(), want);
}

/// The song is not here, and its path is another one: nobody likes that one.
#[tokio::test]
async fn a_song_that_is_not_here_leaves_nothing_to_the_one_with_its_path() {
    let (_old, zip) = another_phone("whose-absent-old").await;
    let phone = Phone::empty("whose-absent");
    phone.put("Download/01.mp3", "Abba", "Gold", "Fernando", 250);
    phone.scan().await;
    restore_backup_zip(&phone.hub.state, zip).await.unwrap();
    assert_eq!(favorites(&phone.hub, "default"), Vec::<String>::new());
    assert_eq!(plays(&phone.hub, "default"), json!({}));
}

/// The backup knows nothing of a song of this phone, whose details are in a file that it
/// brings too; an album in the same folder is another one.
#[tokio::test]
async fn what_was_typed_here_for_other_songs_stays() {
    let old = Phone::empty("whose-both-old");
    old.put("Songs/01.mp3", "Low", "Trust", "Canada", 150);
    old.scan().await;
    old.title("Songs/01.mp3", "Canada (typed)").await;
    old.label("Low/Trust", "Kranky (typed)").await;
    let (zip, _) = build_backup_zip(&old.hub.state).unwrap();
    std::fs::rename(&old.hub.root, old.hub.base.join("gone")).unwrap();
    let phone = Phone::empty("whose-both");
    phone.put("Songs/01.mp3", "Abba", "Gold", "Fernando", 250);
    phone.put("Songs/02.mp3", "Abba", "Gold", "SOS", 300);
    phone.scan().await;
    phone.title("Songs/02.mp3", "SOS (typed)").await;
    phone.label("Abba/Gold", "Polar (typed)").await;
    restore_backup_zip(&phone.hub.state, zip).await.unwrap();
    let titles = map(&[
        ("Songs/01.mp3", "Fernando"),
        ("Songs/02.mp3", "SOS (typed)"),
    ]);
    let labels = map(&[("Abba/Gold", "Polar (typed)")]);
    assert_eq!(
        (phone.titles(), phone.labels()),
        (titles.clone(), labels.clone())
    );
    let new = phone.again("whose-both").await;
    assert_eq!(
        (new.titles(), new.labels()),
        (titles, labels),
        "in a new catalog"
    );
}

/// A title typed in one library and not in the other does not make another song of it.
#[tokio::test]
async fn a_typed_title_is_no_other_song() {
    let old = Phone::empty("whose-typed-old");
    old.put("Download/01.mp3", "Low", "Trust", "Canada", 150);
    old.scan().await;
    old.title("Download/01.mp3", "Something Else").await;
    like(&old.hub, "default", "Download/01.mp3");
    let (zip, _) = build_backup_zip(&old.hub.state).unwrap();
    std::fs::rename(&old.hub.root, old.hub.base.join("gone")).unwrap();
    let phone = Phone::empty("whose-typed");
    phone.put("Download/01.mp3", "Low", "Trust", "Canada", 150);
    phone.scan().await;
    restore_backup_zip(&phone.hub.state, zip).await.unwrap();
    assert_eq!(favorites(&phone.hub, "default"), ["Download/01.mp3"]);
    assert_eq!(
        phone.titles(),
        map(&[("Download/01.mp3", "Something Else")])
    );
}

/// The hub saw the file move, and a title was typed after the backup: nothing but the
/// memory of the hub says that it is the same song.
#[tokio::test]
async fn a_song_with_another_title_since_the_backup_is_found_where_it_went() {
    let hub = Hub::new("whose-log");
    hub.file("Low/Trust/01.mp3", &song("Low", "Trust", "Canada", 150));
    hub.file("Abba/Gold/01.mp3", &song("Abba", "Gold", "Fernando", 200));
    hub.state.run_scan_mode(ScanMode::Full).await.unwrap();
    like(&hub, "default", "Low/Trust/01.mp3");
    let (zip, _) = build_backup_zip(&hub.state).unwrap();
    let to = hub.root.join("Low/Other/09 x.mp3");
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::rename(hub.root.join("Low/Trust/01.mp3"), to).unwrap();
    hub.state.run_scan_mode(ScanMode::Full).await.unwrap();
    let typed = json!({ "09 x.mp3": { "title": "Something Else", "userEdited": ["title"] } });
    hub.file(
        "Low/Other/kord-trackinfo.json",
        typed.to_string().as_bytes(),
    );
    hub.state.run_scan_mode(ScanMode::Full).await.unwrap();
    restore_backup_zip(&hub.state, zip).await.unwrap();
    assert_eq!(favorites(&hub, "default"), ["Low/Other/09 x.mp3"]);
}

/// An account that has chosen one album only, whose folder got another name since.
#[tokio::test]
async fn a_chosen_album_is_found_in_its_new_folder() {
    use rekord_core::selection::{
        read_library_selection, write_library_selection, LibrarySelection,
    };
    let hub = Hub::new("whose-chosen");
    hub.file("Low/Trust/01.mp3", &song("Low", "Trust", "Canada", 150));
    hub.file("Abba/Gold/01.mp3", &song("Abba", "Gold", "Fernando", 200));
    hub.state.run_scan_mode(ScanMode::Full).await.unwrap();
    let kid = rekord_core::accounts::create_account(&hub.data, "Kid").unwrap();
    let kid = kid.created_account_id.unwrap();
    let chosen = LibrarySelection {
        include_all: false,
        albums: vec!["Low/Trust".into()],
        ..Default::default()
    };
    write_library_selection(&hub.data, &kid, &chosen).unwrap();
    let (zip, _) = build_backup_zip(&hub.state).unwrap();
    std::fs::rename(
        hub.root.join("Low/Trust"),
        hub.root.join("Low/Trust (2002)"),
    )
    .unwrap();
    hub.state.run_scan_mode(ScanMode::Full).await.unwrap();
    restore_backup_zip(&hub.state, zip).await.unwrap();
    let now = read_library_selection(&hub.data, &kid).unwrap();
    assert_eq!(now.albums, ["Low/Trust (2002)"], "{now:?}");
}
