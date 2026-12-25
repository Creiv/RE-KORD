//! Restore of next v3 and legacy v2 backup ZIPs.

use super::*;
use crate::metadata::sidecar;
use crate::moves::{ChosenSong, MovedFiles, Place};
use crate::relocate::{Compared, Relocated};
use crate::selection::LibrarySelection;
use crate::sync::LockRecover;
use serde_json::Map;
use std::collections::{BTreeSet, HashMap};

#[derive(Default)]
struct AccountRestoreBundle {
    favorites: Vec<String>,
    playlists: Vec<PlaylistBackup>,
    selection: Option<selection::LibrarySelection>,
    user_state: Option<UserStateV1>,
    /// Albums left out of the shuffle, by key: the state has the numbers they had in
    /// the catalog of the backup. `None`: an old one, that does not say.
    excluded_albums: Option<Vec<String>>,
    theme_bg: Option<PathBuf>,
}

pub(super) fn account_name_key(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .trim()
        .to_ascii_lowercase()
}

/// Map backup account ids onto existing hub ids when the display name matches
/// (case-insensitive). Same-id always wins; `default` always stays `default`.
/// Returns `(registry with target ids + backup names, backup_id → target_id)`.
pub(super) fn resolve_restore_account_targets(
    backup_registry: &[Account],
    existing_hub: &[Account],
) -> (Vec<Account>, BTreeMap<String, String>) {
    let hub_ids: std::collections::HashSet<&str> =
        existing_hub.iter().map(|a| a.id.as_str()).collect();
    let mut id_map = BTreeMap::new();
    let mut used_targets = std::collections::HashSet::new();
    let mut final_reg = Vec::new();

    for bak in backup_registry {
        let mut target = if bak.id == DEFAULT_ACCOUNT_ID {
            DEFAULT_ACCOUNT_ID.to_string()
        } else if hub_ids.contains(bak.id.as_str()) {
            bak.id.clone()
        } else {
            let key = account_name_key(&bak.name);
            existing_hub
                .iter()
                .find(|h| {
                    h.id != DEFAULT_ACCOUNT_ID
                        && !used_targets.contains(h.id.as_str())
                        && !backup_registry.iter().any(|b| b.id == h.id)
                        && account_name_key(&h.name) == key
                })
                .map(|h| h.id.clone())
                .unwrap_or_else(|| bak.id.clone())
        };
        if used_targets.contains(target.as_str()) {
            target = bak.id.clone();
        }
        if used_targets.contains(target.as_str()) {
            // Extremely unlikely: bak.id already claimed — keep first mapping only.
            continue;
        }
        used_targets.insert(target.clone());
        id_map.insert(bak.id.clone(), target.clone());
        final_reg.push(Account {
            id: target,
            name: bak.name.clone(),
        });
    }

    (final_reg, id_map)
}

fn remap_account_bundles(
    per_account: BTreeMap<String, AccountRestoreBundle>,
    id_map: &BTreeMap<String, String>,
) -> BTreeMap<String, AccountRestoreBundle> {
    let mut remapped = BTreeMap::new();
    for (bak_id, bundle) in per_account {
        let target = id_map
            .get(&bak_id)
            .cloned()
            .unwrap_or_else(|| bak_id.clone());
        merge_account_bundle(&mut remapped, &target, bundle);
    }
    remapped
}

fn merge_account_bundle(
    map: &mut BTreeMap<String, AccountRestoreBundle>,
    acc_id: &str,
    mut patch: AccountRestoreBundle,
) {
    let entry = map.entry(acc_id.to_string()).or_default();
    if !patch.favorites.is_empty() {
        entry.favorites = patch.favorites;
    }
    if !patch.playlists.is_empty() {
        entry.playlists = patch.playlists;
    }
    if patch.selection.is_some() {
        entry.selection = patch.selection.take();
    }
    if patch.user_state.is_some() {
        entry.user_state = patch.user_state.take();
    }
    if patch.excluded_albums.is_some() {
        entry.excluded_albums = patch.excluded_albums.take();
    }
    if patch.theme_bg.is_some() {
        entry.theme_bg = patch.theme_bg.take();
    }
}

fn ingest_legacy_info_dir(
    map: &mut BTreeMap<String, AccountRestoreBundle>,
    acc_id: &str,
    info_dir: &Path,
) {
    let mut bundle = AccountRestoreBundle::default();
    let us_path = info_dir.join("user-state.json");
    let us_v1 = info_dir.join("user-state.v1.json");
    let raw = if us_path.is_file() {
        fs::read_to_string(&us_path).ok()
    } else if us_v1.is_file() {
        fs::read_to_string(&us_v1).ok()
    } else {
        None
    };
    if let Some(raw) = raw {
        if let Ok((fav, pls)) = playlists_from_legacy_user_state(&raw) {
            bundle.favorites = fav;
            bundle.playlists = pls;
        }
        if let Ok(ustate) = user_state::user_state_from_legacy_json(&raw) {
            bundle.user_state = Some(ustate);
        }
    }
    let sel_path = info_dir.join("library-selection.json");
    if sel_path.is_file() {
        if let Ok(raw) = fs::read_to_string(&sel_path) {
            bundle.selection = serde_json::from_str(&raw).ok();
        }
    }
    for name in [
        "theme-bg.jpg",
        "theme-bg.jpeg",
        "theme-bg.png",
        "theme-bg.webp",
        "theme-bg.gif",
    ] {
        let p = info_dir.join(name);
        if p.is_file() {
            bundle.theme_bg = Some(p);
            break;
        }
    }
    merge_account_bundle(map, acc_id, bundle);
}

pub(super) fn collect_manifest_accounts(manifest_raw: &str) -> Vec<Account> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(manifest_raw) else {
        return Vec::new();
    };
    accounts::accounts_from_json_value(&v)
}

/// Which access key a restored hub is left with, when it is worth telling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyOutcome {
    /// This hub has its own key: the backup had none, or another one.
    Kept,
    /// This hub was open and the backup was not: its key is asked for from now on.
    Restored,
}

impl KeyOutcome {
    fn as_str(self) -> &'static str {
        match self {
            KeyOutcome::Kept => "kept",
            KeyOutcome::Restored => "restored",
        }
    }
}

/// What of this machine's own settings did not follow the backup.
#[derive(Debug, Default)]
struct RestoredSettings {
    remote_admin_ignored: bool,
    access_key: Option<KeyOutcome>,
    /// The tags count more, or less, than they did here.
    read_again: bool,
}

impl RestoredSettings {
    fn log(&self, data_dir: &Path) {
        use crate::diagnostics::{log_activity, ActivityEvent};
        if self.remote_admin_ignored {
            log_activity(
                data_dir,
                ActivityEvent::new(
                    "restore",
                    "remoteAdminIgnored",
                    "allow_remote_admin del backup ignorato (resta disattivato)",
                ),
            );
        }
        match self.access_key {
            Some(KeyOutcome::Kept) => log_activity(
                data_dir,
                ActivityEvent::new(
                    "restore",
                    "accessKeyKept",
                    "chiave di accesso di questo hub mantenuta (il backup non l'aveva o ne aveva un'altra)",
                ),
            ),
            Some(KeyOutcome::Restored) => log_activity(
                data_dir,
                ActivityEvent::new(
                    "restore",
                    "accessKeyRestored",
                    "l'hub ora chiede la chiave di accesso del backup",
                ),
            ),
            None => {}
        }
    }
}

