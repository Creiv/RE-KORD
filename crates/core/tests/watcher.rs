//! The folder watcher on real folders: it lets go of a music folder that is
//! gone, comes back with it, and catches up with what it did not see.

#[path = "http_support/mod.rs"]
mod support;

use axum::http::{Method, StatusCode};
use rekord_core::scan::ScanMode;
use rekord_core::watcher::{self, Timing};
use serde_json::json;
use std::fs;
use std::time::{Duration, Instant};
use support::{req, Hub};

const MS: fn(u64) -> Duration = Duration::from_millis;

/// A hub with an indexed library, whose watcher does not wait for seconds.
async fn hub(tag: &str, files: &[&str]) -> Hub {
    let hub = Hub::new(tag);
    hub.state.watcher.set_timing(Timing {
        quiet: MS(300),
        root_check: MS(100),
        first_look: MS(300),
        retry: (MS(1500), MS(6000)),
    });
    for rel in files {
        hub.file(rel, b"x");
    }
    hub.state
        .run_scan_mode(ScanMode::Incremental)
        .await
        .unwrap();
    hub
}

fn rel_paths(hub: &Hub) -> Vec<String> {
    let mut v = hub.state.db.all_track_rel_paths().unwrap();
    v.sort();
    v
}

fn scans(hub: &Hub) -> usize {
    let jobs = hub.state.jobs.list();
    jobs.iter().filter(|j| j.kind == "scan").count()
}

fn epoch(hub: &Hub) -> u64 {
    hub.state.db.stats(None).unwrap().index_epoch
}

async fn wait_for(what: &str, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !ok() {
        assert!(Instant::now() < end, "timed out: {what}");
        tokio::time::sleep(MS(25)).await;
    }
}

async fn watching(hub: &Hub) {
    watcher::start(&hub.state);
    wait_for("the watch", || hub.state.watcher.status(true).running).await;
}

