//! Embedded hub ("server flavor", `hub` feature, desktop only).
//!
//! The 5.0 Electron "Server" app started the hub together with the window. Here
//! `rekord_core::desktop_hub::run` runs on a tokio runtime in its own thread, so the
//! window never waits for the hub and the hub doesn't depend on the event loop.
//! The client in the window finds it on its own: on startup it already tries
//! `http://127.0.0.1:7420`.
//!
//! Configuration, in order of precedence:
//! 1. environment variables `REKORD_EMBEDDED_HUB=0` (turns it off), `REKORD_BIND`,
//!    `REKORD_DATA_DIR` (same names as `rekord-server`);
//! 2. `<app data dir>/hub.json` → `{ "enabled": true, "bind": "0.0.0.0:7420",
//!    "dataDir": null }`, created with these values on first launch;
//! 3. defaults: `0.0.0.0:7420` (reachable on the LAN, like the 5.0 app) and data
//!    in `<app data dir>/hub`.
//!
//! What can be decided without the app is in `rekord_core::desktop_hub`, tested
//! there. A setting that cannot be read never turns into a default: the hub does
//! not start and the window says why. The log is in `<app data dir>/hub.log`.

use rekord_core::desktop_hub::{self, StartError};
use rekord_core::{logging, HubOptions};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Manager};
use tokio::sync::oneshot;
use tracing::{info, warn};

struct Running {
    shutdown: Option<oneshot::Sender<()>>,
    done: std::sync::mpsc::Receiver<()>,
}

#[derive(Default)]
struct HubHandle(Mutex<Option<Running>>);

fn env_nonempty(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.trim().is_empty())
}

/// UI bundled as a resource (`tauri.hub.conf.json`), if present: `admin-ui` for
/// the panel on /admin, `client-ui` for phones and browsers on the LAN or
/// through the tunnel that open http://<pc>:7420/.
fn bundled_ui(app: &AppHandle, name: &str) -> Option<PathBuf> {
    let dir = app.path().resource_dir().ok()?.join(name);
    dir.join("index.html").is_file().then_some(dir)
}

/// yt-dlp, qjs (its JavaScript runtime), cloudflared and ffmpeg bundled in
/// `bin/` (pnpm pack:*:server): the hub looks them up through the same
/// environment variables as `rekord-server`, which still take priority if the
/// user has already set them.
fn export_bundled_tools(app: &AppHandle) {
    let Ok(bin) = app.path().resource_dir().map(|d| d.join("bin")) else {
        return;
    };
    let exe = |name: &str| {
        let file = if cfg!(windows) {
            bin.join(format!("{name}.exe"))
        } else {
            bin.join(name)
        };
        file.is_file().then_some(file)
    };
    for (var, name) in [
        ("YTDLP_PATH", "yt-dlp"),
        ("REKORD_YTDLP_JS_BIN", "qjs"),
        ("REKORD_CLOUDFLARED_BIN", "cloudflared"),
        ("REKORD_FFMPEG", "ffmpeg"),
    ] {
        if env_nonempty(var).is_some() {
            continue;
        }
        if let Some(path) = exe(name) {
            std::env::set_var(var, path);
        }
    }
}

/// Keep why there is no hub for the window (`embedded_hub_error`). Already logged.
fn report(app: &AppHandle, error: &StartError) {
    if let Some(state) = app.try_state::<crate::HubStartError>() {
        *state.0.lock().unwrap_or_else(|e| e.into_inner()) = serde_json::to_value(error).ok();
    }
}

pub fn start(app: &AppHandle) {
    app.manage(HubHandle::default());

    let app_data = match app.path().app_data_dir() {
        Ok(dir) => dir,
        Err(e) => {
            logging::init(None);
            report(app, &StartError::new(StartError::DATA, e.to_string()));
            return;
        }
    };
    logging::init(Some(&app_data.join(desktop_hub::LOG_FILE)));

    let (bind, data_dir) = match desktop_hub::settings(&app_data, |key| std::env::var(key).ok()) {
        Ok(Some(settings)) => settings,
        Ok(None) => {
            info!("embedded hub disabled (hub.json / REKORD_EMBEDDED_HUB)");
            return;
        }
        Err(e) => return report(app, &e),
    };
    let opts = HubOptions {
        bind,
        data_dir,
        // The window uses Tauri's copy; this one is for the other devices.
        client_ui_dir: bundled_ui(app, "client-ui"),
        admin_ui_dir: bundled_ui(app, "admin-ui"),
        ..Default::default()
    };
    // Before starting the hub runtime: no other hub thread reads the
    // environment yet.
    export_bundled_tools(app);

    let (tx, rx) = oneshot::channel::<()>();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let handle = app.clone();
    let spawned = std::thread::Builder::new()
        .name("rekord-hub".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_name("rekord-hub-worker")
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    report(&handle, &StartError::new(StartError::OTHER, e.to_string()));
                    let _ = done_tx.send(());
                    return;
                }
            };
            let shutdown = async move {
                let _ = rx.await;
            };
            if let Err(e) = runtime.block_on(desktop_hub::run(opts, shutdown)) {
                report(&handle, &e);
            }
            runtime.shutdown_timeout(Duration::from_secs(2));
            let _ = done_tx.send(());
        });

    match spawned {
        Ok(_) => {
            if let Some(handle) = app.try_state::<HubHandle>() {
                *handle.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(Running {
                    shutdown: Some(tx),
                    done: done_rx,
                });
            }
        }
        Err(e) => report(app, &StartError::new(StartError::OTHER, e.to_string())),
    }
}

/// Orderly shutdown when the app exits: no DB left half-written.
pub fn stop(app: &AppHandle) {
    let Some(handle) = app.try_state::<HubHandle>() else {
        return;
    };
    let Some(mut running) = handle.0.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return;
    };
    if let Some(tx) = running.shutdown.take() {
        let _ = tx.send(());
    }
    if running.done.recv_timeout(Duration::from_secs(8)).is_err() {
        warn!("hub did not stop in time: forcing shutdown");
    }
}
