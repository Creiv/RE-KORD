//! Files renamed or moved outside RE-KORD (a file manager, Picard, beets).
//!
//! The catalog knows a track by its path. When a path vanishes and the same
//! file shows up under another one, the scan moves the row instead of dropping
//! it and adding a new one: favorites, playlists, typed values and the "added"
//! date stay with it. What the accounts keep by path (play counts, moods,
//! exclusions, recents, queue, library selection) follows in
//! [`follow_in_accounts`].
//!
//! - same size, date and extension: the same file ([`match_same_file`]);
//! - same title and length, when the tags were rewritten on the way
//!   ([`match_same_song`]).
//!
//! An ambiguous match is no match: the track is then new, as it always was.

use crate::db::text::fold_search;
use crate::db::{Db, SongName};
use crate::selection::LibrarySelection;
use crate::user_state::UserStateV1;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use tracing::{info, warn};

/// FAT and some network shares round dates to two seconds.
const MTIME_SLACK_SECS: i64 = 2;
/// Tag editors leave the audio alone; another rip of the song differs a bit.
const SONG_SLACK_MS: i64 = 1000;
/// Files alike beyond this many are not worth comparing one by one.
const MAX_ALIKE: usize = 200;

/// `library_meta` key: moves the accounts' files have not followed yet.
pub(crate) const PENDING_KEY: &str = "pending_moves";

/// A file as the catalog last saw it, or as it is on disk now.
#[derive(Debug, Clone)]
pub struct FileId<'a> {
    pub rel: &'a str,
    pub size: i64,
    pub mtime: i64,
}

/// A catalog row, for files whose tags changed together with the path.
#[derive(Debug, Clone, Default)]
pub struct SongId {
    pub rel: String,
    pub title: String,
    pub duration_ms: i64,
    pub artist: String,
    pub tag_artist: Option<String>,
    pub mb_recording_id: Option<String>,
}

fn extension(rel: &str) -> String {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

/// How much two paths have in common: folders and name from the end, then
/// from the start.
fn path_affinity(a: &str, b: &str) -> (usize, usize) {
    let same = |x: &mut dyn Iterator<Item = (&str, &str)>| x.take_while(|(p, q)| p == q).count();
    (
        same(&mut a.rsplit('/').zip(b.rsplit('/'))),
        same(&mut a.split('/').zip(b.split('/'))),
    )
}

/// Pairs that are each other's single best candidate. `score` is `None` for
/// two that cannot be the same.
fn mutual_best<S: Ord>(
    olds: &[usize],
    news: &[usize],
    score: impl Fn(usize, usize) -> Option<S>,
) -> Vec<(usize, usize)> {
    if olds.len() > MAX_ALIKE || news.len() > MAX_ALIKE {
        return Vec::new();
    }
    let single_best = |candidates: Vec<(S, usize)>| -> Option<usize> {
        let best = candidates.iter().map(|(s, _)| s).max()?;
        let mut top = candidates.iter().filter(|(s, _)| s == best);
        let first = top.next()?.1;
        top.next().is_none().then_some(first)
    };
    olds.iter()
        .filter_map(|&o| {
            let n = single_best(
                news.iter()
                    .filter_map(|&n| Some((score(o, n)?, n)))
                    .collect(),
            )?;
            let back = single_best(
                olds.iter()
                    .filter_map(|&o| Some((score(o, n)?, o)))
                    .collect(),
            )?;
            (back == o).then_some((o, n))
        })
        .collect()
}

/// `(vanished, appeared)` indexes of files with the same size, date and
/// extension.
pub fn match_same_file(vanished: &[FileId<'_>], appeared: &[FileId<'_>]) -> Vec<(usize, usize)> {
    let mut groups: HashMap<(i64, String), (Vec<usize>, Vec<usize>)> = HashMap::new();
    for (i, f) in vanished.iter().enumerate().filter(|(_, f)| f.size > 0) {
        groups
            .entry((f.size, extension(f.rel)))
            .or_default()
            .0
            .push(i);
    }
    for (i, f) in appeared.iter().enumerate() {
        if let Some(group) = groups.get_mut(&(f.size, extension(f.rel))) {
            group.1.push(i);
        }
    }
    let mut pairs: Vec<_> = groups
        .values()
        .flat_map(|(olds, news)| {
            mutual_best(olds, news, |o, n| {
                let (a, b) = (&vanished[o], &appeared[n]);
                ((a.mtime - b.mtime).abs() <= MTIME_SLACK_SECS)
                    .then(|| (a.mtime == b.mtime, path_affinity(a.rel, b.rel)))
            })
        })
        .collect();
    pairs.sort_unstable();
    pairs
}

/// `(vanished, appeared)` indexes of rows that are the same song: same title,
/// length and artist, or the same MusicBrainz recording.
pub fn match_same_song(vanished: &[SongId], appeared: &[SongId]) -> Vec<(usize, usize)> {
    let fold = |s: &str| crate::db::text::fold_search(s).trim().to_string();
    let key = |s: &SongId| fold(&s.title);
    let mut groups: HashMap<String, (Vec<usize>, Vec<usize>)> = HashMap::new();
    for (i, s) in vanished
        .iter()
        .enumerate()
        .filter(|(_, s)| s.duration_ms > 0)
    {
        groups.entry(key(s)).or_default().0.push(i);
    }
    groups.remove("");
    for (i, s) in appeared.iter().enumerate() {
        if let Some(group) = groups.get_mut(&key(s)) {
            group.1.push(i);
        }
    }
    let same_artist = |a: &SongId, b: &SongId| {
        let names = |s: &SongId| {
            [Some(s.artist.as_str()), s.tag_artist.as_deref()]
                .into_iter()
                .flatten()
                .map(fold)
                .filter(|n| !n.is_empty())
                .collect::<HashSet<_>>()
        };
        !names(a).is_disjoint(&names(b))
    };
    let mut pairs: Vec<_> = groups
        .values()
        .flat_map(|(olds, news)| {
            mutual_best(olds, news, |o, n| {
                let (a, b) = (&vanished[o], &appeared[n]);
                let off = (a.duration_ms - b.duration_ms).abs();
                let same_recording = a.mb_recording_id.is_some()
                    && a.mb_recording_id.as_deref() == b.mb_recording_id.as_deref();
                (off <= SONG_SLACK_MS && (same_recording || same_artist(a, b)))
                    .then(|| (same_recording, off == 0, path_affinity(&a.rel, &b.rel)))
            })
        })
        .collect();
    pairs.sort_unstable();
    pairs
}

/// Old and new paths of the tracks (`rel_path`) and of whole albums
/// (`folder_key`) moved by the scans, oldest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingMoves {
    #[serde(default)]
    pub tracks: Vec<(String, String)>,
    #[serde(default)]
    pub albums: Vec<(String, String)>,
}

