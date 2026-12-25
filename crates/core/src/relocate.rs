//! The songs of a library kept in other folders: a backup restored on another
//! device. (Files that moved in the same library: [`crate::moves`].)

use crate::db::text::fold_search;
use crate::db::{Db, SongName};
use crate::moves::{self, path_affinity, Place};
use crate::selection::LibrarySelection;
use crate::user_state::UserStateV1;
use anyhow::Result;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// How many of these songs the library has, wherever it keeps them.
pub fn count_here(db: &Db, names: &[SongName]) -> Result<usize> {
    let paths = || names.iter().map(|name| name.rel_path.as_str());
    let here: HashSet<String> = db.all_track_rel_paths()?.into_iter().collect();
    let moved = Relocated::find(db, names, paths())?.tracks;
    Ok(paths()
        .filter(|path| here.contains(*path) || moved.contains_key(*path))
        .count())
}

/// The songs of a backup and the ones of this library, by path. Every phone has a
/// `Download/01.mp3`: the same path says nothing by itself.
pub struct Compared {
    theirs: HashMap<String, SongPlace>,
    ours: HashMap<String, SongPlace>,
}

impl Compared {
    /// `theirs` is empty when the backup is an old one, and does not say.
    pub fn new(theirs: &[SongName], ours: Vec<SongName>) -> Self {
        let by_path = |names: &mut dyn Iterator<Item = SongName>| {
            let places = names.map(|name| (name.rel_path.clone(), SongPlace::of(name)));
            places.collect::<HashMap<_, _>>()
        };
        Self {
            theirs: by_path(&mut theirs.iter().cloned()),
            ours: by_path(&mut ours.into_iter()),
        }
    }

    /// Older backups do not say what their songs are.
    pub fn knows_theirs(&self) -> bool {
        !self.theirs.is_empty()
    }

    pub fn is_theirs(&self, rel: &str) -> bool {
        self.theirs.contains_key(rel)
    }

    pub fn is_ours(&self, rel: &str) -> bool {
        self.ours.contains_key(rel)
    }

    /// This path is a song of the backup, and another one here.
    pub fn is_another(&self, rel: &str) -> bool {
        let both = self.theirs.get(rel).zip(self.ours.get(rel));
        both.is_some_and(|(theirs, ours)| theirs.is_another(ours))
    }

    /// Path of the file `name` in a folder of the backup: loose songs have a level
    /// more than on disk.
    pub fn path_in(&self, folder: &str, name: &str) -> String {
        let loose = format!("{folder}/{}/{name}", crate::layout::LOOSE_ALBUM_FOLDER);
        if self.theirs.contains_key(&loose) || self.ours.contains_key(&loose) {
            return loose;
        }
        format!("{folder}/{name}")
            .trim_start_matches('/')
            .to_string()
    }

    /// Folders that are an album in the backup and another one in this library.
    pub fn folders_of_others(&self) -> HashSet<String> {
        fn by_folder(songs: &HashMap<String, SongPlace>) -> HashMap<&str, Vec<&SongPlace>> {
            let mut folders: HashMap<&str, Vec<&SongPlace>> = HashMap::new();
            for (rel, song) in songs {
                let folder = crate::places::song_dir(rel);
                folders.entry(folder).or_default().push(song);
            }
            folders
        }
        let ours = by_folder(&self.ours);
        let mut by_title: HashMap<&str, Vec<&SongPlace>> = HashMap::new();
        for song in self.ours.values() {
            by_title.entry(&song.title).or_default().push(song);
        }
        let titles_there = self.their_titles();
        let mut others = HashSet::new();
        for (folder, theirs) in by_folder(&self.theirs) {
            let Some(ours) = ours.get(folder) else {
                continue;
            };
            let as_it_was =
                |song: &&SongPlace| self.is_ours(&song.rel) && !self.is_another(&song.rel);
            let found = |song: &SongPlace, here: bool| {
                let alike = by_title.get(song.title.as_str()).into_iter().flatten();
                alike
                    .filter(|other| (crate::places::song_dir(&other.rel) == folder) == here)
                    .any(|other| song.is_same_song(other) && song.lasts_as(other))
            };
            if theirs
                .iter()
                .any(|song| as_it_was(song) || found(song, true))
            {
                continue;
            }
            let (left, missing): (Vec<_>, Vec<_>) =
                theirs.into_iter().partition(|song| found(song, false));
            let another = !left.is_empty() || knows_one(&titles_there, ours);
            if !is_part_of_it(&missing, ours, another) {
                others.insert(folder.to_string());
            }
        }
        others
    }

