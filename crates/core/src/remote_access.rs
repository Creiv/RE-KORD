//! Remote access via Cloudflare quick tunnel (cloudflared) + LAN URL helpers.
//! Behaviour mirrors legacy `server/remoteAccess.mjs`.

use crate::perm::PeerAddr;
use crate::state::AppState;
use crate::sync::LockRecover;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, BufReader};
use tokio::process::Child;
use tokio::sync::oneshot;
use tracing::{info, warn};

const CF_DASHBOARD: &str = "https://dash.cloudflare.com/";
const TUNNEL_START_TIMEOUT_MS: u64 = 90_000;
const OUTPUT_BUFFER_MAX: usize = 64 * 1024;
const PROVIDER: &str = "cloudflare-quick";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RemoteStatus {
    Stopped,
    Starting,
    Running,
    Error,
}

impl RemoteStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Error => "error",
        }
    }
}

struct RemoteInner {
    enabled: bool,
    status: RemoteStatus,
    public_url: Option<String>,
    error: Option<String>,
    /// Stable code for `error`, translated by the clients.
    error_code: Option<&'static str>,
    /// What cloudflared itself said about it, in its words.
    error_detail: Option<String>,
    started_at: Option<String>,
    cloudflared_path: Option<PathBuf>,
    cloudflare_logged_in: bool,
    child: Option<Child>,
    /// Bumped on stop / new start to cancel in-flight readers.
    generation: u64,
    stop_tx: Option<oneshot::Sender<()>>,
    logged_in_loaded: bool,
}

impl Default for RemoteInner {
    fn default() -> Self {
        Self {
            enabled: false,
            status: RemoteStatus::Stopped,
            public_url: None,
            error: None,
            error_code: None,
            error_detail: None,
            started_at: None,
            cloudflared_path: None,
            cloudflare_logged_in: false,
            child: None,
            generation: 0,
            stop_tx: None,
            logged_in_loaded: false,
        }
    }
}

struct RemoteAccessManager {
    inner: Mutex<RemoteInner>,
}

impl RemoteAccessManager {
    fn new() -> Self {
        Self {
            inner: Mutex::new(RemoteInner::default()),
        }
    }

    fn lock(&self) -> MutexGuard<'_, RemoteInner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn manager() -> &'static RemoteAccessManager {
    static M: OnceLock<RemoteAccessManager> = OnceLock::new();
    M.get_or_init(RemoteAccessManager::new)
}

fn ok<T: Serialize>(data: T) -> Response {
    Json(json!({ "ok": true, "data": data })).into_response()
}

fn err(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(json!({ "ok": false, "error": msg.into() }))).into_response()
}

/// One LAN address the hub can be reached on, best first (parity legacy
/// `server/lanNetwork.mjs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanCandidate {
    pub addr: std::net::Ipv4Addr,
    pub score: i32,
    pub iface: String,
}

/// Private home ranges first (192.168 > 10 > 172.16/12), CGNAT and public
/// addresses after, link-local last; loopback is never a LAN address.
pub fn score_lan_ipv4(ip: std::net::Ipv4Addr) -> i32 {
    let [a0, a1, _, _] = ip.octets();
    match (a0, a1) {
        (127, _) | (0, _) => 0,
        (192, 168) => 100,
        (10, _) => 80,
        (172, 16..=31) => 40,
        (100, 64..=127) => 20,
        (169, 254) => 5,
        _ => 15,
    }
}

/// Interfaces that only ever lead to containers, VMs or tunnels: never offered.
const SKIPPED_IFACE_PREFIXES: &[&str] = &[
    "docker", "veth", "br-", "virbr", "cni", "flannel", "cali", "vboxnet", "vmnet", "tun", "tap",
    "wg", "utun", "ppp", "ipsec", "zt",
];
/// Virtual adapters that might still be reachable (legacy list): ranked last.
const VIRTUAL_IFACE_PREFIXES: &[&str] = &[
    "loopback",
    "vethernet",
    "wsl",
    "hyper-v",
    "vmware",
    "virtualbox",
    "virtual",
    "npcap",
    "bluetooth",
    "tailscale",
    "zerotier",
    "hamachi",
];
const PHYSICAL_IFACE_PREFIXES: &[&str] = &[
    "ethernet", "eth", "eno", "enp", "ens", "enx", "wi-fi", "wifi", "wlan", "wlp", "wlo",
    "wireless",
];

/// Score adjustment for an interface name; `None` means "skip it".
fn iface_bonus(name: &str) -> Option<i32> {
    let n = name.trim().to_ascii_lowercase();
    // Checked first: Windows `vEthernet (…)` must not fall into the `veth` skip.
    if VIRTUAL_IFACE_PREFIXES.iter().any(|p| n.starts_with(p)) {
        return Some(-60);
    }
    if n.contains("vpn") || SKIPPED_IFACE_PREFIXES.iter().any(|p| n.starts_with(p)) {
        return None;
    }
    // macOS `en0`, `en1`… are the physical ports.
    let mac_en = n
        .strip_prefix("en")
        .is_some_and(|rest| rest.chars().next().is_some_and(|c| c.is_ascii_digit()));
    if mac_en || PHYSICAL_IFACE_PREFIXES.iter().any(|p| n.starts_with(p)) {
        return Some(12);
    }
    Some(0)
}

