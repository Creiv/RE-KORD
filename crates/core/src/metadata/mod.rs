//! External metadata providers + album/track/artwork apply.
//!
//! Rules shared by every fetch:
//! - a provider hit is used only when it really is our track / album
//!   ([`matching`]); when nothing passes the result is `no_match` /
//!   `no_metadata_found` and nothing is written;
//! - fields a person edited are never replaced (DB `user_fields` via
//!   [`Db::apply_track_meta`] / [`Db::apply_album_meta`], sidecar
//!   `userEdited`), and a track title is only replaced while it is still the
//!   file-name title;
//! - a field a person emptied counts as edited, and only a fetch asked for
//!   with `fill_removed` may fill it;
//! - lyrics only come from lyric sources (LRCLIB) and are saved explicitly;
//! - sidecar writes are atomic and serialized per file ([`sidecar`]).

pub mod artwork;
pub mod discogs;
pub mod entity_search;
pub mod error;
pub mod genres;
pub mod http;
pub mod jsre;
pub mod matching;
pub mod providers;
pub mod sidecar;
pub mod text;

use crate::config::AppConfig;
use crate::db::{field, CuratedAlbumMeta, CuratedTrackMeta, CuratedWrite, Db};
use crate::layout::LOOSE_ALBUM_FOLDER;
use crate::path_util::{join_under_root, safe_rel_path, under_root};
use anyhow::Result;
use error::{MetaError, SourceError};
use matching::{album_name_is_folder_name, sanitize_expected_track_count, AlbumQuery, TrackQuery};
use providers::{
    check_release_matches_folder, discogs_fetch_release, discogs_search_releases,
    fetch_album_meta_for, fetch_track_lyrics_lrclib, match_track_meta, resolve_album_tracklist,
    AlbumTracklist, DiscogsReleaseCandidate, FetchedAlbumMeta, FetchedTrackMeta, KnownRelease,
    ALBUM_TITLE_CONFIDENT,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sidecar::{
    mark_emptied, mark_user_edited, row_emptied, row_user_edited, unmark_user_edited, FILE_TRACK,
};
use std::fs;
use std::path::{Path, PathBuf};

pub use artwork::{
    apply_artwork_url, search_artwork, search_artwork_detailed, upload_artwork, ArtworkHit,
    ArtworkSearchResult,
};
pub use text::{prepare_track_title_for_meta, sanitize_local_track_title_display};

/// What a person saves of an album: a field left out stays as it is, an empty
/// one is removed for good. An empty title goes back to the album's own.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AlbumMetaPatch {
    pub title: Option<String>,
    pub release_date: Option<String>,
    pub genre: Option<String>,
    pub label: Option<String>,
    pub country: Option<String>,
    pub musicbrainz_release_id: Option<String>,
}

/// The same for a track; a number is removed with 0.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TrackMetaPatch {
    pub title: Option<String>,
    pub release_date: Option<String>,
    pub genre: Option<String>,
    pub lyrics: Option<String>,
    pub track_number: Option<i64>,
    pub disc_number: Option<i64>,
    pub source: Option<String>,
    pub url: Option<String>,
}

/// Options of an album fetch.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumFetchOptions {
    /// Replace the album name with the fetched title even when it is not
    /// just the folder name (still never over a name a person typed).
    #[serde(default)]
    pub overwrite_title: bool,
    /// Also fill what a person had emptied: they ask for this fetch.
    #[serde(default)]
    pub fill_removed: bool,
}

const AUDIO_EXTS: &[&str] = &[
    "mp3", "flac", "m4a", "aac", "ogg", "opus", "wav", "wma", "webm",
];

fn is_audio_file(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| AUDIO_EXTS.iter().any(|x| e.eq_ignore_ascii_case(x)))
        .unwrap_or(false)
}

pub(crate) fn audio_files(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().is_file())
                .filter_map(|e| e.file_name().to_str().map(str::to_string))
                .filter(|n| is_audio_file(n))
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| crate::db::nat_cmp(a, b));
    out
}

/// Where an album keeps its cover and sidecars: its folder, or what stands for
/// it when albums come from the tags ([`crate::places`]).
fn album_dir(music_root: &Path, db: &Db, album_path: &str) -> Result<PathBuf> {
    let rel = safe_rel_path(album_path).map_err(|_| MetaError::invalid_path().err())?;
    if rel.is_empty() {
        return Err(MetaError::album_path_required().err());
    }
    if db.grouped_by_tags() {
        return crate::places::album_home(db, music_root, &rel)?
            .ok_or_else(|| MetaError::album_not_found().err());
    }
    let abs = join_under_root(music_root, &rel).map_err(|_| MetaError::invalid_path().err())?;
    if !abs.is_dir() || !under_root(&abs, music_root) {
        return Err(MetaError::album_not_found().err());
    }
    Ok(abs)
}

/// Path in the library and file name of every song of an album.
fn album_songs(db: &Db, dir: &Path, album_rel: &str) -> Vec<(String, String)> {
    if db.grouped_by_tags() {
        let tracks = db.tracks_by_album_folder(album_rel).unwrap_or_default();
        return tracks
            .into_iter()
            .map(|t| {
                let name = t.rel_path.rsplit('/').next().unwrap_or(&t.rel_path);
                (t.rel_path.clone(), name.to_string())
            })
            .collect();
    }
    audio_files(dir)
        .into_iter()
        .map(|f| (format!("{album_rel}/{f}"), f))
        .collect()
}

fn track_file(music_root: &Path, rel_path: &str) -> Result<(String, PathBuf)> {
    let rel = safe_rel_path(rel_path).map_err(|_| MetaError::invalid_path().err())?;
    let abs = join_under_root(music_root, &rel).map_err(|_| MetaError::invalid_path().err())?;
    if rel.is_empty() || !abs.is_file() || !under_root(&abs, music_root) {
        return Err(MetaError::track_not_found().err());
    }
    Ok((rel, abs))
}

fn file_stem(file_name: &str) -> &str {
    match file_name.rsplit_once('.') {
        Some((stem, ext)) if AUDIO_EXTS.iter().any(|e| ext.eq_ignore_ascii_case(e)) => stem,
        _ => file_name,
    }
}

/// Leading track number of a file name ("03 - x", "3. x", "103 x" → 3 on disc 1 is not guessed).
fn leading_number(stem: &str) -> Option<i64> {
    let digits: String = stem.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || digits.len() > 3 {
        return None;
    }
    let rest = &stem[digits.len()..];
    if !rest.is_empty() && !rest.starts_with([' ', '-', '.', '_', ')', '–', '—']) {
        return None;
    }
    digits.parse().ok().filter(|n| *n > 0)
}

/// `user_fields` bit mask of a track / album row (0 when unknown).
fn db_user_fields(db: &Db, table: &str, key_col: &str, key: &str) -> i64 {
    db_field_mask(db, "user_fields", table, key_col, key)
}

fn db_field_mask(db: &Db, mask: &str, table: &str, key_col: &str, key: &str) -> i64 {
    let sql = format!("SELECT {mask} FROM {table} WHERE {key_col} = ?1");
    db.with_conn(|c| {
        Ok(c.query_row(&sql, [key], |r| r.get::<_, i64>(0))
            .unwrap_or(0))
    })
    .unwrap_or(0)
}

