//! RE-KORD LITE: files renamed and moved in a library that takes its albums from
//! the tags. What was typed stays with its song and its album, in the catalog and
//! in the files next to the music, from which another catalog can read it again.

#[path = "http_support/mod.rs"]
mod support;

use axum::http::{Method, StatusCode};
use rekord_core::scan::{ScanMode, ScanOptions, ScanTrigger};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use support::{req, Hub};

const HEADER: &str = "x-rekord-access-key";

/// A small MP3 with ID3v2.4 tags; `size` makes files differ.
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

struct Phone {
    hub: Hub,
    key: String,
}

impl Phone {
    /// Two albums that share a folder, two with one of their own.
    async fn new(tag: &str) -> Self {
        let (hub, key) = Hub::lite(tag);
        for (rel, artist, album, title, size) in [
            ("Download/a.mp3", "Nina", "Blues", "Sinnerman", 1),
            ("Download/b.mp3", "Nina", "Blues", "Strange Fruit", 50),
            ("Download/c.mp3", "Low", "Sixes", "Lies", 100),
            ("Trust/01.mp3", "Low", "Trust", "Canada", 150),
            ("Trust/02.mp3", "Low", "Trust", "Tonight", 200),
            ("Hits/01.mp3", "Abba", "Gold", "Fernando", 250),
        ] {
            hub.file(rel, &song(artist, album, title, size));
        }
        let phone = Self { hub, key };
        phone.scan().await;
        phone.label("Nina/Blues", "Philips").await;
        phone.label("Low/Sixes", "Sub Pop").await;
        phone.label("Low/Trust", "Kranky").await;
        phone.title("Download/a.mp3", "Sinnerman (long)").await;
        phone.title("Trust/01.mp3", "Canada (typed)").await;
        phone
    }

    async fn scan(&self) {
        let opts = ScanOptions {
            mode: ScanMode::Incremental,
            trigger: ScanTrigger::Manual,
            ..Default::default()
        };
        self.hub.state.run_scan(opts).await.unwrap();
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

    fn known(&self) -> (BTreeMap<String, String>, BTreeMap<String, String>) {
        (
            self.all("SELECT folder_key, label FROM albums"),
            self.all("SELECT rel_path, title FROM tracks"),
        )
    }

    /// The catalog says this now, after one more scan, and in a hub that has
    /// only the music folder to go by.
    async fn says(&self, tag: &str, labels: &[(&str, &str)], titles: &[(&str, &str)]) {
        let map = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
            let pairs = pairs.iter();
            pairs.map(|(a, b)| (a.to_string(), b.to_string())).collect()
        };
        let want = (map(labels), map(titles));
        self.scan().await;
        assert_eq!(self.known(), want, "after the scan");
        self.scan().await;
        assert_eq!(self.known(), want, "after another scan");
        let (hub, key) = Hub::lite(&format!("{tag}-again"));
        std::fs::remove_dir_all(&hub.root).unwrap();
        std::fs::rename(&self.hub.root, &hub.root).unwrap();
        let other = Phone { hub, key };
        other.scan().await;
        other
            .save("/api/v1/library/sync-legacy-meta", json!({}))
            .await;
        assert_eq!(other.known(), want, "in a new catalog");
    }
}

const LABELS: [(&str, &str); 4] = [
    ("Abba/Gold", ""),
    ("Low/Sixes", "Sub Pop"),
    ("Low/Trust", "Kranky"),
    ("Nina/Blues", "Philips"),
];

#[tokio::test]
async fn nothing_moved() {
    let phone = Phone::new("lite-mv-none").await;
    let titles = [
        ("Download/a.mp3", "Sinnerman (long)"),
        ("Download/b.mp3", "Strange Fruit"),
        ("Download/c.mp3", "Lies"),
        ("Hits/01.mp3", "Fernando"),
        ("Trust/01.mp3", "Canada (typed)"),
        ("Trust/02.mp3", "Tonight"),
    ];
    phone.says("lite-mv-none", &LABELS, &titles).await;
}

#[tokio::test]
async fn songs_of_two_albums_swap_names() {
    let phone = Phone::new("lite-mv-swap").await;
    phone.mv("Download/a.mp3", "Download/x");
    phone.mv("Download/c.mp3", "Download/a.mp3");
    phone.mv("Download/x", "Download/c.mp3");
    let titles = [
        ("Download/a.mp3", "Lies"),
        ("Download/b.mp3", "Strange Fruit"),
        ("Download/c.mp3", "Sinnerman (long)"),
        ("Hits/01.mp3", "Fernando"),
        ("Trust/01.mp3", "Canada (typed)"),
        ("Trust/02.mp3", "Tonight"),
    ];
    phone.says("lite-mv-swap", &LABELS, &titles).await;
}

#[tokio::test]
async fn a_folder_gets_another_name() {
    let phone = Phone::new("lite-mv-folder").await;
    phone.mv("Trust", "Low - Trust (2005)");
    let titles = [
        ("Download/a.mp3", "Sinnerman (long)"),
        ("Download/b.mp3", "Strange Fruit"),
        ("Download/c.mp3", "Lies"),
        ("Hits/01.mp3", "Fernando"),
        ("Low - Trust (2005)/01.mp3", "Canada (typed)"),
        ("Low - Trust (2005)/02.mp3", "Tonight"),
    ];
    phone.says("lite-mv-folder", &LABELS, &titles).await;
}

