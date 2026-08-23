#!/bin/bash
# Keep `junod` as a child rather than PID 1: the configurator's orphan guard deliberately exits
# when its parent is init. `--no-ui` prevents `junod` from launching a second configurator and
# racing this one for port 7421.
set -uo pipefail

# `--no-ui` because this script starts the configurator itself. The controller starts one on
# its own otherwise, and two of them is not a harmless duplicate: they bind different addresses
# on the same port, both succeed, and a browser gets whichever listener is more specific.
JUNO_LISTEN="${JUNO_LISTEN:-0.0.0.0:7421}" juno-ui & ui=$!
junod run --no-ui "$@" & core=$!

trap 'kill "$ui" "$core" 2>/dev/null' TERM INT

wait -n
status=$?
kill "$ui" "$core" 2>/dev/null
wait 2>/dev/null
exit "$status"