/// What a saved form says about one field.
#[derive(Debug, Clone, PartialEq)]
enum FieldEdit {
    Keep,
    Set(Value),
    /// Emptied: the value goes and stays away (a title: back to the file's).
    Clear,
}

impl FieldEdit {
    /// `had`: there is a value to remove. Forms send every box with each
    /// save, and one that was blank all along says nothing.
    fn text(sent: Option<&str>, had: bool) -> Self {
        match sent.map(str::trim) {
            None => Self::Keep,
            Some("") if had => Self::Clear,
            Some("") => Self::Keep,
            Some(v) => Self::Set(json!(v)),
        }
    }

    fn number(sent: Option<i64>, had: bool) -> Self {
        match sent {
            Some(n) if n > 0 => Self::Set(json!(n)),
            Some(_) if had => Self::Clear,
            _ => Self::Keep,
        }
    }

    fn as_text(&self) -> Option<String> {
        match self {
            Self::Set(Value::String(s)) => Some(s.clone()),
            _ => None,
        }
    }

    fn as_number(&self) -> Option<i64> {
        match self {
            Self::Set(v) => v.as_i64(),
            _ => None,
        }
    }

    /// `bit` when the field was emptied.
    fn removed(&self, bit: i64) -> i64 {
        if *self == Self::Clear {
            bit
        } else {
            0
        }
    }
}

fn has_text(v: Option<&str>) -> bool {
    v.is_some_and(|s| !s.trim().is_empty())
}

/// A genre the lists show ("Other" and the like count as none).
fn has_genre(v: Option<&str>) -> bool {
    v.is_some_and(|g| !crate::db::text::split_genres(g).is_empty())
}

/// Put what a person saved into a sidecar row, marked `userEdited`.
fn write_edits(row: &mut serde_json::Map<String, Value>, edits: &[(&str, &FieldEdit)]) {
    for (key, edit) in edits {
        match edit {
            FieldEdit::Keep => {}
            FieldEdit::Set(v) => {
                row.insert((*key).to_string(), v.clone());
                mark_user_edited(row, &[key]);
            }
            FieldEdit::Clear => mark_emptied(row, key),
        }
    }
}

fn skip(field: &str, reason: &str) -> Value {
    json!({ "field": field, "reason": reason })
}

// ---------------------------------------------------------------------------
// Sidecars
// ---------------------------------------------------------------------------

/// Album sidecar after a fetch: fields a person edited are kept (those they
/// emptied too, unless `fill_removed`), the title only when `apply_title`, the
/// fetched title is kept as `fetchedTitle`.
fn merge_album_sidecar(
    dir: &Path,
    meta: &FetchedAlbumMeta,
    apply_title: bool,
    fill_removed: bool,
    tracklist: &[discogs::DiscogsTrackEntry],
    local_tracks: usize,
) -> Result<Value> {
    sidecar::mutate_album(dir, |obj| {
        let row = Value::Object(obj.clone());
        let mut set = |key: &str, v: Option<Value>| {
            if let Some(v) = v.filter(|v| !v.is_null()) {
                if fill_removed && row_emptied(&row, key) {
                    unmark_user_edited(obj, key);
                    obj.insert(key.into(), v);
                } else if !row_user_edited(&row, key) {
                    obj.insert(key.into(), v);
                }
            }
        };
        if apply_title {
            set("title", meta.title.as_ref().map(|t| json!(t)));
        }
        set("fetchedTitle", meta.title.as_ref().map(|t| json!(t)));
        set("releaseDate", meta.release_date.as_ref().map(|v| json!(v)));
        set("genre", meta.genre.as_ref().map(|v| json!(v)));
        set("label", meta.label.as_ref().map(|v| json!(v)));
        set("country", meta.country.as_ref().map(|v| json!(v)));
        set(
            "musicbrainzReleaseId",
            meta.musicbrainz_release_id.as_ref().map(|v| json!(v)),
        );
        set(
            "discogsReleaseId",
            meta.discogs_release_id.as_ref().map(|v| json!(v)),
        );
        set("discogsUri", meta.discogs_uri.as_ref().map(|v| json!(v)));
        set(
            "discogsExtra",
            meta.discogs_extra
                .as_ref()
                .and_then(|e| serde_json::to_value(e).ok()),
        );
        set("source", meta.source.as_ref().map(|v| json!(v)));
        match meta.expected_track_count {
            Some(n) => {
                obj.insert("expectedTrackCount".into(), json!(n));
            }
            None => {
                // Drop a stored count that contradicts the folder (old bad match).
                let stored = obj.get("expectedTrackCount").and_then(Value::as_i64);
                if stored.is_some() && sanitize_expected_track_count(stored, local_tracks).is_none()
                {
                    obj.remove("expectedTrackCount");
                    obj.remove("expectedTracks");
                }
            }
        }
        if !tracklist.is_empty() && meta.expected_track_count.is_some() {
            obj.insert(
                "expectedTracks".into(),
                json!(tracklist
                    .iter()
                    .map(|t| json!({"disc": t.disc, "position": t.position, "title": t.title}))
                    .collect::<Vec<_>>()),
            );
        }
        obj.insert("fetchedAt".into(), json!(chrono::Utc::now().to_rfc3339()));
        Ok((true, Value::Object(obj.clone())))
    })
}

/// Merge what a fetch found into one file's entry of `kord-trackinfo.json`:
/// fields a person edited are kept, those they emptied too unless
/// `fill_removed`.
fn merge_track_sidecar(
    album_dir: &Path,
    filename: &str,
    meta: &FetchedTrackMeta,
    fill_removed: bool,
) -> Result<()> {
    edit_track_row(album_dir, filename, |e| {
        let before = Value::Object(e.clone());
        let mut written = false;
        let fields: [(&str, Value); 6] = [
            ("title", json!(meta.title)),
            ("releaseDate", json!(meta.release_date)),
            ("genre", json!(meta.genre)),
            ("lyrics", json!(meta.lyrics)),
            ("trackNumber", json!(meta.track_number)),
            ("discNumber", json!(meta.disc_number)),
        ];
        for (key, v) in fields {
            let refill = fill_removed && row_emptied(&before, key);
            if v.is_null() || (!refill && row_user_edited(&before, key)) {
                continue;
            }
            if refill {
                unmark_user_edited(e, key);
            }
            e.insert(key.to_string(), v);
            written = true;
        }
        if let Some(s) = meta.source.as_ref().filter(|_| written) {
            e.insert("source".into(), json!(s));
        }
        if let Some(u) = &meta.url {
            e.insert("url".into(), json!(u));
        }
    })
}

/// Read-modify-write one file's entry of `kord-trackinfo.json`.
fn edit_track_row(
    album_dir: &Path,
    filename: &str,
    f: impl FnOnce(&mut serde_json::Map<String, Value>),
) -> Result<()> {
    sidecar::mutate_tracks(album_dir, |obj| {
        let entry = obj.entry(filename.to_string()).or_insert_with(|| json!({}));
        if !entry.is_object() {
            *entry = json!({});
        }
        let e = entry.as_object_mut().expect("object ensured above");
        f(e);
        e.insert("fetchedAt".into(), json!(chrono::Utc::now().to_rfc3339()));
        Ok((true, ()))
    })
}

