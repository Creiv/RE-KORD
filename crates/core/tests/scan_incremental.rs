//! Incremental scan behaviour: upsert, skip-unchanged, prune of deleted files.

use rekord_core::db::Db;
use rekord_core::scan::{finds_changes, scan_library, scan_library_with, ScanMode};
use std::fs;
use std::path::{Path, PathBuf};

struct TempLibrary {
    root: PathBuf,
}

impl TempLibrary {
    fn new(tag: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("rekord-scan-test-{tag}-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        Self { root }
    }

    fn track(&self, rel: &str) -> PathBuf {
        let path = self.root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        // Tag-less bytes are fine: the scanner falls back to the file name.
        fs::write(&path, b"not-a-real-mp3-but-indexable").unwrap();
        path
    }

    fn db(&self) -> Db {
        Db::open(self.root.join("test.db")).unwrap()
    }
}

impl Drop for TempLibrary {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn track_count(db: &Db) -> i64 {
    db.stats(None).unwrap().track_count
}

fn album_count(db: &Db) -> i64 {
    db.stats(None).unwrap().album_count
}

#[test]
fn indexes_albums_and_loose_tracks() {
    let lib = TempLibrary::new("index");
    lib.track("Caparezza/Orbit Orbit/01.mp3");
    lib.track("Caparezza/Orbit Orbit/02.mp3");
    lib.track("Caparezza/single.mp3");
    let db = lib.db();

    let report = scan_library(&db, &lib.root).unwrap();
    assert_eq!(report.indexed_tracks, 3);
    assert_eq!(track_count(&db), 3);
    // One real album plus the synthetic "Tracks" album for the loose file.
    assert_eq!(album_count(&db), 2);
}

#[test]
fn nested_disc_folders_stay_in_the_same_album() {
    let lib = TempLibrary::new("nested");
    lib.track("Artist/Album/CD1/01.mp3");
    lib.track("Artist/Album/CD2/01.mp3");
    lib.track("Artist/Album/root.mp3");
    let db = lib.db();

    let report = scan_library(&db, &lib.root).unwrap();
    assert_eq!(report.indexed_tracks, 3, "nested files must not be dropped");
    assert_eq!(album_count(&db), 1);
}

#[test]
fn second_scan_skips_unchanged_files() {
    let lib = TempLibrary::new("unchanged");
    lib.track("Artist/Album/01.mp3");
    lib.track("Artist/Album/02.mp3");
    let db = lib.db();

    scan_library(&db, &lib.root).unwrap();
    let again = scan_library(&db, &lib.root).unwrap();
    assert_eq!(again.unchanged, 2);
    assert_eq!(again.indexed_tracks, 0);
    assert_eq!(track_count(&db), 2);
}

#[test]
fn deleted_folders_are_pruned() {
    let lib = TempLibrary::new("prune");
    lib.track("Artist/Album/01.mp3");
    lib.track("Artist/Album/02.mp3");
    lib.track("Other/Album/01.mp3");
    let db = lib.db();
    scan_library(&db, &lib.root).unwrap();
    assert_eq!(track_count(&db), 3);

    fs::remove_dir_all(lib.root.join("Artist")).unwrap();
    let report = scan_library(&db, &lib.root).unwrap();

    assert_eq!(report.removed_tracks, 2);
    assert_eq!(report.removed_albums, 1);
    assert_eq!(report.removed_artists, 1);
    assert_eq!(track_count(&db), 1);
    assert_eq!(album_count(&db), 1);
}

#[test]
fn pruning_one_track_leaves_its_album_and_artist_alone() {
    let lib = TempLibrary::new("prune-one");
    lib.track("Artist/Album/01.mp3");
    lib.track("Artist/Album/02.mp3");
    let db = lib.db();
    scan_library(&db, &lib.root).unwrap();

    fs::remove_file(lib.root.join("Artist/Album/01.mp3")).unwrap();
    let report = scan_library(&db, &lib.root).unwrap();

    // An album that still holds a track is not empty: pruning must leave it be.
    assert_eq!(report.removed_tracks, 1);
    assert_eq!(report.removed_albums, 0);
    assert_eq!(report.removed_artists, 0);
    assert_eq!(track_count(&db), 1);
    assert_eq!(album_count(&db), 1);
}

#[test]
fn a_moved_file_is_reindexed_at_its_new_path() {
    let lib = TempLibrary::new("moved");
    lib.track("Artist/Album/01.mp3");
    let db = lib.db();
    scan_library(&db, &lib.root).unwrap();
    let id = db.track_id_by_rel("Artist/Album/01.mp3").unwrap();

    fs::create_dir_all(lib.root.join("Artist/Altro")).unwrap();
    fs::rename(
        lib.root.join("Artist/Album/01.mp3"),
        lib.root.join("Artist/Altro/01.mp3"),
    )
    .unwrap();
    let report = scan_library(&db, &lib.root).unwrap();

    assert_eq!(report.indexed_tracks, 1);
    // The row goes with the file (see scan_moves.rs).
    assert_eq!((report.moved_tracks, report.removed_tracks), (1, 0));
    assert_eq!(track_count(&db), 1);
    assert!(db.track_id_by_rel("Artist/Album/01.mp3").unwrap().is_none());
    assert_eq!(db.track_id_by_rel("Artist/Altro/01.mp3").unwrap(), id);
}

#[test]
fn a_changed_file_is_read_again() {
    let lib = TempLibrary::new("changed");
    let path = lib.track("Artist/Album/01.mp3");
    let db = lib.db();
    scan_library(&db, &lib.root).unwrap();

    // A different size is enough to tell the file apart from the indexed one.
    fs::write(&path, b"different bytes, longer than before").unwrap();
    let report = scan_library(&db, &lib.root).unwrap();

    assert_eq!(report.indexed_tracks, 1);
    assert_eq!(report.unchanged, 0);
    assert_eq!(track_count(&db), 1);
}

#[test]
fn a_deleted_track_leaves_the_playlist_without_a_hole() {
    let lib = TempLibrary::new("prune-playlist");
    lib.track("Artist/Album/01.mp3");
    lib.track("Artist/Album/02.mp3");
    let db = lib.db();
    scan_library(&db, &lib.root).unwrap();

    let playlist = db.create_playlist("default", "Set").unwrap();
    for rel in ["Artist/Album/01.mp3", "Artist/Album/02.mp3"] {
        let id = db.track_id_by_rel(rel).unwrap().unwrap();
        db.add_to_playlist("default", &playlist.id, id).unwrap();
    }
    assert_eq!(
        db.playlist_tracks("default", &playlist.id).unwrap().len(),
        2
    );

    fs::remove_file(lib.root.join("Artist/Album/01.mp3")).unwrap();
    scan_library(&db, &lib.root).unwrap();

    let left = db.playlist_tracks("default", &playlist.id).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].rel_path, "Artist/Album/02.mp3");
    // The playlist itself survives losing a track.
    assert_eq!(db.list_playlists("default").unwrap().len(), 1);
}

