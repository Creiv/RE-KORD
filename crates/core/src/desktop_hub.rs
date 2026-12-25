//! The hub of the desktop app (RE-KORD Server): its settings file, the address
//! it listens on, and why it did not start. The app has no terminal, so
//! whatever goes wrong here has to reach its window and its log. Kept out of
//! the shell, where it could not be tested.

use crate::{prepare_hub_state, run_prepared_hub, HubOptions};
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tracing::{error, info};

/// Reachable on the local network, like the 5.0 app.
const DEFAULT_BIND: &str = "0.0.0.0:7420";
const DEFAULT_PORT: u16 = 7420;
const CONFIG_FILE: &str = "hub.json";
/// Next to `hub.json`, not in the hub's own data folder: that one may be what
/// is wrong.
pub const LOG_FILE: &str = "hub.log";

/// Why there is no hub, for the window: a code it translates and the fact that
/// goes with it (a path, an address, what the system said). Never a secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StartError {
    pub code: &'static str,
    pub detail: String,
}

impl StartError {
    /// `REKORD_ACCESS_KEY` is set and cannot be used.
    pub const ACCESS_KEY: &'static str = "access_key_config";
    /// `hub.json` cannot be read.
    pub const CONFIG: &'static str = "hub_config";
    /// Not an address, or one this computer cannot listen on.
    pub const ADDRESS: &'static str = "hub_address";
    /// Another program has the port.
    pub const PORT: &'static str = "port_in_use";
    /// The data folder, or something in it, cannot be used.
    pub const DATA: &'static str = "data_dir";
    /// No room left where the hub keeps its data.
    pub const DISK_FULL: &'static str = "disk_full";
    /// The library database is there and cannot be read.
    pub const DATABASE: &'static str = "database";
    pub const OTHER: &'static str = "hub_failed";

