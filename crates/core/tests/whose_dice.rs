//! [`whose_details`] at random: songs of a library by tags thrown around, with a hub
//! that is stopped between a scan and what follows it, files that come and go, and
//! details typed at any moment. `REKORD_SEEDS=1..50`.

#[path = "http_support/mod.rs"]
mod support;

use axum::http::{Method, StatusCode};
use rekord_core::edition::Edition;
use rekord_core::scan::{scan_library_opts, ScanMode, ScanOptions};
use rekord_core::{build_router, prepare_hub_state, HubOptions, UiDirs};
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

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as usize % sides
    }
}

const FOLDERS: [&str; 7] = [
    "",
    "Download",
    "Trust",
    "Low/Trust",
    "Low/Trust/CD1",
    "Low/Trust/CD2",
    "Music/Hits",
];
/// The same with no folder of one level, nor songs in the root: `REKORD_DEEP=1`.
const DEEP: [&str; 7] = [
    "In/Box",
    "Phone/Download",
    "My/Trust",
    "Low/Trust",
    "Low/Trust/CD1",
    "Low/Trust/CD2",
    "Music/Hits",
];

fn folders() -> [&'static str; 7] {
    if std::env::var_os("REKORD_DEEP").is_some() {
        DEEP
    } else {
        FOLDERS
    }
}

const NAMES: [&str; 4] = ["01.mp3", "02.mp3", "03.mp3", "04.mp3"];
const ALBUMS: [(&str, &str); 3] = [("Low", "Trust"), ("Abba", "Gold"), ("Nina", "Blues")];

#[derive(Clone, Debug)]
struct Is {
    album: String,
    title: String,
    genre: String,
    plays: u64,
}

struct World {
    hub: Hub,
    key: String,
    dice: Dice,
    songs: BTreeMap<String, Is>,
    labels: BTreeMap<String, String>,
    made: usize,
    gone: Vec<String>,
    /// Paths of deleted songs: another file with that name takes over what is kept for
    /// the one that may come back.
    left: Vec<String>,
    log: Vec<String>,
}

type Known = (
    BTreeMap<String, String>,
    BTreeMap<String, String>,
    BTreeMap<String, String>,
);

fn known(hub: &Hub) -> Known {
    let all = |sql: &str| -> BTreeMap<String, String> {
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
        hub.state.db.with_conn(read).unwrap()
    };
    (
        all("SELECT folder_key, label FROM albums"),
        all("SELECT rel_path, title FROM tracks"),
        all("SELECT rel_path, genre FROM tracks"),
    )
}

impl World {
    fn free(&mut self) -> String {
        loop {
            let (folder, name) = (folders()[self.dice.roll(7)], NAMES[self.dice.roll(4)]);
            let rel = format!("{folder}/{name}")
                .trim_start_matches('/')
                .to_string();
            if !self.songs.contains_key(&rel)
                && !self.left.contains(&rel)
                && !self.hub.root.join(&rel).exists()
            {
                return rel;
            }
        }
    }

    fn any(&mut self) -> String {
        let n = self.dice.roll(self.songs.len());
        self.songs.keys().nth(n).unwrap().clone()
    }

    fn mv(&self, from: &str, to: &str) {
        let to = self.hub.root.join(to);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::rename(self.hub.root.join(from), to).unwrap();
    }

    fn add(&mut self) {
        let i = self.made;
        self.made += 1;
        // Not an album that was deleted: what was typed for it comes back, and well it does.
        let (artist, album) = loop {
            let (artist, album) = ALBUMS[self.dice.roll(3)];
            if !self.gone.contains(&format!("{artist}/{album}")) {
                break (artist, album);
            }
        };
        let title = format!("Song {i}");
        let rel = self.free();
        self.hub
            .file(&rel, &song(artist, album, &title, 1 + i * 40));
        self.log
            .push(format!("new {rel}: {artist}/{album} {title}"));
        let album = format!("{artist}/{album}");
        self.labels.entry(album.clone()).or_default();
        self.songs.insert(
            rel,
            Is {
                album,
                title,
                genre: String::new(),
                plays: 0,
            },
        );
    }

    /// Some change places, all at once.
    fn shuffle(&mut self) {
        let mut going = Vec::new();
        for n in 0..1 + self.dice.roll(4) {
            if self.songs.is_empty() {
                break;
            }
            let rel = self.any();
            let away = format!("away-{n}");
            self.mv(&rel, &away);
            going.push((away, rel.clone(), self.songs.remove(&rel).unwrap()));
        }
        for (away, was, what) in going {
            let rel = self.free();
            self.mv(&away, &rel);
            self.log.push(format!("{was} -> {rel}"));
            self.songs.insert(rel, what);
        }
    }