/// Rank `(interface name, IPv4)` pairs: best first, unusable ones dropped,
/// each address once.
pub fn rank_lan_candidates(
    addrs: impl IntoIterator<Item = (String, std::net::Ipv4Addr)>,
) -> Vec<LanCandidate> {
    let mut cands: Vec<LanCandidate> = addrs
        .into_iter()
        .filter(|(_, ip)| !ip.is_loopback() && !ip.is_unspecified())
        .filter_map(|(iface, addr)| {
            let score = score_lan_ipv4(addr) + iface_bonus(&iface)?;
            (score > 0).then_some(LanCandidate { addr, score, iface })
        })
        .collect();
    cands.sort_by_key(|c| std::cmp::Reverse(c.score));
    let mut seen = std::collections::HashSet::new();
    cands.retain(|c| seen.insert(c.addr));
    cands
}

/// IPv4 LAN candidates of this host, best first.
pub fn list_lan_ipv4_candidates() -> Vec<LanCandidate> {
    let ifaces = match if_addrs::get_if_addrs() {
        Ok(list) => list,
        Err(e) => {
            warn!(error = %e, "cannot enumerate network interfaces");
            return Vec::new();
        }
    };
    rank_lan_candidates(ifaces.into_iter().filter_map(|i| match i.addr {
        if_addrs::IfAddr::V4(v4) => Some((i.name, v4.ip)),
        if_addrs::IfAddr::V6(_) => None,
    }))
}

/// Address of the default route (what a VPN usually hijacks): last resort only.
fn default_route_ip() -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("8.8.8.8:80").ok()?;
    sock.local_addr().ok().map(|a| a.ip().to_string())
}

/// `http://ip:port` for every LAN candidate, best first (cached a few seconds:
/// the status endpoint is polled).
pub fn lan_urls_for_port(port: u16) -> Vec<String> {
    type Cached = Option<(std::time::Instant, u16, Vec<String>)>;
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Cached>> = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(None));
    if let Ok(guard) = cache.lock() {
        if let Some((at, p, urls)) = guard.as_ref() {
            if *p == port && at.elapsed() < Duration::from_secs(10) {
                return urls.clone();
            }
        }
    }
    let urls = lan_urls_uncached(port);
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((std::time::Instant::now(), port, urls.clone()));
    }
    urls
}

fn lan_urls_uncached(port: u16) -> Vec<String> {
    let urls: Vec<String> = list_lan_ipv4_candidates()
        .into_iter()
        .map(|c| format!("http://{}:{port}", c.addr))
        .collect();
    if urls.is_empty() {
        return default_route_ip()
            .map(|ip| vec![format!("http://{ip}:{port}")])
            .unwrap_or_default();
    }
    urls
}

/// Where other devices can reach a hub that listens on `bind`: nowhere if it
/// answers this computer only.
pub fn lan_urls_for_bind(bind: std::net::SocketAddr) -> Vec<String> {
    if bind.ip().is_loopback() {
        return Vec::new();
    }
    lan_urls_for_port(bind.port())
}

pub fn lan_url_for_port(port: u16) -> Option<String> {
    lan_urls_for_port(port).into_iter().next()
}

/// Extract an IPv4/IPv6 literal from a JSON or plain-text lookup response.
pub fn parse_public_ip(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = serde_json::from_str::<serde_json::Value>(trimmed)
        .ok()
        .and_then(|v| v.get("ip").and_then(|ip| ip.as_str()).map(str::to_string))
        .unwrap_or_else(|| {
            trimmed
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_string()
        });
    let candidate = candidate.trim();
    if candidate.is_empty() {
        return None;
    }
    candidate
        .parse::<std::net::IpAddr>()
        .ok()
        .map(|ip| ip.to_string())
}

const PUBLIC_IP_LOOKUPS: &[&str] = &[
    "https://api.ipify.org?format=json",
    "https://api64.ipify.org?format=json",
    "https://ifconfig.me/ip",
];

/// WAN address of the host running the hub (best effort, cached 5 minutes).
pub async fn resolve_public_ip() -> Option<String> {
    static CACHE: OnceLock<Mutex<(Option<String>, std::time::Instant)>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| {
        Mutex::new((
            None,
            std::time::Instant::now() - std::time::Duration::from_secs(3600),
        ))
    });
    {
        let guard = cache.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.1.elapsed() < std::time::Duration::from_secs(300) {
            if let Some(ip) = guard.0.clone() {
                return Some(ip);
            }
        }
    }
    let client = crate::net::client(
        "public ip",
        std::time::Duration::from_secs(3),
        std::time::Duration::from_secs(5),
    );
    for url in PUBLIC_IP_LOOKUPS {
        let Ok(res) = client.get(*url).send().await else {
            continue;
        };
        if !res.status().is_success() {
            continue;
        }
        let Ok(body) = res.text().await else { continue };
        if let Some(ip) = parse_public_ip(&body) {
            let mut guard = cache.lock().unwrap_or_else(PoisonError::into_inner);
            *guard = (Some(ip.clone()), std::time::Instant::now());
            return Some(ip);
        }
    }
    let mut guard = cache.lock().unwrap_or_else(PoisonError::into_inner);
    *guard = (None, std::time::Instant::now());
    None
}

