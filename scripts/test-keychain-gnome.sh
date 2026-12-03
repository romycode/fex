#!/usr/bin/env bash
# Runs fex's keychain test against a real GNOME Keyring, isolated in a private D-Bus session
# and a temporary HOME. Needs: gnome-keyring, dbus (dbus-run-session).
#   scripts/test-keychain-gnome.sh
set -euo pipefail
cd "$(dirname "$0")/.."
cargo +1.98.1 test --locked --no-run >/dev/null
exec dbus-run-session -- bash -c '
  export HOME=$(mktemp -d) XDG_RUNTIME_DIR=$(mktemp -d); chmod 700 "$XDG_RUNTIME_DIR"
  eval "$(printf "test\n" | gnome-keyring-daemon --unlock --components=secrets)"
  eval "$(gnome-keyring-daemon --start --components=secrets)"
  cargo +1.98.1 test --locked real_keychain -- --ignored
'
