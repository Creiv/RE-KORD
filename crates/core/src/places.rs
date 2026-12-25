//! Where on disk an album or an artist keeps what is not music: cover,
//! picture, `kord-*.json`.
//!
//! In a library ordered in folders that is the folder with their name. In one
//! grouped by tags (`scan/by_tags.rs`) an album may be anywhere: when it is alone
//! in a folder, that is its home, and what is typed there travels with the
//! music; otherwise it gets one inside `.kord`, where no scan looks for music.

use crate::db::text::collapse_spaces;
use crate::db::Db;
use crate::moves::Place;
use anyhow::Result;
use rusqlite::params;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// `library_meta` key: how the last scan of the library grouped it.
const GROUPED_BY: &str = "grouped_by";
const TAGS: &str = "tags";
/// End of the key of an artist's loose tracks.
const LOOSE: &str = "/Tracks";
/// Longest name of a made up folder: file systems stop at 255 bytes.
const MAX_NAME: usize = 100;

/// Folder of a song inside the library, without the one of its disc
/// (`Album/CD2`). Empty for a file in the music folder itself.
pub(crate) fn song_dir(rel: &str) -> &str {
    without_disc(rel.rsplit_once('/').map_or("", |(dir, _)| dir))
}

/// The folder of the album whose disc this folder is, or itself.
pub(crate) fn without_disc(dir: &str) -> &str {
    match dir.rsplit_once('/') {
        Some((album, disc)) if is_disc_folder(disc) => album,
        _ => dir,
    }
}

/// `CD1`, `Disc 2`, `disco-03`, `CD 1 (live)`.
fn is_disc_folder(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    ["cd", "disc", "disco", "disk", "dvd"].iter().any(|word| {
        lower.strip_prefix(word).is_some_and(|rest| {
            let rest = rest.trim_start_matches([' ', '-', '_', '.', '#']);
            let digits = rest.chars().take_while(char::is_ascii_digit).count();
            (1..=2).contains(&digits) && !rest[digits..].starts_with(|c: char| c.is_alphanumeric())
        })
    })
}

/// A name as one level of an album key: like a folder, never one the hub
/// leaves out or keeps for itself.
pub(crate) fn key_segment(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if "/\\".contains(c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let s = collapse_spaces(&s);
    if s.is_empty() || s == "." || s == ".." || crate::path_util::has_reserved_segment(&s) {
        format!("_{s}")
    } else {
        s
    }
}

fn own_homes(music_root: &Path) -> PathBuf {
    music_root.join(".kord").join("library")
}

pub(crate) fn has_own_homes(music_root: &Path) -> bool {
    own_homes(music_root).is_dir()
}

/// The home made up for `Artist/Album` (or an artist). Memory cards refuse
/// some signs and long names: a changed name carries a digest of the real one.
pub(crate) fn own_home(music_root: &Path, key: &str) -> PathBuf {
    let mut out = own_homes(music_root);
    for name in key.split('/').filter(|s| !s.is_empty()) {
        let mut safe: String = name
            .chars()
            .map(|c| match c {
                '<' | '>' | ':' | '"' | '|' | '?' | '*' | '\\' => '_',
                c if c.is_control() => '_',
                c => c,
            })
            .collect();
        while safe.len() > MAX_NAME || safe.ends_with(['.', ' ']) {
            safe.pop();
        }
        if safe != name {
            let digest = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
                (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
            });
            safe.push_str(&format!("~{:08x}", digest as u32));
        }
        out.push(safe);
    }
    out
}

impl Db {
    /// The last scan grouped the library by the tags of its files: album keys
    /// are not folders.
    pub fn grouped_by_tags(&self) -> bool {
        matches!(self.get_meta(GROUPED_BY), Ok(Some(by)) if by == TAGS)
    }

    pub(crate) fn set_grouped_by_tags(&self, by_tags: bool) -> Result<()> {
        if self.grouped_by_tags() != by_tags {
            self.set_meta(GROUPED_BY, if by_tags { TAGS } else { "" })?;
        }
        Ok(())
    }

