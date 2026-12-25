//! What Studio starts yt-dlp for, and with what, seen by a fake yt-dlp (unix).

#![cfg(unix)]

#[path = "http_support/mod.rs"]
mod support;

use axum::http::{Method, StatusCode};
use futures::StreamExt;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::Duration;
use support::{req, Hub};
use tower::ServiceExt;

/// A yt-dlp that writes the arguments of every run, one line each, to the file
/// returned here. The far-future version makes it win over an installed one.
fn install_fake_ytdlp(hub: &Hub, body: &str) -> PathBuf {
    let path = hub.base.join("fake-bin/yt-dlp");
    let runs = hub.base.join("runs.log");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 2099.12.31; exit 0; fi\n\
             echo \"$*\" >> \"{}\"\n{body}\n",
            runs.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    hub.state.config.lock().unwrap().ytdlp_path = Some(path);
    runs
}

fn lines(runs: &PathBuf) -> Vec<String> {
    std::fs::read_to_string(runs)
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect()
}

/// A page of 20 releases at once; the count of each one takes a while.
const RELEASES: &str = r#"
case "$*" in
  */releases)
    printf '{"title":"Artist","entries":['
    i=0
    while [ $i -lt 20 ]; do
      [ $i -gt 0 ] && printf ','
      printf '{"id":"PLrelease%02d","title":"Release %s","url":"https://www.youtube.com/playlist?list=PLrelease%02d"}' $i $i $i
      i=$((i+1))
    done
    printf ']}' ;;
  *) sleep 0.3; echo '{"title":"Release","entries":[{"id":"a"},{"id":"b"}]}' ;;
esac
"#;

/// The answer of a releases page, read up to the first track count.
async fn counting(hub: &Hub) -> axum::body::BodyDataStream {
    let ask = req(Method::POST, "/api/v1/youtube-releases-list")
        .json(json!({
            "url": "https://www.youtube.com/@artist/releases",
            "stream": true,
            "enrichCounts": true,
        }))
        .build();
    let res = hub.app.clone().oneshot(ask).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let mut body = res.into_body().into_data_stream();
    let mut seen = String::new();
    while !seen.contains("entry_patch") {
        let chunk = body.next().await.expect("stream ended").unwrap();
        seen.push_str(&String::from_utf8_lossy(&chunk));
    }
    assert_eq!(seen.matches(r#""type":"entry""#).count(), 20, "{seen}");
    body
}

#[tokio::test]
async fn leaving_the_releases_page_stops_the_track_counts() {
    let hub = Hub::new("releases-left");
    let runs = install_fake_ytdlp(&hub, RELEASES);
    drop(counting(&hub).await);

    // The run under way may just have been written down.
    tokio::time::sleep(Duration::from_millis(100)).await;
    let left = lines(&runs).len();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(lines(&runs).len(), left, "yt-dlp still runs for nobody");
}

/// Twenty counts take six seconds here, minutes with the real program: a hub that
/// stops does not wait for them.
#[tokio::test]
async fn a_hub_that_stops_ends_the_track_counts() {
    let hub = Hub::new("releases-stop");
    install_fake_ytdlp(&hub, RELEASES);
    let body = counting(&hub).await;
    hub.state.closing.cancel();
    let rest = tokio::time::timeout(Duration::from_secs(2), body.count());
    assert!(rest.await.is_ok(), "the stream goes on");
}

/// `-P` in the yt-dlp settings of whoever runs the hub sent the files elsewhere.
#[tokio::test]
async fn the_users_own_ytdlp_settings_are_left_out_of_every_run() {
    let hub = Hub::new("ytdlp-config");
    let runs = install_fake_ytdlp(&hub, "exit 1");
    for (path, body) in [
        (
            "/api/v1/download",
            json!({
                "url": "https://www.youtube.com/playlist?list=PLfake",
                "downloadId": "11111111-2222-4333-8444-555555555555",
                "downloadKind": "download_playlist",
                "outputDir": "Out",
            }),
        ),
        (
            "/api/v1/youtube-releases-list",
            json!({ "url": "https://www.youtube.com/@artist/releases" }),
        ),
    ] {
        hub.send(req(Method::POST, path).json(body).build()).await;
    }
    let cfg = hub.state.config.lock().unwrap().clone();
    let preview = rekord_core::catalog_preview::create_preview_token(
        &cfg,
        "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
    );
    assert!(preview.await.is_err());

    let runs = lines(&runs);
    assert_eq!(runs.len(), 3, "{runs:?}");
    for run in &runs {
        assert!(run.starts_with("--ignore-config "), "{run}");
    }
}
