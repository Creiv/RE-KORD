#!/usr/bin/env bash
# Installs (or updates) the RE-KORD hub as a systemd service from an already
# extracted rekord-server-<version>-linux-<arch>.tar.gz package: run it from inside
# the extracted folder, with sudo.
#
#   sudo ./systemd/install.sh            installs into /opt/rekord, data in /var/lib/rekord
#   PREFIX=/srv/rekord sudo -E ./systemd/install.sh
#
# An update replaces the program files where they are and leaves the data,
# /etc/default/rekord-server and a service file changed by hand alone.
set -euo pipefail
[[ $EUID -eq 0 ]] || { echo "Must be run with sudo." >&2; exit 1; }

SRC="$(cd "$(dirname "$0")/.." && pwd)"
UNIT=/etc/systemd/system/rekord-server.service
ENVFILE=/etc/default/rekord-server

# An update stays where the first installation was told to go: with other folders in
# the service the hub could not write its own data any more.
installed() { if [[ -f "$2" ]]; then sed -n "$1" "$2" | head -n 1; fi; }
# The program may have something before it (nice, taskset), or be started without run.sh.
OLD_PREFIX="$(installed 's#^ExecStart=\(.* \)\{0,1\}\(/[^ ]*\)/\(run\.sh\|rekord-server\)\( .*\)\{0,1\}$#\2#p' "$UNIT")"
OLD_PREFIX="${OLD_PREFIX:-/opt/rekord}"
UNIT_DATA="$(installed 's#^ReadWritePaths=\(/[^ ]*\).*#\1#p' "$UNIT")"
# The variables decide where the data is: the first folder the service may write can be
# the music, if it was added by hand, and its owner is none of our business.
OLD_DATA="$(installed "s#^REKORD_DATA_DIR=[\"']\\{0,1\\}\\(/[^\"']*\\).*#\\1#p" "$ENVFILE")"
OLD_DATA="${OLD_DATA:-${UNIT_DATA:-/var/lib/rekord}}"
PREFIX="${PREFIX:-$OLD_PREFIX}"
DATA="${DATA:-$OLD_DATA}"

[[ -x "$SRC/rekord-server" ]] || { echo "Cannot find $SRC/rekord-server: run the script from the package folder." >&2; exit 1; }

if ! id rekord >/dev/null 2>&1; then
  useradd --system --home "$DATA" --shell /usr/sbin/nologin rekord
fi
mkdir -p "$PREFIX" "$DATA"
chown rekord:rekord "$DATA"

# unit <template> <program> <data>: the service file as this script writes it.
unit() { sed -e "s#/opt/rekord#$2#g" -e "s#/var/lib/rekord#$3#g" "$1"; }
settings_of() { grep -v -e '^[[:space:]]*#' -e '^[[:space:]]*$'; }
# One that does not say what the installed version had written was changed by hand (a
# music folder in ReadWritePaths, a library in /home): it stays.
UNIT_CHANGED=0
if [[ -f "$UNIT" ]]; then
  template="$OLD_PREFIX/systemd/rekord-server.service"
  [[ -f "$template" ]] || template="$SRC/systemd/rekord-server.service"
  cmp -s <(unit "$template" "$OLD_PREFIX" "$UNIT_DATA" | settings_of) <(settings_of < "$UNIT") \
    || UNIT_CHANGED=1
fi

if systemctl is-active --quiet rekord-server; then
  systemctl stop rekord-server
  RESTART=1
else
  RESTART=0
fi

# Program: replaced entirely (client-ui and admin-ui included), unless the package was
# extracted right there.
if [[ ! "$SRC" -ef "$PREFIX" ]]; then
  for item in rekord-server run.sh client-ui admin-ui bin modules.manifest.toml systemd VERSION README.txt; do
    [[ -e "$SRC/$item" ]] || continue
    rm -rf "${PREFIX:?}/$item"
    cp -a "$SRC/$item" "$PREFIX/$item"
  done
fi

if (( UNIT_CHANGED )) && [[ "$PREFIX" == "$OLD_PREFIX" && "$DATA" == "$OLD_DATA" ]]; then
  echo "$UNIT was changed by hand and stays as it is."
  echo "Changes are better kept apart from it, with: sudo systemctl edit rekord-server"
  echo "(the file of this version is $PREFIX/systemd/rekord-server.service)."
else
  if (( UNIT_CHANGED )); then
    cp -p "$UNIT" "$UNIT.old"
    echo "$UNIT was changed by hand: it is now $UNIT.old, and the new one is for $PREFIX and $DATA."
  fi
  unit "$SRC/systemd/rekord-server.service" "$PREFIX" "$DATA" > "$UNIT"
fi
if [[ ! -f "$ENVFILE" ]]; then
  sed -e "s#/opt/rekord#$PREFIX#g" -e "s#/var/lib/rekord#$DATA#g" \
    "$SRC/systemd/rekord-server.env" > "$ENVFILE"
  echo "Created $ENVFILE: check REKORD_MUSIC_ROOT and REKORD_BIND."
fi

systemctl daemon-reload
if (( RESTART )); then
  systemctl start rekord-server
else
  systemctl enable --now rekord-server
fi
systemctl --no-pager --lines=5 status rekord-server || true
echo
echo "Hub at http://<this-machine>:7420  (admin panel: /admin). Logs: journalctl -u rekord-server -f"
