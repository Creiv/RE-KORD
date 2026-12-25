//! The hub inside RE-KORD LITE: on this device, for this app alone. It listens on
//! a loopback port that changes at every start, behind a key made at every start,
//! so the other apps of the phone can reach the port and nothing else. What does
//! not need Android is here, where it can be tested.

use crate::access_key::SessionKey;
use crate::desktop_hub::StartError;
use crate::edition::Edition;
use crate::sync::LockRecover;
use crate::{prepare_hub_state, run_prepared_hub, AppState, HubOptions};
use serde::Serialize;
use std::future::Future;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
use tokio::sync::{oneshot, watch};

/// Written and deleted at every start: what a small settings file and the first
/// pages of the database need.
const ROOM_NEEDED: usize = 256 * 1024;

/// The folders the app gives the hub.
#[derive(Debug, Clone)]
pub struct Folders {
    /// Database, settings, covers: goes away with the app.
    pub data: PathBuf,
    /// The system may empty it whenever it needs room.
    pub cache: PathBuf,
}

/// Where the page finds the hub: the answer of the shell's `lite_hub` command.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Address {
    pub base: String,
    pub access_key: String,
}

impl std::fmt::Debug for Address {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Address({}, <redacted>)", self.base)
    }
}

/// A LITE hub that has its port, its key and its library open, and serves once
/// [`run`](LiteHub::run) is called.
pub struct LiteHub {
    state: AppState,
    opts: HubOptions,
    address: Address,
}

impl LiteHub {
    /// `port` 0 for a free one, as the app does; another one only for trying the
    /// page on a computer.
    pub fn open(folders: &Folders, port: u16) -> Result<Self, StartError> {
        check_folders(folders)?;
        let (opts, address) = options(folders, port)?;
        let state = prepare_hub_state(&opts, None, None).map_err(|e| not_prepared(&e))?;
        Ok(Self {
            state,
            opts,
            address,
        })
    }

    /// Good from now on: whoever connects before the hub runs waits in line.
    pub fn address(&self) -> &Address {
        &self.address
    }

    pub fn state(&self) -> &AppState {
        &self.state
    }

    pub async fn run(
        self,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> Result<(), StartError> {
        run_prepared_hub(self.state, self.opts, shutdown)
            .await
            .map_err(|e| StartError::new(StartError::OTHER, format!("{e:#}")))
    }
}

/// The threads of a hub with one client: two workers, and helpers for files and
/// database that go away when they are not needed.
pub fn runtime() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(2)
        .max_blocking_threads(12)
        .thread_keep_alive(Duration::from_secs(5))
        .thread_name("rekord-hub")
        .build()
}

/// `None`: still starting.
type Outcome = Option<Result<Address, StartError>>;

/// The one hub of a process. The activity may be destroyed and created again while
/// the process lives, and its page asks again: it gets the same hub, with the same
/// address and key.
pub struct Owner {
    runtime: tokio::runtime::Runtime,
    outcome: watch::Sender<Outcome>,
    running: Mutex<Option<Running>>,
}

struct Running {
    stop: oneshot::Sender<()>,
    stopped: mpsc::Receiver<()>,
}

impl Owner {
    pub fn new() -> io::Result<Self> {
        Ok(Self {
            runtime: runtime()?,
            outcome: watch::Sender::new(None),
            running: Mutex::new(None),
        })
    }

    /// The hub's threads, for the rest of the app to use instead of its own.
    pub fn handle(&self) -> &tokio::runtime::Handle {
        self.runtime.handle()
    }

    /// Start the hub, unless there is one already. `folders` is asked for on a
    /// thread that may wait.
    pub fn start(
        self: &Arc<Self>,
        folders: impl FnOnce() -> Result<Folders, StartError> + Send + 'static,
    ) {
        let (stop, stopping) = oneshot::channel::<()>();
        let (tell, stopped) = mpsc::channel::<()>();
        {
            let mut running = self.running.lock_or_recover();
            if running.is_some() {
                return;
            }
            *running = Some(Running { stop, stopped });
            self.outcome.send_replace(None);
        }
        let owner = self.clone();
        self.runtime.spawn(async move {
            if let Err(e) = owner.run(folders, stopping).await {
                // In this order: whoever hears of the error may start it again.
                owner.running.lock_or_recover().take();
                owner.outcome.send_replace(Some(Err(e)));
            }
            let _ = tell.send(());
        });
    }

    async fn run(
        &self,
        folders: impl FnOnce() -> Result<Folders, StartError> + Send + 'static,
        stopping: oneshot::Receiver<()>,
    ) -> Result<(), StartError> {
        let open = move || LiteHub::open(&folders()?, 0);
        let hub = tokio::task::spawn_blocking(open)
            .await
            .map_err(|e| StartError::new(StartError::OTHER, e.to_string()))??;
        self.outcome.send_replace(Some(Ok(hub.address().clone())));
        let stop = async {
            let _ = stopping.await;
        };
        hub.run(stop).await
    }

    /// Where the hub is, once it is there; or why there is none.
    pub async fn address(&self) -> Result<Address, StartError> {
        let mut outcome = self.outcome.subscribe();
        let known = outcome.wait_for(Option::is_some).await;
        match known.as_deref() {
            Ok(Some(known)) => known.clone(),
            _ => Err(StartError::new(StartError::OTHER, "the app is closing")),
        }
    }

    /// Whether the last start failed: worth another try.
    pub fn failed(&self) -> bool {
        matches!(*self.outcome.borrow(), Some(Err(_)))
    }