/// Put the backup's `settings.json` in place of this hub's, except for what
/// belongs to this machine: remote admin stays as it is here (it can be turned on
/// only from the hub machine) and the access key set here stays set. A hub without
/// a key takes the backup's, at once: a backup of a protected hub must not come
/// back as an open one. The hub of RE-KORD LITE is never open and its key is on no
/// disk: neither key is written.
fn restore_settings(state: &AppState, raw: &str) -> Result<RestoredSettings> {
    use crate::access_key::{AccessGate, KeySource};
    let Some(mut settings) = legacy_config::sanitize_restored_settings(raw) else {
        // Written as it is, it would be read back as an empty file: key, music
        // folder and everything else gone.
        warn!("restore: the settings in the backup cannot be read; keeping this hub's");
        return Ok(RestoredSettings::default());
    };
    let digest_ok = |hex: &String| AccessGate::from_digest_hex(hex).is_ok();
    let fixed = state.access_key.is_fixed();
    let session = state.access_key.source() == Some(KeySource::Session);
    let mut cfg = state.config.lock_or_recover();
    // The key in use first: the file could have been damaged since.
    let mine = match state.access_key.current() {
        Some(gate) if !fixed => Some(gate.digest_hex()),
        _ => cfg.read_access_key_digest().filter(digest_ok),
    };
    let theirs = settings.access_key_digest.take().filter(digest_ok);
    let outcome = match (&mine, &theirs) {
        // The key given at start-up decides here: nothing changes for anyone.
        _ if fixed => None,
        (Some(m), Some(t)) if m.eq_ignore_ascii_case(t) => None,
        (Some(_), _) => Some(KeyOutcome::Kept),
        (None, Some(_)) => Some(KeyOutcome::Restored),
        (None, None) => None,
    };
    if fixed && !session && mine.is_none() && theirs.is_some() {
        info!(
            "restore: the backup's access key is saved; REKORD_ACCESS_KEY decides while it is set"
        );
    }
    let digest = mine.or(theirs).filter(|_| !session);
    let remote_admin = cfg.saved_allow_remote_admin();
    let body = settings.to_json(digest.as_deref(), remote_admin)?;

    let dest = cfg.settings_path();
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    if dest.is_file() {
        let bak = dest.with_extension(format!(
            "json.pre-restore.{}",
            chrono::Utc::now().timestamp()
        ));
        let _ = fs::copy(&dest, &bak);
    }
    // Atomic replace: this file holds the access key.
    let tmp = dest.with_extension("json.tmp");
    fs::write(&tmp, body)?;
    fs::rename(&tmp, &dest)?;
    // Sleep prevention, the podcast module and the library follow the restored
    // settings at once: the scan of this restore already reads the tags as they say.
    cfg.reload_power_settings();
    state.power.configure(cfg.power);
    cfg.reload_podcast_settings();
    let read_as = |tags: crate::embedded::EmbeddedSettings| (tags.enabled, tags.priority);
    let before = read_as(cfg.embedded);
    if !state.edition.is_lite() {
        cfg.reload_library_settings();
        state.db.set_prefer_embedded(cfg.embedded.prefers_tags());
    }
    let read_again = read_as(cfg.embedded) != before;
    drop(cfg);

    match outcome {
        Some(KeyOutcome::Kept) => {
            warn!("restore: this hub's access key is kept (the backup has none, or another one)")
        }
        Some(KeyOutcome::Restored) => {
            warn!("restore: the hub had no access key; from now on it asks for the backup's");
            if let Some(hex) = digest.as_deref() {
                let gate = AccessGate::from_digest_hex(hex)?;
                state.access_key.set(gate, KeySource::Settings);
            }
        }
        None => {}
    }
    let remote_admin_ignored = settings.had_remote_admin && !remote_admin;
    if remote_admin_ignored {
        warn!("restore: backup had allow_remote_admin=true; it stays off on this machine");
    }
    Ok(RestoredSettings {
        remote_admin_ignored,
        access_key: outcome,
        read_again,
    })
}

/// The folder of the backup when it is on this machine, else the one this hub
/// already has: another computer, a phone. When there are both, `mine_rather`
/// than the other decides. With `locked` (`REKORD_MUSIC_ROOT`) nobody else does.
fn choose_music_root(
    locked: Option<PathBuf>,
    theirs: Option<PathBuf>,
    mine: Option<PathBuf>,
    mine_rather: impl FnOnce(&Path) -> Result<bool>,
) -> Result<PathBuf> {
    let wanted = match (locked, theirs, mine) {
        (Some(locked), ..) => locked,
        (None, Some(theirs), Some(mine)) if theirs != mine => {
            let mine_it_is = if theirs.is_dir() {
                mine_rather(&theirs)?
            } else {
                mine.is_dir()
            };
            if mine_it_is {
                mine
            } else {
                theirs
            }
        }
        (None, Some(root), _) | (None, None, Some(root)) => root,
        (None, None, None) => bail!("backup has no music_root / libraryRoot"),
    };
    if !wanted.is_dir() {
        bail!(
            "music root is not a directory on this machine: {}",
            wanted.display()
        );
    }
    Ok(wanted)
}

/// The backup's folder and this hub's are both here: is the music of the backup in
/// this hub's? Every phone has a `Music` folder, and the computers of one person the
/// same home: the name says nothing, the songs of the backup do.
fn songs_are_rather_here(state: &AppState, songs: &[SongName], theirs: &Path) -> Result<bool> {
    let there = songs.iter().filter(|s| has_song(theirs, &s.rel_path));
    let (there, here) = (
        there.count(),
        crate::relocate::count_here(&state.db, songs)?,
    );
    // They do not tell: a hub goes back to the folder it had, a phone stays where it
    // was just told that its music is.
    let undecided = || Ok(state.edition.is_lite() && state.db.count_tracks()? > 0);
    match here.cmp(&there) {
        std::cmp::Ordering::Equal => undecided(),
        more => Ok(more.is_gt()),
    }
}

/// Is the song in this music folder? The level of the loose ones is not on disk:
/// `Artist/Tracks/x.mp3` is `Artist/x.mp3`, or `x.mp3`.
fn has_song(root: &Path, rel: &str) -> bool {
    let is_there = |rel: &str| safe_join(root, rel).is_ok_and(|file| file.is_file());
    is_there(rel)
        || match rel.split('/').collect::<Vec<_>>()[..] {
            [artist, crate::layout::LOOSE_ALBUM_FOLDER, file] => {
                is_there(&format!("{artist}/{file}")) || is_there(file)
            }
            _ => false,
        }
}

/// The restore's own scan may have found the files of this library under other names.
fn follow_in_bundles(db: &Db, accounts: &mut BTreeMap<String, AccountRestoreBundle>) -> Result<()> {
    let places = db.track_places()?;
    let catalog = crate::moves::Catalog::new(&places);
    for (id, bundle) in accounts {
        let rounds = crate::moves::rounds_to_follow(db, id);
        if rounds.is_empty() {
            continue;
        }
        let now = crate::moves::paths_now(&rounds);
        bundle.move_lists(|rel| now.get(rel).map(|now| now.map(str::to_string)));
        if let Some(sel) = &mut bundle.selection {
            crate::moves::follow_in_selection(sel, &rounds, &catalog);
        }
        if let Some(ustate) = &mut bundle.user_state {
            crate::moves::follow_in_state(ustate, &rounds);
        }
    }
    Ok(())
}

