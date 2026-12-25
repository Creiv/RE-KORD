#!/usr/bin/env bash
# Creates the key that signs RE-KORD LITE, once and for ever: Android installs an update
# only over an app signed with the same key. Asks for a password, writes the key outside
# the repo and tells Gradle where it is (gen/android/keystore-lite.properties, not in git).
#
#   ./scripts/android-lite-key.sh
#
# The key goes to ~/rekord-keys, or to the folder in REKORD_KEYS. In another copy of the
# repo, or on another computer after copying the key there, it finds the key, asks for its
# password and only tells Gradle.
set -euo pipefail
KEYS="${REKORD_KEYS:-$HOME/rekord-keys}"
[[ "$KEYS" == /* ]] || KEYS="$PWD/$KEYS"
cd "$(dirname "$0")/.."

ANDROID_DIR="apps/client-shell/src-tauri/gen/android"
PROPS="$ANDROID_DIR/keystore-lite.properties"
KEY="$KEYS/rekord-lite.jks"
die() { echo "Error: $*" >&2; exit 1; }
# Not for the whole script: keytool would no longer read a path with accents.
plain_ascii() { local LC_ALL=C; [[ "$1" =~ ^[\!-~]+$ ]]; }
# As a value of a .properties file: Java eats backslashes, and spaces at the beginning.
escaped() {
  local value="${1//\\/\\\\}"
  [[ "$value" != [[:space:]]* ]] || value="\\$value"
  printf '%s' "$value"
}

umask 077
command -v keytool >/dev/null || die "keytool not found: it comes with a JDK (17 or newer)"
[[ ! -e "$PROPS" ]] || die "$PROPS is already there: this copy of the repo has its key"

if [[ -e "$KEY" ]]; then
  echo "$KEY is already there: it is the key of RE-KORD LITE, and only its password is needed."
  IFS= read -rsp "Password: " REKORD_PASS; echo
  export REKORD_PASS
  keytool -list -keystore "$KEY" -alias rekord-lite -storepass:env REKORD_PASS >/dev/null 2>&1 \
    || die "that password does not open it, or it is another key: nothing was written"
else
  echo "The password protects the key. Letters, digits and symbols without accents, at least 8."
  IFS= read -rsp "Password: " REKORD_PASS; echo
  [[ ${#REKORD_PASS} -ge 8 ]] || die "too short"
  plain_ascii "$REKORD_PASS" || die "only letters, digits and symbols without accents or spaces"
  IFS= read -rsp "Again:    " again; echo
  [[ "$REKORD_PASS" == "$again" ]] || die "the two are different: nothing was created"
  export REKORD_PASS
  mkdir -p "$KEYS"
  keytool -genkeypair -keystore "$KEY" -storetype PKCS12 -alias rekord-lite \
    -keyalg RSA -keysize 4096 -validity 18250 -dname "CN=RE-KORD LITE" \
    -storepass:env REKORD_PASS -keypass:env REKORD_PASS 2>/dev/null \
    || die "keytool could not create the key"
fi
printf 'storeFile=%s\nstorePassword=%s\nkeyAlias=rekord-lite\nkeyPassword=%s\n' \
  "$(escaped "$KEY")" "$(escaped "$REKORD_PASS")" "$(escaped "$REKORD_PASS")" > "$PROPS"

digest="$(keytool -list -v -keystore "$KEY" -alias rekord-lite -storepass:env REKORD_PASS 2>/dev/null \
  | sed -n 's/^.*SHA256: *//p' | head -1 | tr -d ':' | tr 'A-F' 'a-f')"
cat <<EOF

The key is ready:  $KEY
Its fingerprint:   $digest

Keep a copy of that file somewhere else too (a USB stick, a password manager) together with
its password. Without them no update of RE-KORD LITE can be published, only a new app.
EOF
