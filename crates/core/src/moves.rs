//! Files renamed or moved outside RE-KORD (a file manager, Picard, beets).
//!
//! The catalog knows a track by its path. When a path vanishes and the same
//! file shows up under another one, the scan moves the row instead of dropping
//! it and adding a new one: favorites, playlists, typed values and the "added"
//! date stay with it. What is kept by path elsewhere follows in
//! [`follow_moves`]: the accounts' files (play counts, moods, exclusions,
//! recents, queue, library selection) and the sidecars in the music folders,
//! whose rows go by file name.
//!
//! - same size, date and extension: the same file ([`match_same_file`]);
//! - same title and length, when the tags were rewritten on the way
//!   ([`match_same_song`]).
//!
//! An ambiguous match is no match: the track is then new, as it always was.

use crate::db::Db;
use crate::metadata::sidecar;
use crate::selection::LibrarySelection;
use crate::user_state::UserStateV1;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use tracing::{info, warn};

/// FAT and some network shares round dates to two seconds.
const MTIME_SLACK_SECS: i64 = 2;
/// Tag editors leave the audio alone; another rip of the song differs a bit.
const SONG_SLACK_MS: i64 = 1000;
/// Files alike beyond this many are not worth comparing one by one.
const MAX_ALIKE: usize = 200;

/// `library_meta` keys: moves somebody has not followed yet, and how many of
/// them each account (or [`SIDECARS`]) that did has.
pub(crate) const PENDING_KEY: &str = "pending_moves";
pub(crate) const FOLLOWED_KEY: &str = "pending_moves_followed";
/// `library_meta` key: where the files went, for the clients that were closed
/// meanwhile (see [`remember`]).
pub(crate) const MOVED_KEY: &str = "moved_files";
/// A library of this size can be moved as a whole and still be remembered.
const MAX_REMEMBERED: usize = 20_000;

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
    pub tag_album: Option<String>,
    /// `folder_key` of its album.
    pub folder: String,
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
/// extension. A path whose file is another one now is on both sides.
pub fn match_same_file(vanished: &[FileId<'_>], appeared: &[FileId<'_>]) -> Vec<(usize, usize)> {
    let mut groups: HashMap<(i64, String), (Vec<usize>, Vec<usize>)> = HashMap::new();
    // A date below zero is a file still to be read again: not known.
    for (i, f) in vanished
        .iter()
        .enumerate()
        .filter(|(_, f)| f.size > 0 && f.mtime >= 0)
    {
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
/// artist and length, or the same MusicBrainz recording. A length that is only
/// close needs the same album too: "Track 01" of another one is another song.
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
    let same_album = |a: &SongId, b: &SongId| {
        let folder = |s: &SongId| s.folder.split_once('/').map(|(_, album)| fold(album));
        let tag = |s: &SongId| s.tag_album.as_deref().map(fold).filter(|t| !t.is_empty());
        folder(a) == folder(b) || (tag(a).is_some() && tag(a) == tag(b))
    };
    let mut pairs: Vec<_> = groups
        .values()
        .flat_map(|(olds, news)| {
            mutual_best(olds, news, |o, n| {
                let (a, b) = (&vanished[o], &appeared[n]);
                let off = (a.duration_ms - b.duration_ms).abs();
                let same_recording = a.mb_recording_id.is_some()
                    && a.mb_recording_id.as_deref() == b.mb_recording_id.as_deref();
                (off <= SONG_SLACK_MS
                    && (same_recording || (same_artist(a, b) && (off == 0 || same_album(a, b)))))
                .then(|| (same_recording, off == 0, path_affinity(&a.rel, &b.rel)))
            })
        })
        .collect();
    pairs.sort_unstable();
    pairs
}

/// Album (`folder_key`) and artist a track is chosen by.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub album: String,
    pub artist: String,
}

/// Paths are `rel_path`s; `from`: where the track was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovedTrack {
    pub old: String,
    pub new: String,
    #[serde(flatten)]
    pub from: Place,
}

