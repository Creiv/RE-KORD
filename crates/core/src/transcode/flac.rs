//! FLAC copies for players that cannot decode WMA, AIFF or ALAC, kept in
//! `<data_dir>/cache/transcode`.
//!
//! A conversion belongs to the hub, not to the request that asked for it: a
//! player that gives up on a long file and connects again finds it further
//! ahead, or done. Few run at once, and one nobody waits for gives its place
//! to one somebody does.

use crate::sync::LockRecover;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::{watch, Semaphore};
use tokio::task::AbortHandle;

/// Largest size the cache may reach before the oldest files are dropped.
const CACHE_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// A whole-file conversion must finish within this (multi-hour DJ sets included).
const CONVERT_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// Each one keeps a core and the disk busy.
const MAX_CONVERSIONS: usize = 2;
/// File being written.
const PART_SUFFIX: &str = ".part.flac";

struct Conversion {
    /// `Some(converted)` at the end; whoever waits holds a receiver.
    done: Arc<watch::Sender<Option<bool>>>,
    /// `None` while it waits for its turn.
    running_since: Option<Instant>,
    task: AbortHandle,
}

/// Conversions under way or waiting for their turn, by target file.
fn conversions() -> &'static Mutex<HashMap<PathBuf, Conversion>> {
    static ALL: OnceLock<Mutex<HashMap<PathBuf, Conversion>>> = OnceLock::new();
    ALL.get_or_init(Default::default)
}

fn turns() -> &'static Semaphore {
    static TURNS: Semaphore = Semaphore::const_new(MAX_CONVERSIONS);
    &TURNS
}

/// Make `target`, the FLAC copy of `source`, if it is not there yet.
pub(super) async fn ensure(ffmpeg: &Path, source: &Path, target: &Path) -> bool {
    // Again when the conversion was stopped just as this request joined it.
    for _ in 0..3 {
        if target.is_file() {
            return true;
        }
        let mut listener = Listener(Some(join_or_start(ffmpeg, source, target)));
        make_room();
        if let Some(converted) = listener.result().await {
            return converted;
        }
    }
    false
}

/// A request that waits. When it goes away its conversion may be in the way.
struct Listener(Option<watch::Receiver<Option<bool>>>);

impl Listener {
    async fn result(&mut self) -> Option<bool> {
        let done = self.0.as_mut()?;
        done.wait_for(Option::is_some).await.ok().and_then(|r| *r)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.0 = None;
        make_room();
    }
}

fn join_or_start(ffmpeg: &Path, source: &Path, target: &Path) -> watch::Receiver<Option<bool>> {
    let mut all = conversions().lock_or_recover();
    if let Some(running) = all.get(target) {
        return running.done.subscribe();
    }
    let (done, waiting) = watch::channel(None);
    let done = Arc::new(done);
    let work = run(
        ffmpeg.to_path_buf(),
        source.to_path_buf(),
        target.to_path_buf(),
        done.clone(),
    );
    // The lock is held: the task cannot look for its entry before it is there.
    let task = tokio::spawn(work).abort_handle();
    let conversion = Conversion {
        done,
        running_since: None,
        task,
    };
    all.insert(target.to_path_buf(), conversion);
    waiting
}

/// Skipping through several such tracks must not make the one that is
/// listened to wait for the others: while one with a listener waits for its
/// turn, the oldest without stops.
fn make_room() {
    let mut all = conversions().lock_or_recover();
    let waiting = all
        .values()
        .any(|c| c.running_since.is_none() && c.done.receiver_count() > 0);
    if !waiting || turns().available_permits() > 0 {
        return;
    }
    let oldest = all
        .values_mut()
        .filter(|c| c.running_since.is_some() && c.done.receiver_count() == 0)
        .min_by_key(|c| c.running_since);
    if let Some(conversion) = oldest {
        conversion.running_since = None;
        conversion.task.abort();
    }
}