fn track_sidecar_row(album_dir: &Path, filename: &str) -> Value {
    sidecar::read_object(&sidecar::track_read_path(album_dir))
        .get(filename)
        .cloned()
        .unwrap_or_else(|| json!({}))
}

// ---------------------------------------------------------------------------
// Album
// ---------------------------------------------------------------------------

fn album_names(db: &Db, rel: &str) -> (Option<crate::db::Album>, String) {
    let folder = rel.rsplit('/').next().unwrap_or(rel).to_string();
    let album = db
        .list_albums()
        .ok()
        .and_then(|list| list.into_iter().find(|a| a.folder_key == rel));
    (album, folder)
}

/// Album fetch with the default options (title kept unless it is the folder
/// name and the match is confident).
pub async fn album_info_fetch(
    cfg: &AppConfig,
    music_root: &Path,
    db: &Db,
    album_path: &str,
    artist: Option<&str>,
    album: Option<&str>,
) -> Result<Value> {
    album_info_fetch_with(
        cfg,
        music_root,
        db,
        album_path,
        artist,
        album,
        &AlbumFetchOptions::default(),
    )
    .await
}

/// Fetch album metadata and apply it (see the module rules). The response
/// carries `meta` (what was fetched), `titleApplied`, `confidence`,
/// `expectedTracks`, `skipped` and per-source `errors`.
pub async fn album_info_fetch_with(
    cfg: &AppConfig,
    music_root: &Path,
    db: &Db,
    album_path: &str,
    artist: Option<&str>,
    album: Option<&str>,
    opts: &AlbumFetchOptions,
) -> Result<Value> {
    let dir = album_dir(music_root, db, album_path)?;
    let rel = safe_rel_path(album_path)?;
    let (db_album, folder) = album_names(db, &rel);
    let artist_name = artist
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            db_album
                .as_ref()
                .map(|a| a.artist_name.clone())
                .filter(|s| !s.trim().is_empty())
        })
        .or_else(|| rel.split('/').next().map(str::to_string))
        .unwrap_or_default();
    let current_name = db_album
        .as_ref()
        .map(|a| a.name.clone())
        .unwrap_or_else(|| folder.clone());
    let album_name = album
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| current_name.clone());
    let local_tracks = album_songs(db, &dir, &rel).len();
    let q = AlbumQuery {
        artist: artist_name.clone(),
        album: album_name.clone(),
        local_track_count: local_tracks,
    };
    let outcome = fetch_album_meta_for(cfg, &q).await?;
    let fetched = outcome.meta.clone();

    let mut skipped = Vec::new();
    let side = sidecar::read_object(&sidecar::album_read_path(&dir));
    let user_bits = db_user_fields(db, "albums", "folder_key", &rel);
    let title_user = user_bits & field::TITLE != 0
        || (row_user_edited(&side, "title") && !(opts.fill_removed && row_emptied(&side, "title")));
    let fetched_title = fetched.title.clone().filter(|t| !t.trim().is_empty());
    let title_changes = fetched_title
        .as_deref()
        .is_some_and(|t| t.trim() != current_name.trim());
    let apply_title = if !title_changes {
        false
    } else if title_user {
        skipped.push(skip("title", "user_edited"));
        false
    } else if opts.overwrite_title {
        true
    } else if !album_name_is_folder_name(&current_name, &folder) {
        skipped.push(skip("title", "curated_title"));
        false
    } else if outcome.confidence < ALBUM_TITLE_CONFIDENT {
        skipped.push(skip("title", "low_confidence"));
        false
    } else {
        true
    };

    let mut to_db = fetched.clone();
    if !apply_title {
        to_db.title = None;
    }
    if let (Some(cur), Some(new)) = (
        db_album.as_ref().and_then(|a| a.genre.as_deref()),
        to_db.genre.as_deref(),
    ) {
        if !crate::db::should_replace_genre(Some(cur), Some(new)) {
            skipped.push(skip("genre", "kept_current"));
            to_db.genre = None;
        }
    }
    if fetched.expected_track_count.is_none() && local_tracks > 0 {
        skipped.push(skip("expectedTrackCount", "contradicts_local_tracks"));
    }
    let sidecar_json = merge_album_sidecar(
        &dir,
        &to_db,
        apply_title,
        opts.fill_removed,
        &outcome.tracklist,
        local_tracks,
    )?;
    if opts.fill_removed {
        db.reopen_emptied_album(&rel, album_fields_in(&to_db))?;
    }
    db.apply_album_meta(&rel, &to_db)?;
    clear_contradicting_expected_count(db, &rel, local_tracks);
    Ok(json!({
        "ok": true,
        "albumPath": rel,
        "meta": fetched,
        "titleApplied": apply_title,
        "confidence": outcome.confidence,
        "expectedTracks": outcome.tracklist,
        "localTrackCount": local_tracks,
        "skipped": skipped,
        "errors": outcome.errors,
        "album": sidecar_json,
    }))
}

/// `db::field` bits of what a fetch found for an album (not its title).
fn album_fields_in(meta: &FetchedAlbumMeta) -> i64 {
    [
        (&meta.release_date, field::RELEASE_DATE),
        (&meta.genre, field::GENRE),
        (&meta.label, field::LABEL),
        (&meta.country, field::COUNTRY),
        (&meta.musicbrainz_release_id, field::MUSICBRAINZ),
    ]
    .iter()
    .filter(|(value, _)| has_text(value.as_deref()))
    .fold(0, |mask, (_, bit)| mask | bit)
}

/// Clear `albums.expected_track_count` when it contradicts the folder
/// (e.g. 1 from a single matched to an 8-track album).
fn clear_contradicting_expected_count(db: &Db, folder_key: &str, local: usize) {
    let _ = db.with_conn(|c| {
        let cur: Option<i64> = c
            .query_row(
                "SELECT expected_track_count FROM albums WHERE folder_key = ?1",
                [folder_key],
                |r| r.get(0),
            )
            .unwrap_or(None);
        if cur.is_some() && sanitize_expected_track_count(cur, local).is_none() {
            c.execute(
                "UPDATE albums SET expected_track_count = NULL WHERE folder_key = ?1",
                [folder_key],
            )?;
        }
        Ok(())
    });
}

