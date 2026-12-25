//! Catalog rows that follow a renamed or moved file (see [`crate::moves`]).

use super::keys::{track_key, TrackKey};
use super::{field, Db};
use crate::moves::{
    remember, MovedFiles, MovedTrack, Place, SongId, FOLLOWED_KEY, MOVED_KEY, PENDING_KEY,
};
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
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

/// Every path of a row, in the three tables that go by it.
fn rename_row(conn: &Connection, from: &str, to: &str) -> Result<()> {
    conn.execute(
        "UPDATE tracks SET rel_path = ?2 WHERE rel_path = ?1",
        params![from, to],
    )?;
    conn.execute(
        "UPDATE OR REPLACE files SET rel_path = ?2 WHERE rel_path = ?1",
        params![from, to],
    )?;
    conn.execute(
        "UPDATE OR REPLACE mp3_seek_headers SET rel_path = ?2 WHERE rel_path = ?1",
        params![from, to],
    )?;
    Ok(())
}

/// Where a row waits while the others leave their paths.
fn between(id: i64) -> String {
    format!("//moving/{id}")
}

/// The old path is free, for another row of the same round too (01 becomes 02
/// while 02 becomes 03). Clients key their copy of the catalog by path.
fn leave(conn: &Connection, id: i64, old: &str) -> Result<()> {
    rename_row(conn, old, &between(id))?;
    conn.execute(
        "INSERT INTO track_tombstones(rel_path, removed_at)
         VALUES (?1, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
         ON CONFLICT(rel_path) DO UPDATE SET removed_at = excluded.removed_at",
        params![old],
    )?;
    Ok(())
}

fn arrive(conn: &Connection, id: i64, mv: &TrackMove<'_>) -> Result<()> {
    let new = mv.new_rel;
    attach_parked_links(conn, new, id)?;
    rename_row(conn, &between(id), new)?;
    conn.execute(
        "UPDATE tracks SET file_path = ?2 WHERE id = ?1",
        params![id, mv.new_path.to_string_lossy().as_ref()],
    )?;
    // -1: read again by the index pass that follows (the title may come from
    // the file name), without counting as changed on disk.
    conn.execute(
        "UPDATE files SET mtime = -1 WHERE rel_path = ?1",
        params![new],
    )?;
    conn.execute(
        "DELETE FROM track_tombstones WHERE rel_path = ?1",
        params![new],
    )?;
    Ok(())
}

/// An album that left its folder.
struct AlbumMove<'a> {
    id: i64,
    old_key: String,
    folder: &'a str,
}

