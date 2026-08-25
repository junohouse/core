#!/bin/bash
# The on-screen display, cloned and built where `juno-ui` serves it from.
#
# The configurator's Navigator pane frames the real navigator, so a room's launcher can be
# arranged in front of the screen it will appear on. That means a build of another repo has to
# be somewhere this one can serve it — and "somewhere" was `../osd/dist`, which is true on a
# machine with the repos laid out side by side and nowhere else.
#
# So it lives in `build/`, inside this repo, ignored and disposable. Delete it and the next run
# clones it again. The container does the same thing in its own way: a build stage out of the
# build context, see `Dockerfile`.
#
# Nothing here is fatal. A controller that would not start because GitHub was unreachable, over
# a pane that shows a television, is a worse failure than the pane being empty — and the pane
# being empty is already handled: `juno-ui` says so at startup and the tab does not appear.
#
#   ./fetch-osd.sh              clone or update build/osd, then build it
#   PULL=0 ./fetch-osd.sh       build what is already cloned
#   JUNO_OSD=<dir> ...          a build of your own; this does nothing at all
set -uo pipefail
cd "$(dirname "$0")"

AT="build/osd"
REPO="${JUNO_OSD_REPO:-https://github.com/junohouse/osd.git}"
REF="${JUNO_OSD_REF:-main}"

if [ -n "${JUNO_OSD:-}" ]; then
	echo "on-screen display: JUNO_OSD=$JUNO_OSD — leaving it alone"
	exit 0
fi

if [ ! -d "$AT/.git" ]; then
	echo "on-screen display: cloning $REPO ($REF)"
	rm -rf "$AT"
	mkdir -p "$(dirname "$AT")"
	if ! git clone --quiet --depth 1 --branch "$REF" "$REPO" "$AT"; then
		echo "  could not clone it. The Navigator pane will be empty until this works:"
		echo "  · it is private — git needs credentials for github.com"
		echo "  · or point JUNO_OSD at a build of your own"
		exit 0
	fi
elif [ "${PULL:-1}" = 1 ]; then
	# Disposable, so a hard reset rather than a merge: nobody's work lives in `build/`, and a
	# shallow clone left where it drifted serves a screen no branch points at.
	git -C "$AT" fetch --quiet --depth 1 origin "$REF" &&
		git -C "$AT" reset --quiet --hard FETCH_HEAD ||
		echo "on-screen display: could not fetch — serving what is already cloned"
fi

echo "on-screen display: $(git -C "$AT" log --oneline -1 2>/dev/null || echo 'not a checkout')"

# `npm ci` only when it would change something: it deletes `node_modules` and reinstalls, which
# is four seconds on every start of a script whose whole job is that nothing is stale.
(
	cd "$AT" || exit 1
	{ [ -d node_modules ] && [ node_modules -nt package-lock.json ]; } || npm ci --silent
	npm run build --silent
) || echo "on-screen display: build failed — the Navigator pane will show the last one"