#[test]
fn an_empty_library_scans_without_complaining() {
    let lib = TempLibrary::new("empty");
    let db = lib.db();

    let report = scan_library(&db, &lib.root).unwrap();
    assert_eq!(report.indexed_tracks, 0);
    assert_eq!(report.removed_tracks, 0);
    assert_eq!(track_count(&db), 0);
}

#[test]
fn everything_gone_needs_a_full_rescan_to_prune() {
    let lib = TempLibrary::new("prune-all");
    lib.track("Artist/Album/01.mp3");
    lib.track("Other/Album/01.mp3");
    let db = lib.db();
    scan_library(&db, &lib.root).unwrap();

    for dir in ["Artist", "Other"] {
        fs::remove_dir_all(lib.root.join(dir)).unwrap();
    }
    // An empty root looks exactly like an unmounted drive: keep everything.
    let report = scan_library(&db, &lib.root).unwrap();
    assert_eq!(report.removed_tracks, 0);
    assert_eq!(report.missing_tracks, 2);
    assert!(report.prune_skipped.is_some());
    assert_eq!(track_count(&db), 2);

    // The explicit full rescan is the confirmation.
    let report = scan_library_with(&db, &lib.root, ScanMode::Full).unwrap();
    assert_eq!(report.removed_tracks, 2);
    assert!(report.prune_skipped.is_none());
    assert_eq!(track_count(&db), 0);
    assert_eq!(album_count(&db), 0);
}

#[test]
fn new_files_are_picked_up_without_touching_the_rest() {
    let lib = TempLibrary::new("add");
    lib.track("Artist/Album/01.mp3");
    let db = lib.db();
    scan_library(&db, &lib.root).unwrap();

    lib.track("Artist/Album/02.mp3");
    let report = scan_library(&db, &lib.root).unwrap();
    assert_eq!(report.indexed_tracks, 1);
    assert_eq!(report.unchanged, 1);
    assert_eq!(track_count(&db), 2);
}

#[test]
fn full_rebuild_reindexes_everything() {
    let lib = TempLibrary::new("full");
    lib.track("Artist/Album/01.mp3");
    lib.track("Artist/Album/02.mp3");
    let db = lib.db();
    scan_library(&db, &lib.root).unwrap();

    let report = scan_library_with(&db, &lib.root, ScanMode::Full).unwrap();
    assert_eq!(report.mode, "full");
    assert_eq!(report.indexed_tracks, 2);
    assert_eq!(report.unchanged, 0);
    assert_eq!(track_count(&db), 2);
}

#[test]
fn favorites_survive_an_incremental_scan() {
    let lib = TempLibrary::new("favs");
    lib.track("Artist/Album/01.mp3");
    lib.track("Artist/Album/02.mp3");
    let db = lib.db();
    scan_library(&db, &lib.root).unwrap();

    let keep = db.track_id_by_rel("Artist/Album/01.mp3").unwrap().unwrap();
    db.add_favorite("default", keep).unwrap();

    scan_library(&db, &lib.root).unwrap();
    assert_eq!(db.list_favorites("default").unwrap().len(), 1);

    // Removing the file hides the favorite with it…
    let path = lib.root.join("Artist/Album/01.mp3");
    fs::remove_file(&path).unwrap();
    scan_library(&db, &lib.root).unwrap();
    assert!(db.list_favorites("default").unwrap().is_empty());

    // …and putting it back brings the favorite back.
    lib.track("Artist/Album/01.mp3");
    scan_library(&db, &lib.root).unwrap();
    let favs = db.list_favorites("default").unwrap();
    assert_eq!(favs.len(), 1);
    assert_eq!(favs[0].rel_path, "Artist/Album/01.mp3");
}