    /// Whether the songs of here under a name (`ours`) may be of the album or artist that
    /// has it in the backup, when none is one of its songs. `missing`: those that are
    /// not here. `left`: others of its are, under another name.
    pub fn may_be_part_of(&self, missing: &[&str], ours: &[&str], left: bool) -> bool {
        let of = |songs: &HashMap<String, SongPlace>, rels: &[&str]| -> bool {
            rels.iter().all(|rel| songs.contains_key(*rel))
        };
        debug_assert!(of(&self.theirs, missing) && of(&self.ours, ours));
        let missing: Vec<_> = missing.iter().filter_map(|r| self.theirs.get(*r)).collect();
        let ours: Vec<_> = ours.iter().filter_map(|rel| self.ours.get(*rel)).collect();
        let another = left || knows_one(&self.their_titles(), &ours);
        is_part_of_it(&missing, &ours, another)
    }

    fn their_titles(&self) -> HashMap<&str, Vec<&SongPlace>> {
        let mut titles: HashMap<&str, Vec<&SongPlace>> = HashMap::new();
        for song in self.theirs.values() {
            titles.entry(&song.title).or_default().push(song);
        }
        titles
    }

    /// Folders with songs of this library.
    pub fn our_folders(&self) -> HashSet<&str> {
        self.ours
            .keys()
            .map(|rel| crate::places::song_dir(rel))
            .collect()
    }
}

/// Songs of a library kept in other folders (a backup restored on another
/// device), found again in this one: by title, artist and length when the backup
/// says them, else by the same file name in the folder of the same album. One song
/// that several could be is left as it was: its links wait for their file.
pub struct Relocated {
    /// old → new
    tracks: HashMap<String, String>,
    /// Album and artist of every song here.
    places: Vec<(String, Place)>,
}

impl Relocated {
    pub fn find<'a>(
        db: &Db,
        names: &[SongName],
        wanted: impl IntoIterator<Item = &'a str>,
    ) -> Result<Self> {
        let songs: Vec<SongPlace> = db.song_names()?.into_iter().map(SongPlace::of).collect();
        let here: HashMap<&str, &SongPlace> = songs.iter().map(|s| (s.rel.as_str(), s)).collect();
        let mut by_file: HashMap<&str, Vec<&SongPlace>> = HashMap::new();
        let mut by_title: HashMap<&str, Vec<&SongPlace>> = HashMap::new();
        for song in &songs {
            by_file.entry(&song.file).or_default().push(song);
            by_title.entry(&song.title).or_default().push(song);
        }
        let names: HashMap<&str, &SongName> =
            names.iter().map(|n| (n.rel_path.as_str(), n)).collect();
        let wanted: HashSet<&str> = wanted.into_iter().collect();
        // What this hub saw move comes first, whatever was typed meanwhile.
        let asked: Vec<String> = wanted.iter().map(|old| old.to_string()).collect();
        let seen = db.tracks_moved_from(&asked)?;
        let seen: HashMap<&str, &SongPlace> = seen
            .iter()
            .filter_map(|(old, new)| Some((old.as_str(), *here.get(new.rel_path.as_str())?)))
            .collect();
        const SEEN: PlaceScore = (true, true, true, true, (usize::MAX, usize::MAX));
        let mut claims: HashMap<&str, Vec<(PlaceScore, &str)>> = HashMap::new();
        for old in wanted {
            let place = match (names.get(old), here.get(old)) {
                (Some(name), _) => SongPlace::of((*name).clone()),
                (None, None) => SongPlace::of_path(old),
                (None, Some(_)) => continue,
            };
            if here.get(old).is_some_and(|song| !place.is_another(song)) {
                continue;
            }
            if let Some(song) = seen.get(old).filter(|song| !place.is_another(song)) {
                claims.entry(&song.rel).or_default().push((SEEN, old));
                continue;
            }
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
            places: db.track_places()?,
        })
    }

    pub fn count(&self) -> usize {
        self.tracks.len()
    }

    /// Where the song that was at `old` is.
    pub fn get(&self, old: &str) -> Option<&String> {
        self.tracks.get(old)
    }

    pub fn in_selection(&self, sel: &mut LibrarySelection) {
        moves::relocate_selection(sel, &self.tracks, &self.places);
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
    // Plectr has its records by path.
    let plectr = state.settings.get("plectr");
    let records = ["bests", "byDifficulty"].map(|kind| plectr?.get(kind)?.as_object());
    let records = records
        .into_iter()
        .flatten()
        .flat_map(|by_path| by_path.keys());
    out.extend(records.map(String::as_str));
    out
}

