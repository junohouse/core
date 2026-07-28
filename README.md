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

## Where the docs live

Public developer docs are the sibling **[docs](../docs)** repo, not this one — core is closed,
the driver contract is open. The proxy reference there is *generated from* `proxies/*.toml`:

```
core/proxies/*.toml  ──cargo run -- docs──>  docs/content/proxies/*.md
```

So a documented capability, parameter, or range cannot drift from what core enforces. `docs
--check` runs in CI and fails on stale output. `--out` overrides the path if the repos are not
siblings.
