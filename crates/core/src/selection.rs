//! Per-account library selection vs global FS catalog.
//! Persisted under `data_dir/accounts/{id}/library-selection.json`.

use crate::accounts::{self, DEFAULT_ACCOUNT_ID};
use crate::db::{Album, AlbumKey, Artist, Track};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::Path;

pub const SELECTION_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LibrarySelection {
    pub version: u32,
    pub include_all: bool,
    pub artists: Vec<String>,
    pub albums: Vec<String>,
    pub tracks: Vec<String>,
}

impl Default for LibrarySelection {
    fn default() -> Self {
        Self {
            version: SELECTION_VERSION,
            include_all: false,
            artists: Vec::new(),
            albums: Vec::new(),
            tracks: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectionPatch {
    pub include_all: Option<bool>,
    pub add_artists: Option<Vec<String>>,
    pub remove_artists: Option<Vec<String>>,
    pub add_albums: Option<Vec<String>>,
    pub remove_albums: Option<Vec<String>>,
    pub add_tracks: Option<Vec<String>>,
    pub remove_tracks: Option<Vec<String>>,
}

/// `"all"` | `"empty"` | `"filter"`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionFilterMode {
    All,
    Empty,
    Filter,
}

pub fn sanitize_rel_path_for_selection(rel_path: &str) -> Option<String> {
    let normalized = rel_path
        .replace('\\', "/")
        .trim_start_matches('/')
        .trim_end_matches('/')
        .to_string();
    if normalized.is_empty() {
        return None;
    }
    for seg in normalized.split('/') {
        if seg == ".." || seg == "." || seg.is_empty() {
            return None;
        }
    }
    Some(normalized)
}

fn uniq_strings(arr: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for v in arr {
        let t = v.trim().to_string();
        if t.is_empty() {
            continue;
        }
        if seen.insert(t.clone()) {
            out.push(t);
        }
    }
    out
}

pub fn sanitize_library_selection(input: &LibrarySelection) -> LibrarySelection {
    LibrarySelection {
        version: SELECTION_VERSION,
        include_all: input.include_all,
        artists: uniq_strings(input.artists.iter().cloned())
            .into_iter()
            .take(100_000)
            .collect(),
        albums: uniq_strings(input.albums.iter().cloned())
            .into_iter()
            .filter_map(|a| sanitize_rel_path_for_selection(&a))
            .take(200_000)
            .collect(),
        tracks: uniq_strings(input.tracks.iter().cloned())
            .into_iter()
            .filter_map(|t| sanitize_rel_path_for_selection(&t))
            .take(500_000)
            .collect(),
    }
}

pub fn selection_path(data_dir: &Path, account_id: &str) -> std::path::PathBuf {
    accounts::account_library_selection_path(data_dir, account_id).unwrap_or_else(|| {
        data_dir
            .join("accounts")
            .join(DEFAULT_ACCOUNT_ID)
            .join("library-selection.json")
    })
}

/// Legacy global path (pre multi-account). Migrated by `accounts::ensure_accounts`.
pub fn legacy_global_selection_path(data_dir: &Path) -> std::path::PathBuf {
    data_dir.join("library-selection.json")
}

/// Default account always owns the full shared catalog (`includeAll`).
fn default_account_selection() -> LibrarySelection {
    LibrarySelection {
        version: SELECTION_VERSION,
        include_all: true,
        artists: Vec::new(),
        albums: Vec::new(),
        tracks: Vec::new(),
    }
}

pub fn read_library_selection(data_dir: &Path, account_id: &str) -> Result<LibrarySelection> {
    let _ = accounts::ensure_accounts(data_dir)?;
    // Shared catalog is always associated with Default — ignore any stale filter file.
    if account_id == DEFAULT_ACCOUNT_ID {
        return Ok(default_account_selection());
    }
    let path = selection_path(data_dir, account_id);
    if !path.exists() {
        return Ok(LibrarySelection::default());
    }
    let raw = fs::read_to_string(&path).with_context(|| format!("read {}", path.display()))?;
    let parsed: LibrarySelection = serde_json::from_str(&raw).unwrap_or_default();
    Ok(sanitize_library_selection(&parsed))
}

pub fn write_library_selection(
    data_dir: &Path,
    account_id: &str,
    data: &LibrarySelection,
) -> Result<LibrarySelection> {
    let _ = accounts::ensure_accounts(data_dir)?;
    // Default cannot drop to a personal subset; non-default accounts keep their selection.
    let sanitized = if account_id == DEFAULT_ACCOUNT_ID {
        default_account_selection()
    } else {
        sanitize_library_selection(data)
    };
    let path = selection_path(data_dir, account_id);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let body = serde_json::to_string_pretty(&sanitized)?;
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, &body)?;
    fs::rename(&tmp, &path)?;
    // No track changed: the account's open clients would not notice otherwise.
    crate::events::publish("library", serde_json::json!({ "accountId": account_id }));
    Ok(sanitized)
}

pub fn get_selection_filter_mode(selection: &LibrarySelection) -> SelectionFilterMode {
    if selection.include_all {
        return SelectionFilterMode::All;
    }
    let has = !selection.artists.is_empty()
        || !selection.albums.is_empty()
        || !selection.tracks.is_empty();
    if has {
        SelectionFilterMode::Filter
    } else {
        SelectionFilterMode::Empty
    }
}

/// Fingerprint of a selection that hides something (`None`: the whole library),
/// whatever the order of its entries.
fn selection_tag(sel: &LibrarySelection) -> Option<String> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    match get_selection_filter_mode(sel) {
        SelectionFilterMode::All => None,
        SelectionFilterMode::Empty => Some("0".into()),
        SelectionFilterMode::Filter => {
            let lists = [&sel.artists, &sel.albums, &sel.tracks];
            let sum = lists.iter().enumerate().fold(0u64, |acc, (kind, list)| {
                list.iter().fold(acc, |acc, entry| {
                    let mut h = DefaultHasher::new();
                    (kind, entry).hash(&mut h);
                    acc.wrapping_add(h.finish())
                })
            });
            Some(format!("{sum:016x}"))
        }
    }
}

