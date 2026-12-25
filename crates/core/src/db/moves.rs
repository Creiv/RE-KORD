//! Catalog rows that follow a renamed or moved file (see [`crate::moves`]).

use super::keys::{track_key, TrackKey};
use super::{field, Db};
use crate::moves::homes::Homes;
use crate::moves::{
    album_before, remember, renamed_folders, stale, MovedFiles, MovedTrack, Place, SongId,
    BEHIND_KEY, FOLLOWED_KEY, HOMES_KEY, MOVED_KEY, PENDING_KEY,
};
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

/// One file found again under another path.
#[derive(Debug, Clone)]
pub struct TrackMove<'a> {
    pub old_rel: String,
    pub new_rel: &'a str,
    pub new_path: &'a Path,
    /// `folder_key` of the album it is in now.
    pub new_folder: &'a str,
    /// Size and date of the file that is there.
    pub size: i64,
    pub mtime: i64,
    /// Another file was at the new path, and has gone: what is kept under it
    /// is not this one's.
    pub taken: bool,
}

/// What the scan saw around the files it found again.
#[derive(Debug)]
pub struct MoveScene<'a> {
    /// The moves with the same mark happened together.
    pub scan: &'a str,
    /// Files of the catalog that are nowhere, also when there is another one at
    /// their path.
    pub gone: HashSet<&'a str>,
    /// Files that are nobody the catalog knew.
    pub new: HashSet<&'a str>,
    /// Folders the moved files were in: not there any more.
    pub gone_folders: HashSet<&'a str>,
    /// Folders they were in or are in now: with a file they had before.
    pub kept_folders: HashSet<&'a str>,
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
    drop_parked_links(conn, rel)
}