impl AccountRestoreBundle {
    /// Favorites and playlists. `now`: the new path; `Some(None)`, it goes away.
    fn move_lists(&mut self, now: impl Fn(&str) -> Option<Option<String>>) {
        let follow = |rel: &mut String| match now(rel) {
            Some(Some(now)) => {
                *rel = now;
                true
            }
            Some(None) => false,
            None => true,
        };
        self.favorites.retain_mut(follow);
        for playlist in &mut self.playlists {
            playlist.tracks.retain_mut(|t| follow(&mut t.rel_path));
        }
    }

    /// All but the selection. `lost`: these go away.
    fn rename(&mut self, tracks: &HashMap<String, String>, lost: &[String]) {
        let gone: HashSet<&str> = lost.iter().map(String::as_str).collect();
        self.move_lists(|rel| match tracks.get(rel) {
            Some(new) => Some(Some(new.clone())),
            None => gone.contains(rel).then_some(None),
        });
        if let Some(ustate) = &mut self.user_state {
            crate::moves::move_in_state(ustate, &crate::moves::Paths::elsewhere(tracks, lost));
        }
    }

    /// Every song the account speaks of.
    fn paths(&self) -> impl Iterator<Item = &str> {
        let lists = self.playlists.iter().flat_map(|p| &p.tracks);
        let selected = self.selection.iter().flat_map(|s| &s.tracks);
        let states = self.user_state.iter();
        self.favorites
            .iter()
            .chain(lists.map(|t| &t.rel_path))
            .chain(selected)
            .map(String::as_str)
            .chain(states.flat_map(crate::relocate::paths_in_state))
    }
}

/// Out of the way meanwhile: the names of here go round without them.
const ASIDE: &str = "\u{1}/";

/// What an account chose in the library of the backup, by the songs it could see there.
struct Chosen {
    /// What it may see.
    selection: Option<LibrarySelection>,
    /// The albums it left out of the shuffle.
    excluded: Option<LibrarySelection>,
    rounds: Vec<MovedFiles>,
}

impl Chosen {
    fn take(db: &Db, id: &str, bundle: &mut AccountRestoreBundle) -> Self {
        let excluded = bundle
            .excluded_albums
            .take()
            .map(|albums| LibrarySelection {
                albums,
                ..Default::default()
            });
        Self {
            selection: bundle.selection.take_if(|sel| !sel.include_all),
            excluded,
            rounds: crate::moves::rounds_to_follow(db, id),
        }
    }

    fn all(&self) -> impl Iterator<Item = &LibrarySelection> {
        self.selection.iter().chain(&self.excluded)
    }
}

/// The songs of the backup that are in an album or of an artist chosen in it.
fn songs_of<'s, 'a: 's>(
    sel: &'s LibrarySelection,
    songs: &'a [(&'a str, Place)],
) -> impl Iterator<Item = &'a (&'a str, Place)> + 's {
    let albums: HashSet<&str> = sel.albums.iter().map(String::as_str).collect();
    let artists: HashSet<&str> = sel.artists.iter().map(String::as_str).collect();
    songs.iter().filter(move |(_, place)| {
        albums.contains(place.album.as_str()) || artists.contains(place.artist.as_str())
    })
}

/// What the accounts of the backup say, by the paths of now. A song that was here
/// under that path follows what this hub saw move; any other is looked for by what
/// it is, even where its path is there and is another song. One that is not here
/// keeps the path it had. Returns how many were found elsewhere.
fn relink(
    db: &Db,
    songs: &[SongName],
    before: &Compared,
    accounts: &mut BTreeMap<String, AccountRestoreBundle>,
    other_folders: bool,
) -> Result<u32> {
    let not_ours =
        |rel: &str| before.is_theirs(rel) && (!before.is_ours(rel) || before.is_another(rel));
    let mut chosen: Vec<Chosen> = Vec::new();
    for (id, bundle) in accounts.iter_mut() {
        if before.knows_theirs() {
            chosen.push(Chosen::take(db, id, bundle));
        }
        let aside: HashMap<String, String> = bundle
            .paths()
            .filter(|rel| not_ours(rel))
            .map(|rel| (rel.to_string(), format!("{ASIDE}{rel}")))
            .collect();
        bundle.rename(&aside, &[]);
    }
    follow_in_bundles(db, accounts)?;

    let now = Compared::new(songs, db.song_names()?);
    let theirs: Vec<(&str, Place)> = songs
        .iter()
        .map(|song| (song.rel_path.as_str(), song.place()))
        .collect();
    let seen_to_move = db.moved_lately()?;
    let mut wanted: HashSet<&str> = HashSet::new();
    for bundle in accounts.values() {
        for rel in bundle.paths() {
            match rel.strip_prefix(ASIDE) {
                Some(rel) => wanted.insert(rel),
                None if now.is_ours(rel) => false,
                // An old backup does not say what it was: in the folder it comes
                // from, a path that is not here waits for its file.
                None => {
                    (other_folders || now.is_theirs(rel) || seen_to_move.contains_key(rel))
                        && wanted.insert(rel)
                }
            };
        }
        // Whoever chose an album has not said its songs, and neither has an old
        // backup: those that this hub saw leave it.
        if let Some(sel) = bundle.selection.as_ref().filter(|sel| !sel.include_all) {
            wanted.extend(seen_to_move.keys().map(String::as_str).filter(|rel| {
                let from = Place::by_path(rel);
                sel.albums.contains(&from.album) || sel.artists.contains(&from.artist)
            }));
        }
    }
    for sel in chosen.iter().flat_map(Chosen::all) {
        let single = sel.tracks.iter().map(String::as_str);
        wanted.extend(single.chain(songs_of(sel, &theirs).map(|(rel, _)| *rel)));
    }
    let found = Relocated::find(db, songs, wanted)?;
    for bundle in accounts.values_mut() {
        let mut tracks: HashMap<String, String> = HashMap::new();
        let mut lost: Vec<String> = Vec::new();
        for path in bundle.paths() {
            let new = match path.strip_prefix(ASIDE) {
                Some(rel) => match found.get(rel) {
                    Some(new) => new,
                    None if now.is_another(rel) => {
                        lost.push(path.to_string());
                        continue;
                    }
                    None => rel,
                },
                None if now.is_ours(path) => continue,
                None => match found.get(path) {
                    Some(new) => new,
                    None => continue,
                },
            };
            tracks.insert(path.to_string(), new.to_string());
        }
        bundle.rename(&tracks, &lost);
        let mut seen = HashSet::new();
        bundle.favorites.retain(|rel| seen.insert(rel.clone()));
        if let Some(sel) = bundle.selection.as_mut().filter(|sel| !sel.include_all) {
            found.in_selection(sel);
        }
    }

    let places = db.track_places()?;
    let catalog = crate::moves::Catalog::new(&places);
    for (bundle, chosen) in accounts.values_mut().zip(chosen) {
        let moved = crate::moves::paths_now(&chosen.rounds);
        let here = |rel: &str| -> Option<String> {
            let seen = moved.get(rel).filter(|_| !not_ours(rel));
            if let Some(new) = seen {
                return new.map(str::to_string);
            }
            let as_it_was = now.is_ours(rel) && !now.is_another(rel);
            as_it_was
                .then_some(rel)
                .or(found.get(rel).map(String::as_str))
                .map(str::to_string)
        };
        let again = |mut sel: LibrarySelection| {
            let songs: Vec<ChosenSong<'_>> = songs_of(&sel, &theirs)
                .map(|(rel, from)| ChosenSong {
                    rel,
                    from,
                    here: here(rel),
                })
                .collect();
            let single = sel.tracks.iter().filter_map(|rel| match here(rel) {
                None if now.is_another(rel) => None,
                None => Some(rel.clone()),
                new => new,
            });
            let mut seen = HashSet::new();
            sel.tracks = single.filter(|rel| seen.insert(rel.clone())).collect();
            crate::moves::choose_again(&mut sel, &songs, &catalog, |missing, ours, left| {
                now.may_be_part_of(missing, ours, left)
            });
            sel
        };
        if let Some(sel) = chosen.selection {
            bundle.selection = Some(again(sel));
        }
        if let (Some(sel), Some(state)) = (chosen.excluded, &mut bundle.user_state) {
            let sel = again(sel);
            // Some of an album whose others are here with songs of another one.
            let more = sel.tracks.into_iter();
            let more: Vec<String> = more
                .filter(|rel| !state.excluded_rel_paths.contains(rel))
                .collect();
            state.excluded_rel_paths.extend(more);
            bundle.excluded_albums = Some(sel.albums);
        }
    }
    Ok(found.count() as u32)
}

