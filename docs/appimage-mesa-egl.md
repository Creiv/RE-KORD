# AppImage blank window on Mesa 26 (EGL_BAD_PARAMETER)

## Problem

On Arch-based distros (CachyOS, EndeavourOS, …) with **Mesa 26+**, the RE-KORD
Server/Client AppImage opens a blank window. The terminal shows:

```text
Could not create default EGL display: EGL_BAD_PARAMETER. Aborting...
```

The `.deb` package and the headless hub are unaffected. Env vars such as
`WEBKIT_DISABLE_DMABUF_RENDERER=1` or `REKORD_GDK_BACKEND=x11` do **not** fix it.

## Cause

AppImages built with `@tauri-apps/cli` **before 2.12** include
`usr/lib/libwayland-client.so.0` from the Ubuntu build image. `AppRun` puts that
directory first on `LD_LIBRARY_PATH`, so the host Mesa EGL driver
(`libEGL_mesa.so.0`) links against the old client library and fails to resolve:

- `wl_fixes_interface`
- `wl_display_create_queue_with_name`
- `wl_display_dispatch_queue_timeout`

WebKit then cannot create an EGL display and aborts.

Verified on RE-KORD Server 5.3.0 AppImage (CachyOS, Mesa 26): with the bundled
client, `ldd -r` reports the three undefined symbols; after removing
`libwayland-client.so.0` from the extracted tree, symbols resolve to the system
library and the EGL abort disappears.

Upstream context: tauri-apps/tauri#16062 (linuxdeploy update in CLI 2.12).

## Fix

1. Bump `@tauri-apps/cli` to **≥ 2.12.4** so linuxdeploy’s excludelist skips
   `libwayland-client`.
2. Set `LINUXDEPLOY_EXCLUDED_LIBRARIES=libwayland-client.so.0` in `scripts/pack.sh`
   as a safety net (honored by the newer linuxdeploy).
3. Run `scripts/check-appimage-libs.sh` after each Linux AppImage build so the
   library cannot reappear unnoticed.

## Local workaround (existing 5.3.0 AppImage)

```bash
./RE-KORD-Server-5.3.0-linux-x64.AppImage --appimage-extract
rm squashfs-root/usr/lib/libwayland-client.so.0
./squashfs-root/AppRun
```

Or use `/tmp/rekord-egl-fixed-run.sh` if the proof tree from a prior extract is
still present under `/tmp/rekord-appimage-egl-proof/`.
