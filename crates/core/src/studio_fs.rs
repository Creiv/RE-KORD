//! Local folder browser under music_root (download destination), plus the
//! deletions the Studio can ask for.

use crate::layout::is_audio_name;
use crate::path_util::{
    has_reserved_segment, join_under_root, rel_path_looks_like_album_folder, safe_dir_name,
    safe_rel_path, under_root,
};
use anyhow::{bail, Result};
use serde::Serialize;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Symlink loops are already excluded (directory symlinks are not followed);
/// this only keeps a pathological tree from eating the stack.
const MAX_ALBUM_DEPTH: usize = 8;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FsDirEntry {
    pub name: String,
    pub rel_path: String,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FsListResponse {
    pub path: String,
    pub parent: Option<String>,
    pub dirs: Vec<FsDirEntry>,
    pub music_root: String,
}

pub fn list_dirs(music_root: &Path, rel: &str) -> Result<FsListResponse> {
    let path_rel = safe_rel_path(rel)?;
    let abs = join_under_root(music_root, &path_rel)?;
    if !abs.is_dir() || !under_root(&abs, music_root) {
        bail!("path not found");
    }
    let mut dirs = Vec::new();
    let mut entries: Vec<_> = fs::read_dir(&abs)?.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        if !meta.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || has_reserved_segment(&name) {
            continue;
        }
        let child_rel = if path_rel.is_empty() {
            name.clone()
        } else {
            format!("{path_rel}/{name}")
        };
        dirs.push(FsDirEntry {
            name,
            rel_path: child_rel,
        });
    }
    let parent = if path_rel.is_empty() {
        None
    } else {
        let mut parts: Vec<&str> = path_rel.split('/').collect();
        parts.pop();
        Some(parts.join("/"))
    };
    Ok(FsListResponse {
        path: path_rel,
        parent,
        dirs,
        music_root: music_root.to_string_lossy().into_owned(),
    })
}

