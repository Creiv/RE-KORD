//! The hub inside RE-KORD LITE: a port and a key of its own at every start, the key
//! written nowhere, nothing served to anyone else.

#[path = "http_support/mod.rs"]
mod support;

use axum::http::{Method, StatusCode};
use rekord_core::access_key::KeySource;
use rekord_core::backup::{build_backup_zip, restore_backup_zip};
use rekord_core::desktop_hub::StartError;
use rekord_core::lite_hub::{Address, Folders, LiteHub, Owner};
use rekord_core::scan::ScanMode;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use support::{req, Hub};
use tokio::sync::oneshot;

const HEADER: &str = "x-rekord-access-key";

struct Running {
    at: Address,
    stop: oneshot::Sender<()>,
    ended: tokio::task::JoinHandle<Result<(), StartError>>,
}

async fn start(base: &Path) -> Running {
    let folders = Folders {
        data: base.join("data"),
        cache: base.join("cache"),
    };
    let (stop, stopped) = oneshot::channel::<()>();
    let hub = LiteHub::open(&folders, 0).unwrap();
    let at = hub.address().clone();
    let ended = tokio::spawn(hub.run(async {
        let _ = stopped.await;
    }));
    Running { at, stop, ended }
}

async fn health(at: &Address, key: Option<&str>) -> (u16, Value) {
    let mut ask = reqwest::Client::new()
        .get(format!("{}/api/v1/health", at.base))
        .timeout(Duration::from_secs(10));
    if let Some(key) = key {
        ask = ask.header(HEADER, key);
    }
    let answer = ask.send().await.unwrap();
    (answer.status().as_u16(), answer.json().await.unwrap())
}

/// Every file under `dir`, as text.
fn everything_written(dir: &Path) -> String {
    let mut out = String::new();
    for entry in walkdir::WalkDir::new(dir).into_iter().flatten() {
        if entry.file_type().is_file() {
            out.push_str(&String::from_utf8_lossy(
                &std::fs::read(entry.path()).unwrap(),
            ));
        }
    }
    out
}

