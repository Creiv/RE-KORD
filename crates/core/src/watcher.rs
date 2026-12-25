//! Filesystem watcher on the music root (parity `server/scanner/watcher.mjs`).
//!
//! Events are coalesced: a burst of changes (an album being copied, a folder being
//! deleted) results in a single incremental re-index once the tree goes quiet: of
//! the folders they were in when those are few, otherwise of the whole library.
//!
//! Events alone are not enough. An unmounted disk takes its watches with it
//! without a word, and nothing tells about files changed while nobody was
//! watching (hub off, disk elsewhere). So the loop also looks at the music
//! folder itself every few seconds (one `stat`), and whenever it starts
//! watching a folder it compares it with the catalog once.

use crate::state::AppState;
use crate::sync::LockRecover;
use notify::event::{CreateKind, ModifyKind, RemoveKind};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant, SystemTime};
use tracing::{info, warn};

/// How long a running scan is waited for before looking again.
const BUSY: Duration = Duration::from_secs(2);
/// Changes in more folders than this are left to a scan of the whole library.
const MAX_FOLDERS: usize = 20;

/// The waits of the watcher.
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// Quiet period before a burst of filesystem events triggers a re-index.
    pub quiet: Duration,
    /// How often the music folder itself is looked at.
    pub root_check: Duration,
    /// Start-up: the first clients come before the comparison with the disk.
    pub first_look: Duration,
    /// After a scan or a watch that failed; doubled each time up to the second.
    pub retry: (Duration, Duration),
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            quiet: Duration::from_secs(6),
            root_check: Duration::from_secs(10),
            first_look: Duration::from_secs(15),
            retry: (Duration::from_secs(30), Duration::from_secs(3600)),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatcherStatus {
    pub enabled: bool,
    pub running: bool,
    pub root: Option<String>,
    /// The music folder is not there (disk unplugged, renamed): waiting for it.
    pub root_missing: bool,
    pub events: u64,
    pub last_event_at: Option<String>,
    pub last_scan_at: Option<String>,
    pub pending: bool,
    pub error: Option<String>,
}

/// Something that failed and is tried again later, less and less often.
#[derive(Default)]
struct Retry {
    failures: u32,
    at: Option<Instant>,
}

impl Retry {
    fn failed(&mut self, (first, longest): (Duration, Duration)) {
        let wait = first.saturating_mul(1 << self.failures.min(16));
        self.failures += 1;
        self.at = Some(Instant::now() + wait.min(longest));
    }
}

/// What has to be indexed again for a change.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Place {
    /// `artist` or `artist/album`, the unit of a folder scan.
    Folder(String),
    Library,
}

/// Where something changed since it was last indexed, and when last.
#[derive(Default)]
struct Changes {
    library: Option<Instant>,
    folders: HashMap<String, Instant>,
}

impl Changes {
    fn add(&mut self, place: Place, now: Instant) {
        match place {
            Place::Folder(f)
                if self.library.is_none()
                    && (self.folders.len() < MAX_FOLDERS || self.folders.contains_key(&f)) =>
            {
                self.folders.insert(f, now);
            }
            _ => {
                self.library = Some(now);
                self.folders.clear();
            }
        }
    }

    fn last(&self) -> Option<Instant> {
        self.folders.values().chain(&self.library).max().copied()
    }

    /// `folders` (`None`: everything) were read from disk after `since`.
    /// `root` is where they are.
    fn indexed(&mut self, folders: Option<&[String]>, since: Instant, root: &Path) {
        let Some(done) = folders else {
            self.library = self.library.filter(|at| *at > since);
            self.folders.retain(|_, at| *at > since);
            return;
        };
        self.folders.retain(|changed, at| {
            let covered = done.iter().any(|f| {
                Path::new(changed).starts_with(f)
                    // The artist folder was made for this album.
                    || Path::new(f).parent() == Some(Path::new(changed))
                        && holds_only(&root.join(changed), &root.join(f))
            });
            *at > since || !covered
        });
    }
}

/// Nothing a scan looks at is in `dir` besides `child`.
fn holds_only(dir: &Path, child: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut entries| {
        entries.all(|e| {
            e.is_ok_and(|e| e.path() == child || is_ignored_name(&e.file_name().to_string_lossy()))
        })
    })
}

