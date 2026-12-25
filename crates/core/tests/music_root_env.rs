//! `REKORD_MUSIC_ROOT` decides the music folder while it is set, says so, and
//! never costs the folder saved in the admin panel. Its own test binary (a
//! single test) because it changes the process environment.

#[path = "http_support/mod.rs"]
mod support;

use axum::http::{Method, StatusCode};
use rekord_core::backup::{build_backup_zip, restore_backup_zip};
use rekord_core::{build_router, prepare_hub_state, HubOptions, UiDirs};
use serde_json::{json, Value};
use std::path::Path;
use support::{req, Hub};

/// The hub of the same data folder, started again.
fn restarted(hub: &Hub) -> Hub {
    let opts = HubOptions {
        bind: "127.0.0.1:0".parse().unwrap(),
        data_dir: hub.data.clone(),
        ..Default::default()
    };
    let state = prepare_hub_state(&opts, None, None).unwrap();
    Hub {
        // Not the folders of `hub`: they are deleted when this one goes.
        base: hub.base.join("restarted"),
        root: hub.root.clone(),
        data: hub.data.clone(),
        app: build_router(state.clone(), UiDirs::default()),
        state,
    }
}

async fn path(hub: &Hub) -> Value {
    let res = hub
        .send(req(Method::GET, "/api/v1/library/path").build())
        .await;
    let v = res.json();
    json!([v["data"]["music_root"], v["data"]["lockedByEnv"]])
}

async fn choose(hub: &Hub, folder: &Path) -> support::Resp {
    hub.send(
        req(Method::PUT, "/api/v1/library/path")
            .json(json!({ "music_root": folder }))
            .build(),
    )
    .await
}

fn saved(hub: &Hub) -> Value {
    let raw = std::fs::read_to_string(hub.data.join("settings.json")).unwrap();
    serde_json::from_str::<Value>(&raw).unwrap()["music_root"].clone()
}

#[tokio::test]
async fn the_variable_decides_and_the_saved_folder_stays() {
    let hub = Hub::new("root-env");
    let panel = hub.base.join("panel");
    let env = hub.base.join("env");
    std::fs::create_dir_all(&panel).unwrap();
    std::fs::create_dir_all(&env).unwrap();
    assert_eq!(choose(&hub, &panel).await.status, StatusCode::OK);
    assert_eq!(path(&hub).await, json!([panel, false]));

    // The folder of the variable is in use, cannot be changed from the panel,
    // and does not overwrite the one chosen there.
    std::env::set_var("REKORD_MUSIC_ROOT", &env);
    let locked = restarted(&hub);
    assert_eq!(path(&locked).await, json!([env, true]));
    let refused = choose(&locked, &panel).await;
    assert_eq!(refused.status, StatusCode::CONFLICT);
    assert_eq!(refused.json()["error"], "music_root_locked_by_env");
    assert_eq!(path(&locked).await, json!([env, true]));
    assert_eq!(saved(&locked), json!(panel));

    // A backup names the folder in use, so it can be restored elsewhere.
    let (zip, _) = build_backup_zip(&locked.state).unwrap();
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(&zip)).unwrap();
    let settings: Value =
        serde_json::from_reader(archive.by_name("config/settings.json").unwrap()).unwrap();
    assert_eq!(settings["music_root"], json!(env));

    // One made on a computer whose folder does not exist here goes into the
    // folder of the variable, and the saved one stays.
    let elsewhere = Hub::new("root-env-elsewhere");
    elsewhere.state.config.lock().unwrap().music_root = Some("/nowhere/Music".into());
    std::env::remove_var("REKORD_MUSIC_ROOT");
    let away = elsewhere.data.join("settings.json");
    std::fs::write(&away, r#"{"music_root":"/nowhere/Music"}"#).unwrap();
    let (zip, _) = build_backup_zip(&elsewhere.state).unwrap();
    // Without the variable it goes into the folder this hub has.
    let report = restore_backup_zip(&hub.state, &zip).await.unwrap();
    assert_eq!(json!(report.music_root), json!(panel));
    let report = restore_backup_zip(&locked.state, &zip).await.unwrap();
    assert_eq!(json!(report.music_root), json!(env));
    assert_eq!(path(&locked).await, json!([env, true]));
    assert_eq!(saved(&locked), json!(panel));

    // Without the variable, or with an empty one, the panel decides again.
    assert_eq!(path(&restarted(&hub)).await, json!([panel, false]));
    std::env::set_var("REKORD_MUSIC_ROOT", "");
    let free = restarted(&hub);
    assert_eq!(path(&free).await, json!([panel, false]));
    assert_eq!(choose(&free, &env).await.status, StatusCode::OK);

    // First start with the variable: its folder is also the saved one.
    std::env::set_var("REKORD_MUSIC_ROOT", &env);
    let new = Hub::new("root-env-new");
    std::fs::remove_file(new.data.join("settings.json")).unwrap();
    let new = restarted(&new);
    assert_eq!(saved(&new), json!(env));
}