/// Extract trycloudflare URL from cloudflared stdout/stderr (may be split across chunks).
/// `api.trycloudflare.com` is where it asks for one: printed when that fails.
pub fn extract_cloudflare_tunnel_url(buffer: &str) -> Option<String> {
    let lower = buffer.to_ascii_lowercase();
    let mut search_from = 0usize;
    while let Some(rel) = lower[search_from..].find(".trycloudflare.com") {
        let end = search_from + rel + ".trycloudflare.com".len();
        let before = &buffer[..end];
        if let Some(start) = before.rfind("https://") {
            let url = &buffer[start..end];
            let host = &url["https://".len()..];
            if let Some(label) = host.strip_suffix(".trycloudflare.com") {
                if !label.is_empty()
                    && !label.eq_ignore_ascii_case("api")
                    && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
                {
                    return Some(url.to_string());
                }
            }
        }
        search_from = end;
    }
    None
}

/// Longest cloudflared line shown to the user.
const FAILURE_LINE_MAX: usize = 300;

/// A line of cloudflared's log that says what went wrong, without its timestamp
/// and level (`2026-01-31T10:00:00Z ERR Failed to …`, `failed to request …`).
fn failure_line(line: &str) -> Option<String> {
    let line = line.trim();
    // Logged as an error by quick tunnels that work, too: they need no certificate.
    if line.contains("Cannot determine default origin certificate path") {
        return None;
    }
    let text = match line
        .split_once(" ERR ")
        .or_else(|| line.split_once(" FTL "))
    {
        Some((_, text)) => text.trim(),
        None if line.to_ascii_lowercase().contains("failed to ") => line,
        None => return None,
    };
    let end = crate::ytdlp::floor_char_boundary(text, FAILURE_LINE_MAX);
    (!text.is_empty()).then(|| text[..end].to_string())
}

/// The last [`failure_line`] seen, shared by the readers of the two pipes.
#[derive(Clone, Default)]
struct LastFailure(Arc<Mutex<Option<String>>>);

impl LastFailure {
    fn note(&self, line: &str) {
        if let Some(text) = failure_line(line) {
            *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(text);
        }
    }

    fn take(&self) -> Option<String> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

/// Read a pipe of cloudflared to its end, for the sake of [`LastFailure`].
async fn drain(mut pipe: impl AsyncBufRead + Unpin, failure: LastFailure) {
    let mut line = Vec::new();
    while matches!(pipe.read_until(b'\n', &mut line).await, Ok(n) if n > 0) {
        failure.note(&String::from_utf8_lossy(&line));
        line.clear();
    }
}

fn normalize_url_simple(input: &str) -> Option<String> {
    let raw = input.trim().trim_end_matches('/');
    if raw.is_empty() {
        return None;
    }
    let with_scheme = if raw.starts_with("http://") || raw.starts_with("https://") {
        raw.to_string()
    } else {
        format!("http://{raw}")
    };
    let mut parsed = url::Url::parse(&with_scheme).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    if host == "trycloudflare.com" || host.ends_with(".trycloudflare.com") {
        let _ = parsed.set_scheme("https");
        let _ = parsed.set_port(None);
        return Some(format!("https://{}", parsed.host_str()?));
    }
    let port = parsed.port();
    let host_disp = match port {
        Some(p) => format!("{}:{p}", parsed.host_str()?),
        None => parsed.host_str()?.to_string(),
    };
    Some(format!("{}//{host_disp}", parsed.scheme()))
}

fn cloudflared_bin_name() -> &'static str {
    if cfg!(windows) {
        "cloudflared.exe"
    } else {
        "cloudflared"
    }
}

fn expected_cloudflared_install_path() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|exe| {
            exe.parent()
                .map(|d| d.join("bin").join(cloudflared_bin_name()))
        })
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| cloudflared_bin_name().to_string())
}

/// Never blocks: the cached probe result when there is one, otherwise whether
/// a candidate binary exists (a background probe refreshes the cache).
pub fn is_cloudflared_available() -> bool {
    let ctx = crate::tools::ToolContext::default();
    match crate::tools::peek(crate::tools::Tool::Cloudflared, &ctx) {
        Some(r) => {
            crate::tools::spawn_refresh(crate::tools::Tool::Cloudflared, &ctx);
            r.available
        }
        None => crate::tools::quick_path(crate::tools::Tool::Cloudflared, &ctx).is_some(),
    }
}

/// Cloudflare "logged in" flag lives in its own file: `settings.json` is
/// rewritten wholesale by the config layer, which used to drop the key.
const REMOTE_STATE_FILE: &str = "remote-access.json";

fn read_json_object(path: &Path) -> Option<serde_json::Value> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<serde_json::Value>(&raw)
        .ok()
        .filter(|v| v.is_object())
}

/// Persisted Cloudflare login flag (falls back to the key older builds kept
/// in `settings.json`).
pub fn load_cloudflare_logged_in(data_dir: &Path) -> bool {
    let flag = |v: serde_json::Value| v.get("cloudflareLoggedIn").and_then(|x| x.as_bool());
    if let Some(v) = read_json_object(&data_dir.join(REMOTE_STATE_FILE)).and_then(flag) {
        return v;
    }
    read_json_object(&data_dir.join("settings.json"))
        .and_then(flag)
        .unwrap_or(false)
}