/// One round of moves: they happened together, so names may go round (01 is
/// now 02 and 02 is 03).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovedFiles {
    pub tracks: Vec<MovedTrack>,
    /// `folder_key` before and after of the albums that moved as a whole.
    pub albums: Vec<(String, String)>,
}

/// Several rounds as one.
#[derive(Default)]
struct Moved<'a> {
    tracks: HashMap<&'a str, &'a str>,
    albums: HashMap<&'a str, &'a str>,
    from: HashMap<&'a str, &'a Place>,
}

impl<'a> Moved<'a> {
    fn new(rounds: &'a [MovedFiles]) -> Self {
        let mut out = Self::default();
        for round in rounds.iter().rev() {
            let pairs = round
                .tracks
                .iter()
                .map(|t| (t.old.as_str(), t.new.as_str()));
            before(&mut out.tracks, pairs);
            before(
                &mut out.albums,
                round.albums.iter().map(|(a, b)| (a.as_str(), b.as_str())),
            );
            let from = round.tracks.iter().map(|t| (t.old.as_str(), &t.from));
            out.from.extend(from);
        }
        // Moved away and back.
        out.tracks.retain(|old, new| old != new);
        out.albums.retain(|old, new| old != new);
        out
    }
}

/// Put a round before the ones in `moved`: `A → B`, then `B → C`, is `A → C`.
fn before<'a>(
    moved: &mut HashMap<&'a str, &'a str>,
    round: impl Iterator<Item = (&'a str, &'a str)>,
) {
    let ends: Vec<_> = round
        .map(|(old, new)| (old, moved.get(new).copied().unwrap_or(new)))
        .collect();
    moved.extend(ends);
}

/// Add the moves of a scan to the list of every path that was left, with the
/// place of now. A path left again, or taken by another file, has nothing more
/// to say of the file that was there before.
pub(crate) fn remember(log: &mut Vec<(String, String)>, moves: &[(String, String)]) {
    let to: HashMap<&str, &str> = moves
        .iter()
        .map(|(old, new)| (old.as_str(), new.as_str()))
        .collect();
    let taken: HashSet<&str> = to.values().copied().collect();
    for (_, now) in log.iter_mut() {
        if let Some(new) = to.get(now.as_str()) {
            *now = new.to_string();
        }
    }
    log.retain(|(old, now)| {
        old != now && !to.contains_key(old.as_str()) && !taken.contains(old.as_str())
    });
    log.extend(moves.iter().cloned());
    log.drain(..log.len().saturating_sub(MAX_REMEMBERED));
}

/// Who has followed the rounds on record, next to the accounts: no account can
/// have this id.
const SIDECARS: &str = "/sidecars";

/// Bring the sidecars in the music folders and the accounts' files up to date
/// with the moves the scans recorded. They stay recorded until all have followed,
/// so a hub stopped in between finishes when it starts again. Each follows a round
/// once: with names that went round, twice would be wrong.
pub fn follow_moves(db: &Db, data_dir: &Path, music_root: Option<&Path>) {
    let sidecars = music_root.is_none_or(|root| follow_in_sidecars(db, root));
    follow_in_accounts(db, data_dir, sidecars);
}

/// Only the sidecars, for who is about to read them ([`follow_moves`] is still
/// to come). False: they could not, the disk is away.
pub fn follow_in_sidecars(db: &Db, music_root: &Path) -> bool {
    let (rounds, mut followed) = match db.pending_moves() {
        Ok(p) => p,
        Err(e) => {
            warn!(error = %e, "could not read the moved files");
            return false;
        }
    };
    let seen = followed.get(SIDECARS).copied().unwrap_or(0);
    let Some(news) = rounds.get(seen..).filter(|r| !r.is_empty()) else {
        return true;
    };
    if !music_root.is_dir() {
        return false;
    }
    move_in_sidecars(music_root, &Moved::new(news));
    followed.insert(SIDECARS.into(), rounds.len());
    if let Err(e) = db.set_moves_followed(&followed) {
        warn!(error = %e, "could not note who followed the moved files");
    }
    true
}