fn drop_parked_links(conn: &Connection, rel: &str) -> Result<()> {
    for table in ["parked_favorites", "parked_playlist_tracks"] {
        conn.execute(
            &format!("DELETE FROM {table} WHERE rel_path = ?1"),
            params![rel],
        )?;
    }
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

/// The key of an album whose folder is another's now, while its files are still
/// looked for: it may be the same one under another name.
fn aside(id: i64, key: &str) -> String {
    format!("{}/{key}", between(id))
}

/// The key an album had before it was put [`aside`].
fn own_key(key: &str) -> &str {
    let rest = key.strip_prefix("//moving/");
    rest.and_then(|rest| rest.split_once('/'))
        .map_or(key, |(_, own)| own)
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
    if mv.taken {
        // They wait for the file that was there.
        drop_parked_links(conn, new)?;
    } else {
        attach_parked_links(conn, new, id)?;
    }
    rename_row(conn, &between(id), new)?;
    conn.execute(
        "UPDATE tracks SET file_path = ?2 WHERE id = ?1",
        params![id, mv.new_path.to_string_lossy().as_ref()],
    )?;
    // Read again by the index pass that follows (the title may come from the file
    // name), without counting as changed on disk.
    conn.execute(
        "UPDATE files SET size = ?2, mtime = ?3 WHERE rel_path = ?1",
        params![new, mv.size, stale(mv.mtime)],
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
    /// `old_key` when the scan began.
    name: String,
    folder: &'a str,
}

/// An album all of whose tracks went to a folder of its own keeps its row:
/// typed values, "added" date and the accounts' exclusions, which go by id.
/// Tracks whose files are `gone` altogether do not hold it back, as long as
/// they are not most of it, nor do those that came to its folder in this scan.
/// One whose tracks went into other albums leaves the folder to who is there now.
/// `earlier`: what was found before in the same scan, under the names of before.
/// `log`: every move, lately, by path: the files of an album can take more than one
/// scan to go.
fn move_albums(
    conn: &Connection,
    left: &BTreeMap<i64, HashMap<&str, usize>>,
    moved: &HashSet<i64>,
    scene: &MoveScene<'_>,
    earlier: &MovedFiles,
    log: &[(String, String)],
) -> Result<Vec<(String, String)>> {
    let gone = &scene.gone;
    // Where those that were found first come from.
    let found_first: HashMap<&str, &str> = earlier
        .tracks
        .iter()
        .map(|t| (t.new.as_str(), t.from.album.as_str()))
        .collect();
    // It may have another name since: its tracks come from the one of before.
    let name_before = |key: &str| {
        let renamed = earlier.albums.iter().rfind(|(_, new)| new == key);
        renamed.map_or(key, |(old, _)| old).to_string()
    };
    let is_newcomer = |rel: &str, album: &str| {
        let from = found_first.get(rel);
        scene.new.contains(rel) || from.is_some_and(|from| *from != album)
    };
    let mut tracks = conn.prepare("SELECT id, rel_path FROM tracks WHERE album_id = ?1")?;
    let mut key = conn.prepare("SELECT folder_key FROM albums WHERE id = ?1")?;
    let mut going: Vec<AlbumMove<'_>> = Vec::new();
    let mut emptied: Vec<(i64, String)> = Vec::new();
    for (&id, folders) in left {
        let key: Option<String> = key.query_row(params![id], |r| r.get(0)).optional()?;
        let Some(key) = key else { continue };
        let old_key = own_key(&key).to_string();
        // One put aside keeps its own: the name went to another.
        let name = if key == old_key {
            name_before(&old_key)
        } else {
            old_key.clone()
        };
        let arrived: usize = folders.values().sum();
        let mut lost = 0;
        let mut stay = false;
        let mut rows = tracks.query(params![id])?;
        while let Some(r) = rows.next()? {
            if moved.contains(&r.get(0)?) {
                continue;
            }
            let rel = r.get_ref(1)?.as_str()?;
            if gone.contains(rel) {
                lost += 1;
            } else if !is_newcomer(rel, &name) {
                stay = true;
            }
        }
        if stay || lost > arrived {
            continue;
        }
        // Where most of them are; its own folder before another.
        let at_home = |folder: &str| old_key == folder;
        let main = folders
            .iter()
            .max_by_key(|(folder, n)| (**n, at_home(folder), Reverse(**folder)))
            .map(|(folder, _)| *folder);
        if !folders.contains_key(old_key.as_str()) {
            emptied.push((id, old_key.clone()));
        }
        // Or back to its own, if a file of it is found there after all.
        if let Some(folder) = main {
            if key != folder && !going.iter().any(|a| a.folder == folder) {
                going.push(AlbumMove {
                    id,
                    old_key,
                    name,
                    folder,
                });
            }
        }
    }
    // Not into a folder that has an album of its own, unless that one leaves:
    // one whose tracks got other names in there does not.
    // A row made for the new folder a moment ago has no tracks left, those of the
    // same album that were found first, or files that are new; one whose files have
    // all gone or moved is of an album that was.
    let came_before: HashMap<&str, &str> = log
        .iter()
        .map(|(old, new)| (new.as_str(), crate::places::song_dir(old)))
        .collect();
    let mut typed = conn.prepare("SELECT user_fields != 0 FROM albums WHERE id = ?1")?;
    let mut holder = conn.prepare("SELECT id FROM albums WHERE folder_key = ?1")?;
    loop {
        let leaving: HashSet<i64> = going.iter().map(|a| a.id).collect();
        let mut blocked = HashSet::new();
        for a in &going {
            let there: Option<i64> = holder
                .query_row(params![a.folder], |r| r.get(0))
                .optional()?;
            let Some(there) = there.filter(|there| !leaving.contains(there)) else {
                continue;
            };
            if left.get(&there).is_some_and(|to| to.contains_key(a.folder)) {
                blocked.insert(a.id);
                continue;
            }
            // Unless somebody has typed something for it meanwhile.
            let has_own: bool = typed.query_row(params![there], |r| r.get(0))?;
            let mut rows = tracks.query(params![there])?;
            while let Some(r) = rows.next()? {
                let rel = r.get_ref(1)?.as_str()?;
                let is_ours = found_first.get(rel) == Some(&a.name.as_str())
                    || (!has_own && came_before.get(rel) == Some(&a.old_key.as_str()));
                let is_new = scene.new.contains(rel);
                if !moved.contains(&r.get(0)?) && !gone.contains(rel) && !is_ours && !is_new {
                    blocked.insert(a.id);
                    break;
                }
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
    let mut place = conn.prepare("UPDATE tracks SET album_id = ?2 WHERE id = ?1")?;
    for a in &going {
        let there: Option<i64> = holder
            .query_row(params![a.folder], |r| r.get(0))
            .optional()?;
        if let Some(there) = there {
            let theirs = tracks.query_map(params![there], |r| {
                let is_missing = gone.contains(r.get_ref(1)?.as_str()?);
                Ok((r.get::<_, i64>(0)?, is_missing))
            })?;
            let (missing, here): (Vec<_>, Vec<_>) = theirs
                .collect::<rusqlite::Result<Vec<_>>>()?
                .into_iter()
                .partition(|(id, is_missing)| *is_missing && !moved.contains(id));
            for (id, _) in here {
                place.execute(params![id, a.id])?;
            }
            if missing.is_empty() {
                conn.execute("DELETE FROM albums WHERE id = ?1", params![there])?;
            } else {
                rename.execute(params![there, aside(there, a.folder)])?;
            }
        }
        rename.execute(params![a.id, a.folder])?;
    }
    for (id, key) in &emptied {
        if !going.iter().any(|a| a.id == *id) {
            conn.execute(
                "UPDATE albums SET folder_key = ?2 WHERE id = ?1 AND folder_key = ?3",
                params![id, aside(*id, key), key],
            )?;
        }
    }
    Ok(going
        .into_iter()
        .filter(|a| a.old_key != a.folder)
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
    /// transaction with the record of it for the accounts' files and the
    /// sidecars. The same file already indexed at the new path gives way,
    /// unless it holds edits of its own: then it stays and takes over the
    /// favorites and playlists. Another file that was there takes its own away.
    /// Returns how many moved, and the albums that did (`folder_key` before and
    /// after).
    pub fn move_tracks(
        &self,
        moves: &[TrackMove<'_>],
        scene: &MoveScene<'_>,
    ) -> Result<(u64, Vec<(String, String)>)> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut log: Vec<(String, String)> = read_meta(&tx, MOVED_KEY)?;
        let mut pending: Vec<MovedFiles> = read_meta(&tx, PENDING_KEY)?;
        // Found in the same scan, by what tells more.
        let earlier = pending.last().filter(|round| round.scan == scene.scan);
        let earlier = earlier.cloned().unwrap_or_default();
        let mut rows: Vec<(i64, Option<i64>, &TrackMove<'_>)> = Vec::with_capacity(moves.len());
        let mut done: Vec<MovedTrack> = Vec::with_capacity(moves.len());
        {
            let mut row = tx.prepare(
                "SELECT t.id, t.album_id, COALESCE(a.folder_key, ''),
                        COALESCE(a.artist_name, t.artist_name), t.artist_name
                 FROM tracks t LEFT JOIN albums a ON a.id = t.album_id
                 WHERE t.rel_path = ?1",
            )?;
            for mv in moves.iter().filter(|mv| mv.old_rel != mv.new_rel) {
                let found = row
                    .query_row(params![mv.old_rel], |r| {
                        let mut from = Place {
                            album: own_key(r.get_ref(2)?.as_str()?).to_string(),
                            artist: r.get(3)?,
                        };
                        let before = album_before(&earlier.albums, &mv.old_rel, &from.album);
                        if let Some(old) = before {
                            from = Place {
                                album: old.to_string(),
                                artist: r.get(4)?,
                            };
                        }
                        Ok((r.get(0)?, r.get(1)?, from))
                    })
                    .optional()?;
                if let Some((id, album_id, from)) = found {
                    rows.push((id, album_id, mv));
                    done.push(MovedTrack {
                        old: mv.old_rel.clone(),
                        new: mv.new_rel.to_string(),
                        from,
                        taken: mv.taken,
                    });
                }
            }
        }
        if rows.is_empty() {
            return Ok((0, Vec::new()));
        }
        let ids: HashSet<i64> = rows.iter().map(|r| r.0).collect();
        let mut left: BTreeMap<i64, HashMap<&str, usize>> = BTreeMap::new();
        let mut moving = Vec::with_capacity(rows.len());
        for (id, album_id, mv) in rows {
            // One that moves as well is not in the way.
            if let Some(there) = track_id(&tx, mv.new_rel)?.filter(|there| !ids.contains(there)) {
                if !mv.taken {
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
                }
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
        let albums = move_albums(&tx, &left, &ids, scene, &earlier, &log)?;
        let count = done.len() as u64;
        let news: Vec<(String, String)> = done
            .iter()
            .map(|t| (t.old.clone(), t.new.clone()))
            .collect();
        remember(&mut log, &news);
        put_meta(&tx, MOVED_KEY, &log)?;
        if pending.is_empty() {
            // Nobody can have followed what was not there (or cannot be read).
            tx.execute(
                "DELETE FROM library_meta WHERE key = ?1",
                params![FOLLOWED_KEY],
            )?;
        }
        if pending.last().is_none_or(|round| round.scan != scene.scan) {
            pending.push(MovedFiles {
                scan: scene.scan.to_string(),
                ..Default::default()
            });
        }
        let round = pending.last_mut().expect("pushed above");
        round.tracks.extend(done);
        round.albums.extend(albums.iter().cloned());
        round.folders = renamed_folders(round, &scene.gone_folders, &scene.kept_folders);
        put_meta(&tx, PENDING_KEY, &pending)?;
        tx.commit()?;
        Ok((count, albums))
    }

    /// The scan has looked everywhere: what is left of the albums that were put
    /// aside goes to the one that has the folder. Its missing tracks may be
    /// kept, should their disk come back.
    pub fn settle_albums(&self) -> Result<()> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let waiting: Vec<(i64, String)> = {
            let mut stmt = tx.prepare(
                "SELECT id, folder_key FROM albums WHERE folder_key > '//' AND folder_key < '/0'",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        if waiting.is_empty() {
            return Ok(());
        }
        for (id, key) in &waiting {
            let own = own_key(key);
            let there: Option<i64> = tx
                .query_row(
                    "SELECT id FROM albums WHERE folder_key = ?1",
                    params![own],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(there) = there else {
                tx.execute(
                    "UPDATE albums SET folder_key = ?2 WHERE id = ?1",
                    params![id, own],
                )?;
                continue;
            };
            tx.execute(
                "UPDATE tracks SET album_id = ?2 WHERE album_id = ?1",
                params![id, there],
            )?;
            tx.execute("DELETE FROM albums WHERE id = ?1", params![id])?;
        }
        Ok(tx.commit()?)
    }

    /// The paths, among these, that were a track's and are not any more.
    pub fn paths_used_once<'a>(
        &self,
        rels: impl IntoIterator<Item = &'a str>,
    ) -> Result<HashSet<String>> {
        let conn = self.read();
        let mut stmt = conn.prepare("SELECT 1 FROM track_tombstones WHERE rel_path = ?1")?;
        let mut out = HashSet::new();
        for rel in rels {
            if stmt.exists(params![rel])? {
                out.insert(rel.to_string());
            }
        }
        Ok(out)
    }

    /// The tracks that left these paths are not looked for there any more: the
    /// files that are there now are others.
    pub fn forget_moves_from(&self, rels: &HashSet<&str>) -> Result<()> {
        let mut conn = self.lock();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut log: Vec<(String, String)> = read_meta(&tx, MOVED_KEY)?;
        let before = log.len();
        log.retain(|(old, _)| !rels.contains(old.as_str()));
        if log.len() < before {
            put_meta(&tx, MOVED_KEY, &log)?;
            tx.commit()?;
        }
        Ok(())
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

    /// Files that were seen to move, lately: path of before → path of now.
    pub(crate) fn moved_lately(&self) -> Result<HashMap<String, String>> {
        let log: Vec<(String, String)> = read_meta(&self.read(), MOVED_KEY)?;
        Ok(log.into_iter().collect())
    }

    pub fn set_moves_followed(&self, followed: &HashMap<String, usize>) -> Result<()> {
        put_meta(&self.lock(), FOLLOWED_KEY, followed)
    }

    /// `None`: never written down.
    pub(crate) fn album_homes(&self) -> Result<Option<Homes>> {
        let homes = meta(&self.read(), HOMES_KEY)?;
        Ok(homes.and_then(|raw| serde_json::from_str(&raw).ok()))
    }

    pub(crate) fn set_album_homes(&self, homes: &Homes) -> Result<()> {
        if self.album_homes()?.as_ref() == Some(homes) {
            return Ok(());
        }
        put_meta(&self.lock(), HOMES_KEY, homes)
    }

    /// Folders with a sidecar of before that cannot be written.
    pub(crate) fn sidecars_behind(&self) -> Result<BTreeSet<String>> {
        read_meta(&self.read(), BEHIND_KEY)
    }

    pub(crate) fn set_sidecars_behind(&self, folders: &BTreeSet<String>) -> Result<()> {
        put_meta(&self.lock(), BEHIND_KEY, folders)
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
        let ids = rels.into_iter().map(|rel| song_id(&conn, rel).transpose());
        ids.flatten().collect()
    }

    /// Does the album of one of these two have another track as long as they are?
    pub fn has_another_as_long(&self, a: &SongId, b: &SongId) -> Result<bool> {
        Ok(self.read().query_row(
            "SELECT EXISTS (
               SELECT 1 FROM tracks t JOIN albums a ON a.id = t.album_id
               WHERE a.folder_key IN (?1, ?2) AND t.duration_ms = ?3
                 AND t.rel_path NOT IN (?4, ?5))",
            params![a.folder, b.folder, a.duration_ms, a.rel, b.rel],
            |r| r.get(0),
        )?)
    }
}

pub(super) fn song_id(conn: &Connection, rel: &str) -> Result<Option<SongId>> {
    let mut stmt = conn.prepare_cached(
        "SELECT t.rel_path, t.title, t.duration_ms, t.artist_name, t.tag_artist,
                t.mb_recording_id, t.tag_album, t.track_number, a.folder_key
         FROM tracks t LEFT JOIN albums a ON a.id = t.album_id
         WHERE t.rel_path = ?1",
    )?;
    let row = stmt.query_row(params![rel], |r| {
        Ok(SongId {
            rel: r.get(0)?,
            title: r.get(1)?,
            duration_ms: r.get(2)?,
            artist: r.get(3)?,
            tag_artist: r.get(4)?,
            mb_recording_id: r.get(5)?,
            tag_album: r.get(6)?,
            number: r.get(7)?,
            folder: own_key(r.get_ref(8)?.as_str_or_null()?.unwrap_or_default()).to_string(),
        })
    });
    Ok(row.optional()?)
}
