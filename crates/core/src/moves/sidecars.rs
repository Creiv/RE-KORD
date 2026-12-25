//! The sidecars in the music folders after files have moved.
//!
//! The catalog has what was typed for every track, and is right: its rows moved
//! with the files. A sidecar goes by file name, and where its rows are now depends
//! on how the files were moved (the folder with all in it, one by one, over
//! another folder's). So a row is looked for where it should be and taken only if
//! it says what the catalog says; otherwise it is written again from there. Doing
//! it twice changes nothing.

use super::{folder_of, homes, Moved};
use crate::backup::{curated_album_from_sidecar, curated_track_from_sidecar};
use crate::db::{field, Curated, Db, FieldValues};
use crate::metadata::audio_files;
use crate::metadata::sidecar::{self, FIELDS};
use anyhow::Result;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use tracing::warn;

pub(super) type Row = Map<String, Value>;

/// A folder and a name in it.
type Spot<'a> = (&'a str, &'a str);

/// What happened to the files of one folder.
#[derive(Default)]
pub(super) struct Folder<'a> {
    /// Files that moved here, and where their rows may be: where all that was in
    /// their folder is now, and in the folder they were in. Two that trade all of
    /// their files one by one look like two that trade their names.
    arrived: BTreeMap<&'a str, [Spot<'a>; 2]>,
    /// Names of files that are not here any more.
    left: BTreeSet<&'a str>,
    /// Other folders that files came here from, by the name they had and by
    /// the one they have: their sidecar may have come along, and have taken the
    /// place of the one that was here.
    sources: BTreeSet<&'a str>,
    /// Files went from here to another folder, or the other way round: the
    /// rows of those that stayed are looked at too.
    mixed: bool,
    /// Files came from a folder that is not this one under its old name.
    joined: bool,
}

fn split(rel: &str) -> Spot<'_> {
    rel.rsplit_once('/').unwrap_or(("", rel))
}

/// How it went.
pub(super) struct Followed {
    /// False: try again later, something could not be written.
    pub done: bool,
    /// Folders that cannot be written or are away, with rows under the names of
    /// before: not to be read by name.
    pub behind: BTreeSet<String>,
}

impl Followed {
    pub(super) fn note(&mut self, root: &Path, dir: &Path, result: Result<()>) -> bool {
        let Err(e) = result else { return true };
        warn!(folder = %dir.display(), error = %e, "a sidecar could not follow the moved files");
        let io = e.downcast_ref::<std::io::Error>();
        if io.is_some_and(crate::metadata::error::is_read_only) {
            let rel = dir.strip_prefix(root).unwrap_or(dir);
            self.behind.insert(rel.to_string_lossy().replace('\\', "/"));
        } else {
            self.done = false;
        }
        false
    }
}

