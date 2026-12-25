//! A small library whose files are moved around at random, several at a time,
//! between one scan and the next. Every file is a recording of its own and what
//! is typed for it has its number in it: whatever happens, nothing of a recording
//! may ever show on another one.

#[path = "http_support/mod.rs"]
mod support;

use rekord_core::db::{field, Db};
use rekord_core::metadata::{album_info_save, track_info_save, AlbumMetaPatch, TrackMetaPatch};
use rekord_core::selection::{read_library_selection, write_library_selection, SelectionScope};
use rekord_core::user_state::{load_user_state, update_user_state};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};
use support::Hub;

/// xorshift: the same numbers for the same seed.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as usize % n
    }

    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    fn pick<T: Clone>(&mut self, from: &[T]) -> Option<T> {
        (!from.is_empty()).then(|| from[self.below(from.len())].clone())
    }
}

/// What a person did with a recording. The numbers are its own, or of the one
/// that was deleted before it came to the same place.
#[derive(Debug, Clone, Default, PartialEq)]
struct Mine {
    title: Option<String>,
    /// `Some(None)`: emptied.
    genre: Option<Option<String>>,
    favorite: bool,
    in_playlist: bool,
    plays: Option<u64>,
    mood: bool,
    record: Option<u64>,
    recent: bool,
    excluded: bool,
    queued: bool,
}

/// The recordings of an album and its label: typed, `Some(None)` if emptied.
type Albums = BTreeMap<String, (BTreeSet<u32>, Option<Option<String>>)>;

const TRACKS: &str = "kord-trackinfo.json";
const ALBUM: &str = "kord-albuminfo.json";
const ACCOUNT: &str = "default";
const NAMES: usize = 9;

struct World {
    hub: Hub,
    rng: Rng,
    /// What is on the disk: path → recording.
    disk: BTreeMap<String, u32>,
    next: u32,
    /// As of the last scan.
    known: BTreeMap<u32, Mine>,
    dead: BTreeSet<u32>,
    /// Written again since then, as by a tag editor. One that has another name too
    /// may not be recognised, and is then another recording ([`World::surely_known`]).
    retagged: BTreeSet<u32>,
    /// How long a recording lasts, by the number it had first: one that was not
    /// recognised has another number since.
    sound: BTreeMap<u32, u32>,
    /// What an account that chose some of the library sees.
    kid: String,
    shown: BTreeSet<u32>,
    albums: Albums,
    playlist: String,
    /// A sidecar was put over another one: were the files that came with it to
    /// go on before the scan, no one could tell that it is not the folder's.
    settled: bool,
    /// Where every file was at the last scan, and every sidecar: path → the
    /// one of then.
    was: BTreeMap<u32, String>,
    /// The same, also by a scan that was not followed.
    seen: BTreeMap<u32, String>,
    sidecars: BTreeMap<String, String>,
    /// What each sidecar said then.
    said: BTreeMap<String, Vec<u8>>,
    /// What was done, for the message.
    log: Vec<String>,
}

fn folder_of(rel: &str) -> &str {
    rel.rsplit_once('/').unwrap().0
}

fn name_of(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap()
}

/// Its album, or the album of a folder inside it.
fn album_of(rel: &str) -> &str {
    let artist = rel.find('/').unwrap() + 1;
    &rel[..artist + rel[artist..].find('/').unwrap()]
}

/// The recording a typed value is of: `T12` → 12.
fn number(value: &str) -> u32 {
    value[1..].parse().unwrap()
}

/// A silent WAV, 1 byte per millisecond, and some more at the end: tags.
fn wav(ms: u32, tags: u32) -> Vec<u8> {
    let mut out = b"RIFF".to_vec();
    let rest = if tags > 0 { 8 + tags } else { 0 };
    out.extend((36 + ms + rest).to_le_bytes());
    out.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    out.extend(1000u32.to_le_bytes());
    out.extend(1000u32.to_le_bytes());
    out.extend(b"\x01\0\x08\0data");
    out.extend(ms.to_le_bytes());
    out.extend(vec![128u8; ms as usize]);
    if tags > 0 {
        out.extend(b"junk");
        out.extend(tags.to_le_bytes());
        out.extend(vec![0u8; tags as usize]);
    }
    out
}

impl World {
    fn new(seed: u64) -> Self {
        let hub = Hub::new(&format!("model-{seed}"));
        let playlist = hub.state.db.create_playlist(ACCOUNT, "Mix").unwrap().id;
        let kid = rekord_core::accounts::create_account(&hub.data, "Kid").unwrap();
        let mut world = Self {
            hub,
            rng: Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
            disk: BTreeMap::new(),
            next: 1,
            known: BTreeMap::new(),
            dead: BTreeSet::new(),
            retagged: BTreeSet::new(),
            sound: BTreeMap::new(),
            kid: kid.created_account_id.unwrap(),
            shown: BTreeSet::new(),
            albums: BTreeMap::new(),
            playlist,
            settled: false,
            was: BTreeMap::new(),
            seen: BTreeMap::new(),
            sidecars: BTreeMap::new(),
            said: BTreeMap::new(),
            log: Vec::new(),
        };
        for folder in ["ArtA/One", "ArtA/Two", "ArtB/Three"] {
            for n in 1..=3 {
                world.create(&format!("{folder}/{n:02}.wav"));
            }
        }
        world
    }