impl PendingMoves {
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty() && self.albums.is_empty()
    }
}

/// Where a path ended up after all the moves, `A → B → C` included.
fn final_paths(pairs: &[(String, String)]) -> HashMap<&str, &str> {
    let mut out: HashMap<&str, &str> = HashMap::new();
    for (old, new) in pairs.iter().rev() {
        let end = out.get(new.as_str()).copied().unwrap_or(new);
        out.insert(old, end);
    }
    out.retain(|old, new| old != new);
    out
}

/// Bring the accounts' files up to date with the moves the scans recorded.
/// They stay recorded until this is done, so a hub stopped in between
/// finishes at its next scan; doing it twice changes nothing.
pub fn follow_in_accounts(db: &Db, data_dir: &Path) {
    let pending = match db.pending_moves() {
        Ok(p) if p.is_empty() => return,
        Ok(p) => p,
        Err(e) => {
            warn!(error = %e, "could not read the moved files");
            return;
        }
    };
    match follow(db, data_dir, &pending) {
        Ok(accounts) => {
            info!(
                tracks = pending.tracks.len(),
                albums = pending.albums.len(),
                accounts,
                "accounts follow the moved files"
            );
            if let Err(e) = db.clear_pending_moves(&pending) {
                warn!(error = %e, "could not forget the moved files");
            }
        }
        Err(e) => warn!(error = %e, "accounts could not follow the moved files; will retry"),
    }
}

fn follow(db: &Db, data_dir: &Path, pending: &PendingMoves) -> Result<usize> {
    let tracks = final_paths(&pending.tracks);
    let albums = final_paths(&pending.albums);
    let catalog = CatalogNames::load(db)?;
    let mut changed = 0;
    for account in crate::accounts::ensure_accounts(data_dir)? {
        let mut state = crate::user_state::load_user_state(data_dir, &account.id);
        if move_in_state(&mut state, &tracks, &albums) {
            // Again under the file's lock: a play may have been saved since.
            crate::user_state::update_user_state(data_dir, &account.id, None, |s| {
                move_in_state(s, &tracks, &albums);
            })?;
            changed += 1;
        }
        let mut sel = crate::selection::read_library_selection(data_dir, &account.id)?;
        if !sel.include_all && move_in_selection(&mut sel, &tracks, &albums, &catalog) {
            crate::selection::write_library_selection(data_dir, &account.id, &sel)?;
        }
    }
    Ok(changed)
}

