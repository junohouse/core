# Working on core

## Layout

```
proxies/*.toml        Device class contracts. The source of truth for the whole system.
src/
  lib.rs              Module map and the two invariants. Read this first.
  proxy/              What a device class IS
    schema.rs           the shape of proxies/*.toml, and its structural checks
    registry.rs         loading a directory of them
    resolved.rs         narrowing a contract to one driver + the two validation gates
  manifest.rs         What a driver package DECLARES
  project.rs          What is INSTALLED — devices, bindings, wiring, rooms. Pure data.
  driver/             What a driver IS
    host.rs             DriverModule, Instance, HostCall — the contract with core
    declarative.rs      a driver that is a commands.toml and no code
  runtime.rs          Dispatch. Where a command becomes something happening.
  registry.rs         The driver CATALOG — distribution, provenance, updates.
                      Not proxy/registry.rs, which is device-class contracts.
  docgen.rs           Renders proxies/ into the docs repo.
tests/                Every test. See below.
```

Read `src/lib.rs` before anything else — it has the module map and the two rules everything
else depends on.

## Where does my change go?

| I want to… | Change |
| --- | --- |
| Add a device class, or a command/capability to one | `proxies/*.toml`, then `cargo run -- docs` |
| Change what a driver package may declare | `src/driver/manifest.rs` |
| Change how commands reach devices | `src/runtime.rs` |
| Add a driver runtime (Python, WASM) | `src/driver/`, implementing `DriverModule` |
| Change what an installer can wire | `src/house/project.rs` |
| Change how drivers are found, installed, or updated | `src/driver/catalog.rs` |

## Tests live in `tests/`, not beside the code

Everything under `tests/` is an integration test against the public API. This is deliberate:
tests that can only reach public surface do not pin down internals, so refactoring does not
mean rewriting the suite.

| File | Covers |
| --- | --- |
| `proxy.rs` | Contract validation, capability resolution, the command and notification gates |
| `manifest.rs` | What core accepts and refuses from a driver package |
| `declarative.rs` | Template rendering, control invocation, follow rules, IR codes |
| `routing.rs` | End to end: two unrelated drivers wired together |
| `registry.rs` | Version resolution, discovery matching, certified vs sideloaded |
| `docs.rs` | Every TOML example in the docs, parsed as the type it claims to be |
| `common/mod.rs` | Shared fixtures — the relay board and the fireplace |

If something needs private access to be tested, that is usually a sign it should be public
or should not be tested directly.

**`routing.rs` is the one to read first.** It is the whole architecture in one file: a
fireplace driver that knows only "I need a relay", a relay board that has never heard of
fireplaces, and core resolving one to the other because someone drew a line in the UI.

## Conventions

- **Collect errors, do not short-circuit.** `validate()` returns every problem. A driver
  author fixing one line at a time is a driver author who gives up.
- **Refuse at the boundary, not in the middle.** A command a device cannot do should not
  exist in its resolved contract. Nothing downstream should ever need to handle it.
- **`ponytail:` comments mark deliberate shortcuts** with the ceiling and the upgrade path.
  Search for them before optimising anything.
- **New non-trivial logic leaves one runnable check behind.** Not a suite — the smallest test
  that fails if the logic breaks.

## Before you push

```bash
cargo test
cargo run -- docs --check     # fails if proxies/ changed without regenerating the docs repo
```

`docs --check` writes into the sibling `docs` repo, so check it out beside this one.

## Two things called "registry"

They are different and the distinction matters:

- **`proxy::ProxyRegistry`** — the device-class contracts compiled into this build. What a
  `light` *is*.
- **`registry::Index`** — the driver catalog published by the
  [registry](https://github.com/junohouse/registry) repo. Which drivers *exist* and where to
  get them.

`junod validate-driver` and `junod validate-index` are called by the registry's CI, so
changing either type can break driver releases. Check
[registry/.github/workflows](https://github.com/junohouse/registry) before altering them.
