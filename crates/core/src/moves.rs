//! Files renamed or moved outside RE-KORD (a file manager, Picard, beets).
//!
//! The catalog knows a track by its path. When a path vanishes and the same
//! file shows up under another one, the scan moves the row instead of dropping
//! it and adding a new one: favorites, playlists, typed values and the "added"
//! date stay with it. What is kept by path elsewhere follows in
//! [`follow_moves`]: the accounts' files (play counts, moods, exclusions,
//! recents, queue, library selection) and the sidecars in the music folders
//! ([`sidecars`]), whose rows go by file name.
//!
//! - same size, date and extension: the same file ([`match_same_file`]);
//! - same title and length, when the tags were rewritten on the way
//!   ([`match_same_song`]); or no other as long in the album and something else
//!   that says so ([`match_same_length`], [`SongId::shares_a_sign`]); or a copy in
//!   another format in its place ([`match_same_place`]).
//!
//! An ambiguous match is no match: the track is then new, as it always was.
//!
//! A path is a track until its file is seen moving. A file that comes back to
//! the path of a deleted one, or takes its place there, is that track again; one
//! that was seen coming from another path is not, and finds nothing of it. A
//! file with other tags and another length is not the one that was at its path:
//! that one is looked for among the others.

use crate::db::Db;
use crate::selection::LibrarySelection;
use crate::user_state::UserStateV1;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use tracing::{info, warn};

pub(crate) mod homes;
mod sidecars;
pub(crate) use sidecars::{album_with_what_is_typed, with_what_is_typed};

/// FAT and some network shares round dates to two seconds.
const MTIME_SLACK_SECS: i64 = 2;
/// Tag editors leave the audio alone; another rip of the song differs a bit.
pub(crate) const SONG_SLACK_MS: i64 = 1000;
/// A shorter name inside a longer one is nobody's.
const MIN_NAME: usize = 4;
/// Files alike beyond this many are not worth comparing one by one.
const MAX_ALIKE: usize = 200;

/// `library_meta` keys: moves somebody has not followed yet, and how many of
/// them each account (or [`SIDECARS`]) that did has.
pub(crate) const PENDING_KEY: &str = "pending_moves";
pub(crate) const FOLLOWED_KEY: &str = "pending_moves_followed";
/// Where each album lives, in a library grouped by tags ([`homes`]).
pub(crate) const HOMES_KEY: &str = "album_homes";
/// Folders whose sidecar could not be written ([`sidecars::Followed::behind`]).
pub(crate) const BEHIND_KEY: &str = "sidecars_behind";
/// `library_meta` key: where the files went, for the clients that were closed
/// meanwhile (see [`remember`]).
pub(crate) const MOVED_KEY: &str = "moved_files";
/// A library of this size can be moved as a whole and still be remembered.
const MAX_REMEMBERED: usize = 20_000;

/// The date written for a file whose row is to be read again: no file has it, and
/// what the file was is still known. `-1`: its date is not.
pub(crate) fn stale(mtime: i64) -> i64 {
    -2 - mtime.max(-1)
}