/// Delta cursor of an account: the catalog revision and, for a selection, its
/// fingerprint. Editing the selection changes no track, so the cursor is what
/// tells a client to load its library again. Opaque to clients.
pub fn delta_cursor(revision: Option<String>, sel: &LibrarySelection) -> Option<String> {
    let revision = revision?;
    Some(match selection_tag(sel) {
        Some(tag) => format!("{revision}~{tag}"),
        None => revision,
    })
}

/// The catalog revision inside `cursor`, or `None` when it was made for
/// another selection.
pub fn cursor_revision<'a>(cursor: &'a str, sel: &LibrarySelection) -> Option<&'a str> {
    let (revision, tag) = match cursor.split_once('~') {
        Some((revision, tag)) => (revision, Some(tag)),
        None => (cursor, None),
    };
    (selection_tag(sel).as_deref() == tag).then_some(revision)
}

/// What an account sees, decided from the light [`AlbumKey`] rows.
pub struct SelectionScope {
    mode: SelectionFilterMode,
    album_ids: HashSet<i64>,
    artists: HashSet<String>,
    albums: HashSet<String>,
    tracks: HashSet<String>,
}

impl SelectionScope {
    pub fn new(sel: LibrarySelection, albums: &[AlbumKey]) -> Self {
        let mode = get_selection_filter_mode(&sel);
        let artists: HashSet<String> = sel.artists.into_iter().collect();
        let folders: HashSet<String> = sel.albums.into_iter().collect();
        let album_ids = albums
            .iter()
            .filter(|a| folders.contains(&a.folder_key) || artists.contains(&a.artist_name))
            .map(|a| a.id)
            .collect();
        Self {
            mode,
            album_ids,
            artists,
            albums: folders,
            tracks: sel.tracks.into_iter().collect(),
        }
    }

    /// Same rule as [`filter_tracks`].
    pub fn has_track(&self, rel_path: &str, album_id: Option<i64>) -> bool {
        match self.mode {
            SelectionFilterMode::All => true,
            SelectionFilterMode::Empty => false,
            SelectionFilterMode::Filter => {
                self.tracks.contains(rel_path)
                    || album_id.is_some_and(|id| self.album_ids.contains(&id))
            }
        }
    }

    /// Whether a track that is no longer indexed was in the selection. Its
    /// album row may be gone too: the path says artist and album folder.
    pub fn had_path(&self, rel_path: &str) -> bool {
        match self.mode {
            SelectionFilterMode::All => true,
            SelectionFilterMode::Empty => false,
            SelectionFilterMode::Filter => {
                self.tracks.contains(rel_path)
                    || rel_path
                        .split_once('/')
                        .is_some_and(|(artist, _)| self.artists.contains(artist))
                    || rel_path
                        .match_indices('/')
                        .any(|(end, _)| self.albums.contains(&rel_path[..end]))
            }
        }
    }
}

/// Catalog keys available for validating patch add operations.
pub struct CatalogKeys {
    pub artist_names: HashSet<String>,
    pub album_folder_keys: HashSet<String>,
    /// folder_key → artist name
    pub album_artist: std::collections::HashMap<String, String>,
    /// artist name → folder_keys
    pub artist_albums: std::collections::HashMap<String, Vec<String>>,
}