/// Past the first comparison with the disk: from here on only events count.
async fn settled(hub: &Hub) {
    watching(hub).await;
    tokio::time::sleep(MS(1000)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn files_changed_while_the_hub_was_off_are_found_at_start_up() {
    let hub = hub("watch-off", &["A/One/01.mp3", "A/Gone/01.mp3"]).await;
    // Not the size of the one that goes: that would be the same file, moved.
    hub.file("B/New/01.mp3", b"new");
    fs::remove_dir_all(hub.root.join("A/Gone")).unwrap();
    assert!(!hub.state.needs_initial_scan());
    watcher::start(&hub.state);
    wait_for("the scan", || {
        rel_paths(&hub) == ["A/One/01.mp3", "B/New/01.mp3"]
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unchanged_library_is_not_scanned_at_start_up() {
    let hub = hub(
        "watch-same",
        &["A/One/01.mp3", "A/One/cover.jpg", "A/loose.mp3", "flat.mp3"],
    )
    .await;
    let before = (scans(&hub), epoch(&hub));
    settled(&hub).await;
    assert_eq!((scans(&hub), epoch(&hub)), before);
}

/// The disk is mounted after the hub started.
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_that_shows_up_late_is_watched_and_indexed() {
    let hub = hub("watch-late", &["A/One/01.mp3"]).await;
    let away = hub.base.join("away");
    fs::rename(&hub.root, &away).unwrap();
    watcher::start(&hub.state);
    wait_for("the missing folder", || {
        hub.state.watcher.status(true).root_missing
    })
    .await;
    assert!(!hub.state.watcher.status(true).running);

    fs::create_dir_all(away.join("A/Two")).unwrap();
    fs::write(away.join("A/Two/01.mp3"), b"two").unwrap();
    fs::rename(&away, &hub.root).unwrap();
    wait_for("the new album", || rel_paths(&hub).len() == 2).await;
    let status = hub.state.watcher.status(true);
    assert!(status.running && !status.root_missing, "{status:?}");
    // And it listens again.
    hub.file("A/Three/01.mp3", b"three");
    wait_for("the next album", || rel_paths(&hub).len() == 3).await;
}

/// Unplugged and plugged in again: another folder is at the same path, and no
/// event says so.
#[tokio::test(flavor = "multi_thread")]
async fn a_disk_that_comes_back_is_watched_again() {
    let hub = hub("watch-replug", &["A/One/01.mp3"]).await;
    settled(&hub).await;
    let disk = hub.base.join("disk");
    fs::rename(&hub.root, &disk).unwrap();
    // What is left of the mount point.
    fs::create_dir_all(&hub.root).unwrap();
    tokio::time::sleep(MS(1000)).await;
    assert_eq!(
        rel_paths(&hub),
        ["A/One/01.mp3"],
        "an empty folder keeps all"
    );

    fs::remove_dir(&hub.root).unwrap();
    fs::create_dir_all(disk.join("B/New")).unwrap();
    fs::write(disk.join("B/New/01.mp3"), b"new").unwrap();
    fs::rename(&disk, &hub.root).unwrap();
    wait_for("the new album", || rel_paths(&hub).len() == 2).await;
    hub.file("B/New/02.mp3", b"second");
    wait_for("the next track", || rel_paths(&hub).len() == 3).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missing_folder_is_not_scanned_over_and_over() {
    let hub = hub("watch-renamed", &["A/One/01.mp3"]).await;
    settled(&hub).await;
    let before = scans(&hub);
    hub.file("A/One/02.mp3", b"second");
    fs::rename(&hub.root, hub.base.join("renamed")).unwrap();
    tokio::time::sleep(MS(2500)).await;
    assert_eq!(scans(&hub), before);
    let status = hub.state.watcher.status(true);
    assert!(status.root_missing && !status.running, "{status:?}");
    assert!(!status.pending);
    assert_eq!(rel_paths(&hub), ["A/One/01.mp3"]);
}

/// A scan that keeps failing is tried again less and less often.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_failing_scan_is_retried_later() {
    use std::os::unix::fs::PermissionsExt;
    let hub = hub("watch-fails", &["A/One/01.mp3"]).await;
    settled(&hub).await;
    let before = scans(&hub);
    let mode = |m| fs::set_permissions(&hub.root, fs::Permissions::from_mode(m)).unwrap();
    hub.file("A/One/02.mp3", b"second");
    mode(0o311);
    if fs::read_dir(&hub.root).is_ok() {
        return; // root reads everything
    }
    tokio::time::sleep(MS(3000)).await;
    let failed = scans(&hub) - before;
    assert!((1..=2).contains(&failed), "{failed} scans");
    mode(0o755);
    wait_for("the retry", || rel_paths(&hub).len() == 2).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn switching_it_off_stops_it_and_on_catches_up() {
    let hub = hub("watch-switch", &["A/One/01.mp3"]).await;
    settled(&hub).await;
    let switch = |on: bool| {
        hub.send(
            req(Method::PUT, "/api/v1/library/watch")
                .json(json!({ "enabled": on }))
                .build(),
        )
    };
    let off = switch(false).await;
    assert_eq!(off.status, StatusCode::OK);
    assert_eq!(off.json()["data"]["running"], false);
    hub.file("B/New/01.mp3", b"new");
    tokio::time::sleep(MS(800)).await;
    assert_eq!(rel_paths(&hub).len(), 1);
    let on = switch(true).await.json();
    assert_eq!(on["data"]["running"], true, "{on}");
    assert_eq!(on["data"]["rootMissing"], false);
    wait_for("what changed meanwhile", || rel_paths(&hub).len() == 2).await;
}

fn track_id(hub: &Hub, rel: &str) -> Option<i64> {
    hub.state.db.track_id_by_rel(rel).unwrap()
}

/// Scans of the whole library show up as jobs, folder scans do not.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_album_is_indexed_without_scanning_the_library() {
    let hub = hub("watch-folder", &["A/One/01.mp3", "A/loose.mp3", "flat.mp3"]).await;
    settled(&hub).await;
    let before = scans(&hub);
    hub.file("A/Two/01.mp3", b"two");
    hub.file("B/New/01.mp3", b"new");
    wait_for("the new albums", || rel_paths(&hub).len() == 5).await;
    // Edited where it is.
    let id = track_id(&hub, "A/One/01.mp3");
    let since = hub.state.db.library_revision().unwrap().unwrap();
    hub.file("A/One/01.mp3", b"other tags");
    wait_for("the edited file", || {
        let (updated, _) = hub.state.db.tracks_changed_since(&since, 10).unwrap();
        updated.iter().any(|t| Some(t.id) == id)
    })
    .await;
    // A file no scan cares about. The epoch moves at the end of a scan, after
    // its tracks can be read.
    wait_for("the end of that scan", || !hub.state.is_scanning()).await;
    let quiet = epoch(&hub);
    hub.file("A/One/notes.txt", b"x");
    fs::create_dir_all(hub.root.join("Empty")).unwrap();
    tokio::time::sleep(MS(800)).await;
    assert_eq!(epoch(&hub), quiet);
    assert!(!hub.state.watcher.status(true).pending);
    assert_eq!(scans(&hub), before);
    assert_eq!(rel_paths(&hub).len(), 5);
}

/// Renames keep the row (and what hangs on it), deletions drop it: a folder
/// scan never takes the first for the second.
#[tokio::test(flavor = "multi_thread")]
async fn renamed_moved_and_deleted_files_are_told_apart() {
    let files: Vec<String> = (0..6).map(|i| format!("Fill/Album/{i}.mp3")).collect();
    let mut files: Vec<&str> = files.iter().map(String::as_str).collect();
    files.extend(["A/Old/01.mp3", "B/Album/01.mp3"]);
    let hub = hub("watch-moves", &files).await;
    // Every file a size of its own.
    for (i, rel) in files.iter().enumerate() {
        hub.file(rel, &vec![b'x'; 10 + i]);
    }
    hub.state.run_scan_blocking().await.unwrap();
    let id = track_id(&hub, "A/Old/01.mp3").unwrap();
    hub.state.db.add_favorite("default", id).unwrap();
    settled(&hub).await;

    let at = |rel: &str| hub.root.join(rel);
    fs::rename(at("A/Old"), at("A/New")).unwrap();
    wait_for("the renamed album", || {
        track_id(&hub, "A/New/01.mp3") == Some(id)
    })
    .await;
    // Into a folder that sorts after, and one that sorts before.
    fs::rename(at("A/New/01.mp3"), at("B/Album/02.mp3")).unwrap();
    wait_for("the moved track", || {
        track_id(&hub, "B/Album/02.mp3") == Some(id)
    })
    .await;
    fs::create_dir_all(at("A/Back")).unwrap();
    fs::rename(at("B/Album/02.mp3"), at("A/Back/01.mp3")).unwrap();
    wait_for("the track moved back", || {
        track_id(&hub, "A/Back/01.mp3") == Some(id)
    })
    .await;
    assert_eq!(hub.state.db.list_favorites("default").unwrap().len(), 1);
    assert_eq!(rel_paths(&hub).len(), 8);

    fs::remove_dir_all(at("B/Album")).unwrap();
    wait_for("the deleted album", || rel_paths(&hub).len() == 7).await;
    assert_eq!(track_id(&hub, "B/Album/01.mp3"), None);
}

/// A move to another disk copies first and deletes at the end: by then the
/// copy is in the catalog and its folder is quiet.
#[tokio::test(flavor = "multi_thread")]
async fn a_slow_move_is_still_a_move() {
    let hub = hub("watch-copy", &["A/Old/01.mp3", "B/Keep/01.mp3"]).await;
    hub.file("A/Old/01.mp3", b"the song");
    hub.state.run_scan_blocking().await.unwrap();
    let id = track_id(&hub, "A/Old/01.mp3").unwrap();
    hub.state.db.add_favorite("default", id).unwrap();
    // It has been there for a while.
    let backdate = "UPDATE tracks SET added_at = '2020-01-01T00:00:00.000Z'";
    hub.state
        .db
        .with_conn(|c| Ok(c.execute(backdate, [])?))
        .unwrap();
    settled(&hub).await;
    let old = hub.root.join("A/Old/01.mp3");
    let copy = hub.file("B/New/01.mp3", b"the song");
    let mtime = fs::metadata(&old).unwrap().modified().unwrap();
    let file = fs::File::options().write(true).open(&copy).unwrap();
    file.set_modified(mtime).unwrap();
    wait_for("the copy", || rel_paths(&hub).len() == 3).await;
    fs::remove_dir_all(hub.root.join("A/Old")).unwrap();
    wait_for("the move", || rel_paths(&hub).len() == 2).await;
    assert_eq!(track_id(&hub, "B/New/01.mp3"), Some(id));
    assert_eq!(hub.state.db.list_favorites("default").unwrap().len(), 1);
}

/// While the hub writes music files nothing is indexed by halves; what
/// changed elsewhere meanwhile is not forgotten.
#[tokio::test(flavor = "multi_thread")]
async fn a_download_is_indexed_once_when_it_is_complete() {
    let hub = hub("watch-download", &["A/One/01.mp3"]).await;
    settled(&hub).await;
    let before = (scans(&hub), epoch(&hub));
    let hold = hub.state.watcher.hold();
    let half = hub.file("New/Album/01.webm", b"half");
    tokio::time::sleep(MS(900)).await;
    assert_eq!((scans(&hub), epoch(&hub)), before, "a pause of yt-dlp");
    fs::remove_file(half).unwrap();
    hub.file("New/Album/01.opus", b"complete");
    hub.state.rescan_path("New/Album").await.unwrap();
    drop(hold);
    tokio::time::sleep(MS(900)).await;
    assert_eq!((scans(&hub), epoch(&hub)), (before.0, before.1 + 1));
    assert_eq!(rel_paths(&hub), ["A/One/01.mp3", "New/Album/01.opus"]);

    let hold = hub.state.watcher.hold();
    hub.file("B/Mine/01.mp3", b"mine");
    hub.file("New/Album/02.opus", b"second");
    tokio::time::sleep(MS(500)).await;
    hub.state.rescan_path("New/Album").await.unwrap();
    assert_eq!(rel_paths(&hub).len(), 3);
    drop(hold);
    wait_for("the album copied meanwhile", || rel_paths(&hub).len() == 4).await;
    assert_eq!(scans(&hub), before.0);
}

/// Nobody said a word about it (a phone, other apps): it is found when asked to
/// look, and not looked for again right after.
#[tokio::test(flavor = "multi_thread")]
async fn asked_to_look_again_it_finds_what_nobody_announced() {
    let hub = hub("watch-again", &["Artist/Album/01.mp3"]).await;
    watching(&hub).await;
    settled(&hub).await;
    let forget = |hub: &Hub| {
        let sql = "DELETE FROM tracks";
        hub.state.db.with_conn(|c| Ok(c.execute(sql, [])?)).unwrap();
    };
    forget(&hub);
    let before = scans(&hub);
    hub.state.watcher.look_again(MS(60_000));
    tokio::time::sleep(MS(800)).await;
    assert_eq!(scans(&hub), before, "it had just looked");
    hub.state.watcher.look_again(Duration::ZERO);
    wait_for("the look", || rel_paths(&hub).len() == 1).await;
}

/// A scan of one folder in between is not the scan of the library somebody is
/// waiting for (a deleted album, a download into the root).
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_scan_does_not_stand_in_for_the_library() {
    let hub = hub("watch-turns", &["A/One/01.mp3", "A/Gone/01.mp3"]).await;
    let running = hub.state.try_scan_lease().unwrap();
    hub.file("B/New/01.mp3", b"new");
    fs::remove_dir_all(hub.root.join("A/Gone")).unwrap();
    let state = hub.state.clone();
    let library = tokio::spawn(async move { state.rescan_after_change().await });
    tokio::time::sleep(MS(100)).await;
    drop(running);
    hub.state
        .rescan_folders(vec!["A/One".into()])
        .await
        .unwrap();
    library.await.unwrap().unwrap();
    assert_eq!(rel_paths(&hub), ["A/One/01.mp3", "B/New/01.mp3"]);
}

/// A new music folder that was empty when it was chosen: the old library goes
/// when music shows up in it, not at the next start.
#[tokio::test(flavor = "multi_thread")]
async fn music_that_shows_up_in_a_new_folder_replaces_the_old_library() {
    let hub = hub("watch-fill", &["Old/One/01.mp3", "Old/Two/01.mp3"]).await;
    settled(&hub).await;
    let new = hub.base.join("new");
    fs::create_dir_all(&new).unwrap();
    let path = req(Method::PUT, "/api/v1/library/path").json(json!({ "music_root": new }));
    assert_eq!(hub.send(path.build()).await.status, StatusCode::OK);
    tokio::time::sleep(MS(1500)).await;
    assert_eq!(rel_paths(&hub).len(), 2, "an empty folder keeps all");
    fs::create_dir_all(new.join("New/Album")).unwrap();
    fs::write(new.join("New/Album/01.mp3"), b"new").unwrap();
    wait_for("the new library alone", || {
        rel_paths(&hub) == ["New/Album/01.mp3"]
    })
    .await;
}

/// Deleted and made again at once: a file system likes to give the new folder
/// the number of the old one, but the watch went with the old one.
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_made_again_at_once_is_watched_again() {
    let hub = hub("watch-again", &["A/One/01.mp3"]).await;
    settled(&hub).await;
    fs::remove_dir_all(&hub.root).unwrap();
    fs::create_dir(&hub.root).unwrap();
    tokio::time::sleep(MS(1000)).await;
    hub.file("B/New/01.mp3", b"new");
    wait_for("the new album", || track_id(&hub, "B/New/01.mp3").is_some()).await;
}

/// `\` is a letter in a file name here, not a separator.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_backslash_in_a_name_is_part_of_it() {
    let hub = hub("watch-slash", &["A/One/01.mp3"]).await;
    settled(&hub).await;
    hub.file("AC\\DC/Album/01.mp3", b"new");
    wait_for("the new album", || rel_paths(&hub).len() == 2).await;
}

/// `lost+found` at the root of a disk, or somebody's private folder: the rest
/// of the library is watched all the same, folders made later too.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_folder_the_hub_may_not_read_does_not_stop_the_watch() {
    use std::os::unix::fs::PermissionsExt;
    let hub = hub("watch-denied", &["A/One/01.mp3", "Z/One/01.mp3"]).await;
    let private = ["lost+found", "B/private"].map(|dir| hub.root.join(dir));
    for dir in &private {
        fs::create_dir_all(dir).unwrap();
        fs::set_permissions(dir, fs::Permissions::from_mode(0o000)).unwrap();
    }
    if fs::read_dir(&private[0]).is_ok() {
        return; // root reads everything
    }
    settled(&hub).await;
    assert_eq!(hub.state.watcher.status(true).error, None);
    let files = [
        "A/One/02.mp3",
        "B/One/01.mp3",
        "Z/One/02.mp3",
        "New/One/01.mp3",
        "New/One/02.mp3",
    ];
    for (i, rel) in files.iter().enumerate() {
        hub.file(rel, b"new");
        wait_for(rel, || rel_paths(&hub).len() == 3 + i).await;
    }
    for dir in &private {
        fs::set_permissions(dir, fs::Permissions::from_mode(0o755)).unwrap();
    }
}