pub fn mkdir(music_root: &Path, parent: &str, name: &str) -> Result<String> {
    let parent_rel = safe_rel_path(parent)?;
    // Block creating folders deeper than Artist/Album (parent already ≥2 segments).
    let depth = parent_rel.split('/').filter(|s| !s.is_empty()).count();
    if depth >= 2 {
        bail!("cannot create folder inside an album directory");
    }
    let dir_name = safe_dir_name(name)?;
    let abs_parent = join_under_root(music_root, &parent_rel)?;
    if !abs_parent.is_dir() || !under_root(&abs_parent, music_root) {
        bail!("parent not found");
    }
    let dest = abs_parent.join(&dir_name);
    if dest.exists() {
        bail!("already exists");
    }
    fs::create_dir(&dest)?;
    let rel = if parent_rel.is_empty() {
        dir_name
    } else {
        format!("{parent_rel}/{dir_name}")
    };
    Ok(rel)
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FsSearchHit {
    pub name: String,
    pub rel_path: String,
}

/// Folder names as the search compares them: accents and case folded,
/// full-width punctuation mapped back, then letters and digits only. So
/// "what?!" finds the "What？!" yt-dlp wrote and "cafe" finds "Café".
fn dir_search_key(s: &str) -> String {
    crate::db::text::fold_search(s)
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect()
}

pub fn search_dirs(music_root: &Path, q: &str, limit: usize) -> Result<(Vec<FsSearchHit>, bool)> {
    let query = q.trim().to_lowercase();
    if query.len() < 2 {
        return Ok((vec![], false));
    }
    let query_key = dir_search_key(&query);
    let mut results = Vec::new();
    let mut truncated = false;
    fn walk(
        dir: &Path,
        prefix: &str,
        needle: (&str, &str),
        results: &mut Vec<FsSearchHit>,
        limit: usize,
        truncated: &mut bool,
        depth: usize,
    ) {
        if results.len() >= limit || depth > 3 {
            if results.len() >= limit {
                *truncated = true;
            }
            return;
        }
        let Ok(rd) = fs::read_dir(dir) else {
            return;
        };
        for entry in rd.flatten() {
            if results.len() >= limit {
                *truncated = true;
                return;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || has_reserved_segment(&name) {
                continue;
            }
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            let (query, query_key) = needle;
            let hit = name.to_lowercase().contains(query)
                || (!query_key.is_empty() && dir_search_key(&name).contains(query_key));
            if hit {
                results.push(FsSearchHit {
                    name: name.clone(),
                    rel_path: rel.clone(),
                });
            }
            // Only descend one level under artist for album search.
            if depth < 2 {
                walk(
                    &entry.path(),
                    &rel,
                    needle,
                    results,
                    limit,
                    truncated,
                    depth + 1,
                );
            }
        }
    }
    walk(
        music_root,
        "",
        (&query, &query_key),
        &mut results,
        limit,
        &mut truncated,
        0,
    );
    Ok((results, truncated))
}

/// Outcome of a delete request: what left the disk and what the hub refused to
/// touch, so the client can tell the user instead of pretending it all worked.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeletedAudio {
    pub deleted: Vec<String>,
    pub skipped: Vec<String>,
    /// Some were skipped because the music folder cannot be written.
    pub read_only: bool,
}

/// Deletes single audio files inside the library.
///
/// Everything else is skipped rather than fatal: a stale rel path (file already
/// gone, renamed by hand) should not abort the rest of the list. `under_root`
/// resolves symlinks, so a link pointing outside the library cannot be used to
/// erase files elsewhere on the host.
pub fn delete_audio_files(music_root: &Path, rels: &[String]) -> DeletedAudio {
    delete_tracks(music_root, rels, |_| None)
}

/// Same for tracks of the catalog: `file_of` tells where a track really is.
/// The path of a loose one is made up (`Artist/Tracks/song.mp3` for
/// `Artist/song.mp3`). Reported by the path they were asked with.
pub fn delete_tracks(
    music_root: &Path,
    rels: &[String],
    file_of: impl Fn(&str) -> Option<PathBuf>,
) -> DeletedAudio {
    delete_tracks_with(music_root, rels, file_of, |file| fs::remove_file(file))
}

fn delete_tracks_with(
    music_root: &Path,
    rels: &[String],
    file_of: impl Fn(&str) -> Option<PathBuf>,
    remove: impl Fn(&Path) -> io::Result<()>,
) -> DeletedAudio {
    let mut out = DeletedAudio::default();
    for raw in rels {
        let Ok(rel) = safe_rel_path(raw) else {
            out.skipped.push(raw.clone());
            continue;
        };
        let Ok(abs) = join_under_root(music_root, &rel) else {
            out.skipped.push(rel);
            continue;
        };
        // The file that plays is the one to delete. A path from before the
        // library was moved is no use.
        let abs = file_of(&rel)
            .filter(|p| p.is_file() && under_root(p, music_root))
            .unwrap_or(abs);
        let name = abs
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if rel.is_empty()
            || !abs.is_file()
            || !under_root(&abs, music_root)
            || !is_audio_name(&name)
        {
            out.skipped.push(rel);
            continue;
        }
        match remove(&abs) {
            Ok(()) => out.deleted.push(rel),
            Err(e) => {
                let e = said_plainly(e, || abs.symlink_metadata().is_ok());
                out.read_only |= crate::metadata::error::is_read_only(&e);
                out.skipped.push(rel);
            }
        }
    }
    out
}

/// Android answers "no such file" to an app that may only listen and deletes the file
/// of another: one that is still there was refused.
fn said_plainly(e: io::Error, still_there: impl FnOnce() -> bool) -> io::Error {
    let not_so = matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::DirectoryNotEmpty
    );
    if not_so && still_there() {
        return io::ErrorKind::PermissionDenied.into();
    }
    e
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DeletedAlbumFolder {
    pub folder: String,
    pub deleted: Vec<String>,
}

/// Deletes an album folder whole: audio, cover and sidecars.
///
/// Two guards keep a wrong path from taking out more than an album: the path
/// must be at least `Artist/Album` deep, and it must actually contain audio.
pub fn delete_album_folder(music_root: &Path, album_rel: &str) -> Result<DeletedAlbumFolder> {
    let rel = safe_rel_path(album_rel)?;
    if !rel_path_looks_like_album_folder(&rel) {
        bail!("album path must be an album folder under an artist");
    }
    let abs = join_under_root(music_root, &rel)?;
    if !abs.is_dir() || !under_root(&abs, music_root) {
        bail!("album folder not found");
    }
    let mut deleted = Vec::new();
    collect_audio(&abs, &rel, &mut deleted, 0);
    if deleted.is_empty() {
        bail!("no audio files in album folder");
    }
    fs::remove_dir_all(&abs).map_err(|e| {
        said_plainly(e, || {
            let mut left = Vec::new();
            collect_audio(&abs, &rel, &mut left, 0);
            left.len() == deleted.len()
        })
    })?;
    deleted.sort();
    Ok(DeletedAlbumFolder {
        folder: rel,
        deleted,
    })
}

/// The same for an album made by the tags of its files: they may lie among
/// others, so they are deleted one by one, with the cover and the sidecars the
/// album keeps for itself. A folder left empty goes too.
pub fn delete_tagged_album(
    db: &crate::db::Db,
    music_root: &Path,
    album_key: &str,
) -> Result<DeletedAlbumFolder> {
    let key = safe_rel_path(album_key)?;
    let Some(home) = crate::places::album_home(db, music_root, &key)? else {
        bail!("album folder not found");
    };
    let files: Vec<(String, Option<PathBuf>)> = db
        .tracks_by_album_folder(&key)?
        .into_iter()
        .map(|t| {
            let file = db.track_file_path_by_rel(&t.rel_path).ok().flatten();
            (t.rel_path, file)
        })
        .collect();
    let rels: Vec<String> = files.iter().map(|(rel, _)| rel.clone()).collect();
    let file_of = |rel: &str| {
        let found = files.iter().find(|(r, _)| r == rel)?;
        found.1.clone()
    };
    let report = delete_tracks(music_root, &rels, file_of);
    if report.deleted.is_empty() {
        if report.read_only {
            return Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied).into());
        }
        bail!("no audio files in album folder");
    }
    if report.skipped.is_empty() {
        for entry in fs::read_dir(&home).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if crate::cover::is_cover_name(&name)
                || crate::metadata::sidecar::is_sidecar_name(&name)
            {
                let _ = crate::watcher::own_remove(&entry.path());
            }
        }
        // Discs first. Only empty ones: `remove_dir` says no to the others.
        let mut dirs: Vec<PathBuf> = files
            .iter()
            .filter_map(|(rel, _)| music_root.join(rel).parent().map(Path::to_path_buf))
            .filter(|dir| dir != music_root)
            .collect();
        dirs.push(home);
        dirs.sort_by_key(|dir| std::cmp::Reverse(dir.components().count()));
        dirs.dedup();
        for dir in dirs {
            let name = dir.file_name().unwrap_or_default().to_string_lossy();
            if !crate::scan::is_common_folder(&name) {
                let _ = fs::remove_dir(&dir);
            }
        }
    }
    Ok(DeletedAlbumFolder {
        folder: key,
        deleted: report.deleted,
    })
}

