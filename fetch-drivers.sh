#!/bin/bash
# The protocol stacks that ship inside the controller, fetched rather than remembered.
#
# Zigbee, Z-Wave and Media Core are their own repositories and they are not optional: a
# controller without them has no radio support and no media. They used to be "clone these three
# beside core", which is a thing to remember, get wrong once, and then spend an afternoon on when
# an image comes out with no Zigbee in it and nothing says why.
#
# So this fetches them, and two rules make it safe to run every time:
#
#   A checkout that is already there is never touched. Somebody editing `../core-zigbee` is
#   editing the thing the controller will run — no pull, no reset, no surprise about which commit
#   is live. That is the whole point of working on a driver.
#
#   What is missing is cloned *beside this repo*, which is where the container's build context
#   already looks for them and where every other Juno repository on a controller already is. One
#   layout: run this once and `docker compose build core` works too.
#
# Nothing here is fatal. These repositories are private, and a controller that would not start
# because GitHub was unreachable is a worse failure than one that starts and says which stack it
# is missing — which is what `run.sh` does with what this prints.
#
#   ./fetch-drivers.sh          clone what is missing, leave what is there
#   PULL=1 ./fetch-drivers.sh   fast-forward them too
#   JUNO_STACKS="a b" ...       fetch only these
set -uo pipefail
cd "$(dirname "$0")"

STACKS="${JUNO_STACKS:-core-zigbee core-zwave core-media}"
AT=".."

# An interpreted adapter cannot start without its dependencies, and what core links into the run
# directory is this copy. Only when it would change something: `npm ci` deletes `node_modules` and
# reinstalls, which is several seconds on every start of a script whose whole job is that nothing
# is stale.
deps() {
	[ -f "$1/package-lock.json" ] || return 0
	grep -q '"dependencies"' "$1/package.json" 2>/dev/null || return 0

	# Only when they are missing outright. `npm ci` deletes `node_modules` and reinstalls from
	# the lockfile, and doing that to a checkout somebody is working in — because a mtime looked
	# old — is this script rewriting their tree to answer a question they did not ask. Stale is
	# said instead, and left to them.
	if [ -d "$1/node_modules" ]; then
		[ "$1/node_modules" -nt "$1/package-lock.json" ] \
			|| echo "  its node_modules is older than its lockfile — npm ci in it if something looks wrong"
		return 0
	fi
	echo "  installing its dependencies"
	( cd "$1" && npm ci --omit=dev --silent ) \
		|| echo "  dependencies failed to install — its adapter will not start"
}

for name in $STACKS; do
	# Already there: somebody's working copy, or a clone from last time. Left exactly alone.
	if [ -f "$AT/$name/manifest.toml" ] && [ "${PULL:-0}" != 1 ]; then
		echo "$name: $(cd "$AT/$name" && pwd) $(git -C "$AT/$name" log --oneline -1 2>/dev/null || echo '')"
		deps "$AT/$name"
		continue
	fi

	repo="${JUNO_STACK_REPO:-https://github.com/junohouse}/$name.git"
	if [ ! -d "$AT/$name/.git" ]; then
		echo "$name: cloning $repo"
		if ! git clone --quiet "$repo" "$AT/$name"; then
			echo "  could not clone it — the controller will not have $name."
			echo "  · it is private: git needs credentials for github.com"
			echo "  · or clone it yourself beside this repo, and it will be used as it is"
			continue
		fi
	else
		# Asked for explicitly. A pull, never a reset: this sits beside the repo you are working
		# in and something of yours may well be in it.
		git -C "$AT/$name" pull --quiet --ff-only ||
			echo "$name: could not fast-forward — using what is checked out"
	fi

	echo "$name: $(cd "$AT/$name" && pwd) $(git -C "$AT/$name" log --oneline -1 2>/dev/null || echo '')"
	deps "$AT/$name"
done
