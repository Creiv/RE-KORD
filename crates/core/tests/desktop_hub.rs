//! The desktop app's hub, when it cannot start: the window gets the reason and
//! so do the log file and the recent errors of Diagnostics. Its own test binary
//! (a single test): it sets the log of the process and its environment.

use rekord_core::desktop_hub::{run, StartError};
use rekord_core::{errors, logging, HubOptions};
use std::future::pending;
use std::net::{SocketAddr, TcpListener};
use std::path::Path;
use std::time::Duration;

fn opts(bind: SocketAddr, data_dir: &Path) -> HubOptions {
    HubOptions {
        bind,
        data_dir: data_dir.to_path_buf(),
        client_ui_dir: None,
        admin_ui_dir: None,
    }
}

async fn code(bind: SocketAddr, data_dir: &Path) -> &'static str {
    let ended = tokio::time::timeout(
        Duration::from_secs(20),
        run(opts(bind, data_dir), pending()),
    );
    ended.await.expect("the hub runs").unwrap_err().code
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hub_that_cannot_start_says_why() {
    let base = std::env::temp_dir().join(format!("rekord-desktop-{}", uuid::Uuid::new_v4()));
    let log = base.join("hub.log");
    logging::init(Some(&log));
    let free = || TcpListener::bind("127.0.0.1:0").unwrap();

    // The port belongs to another program.
    let other = free();
    let taken = other.local_addr().unwrap();
    assert_eq!(code(taken, &base.join("a")).await, StartError::PORT);

    // To another hub: the window goes there, nothing to report.
    let addr = free().local_addr().unwrap();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let first = tokio::spawn(run(opts(addr, &base.join("b")), async {
        let _ = stopped.await;
    }));
    while std::net::TcpStream::connect(addr).is_err() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let count = errors::count();
    assert_eq!(run(opts(addr, &base.join("c")), pending()).await, Ok(()));
    assert_eq!(errors::count(), count);
    stop.send(()).unwrap();
    assert_eq!(first.await.unwrap(), Ok(()));

    // An address of another computer (documentation range).
    let away = "203.0.113.7:7420".parse().unwrap();
    assert_eq!(code(away, &base.join("d")).await, StartError::ADDRESS);

    // A file where the data folder should be.
    std::fs::write(base.join("file"), b"x").unwrap();
    let addr = free().local_addr().unwrap();
    assert_eq!(code(addr, &base.join("file/hub")).await, StartError::DATA);

    std::env::set_var("REKORD_ACCESS_KEY", "short-secret");
    assert_eq!(code(addr, &base.join("e")).await, StartError::ACCESS_KEY);

    let text = std::fs::read_to_string(&log).unwrap();
    let recent = errors::recent(100);
    for code in [
        "port_in_use",
        "hub_address",
        "data_dir",
        "access_key_config",
    ] {
        assert!(text.contains(code), "{code} not in the file: {text}");
        let shown = recent.iter().any(|e| e.message.contains(code));
        assert!(shown, "{code} not in Diagnostics: {recent:?}");
    }
    assert!(text.contains("RE-KORD server listening"), "{text}");
    assert!(!text.contains("short-secret"));
    let _ = std::fs::remove_dir_all(&base);
}