/// `behind`: the folders of [`Followed::behind`] so far. `None`: not now, the disk is
/// away.
pub(super) fn follow(
    db: &Db,
    root: &Path,
    moved: &Moved<'_>,
    behind: &BTreeSet<String>,
) -> Result<Option<Followed>> {
    if !root.is_dir() {
        return Ok(None);
    }
    let mut folders: BTreeMap<&str, Folder<'_>> = BTreeMap::new();
    // Names of the files that left each folder.
    let mut had: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let lost = moved.lost.iter().copied();
    for old in moved.tracks.iter().map(|t| t.old).chain(lost) {
        let (from, name) = split(old);
        had.entry(from).or_default().insert(name);
        let now = folders.entry(moved.place(from)).or_default();
        now.left.insert(name);
    }
    for t in &moved.tracks {
        let ((from, old), (to, new)) = (split(t.old), split(t.new));
        let at = moved.place(from);
        let here = folders.entry(to).or_default();
        here.arrived.insert(new, [(at, old), (from, old)]);
        if from != to {
            here.sources.extend([from, at].iter().filter(|s| **s != to));
            here.joined |= at != to;
            for folder in [from, at, to] {
                folders.entry(folder).or_default().mixed = true;
            }
        }
    }
    let behind_too = behind.iter().map(String::as_str);
    for stop in moved.stops.iter().copied().chain(behind_too) {
        let folder = folders.entry(stop).or_default();
        (folder.mixed, folder.joined) = (true, true);
    }
    if is_away(db, root, &folders)? {
        return Ok(None);
    }

    // The rows that change folder are read before anything is written.
    let mut wanted: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (to, folder) in &folders {
        let spots = folder.arrived.values().flatten();
        for (from, old) in spots.filter(|(from, _)| from != to) {
            wanted.entry(from).or_default().push(old);
        }
    }
    let mut away: HashMap<Spot<'_>, Value> = HashMap::new();
    for (from, names) in wanted {
        let rows = sidecar::read_object(&sidecar::track_read_path(&root.join(from)));
        let taken = names.iter().filter_map(|&old| {
            let row = rows.get(old)?;
            Some(((from, old), row.clone()))
        });
        away.extend(taken);
    }
    let mut out = Followed {
        done: true,
        behind: BTreeSet::new(),
    };
    let went = match behind.is_empty() {
        true => HashMap::new(),
        false => db.moved_lately()?,
    };
    // Where files arrived first: stopped in between, a row is there twice.
    let (arrivals, others): (Vec<_>, Vec<_>) = folders
        .iter()
        .partition(|(_, folder)| !folder.arrived.is_empty());
    for (&at, folder) in arrivals.into_iter().chain(others) {
        let dir = root.join(at);
        // The disk of this one is away, or all has gone elsewhere again: what is
        // there next has to wait for the catalog.
        let waits = !folder.arrived.is_empty() || behind.contains(at);
        if waits && is_bare(&dir) {
            out.behind.insert(at.to_string());
            continue;
        }
        if !dir.is_dir() {
            continue;
        }
        let only_behind =
            behind.contains(at) && folder.arrived.is_empty() && folder.left.is_empty();
        let mut forgotten = false;
        let result = sidecar::mutate_tracks(&dir, |rows| {
            // Not before: what is typed meanwhile waits for this file.
            let known = db.curated_tracks_in(at)?;
            // The songs were away for a scan, and the catalog has them as new: these
            // rows are all there is of what was typed, but for those of files that went
            // elsewhere with it.
            forgotten = only_behind
                && !known.is_empty()
                && known.values().all(|track| track.user | track.edited == 0)
                && rows
                    .iter()
                    .any(|(name, row)| is_typed(row, name) && !has_followed(db, &went, at, name));
            if forgotten {
                return Ok((false, ()));
            }
            let mut now = folder.rows(at, rows, &known, &away);
            // A row of nobody may have come with the files, and be of one
            // that went elsewhere (now or before) or stayed where they were:
            // it does not wait for the next file with that name.
            let of_others = |name: &str| {
                let left = |from: &str| had.get(from).is_some_and(|names| names.contains(name));
                folder.joined || left(at) || folder.sources.iter().any(|from| left(from))
            };
            now.retain(|name, _| known.contains_key(name) || !of_others(name));
            if now.keys().any(|name| !known.contains_key(name)) {
                for from in &folder.sources {
                    let there = db.curated_tracks_in(from)?;
                    now.retain(|name, _| known.contains_key(name) || !there.contains_key(name));
                }
            }
            let changed = now != *rows;
            *rows = now;
            Ok((changed, ()))
        });
        out.note(root, &dir, result);
        if forgotten {
            out.behind.insert(at.to_string());
        }
    }
    if db.grouped_by_tags() {
        homes::settle(db, root, moved, &folders, behind, &mut out)?;
    } else {
        follow_albums(db, root, moved, &folders, &mut out)?;
    }
    Ok(Some(out))
}

/// Neither music nor a sidecar: the place of a folder that is somewhere else.
fn is_bare(dir: &Path) -> bool {
    let sidecars = [sidecar::track_read_path(dir), sidecar::album_read_path(dir)];
    !sidecars.iter().any(|path| path.is_file()) && audio_files(dir).is_empty()
}

