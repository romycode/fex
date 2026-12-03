#!/usr/bin/env bash
# Runs fex's keychain test against a real KWallet (kwalletd5 with its Secret Service API),
# isolated in a private D-Bus session, a temporary HOME and a virtual display. The first use
# shows KWallet's "new wallet" wizard; it is answered with xdotool (blowfish, password "fexpass").
# Needs: libkf5wallet-bin, libqca-qt5-2-plugins, xvfb, xdotool, dbus.
#   scripts/test-keychain-kwallet.sh
set -euo pipefail
cd "$(dirname "$0")/.."
cargo +1.98.1 test --locked --no-run >/dev/null
exec dbus-run-session -- bash -c '
  export HOME=$(mktemp -d) XDG_RUNTIME_DIR=$(mktemp -d); chmod 700 "$XDG_RUNTIME_DIR"
  mkdir -p "$HOME/.config"
  printf "[Wallet]\nEnabled=true\nFirst Use=false\n[org.freedesktop.secrets]\napiEnabled=true\n" > "$HOME/.config/kwalletrc"
  Xvfb :99 -screen 0 1024x768x24 >/dev/null 2>&1 & xvfb=$!
  trap "kill $xvfb" EXIT
  export DISPLAY=:99 QT_QPA_PLATFORM=xcb
  sleep 1; kwalletd5 >/dev/null 2>&1 & sleep 3
  # Create the wallet through the wizard, as a KDE user does once.
  (printf x | timeout 60 secret-tool store --label=probe app fexprobe) & store=$!
  sleep 4
  xdotool mousemove 368 335 click 1; sleep 0.3   # Classic, blowfish
  xdotool mousemove 614 500 click 1; sleep 2     # Finish
  xdotool mousemove 537 333 click 1; xdotool type --delay 40 fexpass
  xdotool key Tab; xdotool type --delay 40 fexpass; sleep 0.5; xdotool key Return
  wait $store
  cargo +1.98.1 test --locked real_keychain -- --ignored
'
