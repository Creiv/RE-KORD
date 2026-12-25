//! Catalog rows that follow a renamed or moved file (see [`crate::moves`]).

use super::keys::{track_key, TrackKey};
use super::{field, Db};
use crate::moves::{remember, PendingMoves, SongId, MOVED_KEY, PENDING_KEY};
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{de::DeserializeOwned, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

/// One file found again under another path.
#[derive(Debug, Clone)]
pub struct TrackMove<'a> {
    pub old_rel: String,
    pub new_rel: &'a str,
    pub new_path: &'a Path,
    /// `folder_key` of the album it is in now.
    pub new_folder: &'a str,
}

fn track_id(conn: &Connection, rel: &str) -> Result<Option<i64>> {
    Ok(conn
        .query_row(
            "SELECT id FROM tracks WHERE rel_path = ?1",
            params![rel],
            |r| r.get(0),
        )
        .optional()?)
}

/// Favorites and playlist places of one row, also on another.
fn copy_user_links(conn: &Connection, from: i64, to: i64) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO favorites(account_id, track_id, created_at)
         SELECT account_id, ?2, created_at FROM favorites WHERE track_id = ?1",
        params![from, to],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO playlist_tracks(playlist_id, track_id, position)
         SELECT playlist_id, ?2, position FROM playlist_tracks WHERE track_id = ?1",
        params![from, to],
    )?;
    Ok(())
}

/// Links that were waiting for a file at `rel`: a moved row does not fire the
/// insert trigger that puts them back.
fn attach_parked_links(conn: &Connection, rel: &str, id: i64) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO favorites(account_id, track_id, created_at)
         SELECT account_id, ?2, created_at FROM parked_favorites WHERE rel_path = ?1",
        params![rel, id],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO playlist_tracks(playlist_id, track_id, position)
         SELECT p.playlist_id, ?2, p.position FROM parked_playlist_tracks p
         WHERE p.rel_path = ?1
           AND EXISTS (SELECT 1 FROM playlists pl WHERE pl.id = p.playlist_id)",
        params![rel, id],
    )?;
    conn.execute(
        "DELETE FROM parked_favorites WHERE rel_path = ?1",
        params![rel],
    )?;
    conn.execute(
        "DELETE FROM parked_playlist_tracks WHERE rel_path = ?1",
        params![rel],
    )?;
    Ok(())
}

fn drop_row(conn: &Connection, rel: &str, id: i64) -> Result<()> {
    conn.execute("DELETE FROM tracks WHERE id = ?1", params![id])?;
    conn.execute("DELETE FROM files WHERE rel_path = ?1", params![rel])?;
    conn.execute(
        "DELETE FROM mp3_seek_headers WHERE rel_path = ?1",
        params![rel],
    )?;
    Ok(())
}