/// Audio rel paths under `dir`. Uses `file_type` (which does not follow links)
/// so a symlinked directory is listed, never descended into.
fn collect_audio(dir: &Path, prefix: &str, out: &mut Vec<String>, depth: usize) {
    if depth > MAX_ALBUM_DEPTH {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = format!("{prefix}/{name}");
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            collect_audio(&entry.path(), &rel, out, depth + 1);
        } else if kind.is_file() && is_audio_name(&name) {
            out.push(rel);
        }
    }
}

#[cfg(test)]
mod delete_tests {
    use super::*;

    #[test]
    fn a_file_said_to_be_gone_that_is_still_there_was_refused() {
        let root = std::env::temp_dir().join(format!("rekord-refused-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("A/B")).unwrap();
        fs::write(root.join("A/B/1.mp3"), b"x").unwrap();
        let rels = ["A/B/1.mp3".to_string()];
        let gone = || Err(io::ErrorKind::NotFound.into());
        let phone = delete_tracks_with(&root, &rels, |_| None, |_| gone());
        assert!(phone.read_only && phone.deleted.is_empty());
        // Another program was quicker.
        let raced = delete_tracks_with(
            &root,
            &rels,
            |_| None,
            |file| {
                fs::remove_file(file)?;
                gone()
            },
        );
        assert!(!raced.read_only);
        assert_eq!(raced.skipped, rels);
        let _ = fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod dir_search_tests {
    use super::*;

    #[test]
    fn folder_search_ignores_punctuation_and_full_width_marks() {
        let root = std::env::temp_dir().join(format!("rekord-dirsearch-{}", uuid::Uuid::new_v4()));
        for d in ["Who？!/What？!", "Café Noir/Nuit", "Plain/Album"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let names = |q: &str| -> Vec<String> {
            let (hits, _) = search_dirs(&root, q, 20).unwrap();
            let mut v: Vec<String> = hits.into_iter().map(|h| h.rel_path).collect();
            v.sort();
            v
        };
        assert_eq!(names("what?!"), vec!["Who？!/What？!"]);
        // Names match on their own segment, as before.
        assert_eq!(names("who"), vec!["Who？!"]);
        assert_eq!(names("cafe"), vec!["Café Noir"]);
        assert_eq!(names("zz"), Vec::<String>::new());
        let _ = fs::remove_dir_all(&root);
    }
}