#[derive(Default)]
struct Inner {
    /// Watching was asked for (setting on, hub not shutting down).
    wanted: bool,
    /// The folder being looked after, as it was when it was found.
    root: Option<(PathBuf, RootId)>,
    root_missing: bool,
    watcher: Option<RecommendedWatcher>,
    events: u64,
    changes: Changes,
    /// When to compare the folder with the catalog: what happened to it before
    /// it was watched sent no event.
    look: Option<Instant>,
    looked: bool,
    /// When the whole folder was last compared or indexed. By the clock on the
    /// wall: the other one stands still while a phone sleeps.
    looked_at: Option<SystemTime>,
    watch_retry: Retry,
    scan_retry: Retry,
    last_event_at: Option<String>,
    last_scan_at: Option<String>,
    error: Option<String>,
}

/// Shared watcher runtime held by `AppState`.
#[derive(Default)]
pub struct WatcherRuntime {
    inner: Mutex<Inner>,
    timing: Mutex<Timing>,
    loop_started: AtomicBool,
    /// Ends the wait of the loop: something changed, or settings did.
    wake: tokio::sync::Notify,
    /// One at a time sets up the watch (it walks the whole tree).
    setup: tokio::sync::Mutex<()>,
    /// Downloads writing in the music folder (see [`WatcherRuntime::hold`]).
    holds: AtomicUsize,
}

/// See [`WatcherRuntime::hold`].
pub struct Hold(SharedWatcher);

impl Drop for Hold {
    fn drop(&mut self) {
        self.0.holds.fetch_sub(1, Ordering::SeqCst);
        self.0.wake.notify_one();
    }
}

/// Tells a folder from another that takes its place under the same path: a
/// disk mounted over the empty mount point, a folder made again.
type RootId = (u64, u64);

/// `None` when there is no folder at `path`.
fn root_id(path: &Path) -> Option<RootId> {
    let meta = std::fs::metadata(path).ok().filter(|m| m.is_dir())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        let created = meta.created().ok();
        let nanos = created.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok());
        Some((nanos.map_or(0, |d| d.as_nanos() as u64), 0))
    }
}

/// What the loop does next.
enum Due {
    /// Compare the folder with the catalog.
    Look,
    /// Index what changed: these folders, or the whole library.
    Scan(Option<Vec<String>>),
    /// Nothing yet.
    Wait(Duration),
}

impl WatcherRuntime {
    pub fn new() -> Self {
        Self::default()
    }

    /// Other waits than the ones of a computer: a phone, a test.
    pub fn set_timing(&self, timing: Timing) {
        *self.timing.lock_or_recover() = timing;
    }

    fn timing(&self) -> Timing {
        *self.timing.lock_or_recover()
    }

    fn lock_inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn status(&self, enabled: bool) -> WatcherStatus {
        let inner = self.lock_inner();
        WatcherStatus {
            enabled,
            running: inner.watcher.is_some(),
            root: inner
                .root
                .as_ref()
                .map(|(p, _)| p.to_string_lossy().into_owned()),
            root_missing: inner.root_missing,
            events: inner.events,
            last_event_at: inner.last_event_at.clone(),
            last_scan_at: inner.last_scan_at.clone(),
            pending: inner.changes.last().is_some(),
            error: inner.error.clone(),
        }
    }

    /// Index nothing on its own until the returned value is dropped: the hub is
    /// writing music files and indexes them itself when they are complete. What
    /// changes meanwhile is remembered.
    pub fn hold(self: &Arc<Self>) -> Hold {
        self.holds.fetch_add(1, Ordering::SeqCst);
        Hold(self.clone())
    }

    fn note_changes(&self, places: Vec<Place>) {
        if places.is_empty() {
            return;
        }
        let first = {
            let mut inner = self.lock_inner();
            let now = Instant::now();
            let first = inner.changes.last().is_none();
            inner.events += 1;
            inner.last_event_at = Some(chrono::Utc::now().to_rfc3339());
            for place in places {
                inner.changes.add(place, now);
            }
            first
        };
        if first {
            self.wake.notify_one();
        }
    }

    /// Forget the watched folder. The watcher is dropped outside the lock: on
    /// some systems that waits for its thread, which may want the lock.
    fn leave_root(&self, missing: bool) {
        let _watcher = {
            let mut inner = self.lock_inner();
            inner.root = None;
            inner.root_missing = missing;
            inner.changes = Changes::default();
            inner.look = None;
            inner.error = None;
            inner.watcher.take()
        };
    }