fn move_row(conn: &Connection, id: i64, mv: &TrackMove<'_>) -> Result<()> {
    let (old, new) = (mv.old_rel.as_str(), mv.new_rel);
    conn.execute(
        "UPDATE tracks SET rel_path = ?2, file_path = ?3 WHERE id = ?1",
        params![id, new, mv.new_path.to_string_lossy().as_ref()],
    )?;
    // -1: read again by the index pass that follows (the title may come from
    // the file name), without counting as changed on disk.
    conn.execute(
        "UPDATE OR REPLACE files SET rel_path = ?2, mtime = -1 WHERE rel_path = ?1",
        params![old, new],
    )?;
    conn.execute(
        "UPDATE OR REPLACE mp3_seek_headers SET rel_path = ?2 WHERE rel_path = ?1",
        params![old, new],
    )?;
    // Clients key their copy of the catalog by path.
    conn.execute(
        "DELETE FROM track_tombstones WHERE rel_path = ?1",
        params![new],
    )?;
    conn.execute(
        "INSERT INTO track_tombstones(rel_path, removed_at)
         VALUES (?1, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
         ON CONFLICT(rel_path) DO UPDATE SET removed_at = excluded.removed_at",
        params![old],
    )?;
    Ok(())
}

/// An album all of whose tracks went to a folder of its own keeps its row:
/// typed values, "added" date and the accounts' exclusions, which go by id.
fn move_albums(
    conn: &Connection,
    left: &BTreeMap<i64, HashMap<&str, usize>>,
) -> Result<Vec<(String, String)>> {
    let mut out = Vec::new();
    let mut taken: HashSet<&str> = HashSet::new();
    for (album_id, folders) in left {
        let moved: usize = folders.values().sum();
        let total: i64 = conn.query_row(
            "SELECT COUNT(*) FROM tracks WHERE album_id = ?1",
            params![album_id],
            |r| r.get(0),
        )?;
        let main = folders
            .iter()
            .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
            .map(|(folder, _)| *folder);
        let Some(folder) = main.filter(|f| total as usize == moved && !taken.contains(f)) else {
            continue;
        };
        let old_key: Option<String> = conn
            .query_row(
                "SELECT folder_key FROM albums WHERE id = ?1",
                params![album_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(old_key) = old_key.filter(|k| k != folder) else {
            continue;
        };
        // A row made for the new folder a moment ago has no tracks left.
        conn.execute(
            "DELETE FROM albums WHERE folder_key = ?1
             AND NOT EXISTS (SELECT 1 FROM tracks t WHERE t.album_id = albums.id)",
            params![folder],
        )?;
        let done = conn.execute(
            "UPDATE OR IGNORE albums SET folder_key = ?2 WHERE id = ?1",
            params![album_id, folder],
        )?;
        if done > 0 {
            taken.insert(folder);
            out.push((old_key, folder.to_string()));
        }
    }
    Ok(out)
}

fn read_meta<T: DeserializeOwned + Default>(conn: &Connection, key: &str) -> Result<T> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT value FROM library_meta WHERE key = ?1",
            params![key],
            |r| r.get(0),
        )
        .optional()?;
    Ok(raw
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or_default())
}

fn write_meta<T: Serialize>(conn: &Connection, key: &str, value: &T) -> Result<()> {
    conn.execute(
        "INSERT INTO library_meta(key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, serde_json::to_string(value)?],
    )?;
    Ok(())
}

fn read_pending(conn: &Connection) -> Result<PendingMoves> {
    read_meta(conn, PENDING_KEY)
}

fn write_pending(conn: &Connection, pending: &PendingMoves) -> Result<()> {
    if pending.is_empty() {
        conn.execute(
            "DELETE FROM library_meta WHERE key = ?1",
            params![PENDING_KEY],
        )?;
        return Ok(());
    }
    write_meta(conn, PENDING_KEY, pending)
}

impl Db {
    /// Rows follow their files to the new paths, in one transaction with the
    /// record of it for the accounts' files. A row already indexed at the new
    /// path gives way, unless it holds edits of its own: then it stays and
    /// takes over the favorites and playlists. Returns how many moved.
    pub fn move_tracks(&self, moves: &[TrackMove<'_>]) -> Result<u64> {
        if moves.is_empty() {
            return Ok(0);
        }
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut pending = read_pending(&tx)?;
        let followed = pending.tracks.len();
        let mut left: BTreeMap<i64, HashMap<&str, usize>> = BTreeMap::new();
        let mut done = 0;
        for mv in moves {
            let old: Option<(i64, Option<i64>)> = tx
                .query_row(
                    "SELECT id, album_id FROM tracks WHERE rel_path = ?1",
                    params![mv.old_rel],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((id, album_id)) = old.filter(|_| mv.old_rel != mv.new_rel) else {
                continue;
            };
            done += 1;
            pending
                .tracks
                .push((mv.old_rel.clone(), mv.new_rel.to_string()));
            if let Some(there) = track_id(&tx, mv.new_rel)? {
                // Lyrics count as edited on rows from before 5.1: only those
                // a person typed (or emptied) do here.
                let edited: i64 = tx.query_row(
                    "SELECT (edited_fields & ~?2) | user_fields FROM tracks WHERE id = ?1",
                    params![there, field::LYRICS],
                    |r| r.get(0),
                )?;
                if edited != 0 {
                    copy_user_links(&tx, id, there)?;
                    drop_row(&tx, &mv.old_rel, id)?;
                    continue;
                }
                copy_user_links(&tx, there, id)?;
                drop_row(&tx, mv.new_rel, there)?;
            }
            attach_parked_links(&tx, mv.new_rel, id)?;
            move_row(&tx, id, mv)?;
            if let Some(album_id) = album_id {
                *left
                    .entry(album_id)
                    .or_default()
                    .entry(mv.new_folder)
                    .or_default() += 1;
            }
        }
        pending.albums.extend(move_albums(&tx, &left)?);
        write_pending(&tx, &pending)?;
        if done > 0 {
            let mut log: Vec<(String, String)> = read_meta(&tx, MOVED_KEY)?;
            remember(&mut log, &pending.tracks[followed..]);
            write_meta(&tx, MOVED_KEY, &log)?;
        }
        tx.commit()?;
        Ok(done)
    }

    /// The tracks that used to be at these paths and were seen moving, by old
    /// path. A path the catalog has now is its own.
    pub fn tracks_moved_from(&self, paths: &[String]) -> Result<Vec<(String, TrackKey)>> {
        let conn = self.read();
        let log: Vec<(String, String)> = read_meta(&conn, MOVED_KEY)?;
        let log: HashMap<String, String> = log.into_iter().collect();
        let mut out = Vec::new();
        for old in paths {
            let Some(new) = log.get(old) else { continue };
            if track_id(&conn, old)?.is_some() {
                continue;
            }
            if let Some(track) = track_key(&conn, new)? {
                out.push((old.clone(), track));
            }
        }
        Ok(out)
    }

    /// The catalog has, or had, a track at this path.
    pub fn had_track_at(&self, rel: &str) -> Result<bool> {
        Ok(self.read().query_row(
            "SELECT EXISTS (SELECT 1 FROM tracks WHERE rel_path = ?1)
                 OR EXISTS (SELECT 1 FROM track_tombstones WHERE rel_path = ?1)",
            params![rel],
            |r| r.get(0),
        )?)
    }

    /// Moves the accounts' files have not followed yet.
    pub fn pending_moves(&self) -> Result<PendingMoves> {
        read_pending(&self.lock())
    }

    /// Forget the moves in `applied` (a scan may have added more meanwhile).
    pub fn clear_pending_moves(&self, applied: &PendingMoves) -> Result<()> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut pending = read_pending(&tx)?;
        let tracks = applied.tracks.len().min(pending.tracks.len());
        let albums = applied.albums.len().min(pending.albums.len());
        pending.tracks.drain(..tracks);
        pending.albums.drain(..albums);
        write_pending(&tx, &pending)?;
        tx.commit()?;
        Ok(())
    }

    /// Was `copy` indexed after `original` (by another scan), and lately?
    pub fn is_recent_copy(&self, original: &str, copy: &str) -> Result<bool> {
        Ok(self.read().query_row(
            "SELECT EXISTS (
               SELECT 1 FROM tracks o JOIN tracks c ON c.rel_path = ?2
               WHERE o.rel_path = ?1
                 AND julianday(c.added_at) - julianday(o.added_at) > 1.0 / 1440
                 AND julianday('now') - julianday(c.added_at) < 7)",
            params![original, copy],
            |r| r.get(0),
        )?)
    }

    /// What [`crate::moves::match_same_song`] compares, for the given paths.
    pub fn song_ids<'a>(&self, rels: impl IntoIterator<Item = &'a str>) -> Result<Vec<SongId>> {
        let conn = self.read();
        let mut stmt = conn.prepare(
            "SELECT rel_path, title, duration_ms, artist_name, tag_artist, mb_recording_id
             FROM tracks WHERE rel_path = ?1",
        )?;
        let mut out = Vec::new();
        for rel in rels {
            let row = stmt
                .query_row(params![rel], |r| {
                    Ok(SongId {
                        rel: r.get(0)?,
                        title: r.get(1)?,
                        duration_ms: r.get(2)?,
                        artist: r.get(3)?,
                        tag_artist: r.get(4)?,
                        mb_recording_id: r.get(5)?,
                    })
                })
                .optional()?;
            out.extend(row);
        }
        Ok(out)
    }
}