/// Manual album save (a person typed it: marked `userEdited`, wins in DB).
/// See [`AlbumMetaPatch`] for what an empty field does. The album's genre is
/// also its tracks': a new one replaces theirs, an emptied one is taken away
/// from them (they keep the genres the album did not have).
pub fn album_info_save(
    music_root: &Path,
    db: &Db,
    album_path: &str,
    patch: AlbumMetaPatch,
) -> Result<Value> {
    let dir = album_dir(music_root, db, album_path)?;
    let rel = safe_rel_path(album_path)?;
    let (album, _) = album_names(db, &rel);
    let side = sidecar::read_object(&sidecar::album_read_path(&dir));
    // An album the catalog does not know yet: what the form says goes.
    let had = |value: fn(&crate::db::Album) -> Option<&str>| {
        album.as_ref().is_none_or(|a| has_text(value(a)))
    };
    let mut patch = patch;
    patch.genre = patch
        .genre
        .map(|g| genres::normalize_genre_string(&g).unwrap_or_default());
    let own_title = has_text(side.get("title").and_then(Value::as_str))
        || field::TITLE
            & db_field_mask(
                db,
                "edited_fields | user_fields",
                "albums",
                "folder_key",
                &rel,
            )
            != 0;
    let title = FieldEdit::text(patch.title.as_deref(), own_title);
    let date = FieldEdit::text(
        patch.release_date.as_deref(),
        had(|a| a.release_date.as_deref()),
    );
    let old_genre = album.as_ref().and_then(|a| a.genre.clone());
    let genre = FieldEdit::text(
        patch.genre.as_deref(),
        album.is_none() || has_genre(old_genre.as_deref()),
    );
    let label = FieldEdit::text(patch.label.as_deref(), had(|a| a.label.as_deref()));
    let country = FieldEdit::text(patch.country.as_deref(), had(|a| a.country.as_deref()));
    let release_id = FieldEdit::text(
        patch.musicbrainz_release_id.as_deref(),
        had(|a| a.musicbrainz_release_id.as_deref()),
    );
    let sidecar_json = sidecar::mutate_album(&dir, |obj| {
        let edits = [
            ("title", &title),
            ("releaseDate", &date),
            ("genre", &genre),
            ("label", &label),
            ("country", &country),
        ];
        write_edits(obj, &edits);
        match &release_id {
            // Looked up, not typed: a later fetch may correct it.
            FieldEdit::Set(v) => {
                unmark_user_edited(obj, "musicbrainzReleaseId");
                obj.insert("musicbrainzReleaseId".into(), v.clone());
            }
            edit => write_edits(obj, &[("musicbrainzReleaseId", edit)]),
        }
        obj.insert("editedAt".into(), json!(chrono::Utc::now().to_rfc3339()));
        Ok((true, Value::Object(obj.clone())))
    })?;
    db.apply_curated_album(
        &rel,
        &CuratedAlbumMeta {
            title: title.as_text(),
            release_date: date.as_text(),
            genre: genre.as_text(),
            label: label.as_text(),
            country: country.as_text(),
            musicbrainz_release_id: release_id.as_text(),
            removed_mask: date.removed(field::RELEASE_DATE)
                | genre.removed(field::GENRE)
                | label.removed(field::LABEL)
                | country.removed(field::COUNTRY)
                | release_id.removed(field::MUSICBRAINZ),
            ..Default::default()
        },
        CuratedWrite::User,
    )?;
    if title == FieldEdit::Clear {
        db.reset_album_title(&rel)?;
    }
    match &genre {
        FieldEdit::Set(Value::String(g)) => db.set_album_tracks_genre(&rel, g)?,
        FieldEdit::Clear => {
            take_genre_from_tracks(music_root, db, &rel, old_genre.as_deref().unwrap_or(""))?
        }
        _ => {}
    }
    let meta = FetchedAlbumMeta {
        ok: true,
        title: patch.title,
        release_date: patch.release_date,
        genre: patch.genre.filter(|g| !g.is_empty()),
        label: patch.label,
        country: patch.country,
        source: Some("manual".into()),
        musicbrainz_release_id: patch.musicbrainz_release_id,
        ..Default::default()
    };
    Ok(json!({
        "albumPath": rel,
        "meta": meta,
        "album": sidecar_json,
        // As the lists show it from now on.
        "libraryAlbum": album_names(db, &rel).0,
    }))
}