/// Move the keys of a map; `merge` joins the value already at the new path.
fn move_keys(
    map: &mut serde_json::Map<String, Value>,
    moved: &HashMap<&str, &str>,
    merge: impl Fn(Value, Value) -> Value,
) -> bool {
    let olds: Vec<String> = map
        .keys()
        .filter(|k| moved.contains_key(k.as_str()))
        .cloned()
        .collect();
    for old in &olds {
        let Some(value) = map.remove(old) else {
            continue;
        };
        let new = moved[old.as_str()];
        let joined = match map.remove(new) {
            Some(there) => merge(there, value),
            None => value,
        };
        map.insert(new.to_string(), joined);
    }
    !olds.is_empty()
}

fn move_in_list(list: &mut Vec<String>, moved: &HashMap<&str, &str>) -> bool {
    if !list.iter().any(|p| moved.contains_key(p.as_str())) {
        return false;
    }
    let mut seen = HashSet::new();
    *list = std::mem::take(list)
        .into_iter()
        .map(|p| moved.get(p.as_str()).map(|n| n.to_string()).unwrap_or(p))
        .filter(|p| seen.insert(p.clone()))
        .collect();
    true
}

/// Paths anywhere in the synced settings (the queue, its cursor, …).
fn move_in_value(value: &mut Value, moved: &HashMap<&str, &str>) -> bool {
    match value {
        Value::String(s) => match moved.get(s.as_str()) {
            Some(new) => {
                *s = new.to_string();
                true
            }
            None => false,
        },
        // `fold`, not `any`: every item has to be visited.
        Value::Array(items) => items
            .iter_mut()
            .fold(false, |hit, v| move_in_value(v, moved) | hit),
        Value::Object(map) => map
            .values_mut()
            .fold(false, |hit, v| move_in_value(v, moved) | hit),
        _ => false,
    }
}

fn move_in_state(
    state: &mut UserStateV1,
    tracks: &HashMap<&str, &str>,
    albums: &HashMap<&str, &str>,
) -> bool {
    let plays = move_keys(&mut state.play_counts, tracks, |a, b| {
        Value::from(a.as_u64().unwrap_or(0) + b.as_u64().unwrap_or(0))
    });
    let moods = move_keys(&mut state.track_moods, tracks, |there, _| there);
    let recent = move_in_list(&mut state.recent_rel_paths, tracks);
    let excluded = move_in_list(&mut state.excluded_rel_paths, tracks);
    let settings = state.settings.values_mut().fold(false, |hit, v| {
        move_in_value(v, tracks) | move_in_value(v, albums) | hit
    });
    plays | moods | recent | excluded | settings
}

/// Artists and albums of the catalog after the scan.
struct CatalogNames {
    albums: HashSet<String>,
    /// artist → its tracks
    artists: HashMap<String, HashSet<String>>,
}

impl CatalogNames {
    fn load(db: &Db) -> Result<Self> {
        let mut artists: HashMap<String, HashSet<String>> = HashMap::new();
        let by_tags = db.grouped_by_tags();
        for track in db.track_keys()? {
            let artist = if by_tags {
                track.artist_name
            } else {
                artist_folder(&track.rel_path).to_string()
            };
            artists.entry(artist).or_default().insert(track.rel_path);
        }
        let albums = db.list_albums()?.into_iter().map(|a| a.folder_key);
        Ok(Self {
            albums: albums.collect(),
            artists,
        })
    }
}

fn artist_folder(rel: &str) -> &str {
    rel.split('/').next().unwrap_or(rel)
}