fn sha256_hex(text: &str) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(text.as_bytes());
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn it_answers_its_own_app_on_a_port_and_a_key_of_its_own() {
    let base = std::env::temp_dir().join(format!("rekord-lite-{}", uuid::Uuid::new_v4()));
    let first = start(&base).await;

    // As soon as it says where it is.
    let (status, body) = health(&first.at, Some(&first.at.access_key)).await;
    assert_eq!((status, &body["accessKey"]), (200, &json!("ok")));
    assert_eq!(body["edition"], "lite");
    // Another app of the phone that finds the port.
    let (status, body) = health(&first.at, None).await;
    assert_eq!((status, &body["accessKey"]), (200, &json!("required")));
    assert_eq!(body["edition"], "lite");
    assert_eq!(body.get("version"), None);
    let (status, _) = health(&first.at, Some("0123456789abcdef0123456789abcdeX")).await;
    assert_eq!(status, 401);

    first.stop.send(()).unwrap();
    assert_eq!(first.ended.await.unwrap(), Ok(()));
    let port = first.at.base.trim_start_matches("http://").to_string();
    assert!(std::net::TcpStream::connect(&port).is_err(), "still there");

    // The same library again, with nothing of the first start.
    let second = start(&base).await;
    assert_ne!(second.at.access_key, first.at.access_key);
    let (status, _) = health(&second.at, Some(&first.at.access_key)).await;
    assert_eq!(status, 401);
    let (status, _) = health(&second.at, Some(&second.at.access_key)).await;
    assert_eq!(status, 200);
    second.stop.send(()).unwrap();
    second.ended.await.unwrap().unwrap();

    let written = everything_written(&base);
    for key in [&first.at.access_key, &second.at.access_key] {
        assert!(!written.contains(key.as_str()), "the key is on the disk");
        assert!(!written.contains(&sha256_hex(key)), "its digest is");
    }
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn a_folder_it_cannot_use_is_an_answer_not_a_silence() {
    let base = std::env::temp_dir().join(format!("rekord-lite-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&base).unwrap();
    std::fs::write(base.join("file"), b"x").unwrap();
    let refused = |data: &str| {
        let folders = Folders {
            data: base.join(data),
            cache: base.join("cache"),
        };
        LiteHub::open(&folders, 0).err().expect("no hub here")
    };
    let err = refused("file/data");
    assert_eq!(err.code, StartError::DATA);
    assert!(err.detail.contains("file/data"), "{err:?}");

    let broken = base.join("broken");
    std::fs::create_dir_all(&broken).unwrap();
    let db =
        rekord_core::AppConfig::resolve(Some(broken.clone()), "127.0.0.1:0".parse().unwrap(), None)
            .db_path();
    std::fs::write(
        db,
        "this is no database, whatever its name says".repeat(200),
    )
    .unwrap();
    assert_eq!(refused("broken").code, StartError::DATABASE);
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn the_page_of_the_app_is_let_in_and_nothing_else_is_served() {
    let (hub, key) = Hub::lite("lite-page");
    let from_page = |uri: &str| {
        req(Method::GET, uri)
            .header(HEADER, &key)
            .header("origin", "http://tauri.localhost")
            .build()
    };
    let res = hub.send(from_page("/api/v1/library/albums")).await;
    assert_eq!(res.status, StatusCode::OK);
    assert_eq!(
        res.header("access-control-allow-origin").as_deref(),
        Some("http://tauri.localhost")
    );
    for gone in ["/admin", "/admin/", "/"] {
        assert_eq!(
            hub.send(from_page(gone)).await.status,
            StatusCode::NOT_FOUND
        );
    }
    let site = req(Method::GET, "/api/v1/library/albums")
        .header(HEADER, &key)
        .header("origin", "https://example.com")
        .build();
    let res = hub.send(site).await;
    assert_eq!(res.header("access-control-allow-origin"), None);
}

/// The key is in the address of covers and songs: what a browser keeps, it writes
/// with its address.
#[tokio::test]
async fn nothing_it_answers_is_kept_on_disk() {
    let (lite, key) = Hub::lite("lite-cache");
    let full = Hub::new("full-cache");
    for hub in [&lite, &full] {
        hub.file("Low/Trust/01.mp3", &[0xFF, 0xFB, 0x90, 0x00]);
        hub.file("Low/Trust/cover.jpg", b"\xFF\xD8\xFFcover");
        hub.state.run_scan_mode(ScanMode::Full).await.unwrap();
    }
    let album = lite.state.db.list_albums().unwrap()[0].id;
    let cover = format!("/api/v1/covers/album/{album}?v=1");
    for uri in [cover.as_str(), "/media/Low/Trust/01.mp3?x=1"] {
        let cached = |res: support::Resp| {
            assert_eq!(res.status, StatusCode::OK, "{uri}");
            res.header("cache-control").unwrap()
        };
        let with_key = format!("{uri}&accessKey={key}");
        let on_the_phone = lite.send(req(Method::GET, &with_key).build()).await;
        assert_eq!(cached(on_the_phone), "no-store", "{uri}");
        let elsewhere = full.send(req(Method::GET, uri).build()).await;
        assert!(cached(elsewhere).contains("max-age=31536000"), "{uri}");
    }
}

#[tokio::test]
async fn a_full_hub_says_nothing_about_its_edition() {
    let hub = Hub::new("edition-full");
    let res = hub.send(req(Method::GET, "/api/v1/health").build()).await;
    assert_eq!(res.json().get("edition"), None);
}

#[tokio::test]
async fn its_key_is_not_for_the_panel_to_change() {
    let (hub, key) = Hub::lite("lite-key");
    let status = req(Method::GET, "/api/v1/system/access-key").header(HEADER, &key);
    let status = hub.send(status.build()).await.json();
    assert_eq!(status["data"]["source"], "session");
    assert_eq!(status["data"]["lockedByEnv"], false);
    let set = req(Method::PUT, "/api/v1/system/access-key")
        .header(HEADER, &key)
        .json(json!({ "key": "another-k3y-0123456789abcdefghijklmnopq" }));
    let clear = req(Method::DELETE, "/api/v1/system/access-key").header(HEADER, &key);
    for change in [set, clear] {
        let res = hub.send(change.build()).await;
        assert_eq!(res.status, StatusCode::CONFLICT);
        assert_eq!(res.json()["error"], "access_key_session");
    }
    assert_eq!(hub.state.access_key.source(), Some(KeySource::Session));
}

/// One person, one phone: whichever account of a restored backup is theirs, the app
/// chooses the folder, restores, adds podcasts. On a full hub only the default one may.
#[tokio::test]
async fn whoever_holds_the_phone_looks_after_it() {
    let (lite, key) = Hub::lite("lite-people");
    let full = Hub::new("full-people");
    for (hub, key, allowed) in [(&lite, key.as_str(), true), (&full, "", false)] {
        let made = req(Method::POST, "/api/v1/accounts")
            .header(HEADER, key)
            .json(json!({ "name": "Anna" }));
        let made = hub.send(made.build()).await.json();
        let anna = made["data"]["createdAccountId"]
            .as_str()
            .unwrap()
            .to_owned();
        let ask = |method: Method, path: &str| {
            req(method, path)
                .header(HEADER, key)
                .header("x-kord-account-id", &anna)
        };
        let rights = hub.send(ask(Method::GET, "/api/v1/system/machine-access").build());
        assert_eq!(rights.await.json()["data"]["canManageMachine"], allowed);
        let folder = json!({ "music_root": hub.root.to_string_lossy() });
        let set = ask(Method::PUT, "/api/v1/library/path").json(folder);
        let status = hub.send(set.build()).await.status;
        assert_eq!(status == StatusCode::OK, allowed, "{status}");
    }
}

/// A phone has no yt-dlp. A page without a feed is refused for what it is, and the
/// channels of a computer's backup wait out of sight for the day it goes back there.
#[tokio::test]
async fn what_only_yt_dlp_can_read_is_not_offered() {
    use rekord_core::podcasts::net::{NetPolicy, Validators};
    use rekord_core::podcasts::store::{self, NewSource};
    use rekord_core::podcasts::SourceKind;
    let site = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let page = format!("http://{}/show", site.local_addr().unwrap());
    let html = || async { axum::response::Html("<html><title>A show</title></html>") };
    let app = axum::Router::new().route("/show", axum::routing::get(html));
    tokio::spawn(async move { axum::serve(site, app).await.unwrap() });
    let (hub, key) = Hub::lite("lite-podcasts");
    hub.state.podcasts.set_policy_for_tests(NetPolicy {
        extra_allowed: vec!["127.0.0.1".parse().unwrap()],
        ..Default::default()
    });
    let ask = |method: Method, path: &str| req(method, path).header(HEADER, &key);
    let on = ask(Method::PUT, "/api/v1/podcasts/admin/settings").json(json!({ "enabled": true }));
    assert_eq!(hub.send(on.build()).await.status, StatusCode::OK);

    let add = ask(Method::POST, "/api/v1/podcasts/admin/sources").json(json!({ "url": page }));
    let refused = hub.send(add.build()).await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refused.json()["error"], "podcast_unsupported_url");

    for (name, kind) in [("Channel", SourceKind::Ytdlp), ("Radio", SourceKind::Live)] {
        let source = NewSource {
            url: &format!("{page}?{name}"),
            name,
            name_custom: true,
            kind,
            feed_url: &page,
            episode_count: 3,
            artwork_url: None,
            episodes: &[],
            validators: &Validators::default(),
            fetched_at: None,
        };
        store::insert(&hub.state.db, &source).unwrap();
    }
    let names = |list: Value| -> Vec<String> {
        let sources = list["data"]["sources"].as_array().unwrap().iter();
        sources
            .map(|s| s["name"].as_str().unwrap().into())
            .collect()
    };
    let heard = hub.send(ask(Method::GET, "/api/v1/podcasts").build()).await;
    assert_eq!(names(heard.json()), ["Radio"]);
    let set_up = ask(Method::GET, "/api/v1/podcasts/admin").build();
    let set_up = hub.send(set_up).await.json();
    assert_eq!(set_up["data"]["ytdlpEnabled"], false);
    assert_eq!(names(set_up), ["Channel", "Radio"]);
    assert_eq!(store::export(&hub.state.db).unwrap().len(), 2);
}

/// The backup of a protected hub, restored on the phone: the page must go on, and
/// the backup made here later must not bring that key to a third machine.
#[tokio::test]
async fn a_backup_with_a_key_does_not_lock_the_page_out() {
    let theirs = "backup-k3y-zyxwvutsrqponmlkjihgfedcba98765";
    let source = Hub::new("lite-restore-source");
    let set = req(Method::PUT, "/api/v1/system/access-key").json(json!({ "key": theirs }));
    assert_eq!(source.send(set.build()).await.status, StatusCode::OK);
    let (zip, _) = build_backup_zip(&source.state).unwrap();

    let (hub, key) = Hub::lite("lite-restore");
    let report = restore_backup_zip(&hub.state, zip).await.unwrap();
    let report = serde_json::to_value(report).unwrap();
    assert_eq!(report.get("access_key"), None, "{report}");

    let albums = |key: &str| {
        req(Method::GET, "/api/v1/library/albums")
            .header(HEADER, key)
            .build()
    };
    assert_eq!(hub.send(albums(&key)).await.status, StatusCode::OK);
    assert_eq!(
        hub.send(albums(theirs)).await.status,
        StatusCode::UNAUTHORIZED
    );
    let (zip, _) = build_backup_zip(&hub.state).unwrap();
    std::fs::write(hub.data.join("made-here.zip"), &zip).unwrap();
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(zip)).unwrap();
    let mut settings = String::new();
    let mut entry = zip.by_name("config/settings.json").unwrap();
    std::io::Read::read_to_string(&mut entry, &mut settings).unwrap();
    let written = settings + &std::fs::read_to_string(hub.data.join("settings.json")).unwrap();
    for key in [&key, theirs] {
        assert!(!written.contains(key));
        assert!(!written.contains(&sha256_hex(key)), "{written}");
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