fn is_image(rel: &str) -> bool {
    let ext = rel.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "bmp"
    )
}

/// Where the files of a backup that belong next to the music go.
struct Unpack {
    db: Db,
    /// The catalog is of the songs of another music folder.
    other_root: bool,
    /// The catalog knows nothing of what is typed: the hub is being set up, and what is
    /// next to the music is all there is of it.
    set_up: bool,
    music_root: PathBuf,
    /// The music folder cannot be written (a phone that only gave access to
    /// listen): what the hub reads out of these files is unpacked here, and goes
    /// away with this value.
    aside: Option<PathBuf>,
    /// The backup comes from another folder.
    moved: bool,
    /// Only next to music that is here: a phone has a part of the library, and
    /// must not fill up with the covers of the rest.
    only_with_music: bool,
    /// The songs of the backup and those of here, before the scan.
    songs: Compared,
    /// Folders of the backup that are another album here.
    others: HashSet<String>,
    /// Details of songs and albums put next to the music, by path.
    details: BTreeSet<String>,
    written: u32,
    skipped: u32,
}

/// What a file next to the music is about.
#[derive(Clone, Copy, PartialEq)]
enum Details {
    Songs,
    Album,
}

impl Details {
    fn of(rel: &str) -> Option<Self> {
        if rel.starts_with(".kord/") {
            return None;
        }
        match rel.rsplit('/').next()? {
            sidecar::FILE_TRACK | sidecar::FILE_TRACK_WPP => Some(Self::Songs),
            sidecar::FILE_ALBUM | sidecar::FILE_ALBUM_WPP => Some(Self::Album),
            _ => None,
        }
    }
}

impl Unpack {
    fn new(
        state: &AppState,
        music_root: &Path,
        moved: bool,
        set_up: bool,
        songs: Compared,
    ) -> Result<Self> {
        let probe = music_root.join(format!(".write-test-{}.tmp", uuid::Uuid::new_v4().simple()));
        let writable = match File::create(&probe) {
            Ok(_) => {
                let _ = fs::remove_file(&probe);
                true
            }
            Err(e) => !crate::metadata::error::is_read_only(&e),
        };
        let aside = if writable {
            None
        } else {
            warn!("restore: the music folder cannot be written; nothing is put next to the music");
            let dir = state
                .scratch_dir()
                .join(format!("restore-{}", uuid::Uuid::new_v4().simple()));
            fs::create_dir_all(&dir)?;
            Some(dir)
        };
        Ok(Self {
            db: state.db.clone(),
            other_root: state.music_root_changed(),
            set_up,
            music_root: music_root.to_path_buf(),
            aside,
            moved,
            only_with_music: state.edition.is_lite(),
            others: songs.folders_of_others(),
            songs,
            details: BTreeSet::new(),
            written: 0,
            skipped: 0,
        })
    }

    /// The music folder, or what stands for it.
    fn root(&self) -> &Path {
        self.aside.as_deref().unwrap_or(&self.music_root)
    }

    fn wants(&self, rel: &str) -> bool {
        // How a library is laid out on a computer says nothing about a phone.
        let layout = rel.eq_ignore_ascii_case(".kord/library-layout.json");
        if layout && self.moved && self.only_with_music {
            return false;
        }
        if self.aside.is_some() && is_image(rel) {
            return false;
        }
        let there = |rel: &str| {
            let dir = rel.rsplit_once('/').map_or("", |(dir, _)| dir);
            self.music_root.join(dir).is_dir()
        };
        rel.starts_with(".kord/") || !self.only_with_music || there(rel)
    }

    /// Entry `name` as the file `rel` of the music folder.
    fn put(
        &mut self,
        archive: &mut ZipArchive<impl Read + Seek>,
        name: &str,
        rel: &str,
    ) -> Result<()> {
        if rel.is_empty() || name.ends_with('/') {
            return Ok(());
        }
        let dest = safe_join(self.root(), rel)?;
        if !self.wants(rel) {
            self.skipped += 1;
            return Ok(());
        }
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        let details = Details::of(rel);
        let folder = crate::moves::folder_of(rel);
        let of_the_album =
            details == Some(Details::Album) || (is_image(rel) && !rel.starts_with(".kord/"));
        if of_the_album && self.others.contains(crate::places::without_disc(folder)) {
            self.skipped += 1;
            return Ok(());
        }
        let says = match details {
            Some(_) => read_zip_string(archive, name)?
                .and_then(|raw| serde_json::from_str::<Map<String, Value>>(&raw).ok()),
            None => None,
        };
        match says {
            Some(says) => {
                let says = match details {
                    Some(Details::Album) => self.album_for_here(folder, says, dest.parent())?,
                    _ => self.rows_for_here(folder, says, dest.parent())?,
                };
                sidecar::write_atomic(&dest, &serde_json::to_vec_pretty(&says)?)?;
            }
            None => {
                let mut file = archive.by_name(name)?;
                let mut out = File::create(&dest)?;
                std::io::copy(&mut file, &mut out)?;
            }
        }
        if details.is_some() {
            self.details.insert(rel.to_string());
        }
        match self.aside {
            None => self.written += 1,
            Some(_) => self.skipped += 1,
        }
        Ok(())
    }
}

impl Unpack {
    /// The rows of the backup for the songs of a folder, without those of other
    /// songs than the ones here, and with what was typed here that it does not say.
    fn rows_for_here(
        &self,
        folder: &str,
        mut rows: Map<String, Value>,
        dir: Option<&Path>,
    ) -> Result<Map<String, Value>> {
        let path = |name: &str| self.songs.path_in(folder, name);
        rows.retain(|name, _| !self.songs.is_another(&path(name)));
        let theirs = rows.clone();
        let there = dir.map(|dir| sidecar::read_object(&sidecar::track_read_path(dir)));
        if let Some(Value::Object(there)) = there {
            // Written when the file had the name of before: the backup has it under the
            // one of now.
            let of_before = |name: &str, row: &Value| {
                theirs.iter().any(|(now, says)| {
                    now != name && same_typed(says, row) && {
                        let there = there.get(now);
                        !there.is_some_and(|there| same_typed(says, there))
                    }
                })
            };
            for (name, row) in there.clone() {
                let rel = path(&name);
                let not_theirs = !self.songs.is_theirs(&rel) || self.songs.is_another(&rel);
                if self.set_up {
                    // An old backup does not say its songs, and nobody has read these yet.
                    let is_here = dir.is_some_and(|dir| dir.join(&name).is_file());
                    if (is_here || self.songs.is_ours(&rel)) && !of_before(&name, &row) {
                        add_typed(rows.entry(name).or_insert_with(|| json!({})), row);
                    }
                } else if self.songs.knows_theirs() && not_theirs && self.songs.is_ours(&rel) {
                    rows.entry(name).or_insert(row);
                }
            }
        }
        if !self.set_up && !self.other_root {
            for (name, known) in self.db.curated_tracks_in(folder)? {
                let row = rows.remove(&name);
                let row = crate::moves::with_what_is_typed(row, &name, &known);
                rows.extend(row.map(|row| (name, row)));
            }
        }
        Ok(rows)
    }