/// None of the files is where the catalog has them: an empty mount point.
fn is_away(db: &Db, root: &Path, folders: &BTreeMap<&str, Folder<'_>>) -> Result<bool> {
    let mut arrived = folders
        .iter()
        .flat_map(|(at, folder)| folder.arrived.keys().map(move |name| (*at, *name)));
    if arrived.any(|(at, name)| root.join(at).join(name).is_file()) {
        return Ok(false);
    }
    for (at, folder) in folders {
        let known = db.curated_tracks_in(at)?;
        if folder.arrived.keys().any(|name| known.contains_key(*name)) {
            return Ok(true);
        }
    }
    Ok(false)
}

impl<'a> Folder<'a> {
    /// The rows this folder should have, given those it has.
    fn rows(
        &self,
        at: &str,
        there: &Row,
        known: &HashMap<String, Curated>,
        away: &HashMap<Spot<'a>, Value>,
    ) -> Row {
        let mut rows = there.clone();
        for name in &self.left {
            rows.remove(*name);
        }
        for (name, track) in known {
            let name = name.as_str();
            let row_at = |(from, old): Spot<'a>| match from == at {
                true => there.get(old),
                false => away.get(&(from, old)),
            };
            let row = match self.arrived.get(name) {
                Some(&[spot, before]) => {
                    let row = track_row(row_at(spot), spot.1, name, track);
                    let known = row_at(before).filter(|_| spot != before && row.is_none());
                    row.or_else(|| known.and_then(|row| track_row(Some(row), spot.1, name, track)))
                }
                // A file that came after.
                None if self.left.contains(name) => track_row(None, name, name, track),
                // One that was here all along.
                None if self.mixed => track_row(there.get(name), name, name, track),
                None => continue,
            };
            match row {
                Some(row) => rows.insert(name.to_string(), Value::Object(row)),
                None => rows.remove(name),
            };
        }
        rows
    }
}

/// `row`: where the track's should be, under the name `was`.
fn track_row(row: Option<&Value>, was: &str, name: &str, track: &Curated) -> Option<Row> {
    let Some(row) = row.and_then(Value::as_object) else {
        return from_catalog(track);
    };
    let mut row = row.clone();
    if was != name {
        forget_name_as_title(&mut row, stem(was));
    }
    // Every save of an editor up to 5.4 made the file's own words typed ones.
    if track.user & field::LYRICS == 0 && sidecar::row_user_edited(&json!(row), "lyrics") {
        sidecar::unmark_user_edited(&mut row, "lyrics");
        row.remove("lyrics");
    }
    let says = curated_track_from_sidecar(&json!(row), name).unwrap_or_default();
    let all = !field::LYRICS;
    if !agrees(
        &says.values(),
        says.user_mask,
        says.removed_mask,
        track,
        all,
    ) {
        return from_catalog(track);
    }
    complete(&mut row, says.user_mask | says.removed_mask, track);
    Some(row)
}

/// `row`, which comes from a backup, with what was typed here that it does not say.
/// `None`: there is nothing to say.
pub(crate) fn with_what_is_typed(row: Option<Value>, name: &str, known: &Curated) -> Option<Value> {
    if known.user == 0 {
        return row;
    }
    let Some(Value::Object(mut row)) = row else {
        return from_catalog(known).map(Value::Object);
    };
    let says = curated_track_from_sidecar(&json!(row), name).unwrap_or_default();
    complete(&mut row, says.user_mask | says.removed_mask, known);
    Some(Value::Object(row))
}

/// The same for an album.
pub(crate) fn album_with_what_is_typed(row: Value, key: &str, known: &Curated) -> Value {
    let Value::Object(mut row) = row else {
        return row;
    };
    if known.user != 0 {
        let says = curated_album_from_sidecar(&json!(row), key).unwrap_or_default();
        complete(&mut row, says.user_mask | says.removed_mask, known);
    }
    Value::Object(row)
}

fn is_typed(row: &Value, name: &str) -> bool {
    curated_track_from_sidecar(row, name).is_some_and(|row| row.user_mask | row.removed_mask != 0)
}

/// Is what was typed for the file that was `name` in `at` with it in another folder?
fn has_followed(db: &Db, went: &HashMap<String, String>, at: &str, name: &str) -> bool {
    let old = format!("{at}/{name}");
    let Some((to, now)) = went.get(old.trim_start_matches('/')).map(|new| split(new)) else {
        return false;
    };
    let there = || db.curated_tracks_in(to).unwrap_or_default();
    to != at && there().get(now).is_some_and(|track| track.user != 0)
}

fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

/// The name of the file or folder is no title: neither is the one it had.
pub(super) fn forget_name_as_title(row: &mut Row, was: &str) {
    if row.get("title").and_then(Value::as_str).map(str::trim) == Some(was.trim()) {
        sidecar::unmark_user_edited(row, "title");
        row.remove("title");
    }
}

/// Is this what the catalog has? All that is typed or emptied must be there.
/// What was only found, of the fields in `found`, must not be another.
pub(super) fn agrees(
    says: &FieldValues,
    user: i64,
    removed: i64,
    known: &Curated,
    found: i64,
) -> bool {
    says.iter().all(|(bit, value)| {
        let bit = *bit;
        let there = known.values.iter().find(|(b, _)| *b == bit);
        let there = there.map_or(&Value::Null, |(_, value)| value);
        let same = match (there, value) {
            // A full date is kept over the year alone.
            (Value::String(date), Value::String(year)) if bit == field::RELEASE_DATE => {
                date.starts_with(year.as_str())
            }
            _ => there == value,
        };
        if removed & bit != 0 {
            // No title is ever empty.
            bit == field::TITLE || (known.user & bit != 0 && there.is_null())
        } else if value.is_null() {
            true
        } else if user & bit != 0 {
            (known.user | known.edited) & bit != 0 && same
        } else {
            found & bit == 0 || known.embedded & bit != 0 || same
        }
    })
}

/// What a person typed or emptied and the row does not have (`in_row`), and what was
/// found for it since: the row may be one that was left behind.
pub(super) fn complete(row: &mut Row, in_row: i64, known: &Curated) {
    for (key, bit) in FIELDS {
        if in_row & bit != 0 {
            continue;
        }
        let value = known.values.iter().find(|(b, _)| *b == bit);
        if known.user & bit == 0 {
            // A title may have been the name of the file.
            let found = known.edited & bit != 0 && bit != field::TITLE && !row.contains_key(key);
            // All that such a row holds is typed.
            let found = found && row.get("userEdited") != Some(&json!(true));
            if let Some((_, value)) = value.filter(|(_, v)| found && !v.is_null()) {
                // So is what a legacy one holds, until it says which.
                sidecar::mark_user_edited(row, &[]);
                row.insert(key.to_string(), value.clone());
            }
            continue;
        }
        match value {
            Some((_, value)) if !value.is_null() => {
                sidecar::mark_user_edited(row, &[key]);
                row.insert(key.to_string(), value.clone());
            }
            Some(_) => sidecar::mark_emptied(row, key),
            None => {}
        }
    }
}

/// A row that says what the catalog has besides the tags.
pub(super) fn from_catalog(known: &Curated) -> Option<Row> {
    let mut row = Row::new();
    for (key, bit) in FIELDS {
        let value = known.values.iter().find(|(b, _)| *b == bit);
        if let Some((_, value)) = value.filter(|(_, v)| known.edited & bit != 0 && !v.is_null()) {
            row.insert(key.to_string(), value.clone());
        }
    }
    complete(&mut row, 0, known);
    if row.is_empty() {
        return None;
    }
    // Even if empty: without a list the row could pass for a legacy one.
    row.entry("userEdited").or_insert(json!([]));
    for (key, value) in [("source", &known.source), ("url", &known.url)] {
        if let Some(value) = value {
            row.insert(key.into(), json!(value));
        }
    }
    Some(row)
}

