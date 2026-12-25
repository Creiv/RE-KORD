//! The `/api/*` addresses without `v1` (RE-KORD 4 apps) are gone since 6.0: like any
//! address the hub does not have, they answer a JSON 404, never the page of the app.

#[path = "http_support/mod.rs"]
mod support;

use axum::http::{Method, StatusCode};
use support::{req, Hub};

#[tokio::test]
async fn addresses_the_api_does_not_have_answer_json() {
    let hub = Hub::new("unknown-addresses");
    for path in [
        "/api/accounts",
        "/api/health",
        "/api/backup/rekord-data",
        "/api/v1/does-not-exist",
        "/api",
    ] {
        let res = hub.send(req(Method::GET, path).build()).await;
        assert_eq!(res.status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(res.json()["ok"], false, "{path}");
        assert_eq!(res.json()["error"], format!("not found: {path}"));
        assert_eq!(res.header("deprecation"), None, "{path}");
    }
    let res = hub.send(req(Method::POST, "/api/download").build()).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    // Not the API's: a word that only begins like it.
    let res = hub.send(req(Method::GET, "/apis").build()).await;
    assert_eq!(res.status, StatusCode::NOT_FOUND);
    assert!(res.body.is_empty());
}