    /// The same for the details of the album.
    fn album_for_here(
        &self,
        folder: &str,
        says: Map<String, Value>,
        dir: Option<&Path>,
    ) -> Result<Map<String, Value>> {
        let mut says = Value::Object(says);
        if self.set_up {
            if let Some(dir) = dir {
                let there = sidecar::read_object(&sidecar::album_read_path(dir));
                add_typed(&mut says, there);
            }
        } else if !self.other_root {
            let key = match self.db.grouped_by_tags() {
                true => self.db.album_alone_in(folder)?.unwrap_or_default(),
                false => folder.to_string(),
            };
            if let Some(known) = self.db.curated_album(&key)? {
                says = crate::moves::album_with_what_is_typed(says, &key, &known);
            }
        }
        match says {
            Value::Object(says) => Ok(says),
            _ => Ok(Map::new()),
        }
    }

    /// After the scan, which knows the songs that were not in the catalog before: the
    /// details of another song or album are not left to them. What was unpacked aside
    /// goes by the names of before, and has been read by those.
    fn look_again(&mut self, now: &Compared) -> Result<()> {
        let others = now.folders_of_others();
        let known = self.songs.our_folders();
        for rel in &self.details {
            let file = self.root().join(rel);
            let folder = crate::moves::folder_of(rel);
            let drop = |before: bool, another: bool| match self.aside {
                Some(_) => before || another,
                None => !before && another,
            };
            if Details::of(rel) == Some(Details::Album) {
                if drop(known.contains(folder), others.contains(folder)) && file.is_file() {
                    fs::remove_file(&file)?;
                }
                continue;
            }
            let Value::Object(mut rows) = sidecar::read_object(&file) else {
                continue;
            };
            let had = rows.len();
            rows.retain(|name, _| {
                let path = now.path_in(folder, name);
                !drop(self.songs.is_ours(&path), now.is_another(&path))
            });
            if rows.len() < had {
                sidecar::write_atomic(&file, &serde_json::to_vec_pretty(&rows)?)?;
            }
        }
        Ok(())
    }
}

/// Whether a person typed the same in the two, and something.
fn same_typed(a: &Value, b: &Value) -> bool {
    let typed = |row: &Value| -> Vec<(&str, Value)> {
        let fields = sidecar::FIELDS.iter().map(|(key, _)| *key);
        fields
            .filter(|key| sidecar::row_user_edited(row, key) || sidecar::row_emptied(row, key))
            .map(|key| (key, row.get(key).cloned().unwrap_or_default()))
            .collect()
    };
    let a = typed(a);
    !a.is_empty() && a == typed(b)
}

/// What a person typed or emptied in `there` that `row` does not say.
fn add_typed(row: &mut Value, there: Value) {
    let empty = row.as_object().is_none_or(Map::is_empty);
    if empty {
        *row = there;
        return;
    }
    for (key, _) in sidecar::FIELDS {
        let says = row.get(key).is_some_and(|value| !value.is_null());
        if says || sidecar::row_emptied(row, key) {
            continue;
        }
        let Some(row) = row.as_object_mut() else {
            return;
        };
        if sidecar::row_emptied(&there, key) {
            sidecar::mark_emptied(row, key);
        } else if sidecar::row_user_edited(&there, key) {
            // Before the value: a row without a list has all its own typed.
            sidecar::mark_user_edited(row, &[key]);
            row.insert(key.to_string(), there[key].clone());
        }
    }
}

