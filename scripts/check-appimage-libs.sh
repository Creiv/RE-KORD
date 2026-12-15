#!/usr/bin/env bash
# Fails if a Linux AppImage still ships libwayland-client.so.0: bundled, it shadows
# the system library and on Mesa 26 hosts WebKit aborts with EGL_BAD_PARAMETER (blank
# window, issue #121). Run by scripts/pack.sh after every AppImage build; see
# docs/development.md, "AppImage and Wayland".
set -euo pipefail

die() { echo "ERROR: $*" >&2; exit 1; }

[[ $# -ge 1 ]] || die "usage: $0 <AppImage> [AppImage...]"

for appimage in "$@"; do
  [[ -f "$appimage" ]] || die "not a file: $appimage"
  appimage="$(cd "$(dirname "$appimage")" && pwd)/$(basename "$appimage")"
  tmp="$(mktemp -d)"
  (
    cd "$tmp"
    "$appimage" --appimage-extract >/dev/null
    hits="$(find squashfs-root -name 'libwayland-client.so*' 2>/dev/null || true)"
    if [[ -n "$hits" ]]; then
      echo "$hits" >&2
      die "$appimage still ships libwayland-client: check @tauri-apps/cli (>= 2.12) and LINUXDEPLOY_EXCLUDED_LIBRARIES in pack.sh"
    fi
  )
  rm -rf "$tmp"
  echo "OK: no libwayland-client in $appimage"
done