    /// The music folder was renamed or deleted, and its watch with it. Also when
    /// there is one at that path again by the time the loop looks: file systems
    /// like to give a new folder the number of the one just deleted.
    fn root_gone(&self) {
        self.lock_inner().root = None;
        self.wake.notify_one();
    }

    /// The folder at `root` is there: whether it still has to be watched.
    /// A new one starts from scratch.
    fn found_root(&self, root: &Path, id: RootId) -> bool {
        let timing = self.timing();
        let same = {
            let inner = self.lock_inner();
            inner
                .root
                .as_ref()
                .is_some_and(|(p, i)| p == root && *i == id)
        };
        if !same {
            self.leave_root(false);
        }
        let now = Instant::now();
        let mut inner = self.lock_inner();
        if !same {
            let wait = if inner.looked {
                timing.quiet
            } else {
                timing.first_look
            };
            inner.root = Some((root.to_path_buf(), id));
            inner.look = Some(now + wait);
            inner.looked = true;
            inner.watch_retry = Retry::default();
            inner.scan_retry = Retry::default();
        }
        inner.watcher.is_none() && inner.watch_retry.at.is_none_or(|at| at <= now)
    }

    fn due(&self) -> Due {
        let timing = self.timing();
        if self.holds.load(Ordering::SeqCst) > 0 {
            return Due::Wait(timing.root_check);
        }
        let inner = self.lock_inner();
        let now = Instant::now();
        let at = |t: Option<Instant>| t.map(|t| t.max(inner.scan_retry.at.unwrap_or(t)));
        let look = at(inner.look);
        let scan = at(inner.changes.last().map(|t| t + timing.quiet));
        if look.is_some_and(|t| t <= now) {
            return Due::Look;
        }
        if scan.is_some_and(|t| t <= now) {
            let folders = inner.changes.folders.keys().cloned().collect();
            return Due::Scan(inner.changes.library.is_none().then_some(folders));
        }
        let next = [look, scan].into_iter().flatten().min();
        Due::Wait(next.map_or(timing.root_check, |t| (t - now).min(timing.root_check)))
    }

    /// A scan that started at `since` has read `folders` (`None`: the whole
    /// library), whoever asked for it: no need to do it again.
    pub(crate) fn indexed(&self, folders: Option<&[String]>, since: Instant) {
        let mut inner = self.lock_inner();
        let Some((root, _)) = inner.root.clone() else {
            return;
        };
        inner.changes.indexed(folders, since, &root);
        if folders.is_none() {
            inner.look = None;
            inner.looked_at = Some(SystemTime::now());
        }
    }

    /// Look at the folder again soon, unless that was done in the last `after`:
    /// for an app that comes back to the front. Nobody promises that a phone
    /// says a word about the files other apps copy. Like at start-up it opens
    /// nothing, and waits for a scan that is running.
    pub fn look_again(&self, after: Duration) {
        let wait = self.timing().first_look;
        {
            let mut inner = self.lock_inner();
            let recent = inner
                .looked_at
                .and_then(|at| at.elapsed().ok())
                .is_some_and(|ago| ago < after);
            if inner.root.is_some() && inner.look.is_none() && !recent {
                inner.look = Some(Instant::now() + wait);
            }
        }
        // Also when there is no folder: the card may be back.
        self.wake.notify_one();
    }
}

/// How long a file the hub wrote in the music folders is remembered: far
/// longer than event delivery takes, short enough to keep the table tiny.
const OWN_CHANGE_TTL: Duration = Duration::from_secs(60);

/// What the hub itself did to a file in the music folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwnState {
    /// Write in progress: its events can arrive before it completes.
    Writing,
    /// Written: ours while the file keeps the size and mtime the hub left.
    Written { len: u64, mtime: Option<SystemTime> },
    /// Removed: ours while the file stays gone.
    Removed,
}

struct OwnChange {
    at: Instant,
    state: OwnState,
}

fn own_changes() -> &'static Mutex<HashMap<PathBuf, OwnChange>> {
    static OWN: OnceLock<Mutex<HashMap<PathBuf, OwnChange>>> = OnceLock::new();
    OWN.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock_own() -> MutexGuard<'static, HashMap<PathBuf, OwnChange>> {
    own_changes().lock().unwrap_or_else(PoisonError::into_inner)
}

