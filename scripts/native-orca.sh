#!/usr/bin/env bash
# Ubuntu 24.04 with Orca, Xvfb, Openbox and a built SDK matching the unpacked package.
# Usage: bash scripts/native-orca.sh candidate/core-linux-x64 evidence/orca
set -euo pipefail
test "$#" -eq 2
umask 077
sandbox=$(mktemp -d)
trap 'rm -rf "$sandbox"' EXIT
export HOME="$sandbox" XDG_RUNTIME_DIR="$sandbox/run" GSETTINGS_BACKEND=memory
mkdir "$XDG_RUNTIME_DIR"
unset XDG_CONFIG_HOME XDG_CACHE_HOME XDG_DATA_HOME XDG_STATE_HOME AT_SPI_BUS_ADDRESS WAYLAND_DISPLAY
export LC_ALL=en_US.UTF-8 XDG_SESSION_TYPE=x11
export KRATE_ORCA_LOG="$sandbox/orca.log" KRATE_ON_DISPLAY=1 KRATE_KEYBOARD_ENGINE=native
export KRATE_KEYBOARD_PACKAGES="${KRATE_KEYBOARD_PACKAGES:-$PWD/packages}"
export KRATE_ORCA_VERSION=$(dpkg-query -W -f='${Version}' orca)
echo "Orca $KRATE_ORCA_VERSION on a private X11 and AT-SPI session"

xvfb-run -a dbus-run-session -- bash -eu -s -- "$@" <<'SESSION'
openbox --sm-disable </dev/null &
manager=$!
gdbus call --session --dest org.a11y.Bus --object-path /org/a11y/bus \
  --method org.freedesktop.DBus.Properties.Set org.a11y.Status IsEnabled '<true>'

# Use Orca 46's own speech logging path with no synthesis backend. Only
# these process-local settings change. Line buffering exposes each output
# before the next key. Neither the debug stream nor stderr leaves this home.
/usr/bin/python3 - --disable=braille,sound <<'PY' >"$HOME/reader.log" 2>&1 &
import os
import runpy
launcher = runpy.run_path("/usr/bin/orca")
settings = launcher["settings"]
settings.speechFactoryModules = []
settings.speechServerFactory = None
debug = launcher["debug"]
debug.debugFile = open(os.environ["KRATE_ORCA_LOG"], "w", buffering=1)
debug.debugLevel = debug.LEVEL_ALL
debug.eventDebugLevel = debug.LEVEL_OFF
raise SystemExit(launcher["main"]())
PY
reader=$!
trap 'kill "$reader" "$manager" 2>/dev/null || true' EXIT
until grep -q 'ORCA: Starting Atspi main event loop' "$KRATE_ORCA_LOG" 2>/dev/null &&
      xprop -root _NET_SUPPORTING_WM_CHECK | grep -q 'window id'; do
  if ! kill -0 "$reader" || (( SECONDS > 60 )); then
    echo "Orca or Openbox failed to start"
    exit 1
  fi
  sleep 0.1
done
grep -q 'SPEECH: Not available' "$KRATE_ORCA_LOG" || { echo "Expected no audio backend"; exit 1; }
node scripts/native-keyboard-note.mjs "$@"
kill -0 "$reader"
SESSION
