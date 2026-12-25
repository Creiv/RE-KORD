//! `kord-albuminfo.json` where albums come from the tags.
//!
//! There an album has a folder for itself, or a home made up for it
//! ([`crate::places`]), and which one depends on the songs around: it can change
//! when no file has moved (a song of another album is put in its folder). So it is
//! written down where each one lives, and after every scan the file of those that
//! live elsewhere goes along. What is in the file is somebody's: it is not taken
//! for the details of whoever comes to live there.

use super::sidecars::{
    agrees, complete, forget_name_as_title, from_catalog, put_album, Folder, Followed, Row,
};
use super::{folder_of, Moved};
use crate::backup::curated_album_from_sidecar;
use crate::db::{field, Curated, Db};
use crate::metadata::sidecar;
use crate::places::{album_folders, own_home, song_dir, without_disc};
use anyhow::Result;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Album → the folder it has for itself; empty when its home is made up.
pub(crate) type Homes = BTreeMap<String, String>;

/// Inside the music folder.
fn home(album: &str, folder: &str) -> PathBuf {
    if folder.is_empty() {
        own_home(Path::new(""), album)
    } else {
        PathBuf::from(folder)
    }
}

/// An album whose file may have to go somewhere.
struct Moving<'a> {
    album: Curated,
    home: PathBuf,
    /// The name it had, when it is another.
    was: &'a str,
    /// Where it lived.
    lived: Vec<PathBuf>,
    /// Where its songs are or were.
    near: BTreeSet<PathBuf>,
    /// Its file, and where it was found.
    found: Option<(PathBuf, Row)>,
}