/// The same tracks stay visible, and never more than those: a folder that
/// merged into one the account had not chosen is carried over track by track.
fn move_in_selection(
    sel: &mut LibrarySelection,
    tracks: &HashMap<&str, &str>,
    albums: &HashMap<&str, &str>,
    catalog: &CatalogNames,
) -> bool {
    let mut changed = move_in_list(&mut sel.tracks, tracks);
    let mut single: Vec<String> = Vec::new();

    let under = |folder: &str| -> Vec<(&str, &str)> {
        let prefix = format!("{folder}/");
        tracks
            .iter()
            .filter(|(old, _)| old.starts_with(&prefix))
            .map(|(old, new)| (*old, *new))
            .collect()
    };

    sel.albums = std::mem::take(&mut sel.albums)
        .into_iter()
        .filter_map(|key| {
            if catalog.albums.contains(&key) {
                return Some(key);
            }
            if let Some(new) = albums.get(key.as_str()) {
                changed = true;
                return Some(new.to_string());
            }
            let moved = under(&key);
            if moved.is_empty() {
                return Some(key);
            }
            changed = true;
            single.extend(moved.iter().map(|(_, new)| new.to_string()));
            None
        })
        .collect();

    sel.artists = std::mem::take(&mut sel.artists)
        .into_iter()
        .filter_map(|name| {
            if catalog.artists.contains_key(&name) {
                return Some(name);
            }
            let moved = under(&name);
            if moved.is_empty() {
                return Some(name);
            }
            changed = true;
            let news: HashSet<&str> = moved.iter().map(|(_, new)| *new).collect();
            let homes: HashSet<&str> = news.iter().map(|n| artist_folder(n)).collect();
            if let (1, Some(home)) = (homes.len(), homes.iter().next()) {
                let all_ours = catalog
                    .artists
                    .get(*home)
                    .is_some_and(|all| all.iter().all(|t| news.contains(t.as_str())));
                if all_ours {
                    return Some(home.to_string());
                }
            }
            single.extend(news.iter().map(|n| n.to_string()));
            None
        })
        .collect();

    single.sort_unstable();
    for rel in single {
        if !sel.tracks.contains(&rel) {
            sel.tracks.push(rel);
        }
    }
    changed
}

/// How many of these songs the library has, wherever it keeps them.
pub fn count_here(db: &Db, names: &[SongName]) -> Result<usize> {
    let paths = || names.iter().map(|name| name.rel_path.as_str());
    let here: HashSet<String> = db.all_track_rel_paths()?.into_iter().collect();
    let moved = Relocated::find(db, names, paths())?.tracks;
    Ok(paths()
        .filter(|path| here.contains(*path) || moved.contains_key(*path))
        .count())
}

/// Songs of a library kept in other folders (a backup restored on another
/// device), found again in this one: by title, artist and length when the backup
/// says them, else by the same file name in the folder of the same album. One song
/// that several could be is left as it was: its links wait for their file.
pub struct Relocated {
    /// old → new
    tracks: HashMap<String, String>,
    catalog: CatalogNames,
}

impl Relocated {
    pub fn find<'a>(
        db: &Db,
        names: &[SongName],
        wanted: impl IntoIterator<Item = &'a str>,
    ) -> Result<Self> {
        let songs: Vec<Place> = db.song_names()?.into_iter().map(Place::of).collect();
        let here: HashSet<&str> = songs.iter().map(|s| s.rel.as_str()).collect();
        let mut by_file: HashMap<&str, Vec<&Place>> = HashMap::new();
        let mut by_title: HashMap<&str, Vec<&Place>> = HashMap::new();
        for song in &songs {
            by_file.entry(&song.file).or_default().push(song);
            by_title.entry(&song.title).or_default().push(song);
        }
        let names: HashMap<&str, &SongName> =
            names.iter().map(|n| (n.rel_path.as_str(), n)).collect();
        let wanted: HashSet<&str> = wanted.into_iter().collect();
        let mut claims: HashMap<&str, Vec<(PlaceScore, &str)>> = HashMap::new();
        for old in wanted.into_iter().filter(|w| !here.contains(w)) {
            let place = match names.get(old) {
                Some(name) => Place::of((*name).clone()),
                None => Place::of_path(old),
            };
            let same_file = by_file.get(place.file.as_str());
            let same_title = by_title
                .get(place.title.as_str())
                .filter(|_| !place.title.is_empty());
            let alike: HashMap<&str, PlaceScore> = [same_file, same_title]
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|song| Some((song.rel.as_str(), place.score(song)?)))
                .collect();
            let scored = alike.into_iter().map(|(rel, score)| (score, rel));
            if let Some((score, new)) = only_best(scored.collect()) {
                claims.entry(new).or_default().push((score, old));
            }
        }
        let tracks = claims
            .into_iter()
            .filter_map(|(new, olds)| {
                let (_, old) = only_best(olds)?;
                Some((old.to_string(), new.to_string()))
            })
            .collect();
        Ok(Self {
            tracks,
            catalog: CatalogNames::load(db)?,
        })
    }

    pub fn len(&self) -> usize {
        self.tracks.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    fn map(&self) -> HashMap<&str, &str> {
        let pairs = self.tracks.iter();
        pairs.map(|(o, n)| (o.as_str(), n.as_str())).collect()
    }

    pub fn in_path(&self, path: &mut String) {
        if let Some(new) = self.tracks.get(path) {
            path.clone_from(new);
        }
    }

    pub fn in_paths(&self, paths: &mut Vec<String>) {
        move_in_list(paths, &self.map());
    }

    pub fn in_state(&self, state: &mut UserStateV1) {
        move_in_state(state, &self.map(), &HashMap::new());
    }

    pub fn in_selection(&self, sel: &mut LibrarySelection) {
        move_in_selection(sel, &self.map(), &HashMap::new(), &self.catalog);
    }
}

