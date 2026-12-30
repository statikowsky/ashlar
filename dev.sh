#!/bin/sh
# Runs Ashlar with hot reload: save a file, and the running app shows the
# change. Arguments go to the app: ./dev.sh arena-influences
# Without the dx tool it is a normal debug run.
set -eu
cd "$(dirname "$0")"
version=0.7.10 # must be the version of `subsecond` in Cargo.lock
dx=.tools/dx
if [ ! -x "$dx" ] && command -v dx >/dev/null; then dx=dx; fi
if ! "$dx" --version 2>/dev/null | grep -q " $version "; then
    echo "No dx $version: no hot reload. See DEVELOPING.md, 'Hot reload'." >&2
    exec cargo run -p ashlar-app -- "$@"
fi
args="$*"
set -- serve --hot-patch --desktop --renderer native -p ashlar-app --bin ashlar --features hot-reload
if [ -n "$args" ]; then set -- "$@" "--args=$args"; fi
exec "$dx" "$@"
