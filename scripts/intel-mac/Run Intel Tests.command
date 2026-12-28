#!/bin/bash
set -eu
cd "$(dirname "$0")"
umask 077
export PATH="$PWD/tools:/usr/bin:/bin:/usr/sbin:/sbin"
unset PYTHONHOME PYTHONPATH NODE_OPTIONS NODE_PATH
export PYTHONNOUSERSITE=1 PYTHONDONTWRITEBYTECODE=1
export PLAYWRIGHT_BROWSERS_PATH="$PWD/tools/browsers" PLAYWRIGHT_HOST_PLATFORM_OVERRIDE=mac15
export OPENBLAS_NUM_THREADS=1
exec /usr/bin/caffeinate -di "$PWD/tools/python/bin/python3.12" -Bu "$PWD/run.py" "$@"
