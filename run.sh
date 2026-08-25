#!/bin/bash
# Start the controller with everything it serves actually current.
#
# There are four copies of this project on a developer's disk that can each be out of date on
# their own: the `junod` binary, the driver packages in `drivers/`, the configurator bundle in
# `ui/dist` that `juno-ui` serves, and the on-screen display it serves beside it. Any one of
# them being stale looks identical from a browser — a fix that was written, tested, committed
# and is not running — and an afternoon went into finding that three of them were.
#
# So this builds all of it, builds the binaries, and runs. Arguments are the controller's:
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

# And the on-screen display, which is a fourth copy that can be out of date on its own: the
# configurator frames it so a room's launcher can be arranged in front of the screen it will
# appear on. Its own repo, cloned into `build/` — see `fetch-osd.sh`, which never fails hard.
./fetch-osd.sh

# Bound to every interface by default, because the reason to run this rather than the container
# is usually a screen somewhere else in the house — see `reachable()` in src/main.rs, which is
# what stops the configurator forwarding to an address nothing can connect to.
args=("$@")
has() { for a in "${args[@]:-}"; do [[ "$a" == "$1" ]] && return 0; done; return 1; }
has --addr    || args+=(--addr 0.0.0.0:7420)
has --data    || args+=(--data data)
has --drivers || args+=(--drivers drivers)
has --demo || has --channel || args+=(--channel beta)

# The protocol stacks, from the checkouts beside this one.
#
# In a house these ship inside the controller — the image bakes them and `remove_driver` refuses
# them, because a house lost Zigbee, Z-Wave and every device behind them to one click on the
# Drivers page. A developer's machine has no image, so the same two arrive the same way from
# source: packaged in memory at start, with the working copy's `node_modules` linked, so an edit
# to an adapter is live the next time this script runs and there is nothing to pack by hand.
#
# Absent is not a complaint. A checkout without its siblings is a legitimate checkout — it simply
# has no radio support, which is what the line below says rather than leaving somebody to notice.
if ! has --bundled-drivers; then
    for stack in ../core-zigbee ../core-zwave ../core-media; do
        if [ -f "$stack/manifest.toml" ]; then
            args+=(--bundled-drivers "$stack")
            # An interpreted adapter cannot start without its dependencies, and the link core
            # makes points at this directory. Said here because the failure is otherwise a
            # crash-looping child process and a missing import in a log nobody is reading.
            [ -d "$stack/node_modules" ] \
                || echo "⚠ $(basename "$stack") has no node_modules — run npm install in it"
        else
            echo "no $(basename "$stack") beside this checkout — the controller will not have it"
        fi
    done
fi

# A developer's checkout, or a copy of the source that happens to be on disk?
#
# `git ls-remote` is the question actually worth asking: this is a repository *and* its remote
# answers us. A tarball, a container build context, or a checkout on a box with no credentials
# all fail it, and all three are cases where offering to pull would be a button that only ever
# reports an error.
#
# What it buys is `--features devtools` — see `src/dev.rs`: /dev/status and /dev/update, and the
# badge beside the notification bell that reads them. A controller in a house is built without
# it and does not contain any of it.
dev=()
if git rev-parse --git-dir >/dev/null 2>&1 && git ls-remote --quiet origin HEAD >/dev/null 2>&1
then
    dev=(--features devtools)
    echo "dev tools on — the configurator can pull and restart this checkout"
fi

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
if [ ${#dev[@]} -eq 0 ]; then
    exec cargo run --bin junod -- run "${args[@]}"
fi

# A dev checkout, where the configurator's Update button pulls and then asks the controller to
# exit 75 — "the pull landed, build it and come back up". `exec` cannot come back, so this waits
# instead, and rebuilds everything a pull could have changed before starting again: the bundle,
# the configurator, and the controller itself.
#
# The `exec` above is still the right thing when there is nothing that can ask for this. What it
# was for is signals, and that survives: a terminal signals its whole foreground process group,
# so a Ctrl-C reaches the controller directly with this script beside it rather than in front of
# it. The controller shuts down gracefully on it and exits non-75, which ends the loop.
while :; do
    # `set +e` around it because a non-zero exit is the thing being read, and under `set -e` the
    # script would end on the line before the one that decides what it meant.
    set +e
    cargo run --bin junod "${dev[@]}" -- run "${args[@]}"
    code=$?
    set -e
    [ "$code" = 75 ] || exit "$code"

    echo "rebuilding on what was just pulled…"
    npm --prefix ui run build --silent
    cargo build --bin juno-ui
done
