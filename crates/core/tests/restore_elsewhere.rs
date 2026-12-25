//! A backup restored where the music is in other folders: another computer, a phone
//! with RE-KORD LITE, and back.

#[path = "http_support/mod.rs"]
mod support;

use rekord_core::accounts::{self, Account};
use rekord_core::backup::{build_backup_zip, restore_backup_zip};
use rekord_core::scan::ScanMode;
use rekord_core::user_state;
use serde_json::{json, Value};
use std::path::Path;
use support::Hub;

fn mp3(artist: &str, album: &str, title: &str) -> Vec<u8> {
    let mut body = Vec::new();
    for (id, text) in [("TPE1", artist), ("TALB", album), ("TIT2", title)] {
        body.extend_from_slice(id.as_bytes());
        body.extend_from_slice(&[0, 0, 0, text.len() as u8 + 1, 0, 0, 3]);
        body.extend_from_slice(text.as_bytes());
    }
    let mut out = b"ID3\x04\x00\x00".to_vec();
    out.extend_from_slice(&[0, 0, (body.len() >> 7) as u8, body.len() as u8 & 127]);
    out.extend_from_slice(&body);
    for _ in 0..20 {
        out.extend_from_slice(&[0xFF, 0xFB, 0x90, 0x00]);
        out.extend_from_slice(&[0u8; 413]);
    }
    out
}

const OPERA: &str = "Queen/A Night at the Opera";
const ELSEWHERE: &str = "Björk/Debut/01 Human Behaviour.mp3";

/// A computer with everything in its place, two people and what they did.
async fn computer(tag: &str) -> Hub {
    let hub = Hub::new(tag);
    hub.file(
        &format!("{OPERA}/01 Death.mp3"),
        &mp3("Queen", "A Night at the Opera", "Death"),
    );
    hub.file(
        &format!("{OPERA}/02 Lazing.mp3"),
        &mp3("Queen", "A Night at the Opera", "Lazing"),
    );
    hub.file(&format!("{OPERA}/cover.jpg"), b"\xFF\xD8\xFFopera");
    let typed = json!({ "01 Death.mp3": { "title": "Death on Two Legs", "source": "manual", "userEdited": ["title"] } });
    hub.file(
        &format!("{OPERA}/kord-trackinfo.json"),
        typed.to_string().as_bytes(),
    );
    hub.file(ELSEWHERE, &mp3("Björk", "Debut", "Human Behaviour"));
    hub.file("Björk/Debut/cover.jpg", b"\xFF\xD8\xFFdebut");
    let layout = json!({ "layout": "artist-album-tracks" });
    hub.file(".kord/library-layout.json", layout.to_string().as_bytes());
    hub.state.run_scan_mode(ScanMode::Full).await.unwrap();

    let anna = Account {
        id: "anna".into(),
        name: "Anna".into(),
    };
    let mut all = accounts::ensure_accounts(&hub.data).unwrap();
    all.push(anna);
    accounts::replace_accounts_registry(&hub.data, &all).unwrap();
    for who in ["default", "anna"] {
        let db = &hub.state.db;
        for rel in [format!("{OPERA}/01 Death.mp3"), ELSEWHERE.to_string()] {
            let id = db.track_id_by_rel(&rel).unwrap().unwrap();
            db.add_favorite(who, id).unwrap();
        }
        let list = db.create_playlist(who, "Mix").unwrap();
        let id = db
            .track_id_by_rel(&format!("{OPERA}/02 Lazing.mp3"))
            .unwrap()
            .unwrap();
        db.add_to_playlist(who, &list.id, id).unwrap();
        user_state::update_user_state(&hub.data, who, None, |s| {
            s.play_counts
                .insert(format!("{OPERA}/01 Death.mp3"), json!(7));
            s.play_counts.insert(ELSEWHERE.into(), json!(2));
        })
        .unwrap();
    }
    hub
}