/// Every track an account's state speaks of; the queue is in the settings.
pub fn paths_in_state(state: &UserStateV1) -> Vec<&str> {
    fn in_value<'a>(value: &'a Value, out: &mut Vec<&'a str>) {
        match value {
            Value::String(s) if crate::layout::is_audio_name(s) => out.push(s),
            Value::Array(items) => items.iter().for_each(|v| in_value(v, out)),
            Value::Object(map) => map.values().for_each(|v| in_value(v, out)),
            _ => {}
        }
    }
    let mut out: Vec<&str> = Vec::new();
    out.extend(state.play_counts.keys().map(String::as_str));
    out.extend(state.track_moods.keys().map(String::as_str));
    let lists = [&state.recent_rel_paths, &state.excluded_rel_paths];
    out.extend(lists.into_iter().flatten().map(String::as_str));
    state.settings.values().for_each(|v| in_value(v, &mut out));
    out
}

/// Same song and same album by name, same song, same folder, artist named in the
/// path, path in common.
type PlaceScore = (bool, bool, bool, bool, (usize, usize));

/// Another copy of a song can be a little longer or shorter.
const COPY_SLACK_MS: i64 = 3000;

/// A song by its path and, when known, by its names. All folded to [`words`].
#[derive(Default)]
struct Place {
    rel: String,
    /// The whole path, `" queen a night at the opera 01 death mp3 "`.
    path: String,
    file: String,
    /// Folder of the album; empty when its name says nothing (`Music`, `Download`).
    folder: String,
    /// First folder, which is the artist where a library is in order.
    first: String,
    title: String,
    artist: String,
    /// The artist the file names, when the library has another.
    singer: String,
    album: String,
    duration_ms: i64,
}

/// What compilations are filed under, as [`words`]: nobody's name.
const NOBODY: [&str; 5] = [
    " compilation ",
    " compilations ",
    " various artists ",
    " artisti vari ",
    " verschiedene interpreten ",
];

/// The name of an artist, or of an album's folder; nothing when it says nothing.
fn name_words(name: &str) -> String {
    let folded = words(name);
    if NOBODY.contains(&folded.as_str()) || crate::scan::is_common_folder(name) {
        return String::new();
    }
    folded
}

/// Folded words between single spaces: names compare whole, whatever is in between.
fn words(text: &str) -> String {
    let folded = fold_search(text);
    let words = folded.split(|c: char| !c.is_alphanumeric());
    let words: Vec<&str> = words.filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        return String::new();
    }
    format!(" {} ", words.join(" "))
}

/// Both known, and one is the other or is part of it (`Queen`, `Queen & Bowie`).
fn meet(a: &str, b: &str) -> bool {
    !a.is_empty() && !b.is_empty() && (a.contains(b) || b.contains(a))
}

impl Place {
    fn of(name: SongName) -> Self {
        Self {
            title: words(&name.title),
            artist: name_words(&name.artist),
            singer: name_words(&name.tag_artist),
            album: words(&name.album),
            duration_ms: name.duration_ms,
            ..Self::of_path(&name.rel_path)
        }
    }

    fn of_path(rel: &str) -> Self {
        let dir = crate::places::song_dir(rel);
        Self {
            rel: rel.to_string(),
            path: words(rel),
            file: words(rel.rsplit('/').next().unwrap_or(rel)),
            folder: name_words(dir.rsplit('/').next().unwrap_or(dir)),
            first: name_words(rel.split_once('/').map_or("", |(first, _)| first)),
            ..Default::default()
        }
    }