    /// Logged on the spot: the window may never ask.
    pub fn new(code: &'static str, detail: impl Into<String>) -> Self {
        let detail = detail.into();
        error!(code, %detail, "the hub of this app did not start");
        Self { code, detail }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HubFile {
    #[serde(default = "enabled_by_default")]
    enabled: bool,
    #[serde(default)]
    bind: Option<String>,
    #[serde(default)]
    data_dir: Option<PathBuf>,
}

fn enabled_by_default() -> bool {
    true
}

impl Default for HubFile {
    fn default() -> Self {
        Self {
            enabled: true,
            bind: Some(DEFAULT_BIND.into()),
            data_dir: None,
        }
    }
}

/// `hub.json`, written with the defaults when there is none: whoever wants to
/// change the port or the folder finds it ready. One that cannot be read is an
/// error. Going on with the defaults opened an empty library in another folder,
/// and a private hub to the whole network.
fn read_hub_file(app_data: &Path) -> Result<HubFile, String> {
    let path = app_data.join(CONFIG_FILE);
    let unreadable = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    match std::fs::read_to_string(&path) {
        // Windows' Notepad may start the file with a byte order mark.
        Ok(raw) => {
            serde_json::from_str(raw.trim_start_matches('\u{feff}')).map_err(|e| unreadable(&e))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let file = HubFile::default();
            if std::fs::create_dir_all(app_data).is_ok() {
                if let Ok(raw) = serde_json::to_string_pretty(&file) {
                    let _ = std::fs::write(&path, raw);
                }
            }
            Ok(file)
        }
        Err(e) => Err(unreadable(&e)),
    }
}

/// An address to listen on: `ip:port`, an address alone (port 7420) or
/// `localhost`. `None` for anything else, never a wider address than asked.
pub fn parse_bind(raw: &str) -> Option<SocketAddr> {
    let raw = raw.trim();
    if let Ok(addr) = raw.parse() {
        return Some(addr);
    }
    if let Ok(ip) = raw.parse::<IpAddr>() {
        return Some((ip, DEFAULT_PORT).into());
    }
    let (host, port) = match raw.split_once(':') {
        Some((host, port)) => (host, port.parse().ok()?),
        None => (raw, DEFAULT_PORT),
    };
    host.eq_ignore_ascii_case("localhost")
        .then(|| (Ipv4Addr::LOCALHOST, port).into())
}

/// Where the hub listens and keeps its data, from the variables (`env`: same
/// names as `rekord-server`), then `hub.json` in `app_data`, then the defaults.
/// `Ok(None)`: switched off.
pub fn settings(
    app_data: &Path,
    env: impl Fn(&str) -> Option<String>,
) -> Result<Option<(SocketAddr, PathBuf)>, StartError> {
    let filled = |v: String| Some(v.trim().to_string()).filter(|v| !v.is_empty());
    let env = |key: &str| env(key).and_then(filled);
    let switch = env("REKORD_EMBEDDED_HUB").map(|v| !matches!(v.as_str(), "0" | "false" | "off"));
    if switch == Some(false) {
        return Ok(None);
    }
    let file = read_hub_file(app_data).map_err(|e| StartError::new(StartError::CONFIG, e))?;
    if !switch.unwrap_or(file.enabled) {
        return Ok(None);
    }
    let bind = env("REKORD_BIND")
        .or_else(|| file.bind.and_then(filled))
        .unwrap_or_else(|| DEFAULT_BIND.into());
    let bind = parse_bind(&bind).ok_or_else(|| StartError::new(StartError::ADDRESS, bind))?;
    let data_dir = env("REKORD_DATA_DIR")
        .map(PathBuf::from)
        .or(file.data_dir.filter(|d| !d.as_os_str().is_empty()))
        .unwrap_or_else(|| app_data.join("hub"));
    Ok(Some((bind, data_dir)))
}

/// [`crate::run_hub`] for the app: a hub that cannot start says why. A port
/// taken by another hub is no error, the window uses that one.
pub async fn run(
    opts: HubOptions,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> Result<(), StartError> {
    if let Err(e) = crate::access_key::gate_from_env() {
        // The message never contains the key.
        return Err(StartError::new(StartError::ACCESS_KEY, e.to_string()));
    }
    let state = prepare_hub_state(&opts, None, None)
        .map_err(|e| StartError::new(StartError::DATA, format!("{e:#}")))?;
    let addr = opts.bind;
    let Err(e) = run_prepared_hub(state, opts, shutdown).await else {
        return Ok(());
    };
    let Some(io) = e.downcast_ref::<io::Error>() else {
        return Err(StartError::new(StartError::OTHER, format!("{e:#}")));
    };
    if io.kind() == io::ErrorKind::AddrInUse {
        if is_hub(addr).await {
            info!(%addr, "a hub is already running here: the window uses that one");
            return Ok(());
        }
        return Err(StartError::new(StartError::PORT, addr.port().to_string()));
    }
    Err(StartError::new(
        StartError::ADDRESS,
        format!("{addr}: {io}"),
    ))
}

/// Whether what listens on `addr` is a RE-KORD hub.
async fn is_hub(addr: SocketAddr) -> bool {
    let ip: IpAddr = match addr.ip() {
        IpAddr::V4(ip) if ip.is_unspecified() => Ipv4Addr::LOCALHOST.into(),
        IpAddr::V6(ip) if ip.is_unspecified() => Ipv6Addr::LOCALHOST.into(),
        ip => ip,
    };
    let url = format!("http://{}/api/v1/health", SocketAddr::new(ip, addr.port()));
    let ask = async {
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()?;
        client
            .get(url)
            .send()
            .await?
            .json::<serde_json::Value>()
            .await
    };
    ask.await.is_ok_and(|health| health["service"] == "RE-KORD")
}

#[cfg(test)]
mod tests {
    use super::*;

    struct AppData(PathBuf);

    impl AppData {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("rk-desktop-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn with(hub_json: &str) -> Self {
            let this = Self::new();
            std::fs::write(this.0.join(CONFIG_FILE), hub_json).unwrap();
            this
        }

        fn settings(
            &self,
            env: &[(&str, &str)],
        ) -> Result<Option<(SocketAddr, PathBuf)>, StartError> {
            settings(&self.0, |key| {
                let found = env.iter().find(|(k, _)| *k == key);
                found.map(|(_, v)| v.to_string())
            })
        }

        fn bind(&self, env: &[(&str, &str)]) -> String {
            self.settings(env).unwrap().unwrap().0.to_string()
        }
    }

    impl Drop for AppData {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn an_address_is_never_widened() {
        for (raw, addr) in [
            ("0.0.0.0:7420", "0.0.0.0:7420"),
            (" 127.0.0.1:8000 ", "127.0.0.1:8000"),
            ("127.0.0.1", "127.0.0.1:7420"),
            ("localhost", "127.0.0.1:7420"),
            ("Localhost:7420", "127.0.0.1:7420"),
            ("192.168.1.20", "192.168.1.20:7420"),
            ("::1", "[::1]:7420"),
            ("[::1]:80", "[::1]:80"),
        ] {
            assert_eq!(parse_bind(raw).unwrap().to_string(), addr, "{raw}");
        }
        for raw in [
            "",
            "7420",
            ":7420",
            "127.0.0.1:",
            "127.0.0.1:abc",
            "127.0.0.1:99999",
            "127.0.0,1:7420",
            "localhost:",
            "my-pc:7420",
            "http://127.0.0.1:7420",
        ] {
            assert_eq!(parse_bind(raw), None, "{raw}");
        }
    }

    #[test]
    fn a_mistyped_address_stops_the_hub_instead_of_opening_it() {
        let app = AppData::with(r#"{ "bind": "127.0.0.1" }"#);
        assert_eq!(app.bind(&[]), "127.0.0.1:7420");
        assert_eq!(
            app.bind(&[("REKORD_BIND", "localhost:7430")]),
            "127.0.0.1:7430"
        );
        let err = app
            .settings(&[("REKORD_BIND", "127.0.0,1:7420")])
            .unwrap_err();
        assert_eq!((err.code, &*err.detail), ("hub_address", "127.0.0,1:7420"));

        let app = AppData::with(r#"{ "bind": "loopback" }"#);
        assert_eq!(app.settings(&[]).unwrap_err().code, "hub_address");
        // Nothing asked, in the file or in the variable: the default.
        let app = AppData::with(r#"{ "bind": "", "dataDir": "" }"#);
        let (bind, data_dir) = app.settings(&[("REKORD_BIND", " ")]).unwrap().unwrap();
        assert_eq!(bind.to_string(), DEFAULT_BIND);
        assert_eq!(data_dir, app.0.join("hub"));
    }

    #[test]
    fn a_settings_file_that_cannot_be_read_is_reported() {
        // A Windows path as copied from the Explorer.
        let app = AppData::with(r#"{ "dataDir": "D:\Music\hub" }"#);
        let err = app.settings(&[]).unwrap_err();
        assert_eq!(err.code, "hub_config");
        assert!(
            err.detail.contains("hub.json") && err.detail.contains("line 1"),
            "{err:?}"
        );
        // Not replaced: there is something to correct in it.
        let kept = std::fs::read_to_string(app.0.join(CONFIG_FILE)).unwrap();
        assert!(kept.contains("Music"));
        // Switched off, it does not matter.
        assert_eq!(app.settings(&[("REKORD_EMBEDDED_HUB", "0")]), Ok(None));

        let app = AppData::with("\u{feff}{ \"bind\": \"127.0.0.1:7421\" }");
        assert_eq!(app.bind(&[]), "127.0.0.1:7421");
    }

    #[test]
    fn the_first_start_writes_the_file_and_the_variables_win() {
        let app = AppData::new();
        let data_dir = app.0.join("hub");
        let first = app.settings(&[]).unwrap().unwrap();
        assert_eq!(first, (DEFAULT_BIND.parse().unwrap(), data_dir));
        let written: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(app.0.join(CONFIG_FILE)).unwrap())
                .unwrap();
        assert_eq!(
            written,
            serde_json::json!({ "enabled": true, "bind": DEFAULT_BIND, "dataDir": null })
        );
        assert_eq!(app.settings(&[]).unwrap().unwrap(), first);

        let app = AppData::with(r#"{ "enabled": false, "dataDir": "/srv/hub" }"#);
        assert_eq!(app.settings(&[]), Ok(None));
        let on = ("REKORD_EMBEDDED_HUB", "1");
        assert_eq!(
            app.settings(&[on]).unwrap().unwrap().1,
            Path::new("/srv/hub")
        );
        let env = [on, ("REKORD_DATA_DIR", "/srv/other")];
        assert_eq!(
            app.settings(&env).unwrap().unwrap().1,
            Path::new("/srv/other")
        );
    }
}