/// Canonical parent + file name: the watcher reports paths under the root
/// as configured, writers may reach the same file through another spelling.
fn own_key(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(dir), Some(name)) => dir
            .canonicalize()
            .map(|d| d.join(name))
            .unwrap_or_else(|_| path.to_path_buf()),
        _ => path.to_path_buf(),
    }
}

fn note_own(path: &Path, state: OwnState) {
    let key = own_key(path);
    let now = Instant::now();
    let mut map = lock_own();
    map.retain(|_, c| now.duration_since(c.at) < OWN_CHANGE_TTL);
    map.insert(key, OwnChange { at: now, state });
}

/// Write a file inside the music folders on behalf of the hub (Studio cover,
/// artist image, sidecar) without the watcher scheduling a re-index for it.
/// A later change by anyone else (different size or mtime) still counts.
pub fn own_write<T, E>(path: &Path, write: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    note_own(path, OwnState::Writing);
    let res = write();
    match (&res, std::fs::metadata(path)) {
        (Ok(_), Ok(meta)) => note_own(
            path,
            OwnState::Written {
                len: meta.len(),
                mtime: meta.modified().ok(),
            },
        ),
        _ => {
            lock_own().remove(&own_key(path));
        }
    }
    res
}

/// Remove a file inside the music folders on behalf of the hub (e.g. the
/// `folder.jpg` a new Studio cover replaces), without a re-index for it.
pub fn own_remove(path: &Path) -> std::io::Result<()> {
    note_own(path, OwnState::Removed);
    let res = std::fs::remove_file(path);
    if res.is_err() {
        lock_own().remove(&own_key(path));
    }
    res
}

/// Whether the current state of `path` is the one the hub itself left.
fn is_own_change(path: &Path) -> bool {
    // Fast path for the common case (no recent hub write): no syscalls.
    if lock_own().is_empty() {
        return false;
    }
    let key = own_key(path);
    let state = {
        let mut map = lock_own();
        let now = Instant::now();
        map.retain(|_, c| now.duration_since(c.at) < OWN_CHANGE_TTL);
        match map.get(&key) {
            Some(c) => c.state,
            None => return false,
        }
    };
    match state {
        OwnState::Writing => true,
        OwnState::Written { len, mtime } => {
            std::fs::metadata(path).is_ok_and(|m| m.len() == len && m.modified().ok() == mtime)
        }
        OwnState::Removed => !path.exists(),
    }
}

/// Names no scan looks at: junk and hidden folders and files (temp files of
/// atomic writes start with '.'), RE-KORD's own sidecars.
fn is_ignored_name(name: &str) -> bool {
    crate::layout::is_excluded_dir(name) || crate::metadata::sidecar::is_sidecar_name(name)
}

/// What to index again for a change at `path`; `None` when it cannot alter the
/// index, or is just what the hub left there. A name alone does not tell a
/// file from a folder that is gone: a folder scan finds nothing to do then.
fn place_of(kind: &EventKind, path: &Path, root: &Path) -> Option<Place> {
    let Ok(rel) = path.strip_prefix(root) else {
        return Some(Place::Library);
    };
    let parts: Option<Vec<&str>> = rel.iter().map(|c| c.to_str()).collect();
    let Some(parts) = parts else {
        return Some(Place::Library);
    };
    let hidden = parts.iter().any(|name| is_ignored_name(name))
        || (parts.first() == Some(&crate::layout::APPS_DIR) && crate::layout::has_apps_dir(root));
    if hidden || is_own_change(path) {
        return None;
    }
    // A folder scan takes it for a separator, as everywhere in the catalog.
    if parts.iter().any(|name| name.contains('\\')) {
        return Some(Place::Library);
    }
    let name = parts.last().copied().unwrap_or_default();
    let is_media = crate::layout::is_audio_name(name) || crate::cover::is_cover_name(name);
    let is_file = matches!(
        kind,
        EventKind::Create(CreateKind::File)
            | EventKind::Remove(RemoveKind::File)
            | EventKind::Modify(ModifyKind::Data(_))
    );
    match parts[..] {
        _ if is_file && !is_media => None,
        [] => Some(Place::Library),
        // Files in the root are grouped by their tags, not by folder.
        [_] if is_media => Some(Place::Library),
        [artist] => Some(Place::Folder(artist.to_string())),
        [artist, _] if is_media => Some(Place::Folder(artist.to_string())),
        [artist, album, ..] => Some(Place::Folder(format!("{artist}/{album}"))),
    }
}

