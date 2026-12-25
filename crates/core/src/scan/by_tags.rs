//! Grouping by tags: artists and albums are the ones written in the files,
//! wherever the files are. For the music on a phone (see
//! [`crate::edition::Edition`]): downloads in one folder, albums copied in any shape.
//!
//! A track keeps its real path as `rel_path`. Its album gets the key it would
//! have as a folder of an ordered library, `Artist/Album`, and songs without
//! an album join the artist's loose tracks. Folders and file names speak only
//! for files whose tags do not.

use super::{entry_kind, list_dir, AlbumGroup, Collected, EntryKind, RawRead, LOOSE_ALBUM};
use crate::db::text::{collapse_spaces, fold_search};
use crate::db::{Db, TagNames};
use crate::layout::{self, is_audio_name, is_excluded_dir, LibraryLayout};
use crate::places::{key_segment, own_home, song_dir};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Guard against a pathological tree or a loop of links.
const MAX_DEPTH: usize = 16;

/// Folders where a phone puts files of any artist: their name is nobody's.
const COMMON_FOLDERS: &[&str] = &[
    "audio",
    "bluetooth",
    "documents",
    "download",
    "downloads",
    "media",
    "mp3",
    "music",
    "musica",
    "musik",
    "my music",
    "new folder",
    "nuova cartella",
    "other",
    "podcasts",
    "recordings",
    "songs",
    "telegram",
    "telegram audio",
    "tracks",
    "unknown album",
    "unknown artist",
    "various",
    "varie",
    "whatsapp audio",
];

/// What some programs write for "not known".
const UNKNOWN: &[&str] = &["<unknown>", "unknown", "unknown artist", "unknown album"];

/// One audio file of the library.
struct Song {
    path: PathBuf,
    rel: String,
    names: TagNames,
}

/// How a song is grouped, once decided: names to show, keys to compare.
#[derive(Clone)]
struct Place {
    artist: String,
    /// `None`: one of the artist's loose tracks.
    album: Option<String>,
}

/// What [`walk`] found.
struct Walk {
    /// Audio files with their path in the library.
    files: Vec<(PathBuf, String)>,
    /// rel_path → (size, mtime) of each.
    states: HashMap<String, (i64, i64)>,
    /// What could not be read.
    unreadable: Vec<String>,
}

/// Every audio file under `root`, by real path, and what could not be listed.
fn walk(root: &Path) -> Result<Walk> {
    // Only here: an unreadable root must never look like an empty library.
    fs::read_dir(root).with_context(|| format!("cannot list music root {}", root.display()))?;
    let apps = layout::has_apps_dir(root).then_some(layout::APPS_DIR);
    let mut out = Collected::default();
    let mut files = Vec::new();
    let mut dirs = vec![(root.to_path_buf(), String::new(), 0usize)];
    while let Some((dir, rel_dir, depth)) = dirs.pop() {
        let Some(children) = list_dir(&dir, &rel_dir, &mut out) else {
            if rel_dir.is_empty() {
                anyhow::bail!("cannot list music root {}", root.display());
            }
            continue;
        };
        for child in children {
            let Some(name) = child.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if is_excluded_dir(name) || (depth == 0 && apps == Some(name)) {
                continue;
            }
            let rel = if rel_dir.is_empty() {
                name.to_string()
            } else {
                format!("{rel_dir}/{name}")
            };
            match entry_kind(&child) {
                EntryKind::File(state) if is_audio_name(name) => {
                    out.states.insert(rel.clone(), state);
                    files.push((child, rel));
                }
                EntryKind::Dir if depth < MAX_DEPTH => dirs.push((child, rel, depth + 1)),
                EntryKind::Unreadable => out.unreadable.push(rel),
                _ => {}
            }
        }
    }
    files.sort_by(|a, b| a.1.cmp(&b.1));
    Ok(Walk {
        files,
        states: out.states,
        unreadable: out.unreadable,
    })
}

/// Every file of the library in one group, for who only compares files.
pub(super) fn one_group(root: &Path) -> Result<Collected> {
    let Walk {
        files,
        states,
        unreadable,
    } = walk(root)?;
    Ok(Collected {
        groups: vec![AlbumGroup {
            artist: String::new(),
            album: String::new(),
            folder_key: String::new(),
            cover_dir: None,
            loose: true,
            files,
        }],
        unreadable,
        states,
    })
}

