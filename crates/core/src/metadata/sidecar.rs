//! Library sidecar JSON files (`kord-albuminfo.json`, `kord-trackinfo.json`,
//! `kord-artistinfo.json`): read, atomic write, and one process-wide lock
//! per file so metadata fetches, manual saves and curiosità saves never
//! interleave their read-modify-write cycles (legacy `withMetaMutation`).

use crate::db::field;
use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

pub const FILE_ALBUM: &str = "kord-albuminfo.json";
pub const FILE_ALBUM_WPP: &str = "wpp-albuminfo.json";
pub const FILE_TRACK: &str = "kord-trackinfo.json";
pub const FILE_TRACK_WPP: &str = "wpp-trackinfo.json";
pub const FILE_ARTIST_INFO: &str = "kord-artistinfo.json";
pub const FILE_ARTIST_IMAGE: &str = "kord-artistinfo.jpg";

/// RE-KORD's own sidecar files (and the legacy `wpp-*` ones): never read by
/// the scan, so the library watcher ignores them.
pub fn is_sidecar_name(name: &str) -> bool {
    [
        FILE_ALBUM,
        FILE_ALBUM_WPP,
        FILE_TRACK,
        FILE_TRACK_WPP,
        FILE_ARTIST_INFO,
        FILE_ARTIST_IMAGE,
    ]
    .contains(&name)
}

fn locks() -> &'static Mutex<HashMap<PathBuf, Arc<Mutex<()>>>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    LOCKS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock_key(path: &Path) -> PathBuf {
    // The file may not exist yet: canonicalize the parent.
    match (path.parent(), path.file_name()) {
        (Some(dir), Some(name)) => dir
            .canonicalize()
            .map(|d| d.join(name))
            .unwrap_or_else(|_| path.to_path_buf()),
        _ => path.to_path_buf(),
    }
}

/// Run `f` while holding the lock of `path` (blocking; keep `f` short and
/// free of `.await`).
pub fn with_lock<T>(path: &Path, f: impl FnOnce() -> T) -> T {
    let entry = {
        let mut map = locks().lock().unwrap_or_else(|p| p.into_inner());
        map.entry(lock_key(path))
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    };
    let _guard = entry.lock().unwrap_or_else(|p| p.into_inner());
    f()
}

/// Parse a JSON object file; `{}` when missing, unreadable or not an object.
pub fn read_object(path: &Path) -> Value {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}))
}