/// The backup of `hub`, whose music is then nowhere to be found.
fn leave(hub: &Hub) -> Vec<u8> {
    let (zip, _) = build_backup_zip(&hub.state).unwrap();
    std::fs::rename(&hub.root, hub.base.join("gone")).unwrap();
    zip
}

async fn restore(hub: &Hub, zip: Vec<u8>) -> Value {
    serde_json::to_value(restore_backup_zip(&hub.state, zip).await.unwrap()).unwrap()
}

fn favorites(hub: &Hub, who: &str) -> Vec<String> {
    let mut list = hub.state.db.export_favorite_rel_paths(who).unwrap();
    list.sort();
    list
}

fn mix(hub: &Hub, who: &str) -> Vec<String> {
    let lists = hub.state.db.export_playlists_backup(who).unwrap();
    assert_eq!(lists.len(), 1, "{who}");
    lists[0].tracks.iter().map(|t| t.rel_path.clone()).collect()
}

fn plays(hub: &Hub, who: &str) -> Value {
    json!(user_state::load_user_state(&hub.data, who).play_counts)
}

fn title(hub: &Hub, rel: &str) -> String {
    let id = hub.state.db.track_id_by_rel(rel).unwrap().unwrap();
    hub.state.db.get_track(id).unwrap().unwrap().title
}

fn saved_root(hub: &Hub) -> String {
    let raw = std::fs::read_to_string(hub.data.join("settings.json")).unwrap();
    let saved: Value = serde_json::from_str(&raw).unwrap();
    saved["music_root"].as_str().unwrap().to_string()
}

