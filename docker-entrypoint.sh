#!/bin/bash
# Two processes, one container: the controller and the thing that serves the configurator.
#
# They are separate processes on purpose — a page server has no business in the address space
# holding the pairing keys — but they are not separately *useful*, so shipping them as two
# images would only mean two things to start in the right order. One container, two processes,
# and the arguments after this script are the controller's.
#
# Both bind 0.0.0.0 rather than the loopback defaults: a loopback bind inside a container is
# reachable by nothing, which looks exactly like a crash from the outside.
set -uo pipefail

# `--no-ui` because this script starts the configurator itself. The controller starts one on
# its own otherwise, and two of them is not a harmless duplicate: they bind different addresses
# on the same port, both succeed, and a browser gets whichever listener is more specific.
JUNO_LISTEN="${JUNO_LISTEN:-0.0.0.0:7421}" juno-ui & ui=$!
junod run --no-ui "$@" & core=$!

# `docker stop` sends SIGTERM here, not to the children — without this it would wait out the
# grace period and then kill them, turning every restart into a ten-second pause.
trap 'kill "$ui" "$core" 2>/dev/null' TERM INT

# Whichever stops first takes the container with it. A configurator still serving pages while
# the controller behind it is dead is the worst of both: it looks up, and nothing works.
wait -n
status=$?
kill "$ui" "$core" 2>/dev/null
wait 2>/dev/null
exit "$status"