/// `kord-albuminfo.json` after the album: from where it was, or one that is in
/// the new folder already and says the same.
fn follow_albums(
    db: &Db,
    root: &Path,
    moved: &Moved<'_>,
    folders: &BTreeMap<&str, Folder<'_>>,
    out: &mut Followed,
) -> Result<()> {
    // Folder of an album → where its file may be.
    let mut files: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut look = |old, new| {
        files.entry(new).or_insert_with(|| {
            let at = moved.place(old);
            if at == new {
                vec![new]
            } else {
                vec![at, new]
            }
        });
    };
    for (&old, &new) in &moved.albums {
        look(old, new);
    }
    // Others stay, but another album's file came over theirs, or theirs went
    // with a folder that has another name.
    for mut dir in folders.keys().copied() {
        while dir.contains('/') {
            look(dir, dir);
            dir = folder_of(dir);
        }
    }
    // Where it was is no longer the place of it.
    let left: BTreeSet<&str> = files
        .iter()
        .flat_map(|(at, places)| places.iter().filter(move |place| *place != at))
        .copied()
        .collect();
    for at in &left {
        files.entry(at).or_default();
    }
    let read = |folder: &str| sidecar::read_object(&sidecar::album_read_path(&root.join(folder)));
    let found: HashMap<&str, Value> = files
        .values()
        .flatten()
        .map(|&folder| (folder, read(folder)))
        .collect();
    // Those that are only left come last.
    let (arrivals, others): (Vec<_>, Vec<_>) =
        files.iter().partition(|(_, places)| !places.is_empty());
    for (&folder, places) in arrivals.into_iter().chain(others) {
        let dir = root.join(folder);
        // Nor where the rows of the songs are to stay as they are.
        if !dir.is_dir() || out.behind.contains(folder) {
            continue;
        }
        let row = match db.curated_album(folder)? {
            Some(album) => {
                let rows = places
                    .iter()
                    .filter_map(|&at| Some((at, found[at].as_object()?)));
                album_row(rows, folder, &album)
            }
            // Its tracks are another album's now, or there are none.
            None if left.contains(folder) => None,
            None => continue,
        };
        out.note(root, &dir, put_album(&dir, row));
    }
    Ok(())
}

/// What the sidecars of a folder in [`Followed::behind`] should say: songs, album.
pub(super) fn of_folder(db: &Db, root: &Path, at: &str) -> Result<[Row; 2]> {
    let dir = root.join(at);
    let there = |path: PathBuf| sidecar::read_object(&path).as_object().cloned();
    let songs = there(sidecar::track_read_path(&dir)).unwrap_or_default();
    let album = there(sidecar::album_read_path(&dir)).unwrap_or_default();
    let known = db.curated_tracks_in(at)?;
    let folder = Folder {
        mixed: true,
        ..Default::default()
    };
    let mut now = folder.rows(at, &songs, &known, &HashMap::new());
    now.retain(|name, _| known.contains_key(name));
    // By tags the file is of the album that has the folder for itself.
    let key = match db.grouped_by_tags() {
        true => db.album_alone_in(at)?,
        false => Some(at.to_string()),
    };
    let key = key.unwrap_or_default();
    let album = match db.curated_album(&key)? {
        Some(known) => album_row([(key.as_str(), &album)].into_iter(), &key, &known),
        None => None,
    };
    Ok([now, album.unwrap_or_default()])
}

fn album_row<'a>(
    rows: impl Iterator<Item = (&'a str, &'a Row)>,
    folder: &str,
    album: &Curated,
) -> Option<Row> {
    for (at, row) in rows.filter(|(_, row)| !row.is_empty()) {
        let mut row = row.clone();
        if at != folder {
            forget_name_as_title(&mut row, at.rsplit('/').next().unwrap_or(at));
        }
        let says = curated_album_from_sidecar(&json!(row), folder).unwrap_or_default();
        if agrees(
            &says.values(),
            says.user_mask,
            says.removed_mask,
            album,
            field::TITLE,
        ) {
            complete(&mut row, says.user_mask | says.removed_mask, album);
            return Some(row);
        }
    }
    from_catalog(album)
}