fn here(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Another computer: its folder stays, and the songs are one level further down.
#[tokio::test]
async fn on_another_computer_its_own_music_folder_stays() {
    let old = computer("else-old").await;
    let zip = leave(&old);
    let new = Hub::new("else-new");
    for song in ["01 Death.mp3", "02 Lazing.mp3"] {
        let from = old.base.join("gone").join(OPERA).join(song);
        new.file(
            &format!("Vinyl/{OPERA}/{song}"),
            &std::fs::read(from).unwrap(),
        );
    }

    let report = restore(&new, zip).await;

    assert_eq!(report["music_root"], here(&new.root), "{report}");
    assert_eq!(report["music_root_kept"], true);
    assert_eq!(saved_root(&new), here(&new.root));
    assert_eq!(report["relocated_tracks"], 2, "{report}");
    assert_eq!(
        report.get("skipped_files"),
        None,
        "music may still come: {report}"
    );
    let there = |song: &str| format!("Vinyl/{OPERA}/{song}");
    for who in ["default", "anna"] {
        // The song that is not here waits under the name it had.
        assert_eq!(
            favorites(&new, who),
            [ELSEWHERE.to_string(), there("01 Death.mp3")],
            "{who}"
        );
        assert_eq!(mix(&new, who), [there("02 Lazing.mp3")], "{who}");
        let count = json!({ there("01 Death.mp3"): 7, ELSEWHERE: 2 });
        assert_eq!(plays(&new, who), count, "{who}");
    }
}

/// The same folder on both sides: nothing to say, nothing to look for.
#[tokio::test]
async fn at_home_nothing_changes() {
    let hub = computer("else-home").await;
    let (zip, _) = build_backup_zip(&hub.state).unwrap();
    let report = restore(&hub, zip).await;
    assert_eq!(report["music_root"], here(&hub.root));
    for absent in ["music_root_kept", "relocated_tracks", "skipped_files"] {
        assert_eq!(report.get(absent), None, "{absent}: {report}");
    }
}

/// From the computer to the phone, which has one of the albums among the downloads,
/// and back: the other person's data went along both ways.
#[tokio::test]
async fn to_the_phone_and_back() {
    let old = computer("else-phone-old").await;
    let zip = leave(&old);
    let gone = old.base.join("gone");
    let (phone, _) = Hub::lite("else-phone");
    for song in ["01 Death.mp3", "02 Lazing.mp3"] {
        let bytes = std::fs::read(gone.join(OPERA).join(song)).unwrap();
        phone.file(&format!("Download/{song}"), &bytes);
    }

    let report = restore(&phone, zip).await;

    assert_eq!(report["music_root"], here(&phone.root), "{report}");
    assert_eq!(report["relocated_tracks"], 2, "{report}");
    for who in ["default", "anna"] {
        let found = [ELSEWHERE.to_string(), "Download/01 Death.mp3".to_string()];
        assert_eq!(favorites(&phone, who), found, "{who}");
        assert_eq!(mix(&phone, who), ["Download/02 Lazing.mp3"], "{who}");
    }
    let keys = phone.state.db.album_keys().unwrap();
    let keys: Vec<&str> = keys.iter().map(|a| a.folder_key.as_str()).collect();
    assert_eq!(keys, [OPERA], "by tags, not as the computer had it");
    // Nothing was put there for the music that is not.
    assert!(!phone.root.join("Björk").exists() && !phone.root.join("Queen").exists());
    assert!(report["skipped_files"].as_u64().unwrap() >= 3, "{report}");

    // A play on the phone, then home.
    user_state::update_user_state(&phone.data, "default", None, |s| {
        s.play_counts
            .insert("Download/02 Lazing.mp3".into(), json!(1));
    })
    .unwrap();
    let zip = leave(&phone);
    std::fs::rename(&gone, &old.root).unwrap();
    let report = restore(&old, zip).await;
    assert_eq!(report["music_root"], here(&old.root), "{report}");
    assert_eq!(report["relocated_tracks"], 2, "{report}");
    for who in ["default", "anna"] {
        let at_home = [ELSEWHERE.to_string(), format!("{OPERA}/01 Death.mp3")];
        assert_eq!(favorites(&old, who), at_home, "{who}");
        assert_eq!(mix(&old, who), [format!("{OPERA}/02 Lazing.mp3")], "{who}");
    }
    let count = json!({
        format!("{OPERA}/01 Death.mp3"): 7, format!("{OPERA}/02 Lazing.mp3"): 1, ELSEWHERE: 2,
    });
    assert_eq!(plays(&old, "default"), count);
}

/// Only listening is allowed: people's data, and what was typed about the songs,
/// come back; nothing is written among the music.
#[cfg(unix)]
#[tokio::test]
async fn where_only_listening_is_allowed_the_rest_comes_back() {
    use std::os::unix::fs::PermissionsExt;
    let old = computer("else-listen-old").await;
    let zip = leave(&old);
    let (phone, _) = Hub::lite("else-listen");
    for song in ["01 Death.mp3", "02 Lazing.mp3"] {
        let from = old.base.join("gone").join(OPERA).join(song);
        phone.file(&format!("{OPERA}/{song}"), &std::fs::read(from).unwrap());
    }
    let mode = |mode: u32| {
        for dir in [OPERA, "Queen", ""] {
            let perms = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(phone.root.join(dir), perms).unwrap();
        }
    };
    mode(0o555);
    let report = restore(&phone, zip).await;
    mode(0o755);

    assert_eq!(report["restored"], true);
    assert_eq!(report["library_files"], 0, "{report}");
    assert!(report["skipped_files"].as_u64().unwrap() > 0, "{report}");
    assert_eq!(
        title(&phone, &format!("{OPERA}/01 Death.mp3")),
        "Death on Two Legs"
    );
    assert_eq!(mix(&phone, "default"), [format!("{OPERA}/02 Lazing.mp3")]);
    assert_eq!(phone.root.join(OPERA).read_dir().unwrap().count(), 2);
    let cache = phone.base.join("cache");
    let left: Vec<_> = cache
        .read_dir()
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// A hub that has no music folder of its own has nowhere to put it.
#[tokio::test]
async fn without_any_folder_it_is_refused() {
    let old = computer("else-none-old").await;
    let zip = leave(&old);
    let new = Hub::new("else-none");
    std::fs::remove_dir_all(&new.root).unwrap();
    let err = restore_backup_zip(&new.state, zip).await.unwrap_err();
    assert!(
        err.to_string().contains("not a directory on this machine"),
        "{err}"
    );
}
