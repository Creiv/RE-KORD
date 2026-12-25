//! What Studio starts yt-dlp for, and with what, seen by a fake yt-dlp (unix).

#![cfg(unix)]

#[path = "http_support/mod.rs"]
mod support;

use axum::http::Method;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use support::{req, Hub};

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