pub(super) fn put_album(dir: &Path, row: Option<Row>) -> Result<()> {
    let path = dir.join(sidecar::FILE_ALBUM);
    let row = match row {
        Some(row) => row,
        // The legacy file would be read in its place.
        None if dir.join(sidecar::FILE_ALBUM_WPP).is_file() => Row::new(),
        None if path.is_file() => {
            return sidecar::with_lock(&path, || Ok(std::fs::remove_file(&path)?));
        }
        None => return Ok(()),
    };
    sidecar::mutate_album(dir, |there| {
        let changed = *there != row;
        *there = row;
        Ok((changed, ()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A track with a typed title and an emptied genre, a fetched date and a
    /// number from the tags.
    fn track() -> Curated {
        Curated {
            values: vec![
                (field::TITLE, json!("Typed")),
                (field::RELEASE_DATE, json!("1994-08-01")),
                (field::GENRE, Value::Null),
                (field::TRACK_NUMBER, json!(3)),
                (field::LYRICS, json!("la la")),
            ],
            edited: field::TITLE | field::RELEASE_DATE | field::GENRE,
            user: field::TITLE | field::GENRE,
            embedded: field::TRACK_NUMBER | field::LYRICS,
            source: Some("manual".into()),
            url: None,
        }
    }

    fn row(row: Value) -> Value {
        json!(track_row(Some(&row), "03.mp3", "02.mp3", &track()).unwrap())
    }

    #[test]
    fn a_row_that_says_what_the_catalog_says_is_kept_as_it_is() {
        let ours = json!({
            "title": "Typed", "genre": null, "releaseDate": "1994", "trackNumber": 7,
            "userEdited": ["title", "genre"], "fetchedAt": "2026-01-01", "source": "deezer",
        });
        assert_eq!(row(ours.clone()), ours);
    }

    #[test]
    fn what_was_typed_and_is_missing_is_added() {
        let found = json!({ "releaseDate": "1994-08-01", "source": "deezer", "userEdited": [] });
        assert_eq!(
            row(found),
            json!({
                "releaseDate": "1994-08-01", "source": "deezer",
                "title": "Typed", "genre": null, "userEdited": ["title", "genre"],
            })
        );
    }

    #[test]
    fn a_row_of_another_track_is_written_again() {
        let ours = json!({
            "title": "Typed", "releaseDate": "1994-08-01", "genre": null,
            "userEdited": ["title", "genre"], "source": "manual",
        });
        for other in [
            json!({ "title": "Another", "userEdited": ["title"] }),
            json!({ "title": "Typed", "genre": "Jazz", "userEdited": ["title", "genre"] }),
            json!({ "title": "Typed", "releaseDate": null, "userEdited": ["title", "releaseDate"] }),
            json!({ "title": "Found for another", "source": "deezer" }),
            json!({ "releaseDate": "2001", "source": "deezer" }),
        ] {
            assert_eq!(row(other.clone()), ours, "{other}");
        }
    }

    /// The editors up to 5.4 sent the words of the file back with every save.
    #[test]
    fn an_old_copy_of_the_words_is_dropped() {
        let old = json!({ "title": "Typed", "genre": null, "lyrics": "la",
            "userEdited": ["title", "genre", "lyrics"] });
        let kept = json!({ "title": "Typed", "genre": null, "releaseDate": "1994-08-01",
            "userEdited": ["title", "genre"] });
        assert_eq!(row(old), kept);
    }

    /// The row was left in a folder before the date was found.
    #[test]
    fn what_was_found_since_is_added() {
        let old = json!({ "title": "Typed", "genre": null, "source": "manual",
            "userEdited": ["title", "genre"] });
        let mut now = old.clone();
        now["releaseDate"] = json!("1994-08-01");
        assert_eq!(row(old), now);
    }

    #[test]
    fn nothing_typed_makes_no_row() {
        let plain = Curated {
            user: field::BPM,
            ..Default::default()
        };
        assert_eq!(track_row(None, "03.mp3", "02.mp3", &plain), None);
        let other = json!({ "title": "Another", "userEdited": ["title"] });
        assert_eq!(track_row(Some(&other), "a.mp3", "b.mp3", &plain), None);
        // The name it had is not a title.
        let own = json!({ "title": "03", "genre": "Jazz" });
        let found = Curated {
            values: vec![(field::GENRE, json!("Jazz"))],
            edited: field::GENRE,
            ..Default::default()
        };
        let row = track_row(Some(&own), "03.mp3", "02.mp3", &found).unwrap();
        assert_eq!(json!(row), json!({ "genre": "Jazz" }));
    }
}