/// The album's `genre` was emptied: its tracks lose it too.
fn take_genre_from_tracks(music_root: &Path, db: &Db, album_rel: &str, genre: &str) -> Result<()> {
    use crate::db::text::{genre_key, split_genres};
    let gone: Vec<String> = split_genres(genre).iter().map(|g| genre_key(g)).collect();
    for track in db.tracks_by_album_folder(album_rel)? {
        let had = split_genres(track.genre.as_deref().unwrap_or(""));
        let left: Vec<String> = had
            .iter()
            .filter(|g| !gone.contains(&genre_key(g)))
            .cloned()
            .collect();
        if left.len() == had.len() {
            continue;
        }
        let patch = TrackMetaPatch {
            genre: Some(left.join("; ")),
            ..Default::default()
        };
        if let Err(e) = track_info_save(music_root, db, &track.rel_path, patch, false) {
            tracing::warn!(error = %e, rel = %track.rel_path, "album genre not taken from the track");
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Tracks
// ---------------------------------------------------------------------------

/// Album context shared by the tracks of one album fetch.
struct AlbumCtx {
    artist: String,
    album: String,
    tracklist: Option<AlbumTracklist>,
    errors: Vec<SourceError>,
}

async fn album_ctx(cfg: &AppConfig, music_root: &Path, db: &Db, album_rel: &str) -> AlbumCtx {
    let (db_album, folder) = album_names(db, album_rel);
    let artist = db_album
        .as_ref()
        .map(|a| a.artist_name.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| album_rel.split('/').next().unwrap_or("").to_string());
    let album = db_album
        .as_ref()
        .map(|a| a.name.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(folder);
    let mut ctx = AlbumCtx {
        artist,
        album,
        tracklist: None,
        errors: Vec::new(),
    };
    if !crate::path_util::rel_path_looks_like_album_folder(album_rel) {
        return ctx;
    }
    let Ok(dir) = album_dir(music_root, db, album_rel) else {
        return ctx;
    };
    let side = sidecar::read_object(&sidecar::album_read_path(&dir));
    // A stored tracklist from an earlier album fetch.
    if let Some(rows) = side.get("expectedTracks").and_then(Value::as_array) {
        let entries: Vec<discogs::DiscogsTrackEntry> = rows
            .iter()
            .filter_map(|r| {
                let title = r.get("title").and_then(Value::as_str)?.trim().to_string();
                (!title.is_empty()).then(|| discogs::DiscogsTrackEntry {
                    disc: r.get("disc").and_then(Value::as_i64).unwrap_or(1),
                    position: r.get("position").and_then(Value::as_i64),
                    title,
                    duration_ms: None,
                })
            })
            .collect();
        if !entries.is_empty() {
            ctx.tracklist = Some(AlbumTracklist {
                source: side
                    .get("source")
                    .and_then(Value::as_str)
                    .unwrap_or("album")
                    .to_string(),
                entries,
                release_date: side
                    .get("releaseDate")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                genre: None,
                url: side
                    .get("discogsUri")
                    .and_then(Value::as_str)
                    .map(str::to_string),
            });
            return ctx;
        }
    }
    let known = KnownRelease {
        discogs_release_id: side
            .get("discogsReleaseId")
            .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok())),
        musicbrainz_release_id: side
            .get("musicbrainzReleaseId")
            .and_then(Value::as_str)
            .map(str::to_string),
    };
    let q = AlbumQuery {
        artist: ctx.artist.clone(),
        album: ctx.album.clone(),
        local_track_count: album_songs(db, &dir, album_rel).len(),
    };
    let (tl, errors) = resolve_album_tracklist(cfg, &q, &known).await;
    ctx.tracklist = tl;
    ctx.errors = errors;
    ctx
}

/// Is `current` still the title derived from the file name?
fn title_is_from_filename(current: &str, stem: &str, artist: &str) -> bool {
    let c = current.trim();
    if c.is_empty() || c == stem.trim() {
        return true;
    }
    let n = text::normalize_name(c);
    n == text::normalize_name(stem)
        || n == text::normalize_name(&sanitize_local_track_title_display(
            stem,
            Some(artist),
            None,
        ))
        || n == text::normalize_name(&prepare_track_title_for_meta(artist, stem))
}

async fn fetch_one_track(
    music_root: &Path,
    db: &Db,
    rel_path: &str,
    ctx: &AlbumCtx,
    fill_removed: bool,
) -> Result<Value> {
    let (rel, abs) = track_file(music_root, rel_path)?;
    let fname = abs
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    let stem = file_stem(&fname).to_string();
    let parent = abs.parent().map(Path::to_path_buf).unwrap_or_default();
    let track = db.library_track_by_rel(&rel)?;
    let disc_number = track.as_ref().and_then(|t| t.disc_number);
    let track = track.map(|t| t.track);
    let row = track_sidecar_row(&parent, &fname);
    let artist = track
        .as_ref()
        .map(|t| t.artist_name.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| ctx.artist.clone());
    let current_title = track
        .as_ref()
        .map(|t| t.title.clone())
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| stem.clone());
    let q = TrackQuery {
        artist: artist.clone(),
        album: ctx.album.clone(),
        title: prepare_track_title_for_meta(&artist, &current_title),
        title_from_file: prepare_track_title_for_meta(
            &artist,
            &sanitize_local_track_title_display(&stem, Some(&ctx.artist), None),
        ),
        duration_ms: track.as_ref().map(|t| t.duration_ms).filter(|d| *d > 0),
        track_number: leading_number(&stem).or(track.as_ref().and_then(|t| t.track_number)),
        disc_number: None,
    };
    let outcome = match_track_meta(&q, ctx.tracklist.as_ref()).await?;
    let fetched = outcome.meta.clone();

    let user_bits = db_user_fields(db, "tracks", "rel_path", &rel);
    // What a person emptied is edited too, unless they ask to fill it.
    let has = |bit: i64| match (bit, &track) {
        (field::GENRE, Some(t)) => t.genre.is_some(),
        (field::RELEASE_DATE, Some(t)) => t.release_date.is_some(),
        (field::TRACK_NUMBER, Some(t)) => t.track_number.is_some(),
        (field::DISC_NUMBER, _) => disc_number.is_some(),
        // Never blank: a title is typed, or the file's own.
        _ => user_bits & bit != 0,
    };
    let edited = |key: &str, bit: i64| {
        let emptied = !has(bit) && (user_bits & bit != 0 || row_emptied(&row, key));
        (user_bits & bit != 0 || row_user_edited(&row, key)) && !(fill_removed && emptied)
    };
    let mut skipped = Vec::new();
    let mut applied = FetchedTrackMeta {
        ok: true,
        source: fetched.source.clone(),
        url: fetched.url.clone(),
        ..Default::default()
    };
    // Title: only over a file-name title, never over an edited one.
    if let Some(t) = fetched
        .title
        .clone()
        .filter(|t| t.trim() != current_title.trim())
    {
        if edited("title", field::TITLE) {
            skipped.push(skip("title", "user_edited"));
        } else if !title_is_from_filename(&current_title, &stem, &ctx.artist) {
            skipped.push(skip("title", "curated_title"));
        } else {
            applied.title = Some(t);
        }
    }
    // Track / disc numbers: only from the same release.
    if fetched.track_number.is_some() || fetched.disc_number.is_some() {
        if !outcome.album_matches {
            skipped.push(skip("trackNumber", "other_release"));
        } else if edited("trackNumber", field::TRACK_NUMBER) {
            skipped.push(skip("trackNumber", "user_edited"));
        } else {
            applied.track_number = fetched.track_number;
            if !edited("discNumber", field::DISC_NUMBER) {
                applied.disc_number = fetched.disc_number;
            }
        }
    }
    if let Some(g) = fetched.genre.clone() {
        let cur = track.as_ref().and_then(|t| t.genre.as_deref());
        if edited("genre", field::GENRE) {
            skipped.push(skip("genre", "user_edited"));
        } else if crate::db::should_replace_genre(cur, Some(&g)) {
            applied.genre = Some(g);
        } else {
            skipped.push(skip("genre", "kept_current"));
        }
    }
    if let Some(d) = fetched.release_date.clone() {
        let cur = track
            .as_ref()
            .and_then(|t| t.release_date.clone())
            .unwrap_or_default();
        if edited("releaseDate", field::RELEASE_DATE) {
            skipped.push(skip("releaseDate", "user_edited"));
        } else if cur.trim().is_empty() || (cur.len() < d.len() && d.starts_with(cur.trim())) {
            applied.release_date = Some(d);
        } else {
            skipped.push(skip("releaseDate", "kept_current"));
        }
    }
    let mut applied_fields = Vec::new();
    let mut applied_mask = 0;
    for (name, bit, set) in [
        ("title", field::TITLE, applied.title.is_some()),
        (
            "trackNumber",
            field::TRACK_NUMBER,
            applied.track_number.is_some(),
        ),
        (
            "discNumber",
            field::DISC_NUMBER,
            applied.disc_number.is_some(),
        ),
        ("genre", field::GENRE, applied.genre.is_some()),
        (
            "releaseDate",
            field::RELEASE_DATE,
            applied.release_date.is_some(),
        ),
    ] {
        if set {
            applied_fields.push(name);
            applied_mask |= bit;
        }
    }
    if !applied_fields.is_empty() {
        merge_track_sidecar(&parent, &fname, &applied, fill_removed)?;
        if fill_removed {
            db.reopen_emptied_track(&rel, applied_mask)?;
        }
        db.apply_track_meta(&rel, &applied)?;
    }
    Ok(json!({
        "ok": true,
        "matched": true,
        "relPath": rel,
        "meta": applied,
        "fetched": fetched,
        "strategy": outcome.strategy,
        "albumMatches": outcome.album_matches,
        "match": outcome.search_match.as_ref().map(|m| json!({
            "source": m.candidate.source,
            "title": m.candidate.title,
            "artist": m.candidate.artist,
            "album": m.candidate.album,
            "titleScore": m.title_score,
            "artistScore": m.artist_score,
            "albumScore": m.album_score,
            "score": m.score,
        })).or_else(|| outcome.tracklist_match.as_ref().map(|m| json!({
            "source": fetched.source,
            "title": m.entry.title,
            "position": m.entry.position,
            "disc": m.entry.disc,
            "titleScore": m.title_score,
            "positionMatches": m.position_matches,
        }))),
        "applied": applied_fields,
        "skipped": skipped,
        "errors": outcome.errors,
    }))
}

/// Key of the album a track is in: its folder, unless albums come from the tags.
fn album_of_track(db: &Db, rel: &str) -> String {
    let by_tags = if db.grouped_by_tags() {
        db.album_key_of_track(rel).ok().flatten()
    } else {
        None
    };
    by_tags.unwrap_or_else(|| rel.rsplit_once('/').map_or("", |(a, _)| a).to_string())
}

/// Fetch one track's metadata (album tracklist first, then checked
/// searches) and apply what is allowed. `Err` with code `no_match` when no
/// provider result is close enough (nothing written). `fill_removed`: also
/// what a person had emptied.
pub async fn track_info_fetch(
    cfg: &AppConfig,
    music_root: &Path,
    db: &Db,
    rel_path: &str,
    fill_removed: bool,
) -> Result<Value> {
    let (rel, _) = track_file(music_root, rel_path)?;
    let album_rel = album_of_track(db, &rel);
    let ctx = album_ctx(cfg, music_root, db, &album_rel).await;
    let mut v = fetch_one_track(music_root, db, &rel, &ctx, fill_removed).await?;
    if let Some(o) = v.as_object_mut() {
        if !ctx.errors.is_empty() {
            o.insert("tracklistErrors".into(), json!(ctx.errors));
        }
    }
    Ok(v)
}

/// Fetch every track of an album with one shared album context. Per-track
/// outcomes: `tracks` (matched), `noMatch` and `errors` (`{relPath, code,
/// error}`); nothing is written for unmatched tracks.
pub async fn track_info_fetch_album(
    cfg: &AppConfig,
    music_root: &Path,
    db: &Db,
    album_path: &str,
    fill_removed: bool,
) -> Result<Value> {
    let dir = album_dir(music_root, db, album_path)?;
    let rel_album = safe_rel_path(album_path)?;
    let mut rels: Vec<String> = db
        .tracks_by_album_folder(&rel_album)?
        .into_iter()
        .map(|t| t.rel_path)
        .collect();
    if rels.is_empty() {
        rels = album_songs(db, &dir, &rel_album)
            .into_iter()
            .map(|(rel, _)| rel)
            .collect();
    }
    let ctx = album_ctx(cfg, music_root, db, &rel_album).await;
    let (mut fetched, mut no_match, mut failed) = (0u32, 0u32, 0u32);
    let mut out_tracks = Vec::new();
    let mut errors = Vec::new();
    for rel in rels {
        match fetch_one_track(music_root, db, &rel, &ctx, fill_removed).await {
            Ok(v) => {
                fetched += 1;
                out_tracks.push(v);
            }
            Err(e) => {
                let (_, code, msg) = error::classify(&e);
                if code == "no_match" {
                    no_match += 1;
                } else {
                    failed += 1;
                }
                errors.push(json!({ "relPath": rel, "code": code, "error": msg }));
            }
        }
    }
    Ok(json!({
        "albumPath": rel_album,
        "fetched": fetched,
        "noMatch": no_match,
        "failed": failed,
        "tracks": out_tracks,
        "errors": errors,
        "tracklist": ctx.tracklist.as_ref().map(|t| json!({
            "source": t.source,
            "count": t.entries.len(),
        })),
        "sourceErrors": ctx.errors,
    }))
}

/// Fetch synced/plain lyrics from LRCLIB (does not auto-save; saving goes
/// through [`track_info_save`], an explicit user action).
pub async fn track_lyrics_fetch(music_root: &Path, db: &Db, rel_path: &str) -> Result<Value> {
    let (rel, abs) = track_file(music_root, rel_path)?;
    let album_key = album_of_track(db, &rel);
    let (artist_folder, album_folder) = match album_key.split_once('/') {
        Some((_, LOOSE_ALBUM_FOLDER)) if db.grouped_by_tags() => (album_key.as_str(), ""),
        Some((artist, album)) => (artist, album.split('/').next().unwrap_or("")),
        None => (album_key.as_str(), ""),
    };
    let track = db.track_by_rel(&rel)?;
    let artist = track
        .as_ref()
        .map(|t| t.artist_name.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(artist_folder);
    let title = track
        .as_ref()
        .map(|t| t.title.clone())
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| {
            abs.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("track")
                .to_string()
        });
    let title = prepare_track_title_for_meta(artist, &title);
    let duration_ms = track.as_ref().map(|t| t.duration_ms).filter(|d| *d > 0);
    let (synced, plain) =
        fetch_track_lyrics_lrclib(artist, &title, album_folder, duration_ms).await?;
    let has_existing = track
        .as_ref()
        .and_then(|t| t.lyrics.as_deref())
        .is_some_and(|l| !l.trim().is_empty());
    Ok(json!({
        "relPath": rel,
        "syncedLyrics": synced,
        "plainLyrics": plain,
        "found": synced.is_some() || plain.is_some(),
        "hasExistingLyrics": has_existing,
    }))
}

/// Manual track save: a person typed it (DB user mode, sidecar
/// `userEdited`). Genres are cleaned; lyrics replace existing ones only here.
/// See [`TrackMetaPatch`] for what an empty field does. `embedded`: the tags
/// are read for the title a track goes back to.
pub fn track_info_save(
    music_root: &Path,
    db: &Db,
    rel_path: &str,
    patch: TrackMetaPatch,
    embedded: bool,
) -> Result<Value> {
    let (rel, abs) = track_file(music_root, rel_path)?;
    let (Some(dir), Some(fname)) = (abs.parent(), abs.file_name().and_then(|s| s.to_str())) else {
        return Err(MetaError::invalid_path().err());
    };
    let track = db.library_track_by_rel(&rel)?;
    // A file the catalog does not know yet: what the form says goes.
    let had = |value: fn(&crate::db::LibraryTrack) -> bool| track.as_ref().is_none_or(value);
    let own_title = has_text(
        track_sidecar_row(dir, fname)
            .get("title")
            .and_then(Value::as_str),
    ) || field::TITLE
        & db_field_mask(
            db,
            "edited_fields | user_fields",
            "tracks",
            "rel_path",
            &rel,
        )
        != 0;
    let title = FieldEdit::text(patch.title.as_deref(), own_title);
    let date = FieldEdit::text(
        patch.release_date.as_deref(),
        had(|t| has_text(t.track.release_date.as_deref())),
    );
    let genre = patch
        .genre
        .as_deref()
        .map(|g| genres::normalize_genre_string(g).unwrap_or_default());
    let genre = FieldEdit::text(
        genre.as_deref(),
        had(|t| has_genre(t.track.genre.as_deref())),
    );
    let mut lyrics = FieldEdit::text(
        patch.lyrics.as_deref(),
        had(|t| has_text(t.track.lyrics.as_deref())),
    );
    // Editors up to 5.4 send the words back with every save: the file's own
    // are not typed for that. Nor is a blank a removal: the queue of the last
    // session is kept without the words, and in those editors they are emptied
    // in a dialog of their own, which sends nothing else.
    let words = track.as_ref().and_then(|t| t.track.lyrics.as_deref());
    let old_form = has_text(patch.title.as_deref()) && patch.genre.is_some();
    if words.is_some_and(|w| lyrics.as_text().as_deref() == Some(w.trim()))
        || (lyrics == FieldEdit::Clear && old_form)
    {
        lyrics = FieldEdit::Keep;
    }
    let track_no = FieldEdit::number(patch.track_number, had(|t| t.track.track_number.is_some()));
    let disc_no = FieldEdit::number(patch.disc_number, had(|t| t.disc_number.is_some()));
    let source = patch
        .source
        .clone()
        .filter(|s| has_text(Some(s)))
        .unwrap_or_else(|| "manual".into());
    let edits = [
        ("title", &title),
        ("releaseDate", &date),
        ("genre", &genre),
        ("lyrics", &lyrics),
        ("trackNumber", &track_no),
        ("discNumber", &disc_no),
    ];
    let nothing = edits.iter().all(|(_, e)| **e == FieldEdit::Keep)
        && patch.source.is_none()
        && patch.url.is_none();
    if !nothing {
        edit_track_row(dir, fname, |row| {
            write_edits(row, &edits);
            row.insert("source".into(), json!(source));
            match patch.url.as_deref().map(str::trim) {
                Some("") => {
                    row.remove("url");
                }
                Some(url) => {
                    row.insert("url".into(), json!(url));
                }
                None => {}
            }
        })?;
        db.apply_curated_track(
            &rel,
            &CuratedTrackMeta {
                title: title.as_text(),
                release_date: date.as_text(),
                genre: genre.as_text(),
                track_number: track_no.as_number(),
                disc_number: disc_no.as_number(),
                lyrics: lyrics.as_text(),
                source: Some(source.clone()),
                url: patch.url.clone(),
                removed_mask: date.removed(field::RELEASE_DATE)
                    | genre.removed(field::GENRE)
                    | lyrics.removed(field::LYRICS)
                    | track_no.removed(field::TRACK_NUMBER)
                    | disc_no.removed(field::DISC_NUMBER),
                ..Default::default()
            },
            CuratedWrite::User,
        )?;
        if title == FieldEdit::Clear {
            let artist = track.as_ref().map(|t| t.track.artist_name.as_str());
            let own = crate::scan::own_title(&abs, artist.unwrap_or_default(), embedded);
            db.reset_track_title(&rel, &own.0, own.1)?;
        }
    }
    let meta = FetchedTrackMeta {
        ok: true,
        title: patch.title,
        release_date: patch.release_date,
        genre: patch.genre,
        lyrics: patch.lyrics,
        track_number: patch.track_number,
        disc_number: patch.disc_number,
        source: Some(source),
        url: patch.url,
        duration_ms: None,
    };
    Ok(json!({
        "ok": true,
        "relPath": rel,
        "meta": meta,
        // As the lists show it from now on.
        "track": db.library_track_by_rel(&rel)?,
    }))
}

pub async fn discogs_search(
    cfg: &AppConfig,
    artist: &str,
    album: &str,
) -> Result<Vec<DiscogsReleaseCandidate>> {
    discogs_search_releases(cfg, artist, album).await
}

/// Apply a Discogs release to an album folder (legacy
/// `applyDiscogsReleaseToAlbum`): album meta, then every file matched to a
/// tracklist row gets track/disc number, duration (when unknown) and, for
/// files without a real title, the Discogs title.
pub async fn discogs_apply(
    cfg: &AppConfig,
    music_root: &Path,
    db: &Db,
    album_path: &str,
    release_id: i64,
    artist: Option<&str>,
    album: Option<&str>,
) -> Result<Value> {
    let dir = album_dir(music_root, db, album_path)?;
    let rel_album = safe_rel_path(album_path)?;
    // Like legacy: without explicit names the folder names are checked.
    let artist_name = artist
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| rel_album.split('/').next().map(str::to_string))
        .unwrap_or_default();
    let album_name = album
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| rel_album.rsplit('/').next().map(str::to_string))
        .unwrap_or_default();
    let release = discogs_fetch_release(cfg, release_id).await?;
    check_release_matches_folder(&release, &artist_name, &album_name)?;
    let local_tracks = album_songs(db, &dir, &rel_album).len();
    let mut meta = release.meta.clone();
    meta.genre = genres::normalize_genre_opt(meta.genre.as_deref());
    meta.expected_track_count =
        sanitize_expected_track_count(meta.expected_track_count, local_tracks);
    // Choosing a release explicitly is a request to use its title, unless a
    // person typed the album name, and to fill what they had emptied.
    let side = sidecar::read_object(&sidecar::album_read_path(&dir));
    let typed_title = |row: &Value| row_user_edited(row, "title") && !row_emptied(row, "title");
    let title_user = typed_title(&side)
        || db_user_fields(db, "albums", "folder_key", &rel_album) & field::TITLE != 0;
    if title_user {
        meta.title = None;
    }
    let sidecar_json = merge_album_sidecar(
        &dir,
        &meta,
        !title_user,
        true,
        &release.tracklist,
        local_tracks,
    )?;
    db.reopen_emptied_album(&rel_album, album_fields_in(&meta))?;
    db.apply_album_meta(&rel_album, &meta)?;
    clear_contradicting_expected_count(db, &rel_album, local_tracks);

    let tracks = db.tracks_by_album_folder(&rel_album)?;
    let deltas = discogs::plan_discogs_track_deltas(
        &tracks,
        &artist_name,
        &release.tracklist,
        meta.discogs_uri.as_deref(),
    );
    let mut out_tracks = Vec::with_capacity(deltas.len());
    for d in &deltas {
        let mut track_meta = FetchedTrackMeta {
            ok: true,
            title: d.title.clone(),
            track_number: Some(d.track_number),
            disc_number: Some(d.disc_number),
            duration_ms: d.duration_ms,
            source: Some(d.source.clone()),
            url: d.url.clone(),
            ..Default::default()
        };
        if let Ok(abs) = join_under_root(music_root, &d.rel_path) {
            if let (Some(parent), Some(fname)) =
                (abs.parent(), abs.file_name().and_then(|n| n.to_str()))
            {
                let row = track_sidecar_row(parent, fname);
                if typed_title(&row) {
                    track_meta.title = None;
                }
                if let Err(e) = merge_track_sidecar(parent, fname, &track_meta, true) {
                    tracing::warn!(error = %e, rel = %d.rel_path, "discogs track sidecar not written");
                }
            }
        }
        db.reopen_emptied_track(&d.rel_path, field::TRACK_NUMBER | field::DISC_NUMBER)?;
        db.apply_discogs_track_meta(&d.rel_path, &track_meta)?;
        out_tracks.push(json!({
            "relPath": d.rel_path,
            "meta": {
                "trackNumber": d.track_number,
                "discNumber": d.disc_number,
                "title": track_meta.title,
                "source": d.source,
                "url": d.url,
                "durationMs": d.duration_ms,
            },
        }));
    }
    Ok(json!({
        "ok": true,
        "albumPath": rel_album,
        "meta": meta,
        "album": sidecar_json,
        "expectedTracks": release.tracklist,
        "tracks": out_tracks,
        "trackDeltas": deltas,
    }))
}