pub(super) fn settle(
    db: &Db,
    root: &Path,
    moved: &Moved<'_>,
    folders: &BTreeMap<&str, Folder<'_>>,
    behind: &BTreeSet<String>,
    out: &mut Followed,
) -> Result<()> {
    let songs = db.track_places()?;
    let now = album_folders(&songs);
    let lived = db.album_homes()?;
    let mut next: Homes = now
        .iter()
        .map(|(album, folder)| (album.to_string(), folder.unwrap_or("").to_string()))
        .collect();

    let mut names: HashMap<&str, Vec<&str>> = HashMap::new();
    for (&old, &new) in &moved.albums {
        names.entry(new).or_default().push(old);
    }
    // Where the file of an album was: gone with its folder, or still there when the
    // songs were moved one by one.
    let places = |album: &str| -> Vec<PathBuf> {
        match lived.as_ref().and_then(|homes| homes.get(album)) {
            Some(folder) if !folder.is_empty() => {
                let mut out = vec![PathBuf::from(moved.place(folder))];
                out.extend((out[0] != Path::new(folder)).then(|| PathBuf::from(folder)));
                out
            }
            Some(_) => vec![home(album, "")],
            None => Vec::new(),
        }
    };
    // The file of an album that has no songs any more is still its own.
    for album in lived.iter().flat_map(BTreeMap::keys) {
        if now.contains_key(album.as_str()) || moved.albums.contains_key(album.as_str()) {
            continue;
        }
        let there = |place: &PathBuf| sidecar::album_read_path(&root.join(place)).is_file();
        if let Some(place) = places(album).into_iter().find(there) {
            let made_up = place == home(album, "");
            let folder = if made_up {
                String::new()
            } else {
                place.to_string_lossy().into_owned()
            };
            next.insert(album.clone(), folder);
        }
    }
    let changed: BTreeSet<&str> = folders.keys().map(|dir| without_disc(dir)).collect();
    let mut concerned: BTreeSet<&str> = songs
        .iter()
        .filter(|(rel, _)| changed.contains(song_dir(rel)))
        .map(|(_, place)| place.album.as_str())
        .collect();
    concerned.extend(names.keys());
    if lived.is_some() {
        concerned.extend(now.keys().filter(|album| {
            let at = home(album, &next[**album]);
            places(album).first() != Some(&at) || behind.contains(&*at.to_string_lossy())
        }));
    }
    if concerned.is_empty() {
        return db.set_album_homes(&next);
    }

    let mut moving: BTreeMap<&str, Moving<'_>> = BTreeMap::new();
    for &key in &concerned {
        let Some(album) = next.get(key).and(db.curated_album(key)?) else {
            continue;
        };
        let olds = names.get(key).map_or(&[][..], Vec::as_slice);
        let mut before = places(key);
        before.extend(olds.iter().flat_map(|old| places(old)));
        let at = home(key, &next[key]);
        moving.insert(
            key,
            Moving {
                album,
                was: olds.first().unwrap_or(&key),
                lived: before,
                near: olds
                    .iter()
                    .chain([&key])
                    .map(|name| home(name, ""))
                    .chain([at.clone()])
                    .collect(),
                home: at,
                found: None,
            },
        );
    }
    let mut here: BTreeSet<&str> = BTreeSet::new();
    let mut album_of: HashMap<&str, &str> = HashMap::new();
    for (rel, place) in &songs {
        album_of.insert(rel, &place.album);
        if let Some(one) = moving.get_mut(place.album.as_str()) {
            one.near.insert(PathBuf::from(song_dir(rel)));
            if !here.contains(place.album.as_str()) && root.join(rel).is_file() {
                here.insert(&place.album);
            }
        }
    }
    // A disk that is away: another time.
    moving.retain(|key, _| {
        let there = here.contains(key);
        if !there {
            match lived.as_ref().and_then(|homes| homes.get(*key)) {
                Some(folder) => next.insert(key.to_string(), folder.clone()),
                None => next.remove(*key),
            };
        }
        there
    });
    for t in &moved.tracks {
        let album = album_of.get(t.new).and_then(|key| moving.get_mut(key));
        if let Some(one) = album {
            let before = without_disc(moved.place(folder_of(t.old)));
            one.near.insert(PathBuf::from(before));
        }
    }

    // Whose the file of each place is, as far as is known.
    let mut owners: HashMap<PathBuf, Vec<&str>> = HashMap::new();
    for album in lived.iter().flat_map(BTreeMap::keys) {
        for place in places(album) {
            owners.entry(place).or_default().push(album);
        }
    }
    let mut files: BTreeMap<PathBuf, Row> = BTreeMap::new();
    for one in moving.values() {
        for place in one.lived.iter().chain(&one.near) {
            if place.as_os_str().is_empty() || files.contains_key(place) {
                continue;
            }
            let row = sidecar::read_object(&sidecar::album_read_path(&root.join(place)));
            if let Value::Object(row) = row {
                files.insert(place.clone(), row);
            }
        }
    }
    files.retain(|_, row| !row.is_empty());

    // The surest first, and a file is of one album only.
    let mut taken: BTreeSet<PathBuf> = BTreeSet::new();
    for (sure, its_own) in [(true, true), (true, false), (false, true), (false, false)] {
        for (key, one) in moving.iter_mut().filter(|(_, one)| one.found.is_none()) {
            let known = one.album.user != 0 || one.album.edited != 0;
            let near: Vec<&PathBuf> = one.near.iter().collect();
            let lived: Vec<&PathBuf> = one.lived.iter().collect();
            one.found = if its_own { lived } else { near }
                .into_iter()
                .filter(|place| !taken.contains(*place))
                .filter(|place| {
                    let stale = behind.contains(&*place.to_string_lossy());
                    let of_others = !its_own && owners.contains_key(*place);
                    // One nobody has read yet is not for the catalog to judge.
                    sure || (its_own || known) && !stale && !of_others
                })
                .find_map(|place| {
                    let row = its_row(files.get(place)?, key, one.was, &one.album, sure)?;
                    Some((place.clone(), row))
                });
            taken.extend(one.found.iter().map(|(place, _)| place.clone()));
        }
    }

    let homes: HashSet<PathBuf> = now.keys().map(|album| home(album, &next[*album])).collect();
    // Those that leave come last: stopped in between, a file is there twice.
    let mut to_empty: BTreeSet<&PathBuf> = BTreeSet::new();
    let mut stuck: BTreeSet<&PathBuf> = BTreeSet::new();
    for one in moving.values() {
        let dir = root.join(&one.home);
        let from = one.found.as_ref().map(|(place, _)| place);
        let owner = owners.get(&one.home).map_or(&[][..], Vec::as_slice);
        // The file that is there, when it is another album's.
        let of_others = files.get(&one.home).filter(|_| {
            from != Some(&one.home)
                && (taken.contains(&one.home)
                    || (!owner.is_empty() && !one.lived.contains(&one.home)))
        });
        // Its album is not here now: it waits elsewhere.
        let away = owner.iter().find(|album| !now.contains_key(**album));
        if let (Some(row), Some(album), false) = (of_others, away, taken.contains(&one.home)) {
            let dir = root.join(home(album, ""));
            if out.note(root, &dir, put_album(&dir, Some(row.clone()))) {
                next.insert(album.to_string(), String::new());
            } else {
                stuck.insert(&one.home);
            }
        }
        let row = match &one.found {
            Some((_, row)) => Some(row.clone()),
            None => from_catalog(&one.album),
        };
        let known = one.album.user != 0 || one.album.edited != 0;
        let leaving = one.lived.iter().chain(from);
        let leaving = leaving.filter(|place| files.contains_key(*place));
        if row.is_some() {
            if out.note(root, &dir, put_album(&dir, row)) {
                to_empty.extend(leaving.filter(|place| !homes.contains(*place)));
            } else {
                stuck.extend(leaving);
            }
        } else if of_others.is_some() || (known && files.contains_key(&one.home)) {
            to_empty.insert(&one.home);
        }
        // Else it has just come with the music, and is still to be read.
    }
    for place in to_empty.iter().filter(|place| !stuck.contains(*place)) {
        let dir = root.join(place);
        out.note(root, &dir, put_album(&dir, None));
    }
    let stuck = stuck.into_iter().map(|place| place.to_string_lossy());
    out.behind
        .extend(stuck.map(|place| place.replace('\\', "/")));
    if out.done {
        db.set_album_homes(&next)?;
    }
    Ok(())
}

/// This row for the album `key`, when it is its own. `sure`: it says something that
/// the catalog has for this album, and nothing else.
fn its_row(row: &Row, key: &str, was: &str, album: &Curated, sure: bool) -> Option<Row> {
    let mut row = row.clone();
    if was != key {
        forget_name_as_title(&mut row, was.rsplit('/').next().unwrap_or(was));
    }
    let says = curated_album_from_sidecar(&json!(row), key).unwrap_or_default();
    let (values, user, removed) = (says.values(), says.user_mask, says.removed_mask);
    let found = if sure { !0 } else { field::TITLE };
    let told = |(bit, value): &(i64, Value)| {
        !value.is_null() && album.edited & bit != 0 && album.embedded & bit == 0
    };
    if !agrees(&values, user, removed, album, found)
        || (sure && removed & album.user == 0 && !values.iter().any(told))
    {
        return None;
    }
    complete(&mut row, user | removed, album);
    Some(row)
}