impl CatalogKeys {
    pub fn from_albums_and_artists(artists: &[Artist], albums: &[Album]) -> Self {
        let artist_names: HashSet<String> = artists.iter().map(|a| a.name.clone()).collect();
        let mut album_folder_keys = HashSet::new();
        let mut album_artist = std::collections::HashMap::new();
        let mut artist_albums: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::new();
        for al in albums {
            album_folder_keys.insert(al.folder_key.clone());
            album_artist.insert(al.folder_key.clone(), al.artist_name.clone());
            artist_albums
                .entry(al.artist_name.clone())
                .or_default()
                .push(al.folder_key.clone());
        }
        Self {
            artist_names,
            album_folder_keys,
            album_artist,
            artist_albums,
        }
    }
}

/// Apply removeAlbums: drop album; if artist was fully selected, demote to
/// remaining albums (parity with old `removeAlbumsFromSelectionSets`).
pub fn remove_albums_from_selection_sets(
    keys: &CatalogKeys,
    artists: &mut HashSet<String>,
    albums: &mut HashSet<String>,
    remove_raw: &[String],
) {
    for raw in remove_raw {
        let Some(rel) = sanitize_rel_path_for_selection(raw) else {
            continue;
        };
        albums.remove(&rel);
        let Some(aid) = keys.album_artist.get(&rel).cloned() else {
            continue;
        };
        if aid.is_empty() || !artists.contains(&aid) {
            continue;
        }
        artists.remove(&aid);
        if let Some(others) = keys.artist_albums.get(&aid) {
            for orp in others {
                if orp == &rel {
                    continue;
                }
                if keys.album_folder_keys.contains(orp) {
                    albums.insert(orp.clone());
                }
            }
        }
    }
}

pub fn merge_selection_patch(
    cur: &LibrarySelection,
    patch: &SelectionPatch,
    keys: &CatalogKeys,
) -> LibrarySelection {
    let mut cur = sanitize_library_selection(cur);

    if patch.include_all == Some(true) {
        return sanitize_library_selection(&LibrarySelection {
            version: SELECTION_VERSION,
            include_all: true,
            artists: Vec::new(),
            albums: Vec::new(),
            tracks: Vec::new(),
        });
    } else if patch.include_all == Some(false) {
        cur.include_all = false;
    }

    if cur.include_all {
        return cur;
    }

    let mut artists: HashSet<String> = cur.artists.iter().cloned().collect();
    let mut albums: HashSet<String> = cur.albums.iter().cloned().collect();
    let mut tracks: HashSet<String> = cur.tracks.iter().cloned().collect();

    if let Some(add) = &patch.add_artists {
        for a in add {
            let id = a.trim();
            if !id.is_empty() && keys.artist_names.contains(id) {
                artists.insert(id.to_string());
            }
        }
    }
    if let Some(rem) = &patch.remove_artists {
        for a in rem {
            let id = a.trim();
            if !id.is_empty() {
                artists.remove(id);
            }
        }
    }
    if let Some(add) = &patch.add_albums {
        for raw in add {
            if let Some(rel) = sanitize_rel_path_for_selection(raw) {
                if keys.album_folder_keys.contains(&rel) {
                    albums.insert(rel);
                }
            }
        }
    }
    if let Some(rem) = &patch.remove_albums {
        remove_albums_from_selection_sets(keys, &mut artists, &mut albums, rem);
    }
    if let Some(add) = &patch.add_tracks {
        for raw in add {
            if let Some(rel) = sanitize_rel_path_for_selection(raw) {
                tracks.insert(rel);
            }
        }
    }
    if let Some(rem) = &patch.remove_tracks {
        for raw in rem {
            if let Some(rel) = sanitize_rel_path_for_selection(raw) {
                tracks.remove(&rel);
            }
        }
    }

    sanitize_library_selection(&LibrarySelection {
        version: SELECTION_VERSION,
        include_all: false,
        artists: artists.into_iter().collect(),
        albums: albums.into_iter().collect(),
        tracks: tracks.into_iter().collect(),
    })
}

pub fn filter_albums(albums: Vec<Album>, sel: &LibrarySelection) -> Vec<Album> {
    match get_selection_filter_mode(sel) {
        SelectionFilterMode::All => albums,
        SelectionFilterMode::Empty => Vec::new(),
        SelectionFilterMode::Filter => {
            let artist_set: HashSet<&str> = sel.artists.iter().map(|s| s.as_str()).collect();
            let album_set: HashSet<&str> = sel.albums.iter().map(|s| s.as_str()).collect();
            albums
                .into_iter()
                .filter(|a| {
                    album_set.contains(a.folder_key.as_str())
                        || artist_set.contains(a.artist_name.as_str())
                })
                .collect()
        }
    }
}

