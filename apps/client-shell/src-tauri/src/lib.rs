//! Tauri shell of the RE-KORD client.
//!
//! The UI is `apps/client-ui` bundled into the app; the hub is an HTTP(S)
//! address chosen on first launch. Only what the page can't do on its own lives
//! here: opening links in the system browser (opener plugin), saving a file
//! generated in the page (desktop), keeping a single instance open (desktop),
//! reading a QR code (phone) and — with the `hub` feature on a computer, or `lite`
//! on a phone — running the hub itself.

#[cfg(desktop)]
mod downloads;
#[cfg(all(desktop, feature = "hub"))]
mod embedded_hub;
#[cfg(target_os = "linux")]
mod linux_env;
#[cfg(all(mobile, feature = "lite"))]
mod lite;
#[cfg(desktop)]
mod mpris;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // First, before GTK, WebKit or any thread starts (see linux_env.rs).
    #[cfg(target_os = "linux")]
    linux_env::apply();

    #[cfg(all(mobile, feature = "lite"))]
    lite::prepare();

    let builder = tauri::Builder::default();

    // Must be registered first: the second process has to exit before
    // initializing the rest (and, with the embedded hub, before trying the port).
    #[cfg(desktop)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
        focus_main_window(app);
    }));

    let builder = builder.plugin(tauri_plugin_opener::init());

    #[cfg(desktop)]
    let builder = builder
        .plugin(tauri_plugin_dialog::init())
        .manage(mpris::MediaState::default())
        .manage(HubStartError::default())
        .invoke_handler(tauri::generate_handler![
            embedded_hub_error,
            downloads::save_download,
            mpris::media_update,
            mpris::media_clear,
            mpris::media_art
        ]);

    // The camera is only needed to read the hub's QR code on first launch, and only
    // where there is a camera: on desktop the address is typed on the keyboard.
    #[cfg(all(mobile, feature = "scanner"))]
    let builder = builder.plugin(tauri_plugin_barcode_scanner::init());

    #[cfg(all(mobile, feature = "lite"))]
    let builder = builder
        .invoke_handler(tauri::generate_handler![lite::lite_hub])
        .setup(|app| {
            lite::start(app.handle());
            Ok(())
        });

    #[cfg(all(desktop, feature = "hub"))]
    let builder = builder.setup(|app| {
        embedded_hub::start(app.handle());
        Ok(())
    });

    let app = builder
        .build(tauri::generate_context!())
        .expect("error while building RE-KORD client");

    app.run(|_app, _event| {
        #[cfg(all(desktop, feature = "hub"))]
        if let tauri::RunEvent::Exit = _event {
            embedded_hub::stop(_app);
        }
        #[cfg(all(mobile, feature = "lite"))]
        match _event {
            tauri::RunEvent::WindowEvent {
                event: tauri::WindowEvent::Resumed,
                ..
            } => lite::came_to_front(),
            tauri::RunEvent::Exit => lite::stop(),
            _ => {}
        }
    });
}

/// Why the embedded hub did not start: `{ code, detail }`, a code the page
/// translates and the fact that goes with it (`rekord_core::desktop_hub`).
/// `None` when it started or is not part of this build.
#[cfg(desktop)]
#[derive(Default)]
pub(crate) struct HubStartError(pub(crate) std::sync::Mutex<Option<serde_json::Value>>);

#[cfg(desktop)]
#[tauri::command]
fn embedded_hub_error(state: tauri::State<'_, HubStartError>) -> Option<serde_json::Value> {
    state.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[cfg(desktop)]
fn focus_main_window(app: &tauri::AppHandle) {
    use tauri::Manager;
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}
