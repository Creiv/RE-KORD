//! What a restore does with this machine's own settings: the access key set here
//! is never lost to a backup made before it, a key that only the backup has takes
//! effect at once, and a refused restore changes nothing.

#[path = "http_support/mod.rs"]
mod support;

use axum::http::{Method, StatusCode};
use rekord_core::access_key::{AccessGate, KeySource};
use rekord_core::backup::{build_backup_zip, restore_backup_zip};
use rekord_core::{prepare_hub_state, AppState, HubOptions};
use serde_json::{json, Value};
use std::io::Write;
use support::{req, From, Hub};

const MINE: &str = "panel-k3y-0123456789abcdefghijklmnopqrstuv";
const THEIRS: &str = "backup-k3y-zyxwvutsrqponmlkjihgfedcba98765";
const HEADER: &str = "x-rekord-access-key";

async fn set_key(hub: &Hub, key: &str) {
    let current = if hub.state.access_key.is_set() {
        MINE
    } else {
        ""
    };
    let res = hub
        .send(
            req(Method::PUT, "/api/v1/system/access-key")
                .from(From::Local)
                .header(HEADER, current)
                .json(json!({ "key": key }))
                .build(),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
}

/// The key `hub` asks for right now.
fn running_key_is(hub: &Hub, key: &str) -> bool {
    hub.state
        .access_key
        .current()
        .is_some_and(|gate| gate.matches(key))
}

/// The same data folder after a restart.
fn restarted(hub: &Hub) -> AppState {
    let opts = HubOptions {
        bind: "127.0.0.1:0".parse().unwrap(),
        data_dir: hub.data.clone(),
        ..Default::default()
    };
    prepare_hub_state(&opts, None, None).unwrap()
}

/// The key asked for by the same data folder after a restart.
fn key_after_restart_is(hub: &Hub, key: &str) -> bool {
    let gate = restarted(hub).access_key.current();
    gate.is_some_and(|gate| gate.matches(key))
}

async fn restore(hub: &Hub, zip: Vec<u8>) -> Value {
    serde_json::to_value(restore_backup_zip(&hub.state, zip).await.unwrap()).unwrap()
}

fn activity(hub: &Hub) -> String {
    std::fs::read_to_string(hub.data.join("activity.jsonl")).unwrap_or_default()
}

/// A backup whose `config/settings.json` is `settings`, word for word.
fn zip_with_settings(library_root: &str, settings: &str) -> Vec<u8> {
    let mut cursor = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut cursor);
    let o = zip::write::SimpleFileOptions::default();
    let manifest = json!({ "kordBackup": 3, "createdAt": "2026-01-01T00:00:00Z", "libraryRoot": library_root });
    for (name, body) in [
        ("config/manifest.json", manifest.to_string()),
        ("config/settings.json", settings.to_string()),
        (
            "config/kord-activity.log.jsonl",
            "{\"kind\":\"old\"}\n".into(),
        ),
    ] {
        zip.start_file(name, o).unwrap();
        zip.write_all(body.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
    cursor.into_inner()
}

#[tokio::test]
async fn a_backup_older_than_the_key_does_not_open_the_hub() {
    let hub = Hub::new("restore-older-than-key");
    let (zip, _) = build_backup_zip(&hub.state).unwrap();
    set_key(&hub, MINE).await;

    let report = restore(&hub, zip).await;

    assert_eq!(report["access_key"], "kept");
    assert!(running_key_is(&hub, MINE));
    assert!(
        key_after_restart_is(&hub, MINE),
        "the hub is open after a restart"
    );
    assert!(activity(&hub).contains("accessKeyKept"));
}

#[tokio::test]
async fn the_key_set_here_wins_over_the_one_in_the_backup() {
    let hub = Hub::new("restore-two-keys");
    let other = Hub::new("restore-two-keys-source");
    set_key(&other, THEIRS).await;
    let (zip, _) = build_backup_zip(&other.state).unwrap();
    set_key(&hub, MINE).await;

    let report = restore(&hub, zip).await;

    assert_eq!(report["access_key"], "kept");
    assert!(running_key_is(&hub, MINE));
    assert!(key_after_restart_is(&hub, MINE));
}

/// "0 tracks" would read as a library that is gone.
#[tokio::test]
async fn the_report_counts_the_whole_library_not_just_what_changed() {
    let hub = Hub::new("restore-count");
    let mut wav = b"RIFF\x24\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0".to_vec();
    wav.extend(b"\x44\xac\0\0\x88\x58\x01\0\x02\0\x10\0data\0\0\0\0");
    hub.file("Artist/Album/01 - One.wav", &wav);
    hub.file("Artist/Album/02 - Two.wav", &wav);
    let (zip, _) = build_backup_zip(&hub.state).unwrap();
    for _ in 0..2 {
        let report = restore(&hub, zip.clone()).await;
        assert_eq!(report["scanned_tracks"], 2, "{report}");
    }
}

#[tokio::test]
async fn the_same_key_on_both_sides_is_not_worth_a_word() {
    let hub = Hub::new("restore-same-key");
    set_key(&hub, MINE).await;
    let (zip, _) = build_backup_zip(&hub.state).unwrap();

    let report = restore(&hub, zip).await;

    assert_eq!(report.get("access_key"), None);
    assert!(running_key_is(&hub, MINE));
    assert!(key_after_restart_is(&hub, MINE));
}

#[tokio::test]
async fn a_protected_backup_protects_an_open_hub_at_once() {
    let source = Hub::new("restore-key-source");
    set_key(&source, THEIRS).await;
    let (zip, _) = build_backup_zip(&source.state).unwrap();
    let hub = Hub::new("restore-onto-open-hub");

    let report = restore(&hub, zip).await;

    assert_eq!(report["access_key"], "restored");
    assert!(
        running_key_is(&hub, THEIRS),
        "only asked for at the restart"
    );
    assert!(key_after_restart_is(&hub, THEIRS));
    let res = hub
        .send(req(Method::GET, "/api/v1/library/albums").build())
        .await;
    assert_eq!(res.status, StatusCode::UNAUTHORIZED);
    assert!(activity(&hub).contains("accessKeyRestored"));
}

#[tokio::test]
async fn the_key_from_the_environment_is_left_alone() {
    let source = Hub::new("restore-env-source");
    set_key(&source, THEIRS).await;
    let (zip, _) = build_backup_zip(&source.state).unwrap();
    let hub = Hub::with_access_key("restore-env", MINE);

    let report = restore(&hub, zip).await;

    assert_eq!(report.get("access_key"), None);
    assert!(running_key_is(&hub, MINE));
    assert_eq!(hub.state.access_key.source(), Some(KeySource::Env));
}

#[tokio::test]
async fn settings_the_hub_cannot_read_do_not_replace_its_own() {
    for broken in [
        "not json at all",
        "[1, 2]",
        // Valid JSON, wrong type: the whole file would be read as empty.
        r#"{"music_root": 7, "watch_library": "yes"}"#,
    ] {
        let hub = Hub::new("restore-broken-settings");
        set_key(&hub, MINE).await;
        let zip = zip_with_settings(&hub.root.to_string_lossy(), broken);

        restore(&hub, zip).await;

        assert!(key_after_restart_is(&hub, MINE), "lost with {broken}");
    }
}

#[tokio::test]
async fn a_damaged_key_in_the_backup_is_dropped() {
    let hub = Hub::new("restore-damaged-key");
    let root = hub.root.to_string_lossy().into_owned();
    let settings = json!({ "music_root": root, "access_key_sha256": "12ab" });
    let report = restore(&hub, zip_with_settings(&root, &settings.to_string())).await;

    assert_eq!(report.get("access_key"), None);
    assert!(!hub.state.access_key.is_set());
    let saved: Value =
        serde_json::from_slice(&std::fs::read(hub.data.join("settings.json")).unwrap()).unwrap();
    assert_eq!(saved["access_key_sha256"], Value::Null);
}

/// Restoring on a computer that has neither that music folder nor one of its own is
/// refused: the hub must be left as it was, not with the other computer's music
/// folder at the next start.
#[tokio::test]
async fn a_refused_restore_changes_nothing() {
    let hub = Hub::new("restore-refused");
    set_key(&hub, MINE).await;
    std::fs::remove_dir_all(&hub.root).unwrap();
    let before = std::fs::read_to_string(hub.data.join("settings.json")).unwrap();
    let elsewhere = hub.base.join("not-on-this-computer");
    let settings = json!({ "music_root": elsewhere, "watch_library": false });

    let err = restore_backup_zip(
        &hub.state,
        zip_with_settings(&elsewhere.to_string_lossy(), &settings.to_string()),
    )
    .await
    .unwrap_err()
    .to_string();

    assert!(err.contains("not a directory on this machine"), "{err}");
    let after = std::fs::read_to_string(hub.data.join("settings.json")).unwrap();
    assert_eq!(before, after);
    let copies = std::fs::read_dir(&hub.data)
        .unwrap()
        .filter(|e| {
            let name = e.as_ref().unwrap().file_name();
            name.to_string_lossy().contains("pre-restore")
        })
        .count();
    assert_eq!(copies, 0);
    assert!(!activity(&hub).contains("\"old\""));
}

/// Only the hub machine can turn it on: whoever runs a hub from afar would have
/// lost it at the next restart, without a word.
#[tokio::test]
async fn remote_admin_turned_on_here_stays_on_and_the_backups_is_not_taken() {
    for (mine, theirs, told) in [
        (Some(true), json!(false), false),
        (Some(true), Value::Null, false),
        (Some(true), json!(true), false),
        (Some(false), json!(true), true),
        (None, json!(true), true),
    ] {
        let hub = Hub::new("restore-remote-admin");
        if let Some(on) = mine {
            let mut cfg = hub.state.config.lock().unwrap();
            cfg.save_allow_remote_admin(on).unwrap();
        }
        let root = hub.root.to_string_lossy().into_owned();
        let settings = json!({ "music_root": root, "allow_remote_admin": theirs });

        restore(&hub, zip_with_settings(&root, &settings.to_string())).await;

        let case = format!("here {mine:?}, backup {theirs}");
        let on = restarted(&hub).config.lock().unwrap().allow_remote_admin;
        assert_eq!(on, mine == Some(true), "{case}");
        let log = activity(&hub);
        assert_eq!(log.contains("remoteAdminIgnored"), told, "{case}: {log}");
    }
}

/// The notes on what was not taken from the backup survive the backup's own log.
#[tokio::test]
async fn the_choices_are_in_the_activity_log_that_stays() {
    let hub = Hub::new("restore-activity");
    let gate = AccessGate::new(MINE).unwrap();
    let digest = gate.digest_hex();
    hub.state
        .config
        .lock()
        .unwrap()
        .save_access_key_digest(Some(&digest))
        .unwrap();
    hub.state.access_key.set(gate, KeySource::Settings);
    let root = hub.root.to_string_lossy().into_owned();
    let settings = json!({ "music_root": root, "allow_remote_admin": true });

    restore(&hub, zip_with_settings(&root, &settings.to_string())).await;

    let log = activity(&hub);
    assert!(log.contains("\"old\""), "{log}");
    assert!(log.contains("remoteAdminIgnored"), "{log}");
    assert!(log.contains("accessKeyKept"), "{log}");
}