/// `complete`: the sidecars have followed.
fn follow_in_accounts(db: &Db, data_dir: &Path, mut complete: bool) {
    // Stopped half way, the tracks are not in their new albums yet: a chosen
    // album would be looked for in the wrong place. The next full scan ends
    // here again.
    if !matches!(db.get_meta(crate::scan::UNFINISHED_KEY), Ok(None)) {
        return;
    }
    let (rounds, mut followed) = match db.pending_moves() {
        Ok((rounds, _)) if rounds.is_empty() => return,
        Ok(p) => p,
        Err(e) => {
            warn!(error = %e, "could not read the moved files");
            return;
        }
    };
    let accounts = match crate::accounts::ensure_accounts(data_dir) {
        Ok(a) => a,
        Err(e) => {
            warn!(error = %e, "accounts could not follow the moved files; will retry");
            return;
        }
    };
    let places = match db.track_places() {
        Ok(p) => p,
        Err(e) => {
            warn!(error = %e, "accounts could not follow the moved files; will retry");
            return;
        }
    };
    let catalog = Catalog::new(&places);
    for account in &accounts {
        let seen = followed.get(&account.id).copied().unwrap_or(0);
        let Some(news) = rounds.get(seen..).filter(|r| !r.is_empty()) else {
            continue;
        };
        // One account that cannot follow (its file is unreadable) does not
        // hold the others back.
        if let Err(e) = follow(data_dir, &account.id, &Moved::new(news), &catalog) {
            warn!(account = %account.id, error = %e, "account could not follow the moved files; will retry");
            complete = false;
            continue;
        }
        followed.insert(account.id.clone(), rounds.len());
        if let Err(e) = db.set_moves_followed(&followed) {
            warn!(error = %e, "could not note who followed the moved files");
        }
    }
    info!(
        tracks = rounds.iter().map(|r| r.tracks.len()).sum::<usize>(),
        albums = rounds.iter().map(|r| r.albums.len()).sum::<usize>(),
        accounts = accounts.len(),
        complete,
        "accounts follow the moved files"
    );
    if complete {
        if let Err(e) = db.clear_pending_moves() {
            warn!(error = %e, "could not forget the moved files");
        }
    }
}

/// What a person typed or emptied is also in the folder, for the day the
/// catalog is made anew. A read-only folder keeps its old rows: the catalog
/// has the values all the same.
fn move_in_sidecars(music_root: &Path, moved: &Moved<'_>) {
    let mut by_folders: BTreeMap<(PathBuf, PathBuf), Vec<(String, String)>> = BTreeMap::new();
    for (old, new) in &moved.tracks {
        let (from, to) = (music_root.join(old), music_root.join(new));
        // Loose tracks have a path of their own invention, and no sidecar.
        if !to.is_file() {
            continue;
        }
        let (Some((old_dir, old_name)), Some((new_dir, new_name))) =
            (split_file(&from), split_file(&to))
        else {
            continue;
        };
        let names = (old_name, new_name);
        // Between folders that swapped names each sidecar went with its own.
        if old_dir != new_dir && from.exists() {
            continue;
        }
        if names.0 != names.1 && old_dir != new_dir {
            // The folder was renamed too, and took its sidecar along.
            let whole = moved
                .albums
                .get(folder_of(old))
                .is_some_and(|to| *to == folder_of(new));
            if !new_dir.join(&names.0).exists() || (whole && !old_dir.exists()) {
                by_folders
                    .entry((new_dir.clone(), new_dir.clone()))
                    .or_default()
                    .push(names.clone());
            }
        }
        by_folders
            .entry((old_dir, new_dir))
            .or_default()
            .push(names);
    }
    for ((from, to), names) in &by_folders {
        if let Err(e) = sidecar::move_track_rows(from, to, names) {
            warn!(error = %e, folder = %to.display(), "track sidecar could not follow the moved files");
        }
    }
    for (old, new) in &moved.albums {
        let (from, to) = (music_root.join(old), music_root.join(new));
        if !to.is_dir() {
            continue;
        }
        if let Err(e) = sidecar::move_album_file(&from, &to) {
            warn!(error = %e, folder = %to.display(), "album sidecar could not follow the moved files");
        }
    }
}

