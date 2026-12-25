//! Is there anything for a scan to do? Asked at start-up and when the music
//! folder comes back: a scan of an unchanged library would rewrite the search
//! index and make every client load again.

use super::{collect_groups, size_and_mtime};
use crate::cover::find_cover_in_dir;
use crate::db::Db;
use crate::layout::{self, PreferredLayout};
use anyhow::{Context, Result};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use tracing::info;

/// Files or folder covers added, removed, replaced or edited since they were
/// indexed. Reads folders and file dates only: opens nothing, writes nothing.
pub fn finds_changes(db: &Db, music_root: &Path) -> Result<bool> {
    let root = music_root
        .canonicalize()
        .with_context(|| format!("canonicalize {}", music_root.display()))?;
    let mut layout = layout::load_layout(&root);
    // Tags only name the group of the files in the root: files are compared by
    // their real path, so there is no need to open them.
    layout.preferred_layout = PreferredLayout::default();
    layout.fallbacks.clear();
    let by_tags = db.grouped_by_tags();
    let collected = if by_tags {
        // Every file by itself: what is grouped comes after, from the catalog.
        super::by_tags::one_group(&root)?
    } else {
        collect_groups(&root, &layout)?
    };
    let mut known = db.indexed_files()?;
    let stored = db.album_folder_covers()?;
    // Loose tracks can share the key of a real "Tracks" folder: as in a scan,
    // the last group gives the cover.
    let mut covers = HashMap::new();
    let changed = |path: &Path| {
        info!(path = %path.display(), "differs from the catalog");
        Ok(true)
    };

    for group in &collected.groups {
        for (path, _) in &group.files {
            let Ok(meta) = fs::metadata(path) else {
                continue;
            };
            if known.remove(path) != Some(size_and_mtime(&meta)) {
                return changed(path);
            }
        }
        let Some(dir) = group.cover_dir.as_deref() else {
            continue;
        };
        let found = find_cover_in_dir(dir).and_then(|p| crate::db::cover_version_of(&p));
        covers.insert(&group.folder_key, (dir, found));
    }
    for (folder_key, (dir, found)) in covers {
        // An album without a row has no known file either; only the group of
        // the root can miss here, under a name that comes from the tags.
        if stored.get(folder_key).is_some_and(|cover| found != *cover) {
            return changed(dir);
        }
    }
    if by_tags {
        // No file changed: the catalog knows the tags of them all.
        let groups = super::by_tags::collect(
            db,
            &root,
            &layout,
            &Default::default(),
            None,
            &mut Default::default(),
        )?
        .groups;
        for (key, dir) in groups
            .iter()
            .filter_map(|g| Some((&g.folder_key, g.cover_dir.as_deref()?)))
        {
            let found = find_cover_in_dir(dir).and_then(|p| crate::db::cover_version_of(&p));
            if stored.get(key).is_some_and(|cover| found != *cover) {
                return changed(dir);
            }
        }
    }
    // Not listed: gone, or in a folder that could not be read this time.
    for path in known.keys() {
        if matches!(path.try_exists(), Ok(false)) {
            return changed(path);
        }
    }
    Ok(false)
}