/// The albums of the library by tags. Files the catalog knows as they are on
/// disk (`known`) are not opened: it remembers their tags. The others are read
/// once, and what was read is left in `reads` for the indexing. Without `read`
/// nothing is opened.
pub(super) fn collect(
    db: &Db,
    root: &Path,
    layout: &LibraryLayout,
    known: &HashMap<String, (i64, i64)>,
    read: Option<&dyn Fn(&Path) -> RawRead>,
    reads: &mut HashMap<String, RawRead>,
) -> Result<Collected> {
    let Walk {
        files,
        states,
        unreadable,
    } = walk(root)?;
    let mut names = db.tag_names()?;
    let mut songs = Vec::with_capacity(files.len());
    for (path, rel) in files {
        let unchanged = known.contains_key(&rel) && known.get(&rel) == states.get(&rel);
        let stored = names.remove(&rel).unwrap_or_default();
        let names = match read {
            Some(read) if !unchanged => {
                let read = read(&path);
                let names = TagNames::of(&read.tags);
                reads.insert(rel.clone(), read);
                names
            }
            _ => stored,
        };
        songs.push(Song {
            path,
            rel,
            names: names.known(),
        });
    }
    let places = place_songs(&songs, &layout.virtual_artist);
    let keys = db.album_keys()?.into_iter().map(|a| a.folder_key);
    Ok(Collected {
        groups: groups(root, songs, places, keys.collect()),
        unreadable,
        states,
    })
}

impl TagNames {
    /// Without the words that mean "nobody knows".
    fn known(self) -> Self {
        let clean = |v: Option<String>| {
            v.map(|s| collapse_spaces(&s))
                .filter(|s| !s.is_empty() && !UNKNOWN.contains(&s.to_lowercase().as_str()))
        };
        Self {
            artist: clean(self.artist),
            album_artist: clean(self.album_artist),
            album: clean(self.album),
        }
    }
}

/// Two spellings of the same name: case, accents, full-width signs, spaces.
fn key(name: &str) -> String {
    collapse_spaces(&fold_search(name))
}

/// The artist without the guests of one song ("X feat. Y" is on X's album).
fn main_artist(artist: &str) -> &str {
    let lower = artist.to_lowercase();
    // A name whose length changes in lower case ("İ"): positions do not match.
    if lower.len() != artist.len() {
        return artist;
    }
    let cut = [
        " feat. ",
        " feat ",
        " ft. ",
        " ft ",
        " featuring ",
        " (feat",
        " [feat",
        " (ft",
        ";",
    ]
    .iter()
    .filter_map(|sep| lower.find(sep))
    .filter(|at| *at > 0 && artist.is_char_boundary(*at))
    .min();
    cut.map_or(artist, |at| artist[..at].trim_end())
}

/// Most common name, by key; the most common spelling of it.
fn most_common<'a>(names: impl Iterator<Item = &'a str>) -> Option<(String, usize)> {
    let mut counts: HashMap<String, (usize, BTreeMap<&str, usize>)> = HashMap::new();
    for name in names {
        let entry = counts.entry(key(name)).or_default();
        entry.0 += 1;
        *entry.1.entry(name).or_default() += 1;
    }
    let (_, (count, spellings)) = counts
        .into_iter()
        .max_by(|a, b| a.1 .0.cmp(&b.1 .0).then_with(|| b.0.cmp(&a.0)))?;
    let name = spellings
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(a.0)))?
        .0;
    Some((name.to_string(), count))
}

pub(crate) fn is_common_folder(name: &str) -> bool {
    COMMON_FOLDERS.contains(&key(name).as_str())
}

/// `Artist - Something`: the artist, when it is a name and not a number.
fn split_dash(name: &str) -> Option<(&str, &str)> {
    let (left, right) = name.split_once(" - ")?;
    let left = left.trim_start_matches(|c: char| c.is_ascii_digit() || " ._-)".contains(c));
    let (left, right) = (left.trim(), right.trim());
    (left.chars().any(char::is_alphabetic) && !right.is_empty()).then_some((left, right))
}