    /// The names of two folders are swapped, or one gets a new one.
    fn folder(&mut self) {
        let (a, b) = (
            folders()[1 + self.dice.roll(3)],
            ["Hits", "Low/Other", "Trust"][self.dice.roll(3)],
        );
        let at = |f: &str| self.hub.root.join(f);
        if a == b
            || !at(a).is_dir()
            || b.starts_with(&format!("{a}/"))
            || a.starts_with(&format!("{b}/"))
        {
            return;
        }
        self.mv(a, "away-folder");
        if at(b).is_dir() {
            self.mv(b, a);
        }
        self.mv("away-folder", b);
        self.log.push(format!("folders {a} <-> {b}"));
        let inside = |rel: &str, f: &str| {
            rel.strip_prefix(f)
                .filter(|r| r.starts_with('/'))
                .map(str::to_string)
        };
        self.songs = std::mem::take(&mut self.songs)
            .into_iter()
            .map(|(rel, is)| {
                let to = match (inside(&rel, a), inside(&rel, b)) {
                    (Some(rest), _) => format!("{b}{rest}"),
                    (_, Some(rest)) => format!("{a}{rest}"),
                    _ => rel,
                };
                (to, is)
            })
            .collect();
    }

    async fn save(&mut self, uri: &str, body: Value) {
        self.log.push(format!("{body}"));
        let r = req(Method::POST, uri).header(HEADER, &self.key).json(body);
        let res = self.hub.send(r.build()).await;
        assert_eq!(
            res.status,
            StatusCode::OK,
            "{uri}: {} {:#?}",
            res.json(),
            self.log
        );
    }

    async fn edit(&mut self, step: usize) {
        let n = self.dice.roll(1000);
        match self.dice.roll(3) {
            0 => {
                let here: Vec<String> = self.songs.values().map(|s| s.album.clone()).collect();
                let album = here[self.dice.roll(here.len())].clone();
                let label = format!("Label {step}.{n}");
                let body = json!({ "albumPath": album, "patch": { "label": label } });
                self.save("/api/v1/album-info/save", body).await;
                self.labels.insert(album, label);
            }
            1 => {
                let rel = self.any();
                let title = format!("Typed {step}.{n}");
                let body = json!({ "relPath": rel, "patch": { "title": title } });
                self.save("/api/v1/track-info/save", body).await;
                self.songs.get_mut(&rel).unwrap().title = title;
            }
            _ => {
                let rel = self.any();
                rekord_core::user_state::update_user_state(&self.hub.data, "default", None, |s| {
                    let n = s.play_counts.get(&rel).and_then(Value::as_u64).unwrap_or(0);
                    s.play_counts.insert(rel.clone(), json!(n + 1));
                })
                .unwrap();
                self.songs.get_mut(&rel).unwrap().plays += 1;
                self.log.push(format!("play {rel}"));
            }
        }
    }

    /// What a fetch finds for a song is in the file next to it and in the catalog.
    fn fetch(&mut self, step: usize) {
        let rel = self.any();
        if !self.songs[&rel].genre.is_empty() {
            return;
        }
        let genre = format!("Genre{step}{}", self.dice.roll(100));
        let meta = rekord_core::metadata::providers::FetchedTrackMeta {
            ok: true,
            genre: Some(genre.clone()),
            source: Some("deezer".into()),
            ..Default::default()
        };
        self.hub.state.db.apply_track_meta(&rel, &meta).unwrap();
        let file = self.hub.root.join(&rel);
        let name = file.file_name().unwrap().to_str().unwrap().to_string();
        rekord_core::metadata::sidecar::mutate_tracks(file.parent().unwrap(), |rows| {
            let row = rows.entry(name).or_insert_with(|| json!({}));
            row["genre"] = json!(genre);
            row["source"] = json!("deezer");
            Ok((true, ()))
        })
        .unwrap();
        self.log.push(format!("fetched {rel}: {genre}"));
        self.songs.get_mut(&rel).unwrap().genre = genre;
    }

    /// A scan, and the hub is stopped before anything follows it.
    fn cut_scan(&mut self) {
        let opts = ScanOptions {
            edition: Edition::Lite,
            mode: ScanMode::Incremental,
            ..Default::default()
        };
        scan_library_opts(&self.hub.state.db, &self.hub.root, opts).unwrap();
        self.log.push("scan, stopped before the rest".into());
    }

    fn restart(&mut self) {
        let key = rekord_core::access_key::SessionKey::generate();
        self.key = key.reveal().to_string();
        let opts = HubOptions {
            edition: Edition::Lite,
            session_key: Some(key),
            cache_dir: Some(self.hub.base.join("cache")),
            bind: "127.0.0.1:0".parse().unwrap(),
            data_dir: self.hub.data.clone(),
            ..Default::default()
        };
        self.hub.state = prepare_hub_state(&opts, Some(&self.hub.root), None).unwrap();
        self.hub.app = build_router(self.hub.state.clone(), UiDirs::default());
        self.log.push("restart".into());
    }

    async fn scan(&mut self) {
        self.log.push("scan".into());
        self.hub
            .state
            .run_scan_mode(ScanMode::Incremental)
            .await
            .unwrap();
    }