    /// The album that has `dir` for itself: all of its songs are there, and no others.
    pub(crate) fn album_alone_in(&self, dir: &str) -> Result<Option<String>> {
        if dir.is_empty() {
            return Ok(None);
        }
        let start = format!("{dir}/");
        let there = self.with_conn(|c| {
            let mut stmt = c.prepare(
                "SELECT a.folder_key, t.rel_path FROM tracks t
                 LEFT JOIN albums a ON a.id = t.album_id
                 WHERE substr(t.rel_path, 1, ?2) = ?1",
            )?;
            let rows = stmt.query_map(params![start, start.chars().count() as i64], |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    r.get::<_, String>(1)?,
                ))
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })?;
        let mut keys = there
            .iter()
            .filter(|(_, rel)| song_dir(rel) == dir)
            .map(|(key, _)| key);
        let Some(key) = keys.next().filter(|key| !key.ends_with(LOOSE)) else {
            return Ok(None);
        };
        if keys.any(|other| other != key) {
            return Ok(None);
        }
        let all_there = self
            .tracks_by_album_folder(key)?
            .iter()
            .all(|t| song_dir(&t.rel_path) == dir);
        Ok(all_there.then(|| key.clone()))
    }
}

/// The homes made up so far, and the albums they belong to.
pub(crate) fn own_homes_of(db: &Db, music_root: &Path) -> Result<HashMap<PathBuf, String>> {
    if !has_own_homes(music_root) {
        return Ok(HashMap::new());
    }
    Ok(db
        .album_keys()?
        .into_iter()
        .map(|a| (own_home(music_root, &a.folder_key), a.folder_key))
        .filter(|(home, _)| home.is_dir())
        .collect())
}

/// Home of an album of the catalog in a library grouped by tags; `None` when
/// there is no such album. Not made here: whoever writes there does.
pub(crate) fn album_home(db: &Db, music_root: &Path, album_key: &str) -> Result<Option<PathBuf>> {
    // Loose tracks are no album.
    if album_key.ends_with(LOOSE) {
        return Ok(None);
    }
    let Some(first) = db.tracks_by_album_folder(album_key)?.into_iter().next() else {
        return Ok(None);
    };
    let dir = song_dir(&first.rel_path);
    Ok(Some(match db.album_alone_in(dir)? {
        Some(_) => music_root.join(dir),
        None => own_home(music_root, album_key),
    }))
}

/// The same for all the albums of these songs at once: the folder each has for
/// itself, `None` for those with a home made up for them.
pub(crate) fn album_folders(songs: &[(String, Place)]) -> BTreeMap<&str, Option<&str>> {
    let mut folders: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut albums: HashMap<&str, HashSet<&str>> = HashMap::new();
    for (rel, place) in songs {
        let (dir, album) = (song_dir(rel), place.album.as_str());
        folders.entry(album).or_default().insert(dir);
        albums.entry(dir).or_default().insert(album);
    }
    folders
        .into_iter()
        .filter(|(album, _)| !album.ends_with(LOOSE))
        .map(|(album, dirs)| {
            let mut dirs = dirs.into_iter();
            let alone = |dir: &&str| !dir.is_empty() && albums[*dir].len() == 1;
            let own = dirs.next().filter(alone).filter(|_| dirs.next().is_none());
            (album, own)
        })
        .collect()
}

/// Same for an artist: a folder with their name, when there is one.
pub(crate) fn artist_home(music_root: &Path, artist: &str) -> PathBuf {
    let folder = music_root.join(artist);
    if folder.is_dir() {
        folder
    } else {
        own_home(music_root, artist)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discs_are_not_albums() {
        assert_eq!(song_dir("A/B/CD1/x.mp3"), "A/B");
        assert_eq!(song_dir("A/B/Disc 02/x.mp3"), "A/B");
        assert_eq!(song_dir("A/B/x.mp3"), "A/B");
        assert_eq!(song_dir("CD1/x.mp3"), "CD1", "nothing above it");
        assert_eq!(song_dir("x.mp3"), "");
        assert_eq!(song_dir("A/Discovery/x.mp3"), "A/Discovery");
        assert_eq!(song_dir("A/CD 1999/x.mp3"), "A/CD 1999");
        assert_eq!(song_dir("A/CD1b/x.mp3"), "A/CD1b");
    }

    #[test]
    fn made_up_homes_fit_any_card() {
        let root = Path::new("/m");
        let home = |key: &str| own_home(root, key).to_string_lossy().into_owned();
        assert_eq!(home("Queen/Jazz"), "/m/.kord/library/Queen/Jazz");
        let odd = home("Who?/What: Vol. 1..");
        assert!(odd.starts_with("/m/.kord/library/Who_~"), "{odd}");
        assert!(!odd["/m/".len()..].contains([':', '?']), "{odd}");
        assert_ne!(home("A/What?"), home("A/What*"));
        let long = "x".repeat(400);
        assert!(own_home(root, &long).file_name().unwrap().len() < 128);
    }
}
