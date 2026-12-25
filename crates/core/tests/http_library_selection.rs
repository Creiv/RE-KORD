//! What an account with its own library selection gets from the catalog
//! endpoints: only its tracks, in every answer, the delta included.

#[path = "http_support/mod.rs"]
mod support;

use axum::http::{Method, StatusCode};
use rekord_core::scan::ScanMode;
use rekord_core::selection::{write_library_selection, LibrarySelection};
use serde_json::{json, Value};
use support::{req, Hub};

async fn scan(hub: &Hub) {
    hub.state
        .run_scan_mode(ScanMode::Incremental)
        .await
        .unwrap();
}

fn guest(hub: &Hub, sel: LibrarySelection) -> String {
    let id = rekord_core::accounts::create_account(&hub.data, "Guest")
        .unwrap()
        .created_account_id
        .unwrap();
    write_library_selection(&hub.data, &id, &sel).unwrap();
    id
}

async fn get(hub: &Hub, uri: &str) -> Value {
    let res = hub.send(req(Method::GET, uri).build()).await;
    assert_eq!(res.status, StatusCode::OK, "{uri}");
    res.json()["data"].clone()
}

async fn changes(hub: &Hub, account: &str, since: Option<&str>) -> Value {
    let since = since
        .map(|s| {
            let s: String = url::form_urlencoded::byte_serialize(s.as_bytes()).collect();
            format!("&since={s}")
        })
        .unwrap_or_default();
    get(
        hub,
        &format!("/api/v1/library/changes?accountId={account}{since}"),
    )
    .await
}

fn paths(list: &Value) -> Vec<String> {
    let mut out: Vec<String> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|t| {
            t["rel_path"]
                .as_str()
                .unwrap_or_else(|| t.as_str().unwrap())
        })
        .map(str::to_string)
        .collect();
    out.sort();
    out
}

#[tokio::test]
async fn the_delta_of_a_restricted_account_has_only_its_tracks() {
    let hub = Hub::new("sel-delta");
    hub.file("Ann/One/01.mp3", b"x");
    hub.file("Bob/Two/01.mp3", b"x");
    hub.file("Zed/Old/01.mp3", b"x");
    scan(&hub).await;
    let id = guest(
        &hub,
        LibrarySelection {
            artists: vec!["Ann".into()],
            albums: vec!["Bob/Two".into()],
            ..Default::default()
        },
    );
    let cursor = changes(&hub, &id, None).await["revision"]
        .as_str()
        .unwrap()
        .to_string();

    // New files for everybody, one deletion outside the selection and one inside.
    hub.file("Ann/New/01.mp3", b"x");
    hub.file("Bob/Two/02.mp3", b"x");
    hub.file("Bob/Other/01.mp3", b"x");
    hub.file("Zed/Out/01.mp3", b"x");
    std::fs::remove_file(hub.root.join("Zed/Old/01.mp3")).unwrap();
    std::fs::remove_file(hub.root.join("Ann/One/01.mp3")).unwrap();
    scan(&hub).await;

    let delta = changes(&hub, &id, Some(&cursor)).await;
    assert_eq!(delta["full"], false, "{delta}");
    assert_eq!(
        paths(&delta["updated"]),
        ["Ann/New/01.mp3", "Bob/Two/02.mp3"]
    );
    assert_eq!(paths(&delta["removed"]), ["Ann/One/01.mp3"]);
    // The same set the pages give.
    let page = get(
        &hub,
        &format!("/api/v1/library/tracks-page?limit=100&accountId={id}"),
    )
    .await;
    assert_eq!(
        paths(&page["items"]),
        ["Ann/New/01.mp3", "Bob/Two/01.mp3", "Bob/Two/02.mp3"]
    );
    // Nothing left to tell after it.
    let cursor = delta["revision"].as_str().unwrap();
    let again = changes(&hub, &id, Some(cursor)).await;
    assert_eq!(again["full"], false);
    assert!(again["updated"].as_array().unwrap().is_empty(), "{again}");
    assert!(again["removed"].as_array().unwrap().is_empty(), "{again}");
}

