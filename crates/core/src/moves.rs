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

/// `library_meta` key: moves the accounts' files have not followed yet.
pub(crate) const PENDING_KEY: &str = "pending_moves";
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

fn recorded(db: &Db) -> Option<PendingMoves> {
    match db.pending_moves() {
        Ok(p) => Some(p).filter(|p| !p.is_empty()),
        Err(e) => {
            warn!(error = %e, "could not read the moved files");
            None
        }
    }
}

/// Only the sidecars, for who is about to read them ([`follow_moves`] is
/// still to come).
pub fn follow_in_sidecars(db: &Db, music_root: &Path) {
    if let Some(pending) = recorded(db) {
        move_in_sidecars(db, music_root, &pending);
    }
}

/// Bring the sidecars and the accounts' files up to date with the moves the
/// scans recorded. They stay recorded until this is done, so a hub stopped in
/// between finishes at its next scan; doing it twice changes nothing.
pub fn follow_moves(db: &Db, data_dir: &Path, music_root: &Path) {
    let Some(pending) = recorded(db) else { return };
    move_in_sidecars(db, music_root, &pending);
    match follow_in_accounts(db, data_dir, &pending) {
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

/// What a person typed or emptied is also in the folder, for the day the
/// catalog is made anew. A read-only folder keeps its old rows: the catalog
/// has the values all the same.
fn move_in_sidecars(db: &Db, music_root: &Path, pending: &PendingMoves) {
    let mut by_folders: BTreeMap<(PathBuf, PathBuf), Vec<(String, String)>> = BTreeMap::new();
    for (old, new) in final_paths(&pending.tracks) {
        let (from, to) = (music_root.join(old), music_root.join(new));
        // Loose tracks have a path of their own invention, and no sidecar.
        if from.exists() || !to.is_file() {
            continue;
        }
        let (Some((old_dir, old_name)), Some((new_dir, new_name))) =
            (split_file(&from), split_file(&to))
        else {
            continue;
        };
        let names = (old_name, new_name);
        // The folder was renamed too, and took its sidecar along: the row is
        // there under the old name. Unless a track of that folder had it.
        let same_name = new
            .rsplit_once('/')
            .map(|(dir, _)| format!("{dir}/{}", names.0));
        let is_ours = |rel: String| !db.had_track_at(&rel).unwrap_or(true);
        if names.0 != names.1
            && old_dir != new_dir
            && !new_dir.join(&names.0).exists()
            && same_name.is_some_and(is_ours)
        {
            by_folders
                .entry((new_dir.clone(), new_dir.clone()))
                .or_default()
                .push(names.clone());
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
    for (old, new) in final_paths(&pending.albums) {
        let (from, to) = (music_root.join(old), music_root.join(new));
        if !to.is_dir() {
            continue;
        }
        if let Err(e) = sidecar::move_album_file(&from, &to) {
            warn!(error = %e, folder = %to.display(), "album sidecar could not follow the moved files");
        }
    }
}

fn split_file(path: &Path) -> Option<(PathBuf, String)> {
    Some((
        path.parent()?.to_path_buf(),
        path.file_name()?.to_str()?.to_string(),
    ))
}

fn follow_in_accounts(db: &Db, data_dir: &Path, pending: &PendingMoves) -> Result<usize> {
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
    // All out first: a new path may be one that another file is leaving.
    let leaving: Vec<(&str, Value)> = olds
        .iter()
        .filter_map(|old| Some((moved[old.as_str()], map.remove(old)?)))
        .collect();
    for (new, value) in leaving {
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

/// Artists and albums of the catalog after the scan.
struct CatalogNames {
    albums: HashSet<String>,
    /// artist → its tracks
    artists: HashMap<String, HashSet<String>>,
}

impl CatalogNames {
    fn load(db: &Db) -> Result<Self> {
        let mut artists: HashMap<String, HashSet<String>> = HashMap::new();
        for rel in db.all_track_rel_paths()? {
            artists
                .entry(artist_folder(&rel).to_string())
                .or_default()
                .insert(rel);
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

    #[test]
    fn two_moves_followed_at_once_do_not_mix() {
        let moved = pairs(&[("b", "c"), ("a", "b")]);
        let mut state = UserStateV1::default();
        state.play_counts.insert("a".into(), json!(1));
        state.play_counts.insert("b".into(), json!(20));
        assert!(move_in_state(
            &mut state,
            &final_paths(&moved),
            &HashMap::new()
        ));
        assert_eq!(json!(state.play_counts), json!({ "b": 1, "c": 20 }));
    }

    /// `[score, accuracy, day]` of a Plectr record.
    fn best(score: i64, accuracy: f64, day: u8) -> Value {
        let at = format!("2026-01-{day:02}T00:00:00.000Z");
        json!({ "score": score, "accuracy": accuracy, "hits": 1, "updatedAt": at })
    }

    fn move_records(plectr: Value) -> Value {
        let moved = pairs(&[("old", "new")]);
        let mut state = UserStateV1::default();
        state.settings.insert("plectr".into(), plectr);
        assert!(move_in_state(
            &mut state,
            &final_paths(&moved),
            &HashMap::new()
        ));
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
}