pub fn filter_tracks<T: AsRef<Track>>(
    tracks: Vec<T>,
    albums: &[Album],
    sel: &LibrarySelection,
) -> Vec<T> {
    match get_selection_filter_mode(sel) {
        SelectionFilterMode::All => tracks,
        SelectionFilterMode::Empty => Vec::new(),
        SelectionFilterMode::Filter => {
            let album_ids: HashSet<i64> = albums.iter().map(|a| a.id).collect();
            let track_set: HashSet<&str> = sel.tracks.iter().map(|s| s.as_str()).collect();
            tracks
                .into_iter()
                .filter(|t| {
                    let t = t.as_ref();
                    track_set.contains(t.rel_path.as_str())
                        || t.album_id
                            .map(|id| album_ids.contains(&id))
                            .unwrap_or(false)
                })
                .collect()
        }
    }
}

/// Library counters for one account's selection (parity legacy
/// `filterLibraryIndexBySelection` stats): only albums with at least one
/// visible track and artists with at least one visible album count.
pub fn selection_stats(
    albums: &[Album],
    tracks: &[crate::db::LibraryTrack],
    artist_count_all: i64,
    sel: &LibrarySelection,
    stats: &mut crate::db::LibraryStats,
) {
    let mode = get_selection_filter_mode(sel);
    let (albums, tracks): (Vec<&Album>, Vec<&crate::db::LibraryTrack>) = match mode {
        SelectionFilterMode::All => (albums.iter().collect(), tracks.iter().collect()),
        SelectionFilterMode::Empty => (Vec::new(), Vec::new()),
        SelectionFilterMode::Filter => {
            let visible = filter_albums(albums.to_vec(), sel);
            let ids: HashSet<i64> = visible.iter().map(|a| a.id).collect();
            let kept: Vec<&crate::db::LibraryTrack> =
                filter_tracks(tracks.iter().collect::<Vec<_>>(), &visible, sel);
            let with_tracks: HashSet<i64> = kept.iter().filter_map(|t| t.album_id).collect();
            (
                albums
                    .iter()
                    .filter(|a| ids.contains(&a.id) && with_tracks.contains(&a.id))
                    .collect(),
                kept,
            )
        }
    };
    let artists: HashSet<&str> = albums.iter().map(|a| a.artist_name.as_str()).collect();
    stats.track_count = tracks.len() as i64;
    stats.album_count = albums.len() as i64;
    stats.artist_count = if mode == SelectionFilterMode::All {
        artist_count_all
    } else {
        artists.len() as i64
    };
    use crate::db::quality;
    stats.albums_without_cover = albums
        .iter()
        .filter(|a| quality::album_missing_cover(a))
        .count() as i64;
    stats.albums_without_meta = albums
        .iter()
        .filter(|a| quality::album_missing_meta(a))
        .count() as i64;
    stats.tracks_without_meta = tracks
        .iter()
        .filter(|t| quality::track_missing_meta(&t.genres, t.release_date.as_deref()))
        .count() as i64;
    stats.loose_album_count = albums.iter().filter(|a| a.loose).count() as i64;
    stats.genre_count = tracks
        .iter()
        .flat_map(|t| t.genres.iter().map(|g| crate::db::text::genre_key(g)))
        .collect::<HashSet<_>>()
        .len() as i64;
}

pub fn filter_artists<T: AsRef<Track>>(
    artists: Vec<Artist>,
    albums: &[Album],
    tracks: &[T],
    sel: &LibrarySelection,
) -> Vec<Artist> {
    match get_selection_filter_mode(sel) {
        SelectionFilterMode::All => artists,
        SelectionFilterMode::Empty => Vec::new(),
        SelectionFilterMode::Filter => {
            let artist_set: HashSet<&str> = sel.artists.iter().map(|s| s.as_str()).collect();
            let album_artist_names: HashSet<&str> =
                albums.iter().map(|a| a.artist_name.as_str()).collect();
            let track_artist_names: HashSet<&str> = tracks
                .iter()
                .map(|t| t.as_ref().artist_name.as_str())
                .collect();
            artists
                .into_iter()
                .filter(|a| {
                    artist_set.contains(a.name.as_str())
                        || album_artist_names.contains(a.name.as_str())
                        || track_artist_names.contains(a.name.as_str())
                })
                .map(|mut a| {
                    // Recount from filtered albums/tracks for accurate UI badges.
                    let ac = albums.iter().filter(|al| al.artist_name == a.name).count() as i64;
                    let tc = tracks
                        .iter()
                        .filter(|t| t.as_ref().artist_name == a.name)
                        .count() as i64;
                    a.album_count = ac;
                    a.track_count = tc;
                    a
                })
                .filter(|a| a.album_count > 0 || a.track_count > 0)
                .collect()
        }
    }
}