/// Write bytes through a temp file in the same folder + rename.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().context("sidecar without parent")?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("sidecar without name")?;
    let tmp = dir.join(format!(".{name}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let res = (|| -> Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

/// Pretty JSON, atomically.
pub fn write_json_atomic(path: &Path, v: &Value) -> Result<()> {
    write_atomic(path, serde_json::to_string_pretty(v)?.as_bytes())
}

/// Read-modify-write one sidecar under its lock. `read_from` lets a legacy
/// `wpp-*` file seed the new `kord-*` file. `f` returns whether to write.
pub fn mutate_object<T>(
    write_path: &Path,
    read_from: Option<&Path>,
    f: impl FnOnce(&mut serde_json::Map<String, Value>) -> Result<(bool, T)>,
) -> Result<T> {
    with_lock(write_path, || {
        let src = read_from.unwrap_or(write_path);
        let mut v = read_object(src);
        let obj = v.as_object_mut().expect("read_object returns an object");
        let (write, out) = f(obj)?;
        if write {
            write_json_atomic(write_path, &v)?;
        }
        Ok(out)
    })
}

/// Album sidecar to read: `kord-albuminfo.json`, else legacy `wpp-…`.
pub fn album_read_path(album_dir: &Path) -> PathBuf {
    let k = album_dir.join(FILE_ALBUM);
    let w = album_dir.join(FILE_ALBUM_WPP);
    if !k.is_file() && w.is_file() {
        w
    } else {
        k
    }
}

/// Track sidecar to read: `kord-trackinfo.json`, else legacy `wpp-…`.
pub fn track_read_path(album_dir: &Path) -> PathBuf {
    let k = album_dir.join(FILE_TRACK);
    let w = album_dir.join(FILE_TRACK_WPP);
    if !k.is_file() && w.is_file() {
        w
    } else {
        k
    }
}

/// Mutate `kord-albuminfo.json` (seeded from `wpp-albuminfo.json` when only
/// that one exists). Always writes the `kord-` name.
pub fn mutate_album<T>(
    album_dir: &Path,
    f: impl FnOnce(&mut serde_json::Map<String, Value>) -> Result<(bool, T)>,
) -> Result<T> {
    let write = album_dir.join(FILE_ALBUM);
    let read = album_read_path(album_dir);
    mutate_object(&write, Some(&read), f)
}

/// Mutate `kord-trackinfo.json` (seeded from the `wpp-` file when needed).
pub fn mutate_tracks<T>(
    album_dir: &Path,
    f: impl FnOnce(&mut serde_json::Map<String, Value>) -> Result<(bool, T)>,
) -> Result<T> {
    let write = album_dir.join(FILE_TRACK);
    let read = track_read_path(album_dir);
    mutate_object(&write, Some(&read), f)
}

/// Rows of `kord-trackinfo.json` follow files that went from `from` to `to`
/// (`(old, new)` file names). A row a person edited is never written over.
pub fn move_track_rows(from: &Path, to: &Path, names: &[(String, String)]) -> Result<()> {
    if from == to {
        return mutate_tracks(to, |obj| {
            // All out first: names may have gone round.
            let rows: Vec<(&str, Value)> = names
                .iter()
                .filter_map(|(old, new)| Some((new.as_str(), obj.remove(old)?)))
                .collect();
            let any = !rows.is_empty();
            for (new, row) in rows {
                put_row(obj, new, row);
            }
            Ok((any, ()))
        });
    }
    let source = read_object(&track_read_path(from));
    let rows: Vec<(&str, &Value)> = names
        .iter()
        .filter_map(|(old, new)| Some((new.as_str(), source.get(old)?)))
        .collect();
    if rows.is_empty() {
        return Ok(());
    }
    // Written before it is dropped: stopped in between, a row is there twice.
    mutate_tracks(to, |obj| {
        for (new, row) in rows {
            put_row(obj, new, row.clone());
        }
        Ok((true, ()))
    })?;
    mutate_tracks(from, |obj| {
        for (old, _) in names {
            obj.remove(old);
        }
        Ok((true, ()))
    })
}

/// A row somebody edited keeps its place.
fn put_row(obj: &mut serde_json::Map<String, Value>, name: &str, row: Value) {
    let theirs = obj.get(name).and_then(Value::as_object);
    if theirs.is_none_or(|there| edited_list(there).is_empty()) {
        obj.insert(name.to_string(), row);
    }
}

/// `kord-albuminfo.json` follows an album whose files went from `from` to
/// `to`, unless there is one already.
pub fn move_album_file(from: &Path, to: &Path) -> Result<()> {
    let source = album_read_path(from);
    if !source.is_file() || album_read_path(to).is_file() {
        return Ok(());
    }
    write_json_atomic(&to.join(FILE_ALBUM), &read_object(&source))?;
    let _ = fs::remove_file(from.join(FILE_ALBUM));
    Ok(())
}

/// Keys of the rows and the [`field`] bits of their values.
pub const FIELDS: [(&str, i64); 9] = [
    ("title", field::TITLE),
    ("releaseDate", field::RELEASE_DATE),
    ("genre", field::GENRE),
    ("trackNumber", field::TRACK_NUMBER),
    ("discNumber", field::DISC_NUMBER),
    ("lyrics", field::LYRICS),
    ("label", field::LABEL),
    ("country", field::COUNTRY),
    ("musicbrainzReleaseId", field::MUSICBRAINZ),
];

/// The file's tags took the place of what a person had typed or emptied, as
/// they asked (`fields`, bits of [`field`]): out of the sidecar too, or the
/// next scan would bring it back.
pub fn forget_track_fields(file: &Path, fields: i64) -> Result<()> {
    let (Some(dir), Some(name)) = (file.parent(), file.file_name().and_then(|n| n.to_str())) else {
        return Ok(());
    };
    if !track_read_path(dir).is_file() {
        return Ok(());
    }
    mutate_tracks(dir, |rows| {
        let Some(row) = rows.get_mut(name).and_then(Value::as_object_mut) else {
            return Ok((false, ()));
        };
        for (key, _) in FIELDS.iter().filter(|(_, bit)| fields & bit != 0) {
            unmark_user_edited(row, key);
            row.remove(*key);
        }
        Ok((true, ()))
    })
}

/// The `userEdited` list (or object) of a row, where it has one.
fn listed_as_edited(row: &Value, field: &str) -> Option<bool> {
    match row.get("userEdited")? {
        Value::Array(a) => Some(a.iter().any(|v| v.as_str() == Some(field))),
        Value::Object(o) => Some(o.get(field).and_then(Value::as_bool) == Some(true)),
        _ => None,
    }
}

/// Fields of a sidecar row the user set by hand: `userEdited` may be `true`
/// (everything), a list of field names, or an object `{field: true}`. A legacy
/// row saved by the manual editor (`source: "manual"`) has no list: every
/// field it carries counts. Not with a list, or what a fetch had found would
/// be typed once a person saves the title. An empty text says nothing: up to
/// 5.4 every save wrote one for each box left blank.
pub fn row_user_edited(row: &Value, field: &str) -> bool {
    let value = row.get(field);
    if value
        .and_then(Value::as_str)
        .is_some_and(|s| s.trim().is_empty())
    {
        return false;
    }
    listed_as_edited(row, field).unwrap_or_else(|| {
        row.get("userEdited") == Some(&Value::Bool(true))
            || (row.get("source").and_then(Value::as_str) == Some("manual")
                && value.is_some_and(|v| !v.is_null()))
    })
}

/// A person emptied `field`: `null`, and named in `userEdited` (a `null` alone
/// is just a value nobody found).
pub fn row_emptied(row: &Value, field: &str) -> bool {
    row.get(field).is_some_and(Value::is_null) && listed_as_edited(row, field) == Some(true)
}

/// The `userEdited` list of a row, whatever its shape.
fn edited_list(row: &serde_json::Map<String, Value>) -> Vec<String> {
    match row.get("userEdited") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect(),
        Some(Value::Object(o)) => o
            .iter()
            .filter(|(_, v)| v.as_bool() == Some(true))
            .map(|(k, _)| k.clone())
            .collect(),
        // Everything the row holds (see [`row_user_edited`]).
        all if all == Some(&Value::Bool(true)) || row.get("source") == Some(&json!("manual")) => {
            FIELDS
                .iter()
                .filter(|(k, _)| row.get(*k).is_some_and(|v| !v.is_null()))
                .map(|(k, _)| k.to_string())
                .collect()
        }
        _ => Vec::new(),
    }
}

/// Add `fields` to a row's `userEdited` list.
pub fn mark_user_edited(row: &mut serde_json::Map<String, Value>, fields: &[&str]) {
    if row.get("userEdited") == Some(&Value::Bool(true)) {
        return;
    }
    let mut list = edited_list(row);
    for f in fields {
        if !list.iter().any(|x| x == f) {
            list.push((*f).to_string());
        }
    }
    row.insert("userEdited".into(), json!(list));
}

/// A person emptied `field` (see [`row_emptied`]).
pub fn mark_emptied(row: &mut serde_json::Map<String, Value>, field: &str) {
    let mut list = edited_list(row);
    if !list.iter().any(|x| x == field) {
        list.push(field.to_string());
    }
    row.insert("userEdited".into(), json!(list));
    row.insert(field.to_string(), Value::Null);
}

/// `field` is nobody's again: a fetch may write it. The list stays, even
/// empty: without one the row could pass for a legacy one.
pub fn unmark_user_edited(row: &mut serde_json::Map<String, Value>, field: &str) {
    if !row.contains_key("userEdited") {
        return;
    }
    let mut list = edited_list(row);
    list.retain(|x| x != field);
    row.insert("userEdited".into(), json!(list));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_edited_shapes() {
        assert!(row_user_edited(&json!({"userEdited": true}), "title"));
        assert!(row_user_edited(&json!({"userEdited": ["title"]}), "title"));
        assert!(!row_user_edited(&json!({"userEdited": ["genre"]}), "title"));
        assert!(row_user_edited(
            &json!({"userEdited": {"title": true}}),
            "title"
        ));
        assert!(row_user_edited(
            &json!({"source": "manual", "title": "x"}),
            "title"
        ));
        assert!(!row_user_edited(
            &json!({"source": "deezer", "title": "x"}),
            "title"
        ));
        let mut row = serde_json::Map::new();
        mark_user_edited(&mut row, &["title"]);
        mark_user_edited(&mut row, &["title", "genre"]);
        assert_eq!(row["userEdited"], json!(["title", "genre"]));
    }

    #[test]
    fn a_list_says_which_fields_of_a_manual_row_were_typed() {
        // Fetched, then the title typed.
        let mut row = json!({"source": "deezer", "genre": "Rock", "title": "x"});
        mark_user_edited(row.as_object_mut().unwrap(), &["title"]);
        row["source"] = json!("manual");
        assert!(row_user_edited(&row, "title"));
        assert!(!row_user_edited(&row, "genre"));
        unmark_user_edited(row.as_object_mut().unwrap(), "title");
        assert!(!row_user_edited(&row, "genre"), "not once it is empty");
        // A legacy row: all of it stays typed once it gets a list.
        let mut row = json!({"source": "manual", "genre": "Rock", "lyrics": null});
        mark_user_edited(row.as_object_mut().unwrap(), &["title"]);
        assert!(row_user_edited(&row, "genre"));
        assert!(!row_emptied(&row, "lyrics"));
    }

    #[test]
    fn an_emptied_field_is_a_listed_null() {
        let mut row = json!({"source": "manual", "title": "x", "userEdited": true});
        assert!(!row_emptied(&json!({"lyrics": null}), "lyrics"));
        assert!(!row_emptied(
            &json!({"lyrics": "", "userEdited": ["lyrics"]}),
            "lyrics"
        ));
        assert!(!row_user_edited(
            &json!({"lyrics": "", "userEdited": ["lyrics"]}),
            "lyrics"
        ));
        let o = row.as_object_mut().unwrap();
        mark_emptied(o, "lyrics");
        assert!(row_emptied(&row, "lyrics") && row_user_edited(&row, "lyrics"));
        assert!(row_user_edited(&row, "title"), "kept from `true`");
        let o = row.as_object_mut().unwrap();
        unmark_user_edited(o, "lyrics");
        assert!(!row_emptied(&row, "lyrics"));
        assert!(row_user_edited(&row, "title"));
    }

    #[test]
    fn atomic_write_and_wpp_seed() {
        let dir = std::env::temp_dir().join(format!("rekord-sidecar-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join(FILE_ALBUM_WPP),
            r#"{"title":"Old","infoItems":[]}"#,
        )
        .unwrap();
        mutate_album(&dir, |o| {
            o.insert("genre".into(), json!("Rock"));
            Ok((true, ()))
        })
        .unwrap();
        let k = read_object(&dir.join(FILE_ALBUM));
        assert_eq!(k["title"], "Old");
        assert_eq!(k["genre"], "Rock");
        // No temp files left behind.
        let leftovers = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(leftovers, 0);
        let _ = fs::remove_dir_all(&dir);
    }
}
