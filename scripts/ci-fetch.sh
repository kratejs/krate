#!/bin/sh
# ci-fetch.sh <command...>: runs a command that downloads something, up to four
# times. Only for downloads: a test that fails is never run again.
set -u
for wait in 10 30 60 0; do
  "$@" && exit 0
  code=$?
  [ "$wait" = 0 ] && break
  echo "::warning::'$*' failed ($code), again in $wait s"
  sleep "$wait"
done
exit "$code"
