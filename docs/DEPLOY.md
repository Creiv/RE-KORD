# Deploying the RE-KORD hub

Reference for running the hub as a service: configuration, systemd, Docker, the desktop
server flavor and reverse proxies. For step-by-step installation per platform, start with
[install.md](install.md).

Every deployment exposes the web client at `http://<host>:7420/` and the admin panel at
`/admin`. Configuration is the same everywhere: `rekord-server --help` lists every flag
with its environment variable.

## Configuration

### Command-line flags

| Flag | Environment | Default | Meaning |
|---|---|---|---|
| `--bind` | `REKORD_BIND` | `0.0.0.0:7420` | Listen address. `127.0.0.1:7420` keeps the hub on this machine. An address alone means port 7420, `localhost` means `127.0.0.1`; with anything else the hub does not start. |
| `--data-dir` | `REKORD_DATA_DIR` | see below | Database, settings, accounts, caches |
| `--music-root` | `REKORD_MUSIC_ROOT` | admin panel setting (unset) | Library root. Locks the setting in the admin panel. See [Music folder](#music-folder). |
| `--client-ui` | `REKORD_CLIENT_UI` | next to the binary | Built client, served at `/` |
| `--admin-ui` | `REKORD_ADMIN_UI` | next to the binary | Built admin panel, served at `/admin` |
| `--modules-manifest` | `REKORD_MODULES_MANIFEST` | `<data dir>/modules.manifest.toml` | Module manifest (see [MODULES.md](MODULES.md)) |
| `--prevent-sleep` | `REKORD_PREVENT_SLEEP` | admin panel setting (`off`) | Keep the computer from sleeping: `off`, `always`, `when-active`. Locks the mode in the admin panel. See [Keeping the computer awake](#keeping-the-computer-awake). |
| `--restore-zip <zip>` | `REKORD_RESTORE_ZIP` | | Restore a backup ZIP (v2 legacy or v3) before serving |
| `--restore-exit` | | | Exit after `--restore-zip` |
| `--legacy-import` (`--sync-legacy-meta`) | | | Merge data from a legacy `<music root>/.kord` folder before serving; prints the report |
| `--legacy-import-dry-run` | | | With `--legacy-import`: print what would be imported, write nothing, exit |
| `--legacy-import-force` | | | With `--legacy-import`: merge again accounts already imported from the same files |
| `--legacy-import-exit` (`--sync-legacy-exit`) | | | Exit after `--legacy-import` |

The default data directory is `RE-KORD` inside the platform's data folder:
`~/.local/share/RE-KORD` on Linux, `%APPDATA%\RE-KORD` on Windows,
`~/Library/Application Support/RE-KORD` on macOS.

`--client-ui` and `--admin-ui` fall back to `client-ui/` (or `web/`) and `admin-ui/` next
to the executable, then to `apps/client-ui/dist` and `apps/server-ui/dist` in the current
directory. When no client bundle is found, the admin panel also answers on `/`.

### Music folder

The library root is either chosen in the admin panel (*Library › Music folder*) or set with
`--music-root` / `REKORD_MUSIC_ROOT`, never both at once:

- While the variable is set it decides. The panel shows the folder as locked, and
  `PUT /api/v1/library/path` answers 409 `music_root_locked_by_env`.
- A folder saved in the panel before is not lost: it stays in `settings.json`, the log says
  so at start-up, and it is used again when the hub starts without the variable. On a hub
  with none saved, the variable's folder is saved too.
- An empty variable is the same as none.
- A [restore](API.md#backup--restore) puts its files in the variable's folder, whatever path
  the backup was made with. Without the variable they go into the backup's folder if it
  exists here, otherwise into the hub's own; when both are here, into the one that has more
  of the backup's songs. The log says when the hub's was kept.

The Docker image sets `REKORD_MUSIC_ROOT=/music`, the path *inside the container*. To use
another folder of the host, change what is mounted there (`REKORD_MUSIC_HOST`), not the
variable. To choose the folder in the panel instead, among those mounted in the container,
set `REKORD_MUSIC_ROOT: ""` in `docker-compose.yml`.

### Environment only

| Variable | Default | Meaning |
|---|---|---|
| `REKORD_ACCESS_KEY` | | Shared key every client must present on `/api` and `/media` (32-256 characters `A-Z a-z 0-9 . _ ~ -`, at least 10 different, not a repeated block). Set but invalid or weak: the hub does not start. See [Access key](#access-key) |
| `REKORD_ALLOW_REMOTE_ADMIN` | `0` | `1` allows library and machine operations from non-local clients (see [SECURITY.md](../SECURITY.md)) |
| `REKORD_ALLOWED_ORIGINS` | | Extra browser origins allowed by the origin policy, comma separated (see [API.md](API.md#cors)) |
| `REKORD_PUBLIC_URL` | | Public HTTPS URL when the hub is behind your own reverse proxy. Shown and encoded in the QR code instead of a Cloudflare tunnel URL. |
| `REKORD_WATCH_LIBRARY` | `1` | `0` disables the filesystem watcher and the check for changes at start-up (rescans then run only on demand) |
| `ENABLE_YTDLP` | `1` | `0` disables Studio downloads |
| `YTDLP_PATH` | | yt-dlp executable |
| `REKORD_FFMPEG` | | ffmpeg executable (`FFMPEG_PATH` and `REKORD_FFMPEG_BIN` are also accepted) |
| `REKORD_CLOUDFLARED_BIN` | | cloudflared executable |
| `REKORD_TOOLS_DIR` | | Extra folder searched for the three tools |
| `REKORD_YTDLP_COOKIES` | | YouTube cookies file for yt-dlp; locks the setting in the admin panel |
| `REKORD_YTDLP_JS_RUNTIME` | auto | JavaScript runtime passed to yt-dlp: `<name>:<path>` (`quickjs`, `deno`, `node`, `bun`), an absolute path, a name looked up on `PATH`, or `none` |
| `REKORD_YTDLP_JS_BIN` | | The bundled runtime (`qjs`); set by `run.sh`, the desktop app and the Docker image |
| `REKORD_DISCOGS_TOKEN` | | Discogs personal token; locks the setting in the admin panel |
| `LASTFM_API_KEY` | | Adds Last.fm biographies to curiosità searches |
| `THEAUDIODB_API_KEY` | public test key | TheAudioDB key |
| `REKORD_SKIP_LEGACY_IMPORT` | | `1` disables the automatic one-time import of a legacy `.kord` folder |
| `REKORD_SKIP_LEGACY_CONFIG_IMPORT` | | `1` disables the one-time import of legacy credentials (Discogs token, YouTube cookies) |
| `RUST_LOG` | `info,tower_http=info,lofty=error` | Log filter |

### External tools

| Tool | Used for | Required |
|---|---|---|
| ffmpeg | Cast transcodes, FLAC copies of WMA/AIFF/ALAC, durations of WMA/WebM, previews | Recommended |
| yt-dlp | Studio downloads and Discover previews | Optional |
| QuickJS-ng (`qjs`) | The JavaScript runtime yt-dlp needs for YouTube | With yt-dlp |
| cloudflared | The remote-access tunnel | Optional |

The Server packages and the Docker image include all of them, downloaded from the official
releases at pinned versions and checked against `scripts/third-party.sha256` (QuickJS-ng's
MIT license is in `bin/qjs-LICENSE.txt`, ffmpeg's LGPL in `bin/ffmpeg-LICENSE.txt`). Each tool is
looked up in the configured path, the bundled copies and `PATH`; when several exist the
newest version wins. The admin panel's *Diagnostics* page and `GET /api/v1/diagnostics`
show which copy is in use. The details are in [API.md](API.md#tools-yt-dlp-ffmpeg-cloudflared).

yt-dlp can be updated without reinstalling (client: *Settings › System › Update yt-dlp*,
or `POST /api/v1/tools/ytdlp/update`): the hub downloads the latest official release,
verifies its checksum and installs it in `<data dir>/tools/`.

The hub does not read the yt-dlp configuration files of the user it runs as
(`~/.config/yt-dlp/config`, `/etc/yt-dlp.conf`): options meant for the terminal, such as `-P`,
would send the downloads outside the library. Cookies are set in the admin panel or with
`REKORD_YTDLP_COOKIES`; for a proxy set `HTTPS_PROXY` in the hub's environment.

YouTube refuses yt-dlp without a JavaScript runtime ("The page needs to be reloaded").
The hub picks one in this order and passes it as `--js-runtimes <name>:<path>` to every
yt-dlp run: `REKORD_YTDLP_JS_RUNTIME`; the bundled `qjs` (`REKORD_YTDLP_JS_BIN`, or `qjs`
next to the bundled tools or `YTDLP_PATH`); then deno, node or bun on `PATH`; then deno, bun
or node in `~/.deno/bin`, `~/.bun/bin`, nvm's newest node, `/usr/local/bin` and
`/opt/homebrew/bin` (Windows: `%USERPROFILE%\.deno\bin`, `%USERPROFILE%\.bun\bin`,
`%ProgramFiles%\nodejs`); finally any other `qjs`. The bundled QuickJS comes first because
it is pinned, verified and updated with RE-KORD, so downloads do not depend on the patch
level of a node installed on the machine; an installed runtime is used only without it (or
when the setting names it). Runtimes from `PATH` or those folders must meet the minimum
version: Deno 2.3, Bun 1.2.11, and for Node.js the October 2026 security releases (22.23.4,
24.22.1, 26.12.1; older or end-of-life lines are skipped). *Diagnostics* shows the choice
(`binaries.jsRuntime`). QuickJS is slower than Deno or Node (about 7 s against 3 s per
YouTube video on a laptop) but is a 2.5 MB static file; set `REKORD_YTDLP_JS_RUNTIME=node`
(or `deno`, `bun`) to prefer a runtime you keep up to date yourself.

## Linux, systemd

```bash
tar -xzf RE-KORD-Server-6.0.0-linux-x64-headless.tar.gz
cd RE-KORD-Server-6.0.0-linux-x64-headless
sudo ./systemd/install.sh            # /opt/rekord, data in /var/lib/rekord, user "rekord"
sudoedit /etc/default/rekord-server  # REKORD_MUSIC_ROOT, REKORD_BIND, ...
sudo systemctl restart rekord-server
journalctl -u rekord-server -f
```

To build the package yourself: `pnpm pack:linux:server` writes it to `release/linux/`.

`install.sh` creates the `rekord` system user, copies the program to `/opt/rekord`
(`PREFIX` overrides it), installs `rekord-server.service` and, the first time only,
`/etc/default/rekord-server` (`DATA` overrides `/var/lib/rekord`). Running it again from a
newer package stops the service, replaces the program files and starts it again, in the same
folders (`PREFIX` and `DATA` need not be repeated); data, `/etc/default/rekord-server` and a
`rekord-server.service` changed by hand are kept. What you add with
`sudo systemctl edit rekord-server` lives in a file of its own, which no update touches.

The unit is hardened (`ProtectSystem=strict`, `ProtectHome=read-only`, `NoNewPrivileges`,
`PrivateTmp`, `PrivateDevices`, kernel protections) and may only write `/var/lib/rekord`.

- **Add your music folder to `ReadWritePaths=`** (`sudo systemctl edit rekord-server`) if
  you use Studio, cover downloads or deletions.
- For a library under `/home`, also set `ProtectHome=false`.
- The service stops with `SIGTERM` and closes the database cleanly (timeout 20 s).
- To let the service keep the computer awake, install the polkit rule:
  `sudo cp systemd/50-rekord-power.rules /etc/polkit-1/rules.d/` (see
  [Keeping the computer awake](#keeping-the-computer-awake)).

Manual installation without the script: the steps are in the header of
`scripts/linux/rekord-server.service`.

## Docker

```bash
curl -O https://raw.githubusercontent.com/Creiv/RE-KORD/main/docker-compose.yml
REKORD_MUSIC_HOST=/path/to/Music docker compose up -d
docker compose logs -f
```

Compose pulls `ghcr.io/creiv/re-kord:latest`, published for amd64 and arm64 by the
*Build Docker Image* workflow (`.github/workflows/docker.yml`) at every full release. Tags:
`latest`, the version (`6.0.0`) and the release tag (`v6.0`); pin one in the compose file to
stay on a release. Only a release moves `latest`: a run by hand from the Actions tab publishes
the older release named in its *tag* field (run it from `main`), or a branch under the
branch's name. Update with
`docker compose pull && docker compose up -d`. To build locally instead, uncomment `build:`
in `docker-compose.yml` and add `--build`.

The multi-stage `Dockerfile` builds the UIs with pnpm and `rekord-server` in release mode,
fetches yt-dlp, QuickJS-ng and cloudflared at pinned versions with checksum verification, and runs on
`debian:bookworm-slim` with ffmpeg and tini. The image runs as a non-root user (uid
10001), declares the volumes `/data` and `/music`, and has a `HEALTHCHECK` on
`/api/v1/health`. The build arguments `YTDLP_VERSION`, `QJS_VERSION` and `CLOUDFLARED_VERSION` override
the pinned versions. `amd64` and `arm64` are supported.

The compose file has a second, one-shot service (`rekord-folders`): Docker creates missing
host folders as root, and before the hub starts it hands the empty ones over to the hub's
user. With `docker run` do it yourself: `sudo chown 10001:10001 <data folder>`.

`docker-compose.yml` settings: `REKORD_PORT`, `REKORD_DATA_HOST`, `REKORD_MUSIC_HOST`,
`REKORD_UID` / `REKORD_GID` (who the hub runs as, 10001 by default),
`REKORD_ALLOW_REMOTE_ADMIN` and `TZ`, read from the environment or from a `.env` file. Other
variables (`REKORD_ACCESS_KEY`, `REKORD_ALLOWED_ORIGINS`, `REKORD_PUBLIC_URL`,
`REKORD_YTDLP_COOKIES`, ...) are listed, commented out, in the compose file.

Sleep prevention is not available inside a container (no systemd-logind); run the hub
directly on the host if the machine must stay awake.

Inside a container no request is local, so machine operations need either
`docker exec rekord curl -X POST http://127.0.0.1:7420/api/v1/library/scan`, or
`REKORD_ALLOW_REMOTE_ADMIN=1` on a trusted network.

## Windows and macOS (portable hub)

- **Windows**: `RE-KORD-Server-<v>-windows-x64.zip` (`pnpm pack:win:server`) is a folder
  with `RE-KORD Server.exe`, the UIs and the tools. No installer: extract and run. Allow the
  firewall prompt for private networks so phones can reach port 7420.
- **macOS** (experimental, build it on a Mac): `pnpm pack:macos` produces
  `rekord-server-<v>-macos-<arch>.tar.gz` (start it with `run.sh`) and a client `.dmg`.
  Data goes to `~/Library/Application Support/RE-KORD`. `bash scripts/pack-macos.sh --help`
  lists the options.

## Desktop server flavor

**RE-KORD Server** is the desktop client with the hub embedded (cargo feature `hub` of
`rekord-client`), the successor of the legacy Electron "Server" app:

```bash
pnpm build:client:server-flavor     # tauri build --features hub --config src-tauri/tauri.hub.conf.json
pnpm dev:client:server-flavor
```

- Separate identifier (`app.rekord.server`) and product name: it installs next to the
  plain client.
- At start-up it runs `rekord_core::desktop_hub::run` on its own thread and runtime. On exit it
  asks the hub to shut down gracefully (up to 8 s).
- Configuration: `hub.json` in the app's data folder (`~/.local/share/app.rekord.server/`
  on Linux, `%APPDATA%\app.rekord.server\` on Windows), written on first start:
  `{ "enabled": true, "bind": "0.0.0.0:7420", "dataDir": null }`. Hub data defaults to
  the `hub/` folder next to it. Environment variables win over the file:
  `REKORD_EMBEDDED_HUB=0` (disable the hub), `REKORD_BIND`, `REKORD_DATA_DIR`. A file or an
  address that cannot be read never turns into the defaults (another data folder, a hub open
  to the network): the hub does not start. In JSON a Windows path is written with double
  backslashes: `"dataDir": "D:\\RE-KORD\\hub"`.
- When the hub does not start, the window says why (settings file, address, port, data
  folder, access key).
- Log: `hub.log` next to `hub.json`, with the previous one in `hub.log.old` (1 MB each at
  most). Its warnings and errors are also in the admin panel, *Diagnostics*. `RUST_LOG`
  works here too.
- The admin panel and the web client are bundled as resources and served on `/admin` and
  `/`, so phones and browsers on the LAN can use the hub without installing anything.
- The bundled `bin/` tools are picked up automatically unless `YTDLP_PATH`,
  `REKORD_YTDLP_JS_BIN`, `REKORD_CLOUDFLARED_BIN` or `REKORD_FFMPEG` are already set.
- If another hub already has port 7420 (a standalone `rekord-server`), the embedded one does
  not start and the window connects to that hub. Any other program on the port is reported.
- Sleep prevention is set in the admin panel; `REKORD_PREVENT_SLEEP` works here too.
- Desktop only: the feature and its dependencies do not exist on Android.

## Keeping the computer awake

A hub on a PC that suspends (or idles into sleep) is unreachable until someone wakes it.
The admin panel's **Network › Power › "Prevent sleep"** (`GET/PUT /api/v1/system/power`)
blocks **system sleep** only; the display may still turn off and lock.

| Mode | When the lock is held |
|---|---|
| `off` (default) | Never. No process, timer or task runs. |
| `always` | While the hub serves. |
| `when-active` (`whenActive` in the API) | While a stream (media, transcode, podcast, preview) is sent, a scan / job / download runs, or requests arrive through the Cloudflare tunnel, plus a grace period after the last activity (10 min by default, 1–120). |

For a headless hub, `--prevent-sleep <mode>` or `REKORD_PREVENT_SLEEP=<mode>` sets the
mode at start-up and locks it in the admin panel (the grace period and the lid option stay
editable there). Changes from the panel apply at once and are saved in `settings.json`.

How it is done:

- **Linux**: a systemd-logind block inhibitor (`systemd-inhibit --what=sleep:idle`, shown by
  `systemd-inhibit --list` as "RE-KORD"). The helper reads a pipe from the hub, so it ends
  with the hub, also when the hub is killed. In a GNOME session the hub also takes GNOME's
  suspend inhibitor (`gnome-session-inhibit --inhibit suspend`), because GNOME's automatic
  suspend only looks at its own inhibitors. Without systemd (other init systems, Docker
  containers) the panel reports "not available".
  - **Lid** (optional, `keepAwakeLidClosed`): a second inhibitor, `handle-lid-switch`, so
    closing a laptop lid does not suspend it. A closed laptop in a bag can overheat. If
    polkit refuses it, sleep stays blocked and the panel shows the refusal.
  - **System service**: a service has no login session, and logind's default policy
    refuses its sleep inhibitor. Install `scripts/linux/50-rekord-power.rules` (in the
    headless package: `systemd/50-rekord-power.rules`) into `/etc/polkit-1/rules.d/`; it
    allows the inhibitors for the user `rekord` only. Without it the panel shows "the
    system refused the lock (polkit)".
- **Windows**: `SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED)` on a dedicated
  thread (`powercfg /requests` lists it under SYSTEM). It prevents idle sleep; closing the
  lid or choosing Sleep still follows the power plan.
- **macOS** (experimental): `caffeinate -i -w <hub pid>`.

## Access key

The hub can ask every client for a shared key (model and trade-offs in
[SECURITY.md](../SECURITY.md#optional-access-key), wire format in
[API.md](API.md#access-key)). Use it whenever the hub is reachable from outside the LAN.

The simplest way is the admin panel: **Network › Access key › "Generate"**, then **"Set the
key"**. The panel keeps the key in that browser; every other device asks for it on its next
request (scan the panel's QR with *Include the access key in the QR* on, or type it). Only the key's
SHA-256 digest is saved (`settings.json` → `access_key_sha256`), and it survives restarts
and backups. Setting, replacing and removing it are machine operations.

`REKORD_ACCESS_KEY` does the same from the environment, for headless and Docker hubs; when
it is set it wins over the panel's key and the panel can only show that.

Generate a key (32 to 256 characters from `A-Z a-z 0-9 . _ ~ -`, at least 10 different
characters, not a short block repeated):

```bash
openssl rand -hex 32
```

Set it like any other variable:

- **systemd:** add `REKORD_ACCESS_KEY=<key>` to `/etc/default/rekord-server` (readable by
  root only: `sudo chmod 600 /etc/default/rekord-server`), then
  `sudo systemctl restart rekord-server`.
- **Docker:** uncomment `REKORD_ACCESS_KEY` in `docker-compose.yml` and put the value in a
  `.env` file next to it (`chmod 600 .env`), not in the compose file.
- **`rekord-server` by hand:** `REKORD_ACCESS_KEY=<key> ./rekord-server`.
- **Desktop server flavor:** set the variable in the environment that starts the app.

A passphrase of several random words joined by `-` works too, as long as it reaches 32
characters (do not reuse an example from any documentation). If the variable is set but empty, invalid or weak, the hub refuses to start
and prints why (`REKORD_ACCESS_KEY must be at least 32 characters long`,
`REKORD_ACCESS_KEY is too weak: ...`, always with the advice to use `openssl rand -hex 32`);
the value is never printed.

Wrong keys: after five distinct wrong keys within a minute from one address, that address
gets `429` for every further wrong key during 60 seconds. The right key always gets in, so
the clients behind one proxy or Docker's bridge (all one address to the hub) cannot lock
each other out. The proxy needs no forwarding header for this.
The embedded hub of the desktop server flavor does not start either, and the connect screen
reports the error. Rotate the key by changing it and restarting: every client asks again.

Clients ask for the key on first connection (or scan the admin panel's QR with
*Include the access key in the QR* turned on). In Docker, machine operations from the host need the header:
`docker exec rekord curl -H "X-Rekord-Access-Key: <key>" -X POST http://127.0.0.1:7420/api/v1/library/scan`.

### HTTPS is mandatory remotely

Over plain HTTP the key travels in clear text, in headers and in media URLs. Expose the hub
only through the Cloudflare tunnel or an HTTPS reverse proxy. On the LAN the hub speaks plain
HTTP: the key protects against other people on the network only if they cannot read your
traffic.

### Replacing the proxy's Basic Auth

Basic Auth in front of the hub breaks the desktop and Android apps: their pages run on
`tauri://localhost` / `http://tauri.localhost`, so every call is cross-origin and the
WebView cannot answer the authentication challenge (and `<audio>` / `<img>` cannot send
credentials). Remove Basic Auth from the hub's site and let the access key do that job:

- nginx: delete the `auth_basic` / `auth_basic_user_file` lines from the hub's `location`
  (or write `auth_basic off;` there if they are inherited from the `server` block);
- Caddy: delete the `basic_auth` (`basicauth` in older versions) block from the hub's site.

### Keeping the key out of proxy logs

Media URLs carry `accessKey=` in the query string, and the default access-log formats record
it. The hub itself only logs paths.

nginx: log `$uri` (path only) instead of `$request` / `$request_uri`:

```nginx
log_format rekord '$remote_addr - [$time_local] "$request_method $uri $server_protocol" '
                  '$status $body_bytes_sent';
server {
    # ...
    access_log /var/log/nginx/rekord.access.log rekord;
}
```

Caddy (example; check it against your Caddy version): remove the parameter from the logged URI:

```
music.example.org {
    log {
        # Explicit form: also valid on Caddy 2.x releases where `wrap` and
        # `fields` are still required (newer releases accept them as well).
        format filter {
            wrap console
            fields {
                request>uri query {
                    delete accessKey
                }
            }
        }
    }
    reverse_proxy 127.0.0.1:7420 {
        flush_interval -1
    }
}
```

The Cloudflare tunnel terminates TLS at Cloudflare, which therefore sees full URLs,
`accessKey` included; prefer your own HTTPS proxy if that matters to you.

### Cast

Chromecast receivers cannot send headers, so the stream and cover URLs given to them carry
the key. The key reaches the Cast device and the receiver app running on it; the client
warns before casting.

## Reverse proxy and HTTPS

Any reverse proxy works. Requirements:

- Pass `Range` headers through and do not buffer streaming responses (audio, NDJSON
  download progress).
- Allow large uploads: a backup carries the library's covers, and restoring one sends it
  all in one request. Raise the proxy's limit above the size of yours.
- If the public origin differs from the `Host` the hub sees, add it to
  `REKORD_ALLOWED_ORIGINS`. Set `REKORD_PUBLIC_URL` so the client shows and encodes that
  URL.
- Requests carrying `X-Forwarded-For` and similar headers are never local, so machine
  operations through the proxy need `REKORD_ALLOW_REMOTE_ADMIN=1`.
- Do not strip the CORS headers: the desktop and Android apps call the hub from another
  origin.
- Do not put Basic Auth in front of the hub, and keep `accessKey` query parameters out of
  the access log: see [Access key](#access-key).

Over HTTPS the web client can be installed as a PWA, and the Google Cast web sender
works in Chrome.

Example for Caddy:

```
music.example.org {
    reverse_proxy 127.0.0.1:7420 {
        flush_interval -1
    }
    request_body {
        max_size 4GB
    }
}
```
