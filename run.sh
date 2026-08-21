#!/bin/bash
# Start the controller with everything it serves actually current.
#
# There are three copies of this project on a developer's disk that can each be out of date on
# their own: the `junod` binary, the driver packages in `drivers/`, and the configurator bundle
# in `ui/dist` that `juno-ui` serves. Any one of them being stale looks identical from a
# browser — a fix that was written, tested, committed and is not running — and an afternoon
# went into finding that all three were.
#
# So this builds the bundle, builds the binaries, and runs. Arguments are the controller's:
#
#   ./run.sh                        # the whole thing: every default below, nothing to remember
#   ./run.sh --addr 127.0.0.1:7420  # anything passed here overrides the matching default
#   ./run.sh --demo --data /tmp/x   # a throwaway house
set -euo pipefail
cd "$(dirname "$0")"

# The bundle first: `cargo run` prints its own progress, and a browser refreshed the moment the
# controller says it is up should get the pages that were just built.
echo "building the configurator…"
npm --prefix ui run build --silent

# Bound to every interface by default, because the reason to run this rather than the container
# is usually a screen somewhere else in the house — see `reachable()` in src/main.rs, which is
# what stops the configurator forwarding to an address nothing can connect to.
args=("$@")
has() { for a in "${args[@]:-}"; do [[ "$a" == "$1" ]] && return 0; done; return 1; }
has --addr    || args+=(--addr 0.0.0.0:7420)
has --data    || args+=(--data data)
has --drivers || args+=(--drivers drivers)
has --demo || has --channel || args+=(--channel beta)

# `juno-ui` is built, not run: `junod` starts it itself, from beside its own binary. Building
# it first is what stops the controller coming up next to a configurator from last week — or
# printing "no configurator beside this binary" on a fresh checkout.
cargo build --bin juno-ui
cargo run --bin junod -- run "${args[@]}"