    /// By the library or by the tags: a compilation is in a folder with nobody's name
    /// on one device, and under who sings it on the other.
    fn shares_artist(&self, song: &Place) -> bool {
        fn names(place: &Place) -> [&str; 2] {
            [&place.artist, &place.singer]
        }
        let met = |name| names(song).into_iter().any(|other| meet(name, other));
        names(self).into_iter().any(met)
    }

    fn is_same_song(&self, song: &Place) -> bool {
        !self.title.is_empty() && self.title == song.title && self.shares_artist(song)
    }

    /// As far as is known.
    fn lasts_as(&self, song: &Place) -> bool {
        self.duration_ms == 0
            || song.duration_ms == 0
            || (self.duration_ms - song.duration_ms).abs() <= COPY_SLACK_MS
    }

    /// `None`: another song, or nothing but the file name in common.
    fn score(&self, song: &Place) -> Option<PlaceScore> {
        if !self.lasts_as(song) {
            return None;
        }
        let same = self.is_same_song(song);
        let folder = meet(&self.folder, &song.folder);
        let named = |name: &str| !name.is_empty() && self.path.contains(name);
        let artist = self.shares_artist(song)
            || named(&song.artist)
            || named(&song.singer)
            || (!self.first.is_empty() && song.path.contains(&self.first));
        let in_place = self.file == song.file
            // Two albums that both say their name are two albums.
            && (folder || self.folder.is_empty() || song.folder.is_empty())
            // `Download/Album/01.mp3` does not say whose album it is.
            && (artist || (folder && self.first.is_empty()));
        (same || in_place).then(|| {
            let album = same && !self.album.is_empty() && self.album == song.album;
            let common = path_affinity(&self.rel, &song.rel);
            (album, same, folder, artist, common)
        })
    }
}