/// An album all of whose tracks went to a folder of its own keeps its row:
/// typed values, "added" date and the accounts' exclusions, which go by id.
/// Tracks whose files are `gone` altogether do not hold it back, as long as
/// they are not most of it.
fn move_albums(
    conn: &Connection,
    left: &BTreeMap<i64, HashMap<&str, usize>>,
    moved: &HashSet<i64>,
    gone: &HashSet<&str>,
) -> Result<Vec<(String, String)>> {
    let mut tracks = conn.prepare("SELECT id, rel_path FROM tracks WHERE album_id = ?1")?;
    let mut key = conn.prepare("SELECT folder_key FROM albums WHERE id = ?1")?;
    let mut going: Vec<AlbumMove<'_>> = Vec::new();
    for (&id, folders) in left {
        let arrived: usize = folders.values().sum();
        let mut lost = 0;
        let mut stay = false;
        let mut rows = tracks.query(params![id])?;
        while let Some(r) = rows.next()? {
            if moved.contains(&r.get(0)?) {
                continue;
            }
            match gone.contains(r.get_ref(1)?.as_str()?) {
                true => lost += 1,
                false => stay = true,
            }
        }
        if stay || lost > arrived {
            continue;
        }
        let main = folders
            .iter()
            .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
            .map(|(folder, _)| *folder);
        let old_key: Option<String> = key.query_row(params![id], |r| r.get(0)).optional()?;
        if let (Some(folder), Some(old_key)) = (main, old_key) {
            if old_key != folder && !going.iter().any(|a| a.folder == folder) {
                going.push(AlbumMove {
                    id,
                    old_key,
                    folder,
                });
            }
        }
    }
    // Not into a folder that has an album of its own, unless that one leaves.
    // A row made for the new folder a moment ago has no tracks left.
    let mut holder = conn.prepare(
        "SELECT id FROM albums WHERE folder_key = ?1
         AND EXISTS (SELECT 1 FROM tracks t WHERE t.album_id = albums.id)",
    )?;
    loop {
        let leaving: HashSet<i64> = going.iter().map(|a| a.id).collect();
        let mut blocked = HashSet::new();
        for a in &going {
            let there: Option<i64> = holder
                .query_row(params![a.folder], |r| r.get(0))
                .optional()?;
            if there.is_some_and(|there| !leaving.contains(&there)) {
                blocked.insert(a.id);
            }
        }
        if blocked.is_empty() {
            break;
        }
        going.retain(|a| !blocked.contains(&a.id));
    }
    let mut rename = conn.prepare("UPDATE albums SET folder_key = ?2 WHERE id = ?1")?;
    for a in &going {
        rename.execute(params![a.id, between(a.id)])?;
    }
    for a in &going {
        conn.execute(
            "DELETE FROM albums WHERE folder_key = ?1",
            params![a.folder],
        )?;
        rename.execute(params![a.id, a.folder])?;
    }
    Ok(going
        .into_iter()
        .map(|a| (a.old_key, a.folder.to_string()))
        .collect())
}

fn meta(conn: &Connection, key: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT value FROM library_meta WHERE key = ?1",
            params![key],
            |r| r.get(0),
        )
        .optional()?)
}

fn put_meta(conn: &Connection, key: &str, value: &impl serde::Serialize) -> Result<()> {
    conn.execute(
        "INSERT INTO library_meta(key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, serde_json::to_string(value)?],
    )?;
    Ok(())
}

fn read_meta<T: serde::de::DeserializeOwned + Default>(conn: &Connection, key: &str) -> Result<T> {
    Ok(meta(conn, key)?
        .and_then(|v| serde_json::from_str(&v).ok())
        .unwrap_or_default())
}