// ---------------------------------------------------------------------------
// Sanitize titles / prune
// ---------------------------------------------------------------------------

/// Preview/apply sanitized titles for one album or the whole library
/// (legacy `sanitizeTrackTitlesInAlbumDir`). Titles a person edited are
/// left alone (`skipped`). Changes are sorted by album, then track order.
/// Blocking (filesystem + DB): run it on the blocking pool.
pub fn sanitize_track_titles(
    music_root: &Path,
    db: &Db,
    scope: &str,
    album_path: Option<&str>,
    dry_run: bool,
) -> Result<Value> {
    let mut albums: Vec<String> = if scope == "all" {
        db.list_albums()?
            .into_iter()
            .filter(|a| !a.loose)
            .map(|a| a.folder_key)
            .filter(|k| !k.is_empty())
            .collect()
    } else {
        let p = album_path.unwrap_or("").trim();
        if p.is_empty() {
            return Err(MetaError::album_path_required().err());
        }
        vec![safe_rel_path(p).map_err(|_| MetaError::invalid_path().err())?]
    };
    albums.sort_by(|a, b| crate::db::nat_cmp(&a.to_lowercase(), &b.to_lowercase()));
    albums.dedup();

    let mut changes = Vec::new();
    let mut skipped = Vec::new();
    for album_rel in &albums {
        let dir = match album_dir(music_root, db, album_rel) {
            Ok(d) => d,
            Err(e) if scope != "all" => return Err(e),
            Err(_) => continue,
        };
        let artist_folder = album_rel.split('/').next().unwrap_or("");
        // Track order: DB order (disc, track number, name), then file name.
        let db_tracks = db.tracks_by_album_folder(album_rel).unwrap_or_default();
        let order: std::collections::HashMap<&str, usize> = db_tracks
            .iter()
            .enumerate()
            .map(|(i, t)| (t.rel_path.as_str(), i))
            .collect();
        let mut songs = album_songs(db, &dir, album_rel);
        let place = |rel: &str| order.get(rel).copied().unwrap_or(usize::MAX);
        songs.sort_by(|a, b| {
            place(&a.0)
                .cmp(&place(&b.0))
                .then_with(|| crate::db::nat_cmp(&a.1, &b.1))
        });
        for (rel, fname) in songs {
            let base = file_stem(&fname).trim().to_string();
            let base = if base.is_empty() { fname.clone() } else { base };
            // Next to the file: the folder of the album, unless albums come
            // from the tags.
            let home = music_root
                .join(&rel)
                .parent()
                .map_or_else(|| dir.clone(), Path::to_path_buf);
            let row = track_sidecar_row(&home, &fname);
            let track_artist = row
                .get("artist")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let to = sanitize_local_track_title_display(
                &base,
                Some(artist_folder),
                track_artist.as_deref(),
            );
            if to == base || to.is_empty() {
                continue;
            }
            let current = db_tracks
                .iter()
                .find(|t| t.rel_path == rel)
                .map(|t| t.title.clone());
            let user_title = row_user_edited(&row, "title")
                || db_user_fields(db, "tracks", "rel_path", &rel) & field::TITLE != 0;
            if user_title {
                skipped.push(json!({
                    "albumRel": album_rel,
                    "fileName": fname,
                    "current": current,
                    "reason": "user_edited",
                }));
                continue;
            }
            changes.push(json!({
                "albumRel": album_rel,
                "albumPath": album_rel,
                "fileName": fname,
                "from": base,
                "to": to,
                "current": current,
            }));
            if !dry_run {
                let meta = FetchedTrackMeta {
                    ok: true,
                    title: Some(to.clone()),
                    ..Default::default()
                };
                merge_track_sidecar(&home, &fname, &meta, false)?;
                db.apply_curated_track(
                    &rel,
                    &CuratedTrackMeta {
                        title: Some(to),
                        ..Default::default()
                    },
                    CuratedWrite::Override,
                )?;
            }
        }
    }

    Ok(json!({
        "changes": changes,
        "skipped": skipped,
        "albumsScanned": albums.len(),
        "dryRun": dry_run,
        "written": !dry_run && !changes.is_empty(),
        "albumPath": album_path.unwrap_or(""),
    }))
}

