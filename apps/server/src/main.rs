use anyhow::Result;
use clap::Parser;
use rekord_core::backup;
use rekord_core::{prepare_hub_state, run_hub, shutdown_signal, AppConfig, HubOptions, UiDirs};
use std::net::SocketAddr;
use std::path::PathBuf;
use tracing::{info, warn};

#[derive(clap::ValueEnum, Clone, Copy, Debug)]
enum PreventSleepArg {
    Off,
    Always,
    #[value(alias = "whenActive", alias = "when_active")]
    WhenActive,
}

impl PreventSleepArg {
    fn as_env(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Always => "always",
            Self::WhenActive => "when-active",
        }
    }
}

#[derive(Parser, Debug)]
#[command(name = "rekord-server", about = "RE-KORD server hub")]
struct Args {
    /// Bind address (0.0.0.0 for LAN / remote access; use 127.0.0.1 for local-only).
    /// Without a port: 7420
    #[arg(long, env = "REKORD_BIND", default_value = "0.0.0.0:7420", value_parser = bind_address)]
    bind: SocketAddr,

    /// Data directory (DB, settings)
    #[arg(long, env = "REKORD_DATA_DIR")]
    data_dir: Option<PathBuf>,

    /// Music library root. While it is set it decides, and the admin panel shows
    /// it as locked; without it (or empty) the folder is the one saved there
    #[arg(long, env = "REKORD_MUSIC_ROOT")]
    music_root: Option<PathBuf>,

    /// Path to modules.manifest.toml
    #[arg(long, env = "REKORD_MODULES_MANIFEST")]
    modules_manifest: Option<PathBuf>,

    /// Directory with built client UI (served at `/` for LAN / tunnel)
    #[arg(long, env = "REKORD_CLIENT_UI")]
    client_ui: Option<PathBuf>,

    /// Directory with built admin UI (served at `/admin`)
    #[arg(long, env = "REKORD_ADMIN_UI")]
    admin_ui: Option<PathBuf>,

    /// Keep the computer from going to sleep: off, always (while the hub
    /// runs) or when-active (while it streams, scans, downloads or serves the
    /// tunnel, plus a grace period). Overrides and locks the admin panel's
    /// setting. The display may still turn off.
    #[arg(long, env = "REKORD_PREVENT_SLEEP", value_enum)]
    prevent_sleep: Option<PreventSleepArg>,

    /// Restore a backup ZIP (v2/v3) from disk before serving
    #[arg(long, env = "REKORD_RESTORE_ZIP")]
    restore_zip: Option<PathBuf>,

    /// Exit after --restore-zip instead of serving
    #[arg(long, default_value_t = false)]
    restore_exit: bool,

    /// One-shot: import legacy RE-KORD data from music_root/.kord (library
    /// metadata, accounts, favorites, playlists, moods, blocked tracks, play
    /// counts, settings) into the hub, merging with what it already has
    #[arg(long, visible_alias = "legacy-import", default_value_t = false)]
    sync_legacy_meta: bool,

    /// With --legacy-import: print what would be imported, write nothing
    #[arg(long, default_value_t = false)]
    legacy_import_dry_run: bool,

    /// With --legacy-import: merge again accounts already imported from the
    /// same legacy files (brings back what was removed since)
    #[arg(long, default_value_t = false)]
    legacy_import_force: bool,

    /// Exit after --legacy-import instead of serving
    #[arg(long, visible_alias = "legacy-import-exit", default_value_t = false)]
    sync_legacy_exit: bool,
}

fn bind_address(raw: &str) -> Result<SocketAddr, &'static str> {
    rekord_core::desktop_hub::parse_bind(raw)
        .ok_or("not an address to listen on (127.0.0.1:7420, 0.0.0.0, localhost)")
}

fn resolve_client_ui_dir(args: &Args) -> Option<PathBuf> {
    if let Some(dir) = args.client_ui.clone().filter(|p| p.is_dir()) {
        return Some(dir);
    }
    let mut candidates = vec![PathBuf::from("apps/client-ui/dist")];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("client-ui"));
            candidates.push(dir.join("web"));
        }
    }
    candidates.into_iter().find(|p| p.is_dir())
}

fn resolve_admin_ui_dir(args: &Args) -> Option<PathBuf> {
    if let Some(dir) = args.admin_ui.clone().filter(|p| p.is_dir()) {
        return Some(dir);
    }
    let mut candidates = vec![PathBuf::from("apps/server-ui/dist")];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("admin-ui"));
        }
    }
    candidates.into_iter().find(|p| p.is_dir())
}