    fn want(&self) -> Known {
        let of = |f: fn(&Is) -> String| -> BTreeMap<String, String> {
            self.songs
                .iter()
                .map(|(rel, is)| (rel.clone(), f(is)))
                .collect()
        };
        let labels = self.labels.iter();
        let labels = labels.filter(|(album, _)| self.songs.values().any(|s| s.album == **album));
        (
            labels.map(|(a, b)| (a.clone(), b.clone())).collect(),
            of(|is| is.title.clone()),
            of(|is| is.genre.clone()),
        )
    }

    /// The files in the music folders say it too.
    fn on_disk(&self, seed: u64, step: usize) {
        for (rel, is) in self.songs.iter().filter(|(_, is)| !is.genre.is_empty()) {
            let file = self.hub.root.join(rel);
            let raw = std::fs::read_to_string(file.with_file_name("kord-trackinfo.json"));
            let rows: Value = serde_json::from_str(&raw.unwrap_or_default()).unwrap_or_default();
            let row = &rows[file.file_name().unwrap().to_str().unwrap()];
            assert_eq!(
                row["genre"],
                json!(is.genre),
                "{rel}, seed {seed}, step {step}: {:#?}",
                self.log
            );
        }
    }

    fn check(&self, seed: u64, when: &str) {
        assert_eq!(
            known(&self.hub),
            self.want(),
            "seed {seed}, {when}: {:#?}",
            self.log
        );
        let plays = rekord_core::user_state::load_user_state(&self.hub.data, "default").play_counts;
        let mut plays: BTreeMap<String, u64> = plays
            .iter()
            .map(|(k, v)| (k.clone(), v.as_u64().unwrap()))
            .collect();
        plays.retain(|k, _| self.songs.contains_key(k));
        let want: BTreeMap<String, u64> = self
            .songs
            .iter()
            .filter(|(_, is)| is.plays > 0)
            .map(|(rel, is)| (rel.clone(), is.plays))
            .collect();
        assert_eq!(plays, want, "plays, seed {seed}, {when}: {:#?}", self.log);
    }
}

async fn thrown_around(seed: u64, with_come_and_go: bool, with_folders: bool) {
    let (hub, key) = Hub::lite(&format!("whose-dice-{seed}"));
    let mut w = World {
        hub,
        key,
        dice: Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
        songs: BTreeMap::new(),
        labels: BTreeMap::new(),
        made: 0,
        gone: Vec::new(),
        left: Vec::new(),
        log: Vec::new(),
    };
    for _ in 0..4 + w.dice.roll(5) {
        w.add();
    }
    w.scan().await;
    for step in 0..7 {
        for _ in 0..w.dice.roll(4) {
            w.edit(step).await;
        }
        if w.dice.roll(3) == 0 {
            w.fetch(step);
        }
        for _ in 0..w.dice.roll(3) {
            w.shuffle();
            w.cut_scan();
        }
        if w.dice.roll(3) == 0 {
            w.restart();
            if w.dice.roll(2) == 0 {
                w.edit(step + 100).await;
            }
        }
        if with_folders && w.dice.roll(3) == 0 {
            w.folder();
        } else {
            w.shuffle();
        }
        if with_come_and_go {
            if w.dice.roll(3) == 0 && w.gone.len() < 3 {
                w.add();
            }
            if w.dice.roll(3) == 0 && w.songs.len() > 2 {
                // Not one that just moved: nobody could tell.
                w.cut_scan();
                let rel = w.any();
                let is = w.songs.remove(&rel).unwrap();
                std::fs::remove_file(w.hub.root.join(&rel)).unwrap();
                w.log.push(format!("deleted {rel}"));
                w.left.push(rel);
                if !w.songs.values().any(|s| s.album == is.album) {
                    w.labels.remove(&is.album);
                    w.gone.push(is.album);
                }
            }
        }
        w.scan().await;
        w.check(seed, "after a scan");
        w.scan().await;
        w.check(seed, "after another");
        w.on_disk(seed, step);
    }
    // A hub that has only the music folder to go by.
    let (other, _) = Hub::lite(&format!("whose-dice-{seed}-again"));
    std::fs::remove_dir_all(&other.root).unwrap();
    std::fs::rename(&w.hub.root, &other.root).unwrap();
    other
        .state
        .run_scan_mode(ScanMode::Incremental)
        .await
        .unwrap();
    let (got, want) = (known(&other), w.want());
    assert_eq!(got, want, "seed {seed}, in a new catalog: {:#?}", w.log);
}

fn seeds() -> std::ops::Range<u64> {
    let seeds = std::env::var("REKORD_SEEDS").unwrap_or_else(|_| "1..25".into());
    let (from, to) = seeds.split_once("..").unwrap();
    from.parse().unwrap()..to.parse().unwrap()
}

/// All of them, and what failed.
async fn run(come_and_go: bool, folders: bool) {
    let mut failed = Vec::new();
    for seed in seeds() {
        let done = tokio::spawn(thrown_around(seed, come_and_go, folders)).await;
        if done.is_err() {
            failed.push(seed);
        }
    }
    assert!(failed.is_empty(), "seeds that failed: {failed:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn songs_that_move() {
    run(false, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn songs_that_come_and_go() {
    run(true, false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn folders_that_get_other_names() {
    run(false, true).await;
}
