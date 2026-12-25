#!/usr/bin/env bash
# Creates the key that signs RE-KORD LITE, once and for ever: Android installs an update
# only over an app signed with the same key. Asks for a password, writes the key outside
# the repo and tells Gradle where it is (gen/android/keystore-lite.properties, not in git).
#
#   ./scripts/android-lite-key.sh
#
# The key goes to ~/rekord-keys, or to the folder in REKORD_KEYS.
set -euo pipefail
cd "$(dirname "$0")/.."

ANDROID_DIR="apps/client-shell/src-tauri/gen/android"
PROPS="$ANDROID_DIR/keystore-lite.properties"
KEYS="${REKORD_KEYS:-$HOME/rekord-keys}"
KEY="$KEYS/rekord-lite.jks"
die() { echo "Error: $*" >&2; exit 1; }

command -v keytool >/dev/null || die "keytool not found: it comes with a JDK (17 or newer)"
[[ ! -e "$KEY" ]] || die "$KEY is already there: it is the key of RE-KORD LITE, and a new one could not update the app"
[[ ! -e "$PROPS" ]] || die "$PROPS is already there and names another key"

echo "The password protects the key. Letters, digits and symbols without accents, at least 8."
read -rsp "Password: " REKORD_PASS; echo
[[ ${#REKORD_PASS} -ge 8 ]] || die "too short"
LC_ALL=C
[[ "$REKORD_PASS" =~ ^[\!-~]+$ ]] || die "only letters, digits and symbols without accents or spaces"
read -rsp "Again:    " again; echo
[[ "$REKORD_PASS" == "$again" ]] || die "the two are different: nothing was created"
export REKORD_PASS

umask 077
mkdir -p "$KEYS"
keytool -genkeypair -keystore "$KEY" -storetype PKCS12 -alias rekord-lite \
  -keyalg RSA -keysize 4096 -validity 18250 -dname "CN=RE-KORD LITE" \
  -storepass:env REKORD_PASS -keypass:env REKORD_PASS 2>/dev/null \
  || die "keytool could not create the key"
escaped="${REKORD_PASS//\\/\\\\}"
printf 'storeFile=%s\nstorePassword=%s\nkeyAlias=rekord-lite\nkeyPassword=%s\n' \
  "$KEY" "$escaped" "$escaped" > "$PROPS"

digest="$(keytool -list -v -keystore "$KEY" -alias rekord-lite -storepass:env REKORD_PASS 2>/dev/null \
  | sed -n 's/^.*SHA256: *//p' | head -1 | tr -d ':' | tr 'A-F' 'a-f')"
cat <<EOF

The key is ready:  $KEY
Its fingerprint:   $digest

Now copy that file somewhere else too (a USB stick, a password manager) together with its
password. Without them no update of RE-KORD LITE can be published, only a new app.
EOF