impl Db {
    /// Rows follow their files to the new paths, all at once and in one
    /// transaction with the record of it for the accounts' files. A row
    /// already indexed at the new path gives way, unless it holds edits of its
    /// own: then it stays and takes over the favorites and playlists. `gone`:
    /// files of the catalog that are nowhere. Returns how many moved.
    pub fn move_tracks(&self, moves: &[TrackMove<'_>], gone: &HashSet<&str>) -> Result<u64> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut rows: Vec<(i64, Option<i64>, &TrackMove<'_>)> = Vec::with_capacity(moves.len());
        let mut done = MovedFiles::default();
        {
            let mut row = tx.prepare(
                "SELECT t.id, t.album_id, COALESCE(a.folder_key, ''),
                        COALESCE(a.artist_name, t.artist_name)
                 FROM tracks t LEFT JOIN albums a ON a.id = t.album_id
                 WHERE t.rel_path = ?1",
            )?;
            for mv in moves.iter().filter(|mv| mv.old_rel != mv.new_rel) {
                let found = row
                    .query_row(params![mv.old_rel], |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            Place {
                                album: r.get(2)?,
                                artist: r.get(3)?,
                            },
                        ))
                    })
                    .optional()?;
                if let Some((id, album_id, from)) = found {
                    rows.push((id, album_id, mv));
                    done.tracks.push(MovedTrack {
                        old: mv.old_rel.clone(),
                        new: mv.new_rel.to_string(),
                        from,
                    });
                }
            }
        }
        if rows.is_empty() {
            return Ok(0);
        }
        let ids: HashSet<i64> = rows.iter().map(|r| r.0).collect();
        let mut left: BTreeMap<i64, HashMap<&str, usize>> = BTreeMap::new();
        let mut moving = Vec::with_capacity(rows.len());
        for (id, album_id, mv) in rows {
            // One that moves as well is not in the way.
            if let Some(there) = track_id(&tx, mv.new_rel)?.filter(|there| !ids.contains(there)) {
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
            moving.push((id, mv));
            if let Some(album_id) = album_id {
                *left
                    .entry(album_id)
                    .or_default()
                    .entry(mv.new_folder)
                    .or_default() += 1;
            }
        }
        for (id, mv) in &moving {
            leave(&tx, *id, &mv.old_rel)?;
        }
        for (id, mv) in &moving {
            arrive(&tx, *id, mv)?;
        }
        done.albums = move_albums(&tx, &left, &ids, gone)?;
        let count = done.tracks.len() as u64;
        let mut log: Vec<(String, String)> = read_meta(&tx, MOVED_KEY)?;
        let news = done.tracks.iter().map(|t| (t.old.clone(), t.new.clone()));
        remember(&mut log, &news.collect::<Vec<_>>());
        put_meta(&tx, MOVED_KEY, &log)?;
        let mut pending: Vec<MovedFiles> = read_meta(&tx, PENDING_KEY)?;
        pending.push(done);
        put_meta(&tx, PENDING_KEY, &pending)?;
        tx.commit()?;
        Ok(count)
    }

    /// Moves some account has not followed yet, oldest first, and how many of
    /// them each account that is ahead of the others has.
    pub fn pending_moves(&self) -> Result<(Vec<MovedFiles>, HashMap<String, usize>)> {
        let conn = self.lock();
        Ok((
            read_meta(&conn, PENDING_KEY)?,
            read_meta(&conn, FOLLOWED_KEY)?,
        ))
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

    pub fn set_moves_followed(&self, followed: &HashMap<String, usize>) -> Result<()> {
        put_meta(&self.lock(), FOLLOWED_KEY, followed)
    }

    pub fn clear_pending_moves(&self) -> Result<()> {
        self.lock().execute(
            "DELETE FROM library_meta WHERE key IN (?1, ?2)",
            params![PENDING_KEY, FOLLOWED_KEY],
        )?;
        Ok(())
    }

    /// `rel_path` and place of every track.
    pub fn track_places(&self) -> Result<Vec<(String, Place)>> {
        let conn = self.read();
        let mut stmt = conn.prepare(
            "SELECT t.rel_path, a.folder_key, a.artist_name
             FROM tracks t JOIN albums a ON a.id = t.album_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                Place {
                    album: r.get(1)?,
                    artist: r.get(2)?,
                },
            ))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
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

    /// Tracks indexed since `stamp` (UTC, as the catalog writes it).
    pub fn tracks_added_since(&self, stamp: &str) -> Result<HashSet<String>> {
        let conn = self.read();
        let mut stmt = conn.prepare("SELECT rel_path FROM tracks WHERE added_at >= ?1")?;
        let rows = stmt.query_map(params![stamp], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// What [`crate::moves::match_same_song`] compares, for the given paths.
    pub fn song_ids<'a>(&self, rels: impl IntoIterator<Item = &'a str>) -> Result<Vec<SongId>> {
        let conn = self.read();
        let mut stmt = conn.prepare(
            "SELECT t.rel_path, t.title, t.duration_ms, t.artist_name, t.tag_artist,
                    t.mb_recording_id, t.tag_album, a.folder_key
             FROM tracks t LEFT JOIN albums a ON a.id = t.album_id
             WHERE t.rel_path = ?1",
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
                        tag_album: r.get(6)?,
                        folder: r.get::<_, Option<String>>(7)?.unwrap_or_default(),
                    })
                })
                .optional()?;
            out.extend(row);
        }
        Ok(out)
    }
}
