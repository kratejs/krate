#!/bin/bash
# on-display.sh <command...>: runs a command on an X display of its own, with
# the window manager that the tests in real windows expect.
if [ -z "${KRATE_ON_DISPLAY:-}" ]; then
  KRATE_ON_DISPLAY=1 exec xvfb-run -a "$0" "$@"
fi
openbox --sm-disable &
manager=$!
sleep 1
"$@"
status=$?
kill "$manager"
exit "$status"