fn persist_logged_in(data_dir: &Path, value: bool) -> Result<(), String> {
    let path = data_dir.join(REMOTE_STATE_FILE);
    let mut v = read_json_object(&path).unwrap_or_else(|| json!({}));
    v["cloudflareLoggedIn"] = json!(value);
    std::fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(
        &tmp,
        serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    Ok(())
}

/// Persist the Cloudflare login flag and update the live state (used by the
/// legacy-config migration and backup restore).
pub fn set_cloudflare_logged_in(data_dir: &Path, value: bool) -> anyhow::Result<()> {
    persist_logged_in(data_dir, value).map_err(anyhow::Error::msg)?;
    let mut inner = manager().lock();
    inner.cloudflare_logged_in = value;
    inner.logged_in_loaded = true;
    Ok(())
}

fn snapshot_json(inner: &RemoteInner, lan_urls: Vec<String>, bind: String) -> serde_json::Value {
    let public_url = match inner.status {
        RemoteStatus::Running => inner.public_url.clone(),
        RemoteStatus::Starting => None,
        _ => std::env::var("REKORD_PUBLIC_URL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .and_then(|u| normalize_url_simple(&u).or(Some(u))),
    };
    json!({
        "enabled": inner.enabled,
        "status": inner.status.as_str(),
        "provider": PROVIDER,
        "publicUrl": public_url,
        "error": inner.error.clone(),
        "errorCode": inner.error_code,
        "errorDetail": inner.error_code.and(inner.error_detail.as_ref()),
        "startedAt": inner.started_at.clone(),
        "cloudflaredPath": inner.cloudflared_path.as_ref().map(|p| p.display().to_string()),
        "cloudflareLoggedIn": inner.cloudflare_logged_in,
        "lanUrl": lan_urls.first(),
        "lanUrls": lan_urls,
        "bind": bind,
        "cloudflaredAvailable": is_cloudflared_available(),
    })
}

fn ensure_logged_in_loaded(inner: &mut RemoteInner, data_dir: &Path) {
    if inner.logged_in_loaded {
        return;
    }
    inner.cloudflare_logged_in = load_cloudflare_logged_in(data_dir);
    inner.logged_in_loaded = true;
}

fn kill_child(inner: &mut RemoteInner) {
    if let Some(tx) = inner.stop_tx.take() {
        let _ = tx.send(());
    }
    if let Some(mut child) = inner.child.take() {
        let _ = child.start_kill();
    }
}

fn publish_status(status: &str) {
    crate::events::publish("remoteAccess", serde_json::json!({ "status": status }));
}

fn mark_error(
    inner: &mut RemoteInner,
    code: &'static str,
    msg: impl Into<String>,
    detail: Option<String>,
) {
    let msg = msg.into();
    inner.enabled = false;
    inner.status = RemoteStatus::Error;
    publish_status("error");
    inner.public_url = None;
    inner.error_detail = detail.clone();
    if msg.contains("ENOENT") || msg.contains("No such file") {
        inner.error_code = Some("cloudflared_not_found");
        inner.error = Some(format!(
            "cloudflared not found (expected in {}). Reinstall RE-KORD Server or set REKORD_CLOUDFLARED_BIN.",
            expected_cloudflared_install_path()
        ));
    } else {
        inner.error_code = Some(code);
        inner.error = Some(match &detail {
            Some(detail) => format!("{msg}: {detail}"),
            None => msg,
        });
    }
}

fn stop_inner() {
    let mut inner = manager().lock();
    inner.generation = inner.generation.wrapping_add(1);
    kill_child(&mut inner);
    inner.enabled = false;
    inner.status = RemoteStatus::Stopped;
    publish_status("stopped");
    inner.public_url = None;
    inner.error = None;
    inner.error_code = None;
    inner.started_at = None;
}

/// Stop the tunnel and its `cloudflared` child on hub shutdown (called by
/// `run_hub`). Idempotent; safe when no tunnel was ever started.
pub async fn shutdown() {
    let was_active = matches!(
        manager().lock().status,
        RemoteStatus::Running | RemoteStatus::Starting
    );
    stop_inner();
    if was_active {
        info!("Cloudflare tunnel stopped for shutdown");
    }
}

fn apply_found_url(generation: u64, url: String, data_dir: &Path) -> bool {
    let normalized = normalize_url_simple(&url).unwrap_or(url);
    let mut inner = manager().lock();
    if inner.generation != generation || inner.status != RemoteStatus::Starting {
        return false;
    }
    inner.status = RemoteStatus::Running;
    inner.public_url = Some(normalized.clone());
    inner.error = None;
    inner.error_code = None;
    publish_status("running");
    info!(public_url = %normalized, "Cloudflare tunnel URL ready");
    crate::diagnostics::log_activity(
        data_dir,
        crate::diagnostics::ActivityEvent::new(
            "remote",
            "tunnelUrl",
            format!("tunnel url: {normalized}"),
        )
        .params(json!({ "url": normalized })),
    );
    true
}

fn append_output(buffer: &mut String, line: &str) {
    buffer.push_str(line);
    buffer.push('\n');
    if buffer.len() > OUTPUT_BUFFER_MAX {
        *buffer = crate::ytdlp::tail_bytes(buffer, OUTPUT_BUFFER_MAX).to_string();
    }
}

fn start_tunnel(port: u16, data_dir: PathBuf, cloudflared: Option<PathBuf>) {
    let mut inner = manager().lock();
    if inner.status == RemoteStatus::Running || inner.status == RemoteStatus::Starting {
        return;
    }

    if let Ok(url) = std::env::var("REKORD_PUBLIC_URL") {
        let url = url.trim().to_string();
        if !url.is_empty() {
            let normalized = normalize_url_simple(&url).unwrap_or(url);
            inner.enabled = true;
            inner.status = RemoteStatus::Running;
            publish_status("running");
            inner.public_url = Some(normalized.clone());
            inner.error = None;
            inner.error_code = None;
            inner.started_at = Some(chrono::Utc::now().to_rfc3339());
            crate::diagnostics::log_activity(
                &data_dir,
                crate::diagnostics::ActivityEvent::new(
                    "remote",
                    "publicUrl",
                    format!("public url set: {normalized}"),
                )
                .params(json!({ "url": normalized })),
            );
            return;
        }
    }

    let Some(path) = cloudflared else {
        mark_error(
            &mut inner,
            "cloudflared_not_found",
            format!(
                "cloudflared not found (expected in {}). Reinstall RE-KORD Server.",
                expected_cloudflared_install_path()
            ),
            None,
        );
        return;
    };
    inner.cloudflared_path = Some(path.clone());
    if !path.is_file() {
        mark_error(
            &mut inner,
            "cloudflared_not_found",
            format!(
                "cloudflared not found (expected in {}). Reinstall RE-KORD Server.",
                expected_cloudflared_install_path()
            ),
            None,
        );
        return;
    }

    kill_child(&mut inner);
    inner.generation = inner.generation.wrapping_add(1);
    let generation = inner.generation;
    inner.enabled = true;
    inner.status = RemoteStatus::Starting;
    publish_status("starting");
    inner.public_url = None;
    inner.error = None;
    inner.error_code = None;
    inner.started_at = Some(chrono::Utc::now().to_rfc3339());

    let target = format!("http://127.0.0.1:{port}");
    info!(cloudflared = %path.display(), %target, "starting Cloudflare quick tunnel");

    let mut cmd = crate::child_group::command(&path);
    cmd.args(["tunnel", "--url", &target, "--no-autoupdate"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            mark_error(&mut inner, "tunnel_failed", e.to_string(), None);
            return;
        }
    };

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    inner.stop_tx = Some(stop_tx);
    inner.child = Some(child);
    drop(inner);

    crate::diagnostics::log_activity(
        &data_dir,
        crate::diagnostics::ActivityEvent::new(
            "remote",
            "startRequested",
            "cloudflared tunnel start requested",
        ),
    );

    tokio::spawn(async move {
        let mut buffer = String::new();
        let mut stop_rx = stop_rx;
        let mut stdout_lines = stdout.map(|s| BufReader::new(s).lines());
        let mut stderr_lines = stderr.map(|s| BufReader::new(s).lines());
        let deadline = tokio::time::Instant::now() + Duration::from_millis(TUNNEL_START_TIMEOUT_MS);
        let mut url_found = false;
        let failure = LastFailure::default();

        while !url_found {
            if tokio::time::Instant::now() >= deadline {
                let mut inner = manager().lock();
                if inner.generation == generation && inner.status == RemoteStatus::Starting {
                    mark_error(
                        &mut inner,
                        "tunnel_start_timeout",
                        "Tunnel start timed out: cloudflared did not return a public URL",
                        failure.take(),
                    );
                    kill_child(&mut inner);
                }
                return;
            }

            let stdout_done = stdout_lines.is_none();
            let stderr_done = stderr_lines.is_none();
            if stdout_done && stderr_done {
                let mut inner = manager().lock();
                if inner.generation == generation && inner.status == RemoteStatus::Starting {
                    mark_error(
                        &mut inner,
                        "tunnel_exited_early",
                        "Tunnel exited before it was ready",
                        failure.take(),
                    );
                    kill_child(&mut inner);
                }
                return;
            }

            tokio::select! {
                _ = &mut stop_rx => return,
                res = async {
                    match stdout_lines.as_mut() {
                        Some(lines) => lines.next_line().await,
                        None => std::future::pending().await,
                    }
                }, if !stdout_done => {
                    match res {
                        Ok(Some(line)) => {
                            failure.note(&line);
                            append_output(&mut buffer, &line);
                            if let Some(url) = extract_cloudflare_tunnel_url(&buffer) {
                                url_found = apply_found_url(generation, url, &data_dir);
                            }
                        }
                        Ok(None) => stdout_lines = None,
                        Err(e) => {
                            warn!(error = %e, "cloudflared stdout read error");
                            stdout_lines = None;
                        }
                    }
                }
                res = async {
                    match stderr_lines.as_mut() {
                        Some(lines) => lines.next_line().await,
                        None => std::future::pending().await,
                    }
                }, if !stderr_done => {
                    match res {
                        Ok(Some(line)) => {
                            failure.note(&line);
                            append_output(&mut buffer, &line);
                            if let Some(url) = extract_cloudflare_tunnel_url(&buffer) {
                                url_found = apply_found_url(generation, url, &data_dir);
                            }
                        }
                        Ok(None) => stderr_lines = None,
                        Err(e) => {
                            warn!(error = %e, "cloudflared stderr read error");
                            stderr_lines = None;
                        }
                    }
                }
            }
        }

        // cloudflared logs for as long as it runs. Somebody must keep reading: with the
        // pipe full it blocks on the next line, and the tunnel hangs while the hub still
        // shows it as up. The tasks end with the process (end of file).
        let readers = [
            stdout_lines.map(|l| tokio::spawn(drain(l.into_inner(), failure.clone()))),
            stderr_lines.map(|l| tokio::spawn(drain(l.into_inner(), failure.clone()))),
        ];

        // Wait until stop signal or process exit (never hold MutexGuard across await).
        let child_wait = async {
            let child = loop {
                let taken: Option<Option<Child>> = {
                    let mut guard = manager().lock();
                    if guard.generation != generation {
                        None
                    } else {
                        Some(guard.child.take())
                    }
                };
                match taken {
                    None => return, // superseded
                    Some(Some(child)) => break child,
                    Some(None) => tokio::time::sleep(Duration::from_millis(200)).await,
                }
            };
            let status = {
                let mut child = child;
                child.wait().await
            };
            // Its last words may still be in the pipes.
            let _ = tokio::time::timeout(
                Duration::from_secs(1),
                futures::future::join_all(readers.into_iter().flatten()),
            )
            .await;
            let mut guard = manager().lock();
            if guard.generation != generation {
                return;
            }
            if guard.enabled {
                match status {
                    Ok(_) => {
                        mark_error(&mut guard, "tunnel_exited", "Tunnel exited", failure.take())
                    }
                    Err(e) => mark_error(&mut guard, "tunnel_failed", e.to_string(), None),
                }
            } else {
                guard.status = RemoteStatus::Stopped;
                guard.public_url = None;
            }
        };

        tokio::select! {
            _ = stop_rx => {}
            _ = child_wait => {}
        }
    });
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/remote-access", get(remote_status))
        .route("/api/remote-access", get(remote_status))
        .route("/api/v1/remote-access/start", post(remote_start))
        .route("/api/remote-access/start", post(remote_start))
        .route("/api/v1/remote-access/stop", post(remote_stop))
        .route("/api/remote-access/stop", post(remote_stop))
        .route("/api/v1/remote-access/login", post(remote_login))
        .route("/api/remote-access/login", post(remote_login))
        .route("/api/v1/remote-access/logout", post(remote_logout))
        .route("/api/remote-access/logout", post(remote_logout))
}

#[derive(Debug, Deserialize, Default)]
struct AccountQuery {
    #[serde(rename = "accountId")]
    account_id: Option<String>,
}

/// Managing the tunnel changes what the host exposes to the internet, so it is
/// a machine operation.
#[allow(clippy::result_large_err)]
fn require_machine_op(
    state: &AppState,
    headers: &HeaderMap,
    q: &AccountQuery,
    peer: Option<std::net::SocketAddr>,
) -> Result<(), Response> {
    crate::perm::require_machine_op(state, headers, q.account_id.as_deref(), peer).map(|_| ())
}

async fn remote_status(
    State(state): State<AppState>,
    headers: HeaderMap,
    PeerAddr(peer): PeerAddr,
    Query(q): Query<AccountQuery>,
) -> Response {
    let cfg = state.config.lock_or_recover().clone();
    let lan = lan_urls_for_bind(cfg.bind);
    let bind = cfg.bind.to_string();
    let data_dir = cfg.data_dir.clone();
    let access = crate::perm::machine_op_status(&state, &headers, q.account_id.as_deref(), peer);
    let mut snap = {
        let mut inner = manager().lock();
        ensure_logged_in_loaded(&mut inner, &data_dir);
        snapshot_json(&inner, lan, bind)
    };
    if let Some(obj) = snap.as_object_mut() {
        obj.insert("machineAccess".into(), access);
    }
    ok(snap)
}

async fn remote_start(
    State(state): State<AppState>,
    headers: HeaderMap,
    PeerAddr(peer): PeerAddr,
    Query(q): Query<AccountQuery>,
) -> Response {
    if let Err(e) = require_machine_op(&state, &headers, &q, peer) {
        return e;
    }
    let cfg = state.config.lock_or_recover().clone();
    let port = cfg.bind.port();
    let data_dir = cfg.data_dir.clone();
    let lan = lan_urls_for_bind(cfg.bind);
    let bind = cfg.bind.to_string();
    {
        let mut inner = manager().lock();
        ensure_logged_in_loaded(&mut inner, &data_dir);
        if inner.status == RemoteStatus::Running || inner.status == RemoteStatus::Starting {
            return ok(snapshot_json(&inner, lan, bind));
        }
    }
    let cloudflared = crate::tools::resolve(
        crate::tools::Tool::Cloudflared,
        &crate::tools::ToolContext::default(),
    )
    .await;
    start_tunnel(
        port,
        data_dir,
        cloudflared.available.then_some(cloudflared.path),
    );
    let inner = manager().lock();
    if inner.status == RemoteStatus::Error
        && !is_cloudflared_available()
        && std::env::var("REKORD_PUBLIC_URL")
            .map(|s| s.trim().is_empty())
            .unwrap_or(true)
    {
        let msg = inner
            .error
            .clone()
            .unwrap_or_else(|| "cloudflared not found".into());
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({ "ok": false, "error": "cloudflared_not_found", "message": msg })),
        )
            .into_response();
    }
    ok(snapshot_json(&inner, lan, bind))
}

