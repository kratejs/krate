#!/usr/bin/env bash
# Run the installed GTK portal backend on a private X server and session bus.
# Send keystrokes only to our test picker. Never use the caller's desktop.
set -euo pipefail
if [[ $# == 0 ]]; then
  cargo test --locked -p krate-soft --lib --no-run
  scratch=$(mktemp -d)
  trap 'rm -r -- "$scratch"' EXIT
  export XDG_RUNTIME_DIR="$scratch" XDG_CONFIG_HOME="$scratch/config" TMPDIR="$scratch"
  export XDG_CACHE_HOME="$scratch/cache" XDG_DATA_HOME="$scratch/data"
  export XDG_CURRENT_DESKTOP=KrateTest GDK_BACKEND=x11 NO_AT_BRIDGE=1
  mkdir -p "$XDG_CONFIG_HOME/xdg-desktop-portal" "$XDG_DATA_HOME" "$XDG_CACHE_HOME"
  printf '[preferred]\ndefault=gtk\n' > "$XDG_CONFIG_HOME/xdg-desktop-portal/portals.conf"
  # Do not search the daemon's compiled-in service directories either.
  cat > "$scratch/absent.conf" <<'CONFIG'
<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=/tmp</listen>
  <policy context="default">
    <allow own="*"/>
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
  </policy>
</busconfig>
CONFIG
  KRATE_TEST_CHOOSER=absent dbus-run-session --config-file="$scratch/absent.conf" -- \
    cargo test --locked -p krate-soft --lib -- x11_chooser_contract --ignored --nocapture
  KRATE_TEST_CHOOSER=gtk xvfb-run -a dbus-run-session -- bash "$0" private "$scratch"
  exit
fi
[[ "$1" == private && "$2" == "$XDG_RUNTIME_DIR" && "$KRATE_TEST_CHOOSER" == gtk ]]
[[ -e "$XDG_CONFIG_HOME/xdg-desktop-portal/portals.conf" && -n "$DISPLAY" ]]
# A real private Xvfb server has an automatically-created authority file.
[[ "$XAUTHORITY" == */xvfb-run.*/Xauthority ]]
openbox --sm-disable &
wm=$!
trap 'kill "$wm" 2>/dev/null || true' EXIT
sleep 1
cargo test --locked -p krate-soft --lib -- x11_chooser_contract --ignored --nocapture &
test_pid=$!
for trial in {1..150}; do
  if ! kill -0 "$test_pid" 2>/dev/null; then wait "$test_pid"; exit 1; fi
  id=$(xdotool search --onlyvisible --name '^Krate X11 chooser test$' | head -1 || true)
  if [[ -n "$id" ]]; then break; fi
  sleep 0.2
done
if [[ -z "$id" ]]; then
  xwininfo -root -tree
  wait "$test_pid"
  exit 1
fi
file=$(find "$TMPDIR" -maxdepth 2 -type f -name 'a note.txt' -print)
[[ -f "$file" && "$file" == "$TMPDIR"/* ]]
xdotool windowactivate --sync "$id"
sleep 0.5
[[ "$(xdotool getactivewindow)" == "$id" ]]
xdotool key --clearmodifiers ctrl+l
sleep 0.5
[[ "$(xdotool getactivewindow)" == "$id" ]]
xdotool type --delay 15 "$file"
sleep 0.5
[[ "$(xdotool getactivewindow)" == "$id" ]]
xdotool key Return
wait "$test_pid"
