#!/usr/bin/env bash
# Fail if a Linux AppImage still ships libwayland-client.so.0.
# Bundling that library breaks Mesa 26+ EGL (blank window + EGL_BAD_PARAMETER).
# See docs/appimage-mesa-egl.md.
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
      die "$appimage still contains libwayland-client — bump @tauri-apps/cli ≥ 2.12.4 / set LINUXDEPLOY_EXCLUDED_LIBRARIES"
    fi
  )
  rm -rf "$tmp"
  echo "OK: no libwayland-client in $appimage"
done