/// Everything to index again after `event`.
fn places_of(event: &notify::Event, root: &Path) -> Vec<Place> {
    // Events were lost: anything may have changed.
    if event.need_rescan() {
        return vec![Place::Library];
    }
    if !matches!(
        event.kind,
        EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(_)
    ) {
        return Vec::new();
    }
    // No path at all: be safe and re-index.
    if event.paths.is_empty() {
        return vec![Place::Library];
    }
    let place = |p: &PathBuf| place_of(&event.kind, p, root);
    event.paths.iter().filter_map(place).collect()
}

/// The music folder itself was renamed or deleted.
fn is_root_gone(event: &notify::Event, root: &Path) -> bool {
    matches!(
        event.kind,
        EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
    ) && event.paths.iter().any(|p| p == root)
}

/// Follow the settings: watch the configured music root, or stop. Returns at
/// once, the loop does the work (setting up walks the whole tree).
pub fn start(state: &AppState) {
    if !state.config.lock_or_recover().watch_library {
        stop(state);
        return;
    }
    state.watcher.lock_inner().wanted = true;
    ensure_loop(state);
    state.watcher.wake.notify_one();
}

/// Like [`start`], for who shows the status: back when the folder is watched
/// (or cannot be).
pub async fn start_and_wait(state: &AppState) {
    start(state);
    follow_root(state).await;
}

/// The status, for who asks. In RE-KORD LITE as of now: the page asks when a song does
/// not open, and the next round, which would find out that the card is out, may be a
/// minute away.
pub async fn status(state: &AppState) -> WatcherStatus {
    let enabled = state.config.lock_or_recover().watch_library;
    if enabled && state.edition.is_lite() {
        follow_root(state).await;
        // A folder that is back has to be looked at: not a minute from now.
        state.watcher.wake.notify_one();
    }
    state.watcher.status(enabled)
}

pub fn stop(state: &AppState) {
    state.watcher.lock_inner().wanted = false;
    state.watcher.leave_root(false);
    state.watcher.wake.notify_one();
    info!("library watcher stopped");
}

/// Off the async workers: a disk that went to sleep, or a network share that
/// is gone, can take its time.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(work).await.ok()
}

/// Look at the music folder: watch it when it is there and not watched yet,
/// also when another one took its place; let go of it when it is gone.
/// Returns the folder, if there is one to look after.
async fn follow_root(state: &AppState) -> Option<PathBuf> {
    let runtime = &state.watcher;
    let _one = runtime.setup.lock().await;
    let root = state.config.lock_or_recover().music_root.clone();
    let root = match root {
        Some(root) if runtime.lock_inner().wanted => root,
        _ => {
            runtime.leave_root(false);
            return None;
        }
    };
    let path = root.clone();
    let Some(id) = blocking(move || root_id(&path)).await.flatten() else {
        if !runtime.lock_inner().root_missing {
            warn!(path = %root.display(), "music folder not there: waiting for it");
        }
        runtime.leave_root(true);
        return Some(root);
    };
    if runtime.found_root(&root, id) {
        let (runtime, root) = (runtime.clone(), root.clone());
        blocking(move || watch(&runtime, &root)).await;
    }
    Some(root)
}

/// The folder a watch stopped at because the hub may not read it.
fn denied(err: &notify::Error) -> Option<&Path> {
    match &err.kind {
        notify::ErrorKind::Io(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
            err.paths.first().map(PathBuf::as_path)
        }
        _ => None,
    }
}

