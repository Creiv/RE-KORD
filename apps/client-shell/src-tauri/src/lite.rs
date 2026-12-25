//! RE-KORD LITE (`lite` feature, Android): the hub runs inside the app, for its
//! page alone. Everything that does not need Tauri is `rekord_core::lite_hub`,
//! tested there.
//!
//! When Tauri ends the process with the last activity the hub stops first; when
//! the system kills it, the database loses nothing (WAL).

use rekord_core::desktop_hub::{StartError, LOG_FILE};
use rekord_core::lite_hub::{Folders, Owner};
use rekord_core::logging;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Manager};

static HUB: OnceLock<Arc<Owner>> = OnceLock::new();

fn hub() -> &'static Arc<Owner> {
    HUB.get_or_init(|| Arc::new(Owner::new().expect("no threads for the hub")))
}

/// Before Tauri starts anything: its commands run on the hub's two threads instead
/// of one more per core.
pub fn prepare() {
    if HUB.get().is_none() {
        tauri::async_runtime::set(hub().handle().clone());
    }
}

/// The app's private folders (`Context.getFilesDir`, `Context.getCacheDir`).
fn folders(app: &AppHandle) -> Result<Folders, StartError> {
    let failed = |e: tauri::Error| StartError::new(StartError::DATA, e.to_string());
    let data = app.path().app_data_dir().map_err(failed)?;
    let cache = app.path().app_cache_dir().map_err(failed)?;
    let folders = Folders {
        data: data.join("files").join("hub"),
        cache: cache.join("hub"),
    };
    logging::init(Some(&folders.data.join(LOG_FILE)));
    use_as_temp_dir(&cache);
    Ok(folders)
}

/// SQLite sorts large lists in a temporary file, and there is no `/tmp` on Android.
/// The system usually sets the variable itself.
fn use_as_temp_dir(cache: &Path) {
    if std::env::var_os("TMPDIR").is_none() {
        std::env::set_var("TMPDIR", cache);
    }
}

/// Start the hub, unless this process already has one.
pub fn start(app: &AppHandle) {
    let app = app.clone();
    hub().start(move || folders(&app));
}

/// `{ base, accessKey }` once the hub listens, `{ error: { code, detail } }` when it
/// cannot. With `retry` a hub that did not start is started again first: there may
/// be room on the phone by now. The key is for this page only: never saved, shown
/// or logged.
#[tauri::command]
pub async fn lite_hub(app: AppHandle, retry: Option<bool>) -> Value {
    if retry == Some(true) && hub().failed() {
        start(&app);
    }
    match hub().address().await {
        Ok(address) => json!(address),
        Err(e) => json!({ "error": e }),
    }
}

/// The app is in front again (or for the first time): a cheap look for new files.
pub fn came_to_front() {
    hub().came_to_front();
}

/// Orderly stop when the app ends. Short: whoever opens the app again right now is
/// waiting for this process to go.
pub fn stop() {
    hub().stop(Duration::from_secs(3));
}