/// Artist and album of every song.
fn place_songs(songs: &[Song], various: &str) -> Vec<Place> {
    let mut places: Vec<Option<Place>> = vec![None; songs.len()];
    let mut by_dir: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (i, song) in songs.iter().enumerate() {
        by_dir.entry(song_dir(&song.rel)).or_default().push(i);
    }
    for (dir, all) in &by_dir {
        // Songs that name their album, by album.
        let mut albums: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for &i in all {
            if let Some(album) = &songs[i].names.album {
                albums.entry(key(album)).or_default().push(i);
            }
        }
        // A folder for one album: its songs belong together whoever sings them.
        let one_album = albums.len() == 1 && !dir.is_empty();
        for members in albums.values() {
            place_album(songs, members, one_album, various, &mut places);
        }
        // Without an album: in the album of the folder, when it has one.
        let shared = one_album
            .then(|| albums.values().next())
            .flatten()
            .filter(|members| members.len() * 2 >= all.len())
            .and_then(|members| {
                let first = places[members[0]].clone()?;
                let same = members.iter().all(|&i| {
                    places[i]
                        .as_ref()
                        .is_some_and(|p| key(&p.artist) == key(&first.artist))
                });
                same.then_some(first)
            });
        for &i in all {
            if places[i].is_some() {
                continue;
            }
            let song = &songs[i];
            let own = song.names.artist.as_deref().map(main_artist);
            let place = shared
                .clone()
                .filter(|p| own.is_none_or(|a| key(a) == key(&p.artist)) || p.artist == various);
            places[i] = Some(place.unwrap_or_else(|| place_alone(song, various)));
        }
    }
    places
        .into_iter()
        .map(|p| {
            p.unwrap_or_else(|| Place {
                artist: various.to_string(),
                album: None,
            })
        })
        .collect()
}

/// The songs of a folder that name the same album.
fn place_album(
    songs: &[Song],
    members: &[usize],
    whole_folder: bool,
    various: &str,
    places: &mut [Option<Place>],
) {
    let title = most_common(
        members
            .iter()
            .filter_map(|&i| songs[i].names.album.as_deref()),
    )
    .map(|(name, _)| name)
    .unwrap_or_default();
    let mut put = |i: usize, artist: String| {
        places[i] = Some(Place {
            artist,
            album: Some(title.clone()),
        });
    };
    // Names of the songs themselves: the album artist, or who sings.
    let own = |i: usize| -> Option<&str> {
        let n = &songs[i].names;
        n.album_artist
            .as_deref()
            .or_else(|| n.artist.as_deref().map(main_artist))
    };
    if !whole_folder {
        // Downloads: "Greatest Hits" of two artists are two albums.
        for &i in members {
            put(i, own(i).unwrap_or(various).to_string());
        }
        return;
    }
    let declared = most_common(
        members
            .iter()
            .filter_map(|&i| songs[i].names.album_artist.as_deref()),
    );
    let artist = declared.map(|(name, _)| name).or_else(|| {
        let singers = members.iter().filter_map(|&i| own(i));
        let named = singers.clone().count();
        // Most of the songs are of one artist: the others have guests.
        most_common(singers)
            .filter(|(_, count)| count * 2 > named)
            .map(|(name, _)| name)
    });
    let artist = artist.unwrap_or_else(|| various.to_string());
    for &i in members {
        put(i, artist.clone());
    }
}

/// A song that names no album and is not in an album's folder.
fn place_alone(song: &Song, various: &str) -> Place {
    let folders: Vec<&str> = song_dir(&song.rel)
        .split('/')
        .filter(|f| !f.is_empty() && !is_common_folder(f))
        .collect();
    let title = |folder: &str| Some(crate::db::text::album_display_title(folder));
    let own = song
        .names
        .album_artist
        .as_deref()
        .or(song.names.artist.as_deref().map(main_artist));
    if let Some(artist) = own {
        // `…/Artist/Album/song`, or a folder `Artist - Album`.
        let album = match folders[..] {
            [.., parent, folder] if key(parent) == key(artist) => title(folder),
            [.., folder] => split_dash(folder)
                .filter(|(left, _)| key(left) == key(artist))
                .and_then(|(_, album)| title(album)),
            _ => None,
        };
        return Place {
            artist: artist.to_string(),
            album,
        };
    }
    // No tags at all.
    if let [.., parent, folder] = folders[..] {
        return Place {
            artist: parent.to_string(),
            album: title(folder),
        };
    }
    if let Some((artist, album)) = folders.last().and_then(|f| split_dash(f)) {
        return Place {
            artist: artist.to_string(),
            album: title(album),
        };
    }
    let file = song.rel.rsplit('/').next().unwrap_or(&song.rel);
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    let artist = split_dash(stem)
        .map(|(artist, _)| main_artist(artist))
        .or(folders.last().copied())
        .unwrap_or(various);
    Place {
        artist: artist.to_string(),
        album: None,
    }
}

fn folder_key(place: &Place) -> String {
    let album = match &place.album {
        None => LOOSE_ALBUM.to_string(),
        // An album really called like the loose tracks.
        Some(album) if album.eq_ignore_ascii_case(LOOSE_ALBUM) => format!("{album}_"),
        Some(album) => key_segment(album),
    };
    format!("{}/{album}", key_segment(&place.artist))
}