/// Same song and same album by name, same song, same folder, artist named in the
/// path, path in common.
type PlaceScore = (bool, bool, bool, bool, (usize, usize));

/// The same file, measured by another version of the hub.
const SAME_FILE_MS: i64 = 1000;

/// Another copy of a song can be a little longer or shorter.
const COPY_SLACK_MS: i64 = 3000;

/// A song by its path and, when known, by its names. All folded to [`words`].
#[derive(Default)]
struct SongPlace {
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

impl SongPlace {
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
    fn shares_artist(&self, song: &SongPlace) -> bool {
        fn names(place: &SongPlace) -> [&str; 2] {
            [&place.artist, &place.singer]
        }
        let met = |name| names(song).into_iter().any(|other| meet(name, other));
        names(self).into_iter().any(met)
    }

    /// By the file where it says so: in two folders with the same name the library has
    /// the same artist for both.
    fn has_same_singer(&self, song: &SongPlace) -> bool {
        fn sings(place: &SongPlace) -> &str {
            Some(place.singer.as_str())
                .filter(|name| !name.is_empty())
                .unwrap_or(&place.artist)
        }
        meet(sings(self), sings(song))
    }

    fn is_same_song(&self, song: &SongPlace) -> bool {
        !self.title.is_empty() && self.title == song.title && self.shares_artist(song)
    }

    /// As far as is known.
    fn lasts_as(&self, song: &SongPlace) -> bool {
        self.duration_ms == 0
            || song.duration_ms == 0
            || (self.duration_ms - song.duration_ms).abs() <= COPY_SLACK_MS
    }

    /// Certainly not the same. A title alone does not tell: it may have been typed in
    /// one of the two libraries, or be the name of the file.
    fn is_another(&self, song: &SongPlace) -> bool {
        let known = |place: &SongPlace| !place.artist.is_empty() || !place.singer.is_empty();
        let strangers = known(self) && known(song) && !self.shares_artist(song);
        if self.title.is_empty() || song.title.is_empty() || meet(&self.title, &song.title) {
            return strangers && !self.lasts_as(song);
        }
        let apart = (self.duration_ms - song.duration_ms).abs() > SAME_FILE_MS;
        strangers || (self.duration_ms != 0 && song.duration_ms != 0 && apart)
    }

    /// `None`: another song, or nothing but the file name in common.
    fn score(&self, song: &SongPlace) -> Option<PlaceScore> {
        if !self.lasts_as(song) || self.is_another(song) {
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

/// Whether one of `ours` is a song of the backup (by title), wherever it was.
fn knows_one(theirs: &HashMap<&str, Vec<&SongPlace>>, ours: &[&SongPlace]) -> bool {
    ours.iter().any(|song| {
        let mut alike = theirs.get(song.title.as_str()).into_iter().flatten();
        alike.any(|other| other.is_same_song(song) && other.lasts_as(song))
    })
}

/// Another edition of an album (`Death on Two Legs (Remastered)`), or other songs of it:
/// the same who sings, and no sign that it is `another` album: songs of the one of the
/// backup are here under another name, or those of here had another name there.
fn is_part_of_it(missing: &[&SongPlace], ours: &[&SongPlace], another: bool) -> bool {
    // More than any album has: a folder of everything says nothing of its songs.
    const ENOUGH: usize = 1000;
    let mut missing = missing.iter().take(ENOUGH);
    missing.any(|a| {
        ours.iter().take(ENOUGH).any(|b| {
            (meet(&a.title, &b.title) && a.shares_artist(b)) || (!another && a.has_same_singer(b))
        })
    })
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

    fn place(rel: &str, artist: &str, title: &str, ms: i64) -> SongPlace {
        SongPlace::of(SongName {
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
            SongPlace::of_path(old).score(&song).is_some()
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
            SongPlace::of(SongName {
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
        let path = SongPlace::of_path("Compilations/Hits/01 Intro.mp3");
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