#[test]
fn junk_folders_are_ignored() {
    let lib = TempLibrary::new("junk");
    lib.track("Artist/Album/01.mp3");
    lib.track(".kord/cache/01.mp3");
    lib.track("node_modules/pkg/01.mp3");
    let db = lib.db();

    let report = scan_library(&db, &lib.root).unwrap();
    assert_eq!(report.indexed_tracks, 1);
}

#[test]
fn missing_root_is_an_error() {
    let missing = Path::new("/definitely/not/here/rekord");
    let lib = TempLibrary::new("missing");
    let db = lib.db();
    assert!(scan_library(&db, missing).is_err());
}

/// Same files under another root: nothing is read again, but every track must
/// point at the new place, also the loose ones whose rel_path is invented.
#[test]
fn a_moved_library_points_at_the_new_files() {
    let lib = TempLibrary::new("moved");
    lib.track("Artist/Album/01.mp3");
    lib.track("Artist/loose.mp3");
    lib.track("flat.mp3");
    let data = TempLibrary::new("moved-db");
    let db = data.db();
    scan_library(&db, &lib.root).unwrap();
    let cursor = db.library_revision().unwrap().unwrap();

    let root = lib.root.with_extension("elsewhere");
    fs::rename(&lib.root, &root).unwrap();
    let report = scan_library(&db, &root).unwrap();
    assert_eq!((report.unchanged, report.indexed_tracks), (3, 0));
    let root = root.canonicalize().unwrap();
    for rel in db.all_track_rel_paths().unwrap() {
        let file = db.track_file_path_by_rel(&rel).unwrap().unwrap();
        assert!(file.starts_with(&root) && file.is_file(), "{rel}: {file:?}");
    }
    // Once: the next scan of the same place writes nothing.
    assert_eq!(db.tracks_changed_since(&cursor, 10).unwrap().0.len(), 3);
    let cursor = db.library_revision().unwrap().unwrap();
    scan_library(&db, &root).unwrap();
    assert!(db.tracks_changed_since(&cursor, 10).unwrap().0.is_empty());
    let _ = fs::remove_dir_all(&root);
}

/// The start-up check says "changed" for what a scan would act on, and only
/// for that: a scan rewrites the search index and reloads every client.
#[test]
fn the_start_up_check_sees_what_a_scan_would_do() {
    let lib = TempLibrary::new("check");
    for rel in [
        "A/One/01.mp3",
        "A/One/CD2/01.mp3",
        "A/loose.mp3",
        "flat.mp3",
    ] {
        lib.track(rel);
    }
    let data = TempLibrary::new("check-db");
    let db = data.db();
    let cover = lib.root.join("A/One/Cover.JPG");
    let steps: [(&str, &dyn Fn()); 9] = [
        ("new album", &|| drop(lib.track("B/Two/01.mp3"))),
        ("new track in the root", &|| drop(lib.track("flat 2.mp3"))),
        ("edited in place", &|| {
            fs::write(lib.root.join("A/One/01.mp3"), b"other tags").unwrap()
        }),
        ("cover added", &|| fs::write(&cover, b"img").unwrap()),
        ("cover replaced", &|| fs::write(&cover, b"image").unwrap()),
        ("cover removed", &|| fs::remove_file(&cover).unwrap()),
        ("a folder called like the loose tracks", &|| {
            lib.track("A/Tracks/01.mp3");
            fs::write(lib.root.join("A/Tracks/cover.jpg"), b"img").unwrap()
        }),
        ("nested track removed", &|| {
            fs::remove_dir_all(lib.root.join("A/One/CD2")).unwrap()
        }),
        ("loose track removed", &|| {
            fs::remove_file(lib.root.join("A/loose.mp3")).unwrap()
        }),
    ];
    assert!(finds_changes(&db, &lib.root).unwrap(), "never scanned");
    scan_library(&db, &lib.root).unwrap();
    assert!(!finds_changes(&db, &lib.root).unwrap(), "just scanned");
    for (what, change) in steps {
        change();
        assert!(finds_changes(&db, &lib.root).unwrap(), "{what}");
        scan_library(&db, &lib.root).unwrap();
        assert!(!finds_changes(&db, &lib.root).unwrap(), "after: {what}");
    }
    // Nothing a scan looks at.
    fs::write(lib.root.join("A/One/notes.txt"), b"x").unwrap();
    fs::create_dir_all(lib.root.join(".kord/artwork")).unwrap();
    fs::create_dir_all(lib.root.join("Empty/Album")).unwrap();
    assert!(!finds_changes(&db, &lib.root).unwrap());
}