    /// Orderly stop, waiting for `patience` at most.
    pub fn stop(&self, patience: Duration) {
        let Some(running) = self.running.lock_or_recover().take() else {
            return;
        };
        let _ = running.stop.send(());
        let _ = running.stopped.recv_timeout(patience);
    }
}

fn options(folders: &Folders, port: u16) -> Result<(HubOptions, Address), StartError> {
    let failed = |e: io::Error| StartError::new(StartError::ADDRESS, e.to_string());
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(failed)?;
    let bind: SocketAddr = listener.local_addr().map_err(failed)?;
    let key = SessionKey::generate();
    let address = Address {
        base: format!("http://{bind}"),
        access_key: key.reveal().to_string(),
    };
    let opts = HubOptions {
        bind,
        data_dir: folders.data.clone(),
        client_ui_dir: None,
        admin_ui_dir: None,
        listener: Some(Arc::new(listener)),
        session_key: Some(key),
        edition: Edition::Lite,
        cache_dir: Some(folders.cache.clone()),
    };
    Ok((opts, address))
}

fn check_folders(folders: &Folders) -> Result<(), StartError> {
    for dir in [&folders.data, &folders.cache] {
        room_to_write(dir)
            .map_err(|e| StartError::new(io_code(&e), format!("{}: {e}", dir.display())))?;
    }
    Ok(())
}

fn room_to_write(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let probe = dir.join(format!(".write-test-{}", uuid::Uuid::new_v4()));
    let written = std::fs::write(&probe, vec![0u8; ROOM_NEEDED]);
    let _ = std::fs::remove_file(&probe);
    written
}

fn io_code(e: &io::Error) -> &'static str {
    match e.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => StartError::DISK_FULL,
        _ => StartError::DATA,
    }
}

/// Database and settings: the code for what went wrong with them.
fn not_prepared(e: &anyhow::Error) -> StartError {
    use rusqlite::ErrorCode;
    let code = e.chain().find_map(|cause| {
        if let Some(io) = cause.downcast_ref::<io::Error>() {
            return Some(io_code(io));
        }
        match cause
            .downcast_ref::<rusqlite::Error>()?
            .sqlite_error_code()?
        {
            ErrorCode::DiskFull => Some(StartError::DISK_FULL),
            ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase => Some(StartError::DATABASE),
            _ => None,
        }
    });
    StartError::new(code.unwrap_or(StartError::DATA), format!("{e:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_disk_and_a_damaged_database_are_told_apart() {
        let sqlite = |code: i32| {
            let e = rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), None);
            anyhow::Error::from(e).context("open the library")
        };
        let io = |kind: io::ErrorKind| anyhow::Error::from(io::Error::from(kind));
        for (error, code) in [
            (sqlite(rusqlite::ffi::SQLITE_FULL), "disk_full"),
            (sqlite(rusqlite::ffi::SQLITE_CORRUPT), "database"),
            (sqlite(rusqlite::ffi::SQLITE_NOTADB), "database"),
            (sqlite(rusqlite::ffi::SQLITE_CANTOPEN), "data_dir"),
            (io(io::ErrorKind::StorageFull), "disk_full"),
            (io(io::ErrorKind::PermissionDenied), "data_dir"),
            (anyhow::anyhow!("anything else"), "data_dir"),
        ] {
            assert_eq!(not_prepared(&error).code, code, "{error:#}");
        }
    }

    /// Two pages in one process, a start that fails and is tried again, the end.
    #[test]
    fn a_process_has_one_hub_and_a_failed_start_can_be_tried_again() {
        let dir = std::env::temp_dir().join(format!("rk-lite-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let in_the_way = dir.join("data");
        std::fs::write(&in_the_way, b"x").unwrap();
        let folders = {
            let dir = dir.clone();
            move || {
                Ok(Folders {
                    data: dir.join("data"),
                    cache: dir.join("cache"),
                })
            }
        };
        let owner = Arc::new(Owner::new().unwrap());
        let ask = || owner.handle().block_on(owner.address());

        owner.start(folders.clone());
        assert_eq!(ask().unwrap_err().code, StartError::DATA);
        assert!(owner.failed());

        std::fs::remove_file(&in_the_way).unwrap();
        owner.start(folders.clone());
        let first = ask().unwrap();
        assert!(!owner.failed());
        owner.start(folders);
        let second = ask().unwrap();
        assert_eq!(first.base, second.base);
        assert_eq!(first.access_key, second.access_key);

        let port = first.base.trim_start_matches("http://").to_string();
        assert!(std::net::TcpStream::connect(&port).is_ok());
        owner.stop(Duration::from_secs(20));
        assert!(std::net::TcpStream::connect(&port).is_err());
        owner.stop(Duration::from_secs(20));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_key_never_shows_up_by_accident() {
        let dir = std::env::temp_dir().join(format!("rk-lite-{}", uuid::Uuid::new_v4()));
        let folders = Folders {
            data: dir.join("data"),
            cache: dir.join("cache"),
        };
        let (opts, address) = options(&folders, 0).unwrap();
        let shown = format!("{opts:?} {address:?}");
        assert!(!shown.contains(&address.access_key), "{shown}");
        assert!(address.access_key.len() >= crate::access_key::MIN_KEY_LEN);
        assert!(opts.bind.ip().is_loopback() && opts.bind.port() != 0);
        let (_, other) = options(&folders, 0).unwrap();
        assert_ne!(address.access_key, other.access_key);
        assert_ne!(address.base, other.base);
        let json = serde_json::to_value(&address).unwrap();
        assert_eq!(json["base"], address.base);
        assert_eq!(json["accessKey"], address.access_key);
    }
}