/// Songs of the same artist and album together, from any folder. An album the
/// catalog has under another spelling of the same names keeps its key.
fn groups(
    root: &Path,
    songs: Vec<Song>,
    places: Vec<Place>,
    existing: Vec<String>,
) -> Vec<AlbumGroup> {
    let mut by_key: HashMap<String, String> = HashMap::new();
    for k in existing {
        by_key.entry(key(&k)).or_insert(k);
    }
    // How many albums have songs in each folder: only the one that is alone in
    // it takes the folder's image (and keeps its own files there).
    let mut in_dir: HashMap<String, HashSet<String>> = HashMap::new();
    let mut out: BTreeMap<String, (AlbumGroup, HashSet<String>)> = BTreeMap::new();
    for (song, place) in songs.into_iter().zip(places) {
        let wanted = folder_key(&place);
        let folder_key = by_key.entry(key(&wanted)).or_insert(wanted).clone();
        let dir = song_dir(&song.rel).to_string();
        in_dir
            .entry(dir.clone())
            .or_default()
            .insert(folder_key.clone());
        let (group, dirs) = out.entry(folder_key.clone()).or_insert_with(|| {
            let loose = place.album.is_none();
            let group = AlbumGroup {
                artist: place.artist,
                album: place.album.unwrap_or_else(|| LOOSE_ALBUM.to_string()),
                folder_key,
                cover_dir: None,
                loose,
                files: Vec::new(),
            };
            (group, HashSet::new())
        });
        dirs.insert(dir);
        group.files.push((song.path, song.rel));
    }
    let own_folders = crate::places::has_own_homes(root);
    out.into_values()
        .map(|(mut group, dirs)| {
            if group.loose {
                return group;
            }
            let own = own_folders.then(|| own_home(root, &group.folder_key));
            group.cover_dir = own
                .filter(|dir| crate::cover::find_cover_in_dir(dir).is_some())
                .or_else(|| match dirs.iter().next() {
                    Some(dir) if dirs.len() == 1 && !dir.is_empty() && in_dir[dir].len() == 1 => {
                        Some(root.join(dir))
                    }
                    _ => None,
                });
            group
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(rel: &str, artist: &str, album_artist: &str, album: &str) -> Song {
        let some = |s: &str| (!s.is_empty()).then(|| s.to_string());
        Song {
            path: PathBuf::from("/m").join(rel),
            rel: rel.to_string(),
            names: TagNames {
                artist: some(artist),
                album_artist: some(album_artist),
                album: some(album),
            }
            .known(),
        }
    }

    /// `rel -> folder_key` of the given songs.
    fn keys(songs: Vec<Song>) -> BTreeMap<String, String> {
        let places = place_songs(&songs, "Varie");
        groups(Path::new("/m"), songs, places, Vec::new())
            .into_iter()
            .flat_map(|g| {
                let key = g.folder_key.clone();
                g.files.into_iter().map(move |(_, rel)| (rel, key.clone()))
            })
            .collect()
    }

    #[test]
    fn a_folder_of_downloads_becomes_artists_and_albums() {
        let k = keys(vec![
            song("Download/a.mp3", "Queen", "", "Greatest Hits"),
            song("Download/b.mp3", "ABBA", "", "Greatest Hits"),
            song("Download/c.mp3", "Queen feat. Bowie", "", "Hot Space"),
            song("Download/d.mp3", "Daft Punk", "", ""),
            song("Download/Eiffel 65 - Blue.mp3", "", "", ""),
            song("Download/voce 001.mp3", "", "", ""),
            song("e.mp3", "queen", "", "greatest hits"),
        ]);
        assert_eq!(k["Download/a.mp3"], "Queen/Greatest Hits");
        assert_eq!(k["Download/b.mp3"], "ABBA/Greatest Hits");
        assert_eq!(k["Download/c.mp3"], "Queen/Hot Space");
        assert_eq!(k["Download/d.mp3"], "Daft Punk/Tracks");
        assert_eq!(k["Download/Eiffel 65 - Blue.mp3"], "Eiffel 65/Tracks");
        assert_eq!(k["Download/voce 001.mp3"], "Varie/Tracks");
        assert_eq!(
            k["e.mp3"], "Queen/Greatest Hits",
            "same album, other folder"
        );
    }

    #[test]
    fn a_folder_with_one_album_stays_together() {
        let k = keys(vec![
            song("Hits 99/1.mp3", "A", "", "Hits 99"),
            song("Hits 99/2.mp3", "B", "", "Hits 99"),
            song("Hits 99/3.mp3", "C", "", "Hits 99"),
            song("Duets/1.mp3", "Elton", "", "Duets"),
            song("Duets/2.mp3", "Elton", "", "Duets"),
            song("Duets/3.mp3", "Kiki", "", "Duets"),
            song("Duets/4.mp3", "", "", ""),
            song("Set/CD1/1.mp3", "Pink Floyd", "", "The Wall"),
            song("Set/CD2/1.mp3", "Pink Floyd", "", "The Wall"),
        ]);
        assert_eq!(k["Hits 99/1.mp3"], "Varie/Hits 99");
        assert_eq!(k["Hits 99/3.mp3"], "Varie/Hits 99");
        assert_eq!(k["Duets/3.mp3"], "Elton/Duets", "guests on Elton's album");
        assert_eq!(k["Duets/4.mp3"], "Elton/Duets", "no tags: with its folder");
        assert_eq!(k["Set/CD1/1.mp3"], k["Set/CD2/1.mp3"]);
        assert_eq!(k["Set/CD1/1.mp3"], "Pink Floyd/The Wall");
    }

    #[test]
    fn without_tags_folders_speak() {
        let k = keys(vec![
            song("Caparezza/Exuvia/01.mp3", "", "", ""),
            song("Music/Caparezza/Prisoner 709/01.mp3", "", "", ""),
            song("Caparezza/sciolto.mp3", "", "", ""),
            song("Blur - Parklife/01 - Girls.mp3", "", "", ""),
            song("Blur/13/1.mp3", "Blur", "", "Unknown Album"),
            song("Blur/x.mp3", "Unknown Artist", "", ""),
        ]);
        assert_eq!(k["Caparezza/Exuvia/01.mp3"], "Caparezza/Exuvia");
        assert_eq!(
            k["Music/Caparezza/Prisoner 709/01.mp3"],
            "Caparezza/Prisoner 709"
        );
        assert_eq!(k["Caparezza/sciolto.mp3"], "Caparezza/Tracks");
        assert_eq!(k["Blur - Parklife/01 - Girls.mp3"], "Blur/Parklife");
        assert_eq!(k["Blur/13/1.mp3"], "Blur/13");
        assert_eq!(k["Blur/x.mp3"], "Blur/Tracks");
    }

    #[test]
    fn keys_are_safe_and_stay_the_same() {
        let k = keys(vec![
            song("1.mp3", "AC/DC", "", "Back in Black"),
            song("2.mp3", "Kord", "", "Tracks"),
            song("3.mp3", "..", "", "."),
        ]);
        assert_eq!(k["1.mp3"], "AC_DC/Back in Black");
        assert_eq!(k["2.mp3"], "_Kord/Tracks_");
        assert_eq!(k["3.mp3"], "_../_.");
        for key in k.values() {
            assert_eq!(&crate::path_util::safe_rel_path(key).unwrap(), key);
            assert!(!crate::path_util::has_reserved_segment(key));
        }
        // The catalog's spelling wins over a new one.
        let songs = vec![song("1.mp3", "BEYONCE", "", "lemonade")];
        let places = place_songs(&songs, "Varie");
        let had = vec!["Beyoncé/Lemonade".to_string()];
        let g = groups(Path::new("/m"), songs, places, had);
        assert_eq!(g[0].folder_key, "Beyoncé/Lemonade");
        assert_eq!(g[0].artist, "BEYONCE");
    }

    #[test]
    fn only_an_album_alone_in_a_folder_takes_its_image() {
        let dir = |rel: &str, songs: Vec<Song>| {
            let places = place_songs(&songs, "Varie");
            groups(Path::new("/m"), songs, places, Vec::new())
                .into_iter()
                .find(|g| g.files.iter().any(|f| f.1 == rel))
                .unwrap()
                .cover_dir
        };
        let one = || {
            vec![
                song("X/1.mp3", "A", "", "One"),
                song("X/2.mp3", "A", "", "One"),
            ]
        };
        assert_eq!(dir("X/1.mp3", one()), Some(PathBuf::from("/m/X")));
        let mut two = one();
        two.push(song("X/3.mp3", "B", "", "Two"));
        assert_eq!(dir("X/1.mp3", two), None);
        let root = vec![song("1.mp3", "A", "", "One")];
        assert_eq!(dir("1.mp3", root), None, "the root is nobody's folder");
    }
}
