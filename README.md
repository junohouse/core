# Juno Core

The automation core: devices, rooms, AV routing, automations, and the API that the voice
assistant and the dashboards talk to.

- [ARCHITECTURE.md](ARCHITECTURE.md) — the design. Read this first.
- [proxies/](proxies/) — device class contracts. The source of truth for the whole system.

```bash
cargo test                  # every shipped proxy validates, every doc TOML example parses
cargo run -- list           # what device classes exist
cargo run -- validate       # check the proxy contracts
cargo run -- docs           # regenerate the proxy reference in ../docs
cargo run -- docs --check   # fail if it is stale (CI)
cargo run -- validate-driver path/to/manifest.toml   # used by the driver release CI
cargo run -- validate-index  ../registry/index.json  # used by the registry CI
```

## The AI surface

Ten tools over the proxy contracts, defined once in [`src/ai.rs`](src/ai.rs) as `ai::TOOLS` —
name, description, schema, and handler in one value. Everything else is a rendering of that
list, so a tool cannot be advertised with nothing behind it.

Two ways to reach it — [`src/api.rs`](src/api.rs) owns the listener, [`src/mcp.rs`](src/mcp.rs)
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
metres thick, two shapes under one id. It derives no geometry: an L is a box and the size of
the bite out of it, and whatever draws it works the outline out. Those bounds used to be the
drawing tool's own, checked as somebody dragged; they are here now because the tool is no
longer the only writer.

## Where the docs live

Public developer docs are the sibling **[docs](../docs)** repo, not this one — core is closed,
the driver contract is open. The proxy reference there is *generated from* `proxies/*.toml`:

```
core/proxies/*.toml  ──cargo run -- docs──>  docs/content/proxies/*.md
```

So a documented capability, parameter, or range cannot drift from what core enforces. `docs
--check` runs in CI and fails on stale output. `--out` overrides the path if the repos are not
siblings.