async fn run(
    ffmpeg: PathBuf,
    source: PathBuf,
    target: PathBuf,
    done: Arc<watch::Sender<Option<bool>>>,
) {
    // Also when the task is aborted.
    let _leave = Leave(target.clone());
    let _turn = turns().acquire().await;
    {
        let mut all = conversions().lock_or_recover();
        // Everyone left while it was waiting for its turn.
        if done.receiver_count() == 0 {
            return;
        }
        if let Some(conversion) = all.get_mut(&target) {
            conversion.running_since = Some(Instant::now());
        }
    }
    let converted = convert(&ffmpeg, &source, &target).await;
    if !converted {
        tracing::warn!(source = %source.display(), "flac transcode failed");
    }
    let _ = done.send(Some(converted));
    if let Some(dir) = target.parent().map(Path::to_path_buf) {
        let abandoned = SystemTime::now() - CONVERT_TIMEOUT;
        tokio::task::spawn_blocking(move || prune(&dir, abandoned));
    }
}

struct Leave(PathBuf);

impl Drop for Leave {
    fn drop(&mut self) {
        conversions().lock_or_recover().remove(&self.0);
    }
}

/// Removes the file that was being written, unless it became the copy.
struct PartFile(PathBuf);

impl Drop for PartFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn convert(ffmpeg: &Path, source: &Path, target: &Path) -> bool {
    if target.is_file() {
        return true;
    }
    if let Some(dir) = target.parent() {
        if let Err(e) = tokio::fs::create_dir_all(dir).await {
            tracing::warn!(error = %e, "transcode cache dir");
            return false;
        }
    }
    let part = PartFile(target.with_extension(&PART_SUFFIX[1..]));
    let status = tokio::time::timeout(
        CONVERT_TIMEOUT,
        tokio::process::Command::new(ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-i"])
            .arg(source)
            .args([
                "-vn",
                "-map_metadata",
                "-1",
                "-c:a",
                "flac",
                "-compression_level",
                "0",
            ])
            .arg(&part.0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .status(),
    )
    .await;
    matches!(status, Ok(Ok(s)) if s.success()) && tokio::fs::rename(&part.0, target).await.is_ok()
}

/// Leftovers of a hub that was killed or lost power, and a cache over its size.
/// Nobody writes any more in a partial file last touched before `abandoned`.
pub(super) fn prune(dir: &Path, abandoned: SystemTime) {
    prune_to(dir, CACHE_MAX_BYTES, abandoned);
}

/// Drops the least recently used copies until `max_bytes` are left, and the
/// partial files older than `abandoned`.
fn prune_to(dir: &Path, max_bytes: u64, abandoned: SystemTime) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let Some(m) = entry.metadata().ok().filter(|m| m.is_file()) else {
            continue;
        };
        let path = entry.path();
        if path.to_string_lossy().ends_with(PART_SUFFIX) {
            if m.modified().is_ok_and(|t| t < abandoned) {
                let _ = std::fs::remove_file(&path);
            }
        } else if let Ok(used) = m.accessed().or_else(|_| m.modified()) {
            files.push((used, m.len(), path));
        }
    }
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort_by_key(|f| f.0);
    for (_, len, path) in files {
        if total <= max_bytes {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pruning_removes_old_copies_and_abandoned_partial_files() {
        let dir = std::env::temp_dir().join(format!("rekord-flac-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let now = SystemTime::now();
        for (name, minutes) in [
            ("a.flac", 50),
            ("b.flac", 40),
            ("c.flac", 30),
            ("old.part.flac", 20),
            ("new.part.flac", 1),
        ] {
            std::fs::write(dir.join(name), [0u8; 10]).unwrap();
            let file = std::fs::File::options()
                .write(true)
                .open(dir.join(name))
                .unwrap();
            let then = now - Duration::from_secs(minutes * 60);
            let times = std::fs::FileTimes::new()
                .set_accessed(then)
                .set_modified(then);
            file.set_times(times).unwrap();
        }
        let left = || {
            let mut left: Vec<_> = std::fs::read_dir(&dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            left.sort();
            left
        };
        prune_to(&dir, 20, now - CONVERT_TIMEOUT);
        assert_eq!(left(), ["b.flac", "c.flac", "new.part.flac"]);
        // A hub that starts: whoever was writing is gone.
        prune_to(&dir, 20, now);
        assert_eq!(left(), ["b.flac", "c.flac"]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