    fn create(&mut self, rel: &str) {
        let id = self.next;
        self.next += 1;
        self.write(rel, id, 0);
        self.disk.insert(rel.to_string(), id);
        self.log.push(format!("new {rel} = {id}"));
    }

    fn write(&self, rel: &str, id: u32, tags: u32) {
        let path = self.hub.root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let sound = self.sound.get(&id).unwrap_or(&id);
        fs::write(&path, wav(2000 + 1500 * sound, tags)).unwrap();
        let age = 90_000 + 10 * u64::from(id) + 100_000 * u64::from(tags);
        let file = fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::now() - Duration::from_secs(age))
            .unwrap();
    }

    /// The same recording with other tags.
    fn retag(&mut self, rel: &str) {
        let id = self.disk[rel];
        self.write(rel, id, 2 * (1 + self.log.len() as u32));
        self.retagged.insert(id);
        self.log.push(format!("tag {rel} = {id}"));
    }

    /// Never the last ones: a library with nothing in it is a disk that is away.
    fn delete(&mut self, rel: &str) {
        if self.disk.len() < 3 {
            return;
        }
        fs::remove_file(self.hub.root.join(rel)).unwrap();
        let id = self.disk.remove(rel).unwrap();
        self.log.push(format!("rm {rel} = {id}"));
    }

    /// All these files at once: names may go round. Nothing is written over.
    fn rename(&mut self, moves: &[(String, String)]) -> bool {
        let leaving: BTreeSet<&String> = moves.iter().map(|m| &m.0).collect();
        let arriving: BTreeSet<&String> = moves.iter().map(|m| &m.1).collect();
        if arriving.len() < moves.len()
            || arriving
                .iter()
                .any(|to| self.disk.contains_key(*to) && !leaving.contains(to))
        {
            return false;
        }
        let root = &self.hub.root;
        for (i, (from, _)) in moves.iter().enumerate() {
            fs::rename(root.join(from), root.join(format!("away-{i}"))).unwrap();
        }
        let ids: Vec<u32> = moves
            .iter()
            .map(|(from, _)| self.disk.remove(from).unwrap())
            .collect();
        for (i, (from, to)) in moves.iter().enumerate() {
            let path = root.join(to);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::rename(root.join(format!("away-{i}")), path).unwrap();
            self.disk.insert(to.clone(), ids[i]);
            self.log.push(format!("mv {from} {to} = {}", ids[i]));
        }
        true
    }

    fn files(&self) -> Vec<String> {
        self.disk.keys().cloned().collect()
    }

    fn folders(&self) -> Vec<String> {
        let all: BTreeSet<&str> = self.disk.keys().map(|rel| folder_of(rel)).collect();
        all.into_iter().map(str::to_string).collect()
    }

    fn files_in(&self, folder: &str) -> Vec<String> {
        let mut files = self.files();
        files.retain(|rel| folder_of(rel) == folder);
        files
    }

    fn some_name(&mut self) -> String {
        format!("{:02}.wav", 1 + self.rng.below(NAMES))
    }

    fn some_folder(&mut self) -> String {
        let folders = [
            "ArtA/One",
            "ArtA/Two",
            "ArtB/Three",
            "ArtB/Four",
            "ArtA/One/CD1",
            "ArtA/One/CD2",
            "ArtB/Four/CD1",
        ];
        self.rng.pick(&folders).unwrap().to_string()
    }

    /// A whole folder gets another name, with all there is in it.
    fn rename_folder(&mut self, from: &str, to: &str) {
        let root = &self.hub.root;
        let inside = |a: &str, b: &str| a == b || a.starts_with(&format!("{b}/"));
        if inside(from, to) || inside(to, from) || root.join(to).exists() {
            return;
        }
        fs::create_dir_all(root.join(folder_of(to))).unwrap();
        fs::rename(root.join(from), root.join(to)).unwrap();
        let moving: Vec<String> = self.files();
        for rel in moving.into_iter().filter(|rel| inside(rel, from)) {
            let id = self.disk.remove(&rel).unwrap();
            self.disk.insert(rel.replacen(from, to, 1), id);
        }
        let sidecars = std::mem::take(&mut self.sidecars).into_iter();
        self.sidecars = sidecars
            .map(|(path, was)| {
                let there = inside(&path, from).then(|| path.replacen(from, to, 1));
                (there.unwrap_or(path), was)
            })
            .collect();
        self.log.push(format!("mvdir {from} {to}"));
    }

    fn steps(&mut self) {
        for _ in 0..1 + self.rng.below(4) {
            if !self.settled {
                self.step();
            }
        }
    }

    fn step(&mut self) {
        let files = self.files();
        let Some(file) = self.rng.pick(&files) else {
            let (folder, name) = (self.some_folder(), self.some_name());
            return self.create(&format!("{folder}/{name}"));
        };
        let other = self.rng.pick(&files).unwrap();
        let folder = folder_of(&file).to_string();
        match self.rng.below(18) {
            0 => {
                let name = self.some_name();
                self.rename(&[(file, format!("{folder}/{name}"))]);
            }
            1 | 2 if file != other => {
                self.rename(&[(file.clone(), other.clone()), (other, file)]);
            }
            // A chain, closed or not.
            3 => {
                let third = self.rng.pick(&files).unwrap();
                let end = format!("{}/{}", self.some_folder(), self.some_name());
                let last = if self.rng.chance(50) {
                    file.clone()
                } else {
                    end
                };
                if file != other && other != third && file != third {
                    self.rename(&[(file, other.clone()), (other, third.clone()), (third, last)]);
                }
            }
            // Renumbered, up or down.
            4 | 5 => {
                let up = self.rng.chance(50);
                let moves: Vec<_> = self
                    .files_in(&folder)
                    .into_iter()
                    .map(|rel| {
                        let n: usize = name_of(&rel)[..2].parse().unwrap();
                        let n = if up { n + 1 } else { n.max(1) - 1 };
                        (rel, format!("{folder}/{n:02}.wav"))
                    })
                    .collect();
                self.rename(&moves);
            }
            6 | 7 => {
                let to = self.some_folder();
                let name = if self.rng.chance(50) {
                    self.some_name()
                } else {
                    name_of(&file).to_string()
                };
                self.rename(&[(file, format!("{to}/{name}"))]);
            }
            8 | 9 => {
                let to = self.some_folder();
                self.rename_folder(&folder, &to);
            }
            10 => {
                let to = folder_of(&other).to_string();
                self.rename_folder(&folder, "ArtA/away");
                self.rename_folder(&to, &folder);
                self.rename_folder("ArtA/away", &to);
                if self.hub.root.join("ArtA/away").exists() {
                    self.rename_folder("ArtA/away", &folder);
                }
            }
            11 | 12 => self.merge(&folder, folder_of(&other)),
            // Half of them elsewhere.
            13 => {
                let to = self.some_folder();
                let moves: Vec<_> = self
                    .files_in(&folder)
                    .into_iter()
                    .step_by(2)
                    .map(|rel| (rel.clone(), format!("{to}/{}", name_of(&rel))))
                    .collect();
                self.rename(&moves);
            }
            14 => self.delete(&file),
            // Another recording in the place of one, or next to it.
            15 => {
                if self.rng.chance(50) {
                    self.delete(&file);
                    if !self.disk.contains_key(&file) {
                        self.create(&file);
                    }
                } else {
                    let rel = format!("{folder}/{}", self.some_name());
                    if !self.disk.contains_key(&rel) {
                        self.create(&rel);
                    }
                }
            }
            16 => {
                let all = self.rng.chance(30);
                for rel in self.files_in(&folder) {
                    if all || rel == file {
                        self.retag(&rel);
                    }
                }
            }
            _ if self.rng.chance(20) => {
                for rel in self.files_in(&folder) {
                    self.delete(&rel);
                }
                if self.files_in(&folder).is_empty() {
                    self.remove_sidecar(&format!("{folder}/{TRACKS}"));
                }
            }
            _ => {}
        }
    }

    /// The files of a folder go into another one, with free names. The sidecar
    /// goes over the one that is there, stays behind or is deleted.
    fn merge(&mut self, from: &str, to: &str) {
        if from == to {
            return;
        }
        let first = self.files_in(to).len() + 1;
        let moves: Vec<_> = self
            .files_in(from)
            .into_iter()
            .enumerate()
            .map(|(i, rel)| {
                let same = format!("{to}/{}", name_of(&rel));
                let free = !self.disk.contains_key(&same);
                let name = format!("{to}/{:02}.wav", 20 + first + i);
                (rel, if free { same } else { name })
            })
            .collect();
        if !self.rename(&moves) {
            return;
        }
        let how = self.rng.below(3);
        let nested = |a: &str, b: &str| a.starts_with(&format!("{b}/"));
        let same_album = nested(from, to) || nested(to, from);
        for file in [TRACKS, ALBUM] {
            if file == ALBUM && same_album {
                continue;
            }
            let (there, here) = (format!("{from}/{file}"), format!("{to}/{file}"));
            let Some(was) = self.sidecars.get(&there).cloned() else {
                continue;
            };
            // With one that can be recognised: else nobody could tell it from a
            // sidecar written by hand.
            let theirs = moves.iter().any(|(_, new)| {
                self.was_beside(new, &was) && !self.retagged.contains(&self.disk[new])
            });
            if how == 0 && theirs {
                let root = &self.hub.root;
                fs::rename(root.join(&there), root.join(&here)).unwrap();
                self.sidecars.remove(&there);
                self.sidecars.insert(here, was);
                self.settled = true;
            } else if how == 1 {
                self.remove_sidecar(&there);
            }
        }
        let _ = fs::remove_dir(self.hub.root.join(from));
        self.log.push(format!("merged {from} {to}, sidecar {how}"));
    }

    /// Something is done in the app with some of the recordings.
    fn touch(&mut self) {
        let files = self.files();
        let albums: Vec<String> = self.albums.keys().cloned().collect();
        if let Some(key) = self.rng.pick(&albums).filter(|_| self.rng.chance(60)) {
            let label = &mut self.albums.get_mut(&key).unwrap().1;
            let typed = match label {
                Some(Some(_)) if self.rng.chance(40) => None,
                _ => Some(format!("L{}", self.log.len())),
            };
            self.log.push(format!("touch label {key} = {typed:?}"));
            let patch = AlbumMetaPatch {
                label: Some(typed.clone().unwrap_or_default()),
                ..Default::default()
            };
            album_info_save(&self.hub.root, &self.hub.state.db, &key, patch).unwrap();
            *label = Some(typed);
        }
        for _ in 0..3 {
            let Some(rel) = self.rng.pick(&files) else {
                return;
            };
            let id = self.disk[&rel];
            let what = self.rng.below(10);
            self.log.push(format!("touch {what} {rel} = {id}"));
            let db = &self.hub.state.db;
            let save = |patch: TrackMetaPatch| {
                track_info_save(&self.hub.root, db, &rel, patch, true).unwrap();
            };
            let state = |f: &dyn Fn(&mut rekord_core::user_state::UserStateV1)| {
                update_user_state(&self.hub.data, ACCOUNT, None, |s| f(s)).unwrap();
            };
            let mine = self.known.get_mut(&id).unwrap();
            match what {
                0 | 1 => {
                    let title = format!("T{id}");
                    save(TrackMetaPatch {
                        title: Some(title.clone()),
                        ..Default::default()
                    });
                    mine.title = Some(title);
                }
                2 | 3 => {
                    let genre = (mine.genre.as_ref().is_none_or(Option::is_none)
                        || self.rng.chance(30))
                    .then(|| format!("G{id}"));
                    save(TrackMetaPatch {
                        genre: Some(genre.clone().unwrap_or_default()),
                        ..Default::default()
                    });
                    mine.genre = Some(genre);
                }
                4 => {
                    db.merge_favorites_by_rel_paths(ACCOUNT, std::slice::from_ref(&rel))
                        .unwrap();
                    mine.favorite = true;
                }
                5 if !mine.in_playlist => {
                    let track = db.track_id_by_rel(&rel).unwrap().unwrap();
                    db.add_to_playlist(ACCOUNT, &self.playlist, track).unwrap();
                    mine.in_playlist = true;
                }
                6 => {
                    let plays = u64::from(id) + 1000;
                    state(&|s| {
                        s.play_counts.insert(rel.clone(), json!(plays));
                        s.recent_rel_paths.retain(|r| *r != rel);
                        s.recent_rel_paths.push(rel.clone());
                    });
                    mine.plays = Some(plays);
                    mine.recent = true;
                }
                7 => {
                    let choice = self.rng.below(3);
                    let mut chosen = read_library_selection(&self.hub.data, &self.kid).unwrap();
                    match choice {
                        0 => chosen.tracks.push(rel.clone()),
                        1 => chosen.albums.push(album_of(&rel).to_string()),
                        _ => chosen
                            .artists
                            .push(rel.split('/').next().unwrap().to_string()),
                    }
                    write_library_selection(&self.hub.data, &self.kid, &chosen).unwrap();
                }
                8 => {
                    state(&|s| {
                        s.excluded_rel_paths.retain(|r| *r != rel);
                        s.excluded_rel_paths.push(rel.clone());
                        let queue = s.settings.entry("queue");
                        let queue = queue.or_insert(json!({ "relPaths": [] }));
                        let paths = queue["relPaths"].as_array_mut().unwrap();
                        paths.retain(|r| *r != json!(rel));
                        paths.push(json!(rel));
                    });
                    mine.excluded = true;
                    mine.queued = true;
                }
                _ => {
                    state(&|s| {
                        s.track_moods.insert(rel.clone(), json!(["chill_relax"]));
                        let records = s.settings.entry("plectr").or_insert(json!({ "bests": {} }));
                        records["bests"][&rel] =
                            json!({ "score": id, "accuracy": 0.5, "updatedAt": "2026-01-01" });
                    });
                    mine.mood = true;
                    mine.record = Some(u64::from(id));
                }
            }
        }
    }

    /// What the hub says of the file at `rel` now.
    fn told(&self, db: &Db, rel: &str) -> Mine {
        let (title, genre, user) = db
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT title, genre, user_fields FROM tracks WHERE rel_path = ?1",
                    [rel],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, Option<String>>(1)?,
                            r.get::<_, i64>(2)?,
                        ))
                    },
                )?)
            })
            .unwrap_or_else(|e| panic!("{rel} is not in the catalog: {e}"));
        Mine {
            title: (user & field::TITLE != 0).then_some(title),
            genre: (user & field::GENRE != 0).then_some(genre),
            ..Default::default()
        }
    }

    fn told_by_the_hub(&self) -> BTreeMap<String, Mine> {
        let db = &self.hub.state.db;
        let favorites = db.export_favorite_rel_paths(ACCOUNT).unwrap();
        let playlist = db.playlist_tracks(ACCOUNT, &self.playlist).unwrap();
        let playlist: BTreeSet<String> = playlist.into_iter().map(|t| t.rel_path).collect();
        let state = load_user_state(&self.hub.data, ACCOUNT);
        self.disk
            .keys()
            .map(|rel| {
                let mine = Mine {
                    favorite: favorites.contains(rel),
                    in_playlist: playlist.contains(rel),
                    plays: state.play_counts.get(rel).and_then(Value::as_u64),
                    mood: state.track_moods.contains_key(rel),
                    record: state.settings.get("plectr").and_then(|store| {
                        let best = store["bests"].get(rel)?;
                        best["score"].as_u64()
                    }),
                    recent: state.recent_rel_paths.contains(rel),
                    excluded: state.excluded_rel_paths.contains(rel),
                    queued: state.settings.get("queue").is_some_and(|queue| {
                        let paths = queue["relPaths"].as_array().unwrap();
                        paths.contains(&json!(rel))
                    }),
                    ..self.told(db, rel)
                };
                (rel.clone(), mine)
            })
            .collect()
    }

    async fn scan(&mut self) {
        let state = self.hub.state.clone();
        match self.rng.below(10) {
            // First one of the folders, as after a download.
            0 | 1 => {
                let folders = self.folders();
                let folder = self.rng.pick(&folders).unwrap();
                let folder = album_of(&format!("{folder}/")).to_string();
                self.log.push(format!("scan of {folder}"));
                state.rescan_folders(vec![folder]).await.unwrap();
            }
            // The hub is stopped before the followers, and started again.
            2 => {
                rekord_core::scan::scan_library(&state.db, &self.hub.root).unwrap();
                rekord_core::moves::follow_moves(&state.db, &self.hub.data, Some(&self.hub.root));
            }
            _ => {}
        }
        // The one the hub asked for may be running.
        while state.run_scan_blocking().await.is_err() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    fn places(&self) -> BTreeMap<u32, String> {
        let places = self.disk.iter().map(|(rel, id)| (*id, rel.clone()));
        places.collect()
    }

    /// The changes until the next scan begin.
    fn begin(&mut self) {
        self.settled = false;
        self.was = self.places();
        self.seen = self.places();
        let sidecars = self.sidecars_on_disk().into_iter();
        self.sidecars = sidecars.map(|path| (path.clone(), path)).collect();
        let read = |path: &String| (path.clone(), fs::read(self.hub.root.join(path)).unwrap());
        self.said = self.sidecars.keys().map(read).collect();
    }

    /// Was the file at `rel` next to this sidecar at the last scan? For the one
    /// of an album, also in a folder inside.
    fn was_beside(&self, rel: &str, sidecar: &str) -> bool {
        self.was.get(&self.disk[rel]).is_some_and(|was| {
            folder_of(was) == folder_of(sidecar)
                || (name_of(sidecar) == ALBUM
                    && was.starts_with(&format!("{}/", folder_of(sidecar))))
        })
    }

    fn remove_sidecar(&mut self, path: &str) {
        if self.sidecars.remove(path).is_some() {
            fs::remove_file(self.hub.root.join(path)).unwrap();
            self.log.push(format!("rm {path}"));
        }
    }

    /// A folder with another name and none of the files it had: that the sidecar
    /// in it is of theirs, no one could tell.
    fn end(&mut self) {
        for (path, was) in self.sidecars.clone() {
            let folder = folder_of(&path);
            let here = |rel: &&String| {
                folder_of(rel) == folder
                    || (name_of(&path) == ALBUM && rel.starts_with(&format!("{folder}/")))
            };
            let mut files = self.disk.keys().filter(here);
            if path != was && !files.any(|rel| self.was_beside(rel, &was)) {
                self.remove_sidecar(&path);
            } else if path != was && name_of(&path) == TRACKS {
                self.leave_rows_behind(folder, folder_of(&was));
            }
        }
        self.bring_home();
    }

    /// The same when all that came with it was tagged again, and may not be
    /// recognised: no one could tell that it has rows of files that are elsewhere.
    fn leave_rows_behind(&mut self, folder: &str, was: &str) {
        let of_here = |rel: &&String| self.was_beside(rel, &format!("{was}/{TRACKS}"));
        let files = self.files_in(folder);
        let mut known = files.iter().filter(of_here).map(|rel| self.disk[rel]);
        if known.any(|id| !self.retagged.contains(&id)) {
            return;
        }
        let dir = self.hub.root.join(folder);
        let mut rows = sidecar(&dir);
        let before = rows.clone();
        for (rel, id) in &self.disk {
            let old = self.was.get(id).filter(|old| folder_of(old) == was);
            if let Some(old) = old.filter(|_| folder_of(rel) != folder) {
                rows.as_object_mut().unwrap().remove(name_of(old));
            }
        }
        if rows != before {
            fs::write(dir.join(TRACKS), rows.to_string()).unwrap();
            self.log.push(format!("rows left out of {folder}"));
        }
    }

    /// Files that went away and came back have not moved for the scan. That
    /// their sidecar was lost on the way looks like one deleted, or written, by
    /// hand: no one could tell, so it comes back with them.
    fn bring_home(&mut self) {
        for (path, said) in std::mem::take(&mut self.said) {
            if self.sidecars.get(&path) == Some(&path) {
                continue;
            }
            let folder = folder_of(&path);
            let here = |rel: &str| {
                folder_of(rel) == folder
                    || (name_of(&path) == ALBUM && rel.starts_with(&format!("{folder}/")))
            };
            let now = self.disk.iter().map(|(rel, id)| (rel, *id));
            let now: BTreeSet<_> = now.filter(|(rel, _)| here(rel)).collect();
            let was = self.was.iter().map(|(id, rel)| (rel, *id));
            let was: BTreeSet<_> = was.filter(|(rel, _)| here(rel)).collect();
            let stayed = now.intersection(&was).next().is_some();
            let seen = self.is_seen_to_change(&here);
            if stayed && (now == was || (name_of(&path) == ALBUM && !seen)) {
                fs::write(self.hub.root.join(&path), said).unwrap();
                self.log.push(format!("back {path}"));
            } else if stayed && !seen {
                self.bring_rows_home(folder, &said);
            }
        }
    }

    /// Did a file that can be recognised come to a place, or leave it?
    fn is_seen_to_change(&self, here: &dyn Fn(&str) -> bool) -> bool {
        self.disk.iter().any(|(rel, id)| {
            let moved = self.was.get(id).filter(|was| *was != rel);
            moved.is_some_and(|was| here(was) || here(rel)) && !self.retagged.contains(id)
        })
    }

    /// The rows of the files that are where they were.
    fn bring_rows_home(&mut self, folder: &str, said: &[u8]) {
        let said: Value = serde_json::from_slice(said).unwrap();
        let dir = self.hub.root.join(folder);
        let mut rows = sidecar(&dir);
        let before = rows.clone();
        for rel in self.files_in(folder) {
            if self.was.get(&self.disk[&rel]) != Some(&rel) {
                continue;
            }
            let rows = rows.as_object_mut().unwrap();
            match said.get(name_of(&rel)) {
                Some(row) => rows.insert(name_of(&rel).to_string(), row.clone()),
                None => rows.remove(name_of(&rel)),
            };
        }
        if rows != before {
            fs::write(dir.join(TRACKS), rows.to_string()).unwrap();
            self.log.push(format!("back rows of {folder}"));
        }
    }

    /// All but those written again that went to another album, or to a free name
    /// leaving theirs free: they may as well be new, and those of before deleted.
    fn surely_known(&self) -> BTreeSet<u32> {
        let mut sure: BTreeSet<u32> = self.known.keys().copied().collect();
        loop {
            let held: BTreeSet<&String> = self
                .disk
                .iter()
                .filter(|(_, id)| sure.contains(id))
                .map(|(rel, _)| rel)
                .collect();
            let lost = self.disk.iter().find(|(rel, id)| {
                let was = self.seen.get(id).filter(|was| was != rel);
                sure.contains(id)
                    && self.retagged.contains(id)
                    && was.is_some_and(|was| album_of(was) != album_of(rel) || !held.contains(was))
            });
            let Some((_, &id)) = lost else {
                return sure;
            };
            sure.remove(&id);
        }
    }

    fn check(&mut self) {
        let living: BTreeSet<u32> = self.disk.values().copied().collect();
        self.dead
            .extend(self.known.keys().filter(|id| !living.contains(id)));
        let told = self.told_by_the_hub();
        let sure = self.surely_known();
        for (rel, id) in &mut self.disk {
            let Some(mine) = self.known.get(id).filter(|_| self.retagged.contains(id)) else {
                continue;
            };
            // What a sidecar says came with the folder: it is no sign of the row.
            let row = Mine {
                title: None,
                genre: None,
                ..mine.clone()
            };
            let is_another = told[rel] != *mine || row == Mine::default();
            if is_another && !sure.contains(id) {
                self.log.push(format!("{rel} = {id} is now {}", self.next));
                self.dead.insert(*id);
                let sound = self.sound.get(id).copied().unwrap_or(*id);
                self.sound.insert(self.next, sound);
                *id = self.next;
                self.next += 1;
            }
        }
        self.retagged.clear();
        self.check_shown();
        let mut now = BTreeMap::new();
        for (rel, id) in &self.disk {
            let told = told[rel].clone();
            if let Some(mine) = self.known.get(id) {
                assert_eq!(&told, mine, "{rel} is {id}\n{}", self.story());
            } else {
                // A new file in the place of a deleted one may find its things.
                let of = [
                    told.title.as_deref().map(number),
                    told.genre.iter().flatten().next().map(|g| number(g)),
                    told.plays.map(|n| n as u32 - 1000),
                    told.record.map(|n| n as u32),
                ];
                for of in of.into_iter().flatten() {
                    assert!(
                        self.may_be_inherited(of),
                        "{rel} is {id}, new, and has something of {of}: {told:?}\n{}",
                        self.story()
                    );
                }
                let no_heirs = self.dead.is_empty();
                assert!(
                    !(no_heirs && told != Mine::default()),
                    "{rel} is {id}, new: {told:?}\n{}",
                    self.story()
                );
            }
            now.insert(*id, told);
        }
        self.check_albums(&now);
        self.known = now;
        self.check_sidecars();
        self.check_paths_of_nobody();
    }

    fn seen_by_the_kid(&self) -> BTreeSet<u32> {
        let db = &self.hub.state.db;
        let chosen = read_library_selection(&self.hub.data, &self.kid).unwrap();
        let scope = SelectionScope::load(db, chosen).unwrap();
        let keys = db.track_keys().unwrap();
        keys.iter()
            .filter(|t| scope.has_track(&t.rel_path, t.album_id))
            .map(|t| self.disk[&t.rel_path])
            .collect()
    }

    /// The account sees what it saw, and what was put in the albums (or among
    /// those of the artists) that it chose.
    fn check_shown(&mut self) {
        let chosen = read_library_selection(&self.hub.data, &self.kid).unwrap();
        let shown = self.seen_by_the_kid();
        for (rel, id) in &self.disk {
            if !self.known.contains_key(id) || shown.contains(id) == self.shown.contains(id) {
                continue;
            }
            let artist = |rel: &str| rel.split('/').next().unwrap().to_string();
            // Seen there before, or new.
            let stayed = |same: &dyn Fn(&str) -> bool| {
                self.disk.iter().any(|(rel, id)| {
                    let was = self.was.get(id).is_some_and(|was| same(was));
                    let known = self.known.contains_key(id);
                    same(rel) && (!known || (was && self.shown.contains(id)))
                })
            };
            let joined = (chosen.albums.iter().any(|a| a == album_of(rel))
                && stayed(&|r| album_of(r) == album_of(rel)))
                || (chosen.artists.contains(&artist(rel)) && stayed(&|r| artist(r) == artist(rel)));
            assert!(
                shown.contains(id) && joined,
                "{rel} is {id}, shown: {}, with {chosen:?}\n{}",
                shown.contains(id),
                self.story()
            );
        }
        self.shown = shown;
    }

    fn told_of_albums(&self, db: &Db) -> Albums {
        let rows: Vec<(String, String, Option<String>, i64)> = db
            .with_conn(|c| {
                let mut stmt = c.prepare(
                    "SELECT a.folder_key, t.rel_path, a.label, a.user_fields
                     FROM albums a JOIN tracks t ON t.album_id = a.id",
                )?;
                let rows =
                    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .unwrap();
        let mut albums = Albums::new();
        for (key, rel, label, user) in rows {
            let album = albums.entry(key).or_default();
            album.0.insert(self.disk[&rel]);
            album.1 = (user & field::LABEL != 0).then_some(label);
        }
        albums
    }

    /// An album with the same files is the same album; and one label is of one
    /// album.
    fn check_albums(&mut self, files: &BTreeMap<u32, Mine>) {
        let now = self.told_of_albums(&self.hub.state.db);
        // Of files that were not recognised, it can be a copy.
        let is_new = |tracks: &BTreeSet<u32>| !tracks.iter().any(|id| self.known.contains_key(id));
        for (key, (tracks, label)) in &now {
            let before = self.albums.values().find(|(had, _)| had == tracks);
            if let Some((_, had)) = before {
                assert_eq!(label, had, "label of {key}\n{}", self.story());
            }
            if let Some(Some(label)) = label {
                let same = now.values().filter(|a| a.1 == Some(Some(label.clone())));
                let same = same.filter(|a| !is_new(&a.0));
                assert!(
                    same.count() <= 1,
                    "{label} is on {key} and on another album\n{}",
                    self.story()
                );
            }
        }
        assert_eq!(files.len(), now.values().map(|a| a.0.len()).sum::<usize>());
        self.albums = now;
    }

    /// Nobody living has a value with this number.
    fn may_be_inherited(&self, of: u32) -> bool {
        self.dead.contains(&of)
    }

    fn sidecars_on_disk(&self) -> BTreeSet<String> {
        walkdir::WalkDir::new(&self.hub.root)
            .into_iter()
            .flatten()
            .filter(|e| e.file_name() == TRACKS || e.file_name() == ALBUM)
            .map(|e| {
                let rel = e.path().strip_prefix(&self.hub.root).unwrap();
                rel.to_string_lossy().into_owned()
            })
            .collect()
    }

    fn check_sidecars(&self) {
        let mut folders: BTreeSet<String> = self.folders().into_iter().collect();
        let sidecars = self.sidecars_on_disk();
        let tracks = sidecars.iter().filter(|path| name_of(path) == TRACKS);
        folders.extend(tracks.map(|path| folder_of(path).to_string()));
        for folder in folders {
            let rows = sidecar(&self.hub.root.join(&folder));
            for rel in self.files_in(&folder) {
                let mine = &self.known[&self.disk[&rel]];
                let row = rows.get(name_of(&rel)).cloned().unwrap_or_default();
                let said = (typed(&row, "title"), typed(&row, "genre"));
                let title = mine.title.clone().map(Some);
                assert_eq!(
                    said,
                    (title, mine.genre.clone()),
                    "sidecar of {rel}: {row}\n{}",
                    self.story()
                );
            }
            for (name, row) in rows.as_object().unwrap() {
                if self.disk.contains_key(&format!("{folder}/{name}")) {
                    continue;
                }
                for value in [typed(row, "title"), typed(row, "genre")] {
                    if let Some(Some(value)) = value {
                        assert!(
                            self.dead.contains(&number(&value)),
                            "{folder}/{name} is nobody's and says {value}\n{}",
                            self.story()
                        );
                    }
                }
            }
        }
    }

    /// Nothing of a living recording waits under a path that has no file: the
    /// next one to come there would find it.
    fn check_paths_of_nobody(&self) {
        let state = load_user_state(&self.hub.data, ACCOUNT);
        for (rel, plays) in &state.play_counts {
            let of = plays.as_u64().unwrap() as u32 - 1000;
            assert!(
                self.disk.contains_key(rel) || self.dead.contains(&of),
                "{rel} is nobody's and has the plays of {of}\n{}",
                self.story()
            );
        }
    }

    /// The same folders read by a hub that knows nothing.
    fn check_rebuilt(&self) {
        let db = Db::open(self.hub.base.join(format!("new-{}.db", self.log.len()))).unwrap();
        rekord_core::scan::scan_library(&db, &self.hub.root).unwrap();
        rekord_core::backup::import_sidecar_metadata(&db, &self.hub.root).unwrap();
        for (rel, id) in &self.disk {
            let told = self.told(&db, rel);
            let mine = &self.known[id];
            assert_eq!(
                (&told.title, &told.genre),
                (&mine.title, &mine.genre),
                "{rel} is {id}, read again\n{}",
                self.story()
            );
        }
        for (key, (_, label)) in self.told_of_albums(&db) {
            assert_eq!(
                label,
                self.albums[&key].1,
                "{key} read again\n{}",
                self.story()
            );
        }
    }

    fn story(&self) -> String {
        let from = self.log.len().saturating_sub(60);
        self.log[from..].join("\n")
    }
}

fn sidecar(folder: &Path) -> Value {
    fs::read_to_string(folder.join(TRACKS))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(json!({}))
}

/// `Some(None)`: emptied.
fn typed(row: &Value, key: &str) -> Option<Option<String>> {
    let listed = row.get("userEdited")?.as_array()?;
    listed
        .iter()
        .any(|f| f == key)
        .then(|| row[key].as_str().map(str::to_string))
}

/// `MODEL_GAMES=200 cargo test --test moves_model`: many more of them, the
/// same ones every time. `MODEL_SEED=2000153`: that one only.
async fn play(part: u64) {
    let number = |name: &str| std::env::var(name).ok().map(|n| n.parse::<u64>().unwrap());
    let first = part * 1_000_000;
    let mut seeds = first..first + number("MODEL_GAMES").unwrap_or(6);
    if let Some(seed) = number("MODEL_SEED") {
        seeds = seed..seed + u64::from(seed / 1_000_000 == part);
    }
    for seed in seeds {
        let mut world = World::new(seed);
        for round in 0..8 {
            world.log.push(format!("-- seed {seed} scan {round}"));
            world.scan().await;
            world.check();
            if world.rng.chance(30) {
                world.check_rebuilt();
            }
            world.touch();
            world.shown = world.seen_by_the_kid();
            world.begin();
            world.steps();
            // The hub is stopped before the followers, and the files change again.
            if world.retagged.is_empty() && world.rng.chance(20) {
                world.log.push("stopped after a scan".into());
                let db = &world.hub.state.db;
                rekord_core::scan::scan_library(db, &world.hub.root).unwrap();
                world.albums = world.told_of_albums(db);
                world.seen = world.places();
                world.steps();
            }
            world.end();
        }
    }
}

macro_rules! games {
    ($($name:ident: $part:expr;)*) => {
        $(
            #[tokio::test]
            async fn $name() {
                play($part).await;
            }
        )*
    };
}

// In parts, to be played at the same time.
games! {
    nothing_ends_up_on_another_recording_1: 1;
    nothing_ends_up_on_another_recording_2: 2;
    nothing_ends_up_on_another_recording_3: 3;
    nothing_ends_up_on_another_recording_4: 4;
}