#[tokio::test]
async fn an_empty_selection_gets_nothing_and_the_whole_library_everything() {
    let hub = Hub::new("sel-delta-modes");
    hub.file("Ann/One/01.mp3", b"x");
    scan(&hub).await;
    let id = guest(&hub, LibrarySelection::default());
    let mine = changes(&hub, &id, None).await["revision"]
        .as_str()
        .unwrap()
        .to_string();
    let all = changes(&hub, "default", None).await["revision"]
        .as_str()
        .unwrap()
        .to_string();
    hub.file("Zed/Out/01.mp3", b"x");
    std::fs::remove_file(hub.root.join("Ann/One/01.mp3")).unwrap();
    scan(&hub).await;

    let delta = changes(&hub, &id, Some(&mine)).await;
    assert_eq!(delta["full"], false, "{delta}");
    assert!(delta["updated"].as_array().unwrap().is_empty(), "{delta}");
    assert!(delta["removed"].as_array().unwrap().is_empty(), "{delta}");
    let delta = changes(&hub, "default", Some(&all)).await;
    assert_eq!(paths(&delta["updated"]), ["Zed/Out/01.mp3"]);
    assert_eq!(paths(&delta["removed"]), ["Ann/One/01.mp3"]);

    // An unknown account is refused, not served the whole library.
    let res = hub
        .send(
            req(
                Method::GET,
                "/api/v1/library/changes?accountId=nobody&since=2000-01-01",
            )
            .build(),
        )
        .await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
}

/// The limit counts the account's own tracks: a big import by somebody else
/// must not send this account back to paging its whole library.
#[tokio::test]
async fn other_peoples_changes_do_not_fill_the_delta() {
    let hub = Hub::new("sel-delta-limit");
    hub.file("Ann/One/01.mp3", b"x");
    scan(&hub).await;
    let id = guest(
        &hub,
        LibrarySelection {
            artists: vec!["Ann".into()],
            ..Default::default()
        },
    );
    let cursor = changes(&hub, &id, None).await["revision"]
        .as_str()
        .unwrap()
        .to_string();
    for i in 0..8 {
        hub.file(&format!("Zed/Out/{i:02}.mp3"), b"x");
    }
    hub.file("Ann/One/02.mp3", b"x");
    scan(&hub).await;
    let since: String = url::form_urlencoded::byte_serialize(cursor.as_bytes()).collect();
    let delta = get(
        &hub,
        &format!("/api/v1/library/changes?accountId={id}&since={since}&limit=4"),
    )
    .await;
    assert_eq!(delta["full"], false, "{delta}");
    assert_eq!(paths(&delta["updated"]), ["Ann/One/02.mp3"]);
}

/// No track changes when an account edits its selection, so the cursor says it:
/// one full answer, then deltas again. An album downloaded by the account is
/// indexed first and attached to its selection right after, the same case.
#[tokio::test]
async fn a_selection_edit_asks_for_one_full_reload() {
    let hub = Hub::new("sel-delta-edit");
    hub.file("Ann/One/01.mp3", b"x");
    hub.file("Bob/Two/01.mp3", b"x");
    scan(&hub).await;
    let id = guest(
        &hub,
        LibrarySelection {
            artists: vec!["Ann".into()],
            ..Default::default()
        },
    );
    let cursor = changes(&hub, &id, None).await["revision"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(changes(&hub, &id, Some(&cursor)).await["full"], false);

    let mut events = rekord_core::events::subscribe();
    let res = hub
        .send(
            req(
                Method::PATCH,
                &format!("/api/v1/my-library-selection?accountId={id}"),
            )
            .json(json!({ "addAlbums": ["Bob/Two"] }))
            .build(),
        )
        .await;
    assert_eq!(res.status, StatusCode::OK);
    // The account's other devices hear about it.
    let told = std::iter::from_fn(|| events.try_recv().ok())
        .any(|e| e.kind == "library" && e.data["accountId"] == id.as_str());
    assert!(told, "no library event for the account");

    let after = changes(&hub, &id, Some(&cursor)).await;
    assert_eq!(after["full"], true, "{after}");
    let cursor = after["revision"].as_str().unwrap();
    assert_eq!(changes(&hub, &id, Some(cursor)).await["full"], false);
}
