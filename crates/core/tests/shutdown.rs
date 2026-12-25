//! Stopping a hub that serves over a real socket.

#[path = "http_support/mod.rs"]
mod support;

use rekord_core::UiDirs;
use std::time::{Duration, Instant};
use support::Hub;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// Every visible page holds `/api/v1/events` open: it must not hold the hub.
#[tokio::test]
async fn an_open_page_does_not_hold_the_shutdown() {
    let hub = Hub::new("shutdown");
    let addr = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(rekord_core::serve_with_shutdown(
        hub.state.clone(),
        addr,
        UiDirs::default(),
        async move {
            let _ = stopped.await;
        },
    ));

    let mut page = loop {
        match TcpStream::connect(addr).await {
            Ok(page) => break page,
            Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
        }
    };
    page.write_all(b"GET /api/v1/events HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    // The version too: the page may be older than the hub it is back to.
    let version = format!("\"version\":\"{}\"", env!("CARGO_PKG_VERSION"));
    let mut seen = Vec::new();
    while !String::from_utf8_lossy(&seen).contains(&version) {
        assert!(page.read_buf(&mut seen).await.unwrap() > 0, "{seen:?}");
    }
    assert!(String::from_utf8_lossy(&seen).contains("event: hello"));

    let asked = Instant::now();
    stop.send(()).unwrap();
    server.await.unwrap().unwrap();
    // The grace period for audio still playing is 10 s.
    let took = asked.elapsed();
    assert!(took < Duration::from_secs(5), "{took:?}");
}

/// With no page open the server ends as soon as it is asked to: the tunnel, the
/// downloads and the watcher are stopped and the database closed all the same.
#[tokio::test]
async fn nobody_connected_and_the_background_work_stops_too() {
    // Which of the two is seen first is a matter of chance: more than once.
    for _ in 0..12 {
        let hub = Hub::new("shutdown-idle");
        let addr = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap();
        rekord_core::serve_with_shutdown(
            hub.state.clone(),
            addr,
            UiDirs::default(),
            tokio::time::sleep(Duration::from_millis(30)),
        )
        .await
        .unwrap();
        assert!(hub.state.closing.is_cancelled());
    }
}