async fn remote_stop(
    State(state): State<AppState>,
    headers: HeaderMap,
    PeerAddr(peer): PeerAddr,
    Query(q): Query<AccountQuery>,
) -> Response {
    if let Err(e) = require_machine_op(&state, &headers, &q, peer) {
        return e;
    }
    let cfg = state.config.lock_or_recover().clone();
    let data_dir = cfg.data_dir.clone();
    let lan = lan_urls_for_bind(cfg.bind);
    let bind = cfg.bind.to_string();
    stop_inner();
    crate::diagnostics::log_activity(
        &data_dir,
        crate::diagnostics::ActivityEvent::new("remote", "stopped", "tunnel stopped"),
    );
    let mut inner = manager().lock();
    ensure_logged_in_loaded(&mut inner, &data_dir);
    ok(snapshot_json(&inner, lan, bind))
}

async fn remote_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    PeerAddr(peer): PeerAddr,
    Query(q): Query<AccountQuery>,
) -> Response {
    if let Err(e) = require_machine_op(&state, &headers, &q, peer) {
        return e;
    }
    let data_dir = state.config.lock_or_recover().data_dir.clone();
    if let Err(e) = persist_logged_in(&data_dir, true) {
        return err(StatusCode::INTERNAL_SERVER_ERROR, e);
    }
    let mut inner = manager().lock();
    inner.cloudflare_logged_in = true;
    inner.logged_in_loaded = true;
    ok(json!({
        "loginUrl": CF_DASHBOARD,
        "note": "Open the Cloudflare dashboard and complete the login.",
        "cloudflareLoggedIn": true,
    }))
}

