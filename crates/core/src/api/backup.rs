//! Backup ZIPs: download, theme export, restore (and theme import) upload.

use super::*;
use axum::body::Body;
use axum::extract::multipart::MultipartError;
use axum::extract::{FromRequest, Request};
use std::fs::File;
use std::io::{Read, Seek};

/// The archive carries settings, accounts and credentials (cookies), so it is
/// a machine operation (legacy: server admin only).
pub(super) async fn download_backup(
    State(state): State<AppState>,
    headers: HeaderMap,
    PeerAddr(peer): PeerAddr,
    Query(aq): Query<AccountQuery>,
) -> Response {
    if let Err(r) =
        crate::perm::require_machine_op(&state, &headers, aq.account_id.as_deref(), peer)
    {
        return r;
    }
    match tokio::task::spawn_blocking({
        let state = state.clone();
        move || {
            let (file, filename) = crate::backup::build_backup_file(&state)?;
            let len = file.metadata()?.len();
            Ok::<_, anyhow::Error>((file, len, filename))
        }
    })
    .await
    {
        Ok(Ok((file, len, filename))) => {
            // Read from the disk as the client takes it, however large it is.
            let file = tokio::fs::File::from_std(file);
            let stream = tokio_util::io::ReaderStream::with_capacity(file, 64 * 1024);
            let mut res = Body::from_stream(stream).into_response();
            res.headers_mut()
                .insert(header::CONTENT_LENGTH, HeaderValue::from(len));
            res.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/zip"),
            );
            res.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("no-store, must-revalidate"),
            );
            if let Ok(cd) = HeaderValue::from_str(&format!(
                "attachment; filename=\"{}\"",
                filename.replace('"', "")
            )) {
                res.headers_mut().insert(header::CONTENT_DISPOSITION, cd);
            }
            res
        }
        Ok(Err(e)) => internal(e.to_string()),
        Err(e) => internal(e.to_string()),
    }
}

pub(super) async fn download_theme_export(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(aq): Query<AccountQuery>,
) -> Response {
    let account_id = match resolve_account(&state, &headers, &aq) {
        Ok(id) => id,
        Err(r) => return r,
    };
    match tokio::task::spawn_blocking({
        let state = state.clone();
        move || crate::backup::build_theme_export_zip(&state, &account_id)
    })
    .await
    {
        Ok(Ok((bytes, filename))) => {
            let mut res = bytes.into_response();
            res.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/zip"),
            );
            res.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("no-store, must-revalidate"),
            );
            if let Ok(cd) = HeaderValue::from_str(&format!(
                "attachment; filename=\"{}\"",
                filename.replace('"', "")
            )) {
                res.headers_mut().insert(header::CONTENT_DISPOSITION, cd);
            }
            res
        }
        Ok(Err(e)) => internal(e.to_string()),
        Err(e) => internal(e.to_string()),
    }
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct RestoreQuery {
    #[serde(rename = "accountId")]
    account_id: Option<String>,
    /// When true, only accept a theme package (reject full backups).
    #[serde(default, rename = "themeOnly")]
    theme_only: bool,
}

/// Non-admin callers may only import a theme package (legacy 32 MiB policy).
pub(super) const THEME_UPLOAD_MAX_BYTES: usize = 32 * 1024 * 1024;

/// Why an upload was refused while it was coming in.
fn upload_error(e: MultipartError) -> Response {
    if e.status() == StatusCode::PAYLOAD_TOO_LARGE {
        return too_large();
    }
    err_code(StatusCode::BAD_REQUEST, "invalid_request", e.body_text())
}

fn too_large() -> Response {
    err_code(
        StatusCode::PAYLOAD_TOO_LARGE,
        "file_too_large",
        "Archive is too large",
    )
}

/// Save the `file` field in a scratch file (see `AppState::scratch_dir`), up to `max`
/// bytes: a full backup can be larger than the memory of the machine.
#[allow(clippy::result_large_err)]
async fn receive_file(
    multipart: &mut Multipart,
    dir: PathBuf,
    max: Option<u64>,
) -> Result<File, Response> {
    use tokio::io::{AsyncSeekExt, AsyncWriteExt};
    while let Some(mut field) = multipart.next_field().await.map_err(upload_error)? {
        let name = field.name().unwrap_or("");
        if name != "file" && !name.is_empty() {
            continue;
        }
        let file = tokio::task::spawn_blocking(move || crate::backup::scratch_file(&dir))
            .await
            .map_err(internal)?
            .map_err(internal)?;
        let mut file = tokio::fs::File::from_std(file);
        let mut len = 0u64;
        while let Some(chunk) = field.chunk().await.map_err(upload_error)? {
            len += chunk.len() as u64;
            if max.is_some_and(|max| len > max) {
                return Err(too_large());
            }
            file.write_all(&chunk).await.map_err(internal)?;
        }
        file.flush().await.map_err(internal)?;
        file.rewind().await.map_err(internal)?;
        return Ok(file.into_std().await);
    }
    Err(err_code(
        StatusCode::BAD_REQUEST,
        "file_required",
        "missing multipart file field",
    ))
}

/// Whether the file starts like a ZIP; it is left ready to be read again.
fn looks_like_zip(file: &mut File) -> std::io::Result<bool> {
    let mut magic = [0u8; 4];
    let read = file.read_exact(&mut magic);
    file.rewind()?;
    Ok(read.is_ok() && &magic[..2] == b"PK")
}