#[tokio::test]
async fn an_album_leaves_its_folder_for_one_it_shares() {
    let phone = Phone::new("lite-mv-share").await;
    phone.mv("Trust/01.mp3", "Download/01.mp3");
    phone.mv("Trust/02.mp3", "Download/02.mp3");
    let titles = [
        ("Download/01.mp3", "Canada (typed)"),
        ("Download/02.mp3", "Tonight"),
        ("Download/a.mp3", "Sinnerman (long)"),
        ("Download/b.mp3", "Strange Fruit"),
        ("Download/c.mp3", "Lies"),
        ("Hits/01.mp3", "Fernando"),
    ];
    phone.says("lite-mv-share", &LABELS, &titles).await;
}

#[tokio::test]
async fn an_album_gets_a_folder_of_its_own() {
    let phone = Phone::new("lite-mv-own").await;
    phone.mv("Download/c.mp3", "Sixes/c.mp3");
    let titles = [
        ("Download/a.mp3", "Sinnerman (long)"),
        ("Download/b.mp3", "Strange Fruit"),
        ("Hits/01.mp3", "Fernando"),
        ("Sixes/c.mp3", "Lies"),
        ("Trust/01.mp3", "Canada (typed)"),
        ("Trust/02.mp3", "Tonight"),
    ];
    phone.says("lite-mv-own", &LABELS, &titles).await;
}

/// The folder an album left is another's: what was typed for the first is not.
#[tokio::test]
async fn two_albums_swap_folders_file_by_file() {
    let phone = Phone::new("lite-mv-other").await;
    phone.mv("Trust/01.mp3", "x/01.mp3");
    phone.mv("Trust/02.mp3", "x/02.mp3");
    phone.mv("Hits/01.mp3", "Trust/01.mp3");
    phone.mv("x/01.mp3", "Hits/01.mp3");
    phone.mv("x/02.mp3", "Hits/02.mp3");
    let titles = [
        ("Download/a.mp3", "Sinnerman (long)"),
        ("Download/b.mp3", "Strange Fruit"),
        ("Download/c.mp3", "Lies"),
        ("Hits/01.mp3", "Canada (typed)"),
        ("Hits/02.mp3", "Tonight"),
        ("Trust/01.mp3", "Fernando"),
    ];
    phone.says("lite-mv-other", &LABELS, &titles).await;
}

#[tokio::test]
async fn folders_swap_names() {
    let phone = Phone::new("lite-mv-names").await;
    phone.mv("Trust", "x");
    phone.mv("Hits", "Trust");
    phone.mv("x", "Hits");
    let titles = [
        ("Download/a.mp3", "Sinnerman (long)"),
        ("Download/b.mp3", "Strange Fruit"),
        ("Download/c.mp3", "Lies"),
        ("Hits/01.mp3", "Canada (typed)"),
        ("Hits/02.mp3", "Tonight"),
        ("Trust/01.mp3", "Fernando"),
    ];
    phone.says("lite-mv-names", &LABELS, &titles).await;
}

/// Files right in the music folder, where a phone may have them too.
#[tokio::test]
async fn songs_outside_any_folder() {
    let phone = Phone::new("lite-mv-root").await;
    phone.mv("Trust/01.mp3", "01.mp3");
    phone.mv("Trust/02.mp3", "02.mp3");
    phone.scan().await;
    phone.title("02.mp3", "Tonight (typed)").await;
    phone.mv("02.mp3", "x");
    phone.mv("01.mp3", "02.mp3");
    phone.mv("x", "01.mp3");
    let titles = [
        ("01.mp3", "Tonight (typed)"),
        ("02.mp3", "Canada (typed)"),
        ("Download/a.mp3", "Sinnerman (long)"),
        ("Download/b.mp3", "Strange Fruit"),
        ("Download/c.mp3", "Lies"),
        ("Hits/01.mp3", "Fernando"),
    ];
    phone.says("lite-mv-root", &LABELS, &titles).await;
}

/// None of its songs moved, but another album's came into its folder.
#[tokio::test]
async fn an_album_is_not_alone_in_its_folder_any_more() {
    let phone = Phone::new("lite-mv-guest").await;
    phone.mv("Hits/01.mp3", "Trust/03.mp3");
    let titles = [
        ("Download/a.mp3", "Sinnerman (long)"),
        ("Download/b.mp3", "Strange Fruit"),
        ("Download/c.mp3", "Lies"),
        ("Trust/01.mp3", "Canada (typed)"),
        ("Trust/02.mp3", "Tonight"),
        ("Trust/03.mp3", "Fernando"),
    ];
    phone.says("lite-mv-guest", &LABELS, &titles).await;
}

/// The discs of an album are one home.
#[tokio::test]
async fn an_album_is_split_in_two_discs() {
    let phone = Phone::new("lite-mv-discs").await;
    phone.mv("Trust/01.mp3", "Low/Trust/CD1/01.mp3");
    phone.mv("Trust/02.mp3", "Low/Trust/CD2/01.mp3");
    let titles = [
        ("Download/a.mp3", "Sinnerman (long)"),
        ("Download/b.mp3", "Strange Fruit"),
        ("Download/c.mp3", "Lies"),
        ("Hits/01.mp3", "Fernando"),
        ("Low/Trust/CD1/01.mp3", "Canada (typed)"),
        ("Low/Trust/CD2/01.mp3", "Tonight"),
    ];
    phone.says("lite-mv-discs", &LABELS, &titles).await;
}