/// The date of a file, also when it is a [`stale`] one.
pub(crate) fn date_of(mtime: i64) -> i64 {
    if mtime < -1 {
        -2 - mtime
    } else {
        mtime
    }
}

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
    pub number: Option<i64>,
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
pub(crate) fn path_affinity(a: &str, b: &str) -> (usize, usize) {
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

fn fold(text: &str) -> String {
    crate::db::text::fold_search(text).trim().to_string()
}

impl SongId {
    fn same_artist(&self, other: &Self) -> bool {
        let names = |s: &Self| {
            [Some(s.artist.as_str()), s.tag_artist.as_deref()]
                .into_iter()
                .flatten()
                .map(fold)
                .filter(|n| !n.is_empty())
                .collect::<HashSet<_>>()
        };
        !names(self).is_disjoint(&names(other))
    }

    fn same_album(&self, other: &Self) -> bool {
        let folder = |s: &Self| s.folder.split_once('/').map(|(_, album)| fold(album));
        let tag = |s: &Self| s.tag_album.as_deref().map(fold).filter(|t| !t.is_empty());
        folder(self) == folder(other) || (tag(self).is_some() && tag(self) == tag(other))
    }

    fn stem(&self) -> &str {
        let name = self.rel.rsplit('/').next().unwrap_or(&self.rel);
        name.rsplit_once('.').map_or(name, |(stem, _)| stem)
    }

    /// What it is called, without the number: by its title and by its file.
    fn names(&self) -> Vec<String> {
        use crate::db::text::{strip_number_prefix, track_display_title};
        let from_file = track_display_title(None, self.stem(), &self.artist);
        [&self.title, &from_file]
            .into_iter()
            .map(|name| fold(strip_number_prefix(name)))
            .filter(|name| name.chars().any(char::is_alphabetic))
            .collect()
    }

    /// The same file name or number in the album, or a name of one in a name of the
    /// other.
    pub(crate) fn shares_a_sign(&self, other: &Self) -> bool {
        let theirs = other.names();
        let meet = |a: &str, b: &str| {
            let (long, short) = if a.len() < b.len() { (b, a) } else { (a, b) };
            // Whole words, and enough of them to say something.
            long == short
                || (short.chars().count() >= MIN_NAME
                    && format!(" {long} ").contains(&format!(" {short} ")))
        };
        self.stem() == other.stem()
            || (self.number.is_some() && self.number == other.number)
            || self
                .names()
                .iter()
                .any(|a| theirs.iter().any(|b| meet(a, b)))
    }
}

/// `(vanished, appeared)` indexes of rows that are the same song: same title,
/// artist and length, or the same MusicBrainz recording. A length that is only
/// close needs the same album too: "Track 01" of another one is another song.
pub fn match_same_song(vanished: &[SongId], appeared: &[SongId]) -> Vec<(usize, usize)> {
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
    let mut pairs: Vec<_> = groups
        .values()
        .flat_map(|(olds, news)| {
            mutual_best(olds, news, |o, n| {
                let (a, b) = (&vanished[o], &appeared[n]);
                let off = (a.duration_ms - b.duration_ms).abs();
                let same_recording = a.mb_recording_id.is_some()
                    && a.mb_recording_id.as_deref() == b.mb_recording_id.as_deref();
                (off <= SONG_SLACK_MS
                    && (same_recording || (a.same_artist(b) && (off == 0 || a.same_album(b)))))
                .then(|| (same_recording, off == 0, path_affinity(&a.rel, &b.rel)))
            })
        })
        .collect();
    pairs.sort_unstable();
    pairs
}

/// The same among those that have no pair in `known`: a file of the same name, or with
/// the same number, in the same folder and as long, but in another format. A better
/// copy of a track whose title was typed here, and is in no tag.
pub fn match_same_place(
    vanished: &[SongId],
    appeared: &[SongId],
    known: &[(usize, usize)],
) -> Vec<(usize, usize)> {
    let (olds, news): (HashSet<usize>, HashSet<usize>) = known.iter().copied().unzip();
    let mut groups: HashMap<&str, (Vec<usize>, Vec<usize>)> = HashMap::new();
    for (i, s) in vanished.iter().enumerate() {
        if s.duration_ms > 0 && !olds.contains(&i) {
            groups.entry(folder_of(&s.rel)).or_default().0.push(i);
        }
    }
    for (i, s) in appeared.iter().enumerate() {
        if let Some(group) = groups.get_mut(folder_of(&s.rel)) {
            group.1.extend((!news.contains(&i)).then_some(i));
        }
    }
    let mut pairs: Vec<_> = groups
        .values()
        .flat_map(|(olds, news)| {
            mutual_best(olds, news, |o, n| {
                let (a, b) = (&vanished[o], &appeared[n]);
                let same_name = a.stem() == b.stem();
                let same_number = a.number.is_some() && a.number == b.number;
                (extension(&a.rel) != extension(&b.rel)
                    && (a.duration_ms - b.duration_ms).abs() <= SONG_SLACK_MS
                    && a.same_artist(b)
                    && (same_name || same_number))
                    .then_some((same_name, same_number))
            })
        })
        .collect();
    pairs.sort_unstable();
    pairs
}

/// The same among those that have no pair in `known`, whatever their titles (one
/// was typed, the other corrected or made of the file name): the only two in the
/// album with the very same length. That no track besides them has it, and that
/// something else says so, is for the caller to see: a new track can last as long
/// as one that was deleted. `homes`: album folders and those that files of theirs
/// went to, which may be the same albums under other names.
pub fn match_same_length(
    vanished: &[SongId],
    appeared: &[SongId],
    known: &[(usize, usize)],
    homes: &HashSet<(&str, &str)>,
) -> Vec<(usize, usize)> {
    let (olds, news): (HashSet<usize>, HashSet<usize>) = known.iter().copied().unzip();
    let mut groups: HashMap<i64, (Vec<usize>, Vec<usize>)> = HashMap::new();
    for (i, s) in vanished.iter().enumerate() {
        if s.duration_ms > 0 && !olds.contains(&i) {
            groups.entry(s.duration_ms).or_default().0.push(i);
        }
    }
    for (i, s) in appeared.iter().enumerate() {
        if let Some(group) = groups.get_mut(&s.duration_ms) {
            group.1.extend((!news.contains(&i)).then_some(i));
        }
    }
    let mut pairs: Vec<_> = groups
        .values()
        .flat_map(|(olds, news)| {
            mutual_best(olds, news, |o, n| {
                let (a, b) = (&vanished[o], &appeared[n]);
                let went = homes.contains(&(a.folder.as_str(), b.folder.as_str()));
                (went || (a.same_artist(b) && a.same_album(b))).then_some(())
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

impl Place {
    /// Where the folders are the library: `Artist/Album/…`.
    pub fn by_path(rel: &str) -> Self {
        Self {
            album: crate::places::song_dir(rel).to_string(),
            artist: rel.split('/').next().unwrap_or(rel).to_string(),
        }
    }
}

/// Paths are `rel_path`s; `from`: where the track was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovedTrack {
    pub old: String,
    pub new: String,
    #[serde(flatten)]
    pub from: Place,
    /// Another track was at the new path, and its file is gone: what is kept
    /// under that path is not this one's.
    #[serde(default)]
    pub taken: bool,
}

/// One round of moves: they happened together, so names may go round (01 is
/// now 02 and 02 is 03).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MovedFiles {
    /// The scan that saw them.
    pub scan: String,
    pub tracks: Vec<MovedTrack>,
    /// `folder_key` before and after of the albums that moved as a whole.
    pub albums: Vec<(String, String)>,
    /// Folders that got another name, with all there was in them: not the ones
    /// whose files were moved one by one, which leave the sidecars behind.
    pub folders: Vec<(String, String)>,
}

pub(crate) fn folder_of(rel: &str) -> &str {
    rel.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// The folder of the album a track was in, when that album has another name since.
pub(crate) fn album_before<'a>(
    renamed: &'a [(String, String)],
    rel: &str,
    now: &str,
) -> Option<&'a str> {
    let was_in = |folder: &str| {
        let rest = rel.strip_prefix(folder);
        rest.is_some_and(|rest| rest.starts_with('/'))
    };
    let mut before = renamed.iter().filter(|(_, new)| new == now);
    before
        .find(|(old, _)| was_in(old))
        .map(|(old, _)| old.as_str())
}

/// [`MovedFiles::folders`] of a round. `gone`: folders the files were in that
/// are not on the disk; `kept`: folders that still have a file they had, even if
/// under another name. A folder whose name is there again was renamed when
/// another one took the name, as when two swap theirs.
pub(crate) fn renamed_folders(
    round: &MovedFiles,
    gone: &HashSet<&str>,
    kept: &HashSet<&str>,
) -> Vec<(String, String)> {
    let mut targets: BTreeMap<&str, BTreeMap<&str, usize>> = BTreeMap::new();
    for t in &round.tracks {
        let to = targets.entry(folder_of(&t.old)).or_default();
        *to.entry(folder_of(&t.new)).or_default() += 1;
    }
    // One with its discs in folders inside it has no tracks of its own.
    for (old, new) in &round.albums {
        targets.entry(old).or_insert_with(|| [(&**new, 1)].into());
    }
    // Of several folders put together in a new one, the one with most files.
    let mut from: BTreeMap<&str, (usize, &str)> = BTreeMap::new();
    for (old, to) in &targets {
        // The first of the largest.
        let Some((new, n)) = to.iter().rev().max_by_key(|(_, n)| **n) else {
            continue;
        };
        let root = old.is_empty() || new.is_empty();
        if old != new
            && !root
            && !kept.contains(new)
            && from.get(new).is_none_or(|(most, _)| n > most)
        {
            from.insert(new, (*n, old));
        }
    }
    loop {
        let names: HashSet<&str> = from.keys().copied().collect();
        from.retain(|_, (_, old)| {
            gone.contains(old) || (names.contains(old) && !kept.contains(old))
        });
        if from.len() == names.len() {
            break;
        }
    }
    from.into_iter()
        .map(|(new, (_, old))| (old.to_string(), new.to_string()))
        .collect()
}

/// Where a track was before the first of several rounds and is after the last.
struct Trip<'a> {
    old: &'a str,
    new: &'a str,
    from: &'a Place,
}

/// Several rounds as one.
struct Moved<'a> {
    tracks: Vec<Trip<'a>>,
    /// Paths left by tracks whose file is gone since.
    lost: Vec<&'a str>,
    /// Folders they came to in a round that is not the last: maybe with their
    /// sidecar, which does not say if they went on.
    stops: HashSet<&'a str>,
    albums: HashMap<&'a str, &'a str>,
    folders: HashMap<&'a str, &'a str>,
}

impl<'a> Moved<'a> {
    fn new(rounds: &'a [MovedFiles]) -> Self {
        let mut out = Self {
            tracks: Vec::new(),
            lost: Vec::new(),
            stops: HashSet::new(),
            albums: names_now(rounds.iter().map(|r| r.albums.as_slice())),
            folders: names_now(rounds.iter().map(|r| r.folders.as_slice())),
        };
        for round in rounds.iter().rev().skip(1) {
            let ends = round.tracks.iter();
            let ends = ends.map(|t| (folder_of(&t.old), folder_of(&t.new)));
            let stops = ends.filter(|(from, to)| from != to).map(|(_, to)| to);
            out.stops.extend(stops);
        }
        let hops = rounds.iter().map(|r| r.tracks.as_slice());
        for (first, last, there) in trips(hops, |t| (&t.old, &t.new)) {
            if there {
                out.tracks.push(Trip {
                    old: &first.old,
                    new: &last.new,
                    from: &first.from,
                });
            } else {
                out.lost.push(&first.old);
            }
        }
        out
    }

    /// Where all that was in `folder` is now.
    fn place(&self, folder: &'a str) -> &'a str {
        self.folders.get(folder).copied().unwrap_or(folder)
    }
}

/// `A → B`, then `B → C`, is `A → C`: the first and the last hop of each, and
/// whether it is still there (another one has not come to the same place).
fn trips<'a, T>(
    rounds: impl Iterator<Item = &'a [T]>,
    ends: impl Fn(&'a T) -> (&'a str, &'a str),
) -> Vec<(&'a T, &'a T, bool)> {
    let mut out: Vec<(&T, &T, bool)> = Vec::new();
    let mut at: HashMap<&str, usize> = HashMap::new();
    for round in rounds {
        // All out before any goes in: names may have gone round.
        let going: Vec<usize> = round
            .iter()
            .map(|hop| match at.remove(ends(hop).0) {
                Some(i) => {
                    out[i].1 = hop;
                    i
                }
                None => {
                    out.push((hop, hop, true));
                    out.len() - 1
                }
            })
            .collect();
        for (hop, i) in round.iter().zip(going) {
            if let Some(lost) = at.insert(ends(hop).1, i) {
                out[lost].2 = false;
            }
        }
    }
    out
}

fn names_now<'a>(
    rounds: impl Iterator<Item = &'a [(String, String)]>,
) -> HashMap<&'a str, &'a str> {
    trips(rounds, |(old, new)| (old, new))
        .into_iter()
        .filter(|(.., there)| *there)
        .map(|(first, last, _)| (first.0.as_str(), last.1.as_str()))
        .filter(|(old, new)| old != new)
        .collect()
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
/// have these ids. [`ACCOUNTS`]: how many rounds there were when the accounts
/// were last looked at. One made after that never had the names of before.
const SIDECARS: &str = "/sidecars";
const ACCOUNTS: &str = "/accounts";

/// Bring the sidecars in the music folders and the accounts' files up to date
/// with the moves the scans recorded. False: the sidecars still have names of
/// before, and are not to be read by name. They stay recorded until all have followed,
/// so a hub stopped in between finishes when it starts again. Each follows a round
/// once: with names that went round, twice would be wrong. `music_root`: only
/// after a scan of the library, when the disk is as the catalog says
/// ([`sidecars_are_behind`]).
pub fn follow_moves(db: &Db, data_dir: &Path, music_root: Option<&Path>) -> bool {
    let sidecars = match music_root {
        Some(root) => follow_in_sidecars(db, root),
        None => !sidecars_are_behind(db),
    };
    follow_in_accounts(db, data_dir, sidecars);
    sidecars
}

/// The rounds on record and who has followed them. None: there are none.
fn rounds_on_record(db: &Db) -> Option<(Vec<MovedFiles>, HashMap<String, usize>)> {
    db.pending_moves()
        .inspect_err(|e| warn!(error = %e, "could not read the moved files"))
        .ok()
        .filter(|(rounds, _)| !rounds.is_empty())
}

/// A scan that was cut short has moved some tracks and not others, nor are they
/// in their new albums yet: too early to follow. The next full scan ends here
/// again.
fn scan_cut_short(db: &Db) -> bool {
    !matches!(db.get_meta(crate::scan::UNFINISHED_KEY), Ok(None))
}

/// Moves of an earlier scan are still to be followed in the sidecars. The files
/// may have changed again since then, and a folder with the same names in it be
/// another: only a scan of the whole library can tell.
pub(crate) fn sidecars_are_behind(db: &Db) -> bool {
    rounds_on_record(db)
        .is_some_and(|(rounds, seen)| seen.get(SIDECARS).copied().unwrap_or(0) < rounds.len())
}

fn note_followed(db: &Db, followed: &HashMap<String, usize>) {
    if let Err(e) = db.set_moves_followed(followed) {
        warn!(error = %e, "could not note who followed the moved files");
    }
}

/// Only the sidecars, for who is about to read them ([`follow_moves`] is still
/// to come). False: they could not, the disk is away.
pub fn follow_in_sidecars(db: &Db, music_root: &Path) -> bool {
    let (rounds, mut followed) = rounds_on_record(db).unwrap_or_default();
    let seen = followed.get(SIDECARS).copied().unwrap_or(0);
    let news = rounds.get(seen..).unwrap_or_default();
    let behind = db.sidecars_behind().unwrap_or_default();
    // Albums that come from the tags can have another home without any move.
    if news.is_empty() && behind.is_empty() && !db.grouped_by_tags() {
        return true;
    }
    if scan_cut_short(db) {
        return news.is_empty();
    }
    let done = match sidecars::follow(db, music_root, &Moved::new(news), &behind) {
        Ok(Some(went)) => {
            if went.behind != behind {
                if let Err(e) = db.set_sidecars_behind(&went.behind) {
                    warn!(error = %e, "could not note which sidecars cannot be written");
                    return false;
                }
            }
            went.done
        }
        Ok(None) => false,
        Err(e) => {
            warn!(error = %e, "sidecars could not follow the moved files; will retry");
            false
        }
    };
    // Those that are behind are known, and not read.
    if news.is_empty() {
        return true;
    }
    if done {
        // After, not before: they are made to say what the catalog says, and the
        // second time finds nothing to change.
        followed.insert(SIDECARS.into(), rounds.len());
        note_followed(db, &followed);
    }
    done
}

/// Folders whose sidecars could not be written and have the names of before, with
/// what they should say: songs and album.
pub(crate) fn sidecars_to_correct(
    db: &Db,
    music_root: &Path,
) -> Result<BTreeMap<String, [serde_json::Map<String, Value>; 2]>> {
    let behind = db.sidecars_behind()?.into_iter();
    behind
        .map(|at| {
            let rows = sidecars::of_folder(db, music_root, &at)?;
            Ok((at, rows))
        })
        .collect()
}

/// The rounds an account has still to follow, for what is not yet among its
/// files: a restore brings it with the names of before its own scan.
pub(crate) fn rounds_to_follow(db: &Db, account: &str) -> Vec<MovedFiles> {
    let Some((mut rounds, followed)) = rounds_on_record(db) else {
        return Vec::new();
    };
    let seen = followed.get(account).or(followed.get(ACCOUNTS));
    rounds.split_off((*seen.unwrap_or(&0)).min(rounds.len()))
}

/// Old path → the one of now. `None`: another track is there, and that one is
/// gone.
pub(crate) fn paths_now(rounds: &[MovedFiles]) -> HashMap<&str, Option<&str>> {
    let taken = rounds.iter().flat_map(|round| &round.tracks);
    let taken = taken.filter(|t| t.taken).map(|t| (&*t.new, None));
    let moved = Moved::new(rounds);
    let lost = moved.lost.iter().map(|old| (*old, None));
    let there = moved.tracks.iter().map(|t| (t.old, Some(t.new)));
    // In this order: one whose place was taken may have moved itself.
    taken.chain(lost).chain(there).collect()
}

/// These accounts have got files that say the names of now.
pub(crate) fn note_accounts_followed<'a>(db: &Db, accounts: impl Iterator<Item = &'a String>) {
    let Some((rounds, mut followed)) = rounds_on_record(db) else {
        return;
    };
    followed.extend(accounts.map(|id| (id.clone(), rounds.len())));
    note_followed(db, &followed);
}

/// `complete`: the sidecars have followed.
fn follow_in_accounts(db: &Db, data_dir: &Path, mut complete: bool) {
    let Some((rounds, mut followed)) = rounds_on_record(db) else {
        return;
    };
    let accounts = match crate::accounts::ensure_accounts(data_dir) {
        Ok(a) => a,
        Err(e) => {
            warn!(error = %e, "accounts could not follow the moved files; will retry");
            return;
        }
    };
    let known = followed.insert(ACCOUNTS.into(), rounds.len()).unwrap_or(0);
    for account in &accounts {
        followed.entry(account.id.clone()).or_insert(known);
    }
    if known < rounds.len() {
        note_followed(db, &followed);
    }
    if scan_cut_short(db) {
        return;
    }
    let places = match db.track_places() {
        Ok(p) => p,
        Err(e) => {
            warn!(error = %e, "accounts could not follow the moved files; will retry");
            return;
        }
    };
    let catalog = Catalog::new(&places);
    for account in &accounts {
        let seen = followed[&account.id];
        if seen >= rounds.len() {
            continue;
        }
        // One account that cannot follow (its file is unreadable) does not
        // hold the others back.
        if let Err(e) = follow(data_dir, &account.id, &rounds, seen, &catalog) {
            warn!(account = %account.id, error = %e, "account could not follow the moved files; will retry");
            complete = false;
            continue;
        }
        followed.insert(account.id.clone(), rounds.len());
        note_followed(db, &followed);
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

/// `seen`: how many of the rounds are noted as followed. A hub stopped before it
/// could note them finds in each file the last one it followed.
fn follow(
    data_dir: &Path,
    account: &str,
    rounds: &[MovedFiles],
    seen: usize,
    catalog: &Catalog<'_>,
) -> Result<()> {
    let paths: Vec<Paths<'_>> = rounds.iter().map(Paths::new).collect();
    let last = rounds.last().map(|round| round.scan.clone());
    let from = |noted: &Option<String>| {
        let at = |scan: &String| rounds.iter().rposition(|round| round.scan == *scan);
        seen.max(noted.as_ref().and_then(at).map_or(0, |i| i + 1))
    };
    // The selection first: it can be refused (an unreadable file) before
    // anything is changed.
    let mut sel = crate::selection::read_library_selection(data_dir, account)?;
    let first = from(&sel.moves_followed);
    let news = Moved::new(&rounds[first..]);
    if !sel.include_all && move_in_selection(&mut sel, &paths[first..], &news, catalog) {
        sel.moves_followed.clone_from(&last);
        crate::selection::write_library_selection(data_dir, account, &sel)?;
    }
    // `fold`, not `any`: every round has its part.
    let step = |state: &mut UserStateV1| {
        let hit = paths[from(&state.moves_followed)..]
            .iter()
            .fold(false, |hit, round| move_in_state(state, round) | hit);
        if hit {
            state.moves_followed.clone_from(&last);
        }
        hit
    };
    let mut state = crate::user_state::load_user_state(data_dir, account);
    if step(&mut state) {
        // Again under the file's lock: a play may have been saved since.
        crate::user_state::update_user_state(data_dir, account, None, |s| {
            step(s);
        })?;
    }
    Ok(())
}

pub(crate) fn follow_in_selection(
    sel: &mut LibrarySelection,
    rounds: &[MovedFiles],
    catalog: &Catalog<'_>,
) -> bool {
    let paths: Vec<Paths<'_>> = rounds.iter().map(Paths::new).collect();
    !sel.include_all && move_in_selection(sel, &paths, &Moved::new(rounds), catalog)
}

pub(crate) fn follow_in_state(state: &mut UserStateV1, rounds: &[MovedFiles]) -> bool {
    // `fold`, not `any`: every round has its part.
    rounds.iter().fold(false, |hit, round| {
        move_in_state(state, &Paths::new(round)) | hit
    })
}

/// One round, for what goes by path.
pub(crate) struct Paths<'a> {
    tracks: HashMap<&'a str, &'a str>,
    /// New paths where what is kept is another track's, now gone.
    taken: HashSet<&'a str>,
    albums: HashMap<&'a str, &'a str>,
}

impl<'a> Paths<'a> {
    fn new(round: &'a MovedFiles) -> Self {
        let tracks: HashMap<&str, &str> = round.tracks.iter().map(|t| (&*t.old, &*t.new)).collect();
        let taken = round.tracks.iter().filter(|t| t.taken).map(|t| &*t.new);
        Self {
            // One that left as well takes its own along.
            taken: taken.filter(|new| !tracks.contains_key(new)).collect(),
            tracks,
            albums: round.albums.iter().map(|(a, b)| (&**a, &**b)).collect(),
        }
    }

    /// Songs of another library, old → new; `lost`: nowhere here.
    pub(crate) fn elsewhere(tracks: &'a HashMap<String, String>, lost: &'a [String]) -> Self {
        Self {
            tracks: tracks.iter().map(|(a, b)| (&**a, &**b)).collect(),
            taken: lost.iter().map(String::as_str).collect(),
            albums: HashMap::new(),
        }
    }
}

/// Move the keys of a map; `merge` joins the value already at the new path.
fn move_keys(
    map: &mut serde_json::Map<String, Value>,
    moved: &Paths<'_>,
    merge: impl Fn(Value, Value) -> Value,
) -> bool {
    let before = map.len();
    map.retain(|k, _| !moved.taken.contains(k.as_str()));
    let olds: Vec<String> = map
        .keys()
        .filter(|k| moved.tracks.contains_key(k.as_str()))
        .cloned()
        .collect();
    let changed = map.len() < before || !olds.is_empty();
    // All out first: the new path of one can be the old one of another.
    let going: Vec<(&str, Value)> = olds
        .iter()
        .filter_map(|old| Some((moved.tracks[old.as_str()], map.remove(old)?)))
        .collect();
    for (new, value) in going {
        let joined = match map.remove(new) {
            Some(there) => merge(there, value),
            None => value,
        };
        map.insert(new.to_string(), joined);
    }
    changed
}

pub(crate) fn move_in_list(list: &mut Vec<String>, moved: &Paths<'_>) -> bool {
    let concerns = |p: &str| moved.tracks.contains_key(p) || moved.taken.contains(p);
    if !list.iter().any(|p| concerns(p)) {
        return false;
    }
    let mut seen = HashSet::new();
    *list = std::mem::take(list)
        .into_iter()
        .filter(|p| !moved.taken.contains(p.as_str()))
        .map(|p| match moved.tracks.get(p.as_str()) {
            Some(new) => new.to_string(),
            None => p,
        })
        .filter(|p| seen.insert(p.clone()))
        .collect();
    true
}

/// A queue and its cursors without the tracks whose path is another's now. The
/// positions after them move up.
fn drop_from_queue(
    settings: &mut serde_json::Map<String, Value>,
    queue: &str,
    cursor: Option<&str>,
    taken: &HashSet<&str>,
) -> bool {
    let Some(Value::Array(paths)) = settings.get_mut(queue).and_then(|q| q.get_mut("relPaths"))
    else {
        return false;
    };
    let is_gone = |p: &Value| p.as_str().is_some_and(|p| taken.contains(p));
    let gone: Vec<usize> = (0..paths.len()).filter(|&i| is_gone(&paths[i])).collect();
    if gone.is_empty() {
        return false;
    }
    paths.retain(|p| !is_gone(p));
    for holder in [Some(queue), cursor].into_iter().flatten() {
        for key in ["index", "currentIndex"] {
            let Some(at) = settings.get_mut(holder).and_then(|h| h.get_mut(key)) else {
                continue;
            };
            if let Some(n) = at.as_u64() {
                *at = (n - gone.iter().filter(|&&i| (i as u64) < n).count() as u64).into();
            }
        }
    }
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
fn move_in_plectr(store: &mut Value, moved: &Paths<'_>) -> bool {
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

pub(crate) fn move_in_state(state: &mut UserStateV1, moved: &Paths<'_>) -> bool {
    let plays = move_keys(&mut state.play_counts, moved, |a, b| {
        Value::from(a.as_u64().unwrap_or(0) + b.as_u64().unwrap_or(0))
    });
    let moods = move_keys(&mut state.track_moods, moved, |there, _| there);
    let recent = move_in_list(&mut state.recent_rel_paths, moved);
    let excluded = move_in_list(&mut state.excluded_rel_paths, moved);
    let queue = drop_from_queue(
        &mut state.settings,
        "queue",
        Some("queueCursor"),
        &moved.taken,
    ) | drop_from_queue(&mut state.settings, "legacyQueue", None, &moved.taken);
    let settings = state.settings.values_mut().fold(false, |hit, v| {
        move_in_value(v, &moved.tracks) | move_in_value(v, &moved.albums) | hit
    });
    let records = state
        .settings
        .get_mut("plectr")
        .is_some_and(|store| move_in_plectr(store, moved));
    plays | moods | recent | excluded | queue | settings | records
}

/// Albums and artists of the catalog after the scan, with their tracks.
pub(crate) struct Catalog<'a> {
    at: HashMap<&'a str, &'a Place>,
    albums: HashMap<&'a str, Vec<&'a str>>,
    artists: HashMap<&'a str, Vec<&'a str>>,
}

impl<'a> Catalog<'a> {
    pub(crate) fn new(places: &'a [(String, Place)]) -> Self {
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
fn move_in_selection(
    sel: &mut LibrarySelection,
    rounds: &[Paths<'_>],
    moved: &Moved<'_>,
    catalog: &Catalog<'_>,
) -> bool {
    let mut changed = rounds.iter().fold(false, |hit, round| {
        move_in_list(&mut sel.tracks, round) | hit
    });
    let old_albums: HashSet<String> = sel.albums.iter().cloned().collect();
    let old_artists: HashSet<String> = sel.artists.iter().cloned().collect();
    // new path → where it was
    let arrived: HashMap<&str, &Place> = moved.tracks.iter().map(|t| (t.new, t.from)).collect();
    // Shown until now by an album or an artist that is chosen.
    let shown: HashMap<&str, &Place> = arrived
        .iter()
        .filter(|(_, from)| old_albums.contains(&from.album) || old_artists.contains(&from.artist))
        .map(|(new, from)| (*new, *from))
        .collect();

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
    // One that is not in the catalog is kept, unless it is known to have moved:
    // its files may come back.
    sel.albums.retain(|key| {
        let key = key.as_str();
        let left = moved.albums.contains_key(key)
            || ((from_albums.contains(key) || catalog.albums.contains_key(key))
                && is_free(key, |p| p.album.as_str(), &catalog.albums));
        !left
    });
    let mut left_artists = Vec::new();
    sel.artists.retain(|name| {
        let left = (from_artists.contains(name.as_str())
            || catalog.artists.contains_key(name.as_str()))
            && is_free(name, |p| p.artist.as_str(), &catalog.artists);
        if left {
            left_artists.push(name.clone());
        }
        !left
    });
    changed |= before != (sel.albums.len(), sel.artists.len());
    show_where_they_are(sel, &shown, &left_artists, catalog) || changed
}

/// The rest of `shown` (path → where it was), song by song or by the names that hold
/// nothing else. `left_artists`: chosen ones whose songs are under another name.
fn show_where_they_are(
    sel: &mut LibrarySelection,
    shown: &HashMap<&str, &Place>,
    left_artists: &[String],
    catalog: &Catalog<'_>,
) -> bool {
    let had = sel.artists.len();
    for name in left_artists {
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
    let changed = had < sel.artists.len() || !more_albums.is_empty() || !more_tracks.is_empty();
    sel.albums.extend(more_albums);
    sel.tracks.extend(more_tracks);
    changed
}

/// A song of an album or artist chosen in another library.
pub(crate) struct ChosenSong<'a> {
    /// Its path there.
    pub rel: &'a str,
    pub from: &'a Place,
    /// Its path here.
    pub here: Option<String>,
}

/// What an account chose in another library, in this one: the songs of the albums and
/// artists it chose, wherever they are. A name stays when one of them is under it here,
/// or while some are missing; not when it is another album's or artist's here.
/// `may_be_part_of`: the songs that are missing, those of here under the name, and
/// whether others are here under another name.
pub(crate) fn choose_again(
    sel: &mut LibrarySelection,
    songs: &[ChosenSong<'_>],
    catalog: &Catalog<'_>,
    may_be_part_of: impl Fn(&[&str], &[&str], bool) -> bool,
) {
    let shown: HashMap<&str, &Place> = songs
        .iter()
        .filter_map(|song| Some((song.here.as_deref()?, song.from)))
        .collect();
    let has_some = |name: &str, of: fn(&Place) -> &str, tracks: &[&str]| {
        let is_from = |t: &&str| shown.get(t).is_some_and(|from| of(from) == name);
        tracks.iter().any(is_from)
    };
    // Its songs that are not here, and whether others are.
    let missing = |name: &str, of: fn(&Place) -> &str| {
        let its = songs.iter().filter(|song| of(song.from) == name);
        let (here, missing): (Vec<_>, Vec<_>) = its.partition(|song| song.here.is_some());
        let missing: Vec<&str> = missing.iter().map(|song| song.rel).collect();
        (missing, !here.is_empty())
    };
    let nothing = Vec::new();
    sel.albums.retain(|key| {
        let here = catalog.albums.get(key.as_str()).unwrap_or(&nothing);
        let (missing, left) = missing(key, |p| &p.album);
        (missing.is_empty() && !left)
            || has_some(key, |p| &p.album, here)
            || (!missing.is_empty() && (here.is_empty() || may_be_part_of(&missing, here, left)))
    });
    let mut left_artists = Vec::new();
    sel.artists.retain(|name| {
        let here = catalog.artists.get(name.as_str()).unwrap_or(&nothing);
        let (missing, left) = missing(name, |p| &p.artist);
        if (missing.is_empty() && !left) || has_some(name, |p| &p.artist, here) {
            return true;
        }
        left_artists.push(name.clone());
        // Songs of an artist are in the albums of others too.
        !missing.is_empty() && (here.is_empty() || may_be_part_of(&missing, here, false))
    });
    show_where_they_are(sel, &shown, &left_artists, catalog);
}

/// `tracks` (old → new) come from a library in other folders, which says no
/// more of a song than its path: `Artist/Album/…`.
pub(crate) fn relocate_selection(
    sel: &mut LibrarySelection,
    tracks: &HashMap<String, String>,
    places: &[(String, Place)],
) -> bool {
    let round = MovedFiles {
        tracks: tracks
            .iter()
            .map(|(old, new)| MovedTrack {
                old: old.clone(),
                new: new.clone(),
                from: Place::by_path(old),
                taken: false,
            })
            .collect(),
        ..Default::default()
    };
    follow_in_selection(sel, &[round], &Catalog::new(places))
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
    fn signs_that_two_songs_are_one() {
        let old = SongId {
            number: Some(3),
            ..song("A/B/03 - Duna.mp3", "La mia duna", 1, "A")
        };
        let hit = |s: SongId| old.shares_a_sign(&s);
        assert!(hit(song("A/B/07 Düna.flac", "x", 1, "A")), "the file name");
        assert!(hit(song("A/B/7.mp3", "La mia duna (live)", 1, "A")));
        assert!(!hit(song("A/B/7.mp3", "Mia", 1, "A")));
        assert!(!hit(song("A/B/7.mp3", "Another", 1, "A")));
        let third = SongId {
            number: Some(3),
            ..song("A/B/x.mp3", "Another", 1, "A")
        };
        assert!(hit(third));
        let nameless = song("A/B/1.mp3", "1", 1, "A");
        assert!(!nameless.shares_a_sign(&song("A/B/2.mp3", "2", 1, "A")));
        assert!(nameless.shares_a_sign(&song("A/C/1.mp3", "2", 1, "A")));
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
                    taken: false,
                })
                .collect(),
            albums: pairs(albums),
            ..Default::default()
        }
    }

    #[test]
    fn rounds_in_a_row_lead_to_the_last_place() {
        let rounds = [
            round(&[("a/1", "b/1"), ("x/1", "y/1")], &[]),
            round(&[("b/1", "c/1"), ("y/1", "x/1")], &[]),
        ];
        let end = Moved::new(&rounds);
        let trips: Vec<_> = end.tracks.iter().map(|t| (t.old, t.new)).collect();
        assert_eq!(trips, [("a/1", "c/1"), ("x/1", "x/1")]);
        assert_eq!(end.tracks[0].from.album, "a");

        // The name of a file that is gone, taken later.
        let rounds = [
            round(&[("a/1", "b/1")], &[]),
            round(&[("n/1", "b/1")], &[]),
            round(&[("b/1", "c/1")], &[]),
        ];
        let end = Moved::new(&rounds);
        let trips: Vec<_> = end.tracks.iter().map(|t| (t.old, t.new)).collect();
        assert_eq!(trips, [("n/1", "c/1")]);
        assert_eq!(end.lost, ["a/1"]);
    }

    /// Folders of the round that got another name.
    fn renamed(tracks: &[(&str, &str)], gone: &[&str], kept: &[&str]) -> Vec<(String, String)> {
        renamed_folders(
            &round(tracks, &[]),
            &gone.iter().copied().collect(),
            &kept.iter().copied().collect(),
        )
    }

    #[test]
    fn a_folder_is_renamed_when_all_there_was_is_elsewhere() {
        let one = [("x/a/1", "x/b/1")];
        assert_eq!(renamed(&one, &["x/a"], &[]), pairs(&[("x/a", "x/b")]));
        assert_eq!(renamed(&one, &[], &[]), [], "still there: moved one by one");
        assert_eq!(renamed(&one, &["x/a"], &["x/b"]), [], "into another album");

        let swap = [("x/a/1", "x/b/1"), ("x/b/1", "x/a/1")];
        let both = pairs(&[("x/b", "x/a"), ("x/a", "x/b")]);
        assert_eq!(renamed(&swap, &[], &[]), both);
        assert_eq!(renamed(&swap, &[], &["x/a"]), [], "a file stayed");

        // Two put together: the sidecar of one can be there, not of both.
        let join = [("x/a/1", "x/c/1"), ("x/b/1", "x/c/2"), ("x/b/2", "x/c/3")];
        assert_eq!(
            renamed(&join, &["x/a", "x/b"], &[]),
            pairs(&[("x/b", "x/c")])
        );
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
            assert!(move_in_state(&mut state, &Paths::new(&rounds[0])));
            assert_eq!(json!(state.play_counts), want);
        }
    }

    #[test]
    fn everything_an_account_keeps_by_path_follows() {
        let round = round(&[("A/B/1.mp3", "A/C/1.mp3")], &[("A/B", "A/C")]);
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
        assert!(move_in_state(&mut state, &Paths::new(&round)));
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

    #[test]
    fn what_was_kept_of_a_file_that_is_gone_does_not_pass_to_the_next() {
        let mut round = round(&[("A/2", "A/1")], &[]);
        round.tracks[0].taken = true;
        let mut state = UserStateV1::default();
        for (path, n) in [("A/1", 7), ("A/2", 2)] {
            state.play_counts.insert(path.into(), json!(n));
        }
        state.track_moods.insert("A/1".into(), json!(["calm"]));
        state.recent_rel_paths = vec!["A/1".into(), "A/3".into()];
        state.excluded_rel_paths = vec!["A/1".into()];
        let queue =
            json!({ "relPaths": ["A/1", "A/3", "A/1", "A/2"], "index": 3, "relPath": "A/2" });
        state.settings.insert("queue".into(), queue);
        let cursor = json!({ "index": 1, "relPath": "A/3" });
        state.settings.insert("queueCursor".into(), cursor);
        let plectr = json!({ "bests": { "A/1": best(9, 0.9, 1) }, "byDifficulty": {
            "A/1": { "easy": best(9, 0.9, 1) }, "A/2": { "easy": best(1, 0.1, 1) },
        }});
        state.settings.insert("plectr".into(), plectr);

        assert!(move_in_state(&mut state, &Paths::new(&round)));
        assert_eq!(json!(state.play_counts), json!({ "A/1": 2 }));
        assert!(state.track_moods.is_empty());
        assert_eq!(state.recent_rel_paths, ["A/3"]);
        assert!(state.excluded_rel_paths.is_empty());
        assert_eq!(
            state.settings["queue"],
            json!({ "relPaths": ["A/3", "A/1"], "index": 1, "relPath": "A/1" })
        );
        assert_eq!(
            state.settings["queueCursor"],
            json!({ "index": 0, "relPath": "A/3" })
        );
        assert_eq!(
            state.settings["plectr"],
            json!({ "bests": {}, "byDifficulty": { "A/1": { "easy": best(1, 0.1, 1) } } })
        );
    }

    /// `[score, accuracy, day]` of a Plectr record.
    fn best(score: i64, accuracy: f64, day: u8) -> Value {
        let at = format!("2026-01-{day:02}T00:00:00.000Z");
        json!({ "score": score, "accuracy": accuracy, "hits": 1, "updatedAt": at })
    }

    fn move_records(plectr: Value) -> Value {
        let round = MovedFiles {
            tracks: vec![MovedTrack {
                old: "old".into(),
                new: "new".into(),
                from: Place::default(),
                taken: false,
            }],
            ..Default::default()
        };
        let mut state = UserStateV1::default();
        state.settings.insert("plectr".into(), plectr);
        assert!(move_in_state(&mut state, &Paths::new(&round)));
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
        let paths: Vec<Paths<'_>> = rounds.iter().map(Paths::new).collect();
        move_in_selection(
            &mut sel,
            &paths,
            &Moved::new(rounds),
            &Catalog::new(&places),
        );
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

        // The chosen one was deleted, and another one has its name.
        let reused = [round(
            &[("A/Grown/1", "A/Kids/1")],
            &[("A/Grown", "A/Kids")],
        )];
        let sel = selected(&[], &["A/Kids"], &reused, &["A/Kids/1"]);
        assert!(sel.albums.is_empty() && sel.tracks.is_empty(), "{sel:?}");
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