/// Sources whose ordering fields (track / disc numbers, expected tracks)
/// are real metadata, never stale leftovers.
fn is_fetched_source(row: &Value) -> bool {
    let src = row.get("source").and_then(Value::as_str).unwrap_or("");
    !src.is_empty() || row.get("fetchedAt").is_some() || row.get("userEdited").is_some()
}

/// Remove orphan keys from `kord-trackinfo.json` (legacy prune). Ordering
/// fields are cleared only on rows that are legacy leftovers: numbers that
/// came from a fetch, a Discogs apply or a person are kept.
pub fn prune_album_library_metadata(music_root: &Path, db: &Db, album_path: &str) -> Result<Value> {
    let dir = album_dir(music_root, db, album_path)?;
    let audio_names: std::collections::HashSet<String> = audio_files(&dir).into_iter().collect();

    let track_path = dir.join(FILE_TRACK);
    let (orphan_removed, track_ordering_cleared, trimmed) =
        if sidecar::track_read_path(&dir).is_file() {
            sidecar::mutate_tracks(&dir, |obj| {
                let mut removed = Vec::new();
                let keys: Vec<String> = obj.keys().cloned().collect();
                for k in keys {
                    if !audio_names.contains(&k) {
                        obj.remove(&k);
                        removed.push(k);
                    }
                }
                let mut cleared = 0u32;
                for (_k, row) in obj.iter_mut() {
                    if is_fetched_source(row) {
                        continue;
                    }
                    if let Some(r) = row.as_object_mut() {
                        let mut touched = false;
                        for key in ["trackNumber", "discNumber"] {
                            if r.get(key).is_some_and(|v| !v.is_null()) {
                                r.remove(key);
                                touched = true;
                            }
                        }
                        if touched {
                            cleared += 1;
                        }
                    }
                }
                let write = !removed.is_empty() || cleared > 0;
                Ok((write, (removed, cleared, u32::from(write))))
            })?
        } else {
            (Vec::new(), 0, 0)
        };
    let _ = track_path;

    let mut expected_tracks_cleared = false;
    if sidecar::album_read_path(&dir).is_file() {
        expected_tracks_cleared = sidecar::mutate_album(&dir, |obj| {
            let row = Value::Object(obj.clone());
            if is_fetched_source(&row) {
                return Ok((false, false));
            }
            let mut touched = false;
            for k in ["expectedTrackCount", "expectedTracks"] {
                if obj.remove(k).is_some() {
                    touched = true;
                }
            }
            Ok((touched, touched))
        })?;
    }

    let written =
        !orphan_removed.is_empty() || expected_tracks_cleared || track_ordering_cleared > 0;
    Ok(json!({
        "albumPath": safe_rel_path(album_path)?,
        "removed": orphan_removed,
        "orphanTrackKeysRemoved": orphan_removed,
        "written": written,
        "expectedTracksCleared": expected_tracks_cleared,
        "trackOrderingFieldsCleared": track_ordering_cleared,
        "albumFieldsMerged": 0,
        "tracksMerged": 0,
        "jsonFilesRemoved": 0,
        "jsonFilesTrimmed": trimmed,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leading_numbers() {
        assert_eq!(leading_number("03 - Twenty-One"), Some(3));
        assert_eq!(leading_number("3. Song"), Some(3));
        assert_eq!(leading_number("1999"), None);
        assert_eq!(leading_number("21st Century"), None);
        assert_eq!(leading_number("Song"), None);
    }

    #[test]
    fn filename_titles() {
        assert!(title_is_from_filename(
            "03 - Twenty-One",
            "03 - Twenty-One",
            "Eagles"
        ));
        assert!(title_is_from_filename(
            "Twenty-One",
            "03 - Twenty-One",
            "Eagles"
        ));
        assert!(title_is_from_filename("", "x", "Eagles"));
        assert!(!title_is_from_filename(
            "Heart of Gold",
            "03 - Twenty-One",
            "Eagles"
        ));
    }
}
