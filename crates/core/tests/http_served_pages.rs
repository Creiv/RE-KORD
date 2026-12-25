//! The pages of the hub (`/`, `/admin`, `sw.js`): whatever version the hub is
//! changed to, newer or older, the browser gets the page of that version.

#[path = "http_support/mod.rs"]
mod support;

use axum::http::{Method, StatusCode};
use rekord_core::{build_router, UiDirs};
use std::fs;
use support::{req, Hub};

/// Newer than any file of the tests: what a browser sends when it has the page
/// of a later version.
const LATER: &str = "Fri, 01 Jan 2100 00:00:00 GMT";

fn hub_with_pages(tag: &str) -> Hub {
    let mut hub = Hub::new(tag);
    let ui = |name: &str| {
        let dir = hub.base.join(name);
        fs::create_dir_all(dir.join("assets")).unwrap();
        fs::write(dir.join("index.html"), format!("<title>{name}</title>")).unwrap();
        fs::write(dir.join("sw.js"), "// worker").unwrap();
        fs::write(dir.join("logo.png"), [1u8; 8]).unwrap();
        fs::write(dir.join("assets/index-abc.js"), "export {}").unwrap();
        Some(dir)
    };
    let dirs = UiDirs {
        client: ui("client"),
        admin: ui("admin"),
    };
    hub.app = build_router(hub.state.clone(), dirs);
    hub
}

#[tokio::test]
async fn the_page_of_another_version_is_never_confirmed_by_its_date() {
    let hub = hub_with_pages("pages-date");
    for path in [
        "/",
        "/index.html",
        "/library",
        "/Vol.%202",
        "/sw.js",
        "/admin/",
    ] {
        let res = hub
            .send(
                req(Method::GET, path)
                    .header("if-modified-since", LATER)
                    .build(),
            )
            .await;
        assert_eq!(res.status, StatusCode::OK, "{path}");
        assert!(!res.body.is_empty(), "{path}");
        assert_eq!(res.header("cache-control").as_deref(), Some("no-cache"));
        // Hubs up to 5.4 compare the date: without one they send their page.
        assert_eq!(res.header("last-modified"), None, "{path}");
    }
}

#[tokio::test]
async fn files_that_do_not_change_are_still_confirmed() {
    let hub = hub_with_pages("pages-files");
    for path in ["/logo.png", "/assets/index-abc.js"] {
        let res = hub.send(req(Method::GET, path).build()).await;
        assert!(res.header("last-modified").is_some(), "{path}");
        let res = hub
            .send(
                req(Method::GET, path)
                    .header("if-modified-since", LATER)
                    .build(),
            )
            .await;
        assert_eq!(res.status, StatusCode::NOT_MODIFIED, "{path}");
    }
}

/// A page left open across an update asks for the files of its own version. With
/// the page of the app in their place, the service worker would keep it as a script.
#[tokio::test]
async fn a_file_of_another_version_is_not_there() {
    let hub = hub_with_pages("pages-missing");
    for path in ["/assets/PodcastsView-old.js", "/admin/assets/index-old.css"] {
        // Hubs up to 5.4 did send the page: a browser that has it asks by its date.
        for date in [None, Some(LATER)] {
            let mut ask = req(Method::GET, path);
            if let Some(date) = date {
                ask = ask.header("if-modified-since", date);
            }
            let res = hub.send(ask.build()).await;
            assert_eq!(res.status, StatusCode::NOT_FOUND, "{path} {date:?}");
            assert!(res.body.is_empty(), "{path}");
            assert_eq!(res.header("cache-control"), None, "{path}");
        }
    }
}
