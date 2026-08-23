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

# Debug on the terminal, because this is the developer script. A controller in a house runs at
# `info` — see `src/log.rs` — and what makes this one worth running instead of the container is
# watching what a driver actually did.
#
# Ours only. A bare `debug` turns rustls, hyper, wasmtime and mdns on as well, which is a
# firehose with the one line you wanted somewhere in it. `juno_ui` is the configurator, which
# junod starts and which inherits this.
#
# This also brings back the state echo — every `on → true`, off at the default filter because a
# service log is not the place for it. Here it is the point: pressing a button and watching the
# line appear is what somebody is running this to do. `junod::state=off` if it is in the way.
export JUNO_LOG="${JUNO_LOG:-junod=debug,juno_ui=debug}"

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

# Take over from whatever is already on these ports.
#
# A controller left running from an earlier terminal does not conflict loudly — it holds the
# port, the new one fails to bind, and what is on screen is served by the old one. Every fix
# then looks like it did not land. Killing it is what somebody means by running this again.
#
# Only our own: matched by the binary path, so a stray `node` or somebody else's service on
# 7420 is reported and left alone rather than killed by a script they ran to start a house.
port_of() { echo "${1##*:}"; }
for port in "$(port_of "$(printf %s "${args[*]}" | sed -n 's/.*--addr \([^ ]*\).*/\1/p')")" \
            "$(port_of "${JUNO_LISTEN:-127.0.0.1:7421}")"; do
    [ -n "$port" ] || continue
    for pid in $(lsof -nP -tiTCP:"$port" -sTCP:LISTEN 2>/dev/null); do
        what=$(ps -o comm= -p "$pid" 2>/dev/null || true)
        case "$what" in
            *junod|*juno-ui)
                echo "stopping the $(basename "$what") already on port $port (pid $pid)"
                kill -TERM "$pid" 2>/dev/null || true
                # It has a graceful shutdown to run — which is what takes its configurator
                # with it — so give it a moment before insisting.
                for _ in 1 2 3 4 5 6 7 8 9 10; do
                    kill -0 "$pid" 2>/dev/null || break
                    sleep 0.3
                done
                # `|| true` because it has almost certainly stopped by now, and killing
                # something that is already gone returns non-zero — which under `set -e` ended
                # this script one line before the `exec` that starts the controller. The
                # symptom was a prompt: it announced what it had stopped, started nothing, and
                # said nothing about why.
                kill -KILL "$pid" 2>/dev/null || true
                ;;
            "") ;;
            *) echo "⚠ port $port is held by $what (pid $pid), which is not ours — leaving it" ;;
        esac
    done
done

# Ctrl-C has to take the whole tree with it, and there are three processes in it: this script,
# the controller, and the configurator the controller starts. `exec` removes the first — the
# script *becomes* the controller, so the signal a terminal sends its foreground process group
# arrives at the thing that matters with nothing in between to swallow it.
#
# The other two are handled where they are, which is the only place it can be done properly:
# `junod` shuts down gracefully on SIGINT and SIGTERM, which runs the guard that kills the
# configurator, and the configurator exits by itself if it is ever orphaned anyway. Nothing
# here has to know their pids, and none of it depends on being run from a terminal.
exec cargo run --bin junod -- run "${args[@]}"