/// The admin panel lives on `/admin`; when no client bundle exists it also
/// answers on `/` so a fresh install still has a usable page.
fn resolve_ui_dirs(args: &Args) -> UiDirs {
    let admin = resolve_admin_ui_dir(args);
    let client = resolve_client_ui_dir(args).or_else(|| admin.clone());
    UiDirs { client, admin }
}

fn main() -> Result<()> {
    // Structured logs + recent-errors buffer exposed via /api/v1/diagnostics.
    rekord_core::logging::init(None);

    // Empty is how Compose unsets a variable of the image: the panel decides.
    if std::env::var_os("REKORD_MUSIC_ROOT").is_some_and(|v| v.is_empty()) {
        std::env::remove_var("REKORD_MUSIC_ROOT");
    }
    let args = Args::parse();
    // The hub reads the music folder from the environment, as in the desktop app.
    if let Some(root) = &args.music_root {
        std::env::set_var("REKORD_MUSIC_ROOT", root);
    }
    // `run_hub` reads the manifest path from the environment; set it before
    // the runtime starts any thread.
    if let Some(manifest) = &args.modules_manifest {
        std::env::set_var("REKORD_MODULES_MANIFEST", manifest);
    }
    // The hub config reads the mode from the environment (the desktop server
    // flavor has no flags, only the variable).
    if let Some(mode) = args.prevent_sleep {
        std::env::set_var("REKORD_PREVENT_SLEEP", mode.as_env());
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(async_main(args))
}

async fn async_main(args: Args) -> Result<()> {
    let ui = resolve_ui_dirs(&args);
    let opts = HubOptions {
        bind: args.bind,
        data_dir: args
            .data_dir
            .clone()
            .unwrap_or_else(AppConfig::default_data_dir),
        client_ui_dir: ui.client,
        admin_ui_dir: ui.admin,
        ..Default::default()
    };

    // One-shot maintenance tasks run on their own state before serving.
    if args.restore_zip.is_some() || args.sync_legacy_meta {
        let state = prepare_hub_state(&opts, None, args.modules_manifest.clone())?;

        if let Some(zip_path) = args.restore_zip.as_ref() {
            info!(path = %zip_path.display(), "restoring backup zip from disk");
            let zip = std::fs::File::open(zip_path)?;
            let report = backup::restore_backup(&state, zip).await?;
            info!(
                version = report.version,
                favorites = report.favorites,
                playlists = report.playlists,
                playlist_tracks = report.playlist_tracks,
                podcast_sources = report.podcast_sources,
                library_files = report.library_files,
                scanned_tracks = report.scanned_tracks,
                album_meta_merged = report.album_meta_merged,
                track_meta_merged = report.track_meta_merged,
                // "kept" or "restored": which key the hub asks for from now on.
                access_key = report.access_key.unwrap_or("unchanged"),
                music_root = %report.music_root,
                "restore finished"
            );
            if report.music_root_kept {
                warn!(
                    music_root = %report.music_root,
                    relocated_tracks = report.relocated_tracks,
                    "the music folder of the backup is not on this machine: this hub's was kept"
                );
            }
            if report.skipped_files > 0 {
                warn!(
                    files = report.skipped_files,
                    "covers and sidecars not put next to the music: the folder cannot be written"
                );
            }
            if args.restore_exit {
                return Ok(());
            }
        }

        if args.sync_legacy_meta {
            let (data_dir, root) = {
                let cfg = state.config.lock().unwrap_or_else(|e| e.into_inner());
                (cfg.data_dir.clone(), cfg.music_root.clone())
            };
            let Some(root) = root else {
                anyhow::bail!(
                    "--legacy-import requires music_root (set via settings or --music-root)"
                );
            };
            if !root.join(".kord").is_dir() {
                anyhow::bail!(
                    "no legacy data: {} does not exist",
                    root.join(".kord").display()
                );
            }
            info!(
                path = %root.display(),
                dry_run = args.legacy_import_dry_run,
                "importing legacy RE-KORD data"
            );
            let report = backup::run_legacy_import(
                &state.db,
                &data_dir,
                &root,
                backup::LegacyImportOptions {
                    trigger: backup::LegacyImportTrigger::Cli,
                    dry_run: args.legacy_import_dry_run,
                    force: args.legacy_import_force,
                    ..Default::default()
                },
            )?;
            // The full report (per account, unmatched paths) on stdout.
            println!("{}", serde_json::to_string_pretty(&report)?);
            if args.sync_legacy_exit || args.legacy_import_dry_run {
                return Ok(());
            }
        }
    }

    run_hub(opts, shutdown_signal()).await
}
