//! Light rows for the per-account selection: ids and the few columns that
//! decide what an account sees. Filtering them and then loading only the rows
//! of the answer keeps the texts and tags of a large library out of memory.

use super::{Db, LibraryTrack};
use anyhow::Result;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use std::collections::HashMap;

/// Ids per `IN (…)` list (SQLite allows far more; statements stay small).
const IDS_PER_QUERY: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackKey {
    pub id: i64,
    pub rel_path: String,
    pub album_id: Option<i64>,
    pub artist_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlbumKey {
    pub id: i64,
    pub folder_key: String,
    pub artist_name: String,
}

pub(super) fn track_key(conn: &Connection, rel: &str) -> Result<Option<TrackKey>> {
    let sql = "SELECT id, rel_path, album_id, artist_name FROM tracks WHERE rel_path = ?1";
    Ok(conn
        .query_row(sql, params![rel], map_track_key)
        .optional()?)
}

impl Db {
    pub fn album_keys(&self) -> Result<Vec<AlbumKey>> {
        let conn = self.read();
        let mut stmt = conn.prepare("SELECT id, folder_key, artist_name FROM albums")?;
        let rows = stmt.query_map([], |r| {
            Ok(AlbumKey {
                id: r.get(0)?,
                folder_key: r.get(1)?,
                artist_name: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Keys of every track, in library order.
    pub fn track_keys(&self) -> Result<Vec<TrackKey>> {
        let conn = self.read();
        let mut stmt = conn.prepare(&format!(
            "SELECT t.id, t.rel_path, t.album_id, t.artist_name FROM tracks t ORDER BY {}",
            Self::LIBRARY_ORDER
        ))?;
        let rows = stmt.query_map([], map_track_key)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Keys of the tracks changed since `since`, oldest change first.
    pub fn track_keys_changed_since(&self, since: &str) -> Result<Vec<TrackKey>> {
        let conn = self.read();
        let mut stmt = conn.prepare(
            "SELECT id, rel_path, album_id, artist_name FROM tracks
             WHERE updated_at > ?1 ORDER BY updated_at",
        )?;
        let rows = stmt.query_map(params![since], map_track_key)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Paths removed since `since`, oldest first.
    pub fn paths_removed_since(&self, since: &str) -> Result<Vec<String>> {
        let conn = self.read();
        let mut stmt = conn.prepare(
            "SELECT rel_path FROM track_tombstones WHERE removed_at > ?1 ORDER BY removed_at",
        )?;
        let rows = stmt.query_map(params![since], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Full rows for `ids`, in that order; ids gone meanwhile are left out.
    pub fn library_tracks_by_ids(&self, ids: &[i64]) -> Result<Vec<LibraryTrack>> {
        let mut found = HashMap::with_capacity(ids.len());
        for chunk in ids.chunks(IDS_PER_QUERY) {
            let marks = vec!["?"; chunk.len()].join(",");
            let rows = self.query_library_tracks(
                &format!("WHERE t.id IN ({marks})"),
                params_from_iter(chunk),
            )?;
            found.extend(rows.into_iter().map(|t| (t.id, t)));
        }
        Ok(ids.iter().filter_map(|id| found.remove(id)).collect())
    }
}

fn map_track_key(r: &rusqlite::Row<'_>) -> rusqlite::Result<TrackKey> {
    Ok(TrackKey {
        id: r.get(0)?,
        rel_path: r.get(1)?,
        album_id: r.get(2)?,
        artist_name: r.get(3)?,
    })
}