fn folder_of(rel: &str) -> &str {
    rel.rsplit_once('/').map_or("", |(folder, _)| folder)
}

fn split_file(path: &Path) -> Option<(PathBuf, String)> {
    Some((
        path.parent()?.to_path_buf(),
        path.file_name()?.to_str()?.to_string(),
    ))
}

fn follow(data_dir: &Path, account: &str, moved: &Moved<'_>, catalog: &Catalog<'_>) -> Result<()> {
    // The selection first: it can be refused (an unreadable file) before
    // anything is changed, and does no harm twice.
    let mut sel = crate::selection::read_library_selection(data_dir, account)?;
    if !sel.include_all && move_in_selection(&mut sel, moved, catalog) {
        crate::selection::write_library_selection(data_dir, account, &sel)?;
    }
    let mut state = crate::user_state::load_user_state(data_dir, account);
    if move_in_state(&mut state, &moved.tracks, &moved.albums) {
        // Again under the file's lock: a play may have been saved since.
        crate::user_state::update_user_state(data_dir, account, None, |s| {
            move_in_state(s, &moved.tracks, &moved.albums);
        })?;
    }
    Ok(())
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
    // All out first: the new path of one can be the old one of another.
    let going: Vec<(&str, Value)> = olds
        .iter()
        .filter_map(|old| Some((moved[old.as_str()], map.remove(old)?)))
        .collect();
    for (new, value) in going {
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

/// The better of two Plectr records of a track, as the client joins them
/// (`pickBetterRaw` in `plectr/records.ts`): score, then accuracy; a full
/// combo stays a full combo. One from before the reset counts for nothing.
fn better_record(there: Value, moved: Value, reset_at: Option<&str>) -> Value {
    let fresh = |v: &Value| {
        reset_at.is_none_or(|reset| v["updatedAt"].as_str().is_some_and(|at| at > reset))
    };
    match (fresh(&there), fresh(&moved)) {
        (true, false) => return there,
        (false, true) => return moved,
        _ => {}
    }
    let rank = |v: &Value| {
        let number = |key: &str| v[key].as_f64().unwrap_or(0.0);
        (number("score"), number("accuracy"))
    };
    let flags = ["fc", "ap"].map(|flag| (flag, there[flag] == true || moved[flag] == true));
    let mut best = if rank(&moved) > rank(&there) {
        moved
    } else {
        there
    };
    if let Some(best) = best.as_object_mut() {
        for (flag, _) in flags.iter().filter(|(_, on)| *on) {
            best.insert(flag.to_string(), Value::Bool(true));
        }
    }
    best
}

/// Plectr keeps its records in objects keyed by path: `bests`, and
/// `byDifficulty` with one per level. Nowhere else in the settings is a key a
/// path, whatever it looks like.
fn move_in_plectr(store: &mut Value, moved: &HashMap<&str, &str>) -> bool {
    let reset_at = store["resetAt"].as_str().map(str::to_string);
    let better = |there, moved| better_record(there, moved, reset_at.as_deref());
    let mut changed = false;
    if let Some(bests) = store.get_mut("bests").and_then(Value::as_object_mut) {
        changed |= move_keys(bests, moved, better);
    }
    if let Some(levels) = store.get_mut("byDifficulty").and_then(Value::as_object_mut) {
        changed |= move_keys(levels, moved, |there, moved| match (there, moved) {
            (Value::Object(mut there), Value::Object(moved)) => {
                for (level, record) in moved {
                    let joined = match there.remove(&level) {
                        Some(cur) => better(cur, record),
                        None => record,
                    };
                    there.insert(level, joined);
                }
                Value::Object(there)
            }
            (there, moved) if there.is_object() || !moved.is_object() => there,
            (_, moved) => moved,
        });
    }
    changed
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
    let records = state
        .settings
        .get_mut("plectr")
        .is_some_and(|store| move_in_plectr(store, tracks));
    plays | moods | recent | excluded | settings | records
}

/// Albums and artists of the catalog after the scan, with their tracks.
struct Catalog<'a> {
    at: HashMap<&'a str, &'a Place>,
    albums: HashMap<&'a str, Vec<&'a str>>,
    artists: HashMap<&'a str, Vec<&'a str>>,
}

impl<'a> Catalog<'a> {
    fn new(places: &'a [(String, Place)]) -> Self {
        let mut out = Self {
            at: HashMap::with_capacity(places.len()),
            albums: HashMap::new(),
            artists: HashMap::new(),
        };
        for (rel, place) in places {
            out.at.insert(rel, place);
            out.albums.entry(&place.album).or_default().push(rel);
            out.artists.entry(&place.artist).or_default().push(rel);
        }
        out
    }
}

/// The same tracks stay visible, and never more than those: an album or an
/// artist is chosen under its new name only when all it holds was chosen
/// before, otherwise what moved is carried over track by track.
fn move_in_selection(sel: &mut LibrarySelection, moved: &Moved<'_>, catalog: &Catalog<'_>) -> bool {
    let mut changed = move_in_list(&mut sel.tracks, &moved.tracks);
    let old_albums: HashSet<String> = sel.albums.iter().cloned().collect();
    let old_artists: HashSet<String> = sel.artists.iter().cloned().collect();
    // new path → where it was
    let arrived: HashMap<&str, &Place> = moved
        .tracks
        .iter()
        .filter_map(|(old, new)| Some((*new, *moved.from.get(old)?)))
        .collect();
    // Shown until now by an album or an artist that is chosen.
    let shown: HashMap<&str, &Place> = arrived
        .iter()
        .filter(|(_, from)| old_albums.contains(&from.album) || old_artists.contains(&from.artist))
        .map(|(new, from)| (*new, *from))
        .collect();
    if shown.is_empty() {
        return changed;
    }

    // A name whose own tracks have all left is free, and may be another's now.
    let is_free = |name: &str, of: fn(&Place) -> &str, now: &HashMap<&str, Vec<&str>>| {
        !now.get(name).is_some_and(|tracks| {
            tracks
                .iter()
                .any(|t| arrived.get(t).is_none_or(|from| of(from) == name))
        })
    };
    let from_albums: HashSet<&str> = shown.values().map(|p| p.album.as_str()).collect();
    let from_artists: HashSet<&str> = shown.values().map(|p| p.artist.as_str()).collect();
    let before = (sel.albums.len(), sel.artists.len());
    sel.albums.retain(|key| {
        let left = moved.albums.contains_key(key.as_str())
            || (from_albums.contains(key.as_str())
                && is_free(key, |p| p.album.as_str(), &catalog.albums));
        !left
    });
    let mut left_artists = Vec::new();
    sel.artists.retain(|name| {
        let left = from_artists.contains(name.as_str())
            && is_free(name, |p| p.artist.as_str(), &catalog.artists);
        if left {
            left_artists.push(name.clone());
        }
        !left
    });
    changed |= before != (sel.albums.len(), sel.artists.len());

    for name in &left_artists {
        let ours = |t: &&str| shown.get(t).is_some_and(|from| from.artist == *name);
        let homes: HashSet<&str> = shown
            .iter()
            .filter(|(_, from)| from.artist == *name)
            .filter_map(|(new, _)| Some(catalog.at.get(new)?.artist.as_str()))
            .collect();
        if let (1, Some(home)) = (homes.len(), homes.iter().next()) {
            if catalog.artists[home].iter().all(ours) && !sel.artists.iter().any(|a| a == home) {
                sel.artists.push(home.to_string());
            }
        }
    }

    let artists: HashSet<&str> = sel.artists.iter().map(String::as_str).collect();
    let mut albums: HashSet<&str> = sel.albums.iter().map(String::as_str).collect();
    let mut single: HashSet<&str> = sel.tracks.iter().map(String::as_str).collect();
    let (mut more_albums, mut more_tracks) = (Vec::new(), Vec::new());
    let mut news: Vec<&str> = shown.keys().copied().collect();
    news.sort_unstable();
    for new in news {
        let Some(place) = catalog.at.get(new) else {
            continue;
        };
        let album = place.album.as_str();
        if artists.contains(place.artist.as_str()) || albums.contains(album) {
            continue;
        }
        if catalog.albums[album].iter().all(|t| shown.contains_key(t)) {
            albums.insert(album);
            more_albums.push(album.to_string());
        } else if single.insert(new) {
            more_tracks.push(new.to_string());
        }
    }
    changed |= !more_albums.is_empty() || !more_tracks.is_empty();
    sel.albums.extend(more_albums);
    sel.tracks.extend(more_tracks);
    changed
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
            folder: rel.rsplit_once('/').unwrap().0.into(),
            ..Default::default()
        }
    }

    #[test]
    fn the_same_song_needs_title_length_and_artist() {
        let old = [song("A/B/01.mp3", "Così è", 200_000, "A")];
        let hit = |s: SongId| match_same_song(&old, &[s]).len();
        assert_eq!(hit(song("A/C/1.mp3", "cosi e", 200_000, "A")), 1);
        assert_eq!(hit(song("A/B/1.flac", "Così è", 200_700, "A")), 1);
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

    #[test]
    fn a_length_only_close_needs_the_same_album() {
        let old = [song("A/B/Track 01.mp3", "Track 01", 200_000, "A")];
        let hit = |s: SongId| match_same_song(&old, &[s]).len();
        let near = |rel: &str| song(rel, "Track 01", 200_700, "A");
        assert_eq!(hit(near("A/C/Track 01.mp3")), 0);
        assert_eq!(hit(near("A/B/Track 01.flac")), 1, "a better rip");
        let old = [SongId {
            tag_album: Some("Così".into()),
            ..song("A/B/1.mp3", "T", 200_000, "A")
        }];
        let tagged = SongId {
            tag_album: Some("così".into()),
            ..song("A/B [FLAC]/1.flac", "T", 200_700, "A")
        };
        assert_eq!(match_same_song(&old, &[tagged]).len(), 1);
    }

    fn place(rel: &str) -> Place {
        Place {
            album: rel.rsplit_once('/').unwrap().0.to_string(),
            artist: rel.split('/').next().unwrap().to_string(),
        }
    }

    fn round(tracks: &[(&str, &str)], albums: &[(&str, &str)]) -> MovedFiles {
        MovedFiles {
            tracks: tracks
                .iter()
                .map(|(old, new)| MovedTrack {
                    old: old.to_string(),
                    new: new.to_string(),
                    from: place(old),
                })
                .collect(),
            albums: albums
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
        }
    }

    #[test]
    fn rounds_in_a_row_lead_to_the_last_place() {
        let rounds = [
            round(&[("a/1", "b/1"), ("x/1", "y/1")], &[]),
            round(&[("b/1", "c/1"), ("y/1", "x/1")], &[]),
        ];
        let end = Moved::new(&rounds);
        assert_eq!(end.tracks.get("a/1"), Some(&"c/1"));
        assert_eq!(end.tracks.get("b/1"), Some(&"c/1"));
        assert_eq!(end.tracks.get("x/1"), None, "moved away and back");
        assert_eq!(end.from["a/1"].album, "a");
    }

    #[test]
    fn names_that_go_round_keep_their_own_values() {
        let shift = [round(&[("A/01", "A/02"), ("A/02", "A/03")], &[])];
        let swap = [round(&[("A/01", "A/02"), ("A/02", "A/01")], &[])];
        for (rounds, want) in [
            (shift, json!({ "A/02": 1, "A/03": 2 })),
            (swap, json!({ "A/02": 1, "A/01": 2 })),
        ] {
            let mut state = UserStateV1::default();
            state.play_counts.insert("A/01".into(), json!(1));
            state.play_counts.insert("A/02".into(), json!(2));
            let moved = Moved::new(&rounds);
            assert!(move_in_state(&mut state, &moved.tracks, &moved.albums));
            assert_eq!(json!(state.play_counts), want);
        }
    }

    #[test]
    fn everything_an_account_keeps_by_path_follows() {
        let rounds = [round(&[("A/B/1.mp3", "A/C/1.mp3")], &[("A/B", "A/C")])];
        let moved = Moved::new(&rounds);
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
        assert!(move_in_state(&mut state, &moved.tracks, &moved.albums));
        assert_eq!(json!(state.play_counts), json!({ "A/C/1.mp3": 5 }));
        assert_eq!(json!(state.track_moods), json!({ "A/C/1.mp3": ["calm"] }));
        assert_eq!(state.recent_rel_paths, ["A/C/1.mp3", "Z/1.mp3"]);
        assert_eq!(state.excluded_rel_paths, ["A/C/1.mp3"]);
        assert_eq!(
            state.settings["queue"],
            json!({ "relPaths": ["Z/1.mp3", "A/C/1.mp3"], "relPath": "A/C/1.mp3" })
        );
        assert_eq!(state.settings["legacyExcludedAlbumKeys"], json!(["A/C"]));
    }

    /// `[score, accuracy, day]` of a Plectr record.
    fn best(score: i64, accuracy: f64, day: u8) -> Value {
        let at = format!("2026-01-{day:02}T00:00:00.000Z");
        json!({ "score": score, "accuracy": accuracy, "hits": 1, "updatedAt": at })
    }

    fn move_records(plectr: Value) -> Value {
        let moved = HashMap::from([("old", "new")]);
        let mut state = UserStateV1::default();
        state.settings.insert("plectr".into(), plectr);
        assert!(move_in_state(&mut state, &moved, &HashMap::new()));
        state.settings["plectr"].clone()
    }

    #[test]
    fn plectr_records_of_the_same_track_are_joined() {
        let mut full_combo = best(5, 0.5, 2);
        full_combo["fc"] = json!(true);
        let mut joined = best(9, 0.9, 1);
        joined["fc"] = json!(true);
        let after = move_records(json!({
            "bests": { "old": best(9, 0.9, 1), "new": full_combo, "else": best(1, 0.1, 1) },
            "byDifficulty": {
                "old": { "easy": best(3, 0.3, 1), "hard": best(9, 0.8, 1) },
                "new": { "easy": best(5, 0.5, 2), "hard": best(9, 0.9, 2), "expert": best(1, 0.1, 2) },
            },
            "keys": { "old": "d" },
        }));
        assert_eq!(
            after,
            json!({
                "bests": { "new": joined, "else": best(1, 0.1, 1) },
                "byDifficulty": {
                    "new": { "easy": best(5, 0.5, 2), "hard": best(9, 0.9, 2), "expert": best(1, 0.1, 2) },
                },
                "keys": { "old": "d" },
            })
        );
    }

    #[test]
    fn a_plectr_record_from_before_a_reset_beats_none_after_it() {
        let after = move_records(json!({
            "resetAt": "2026-01-10T00:00:00.000Z",
            "bests": { "old": best(900, 0.9, 1), "new": best(5, 0.5, 11) },
            "byDifficulty": {
                "old": { "easy": best(5, 0.5, 11) }, "new": { "easy": best(900, 0.9, 1) },
            },
        }));
        assert_eq!(after["bests"], json!({ "new": best(5, 0.5, 11) }));
        assert_eq!(
            after["byDifficulty"],
            json!({ "new": { "easy": best(5, 0.5, 11) } })
        );
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    #[test]
    fn the_list_of_moves_knows_names_that_went_round() {
        let mut log = pairs(&[("x", "a")]);
        remember(&mut log, &pairs(&[("a", "b"), ("b", "a")]));
        assert_eq!(log, pairs(&[("x", "b"), ("a", "b"), ("b", "a")]));
    }

    #[test]
    fn the_list_of_moves_says_where_a_file_is_now() {
        let mut log = Vec::new();
        remember(&mut log, &pairs(&[("a", "b"), ("x", "y")]));
        remember(&mut log, &pairs(&[("b", "c")]));
        assert_eq!(log, pairs(&[("a", "c"), ("x", "y"), ("b", "c")]));
        remember(&mut log, &pairs(&[("y", "x")]));
        assert_eq!(log, pairs(&[("a", "c"), ("b", "c"), ("y", "x")]), "back");
        remember(&mut log, &pairs(&[("n", "a")]));
        assert_eq!(
            log,
            pairs(&[("b", "c"), ("y", "x"), ("n", "a")]),
            "a new file"
        );
        let many: Vec<_> = (0..MAX_REMEMBERED)
            .map(|i| (format!("o{i}"), format!("n{i}")))
            .collect();
        remember(&mut log, &many);
        assert_eq!(log, many, "the oldest are forgotten");
    }

    /// The selection after `rounds`, with the catalog now holding `now`.
    fn selected(
        artists: &[&str],
        albums: &[&str],
        rounds: &[MovedFiles],
        now: &[&str],
    ) -> LibrarySelection {
        let places: Vec<(String, Place)> = now.iter().map(|t| (t.to_string(), place(t))).collect();
        let mut sel = LibrarySelection {
            artists: artists.iter().map(|s| s.to_string()).collect(),
            albums: albums.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        };
        move_in_selection(&mut sel, &Moved::new(rounds), &Catalog::new(&places));
        sel
    }

    #[test]
    fn a_selection_follows_and_never_grows() {
        let artist = [round(&[("Old/B/1.mp3", "New/B/1.mp3")], &[])];
        // The folder was renamed: the same artist under the new name.
        let sel = selected(&["Old"], &[], &artist, &["New/B/1.mp3"]);
        assert_eq!(sel.artists, ["New"]);
        assert!(sel.albums.is_empty() && sel.tracks.is_empty(), "{sel:?}");

        // It went into an artist who has other music.
        let now = ["New/B/1.mp3", "New/Private/9.mp3"];
        let sel = selected(&["Old"], &["Old/B"], &artist, &now);
        assert!(sel.artists.is_empty(), "{sel:?}");
        assert_eq!(sel.albums, ["New/B"]);

        // Into an album with other music.
        let now = ["New/B/1.mp3", "New/B/9.mp3"];
        let sel = selected(&[], &["Old/B"], &artist, &now);
        assert!(sel.artists.is_empty() && sel.albums.is_empty(), "{sel:?}");
        assert_eq!(sel.tracks, ["New/B/1.mp3"]);

        // Two albums merged, one of them chosen: the row of the chosen one
        // may be the one that goes on.
        let merged = [round(
            &[("A/Kids/1", "A/All/1"), ("A/Grown/2", "A/All/2")],
            &[("A/Kids", "A/All")],
        )];
        let sel = selected(&[], &["A/Kids"], &merged, &["A/All/1", "A/All/2"]);
        assert!(sel.albums.is_empty(), "{sel:?}");
        assert_eq!(sel.tracks, ["A/All/1"]);

        // Another album takes the name of the chosen one.
        let taken = [round(
            &[("A/Best/1", "A/Kids/1"), ("A/Grown/1", "A/Best/1")],
            &[("A/Best", "A/Kids"), ("A/Grown", "A/Best")],
        )];
        let sel = selected(&[], &["A/Best"], &taken, &["A/Kids/1", "A/Best/1"]);
        assert_eq!(sel.albums, ["A/Kids"]);

        // An album inside another (deep scan) is not part of it.
        let deep = [round(
            &[("A/B/1", "A/C/1"), ("A/B/CD2/2", "A/C/CD2/2")],
            &[("A/B", "A/C"), ("A/B/CD2", "A/C/CD2")],
        )];
        let now = ["A/C/1", "A/C/9", "A/C/CD2/2"];
        let sel = selected(&[], &["A/B"], &deep, &now);
        assert_eq!(sel.tracks, ["A/C/1"], "{sel:?}");
        assert!(sel.albums.is_empty());
    }

    #[test]
    fn what_leaves_a_chosen_album_stays_visible() {
        let split = [round(&[("A/B/2", "A/Live/2"), ("A/B/3", "Z/Mix/3")], &[])];
        let now = ["A/B/1", "A/Live/2", "Z/Mix/3", "Z/Mix/4"];
        let sel = selected(&[], &["A/B"], &split, &now);
        assert_eq!(sel.albums, ["A/B", "A/Live"]);
        assert_eq!(sel.tracks, ["Z/Mix/3"]);
    }
}