pub(super) async fn upload_restore(
    State(state): State<AppState>,
    headers: HeaderMap,
    PeerAddr(peer): PeerAddr,
    Query(rq): Query<RestoreQuery>,
    mut req: Request,
) -> Response {
    let aq = AccountQuery {
        account_id: rq.account_id.clone(),
    };
    let account_id = match resolve_account(&state, &headers, &aq) {
        Ok(id) => id,
        Err(r) => return r,
    };
    // Size policy is decided before reading: full restores need host rights, and
    // then any backup the hub can make must fit.
    let machine_op =
        crate::perm::require_machine_op(&state, &headers, rq.account_id.as_deref(), peer);
    let max_bytes = if machine_op.is_ok() && !rq.theme_only {
        DefaultBodyLimit::disable().apply(&mut req);
        None
    } else {
        // Plus the multipart envelope.
        DefaultBodyLimit::max(THEME_UPLOAD_MAX_BYTES + 1024 * 1024).apply(&mut req);
        Some(THEME_UPLOAD_MAX_BYTES as u64)
    };
    let mut multipart = match Multipart::from_request(req, &state).await {
        Ok(m) => m,
        Err(e) => return err_code(StatusCode::BAD_REQUEST, "invalid_request", e.body_text()),
    };
    let received = receive_file(&mut multipart, state.scratch_dir(), max_bytes).await;
    drop(multipart);
    let mut file = match received {
        Ok(f) => f,
        Err(r) => return r,
    };
    let opened = tokio::task::spawn_blocking(move || {
        let is_zip = looks_like_zip(&mut file)?;
        let is_theme = is_zip && crate::backup::is_theme_package(&file);
        file.rewind()?;
        Ok::<_, std::io::Error>((file, is_zip, is_theme))
    })
    .await;
    let (file, is_zip, is_theme) = match opened {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => return internal(e),
        Err(e) => return internal(e),
    };
    if !is_zip {
        return err_code(
            StatusCode::BAD_REQUEST,
            "not_a_zip",
            "file is not a zip archive",
        );
    }

    // Theme package? Apply only theme settings to the current account (legacy parity).
    if is_theme {
        let st = state.clone();
        let imported = tokio::task::spawn_blocking(move || {
            crate::backup::try_import_theme_zip(&st, &account_id, file)
        })
        .await
        .unwrap_or_else(|e| Err(anyhow::anyhow!(e.to_string())));
        return match imported {
            Ok(Some(report)) => ok(report).into_response(),
            Ok(None) => err_code(
                StatusCode::BAD_REQUEST,
                "not_a_theme_archive",
                "Not a RE-KORD theme archive (missing rekord-theme.json)",
            ),
            Err(e) => {
                let msg = e.to_string();
                let (status, code) = if msg.contains("too large") {
                    (StatusCode::PAYLOAD_TOO_LARGE, "file_too_large")
                } else if msg.contains("Invalid theme") || msg.contains("Unsupported image") {
                    (StatusCode::BAD_REQUEST, "invalid_theme")
                } else {
                    (StatusCode::INTERNAL_SERVER_ERROR, "internal_error")
                };
                err_code(status, code, msg)
            }
        };
    }
    if rq.theme_only {
        return err(
            StatusCode::BAD_REQUEST,
            "Not a RE-KORD theme archive (missing rekord-theme.json)",
        );
    }

    // Theme packages are personal (handled above); a full restore rewrites the
    // machine's library and accounts, so it is a machine operation.
    if let Err(r) = machine_op {
        return r;
    }
    let job = state.jobs.start_coded(
        "restore",
        "Restore backup",
        "restore.title",
        serde_json::Value::Null,
        false,
    );
    // Restore unzips and rewrites the DB/library: keep it off the async workers.
    // It goes on if the page leaves, so the job is settled there and not here.
    let handle = tokio::runtime::Handle::current();
    let st = state.clone();
    let restored = tokio::task::spawn_blocking(move || {
        let restored = handle.block_on(crate::backup::restore_backup(&st, file));
        match &restored {
            Ok(report) => {
                // The backup can have brought another music folder.
                crate::watcher::start(&st);
                job.finish_coded(
                    "restore.done",
                    json!({
                        "tracks": report.scanned_tracks,
                        "favorites": report.favorites,
                        "playlists": report.playlists,
                    }),
                    format!(
                        "{} tracce, {} preferiti, {} playlist",
                        report.scanned_tracks, report.favorites, report.playlists
                    ),
                );
            }
            Err(e) => job.fail(e.to_string()),
        }
        restored
    })
    .await
    .unwrap_or_else(|e| Err(anyhow::anyhow!(e.to_string())));
    match restored {
        Ok(report) => ok(report).into_response(),
        Err(e) => {
            let msg = e.to_string();
            let (status, code) = if msg == "open backup zip" {
                (StatusCode::BAD_REQUEST, "not_a_zip")
            } else if msg.contains("unsupported")
                || msg.contains("unsafe path")
                || msg.contains("missing")
                || msg.contains("not a directory")
                || msg.contains("no music_root")
            {
                (StatusCode::BAD_REQUEST, "restore_invalid")
            } else if msg.contains("scan already") {
                (StatusCode::CONFLICT, "scan_in_progress")
            } else {
                (StatusCode::INTERNAL_SERVER_ERROR, "internal_error")
            };
            err_code(status, code, msg)
        }
    }
}