async fn remote_logout(
    State(state): State<AppState>,
    headers: HeaderMap,
    PeerAddr(peer): PeerAddr,
    Query(q): Query<AccountQuery>,
) -> Response {
    if let Err(e) = require_machine_op(&state, &headers, &q, peer) {
        return e;
    }
    let cfg = state.config.lock_or_recover().clone();
    let data_dir = cfg.data_dir.clone();
    let lan = lan_urls_for_bind(cfg.bind);
    let bind = cfg.bind.to_string();
    stop_inner();
    if let Err(e) = persist_logged_in(&data_dir, false) {
        return err(StatusCode::INTERNAL_SERVER_ERROR, e);
    }
    let mut inner = manager().lock();
    inner.cloudflare_logged_in = false;
    inner.logged_in_loaded = true;
    crate::diagnostics::log_activity(
        &data_dir,
        crate::diagnostics::ActivityEvent::new("remote", "logout", "cloudflare logout"),
    );
    ok(snapshot_json(&inner, lan, bind))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hub_for_this_computer_only_has_no_address_for_others() {
        for bind in ["127.0.0.1:7420", "[::1]:7420"] {
            assert!(
                lan_urls_for_bind(bind.parse().unwrap()).is_empty(),
                "{bind}"
            );
        }
    }

    #[test]
    fn extracts_url_from_cloudflared_line() {
        let line = "2024-01-01 INF |  https://abc-def.trycloudflare.com";
        assert_eq!(
            extract_cloudflare_tunnel_url(line).as_deref(),
            Some("https://abc-def.trycloudflare.com")
        );
    }

    #[test]
    fn extracts_url_across_chunks() {
        let buf = "foo https://xyz-123.trycloudflare.com bar";
        assert_eq!(
            extract_cloudflare_tunnel_url(buf).as_deref(),
            Some("https://xyz-123.trycloudflare.com")
        );
    }

    fn cand(iface: &str, ip: &str) -> (String, std::net::Ipv4Addr) {
        (iface.to_string(), ip.parse().unwrap())
    }

    #[test]
    fn lan_ranking_prefers_physical_private_addresses_over_vpn() {
        let ranked = rank_lan_candidates(vec![
            cand("tun0", "10.8.0.2"),
            cand("wg0", "10.66.66.2"),
            cand("docker0", "172.17.0.1"),
            cand("veth12ab", "169.254.3.3"),
            cand("lo", "127.0.0.1"),
            cand("wlp3s0", "10.0.0.20"),
            cand("enp4s0", "192.168.1.10"),
            cand("vEthernet (WSL)", "192.168.80.1"),
            cand("NordVPN", "10.5.0.2"),
            cand("enp4s0", "192.168.1.10"),
        ]);
        let order: Vec<String> = ranked.iter().map(|c| c.addr.to_string()).collect();
        assert_eq!(order, vec!["192.168.1.10", "10.0.0.20", "192.168.80.1"]);
        assert_eq!(ranked[0].iface, "enp4s0");
    }

    #[test]
    fn lan_scores_follow_legacy_ranges() {
        let s = |ip: &str| score_lan_ipv4(ip.parse().unwrap());
        assert!(s("192.168.0.2") > s("10.1.2.3"));
        assert!(s("10.1.2.3") > s("172.20.0.1"));
        assert!(s("172.20.0.1") > s("100.64.1.1"));
        assert!(s("100.64.1.1") > s("169.254.1.1"));
        assert_eq!(s("127.0.0.1"), 0);
        assert_eq!(s("172.32.0.1"), 15);
    }

    #[test]
    fn mac_style_en_ports_count_as_physical() {
        assert_eq!(iface_bonus("en0"), Some(12));
        assert_eq!(iface_bonus("Wi-Fi"), Some(12));
        assert_eq!(iface_bonus("utun3"), None);
        assert_eq!(iface_bonus("Local Area Connection"), Some(0));
    }

    #[test]
    fn login_flag_prefers_its_own_file_over_settings() {
        let dir = std::env::temp_dir().join(format!("rekord-remote-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.json"), r#"{"cloudflareLoggedIn": true}"#).unwrap();
        assert!(load_cloudflare_logged_in(&dir));
        persist_logged_in(&dir, false).unwrap();
        assert!(!load_cloudflare_logged_in(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalize_forces_https_for_trycloudflare() {
        assert_eq!(
            normalize_url_simple("http://abc.trycloudflare.com"),
            Some("https://abc.trycloudflare.com".into())
        );
    }

    #[test]
    fn the_address_that_hands_out_tunnels_is_not_one() {
        let refused = "failed to request quick Tunnel: Post \"https://api.trycloudflare.com/tunnel\": dial tcp: lookup api.trycloudflare.com: no such host";
        assert_eq!(extract_cloudflare_tunnel_url(refused), None);
        let both = format!("{refused}\nINF |  https://made-up-words.trycloudflare.com  |");
        assert_eq!(
            extract_cloudflare_tunnel_url(&both).as_deref(),
            Some("https://made-up-words.trycloudflare.com")
        );
    }

    #[test]
    fn what_went_wrong_is_found_in_the_log() {
        assert_eq!(
            failure_line("2026-01-31T10:00:00Z ERR Failed to dial a quic connection error=\"timeout\" connIndex=0\n").as_deref(),
            Some("Failed to dial a quic connection error=\"timeout\" connIndex=0")
        );
        assert_eq!(
            failure_line("failed to request quick Tunnel: no such host").as_deref(),
            Some("failed to request quick Tunnel: no such host")
        );
        assert_eq!(
            failure_line("2026-01-31T10:00:00Z INF Registered tunnel connection"),
            None
        );
        // At every start, also when the tunnel works.
        assert_eq!(
            failure_line("2026-01-31T10:00:00Z ERR Cannot determine default origin certificate path. No file cert.pem in [~/.cloudflared]. You need to specify the origin certificate path"),
            None
        );
        let long = format!("x ERR {}", "è".repeat(400));
        assert_eq!(failure_line(&long).unwrap().len(), FAILURE_LINE_MAX);
    }

    #[test]
    fn the_kept_output_is_cut_between_characters() {
        let mut buffer = "x".to_string();
        append_output(&mut buffer, &"è".repeat(OUTPUT_BUFFER_MAX));
        assert!(buffer.len() <= OUTPUT_BUFFER_MAX);
    }

    /// The tunnel is one per process: the tests that start it take turns.
    #[cfg(unix)]
    static ONE_TUNNEL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// Runs `script` as cloudflared until the hub reports an error; returns the
    /// public address seen on the way and what the hub answers at the end.
    #[cfg(unix)]
    async fn tunnel_until_it_fails(script: &str) -> (Option<String>, serde_json::Value) {
        use std::os::unix::fs::PermissionsExt;
        let _turn = ONE_TUNNEL.lock().await;
        let dir = std::env::temp_dir().join(format!("rk-tunnel-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("stand-in");
        std::fs::write(&fake, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

        start_tunnel(1, dir.clone(), Some(fake));
        let since = std::time::Instant::now();
        let mut announced = None;
        while manager().lock().status != RemoteStatus::Error
            && since.elapsed() < Duration::from_secs(8)
        {
            let url = manager().lock().public_url.clone();
            announced = announced.or(url);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let shown = snapshot_json(&manager().lock(), vec![], String::new());
        stop_inner();
        let _ = std::fs::remove_dir_all(&dir);
        (announced, shown)
    }

    /// Without a connection cloudflared names the address it could not reach and gives up.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_tunnel_refused_says_why() {
        let why = "failed to request quick Tunnel: Post \"https://api.trycloudflare.com/tunnel\": dial tcp: no such host";
        let (announced, shown) = tunnel_until_it_fails(&format!(
            "echo '2026-01-31T10:00:00Z INF Requesting new quick Tunnel' >&2\necho '{why}' >&2\nsleep 0.5\nexit 1"
        ))
        .await;
        assert_eq!(announced, None);
        assert_eq!(shown["errorCode"], "tunnel_exited_early");
        assert_eq!(shown["errorDetail"], why);
        assert!(shown["error"].as_str().unwrap().ends_with(why), "{shown}");
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_tunnel_lost_says_why() {
        let (announced, shown) = tunnel_until_it_fails(
            "echo 'INF |  https://made-up-words.trycloudflare.com  |' >&2\nsleep 0.5\n\
             echo '2026-01-31T10:00:00Z ERR Connection terminated error=\"timeout\"' >&2\nexit 1",
        )
        .await;
        assert_eq!(
            announced.as_deref(),
            Some("https://made-up-words.trycloudflare.com")
        );
        assert_eq!(shown["errorCode"], "tunnel_exited");
        assert_eq!(
            shown["errorDetail"],
            "Connection terminated error=\"timeout\""
        );
    }

    /// cloudflared logs for as long as the tunnel is up. If nobody reads, the pipe fills
    /// (64 KiB on Linux), it blocks on its next line and the tunnel hangs: up for the
    /// hub, unreachable from outside. Started with a stand-in, never the real program.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn the_tunnel_can_log_for_ever() {
        use std::os::unix::fs::PermissionsExt;
        let _turn = ONE_TUNNEL.lock().await;
        let dir = std::env::temp_dir().join(format!("rk-tunnel-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("logged-it-all");
        let fake = dir.join("stand-in");
        // The address, then some 200 KiB of log, then proof of having got there.
        let script = [
            "#!/bin/sh",
            "echo 'INF |  https://made-up-words.trycloudflare.com  |' >&2",
            "i=0; while [ $i -lt 2600 ]; do echo \"ERR Request failed: context canceled, connIndex=0 event=$i\" >&2; echo \"line $i on the other pipe\"; i=$((i+1)); done",
            &format!("touch '{}'", marker.display()),
            "exec sleep 30",
        ]
        .join("\n");
        std::fs::write(&fake, script).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();

        start_tunnel(1, dir.clone(), Some(fake));
        let since = std::time::Instant::now();
        while !marker.exists() && since.elapsed() < Duration::from_secs(8) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let logged = marker.exists();
        stop_inner();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(logged, "blocked on its own log: nobody reads the pipe");
    }
}
