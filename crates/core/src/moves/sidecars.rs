//! The sidecars in the music folders after files have moved.
//!
//! The catalog has what was typed for every track, and is right: its rows moved
//! with the files. A sidecar goes by file name, and where its rows are now depends
//! on how the files were moved (the folder with all in it, one by one, over
//! another folder's). So a row is looked for where it should be and taken only if
//! it says what the catalog says; otherwise it is written again from there. Doing
//! it twice changes nothing.

use super::{folder_of, Moved};
use crate::backup::{curated_album_from_sidecar, curated_track_from_sidecar};
use crate::db::{field, Curated, Db, FieldValues};
use crate::metadata::sidecar::{self, FIELDS};
use crate::places::{album_folders, own_home, song_dir, without_disc};
use anyhow::Result;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use tracing::warn;

type Row = Map<String, Value>;

/// A folder and a name in it.
type Spot<'a> = (&'a str, &'a str);

/// What happened to the files of one folder.
#[derive(Default)]
struct Folder<'a> {
    /// Files that moved here, and where their rows are.
    arrived: BTreeMap<&'a str, Spot<'a>>,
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

/// False: not now, the disk is away or something could not be written.
pub(super) fn follow(db: &Db, root: &Path, moved: &Moved<'_>) -> Result<bool> {
    if !root.is_dir() {
        return Ok(false);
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
        here.arrived.insert(new, (at, old));
        if from != to {
            here.sources.extend([from, at].iter().filter(|s| **s != to));
            here.joined |= at != to;
            for folder in [from, at, to] {
                folders.entry(folder).or_default().mixed = true;
            }
        }
    }
    for stop in &moved.stops {
        let folder = folders.entry(stop).or_default();
        (folder.mixed, folder.joined) = (true, true);
    }
    if is_away(db, root, &folders)? {
        return Ok(false);
    }

    // The rows that change folder are read before anything is written.
    let mut wanted: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (to, folder) in &folders {
        for (from, old) in folder.arrived.values().filter(|(from, _)| from != to) {
            wanted.entry(from).or_default().push(old);
        }
    }
    let mut away: HashMap<Spot<'_>, Value> = HashMap::new();
    for (from, names) in wanted {
        let mut rows = sidecar::read_object(&sidecar::track_read_path(&root.join(from)));
        let taken = names.iter().filter_map(|&old| {
            let row = rows.as_object_mut()?.remove(old)?;
            Some(((from, old), row))
        });
        away.extend(taken);
    }
    let mut done = true;
    // Where files arrived first: stopped in between, a row is there twice.
    let (arrivals, others): (Vec<_>, Vec<_>) = folders
        .iter()
        .partition(|(_, folder)| !folder.arrived.is_empty());
    for (&at, folder) in arrivals.into_iter().chain(others) {
        let dir = root.join(at);
        if !dir.is_dir() {
            continue;
        }
        done &= written(
            &dir,
            sidecar::mutate_tracks(&dir, |rows| {
                // Not before: what is typed meanwhile waits for this file.
                let known = db.curated_tracks_in(at)?;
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
            }),
        );
    }
    let albums = if db.grouped_by_tags() {
        follow_tagged_albums(db, root, moved, &folders)?
    } else {
        follow_albums(db, root, moved, &folders)?
    };
    Ok(albums && done)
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

/// False: try again later. A folder that is not to be written stays as it is.
fn written(dir: &Path, result: Result<()>) -> bool {
    let Err(e) = result else { return true };
    warn!(folder = %dir.display(), error = %e, "a sidecar could not follow the moved files");
    e.downcast_ref::<std::io::Error>().is_some_and(|e| {
        matches!(
            e.kind(),
            ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem
        )
    })
}

impl Folder<'_> {
    /// The rows this folder should have, given those it has.
    fn rows(
        &self,
        at: &str,
        there: &Row,
        known: &HashMap<String, Curated>,
        away: &HashMap<Spot<'_>, Value>,
    ) -> Row {
        let mut rows = there.clone();
        for name in &self.left {
            rows.remove(*name);
        }
        for (name, track) in known {
            let name = name.as_str();
            let (row, was) = match self.arrived.get(name) {
                Some(&(from, old)) if from == at => (there.get(old), old),
                Some(spot) => (away.get(spot), spot.1),
                // A file that came after.
                None if self.left.contains(name) => (None, name),
                // One that was here all along.
                None if self.mixed => (there.get(name), name),
                None => continue,
            };
            match track_row(row, was, name, track) {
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
        return (track.user != 0).then(|| from_catalog(track)).flatten();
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

fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

/// The name of the file or folder is no title: neither is the one it had.
fn forget_name_as_title(row: &mut Row, was: &str) {
    if row.get("title").and_then(Value::as_str).map(str::trim) == Some(was.trim()) {
        sidecar::unmark_user_edited(row, "title");
        row.remove("title");
    }
}

/// Is this what the catalog has? All that is typed or emptied must be there.
/// What was only found, of the fields in `found`, must not be another.
fn agrees(says: &FieldValues, user: i64, removed: i64, known: &Curated, found: i64) -> bool {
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

/// What a person typed or emptied and the row does not have (`in_row`).
fn complete(row: &mut Row, in_row: i64, known: &Curated) {
    for (key, bit) in FIELDS {
        if known.user & bit == 0 || in_row & bit != 0 {
            continue;
        }
        match known.values.iter().find(|(b, _)| *b == bit) {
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
fn from_catalog(known: &Curated) -> Option<Row> {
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
) -> Result<bool> {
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
    let mut done = true;
    // Those that are only left come last.
    let (arrivals, others): (Vec<_>, Vec<_>) =
        files.iter().partition(|(_, places)| !places.is_empty());
    for (&folder, places) in arrivals.into_iter().chain(others) {
        let dir = root.join(folder);
        if !dir.is_dir() {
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
        done &= written(&dir, put_album(&dir, row));
    }
    Ok(done)
}

/// The same where albums come from the tags: each has a folder for itself, or one
/// made up for it ([`crate::places`]), and which one depends on the songs around.
fn follow_tagged_albums(
    db: &Db,
    root: &Path,
    moved: &Moved<'_>,
    folders: &BTreeMap<&str, Folder<'_>>,
) -> Result<bool> {
    let songs = db.track_places()?;
    let homes = album_folders(&songs);
    let album_of: HashMap<&str, &str> = songs
        .iter()
        .map(|(rel, place)| (rel.as_str(), place.album.as_str()))
        .collect();
    // Folders where something changed, and the albums with songs in them or
    // with a new name.
    let changed: BTreeSet<&str> = folders.keys().map(|dir| without_disc(dir)).collect();
    let mut albums: BTreeMap<&str, BTreeSet<PathBuf>> = moved
        .albums
        .iter()
        .flat_map(|(&old, &new)| [old, new])
        .map(|key| (key, BTreeSet::new()))
        .collect();
    for (rel, place) in &songs {
        if changed.contains(song_dir(rel)) {
            albums.entry(&place.album).or_default();
        }
    }
    // Where the file of each may be.
    for (key, places) in &mut albums {
        places.insert(own_home(root, key));
    }
    for (rel, place) in &songs {
        if let Some(places) = albums.get_mut(place.album.as_str()) {
            places.insert(root.join(song_dir(rel)));
        }
    }
    for t in &moved.tracks {
        let before = without_disc(moved.place(folder_of(t.old)));
        let album = album_of.get(t.new).and_then(|key| albums.get_mut(key));
        if let Some(places) = album {
            places.insert(root.join(before));
        }
    }
    let mut names: HashMap<&str, &str> = HashMap::new();
    for (&old, &new) in &moved.albums {
        names.insert(new, old);
        let before = albums[old].clone();
        albums.entry(new).or_default().extend(before);
    }

    let found: BTreeMap<PathBuf, Value> = albums
        .values()
        .flatten()
        .cloned()
        .chain(changed.iter().map(|dir| root.join(dir)))
        .filter(|dir| dir != root)
        .map(|dir| {
            let row = sidecar::read_object(&sidecar::album_read_path(&dir));
            (dir, row)
        })
        .collect();
    let mut done = true;
    let mut lived_in: BTreeSet<PathBuf> = BTreeSet::new();
    for (key, places) in &albums {
        let (Some(folder), Some(album)) = (homes.get(key), db.curated_album(key)?) else {
            continue;
        };
        let home = folder.map_or_else(|| own_home(root, key), |dir| root.join(dir));
        // First the one that is there already.
        let places = std::iter::once(&home).chain(places.iter().filter(|dir| **dir != home));
        let name = names.get(key).copied().unwrap_or(key);
        let rows = places.filter_map(|dir| Some((name, found.get(dir)?.as_object()?)));
        let row = album_row(rows, key, &album);
        if row.is_some() || home.is_dir() {
            done &= written(&home, put_album(&home, row));
        }
        lived_in.insert(home);
    }
    // The others are nobody's home any more.
    for dir in found.keys().filter(|dir| !lived_in.contains(*dir)) {
        if dir.is_dir() {
            done &= written(dir, put_album(dir, None));
        }
    }
    Ok(done)
}

fn album_row<'a>(
    rows: impl Iterator<Item = (&'a str, &'a Row)>,
    folder: &str,
    album: &Curated,
) -> Option<Row> {
    let mut any = false;
    for (at, row) in rows.filter(|(_, row)| !row.is_empty()) {
        any = true;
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
    (any || album.user != 0)
        .then(|| from_catalog(album))
        .flatten()
}

fn put_album(dir: &Path, row: Option<Row>) -> Result<()> {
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
        let kept = json!({ "title": "Typed", "genre": null, "userEdited": ["title", "genre"] });
        assert_eq!(row(old), kept);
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
