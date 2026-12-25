//! The hub of RE-KORD LITE on this computer, to try the app's page (or `curl`)
//! against it without a phone:
//!
//! ```text
//! cargo run -p rekord-core --example lite_hub -- <data folder> [music folder]
//! ```
//!
//! It prints one JSON line, the answer the app's `lite_hub` command gives (among the
//! log lines it is the one that starts with `{`), and runs
//! until Ctrl-C, SIGTERM or the end of the standard input with `--until-eof`.
//! `--port <n>` keeps the same port at every start (the app never does).

use rekord_core::lite_hub::{runtime, Folders, LiteHub};
use rekord_core::sync::LockRecover;
use std::path::PathBuf;

const USAGE: &str = "usage: lite_hub [--port n] [--until-eof] <data folder> [music folder]";

fn main() -> anyhow::Result<()> {
    let mut folders = Vec::new();
    let mut port = 0;
    let mut until_eof = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--port" => port = args.next().unwrap_or_default().parse()?,
            "--until-eof" => until_eof = true,
            _ => folders.push(PathBuf::from(arg)),
        }
    }
    let mut folders = folders.into_iter();
    let Some(base) = folders.next() else {
        anyhow::bail!(USAGE);
    };
    let music = folders.next();
    rekord_core::logging::init(Some(&base.join("hub.log")));
    let folders = Folders {
        data: base.join("hub"),
        cache: base.join("cache"),
    };
    let stop = async move {
        if until_eof {
            let read = || std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
            let _ = tokio::task::spawn_blocking(read).await;
        } else {
            rekord_core::shutdown_signal().await;
        }
    };
    let ended = runtime()?.block_on(async move {
        let hub = LiteHub::open(&folders, port)?;
        if let Some(music) = music {
            let saved = hub.state().config.lock_or_recover().save_music_root(music);
            saved.expect("the music folder is saved");
        }
        let at = serde_json::to_string(hub.address()).expect("an address is JSON");
        println!("{at}");
        hub.run(stop).await
    });
    if let Err(e) = ended {
        println!("{}", serde_json::json!({ "error": e }));
        std::process::exit(1);
    }
    Ok(())
}
