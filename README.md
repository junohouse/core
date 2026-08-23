# Juno Core

The automation core: devices, rooms, AV routing, automations, and the API that the voice
assistant and the dashboards talk to.

- [ARCHITECTURE.md](ARCHITECTURE.md) — the design. Read this first.
- [driver-sdk](../driver-sdk) — device class contracts. The source of truth for the whole
  system, and public, because drivers are checked against them too.

```bash
./run.sh                    # the controller, everything it serves rebuilt first. No arguments needed.
cargo test                  # every shipped proxy validates, every doc TOML example parses
cargo run -- list           # what device classes exist
cargo run -- validate       # check the proxy contracts
cargo run -- validate-driver path/to/manifest.toml   # against the contracts in this build
cargo run -- validate-index  ../registry/index.json  # against the contracts in this build
```

### `./run.sh`

Three copies of this project on a disk can each go stale on their own: the `junod` binary, the
driver packages in `drivers/`, and the configurator bundle in `ui/dist` that `juno-ui` serves.
Any one of them being behind looks identical from a browser — a fix that was written, tested,
committed, and is not running. `./run.sh` builds all of it and then starts the controller on
every interface, with `data`, `drivers` and the beta channel, so there is nothing to remember
and nothing to get wrong. Anything passed to it overrides the matching default.

## What the house notices

Core watches what people do and works out the rules they already follow by hand:

```bash
curl localhost:7420/suggestions            # what it noticed, with the evidence for each
curl localhost:7420/suggestions/accept -d '{"suggestion":1}'
```

Mining is a scheduled SQL-and-arithmetic job in [`src/house/insight.rs`](src/house/insight.rs) —
never a model task. See [ARCHITECTURE.md §8a](ARCHITECTURE.md) for the detectors and for the four
properties that keep this from being an annoyance.

**Nothing is put to the household unreviewed.** A mined routine waits at `review = pending` while
something checks it against the rooms it actually touches — the reviewer lives in the `ai` repo and
runs Claude Opus 5, because judging whether a routine suits a house is a different job from finding
the pattern:

```bash
curl localhost:7420/suggestions/unreviewed     # what is waiting, with the house as context
curl localhost:7420/suggestions/review -d '{"routine":1,"verdict":"amend","notes":"the hall is a
      through-route","spoken":"Shall I turn the hall light off a few minutes after it empties?",
      "amend":{"for_seconds":180,"only_when_dark":true}}'
```

An amendment may change timing, days, windows and the name — there is no field for a device or a
command, so a confused reviewer cannot point a routine somewhere new, and core re-validates
whatever comes back.

Routines can also be raised **out loud, with no screen at all** — when somebody gets home, or at
another opportune time. Core answers *when*:

```bash
curl localhost:7420/moment
# {"moment":{"good":true,"kind":"arrival","room_title":"Hall",
#            "why":"they got in a few minutes ago and nothing else is going on"},
#  "offer":{"id":1,"say":"You turn the hall light off about ten minutes after ..."}}
```

It needs `history.db` to have something in it, so a new controller has nothing to say for the
first fortnight and says *that* rather than showing an empty list. `JUNO_HISTORY_DAYS` sets how
long history is kept (ninety days).

Rules about daylight need to know where the house is:

```bash
curl localhost:7420/position -d '{"latitude":51.5074,"longitude":-0.1278}'
# {"ok":true,"sunrise":"04:22","sunset":"19:51"}
```

The times come back so a mistyped longitude is caught now rather than by a porch light behaving
oddly for a week.

## A house with no hardware in it

Every controller synthesises a driver for every proxy contract — plus the sensors a house is
actually full of: motion, occupancy, door, window, water, smoke, CO, and the environmental ones.
A house can be laid out and its rules watched firing before a single bulb exists.

These load everywhere, not only in a container. There was a `JUNO_DEV` switch documented as
keeping them out of a real house; it had stopped being read long before this was written —
`load_simulators()` runs unconditionally — so the flag was removed rather than left in three
files promising a guarantee nothing enforced. Simulators are not only a development convenience
now: persistent contract-accurate device copies and tagged test sessions are built on the same
generic behavior, which is why they are always present.

An AI test never switches the controller globally. `POST /tests/sessions` forks the current
runtime and SQLite data into memory and returns a random `session_id`. Send that value as
`X-Juno-Test-Session` on every Core request made by the test, then `DELETE /tests/session` with
the same header. Untagged traffic continues to use physical drivers and persistent state;
different tags see different simulated houses. Idle sessions are discarded after 30 minutes.

