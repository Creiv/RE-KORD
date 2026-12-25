//! A backup restored where the music is in other folders: another computer, a phone
//! with RE-KORD LITE, and back.

#[path = "http_support/mod.rs"]
mod support;

use rekord_core::accounts::{self, Account};
use rekord_core::backup::{build_backup_zip, restore_backup_zip};
use rekord_core::edition::Edition;
use rekord_core::scan::ScanMode;
use rekord_core::{prepare_hub_state, user_state, HubOptions};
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

/// The files of the phone changed names since its last scan: the one of the restore
/// finds out, and what the backup brings goes once to where the songs are now.
#[tokio::test]
async fn songs_that_changed_names_are_looked_for_once() {
    let old = computer("else-names-old").await;
    user_state::update_user_state(&old.data, "anna", None, |s| {
        s.play_counts
            .insert(format!("{OPERA}/02 Lazing.mp3"), json!(4));
    })
    .unwrap();
    let zip = leave(&old);
    let (phone, _) = Hub::lite("else-names");
    for song in ["01 Death.mp3", "02 Lazing.mp3"] {
        let bytes = std::fs::read(old.base.join("gone").join(OPERA).join(song)).unwrap();
        phone.file(&format!("Download/{song}"), &bytes);
    }
    let scan = phone.state.run_scan_mode(ScanMode::Incremental).await;
    assert_eq!(scan.unwrap().indexed_tracks, 2);
    let at = |name: &str| phone.root.join("Download").join(name);
    std::fs::rename(at("01 Death.mp3"), at("x")).unwrap();
    std::fs::rename(at("02 Lazing.mp3"), at("01 Death.mp3")).unwrap();
    std::fs::rename(at("x"), at("02 Lazing.mp3")).unwrap();

    let report = restore(&phone, zip).await;

    // The other has nothing left to be known by: its title was typed.
    assert_eq!(report["relocated_tracks"], 1, "{report}");
    let lazing = "Download/01 Death.mp3";
    assert_eq!(title(&phone, lazing), "Lazing");
    let count = json!({ lazing: 4, format!("{OPERA}/01 Death.mp3"): 7, ELSEWHERE: 2 });
    for when in ["restored", "after a scan"] {
        assert_eq!(mix(&phone, "anna"), [lazing], "{when}");
        assert_eq!(plays(&phone, "anna"), count, "{when}");
        let scan = phone.state.run_scan_mode(ScanMode::Incremental).await;
        assert_eq!(scan.unwrap().scanned_files, 2);
    }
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

/// Every phone has a `Music` folder, and every computer of the same person the same
/// home: a folder with the name of the backup's is not that folder.
#[tokio::test]
async fn a_folder_with_the_same_name_is_not_taken_for_the_one_of_the_backup() {
    let old = computer("else-name-old").await;
    let zip = leave(&old);
    std::fs::create_dir_all(&old.root).unwrap();
    std::fs::write(old.root.join("jingle.mp3"), mp3("", "", "Jingle")).unwrap();
    for lite in [true, false] {
        let new = if lite {
            Hub::lite("else-name-lite").0
        } else {
            Hub::new("else-name-full")
        };
        for song in ["01 Death.mp3", "02 Lazing.mp3"] {
            let from = old.base.join("gone").join(OPERA).join(song);
            let to = format!("Vinyl/{OPERA}/{song}");
            new.file(&to, &std::fs::read(from).unwrap());
        }
        new.state.run_scan_mode(ScanMode::Full).await.unwrap();

        let report = restore(&new, zip.clone()).await;

        assert_eq!(report["music_root"], here(&new.root), "{report}");
        assert_eq!(report["music_root_kept"], true, "{report}");
        assert_eq!(saved_root(&new), here(&new.root));
        assert_eq!(report["scanned_tracks"], 2, "{report}");
        let there = format!("Vinyl/{OPERA}/01 Death.mp3");
        let found = [ELSEWHERE.to_string(), there];
        assert_eq!(favorites(&new, "default"), found, "lite: {lite}");
    }
}

/// The app installed again on the same phone: its first page proposed `Music`, the
/// backup knows where the songs are.
#[tokio::test]
async fn the_folder_that_has_the_songs_of_the_backup_is_the_right_one() {
    let old = Hub::new("else-again-old");
    // Right in the folder of the artist: its path in the library is not the one on disk.
    old.file("Queen/Seaside.mp3", &mp3("Queen", "", "Seaside"));
    old.state.run_scan_mode(ScanMode::Full).await.unwrap();
    let db = &old.state.db;
    let id = db.track_id_by_rel("Queen/Tracks/Seaside.mp3").unwrap();
    db.add_favorite("default", id.unwrap()).unwrap();
    let (zip, _) = build_backup_zip(&old.state).unwrap();
    let (new, _) = Hub::lite("else-again");
    new.file("jingle.mp3", &mp3("Low", "", "Jingle"));
    new.state.run_scan_mode(ScanMode::Full).await.unwrap();

    let report = restore(&new, zip).await;

    assert_eq!(report["music_root"], here(&old.root), "{report}");
    assert_eq!(report.get("music_root_kept"), None, "{report}");
}

/// Two phones, the same folder by name, the songs in other places inside it.
#[tokio::test]
async fn between_two_phones_the_songs_are_looked_for_in_the_same_folder_too() {
    let (old, _) = Hub::lite("else-phones");
    let song = mp3("Low", "Trust", "Canada");
    old.file("Trust/01.mp3", &song);
    old.state.run_scan_mode(ScanMode::Full).await.unwrap();
    let id = old.state.db.track_id_by_rel("Trust/01.mp3").unwrap();
    old.state.db.add_favorite("default", id.unwrap()).unwrap();
    let zip = leave(&old);
    old.file("Low/Canada.mp3", &song);
    let opts = HubOptions {
        bind: "127.0.0.1:0".parse().unwrap(),
        data_dir: old.base.join("other"),
        edition: Edition::Lite,
        ..Default::default()
    };
    let new = prepare_hub_state(&opts, Some(&old.root), None).unwrap();
    let report = restore_backup_zip(&new, zip).await.unwrap();
    assert_eq!((report.favorites, report.relocated_tracks), (1, 1));
    let found = new.db.export_favorite_rel_paths("default").unwrap();
    assert_eq!(found, ["Low/Canada.mp3"]);
    assert!(!report.music_root_kept);
}

/// Nobody did anything with any song: nothing says whose folder that is. A phone has
/// just been told where its music is; a hub gets back the folder it had.
#[tokio::test]
async fn with_no_song_to_look_for_a_phone_keeps_its_folder() {
    let old = Hub::new("else-none-named-old");
    old.file("Abba/Gold/SOS.mp3", &mp3("Abba", "Gold", "SOS"));
    old.state.run_scan_mode(ScanMode::Full).await.unwrap();
    let (zip, _) = build_backup_zip(&old.state).unwrap();
    let (phone, _) = Hub::lite("else-none-named");
    // Still empty: better the folder with music in it.
    let report = restore(&phone, zip.clone()).await;
    assert_eq!(report["music_root"], here(&old.root), "{report}");

    let (phone, _) = Hub::lite("else-none-named-2");
    phone.file("Download/a.mp3", &mp3("Low", "Trust", "Canada"));
    phone.state.run_scan_mode(ScanMode::Full).await.unwrap();
    let report = restore(&phone, zip.clone()).await;
    assert_eq!(report["music_root"], here(&phone.root), "{report}");

    let full = Hub::new("else-none-named-full");
    full.file("Low/Trust/a.mp3", &mp3("Low", "Trust", "Canada"));
    full.state.run_scan_mode(ScanMode::Full).await.unwrap();
    let report = restore(&full, zip).await;
    assert_eq!(report["music_root"], here(&old.root), "{report}");
}

/// The card with the music is out: a restore must not go and live in another folder.
#[tokio::test]
async fn with_the_music_of_the_phone_out_of_reach_nothing_is_restored() {
    let old = computer("else-out-old").await;
    let zip = leave(&old);
    std::fs::create_dir_all(&old.root).unwrap();
    let (phone, _) = Hub::lite("else-out");
    phone.file("Download/a.mp3", &mp3("Low", "Trust", "Canada"));
    phone.state.run_scan_mode(ScanMode::Full).await.unwrap();
    std::fs::rename(&phone.root, phone.base.join("card")).unwrap();
    let err = restore_backup_zip(&phone.state, zip).await.unwrap_err();
    assert!(err.to_string().contains(&here(&phone.root)), "{err}");
    assert_eq!(phone.state.db.count_tracks().unwrap(), 1);
}

const HITS: &str = "Compilations/Hits 99";

/// On a computer a compilation is in a folder that is nobody's name; the phone files
/// its songs under who sings them. There and back.
#[tokio::test]
async fn the_songs_of_a_compilation_are_found() {
    let old = Hub::new("else-hits-old");
    for n in 1..=4 {
        let song = mp3(&format!("Singer {n}"), "Hits 99", &format!("Hit {n}"));
        old.file(&format!("{HITS}/0{n} - Hit {n}.mp3"), &song);
        old.file(
            &format!("Compilations/Hits 98/0{n} - Other {n}.mp3"),
            &mp3(&format!("Singer {n}"), "Hits 98", &format!("Other {n}")),
        );
    }
    old.state.run_scan_mode(ScanMode::Full).await.unwrap();
    let like = |hub: &Hub, dir: &str| {
        for n in 1..=4 {
            let rel = format!("{dir}/0{n} - Hit {n}.mp3");
            let id = hub.state.db.track_id_by_rel(&rel).unwrap().unwrap();
            hub.state.db.add_favorite("default", id).unwrap();
        }
    };
    let all = |dir: &str| [1, 2, 3, 4].map(|n| format!("{dir}/0{n} - Hit {n}.mp3"));
    like(&old, HITS);
    let zip = leave(&old);
    for dir in ["Music/Hits 99", "Download"] {
        let (phone, _) = Hub::lite("else-hits");
        for n in 1..=4 {
            let file = format!("0{n} - Hit {n}.mp3");
            let from = old.base.join("gone").join(HITS).join(&file);
            phone.file(&format!("{dir}/{file}"), &std::fs::read(from).unwrap());
        }
        let report = restore(&phone, zip.clone()).await;
        assert_eq!(report["relocated_tracks"], 4, "{dir}: {report}");
        assert_eq!(favorites(&phone, "default"), all(dir));

        let back = leave(&phone);
        let home = Hub::new("else-hits-home");
        std::fs::remove_dir_all(&home.root).unwrap();
        let copy = |from: &str| {
            for n in 1..=4 {
                let rel = format!("{HITS}/0{n} - Hit {n}.mp3");
                home.file(
                    &rel,
                    &std::fs::read(old.base.join(from).join(&rel)).unwrap(),
                );
            }
        };
        copy("gone");
        let report = restore(&home, back).await;
        assert_eq!(report["relocated_tracks"], 4, "{dir}: {report}");
        assert_eq!(favorites(&home, "default"), all(HITS));
    }
}

/// What a phone has no switch for would stay off for good.
#[tokio::test]
async fn a_phone_keeps_its_own_way_of_reading_the_library() {
    let old = computer("else-switch-old").await;
    let path = old.data.join("settings.json");
    let mut settings: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    settings["watch_library"] = json!(false);
    settings["embedded_metadata"] = json!({ "enabled": false });
    settings["podcasts"] = json!({ "enabled": true });
    std::fs::write(&path, settings.to_string()).unwrap();
    let zip = leave(&old);

    // As at the next start.
    let started = |hub: &Hub, edition: Edition| {
        let opts = HubOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            data_dir: hub.data.clone(),
            edition,
            ..Default::default()
        };
        let state = prepare_hub_state(&opts, None, None).unwrap();
        let cfg = state.config.lock().unwrap();
        (
            cfg.watch_library,
            cfg.embedded.enabled,
            cfg.podcasts.enabled,
        )
    };
    let (phone, _) = Hub::lite("else-switch");
    restore(&phone, zip).await;
    // Podcasts have their switch.
    assert_eq!(started(&phone, Edition::Lite), (true, true, true));

    // The computer they come from gets them back.
    let hub = Hub::new("else-switch-full");
    restore(&hub, leave(&phone)).await;
    assert_eq!(started(&hub, Edition::Full), (false, false, true));
}