impl Drop for Unpack {
    fn drop(&mut self) {
        if let Some(dir) = &self.aside {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

/// Podcast sources of the backup this hub does not have; returns how many.
fn restore_podcast_sources(state: &AppState, raw: &str) -> u32 {
    use crate::podcasts::store;
    // One by one: a kind only a newer hub knows does not cost the others.
    let sources: Vec<store::SourceBackup> = serde_json::from_str::<Vec<Value>>(raw)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .collect();
    match store::import(&state.db, &sources) {
        Ok(n) => n,
        Err(e) => {
            warn!(error = %e, "restore: podcast sources not written");
            0
        }
    }
}

/// Restore a backup held in memory (tests, small ones).
pub async fn restore_backup_zip(
    state: &AppState,
    zip_bytes: impl AsRef<[u8]>,
) -> Result<RestoreReport> {
    restore_backup(state, Cursor::new(zip_bytes.as_ref())).await
}

/// A scan of the whole library by who holds the `lease`, which comes back at its end:
/// nobody else scans even if the request is given up meanwhile.
async fn scan_held<L: Send + 'static>(
    state: &AppState,
    music_root: &Path,
    lease: L,
) -> Result<(L, scan::ScanReport)> {
    let (db, root) = (state.db.clone(), music_root.to_path_buf());
    let opts = scan::ScanOptions {
        embedded: state.embedded_options(),
        edition: state.edition,
        ..Default::default()
    };
    let scan = move || (lease, scan::scan_library_opts(&db, &root, opts));
    match tokio::task::spawn_blocking(scan).await {
        Ok((lease, report)) => Ok((lease, report?)),
        Err(e) => bail!("scan join error: {e}"),
    }
}

/// Restore a backup ZIP (next v3 or legacy v2), read from `zip` as it goes.
pub async fn restore_backup(state: &AppState, zip: impl Read + Seek) -> Result<RestoreReport> {
    // Held to the end. The files put back wake up the library watcher: its scan
    // would make the restore fail half way, or run on data not linked yet.
    let Some(lease) = state.try_scan_lease() else {
        bail!("scan already in progress — wait before restore");
    };

    let mut archive = ZipArchive::new(BufReader::new(zip)).context("open backup zip")?;

    let manifest_raw = read_zip_string(&mut archive, "config/manifest.json")?
        .context("missing config/manifest.json")?;
    let manifest_accounts = collect_manifest_accounts(&manifest_raw);
    let manifest: BackupManifest = serde_json::from_str(&manifest_raw).or_else(|_| {
        let v: serde_json::Value = serde_json::from_str(&manifest_raw)?;
        Ok::<_, anyhow::Error>(BackupManifest {
            kord_backup: v
                .get("kordBackup")
                .or_else(|| v.get("rekordBackup"))
                .and_then(|x| x.as_u64())
                .unwrap_or(0) as u32,
            created_at: v
                .get("createdAt")
                .or_else(|| v.get("created_at"))
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string(),
            library_root: v
                .get("libraryRoot")
                .or_else(|| v.get("library_root"))
                .and_then(|x| x.as_str())
                .map(|s| s.to_string()),
            kind: v
                .get("kind")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string()),
        })
    })?;

    if manifest.kord_backup != 2 && manifest.kord_backup != 3 {
        bail!(
            "unsupported backup version {} (need 2 or 3)",
            manifest.kord_backup
        );
    }

    // Whatever can refuse this backup is looked at first: a refused restore must
    // leave the hub as it was, settings included.
    let settings_raw = read_zip_string(&mut archive, "config/settings.json")?;
    // Legacy v2 machine config: library root fallback plus Discogs token,
    // Cloudflare login and cookies (only filled where this hub has none).
    let legacy_cfg = read_zip_string(&mut archive, "config/music-root.config.json")?
        .and_then(|raw| legacy_config::parse_legacy_config(&raw));
    // `REKORD_MUSIC_ROOT` decides here, whatever folder the backup came from: with
    // Docker it is the container's. The one saved on this hub stays as it is.
    let (locked_root, saved_root, own_root) = {
        let cfg = state.config.lock_or_recover();
        let locked = cfg.music_root_from_env.then(|| cfg.music_root.clone());
        (
            locked.flatten(),
            cfg.saved_music_root(),
            cfg.music_root.clone(),
        )
    };
    let theirs = settings_raw
        .as_deref()
        .and_then(|raw| {
            serde_json::from_str::<serde_json::Value>(raw)
                .ok()?
                .get("music_root")?
                .as_str()
                .map(PathBuf::from)
        })
        .or_else(|| legacy_cfg.as_ref().and_then(|c| c.music_root.clone()))
        .or_else(|| manifest.library_root.clone().map(PathBuf::from));
    // Older backups do not have it: then the paths alone must do.
    let songs = read_zip_string(&mut archive, SONGS_ENTRY)?
        .and_then(|raw| serde_json::from_str::<Vec<SongName>>(&raw).ok())
        .unwrap_or_default();
    let music_root = choose_music_root(locked_root.clone(), theirs.clone(), own_root, |theirs| {
        songs_are_rather_here(state, &songs, theirs)
    })?;
    let moved = theirs.as_ref().is_some_and(|theirs| *theirs != music_root);
    let kept = moved && locked_root.is_none();
    if kept {
        warn!(
            backup = %theirs.as_deref().unwrap_or(Path::new("")).display(),
            used = %music_root.display(),
            "restore: the music folder of the backup is not here, or not that one; this hub's stays"
        );
    }
    check_entries(&archive)?;

    let own_settings = match settings_raw.as_deref() {
        Some(raw) => restore_settings(state, raw)?,
        None => RestoredSettings::default(),
    };
    {
        let zip_token = read_zip_string(&mut archive, "config/discogs-token")?;
        let zip_remote = read_zip_string(&mut archive, "config/remote-access.json")?
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
            .and_then(|v| v.get("cloudflareLoggedIn").and_then(|x| x.as_bool()));
        let mut legacy = legacy_cfg.clone().unwrap_or_default();
        legacy.cloudflare_logged_in |= zip_remote == Some(true);
        let mut cfg = state.config.lock_or_recover();
        let imported =
            legacy_config::apply_legacy_config(&mut cfg, &legacy, None, zip_token.as_deref());
        if imported.discogs_token || imported.cloudflare_logged_in || imported.youtube_cookies {
            info!(
                discogs_token = imported.discogs_token,
                cloudflare_logged_in = imported.cloudflare_logged_in,
                youtube_cookies = imported.youtube_cookies,
                "restore: machine settings imported"
            );
        }
    }
    {
        let mut cfg = state.config.lock_or_recover();
        if locked_root.is_some() {
            cfg.write_saved_music_root(saved_root)?;
        } else {
            cfg.save_music_root(music_root.clone())?;
        }
    }

    if let Some(modules) = read_zip_string(&mut archive, "config/modules.manifest.toml")? {
        let dest = state.config.lock_or_recover().modules_manifest.clone();
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(dest, modules)?;
    }

    let data_dir = state.config.lock_or_recover().data_dir.clone();

    // Shared config extras (cookies / activity).
    if let Some(cookies) = read_zip_string(&mut archive, "config/youtube-cookies.txt")? {
        if !cookies.trim().is_empty() {
            let dest = state
                .config
                .lock_or_recover()
                .default_youtube_cookies_path();
            // Owner-only, atomic, and the cookies it replaces are wiped.
            if let Err(e) = crate::ytdlp_cookies::store_upload(&dest, cookies.as_bytes()) {
                tracing::warn!(error = %e, "restore: youtube cookies not written");
            }
            let mut cfg = state.config.lock_or_recover();
            if !cfg.youtube_cookies_from_env {
                cfg.youtube_cookies_path = Some(dest);
            }
        }
    }
    for act_name in ACTIVITY_ENTRIES {
        // A whole line at least; an empty log does not replace this hub's.
        if let Ok(mut log) = archive.by_name(act_name) {
            if log.size() > 2 {
                let _ = File::create(data_dir.join("activity.jsonl"))
                    .and_then(|mut out| std::io::copy(&mut log, &mut out));
                break;
            }
        }
    }
    // Only now: the backup's own log has just replaced this hub's.
    own_settings.log(&data_dir);

    // A hub that is being set up again, on a library that may have changed since the
    // backup: it has to know the songs there are before anything is compared with them.
    let was_empty = state.db.count_tracks()? == 0;
    let set_up = was_empty && !songs.is_empty();
    let lease = if set_up {
        info!(root = %music_root.display(), "restore: first look at the library");
        scan_held(state, &music_root, lease).await?.0
    } else {
        // The rows next to the music may still go by the names of before.
        if !state.music_root_changed() {
            crate::moves::follow_moves(&state.db, &data_dir, Some(&music_root));
        }
        lease
    };

    let before = Compared::new(&songs, state.db.song_names()?);
    let mut unpack = Unpack::new(state, &music_root, moved, was_empty, before)?;
    let zip_names = zip_names(&archive);
    // The files of the library, shared first.
    let shared = |name: &str| name.starts_with("libraries/shared/");
    let (first, then): (Vec<&String>, Vec<&String>) = zip_names
        .iter()
        .filter(|name| name.starts_with("libraries/"))
        .partition(|name| shared(name));
    for name in first.into_iter().chain(then) {
        if let Some((_, rel)) = name["libraries/".len()..].split_once('/') {
            unpack.put(&mut archive, name, rel)?;
        }
    }
    for prefix in ["kord-db/", "rekord-db/"] {
        for name in &zip_names {
            if let Some(rel) = name.strip_prefix(prefix).filter(|rel| !rel.is_empty()) {
                unpack.put(&mut archive, name, &format!(".kord/{rel}"))?;
            }
        }
    }
    let kord_dest = unpack.root().join(".kord");

    // Registry: config/accounts.json → global_info → manifest.accounts
    let mut registry: Vec<Account> = Vec::new();
    if let Some(acc_raw) = read_zip_string(&mut archive, "config/accounts.json")? {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&acc_raw) {
            registry = accounts::accounts_from_json_value(&v);
        }
    }
    if registry.is_empty() {
        let global = kord_dest.join("global_info").join("accounts.json");
        if global.is_file() {
            if let Ok(raw) = fs::read_to_string(&global) {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
                    registry = accounts::accounts_from_json_value(&v);
                }
            }
        }
    }
    if registry.is_empty() {
        registry = manifest_accounts;
    }

    let mut per_account: BTreeMap<String, AccountRestoreBundle> = BTreeMap::new();

    // Next v3 hub/accounts/{id}/…
    for name in &zip_names {
        let Some(rest) = name.strip_prefix("hub/accounts/") else {
            continue;
        };
        let Some((acc_id, file)) = rest.split_once('/') else {
            continue;
        };
        if acc_id.is_empty() {
            continue;
        }
        let mut patch = AccountRestoreBundle::default();
        match file {
            "favorites.json" => {
                if let Some(raw) = read_zip_string(&mut archive, name)? {
                    patch.favorites = serde_json::from_str(&raw).unwrap_or_default();
                }
            }
            "playlists.json" => {
                if let Some(raw) = read_zip_string(&mut archive, name)? {
                    patch.playlists = serde_json::from_str(&raw).unwrap_or_default();
                }
            }
            "library-selection.json" => {
                if let Some(raw) = read_zip_string(&mut archive, name)? {
                    patch.selection = serde_json::from_str(&raw).ok();
                }
            }
            EXCLUDED_ALBUMS_FILE => {
                if let Some(raw) = read_zip_string(&mut archive, name)? {
                    patch.excluded_albums = serde_json::from_str(&raw).ok();
                }
            }
            "user-state.json" => {
                if let Some(raw) = read_zip_string(&mut archive, name)? {
                    // Prefer next-shaped user-state; fall back to legacy converter.
                    if let Ok(ustate) = serde_json::from_str::<UserStateV1>(&raw) {
                        if ustate.version > 0
                            || !ustate.play_counts.is_empty()
                            || !ustate.settings.is_empty()
                        {
                            patch.user_state = Some(ustate);
                        } else if let Ok(ustate) = user_state::user_state_from_legacy_json(&raw) {
                            patch.user_state = Some(ustate);
                        }
                    } else if let Ok(ustate) = user_state::user_state_from_legacy_json(&raw) {
                        patch.user_state = Some(ustate);
                    }
                }
            }
            "theme-bg.jpg" | "theme-bg.jpeg" | "theme-bg.png" | "theme-bg.webp"
            | "theme-bg.gif" => {
                if let Ok(mut zf) = archive.by_name(name) {
                    // `acc_id` comes from the zip entry name: on Windows a
                    // `..\` in it would be a path separator, so build the dir
                    // through the sanitising helper.
                    let tmp = user_state::account_info_dir(&data_dir, acc_id)
                        .join(format!(".restore-{file}"));
                    if let Some(parent) = tmp.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    if let Ok(mut out) = File::create(&tmp) {
                        if std::io::copy(&mut zf, &mut out).is_ok() {
                            patch.theme_bg = Some(tmp);
                        }
                    }
                }
            }
            _ => {}
        }
        merge_account_bundle(&mut per_account, acc_id, patch);
    }

    // Flat hub/* → default (v3 compat)
    {
        let mut patch = AccountRestoreBundle::default();
        if let Some(raw) = read_zip_string(&mut archive, "hub/favorites.json")? {
            patch.favorites = serde_json::from_str(&raw).unwrap_or_default();
        }
        if let Some(raw) = read_zip_string(&mut archive, "hub/playlists.json")? {
            patch.playlists = serde_json::from_str(&raw).unwrap_or_default();
        }
        if !patch.favorites.is_empty() || !patch.playlists.is_empty() {
            merge_account_bundle(&mut per_account, DEFAULT_ACCOUNT_ID, patch);
        }
    }

    // Legacy: every .kord/{id}_info/
    if kord_dest.is_dir() {
        if let Ok(entries) = fs::read_dir(&kord_dest) {
            for ent in entries.flatten() {
                let name = ent.file_name().to_string_lossy().to_string();
                let Some(acc_id) = account_id_from_info_dir_name(&name) else {
                    continue;
                };
                if !ent.path().is_dir() {
                    continue;
                }
                // A v3 backup lists every account of its hub: the folder of one
                // deleted since must not turn into an account again.
                if manifest.kord_backup == 3
                    && !registry.is_empty()
                    && !registry.iter().any(|a| a.id == acc_id)
                {
                    continue;
                }
                // Fill gaps from legacy *_info without clobbering richer hub/ v3 data.
                let existing = per_account.get(&acc_id);
                let need_core = existing
                    .map(|e| {
                        e.favorites.is_empty() && e.playlists.is_empty() && e.user_state.is_none()
                    })
                    .unwrap_or(true);
                let need_state = existing.map(|e| e.user_state.is_none()).unwrap_or(true);
                let need_sel = existing.map(|e| e.selection.is_none()).unwrap_or(true);
                // A v3 backup has the background next to the state: none there, none kept.
                let need_bg = existing
                    .map(|e| {
                        e.theme_bg.is_none()
                            && !(manifest.kord_backup == 3 && e.user_state.is_some())
                    })
                    .unwrap_or(true);
                if need_core {
                    ingest_legacy_info_dir(&mut per_account, &acc_id, &ent.path());
                } else {
                    let mut patch = AccountRestoreBundle::default();
                    if need_state {
                        let us_path = ent.path().join("user-state.json");
                        let us_v1 = ent.path().join("user-state.v1.json");
                        let raw = if us_path.is_file() {
                            fs::read_to_string(&us_path).ok()
                        } else if us_v1.is_file() {
                            fs::read_to_string(&us_v1).ok()
                        } else {
                            None
                        };
                        if let Some(raw) = raw {
                            if let Ok(ustate) = user_state::user_state_from_legacy_json(&raw) {
                                patch.user_state = Some(ustate);
                            }
                        }
                    }
                    if need_sel {
                        let sel_path = ent.path().join("library-selection.json");
                        if sel_path.is_file() {
                            if let Ok(raw) = fs::read_to_string(&sel_path) {
                                patch.selection = serde_json::from_str(&raw).ok();
                            }
                        }
                    }
                    if need_bg {
                        for bg in [
                            "theme-bg.jpg",
                            "theme-bg.jpeg",
                            "theme-bg.png",
                            "theme-bg.webp",
                            "theme-bg.gif",
                        ] {
                            let p = ent.path().join(bg);
                            if p.is_file() {
                                patch.theme_bg = Some(p);
                                break;
                            }
                        }
                    }
                    merge_account_bundle(&mut per_account, &acc_id, patch);
                }
            }
        }
    }

    // Fallback: user-state/legacy-config/{id}/user-state.v1.json inside zip
    for name in &zip_names {
        let Some(rest) = name
            .strip_prefix("user-state/legacy-config/")
            .or_else(|| name.strip_prefix("user-state/accounts/"))
        else {
            continue;
        };
        let Some((acc_id, file)) = rest.split_once('/') else {
            continue;
        };
        if !(file == "user-state.json" || file == "user-state.v1.json") {
            continue;
        }
        let existing = per_account.get(acc_id);
        if existing.map(|e| e.user_state.is_some()).unwrap_or(false) {
            continue;
        }
        if let Some(raw) = read_zip_string(&mut archive, name)? {
            let mut patch = AccountRestoreBundle::default();
            if let Ok((fav, pls)) = playlists_from_legacy_user_state(&raw) {
                patch.favorites = fav;
                patch.playlists = pls;
            }
            if let Ok(ustate) = user_state::user_state_from_legacy_json(&raw) {
                patch.user_state = Some(ustate);
            }
            merge_account_bundle(&mut per_account, acc_id, patch);
        }
    }

    // Keep explicit registry accounts; only promote orphans that have real library links
    // (favorites/playlists). Other *_info dirs still get user-state files on disk.
    let mut seen: std::collections::HashSet<String> =
        registry.iter().map(|a| a.id.clone()).collect();
    for (acc_id, bundle) in &per_account {
        if seen.contains(acc_id) {
            continue;
        }
        if acc_id == "route-test" {
            continue;
        }
        if bundle.favorites.is_empty() && bundle.playlists.is_empty() {
            continue;
        }
        seen.insert(acc_id.clone());
        registry.push(Account {
            id: acc_id.clone(),
            name: "Imported".to_string(),
        });
    }

    // Overwrite-by-name: if hub already has "Diego" with a different UUID, apply
    // backup Diego's personal data onto that hub id (and keep the hub id).
    let existing_hub = accounts::ensure_accounts(&data_dir).unwrap_or_default();
    let (registry, id_map) = resolve_restore_account_targets(&registry, &existing_hub);
    let mut per_account = remap_account_bundles(per_account, &id_map);
    if !id_map.is_empty() {
        let remaps: Vec<String> = id_map
            .iter()
            .filter(|(b, t)| b != t)
            .map(|(b, t)| format!("{b}→{t}"))
            .collect();
        if !remaps.is_empty() {
            info!(?remaps, "restore: remapped backup accounts by name");
        }
    }
    let registry = accounts::replace_accounts_registry(&data_dir, &registry)?;

    let podcast_sources = match read_zip_string(&mut archive, PODCASTS_ENTRY)? {
        Some(raw) => restore_podcast_sources(state, &raw),
        None => 0,
    };

    // The sidecars just written go by the names the catalog has now: to be read
    // before the scan, which may find the files under others. Only those: the ones
    // that were there may have moved with their files.
    let brought: Vec<PathBuf> = unpack
        .details
        .iter()
        .map(|rel| unpack.root().join(rel))
        .collect();
    if let Err(e) = import_brought_sidecars(&state.db, unpack.root(), &brought) {
        warn!(error = %e, "restore: sidecars not read before the scan");
    }

    // Full library scan then re-link favorites/playlists
    info!(root = %music_root.display(), "restore: scanning library");
    let (_lease, report) = scan_held(state, &music_root, lease).await?;

    if let Err(e) = unpack.look_again(&Compared::new(&songs, state.db.song_names()?)) {
        warn!(error = %e, "restore: sidecars not looked at after the scan");
    }

    // Legacy v2 stores fetched album/track meta in `.kord/rekord.db` (and sparsely in sidecars).
    // Next scans into its own hub DB — merge those fields after indexing paths.
    crate::moves::follow_in_sidecars(&state.db, &music_root);
    let (album_meta_merged, track_meta_merged) =
        match sync_restored_metadata(&state.db, unpack.root(), unpack.aside.is_some()) {
            Ok(v) => v,
            Err(e) => {
                warn!(error = %e, "restore: metadata sync failed");
                (0, 0)
            }
        };
    info!(
        album_meta_merged,
        track_meta_merged, "restore: library metadata synced"
    );
    // The songs this hub already had were read as its own settings said. The accounts
    // are still to come: a failure here must not cost them.
    if own_settings.read_again && report.unchanged > 0 && !set_up {
        if let Err(e) = crate::embedded::backfill::request_reread(state, false) {
            warn!(error = %e, "restore: the tags are not read again");
        }
    }

    // Files this scan found under another name: what the accounts have follows,
    // and so does what the backup brings them. On a phone the folder has the same
    // name as on any other.
    let other_folders = moved || state.edition.is_lite();
    let relocated_tracks = relink(
        &state.db,
        &songs,
        &unpack.songs,
        &mut per_account,
        other_folders,
    )?;
    crate::moves::follow_moves(&state.db, &data_dir, Some(&music_root));

    let album_folder_to_id: BTreeMap<String, i64> = state
        .db
        .list_albums()
        .unwrap_or_default()
        .into_iter()
        .map(|a| (a.folder_key.replace('\\', "/"), a.id))
        .collect();

    let mut fav_n = 0u32;
    let mut pl_n = 0u32;
    let mut tr_n = 0u32;
    for (acc_id, bundle) in &per_account {
        let _ = accounts::ensure_accounts(&data_dir);
        if let Some(dir) = accounts::account_dir(&data_dir, acc_id) {
            let _ = fs::create_dir_all(&dir);
        }
        fav_n += state
            .db
            .replace_favorites_by_rel_paths(acc_id, &bundle.favorites)?;
        let (p, t) = state
            .db
            .replace_playlists_backup(acc_id, &bundle.playlists)?;
        pl_n += p;
        tr_n += t;
        if let Some(sel) = &bundle.selection {
            let _ = selection::write_library_selection(&data_dir, acc_id, sel);
        }
        if let Some(mut ustate) = bundle.user_state.clone() {
            if let Some(keys) = &bundle.excluded_albums {
                let ids = keys.iter().filter_map(|key| album_folder_to_id.get(key));
                ustate.excluded_album_ids = ids.copied().collect();
            } else if was_empty || other_folders {
                // The numbers of another catalog.
                ustate.excluded_album_ids.clear();
            }
            remap_legacy_excluded_albums(&mut ustate, &album_folder_to_id);
            if let Err(e) = user_state::update_user_state(&data_dir, acc_id, None, |s| *s = ustate)
            {
                warn!(error = %e, account = %acc_id, "failed to save restored user-state");
            }
        }
        if let Some(src) = &bundle.theme_bg {
            let ext = src
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.strip_prefix(".restore-").unwrap_or(n))
                .and_then(|n| Path::new(n).extension())
                .and_then(|e| e.to_str())
                .unwrap_or("jpg");
            let dest = user_state::theme_bg_path_for_ext(&data_dir, acc_id, ext);
            if let Some(parent) = dest.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = user_state::delete_theme_bg(&data_dir, acc_id);
            if let Err(e) = fs::copy(src, &dest) {
                warn!(error = %e, account = %acc_id, "failed to copy theme-bg");
            } else if src
                .file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with(".restore-"))
                .unwrap_or(false)
            {
                let _ = fs::remove_file(src);
            }
        }
    }

    // If anyone could not follow, the rounds are still there for the next time.
    crate::moves::note_accounts_followed(&state.db, per_account.keys());

    // Activity from extracted .kord if hub config lacked it.
    let activity_dest = data_dir.join("activity.jsonl");
    if !activity_dest.is_file() {
        for cand in [
            kord_dest
                .join("global_info")
                .join("kord-activity.log.jsonl"),
            kord_dest
                .join("global_info")
                .join("rekord-activity.log.jsonl"),
        ] {
            if cand.is_file() {
                let _ = fs::copy(cand, &activity_dest);
                break;
            }
        }
    }

    if let Err(e) =
        mark_legacy_restored(&data_dir, &music_root, album_meta_merged, track_meta_merged)
    {
        warn!(error = %e, "restore: the legacy data is not marked as imported");
    }

    info!(
        accounts = registry.len(),
        favorites = fav_n,
        playlists = pl_n,
        playlist_tracks = tr_n,
        podcast_sources,
        library_files = unpack.written,
        skipped_files = unpack.skipped,
        relocated_tracks,
        music_root = %music_root.display(),
        tracks = report.indexed_tracks,
        album_meta_merged,
        track_meta_merged,
        "restore complete"
    );

    Ok(RestoreReport {
        restored: true,
        version: manifest.kord_backup,
        favorites: fav_n,
        playlists: pl_n,
        playlist_tracks: tr_n,
        podcast_sources,
        library_files: unpack.written,
        // The library's tracks: on a hub that already had it most are "unchanged".
        scanned_tracks: report.indexed_tracks + report.unchanged,
        album_meta_merged,
        track_meta_merged,
        access_key: own_settings.access_key.map(KeyOutcome::as_str),
        music_root: music_root.to_string_lossy().into_owned(),
        music_root_kept: kept,
        relocated_tracks,
        skipped_files: unpack.skipped,
    })
}