If a controller in someone's house should not offer them, that is a real gate somebody has to
write, in the runtime, with a test. An environment variable nothing consults is worse than
nothing, because it reads as a control that has been thought about.

They are ordinary drivers: same manifest validation, same contracts, same commands. A Dummy
Light dims and takes a color; a Dummy Lock locks. Sensors declare no commands — that is what a
sensor *is* — so they are set by hand, from **Simulate** on the device's Properties tab, or:

```bash
curl localhost:7420/dev/set -d '{"binding":3,"key":"detected","value":true}'
# {"ok":true,"fired":1}
```

The value goes in through the driver, not into the state table, so a hand-tripped motion sensor
is validated, journalled and fires rules exactly as the real one would at 3am — which is the
only reason mocking a house is worth anything. See [`src/driver/dummy.rs`](src/driver/dummy.rs);
what each dummy does is read off the contract rather than written down per device class, so a
proxy written tomorrow has a working dummy the day it lands.

## The AI surface

Sixteen tools over the proxy contracts, defined once in [`src/api/ai.rs`](src/api/ai.rs) as
`ai::TOOLS` — name, description, schema, and handler in one value. Everything else is a rendering
of that list, so a tool cannot be advertised with nothing behind it.

Two ways to reach it — [`src/api/mod.rs`](src/api/mod.rs) owns the listener, [`src/api/mcp.rs`](src/api/mcp.rs)
the Model Context Protocol:

```bash
curl localhost:7420/tools                                     # OpenAI function-calling shape
curl localhost:7420/calls -d '{"room":"kitchen","calls":[
      {"name":"device_command","arguments":{"device":"lamp","command":"off"}},
      {"name":"room_command","arguments":{"room":"kitchen","command":"off"}}]}'
```

```bash
curl localhost:7420/mcp -d '{"jsonrpc":"2.0","id":1,"method":"tools/list"}'
```

`/calls` runs a whole round of the model's tool calls in one request. `/mcp` is the Model
Context Protocol, so any MCP client can drive the house directly — point it at
`http://<controller>:7420/mcp?room=kitchen`, where `room` is the room it speaks for.

See [ARCHITECTURE.md §9](ARCHITECTURE.md) for why the surface is this small.

## A house with nothing behind it

```bash
cargo run -- run --demo --data demo-house      # five rooms, a dozen virtual devices
```

`--demo` seeds a small flat the first time it is run against an empty `--data` directory, and
then behaves like any other controller: a virtual light dims when you tell it to, reports
that it dimmed, and is saved. The devices are [`src/demo.rs`](src/demo.rs) — one driver per
proxy class, implementing the contract by remembering what it was told.

They are not a simulator. Nothing models a room warming up or a bridge dropping off, because
the moment a demo starts predicting what hardware *would* do, it and the house disagree and
the demo is the one people believe. What it is for is everything you do before a controller
exists: drawing a floorplan, showing somebody the dashboard, writing a rule.

`--data` is how you keep more than one. Nothing is re-seeded over a house that already has
rooms, so a plan drawn against a dummy house survives a restart like any other.

## The floorplan

The drawn plan lives in the project, next to the rooms and the wiring —
[`src/floorplan.rs`](src/floorplan.rs). It exports, backs up and moves controllers with
everything else, and the same plan is on every screen in the house.

```
GET /floorplan     the drawing and the arrangement
PUT /floorplan     replace it, whole
```

Core stores the *parameters* and refuses what is not drawable — a canvas of `NaN`, a wall six
meters thick, two shapes under one id. It derives no geometry: an L is a box and the size of
the bite out of it, and whatever draws it works the outline out. Those bounds used to be the
drawing tool's own, checked as somebody dragged; they are here now because the tool is no
longer the only writer.

## Where the docs live

Public developer docs are the sibling **[docs](../docs)** repo, not this one — core is closed,
the driver contract is open. Nothing here generates them:

```
driver-sdk/proxies/*.toml  ──junodrv docs (CI)──>  docs/content/proxies/*.md
```

The contracts are the SDK's, so rendering them is too, and a contract change publishes its
own reference without anyone opening this repository. A documented capability, parameter, or
range still cannot drift from what core enforces, because core reads the same contracts.