/// The one with the highest score, unless there are two.
fn only_best<T>(mut scored: Vec<(PlaceScore, T)>) -> Option<(PlaceScore, T)> {
    scored.sort_by_key(|(score, _)| *score);
    let best = scored.pop()?;
    let tie = scored.last().is_some_and(|(score, _)| *score == best.0);
    (!tie).then_some(best)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn file(rel: &str, size: i64, mtime: i64) -> FileId<'_> {
        FileId { rel, size, mtime }
    }

    #[test]
    fn a_renamed_folder_matches_file_by_file() {
        let old = [file("A/Albun/01.mp3", 10, 5), file("A/Albun/02.mp3", 20, 5)];
        let new = [file("A/Album/02.mp3", 20, 5), file("A/Album/01.mp3", 10, 6)];
        assert_eq!(match_same_file(&old, &new), [(0, 1), (1, 0)]);
    }

    #[test]
    fn alike_files_are_told_apart_by_name_or_left_alone() {
        let old = [file("A/Albun/01.mp3", 9, 5), file("A/Albun/02.mp3", 9, 5)];
        let new = [file("A/Album/01.mp3", 9, 5), file("A/Album/02.mp3", 9, 5)];
        assert_eq!(match_same_file(&old, &new), [(0, 0), (1, 1)]);
        let new = [file("A/Album/one.mp3", 9, 5), file("A/Album/two.mp3", 9, 5)];
        assert!(match_same_file(&old, &new).is_empty(), "ambiguous");
        assert!(
            match_same_file(&old[..1], &new).is_empty(),
            "one old, two new"
        );
    }

    #[test]
    fn another_date_or_format_is_another_file() {
        let old = [file("A/B/01.mp3", 9, 5)];
        assert!(match_same_file(&old, &[file("A/C/01.mp3", 9, 60)]).is_empty());
        assert!(match_same_file(&old, &[file("A/C/01.flac", 9, 5)]).is_empty());
        assert!(match_same_file(&[file("A/B/0.mp3", 0, 5)], &[file("A/C/0.mp3", 0, 5)]).is_empty());
    }

    fn song(rel: &str, title: &str, ms: i64, artist: &str) -> SongId {
        SongId {
            rel: rel.into(),
            title: title.into(),
            duration_ms: ms,
            artist: artist.into(),
            ..Default::default()
        }
    }

    #[test]
    fn the_same_song_needs_title_length_and_artist() {
        let old = [song("A/B/01.mp3", "Così è", 200_000, "A")];
        let hit = |s: SongId| match_same_song(&old, &[s]).len();
        assert_eq!(hit(song("A/C/1.mp3", "cosi e", 200_000, "A")), 1);
        assert_eq!(hit(song("A/C/1.flac", "Così è", 200_700, "A")), 1);
        assert_eq!(hit(song("A/C/1.mp3", "Così è", 230_000, "A")), 0, "live");
        assert_eq!(hit(song("Z/C/1.mp3", "Così è", 200_000, "Z")), 0, "cover");
        assert_eq!(hit(song("A/C/1.mp3", "Altra", 200_000, "A")), 0);
        let renamed_artist = SongId {
            tag_artist: Some("a".into()),
            ..song("Z/C/1.mp3", "Così è", 200_000, "Z")
        };
        assert_eq!(hit(renamed_artist), 1);
        let untimed = [song("A/B/1.mp3", "T", 0, "A")];
        assert!(match_same_song(&untimed, &[song("A/C/1.mp3", "T", 0, "A")]).is_empty());
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    #[test]
    fn moves_in_a_row_lead_to_the_last_place() {
        let moved = pairs(&[("a", "b"), ("x", "y"), ("b", "c"), ("y", "x")]);
        let end = final_paths(&moved);
        assert_eq!(end.get("a"), Some(&"c"));
        assert_eq!(end.get("b"), Some(&"c"));
        assert_eq!(end.get("x"), None, "moved away and back");
    }

    #[test]
    fn everything_an_account_keeps_by_path_follows() {
        let moved = pairs(&[("A/B/1.mp3", "A/C/1.mp3")]);
        let folders = pairs(&[("A/B", "A/C")]);
        let mut state = UserStateV1::default();
        state.play_counts.insert("A/B/1.mp3".into(), json!(4));
        state.play_counts.insert("A/C/1.mp3".into(), json!(1));
        state
            .track_moods
            .insert("A/B/1.mp3".into(), json!(["calm"]));
        state.recent_rel_paths = vec!["A/C/1.mp3".into(), "A/B/1.mp3".into(), "Z/1.mp3".into()];
        state.excluded_rel_paths = vec!["A/B/1.mp3".into()];
        state.settings.insert(
            "queue".into(),
            json!({ "relPaths": ["Z/1.mp3", "A/B/1.mp3"], "relPath": "A/B/1.mp3" }),
        );
        state
            .settings
            .insert("legacyExcludedAlbumKeys".into(), json!(["A/B"]));
        let (tracks, albums) = (final_paths(&moved), final_paths(&folders));
        assert!(move_in_state(&mut state, &tracks, &albums));
        assert_eq!(json!(state.play_counts), json!({ "A/C/1.mp3": 5 }));
        assert_eq!(json!(state.track_moods), json!({ "A/C/1.mp3": ["calm"] }));
        assert_eq!(state.recent_rel_paths, ["A/C/1.mp3", "Z/1.mp3"]);
        assert_eq!(state.excluded_rel_paths, ["A/C/1.mp3"]);
        assert_eq!(
            state.settings["queue"],
            json!({ "relPaths": ["Z/1.mp3", "A/C/1.mp3"], "relPath": "A/C/1.mp3" })
        );
        assert_eq!(state.settings["legacyExcludedAlbumKeys"], json!(["A/C"]));
        assert!(!move_in_state(&mut state, &tracks, &albums), "only once");
    }

    fn catalog(tracks: &[&str]) -> CatalogNames {
        let mut c = CatalogNames {
            albums: HashSet::new(),
            artists: HashMap::new(),
        };
        for t in tracks {
            c.albums.insert(t.rsplit_once('/').unwrap().0.to_string());
            c.artists
                .entry(artist_folder(t).to_string())
                .or_default()
                .insert(t.to_string());
        }
        c
    }

    fn selection(artists: &[&str], albums: &[&str]) -> LibrarySelection {
        LibrarySelection {
            artists: artists.iter().map(|s| s.to_string()).collect(),
            albums: albums.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn a_selection_never_grows_with_a_move() {
        let moved = pairs(&[("Old/B/1.mp3", "New/B/1.mp3")]);
        let tracks = final_paths(&moved);
        let none = HashMap::new();

        // The folder was renamed: the same artist under the new name.
        let mut sel = selection(&["Old"], &[]);
        let alone = catalog(&["New/B/1.mp3"]);
        assert!(move_in_selection(&mut sel, &tracks, &none, &alone));
        assert_eq!(sel.artists, ["New"]);
        assert!(sel.tracks.is_empty());

        // It went into an artist who has other music.
        let mut sel = selection(&["Old"], &["Old/B"]);
        let shared = catalog(&["New/B/1.mp3", "New/Private/9.mp3"]);
        assert!(move_in_selection(&mut sel, &tracks, &none, &shared));
        assert!(sel.artists.is_empty() && sel.albums.is_empty(), "{sel:?}");
        assert_eq!(sel.tracks, ["New/B/1.mp3"]);
    }

    fn place(rel: &str, artist: &str, title: &str, ms: i64) -> Place {
        Place::of(SongName {
            rel_path: rel.into(),
            title: title.into(),
            artist: artist.into(),
            duration_ms: ms,
            ..Default::default()
        })
    }

    #[test]
    fn a_song_is_found_in_the_folders_of_another_device() {
        let meets = |old: &str, new: &str, artist: &str| {
            let song = place(new, artist, "x", 0);
            Place::of_path(old).score(&song).is_some()
        };
        let old = "Queen/A Night at the Opera/01 - Death.mp3";
        for new in [
            "Music/Queen/A Night at the Opera/01 - Death.mp3",
            "Queen - A Night At The Opera/01 - Death.mp3",
            "Download/01 - Death.mp3",
        ] {
            assert!(meets(old, new, "Queen"), "{new}");
            assert!(
                meets(old, new, "Queen & Friends") || !new.contains("Queen"),
                "{new}"
            );
        }
        assert!(meets("Download/Opera/x.mp3", "Queen/Opera/x.mp3", "Queen"));
        // The same file name is not enough.
        assert!(
            !meets(old, "Queen/Live/01 - Death.mp3", "Queen"),
            "another album"
        );
        assert!(!meets(old, "Download/01 - Death.mp3", "Queensryche"));
        assert!(!meets("Abba/Hits/01.mp3", "Queen/Hits/01.mp3", "Queen"));
        assert!(!meets("Download/x.mp3", "Queen/Opera/x.mp3", "Queen"));
    }

    #[test]
    fn a_song_with_a_name_is_found_under_any_file_name() {
        let old = place(
            "Download/audio_0231.mp3",
            "Queen",
            "Death on Two Legs",
            223_000,
        );
        let score = |artist: &str, title: &str, ms: i64| {
            old.score(&place("Queen/Opera/01.mp3", artist, title, ms))
        };
        assert!(score("Queen", "Death On Two Legs", 224_000).is_some());
        assert!(score("Queen feat. Bowie", "Death on Two Legs", 0).is_some());
        assert!(
            score("Queen", "Death on Two Legs", 301_000).is_none(),
            "live"
        );
        assert!(score("Abba", "Death on Two Legs", 223_000).is_none());
        assert!(score("Queen", "Lazing", 223_000).is_none());
        // A title typed on one of the two: the file says it, if it lasts as long.
        let copy = |ms| old.score(&place("Queen/audio_0231.mp3", "Queen", "Death", ms));
        assert!(copy(223_000).is_some());
        assert!(copy(120_000).is_none(), "another song");
    }

    #[test]
    fn a_compilation_is_nobody_and_its_songs_have_singers() {
        let of = |rel: &str, artist: &str, singer: &str| {
            Place::of(SongName {
                rel_path: rel.into(),
                title: "Intro".into(),
                artist: artist.into(),
                tag_artist: singer.into(),
                ..Default::default()
            })
        };
        let old = of("Compilations/Hits/01 Intro.mp3", "Compilations", "Low");
        let phone = |rel: &str, artist: &str| old.score(&of(rel, artist, "")).is_some();
        assert!(phone("Download/a.mp3", "Low"));
        assert!(!phone("Download/a.mp3", "Abba"));
        let there = of("Compilations/Rock/07 Intro.mp3", "Compilations", "Abba");
        assert!(old.score(&there).is_none(), "of another compilation");
        // Backups without names: the folder of the album is enough.
        let path = Place::of_path("Compilations/Hits/01 Intro.mp3");
        let song = |rel: &str, artist: &str| of(rel, artist, "");
        assert!(path
            .score(&song("Music/Hits/01 Intro.mp3", "Low"))
            .is_some());
        assert!(path.score(&song("Download/01 Intro.mp3", "Low")).is_none());
    }

    #[test]
    fn two_songs_that_could_be_the_one_are_neither() {
        let score = |n| (true, true, true, true, (n, 0));
        let best = only_best(vec![(score(1), "a"), (score(2), "b")]);
        assert_eq!(best.unwrap().1, "b");
        assert!(only_best(vec![(score(2), "a"), (score(2), "b")]).is_none());
        assert!(only_best(Vec::<(PlaceScore, &str)>::new()).is_none());
    }
}