/// Watch `dir` and what is in it. inotify gives up at the first folder it may
/// not read (`lost+found` at the root of a disk): the others are then watched
/// one by one. `dir` itself is watched by then, for new folders too.
fn watch_tree(watcher: &mut RecommendedWatcher, dir: &Path) -> notify::Result<()> {
    let Err(err) = watcher.watch(dir, RecursiveMode::Recursive) else {
        return Ok(());
    };
    if denied(&err).is_none_or(|p| p == dir) {
        return Err(err);
    }
    for entry in std::fs::read_dir(dir).map_err(notify::Error::io)?.flatten() {
        let path = entry.path();
        if crate::layout::is_excluded_dir(&entry.file_name().to_string_lossy()) || !path.is_dir() {
            continue;
        }
        // Links are not walked into: they can lead back here.
        let done = if path.is_symlink() {
            watcher.watch(&path, RecursiveMode::Recursive)
        } else {
            watch_tree(watcher, &path)
        };
        match done {
            Err(err) if denied(&err).is_some() => {
                warn!(path = %path.display(), "not watched: the hub may not read it");
            }
            other => other?,
        }
    }
    Ok(())
}

fn watch(runtime: &SharedWatcher, root: &Path) {
    let handler = runtime.clone();
    let watched = root.to_path_buf();
    // macOS reports real paths, whatever name the folder was watched under.
    let real = root.canonicalize().unwrap_or_else(|_| watched.clone());
    let watcher =
        notify::recommended_watcher(move |res: notify::Result<notify::Event>| match res {
            Ok(event) => {
                let named = event.paths.iter().any(|p| p.starts_with(&watched));
                let root = if named { &watched } else { &real };
                if is_root_gone(&event, root) {
                    handler.root_gone();
                } else {
                    handler.note_changes(places_of(&event, root));
                }
            }
            Err(err) => {
                handler.lock_inner().error = Some(err.to_string());
                // A new folder is not watched: index it at least.
                if matches!(err.kind, notify::ErrorKind::MaxFilesWatch) {
                    handler.note_changes(vec![Place::Library]);
                }
            }
        })
        .and_then(|mut w| watch_tree(&mut w, root).map(|()| w));
    match watcher {
        Ok(w) => {
            let mut inner = runtime.lock_inner();
            // Switched off, or on to another folder, while this one was walked.
            if !inner.wanted || inner.root.as_ref().is_none_or(|(p, _)| p != root) {
                drop(inner);
                return;
            }
            inner.watcher = Some(w);
            inner.watch_retry = Retry::default();
            inner.error = None;
            info!(path = %root.display(), "library watcher started");
        }
        Err(err) => {
            warn!(error = %err, path = %root.display(), "watch failed");
            let retry = runtime.timing().retry;
            let mut inner = runtime.lock_inner();
            inner.error = Some(err.to_string());
            inner.watch_retry.failed(retry);
        }
    }
}

/// One task per process, kept alive across watcher restarts; asleep while
/// there is nothing to watch.
fn ensure_loop(state: &AppState) {
    if state.watcher.loop_started.swap(true, Ordering::SeqCst) {
        return;
    }
    let state = state.clone();
    tokio::spawn(async move {
        loop {
            let woken = state.watcher.wake.notified();
            match step(&state).await {
                Some(wait) => {
                    let _ = tokio::time::timeout(wait, woken).await;
                }
                None => woken.await,
            }
        }
    });
}

/// One round of the loop; returns how long to wait before the next, `None`
/// when there is nothing to wait for but a new setting.
async fn step(state: &AppState) -> Option<Duration> {
    let runtime = &state.watcher;
    let root = follow_root(state).await?;
    let due = runtime.due();
    if !matches!(due, Due::Wait(_)) && state.is_scanning() {
        return Some(BUSY);
    }
    let done = match due {
        Due::Wait(wait) => return Some(wait),
        Due::Look => {
            let db = state.db.clone();
            match blocking(move || crate::scan::finds_changes(&db, &root)).await {
                Some(Ok(false)) => {
                    let mut inner = runtime.lock_inner();
                    inner.look = None;
                    inner.looked_at = Some(SystemTime::now());
                    return Some(Duration::ZERO);
                }
                Some(Err(err)) => Err(err),
                _ => {
                    info!("library changed while it was not watched — incremental re-index");
                    state.run_scan_blocking().await
                }
            }
        }
        Due::Scan(Some(folders)) => {
            info!(?folders, "folders changed on disk — re-index");
            state.rescan_folders(folders).await
        }
        Due::Scan(None) => {
            info!("library changed on disk — incremental re-index");
            state.run_scan_blocking().await
        }
    };
    match done {
        Ok(report) => {
            let mut inner = runtime.lock_inner();
            inner.last_scan_at = Some(chrono::Utc::now().to_rfc3339());
            inner.scan_retry = Retry::default();
            info!(
                indexed = report.indexed_tracks,
                removed = report.removed_tracks,
                moved = report.moved_tracks,
                "watcher re-index done"
            );
        }
        Err(err) if err.to_string() == crate::state::SCAN_BUSY => return Some(BUSY),
        Err(err) => {
            // Kept for later. A folder that is gone is noticed in the next round.
            warn!(error = %err, "watcher re-index failed");
            let retry = runtime.timing().retry;
            runtime.lock_inner().scan_retry.failed(retry);
        }
    }
    Some(Duration::ZERO)
}

