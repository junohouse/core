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

Ten tools over the proxy contracts, defined once in [`src/api/ai.rs`](src/api/ai.rs) as `ai::TOOLS` —
name, description, schema, and handler in one value. Everything else is a rendering of that
list, so a tool cannot be advertised with nothing behind it.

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

## Where the docs live

Public developer docs are the sibling **[docs](../docs)** repo, not this one — core is closed,
the driver contract is open. The proxy reference there is *generated from* `proxies/*.toml`:

```
core/proxies/*.toml  ──cargo run -- docs──>  docs/content/proxies/*.md
```

So a documented capability, parameter, or range cannot drift from what core enforces. `docs
--check` runs in CI and fails on stale output. `--out` overrides the path if the repos are not
siblings.