pub type SharedWatcher = Arc<WatcherRuntime>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::sidecar;
    use notify::event::{DataChange, RenameMode};
    use notify::Event;
    use std::fs;
    use std::sync::mpsc;

    fn tmp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rekord-watch-{tag}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir_all(dir.join("Artist/Album")).unwrap();
        dir
    }

    fn ev(kind: EventKind, paths: &[&Path]) -> Event {
        let mut e = Event::new(kind);
        for p in paths {
            e = e.add_path(p.to_path_buf());
        }
        e
    }

    fn is_relevant(event: &Event, root: &Path) -> bool {
        !places_of(event, root).is_empty()
    }

    #[test]
    fn sidecars_and_hidden_temp_files_are_ignored() {
        let root = Path::new("/music");
        let album = Path::new("/music/Artist/Album");
        let modify = EventKind::Modify(ModifyKind::Name(RenameMode::To));
        for name in [
            "kord-trackinfo.json",
            "kord-albuminfo.json",
            "kord-artistinfo.json",
            "kord-artistinfo.jpg",
            "wpp-trackinfo.json",
        ] {
            assert!(
                !is_relevant(&ev(modify, &[&album.join(name)]), root),
                "{name}"
            );
        }
        let tmp = album.join(".kord-trackinfo.json.abc.tmp");
        let both = EventKind::Modify(ModifyKind::Name(RenameMode::Both));
        assert!(!is_relevant(
            &ev(both, &[&tmp, &album.join("kord-trackinfo.json")]),
            root
        ));
        // Real library files still count.
        assert!(is_relevant(
            &ev(modify, &[&album.join("01 Song.flac")]),
            root
        ));
        assert!(is_relevant(&ev(modify, &[&album.join("cover.jpg")]), root));
        assert!(is_relevant(
            &ev(EventKind::Remove(RemoveKind::Folder), &[album]),
            root
        ));
        // A rename out of a hidden name into a real one is a real change.
        assert!(is_relevant(
            &ev(both, &[&album.join(".x.mp3"), &album.join("x.mp3")]),
            root
        ));
    }

    /// The smallest folder a scan can take on, the whole library for what it
    /// cannot. Hidden folders above the library do not count.
    #[test]
    fn a_change_is_looked_up_in_its_own_folder() {
        let root = Path::new("/home/me/.music");
        let any = EventKind::Modify(ModifyKind::Name(RenameMode::From));
        let folder = |f: &str| Some(Place::Folder(f.into()));
        let new_file = EventKind::Create(CreateKind::File);
        for (kind, rel, want) in [
            (new_file, "A/One/01.mp3", folder("A/One")),
            (new_file, "A/One/CD1/01.mp3", folder("A/One")),
            (new_file, "A/One/Folder.jpg", folder("A/One")),
            (new_file, "A/loose.mp3", folder("A")),
            (new_file, "flat.mp3", Some(Place::Library)),
            (new_file, "A/One/01.mp3.part", None),
            (new_file, "A/One/scan.log", None),
            (new_file, "A/One/.hidden.mp3", None),
            (new_file, ".Trash/A/01.mp3", None),
            (any, "A/One", folder("A/One")),
            (any, "A", folder("A")),
            (any, "", Some(Place::Library)),
        ] {
            assert_eq!(place_of(&kind, &root.join(rel), root), want, "{rel}");
        }
        let elsewhere = place_of(&any, Path::new("/other/A"), root);
        assert_eq!(elsewhere, Some(Place::Library));
        let lost = Event::new(EventKind::Other).set_flag(notify::event::Flag::Rescan);
        assert_eq!(places_of(&lost, root), [Place::Library]);
    }

    #[test]
    fn many_changed_folders_are_one_changed_library() {
        let mut changes = Changes::default();
        let start = Instant::now();
        for i in 0..MAX_FOLDERS {
            changes.add(Place::Folder(format!("A/{i}")), start);
        }
        assert_eq!(changes.folders.len(), MAX_FOLDERS);
        assert_eq!(changes.library, None);
        let end = start + Duration::from_secs(1);
        changes.add(Place::Folder("B/One".into()), end);
        assert_eq!((changes.folders.len(), changes.library), (0, Some(end)));
        // A scan that started before the last change does not cover it.
        changes.indexed(None, start, Path::new("/"));
        assert_eq!(changes.last(), Some(end));
        changes.indexed(None, end, Path::new("/"));
        assert_eq!(changes.last(), None);
    }

    #[test]
    fn a_folder_scan_covers_the_changes_in_it() {
        let root = tmp_root("covers");
        fs::create_dir_all(root.join("Other/One")).unwrap();
        fs::create_dir_all(root.join("Other/Two")).unwrap();
        let at = Instant::now();
        let mut changes = Changes::default();
        for f in ["Artist", "Artist/Album", "Other", "Other/One", "Other/Two"] {
            changes.add(Place::Folder(f.into()), at);
        }
        changes.indexed(
            Some(&["Artist/Album".into(), "Other/One".into()]),
            at,
            &root,
        );
        let mut left: Vec<&String> = changes.folders.keys().collect();
        left.sort();
        assert_eq!(left, ["Other", "Other/Two"]);
        changes.indexed(Some(&["Other".into()]), at, &root);
        assert_eq!(changes.last(), None);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn own_cover_write_is_ignored_but_a_later_user_edit_is_not() {
        let root = tmp_root("own");
        let cover = root.join("Artist/Album/cover.jpg");
        let data = EventKind::Modify(ModifyKind::Data(DataChange::Content));
        own_write(&cover, || sidecar::write_atomic(&cover, &[1u8; 128])).unwrap();
        assert!(!is_relevant(&ev(data, &[&cover]), &root));
        // The user replaces it: different size → relevant.
        fs::write(&cover, [2u8; 64]).unwrap();
        assert!(is_relevant(&ev(data, &[&cover]), &root));

        // Removal by the hub is ignored while the file stays gone…
        let folder = root.join("Artist/Album/folder.jpg");
        fs::write(&folder, [3u8; 64]).unwrap();
        own_remove(&folder).unwrap();
        let removed = EventKind::Remove(RemoveKind::File);
        assert!(!is_relevant(&ev(removed, &[&folder]), &root));
        // …and a user putting one back is seen.
        fs::write(&folder, [4u8; 64]).unwrap();
        assert!(is_relevant(
            &ev(EventKind::Create(CreateKind::File), &[&folder]),
            &root
        ));
        let _ = fs::remove_dir_all(&root);
    }

    /// End to end on the real backend: the hub's own writes produce no
    /// relevant event, a user's file does.
    #[test]
    fn real_watcher_ignores_hub_writes() {
        let root = tmp_root("real");
        let album = root.join("Artist/Album");
        let (tx, rx) = mpsc::channel::<bool>();
        let watched = root.clone();
        let mut w = notify::recommended_watcher(move |res: notify::Result<Event>| {
            if let Ok(e) = res {
                let _ = tx.send(is_relevant(&e, &watched));
            }
        })
        .unwrap();
        w.watch(&root, RecursiveMode::Recursive).unwrap();

        // Metadata save + Studio cover (through the same paths the API uses).
        sidecar::write_json_atomic(
            &album.join(sidecar::FILE_TRACK),
            &serde_json::json!({"a": 1}),
        )
        .unwrap();
        let cover = album.join("cover.jpg");
        own_write(&cover, || sidecar::write_atomic(&cover, &[9u8; 256])).unwrap();
        let deadline = Instant::now() + Duration::from_millis(1500);
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(relevant) => assert!(!relevant, "hub write scheduled a re-index"),
                Err(_) => break,
            }
        }

        // A track added by the user is picked up.
        fs::write(album.join("02 New.mp3"), b"id3").unwrap();
        let seen = (0..50).any(|_| rx.recv_timeout(Duration::from_millis(100)) == Ok(true));
        assert!(seen, "user change missed");
        drop(w);
        let _ = fs::remove_dir_all(&root);
    }
}
