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
    docgen.rs           renders proxies/ into the docs repo
  driver/             What a driver IS
    manifest.rs         what a driver package DECLARES
    package.rs          the .junodrv itself
    plugin.rs           loading a separately-compiled one
    declarative.rs      a driver that is a commands.toml and no code
    catalog.rs          the driver CATALOG — distribution, provenance, updates.
                        Not proxy/registry.rs, which is device-class contracts.
  discovery/          Finding hardware, and running a driver's setup flow to adopt it
  transport/          The wire: HTTP, raw lines, TLS, LEAP, HomeKit
  house/              The model of the home. Pure data; nothing here opens a socket.
    project.rs          what is INSTALLED — devices, bindings, wiring, rooms, position
    room.rs             the unit of intent
    path.rs             AV pathfinding
    automation.rs       rules, and the clock and timers they run on
    insight.rs          reading history back as rules the household already follows,
                        and the review gate every one of them passes first
    moment.rs           when it is a good time to say something unprompted
    sun.rs              where the sun is, for the rules that are really about dusk
    store.rs            persistence, three SQLite files
    bundle.rs           a whole house as one file
  api/                What is served: HTTP, the AI tool surface, MCP, the dashboard
  runtime.rs          Dispatch. Where a command becomes something happening.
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
| Add a trigger, condition or action | `src/house/automation.rs`, then the editor in `ui/src/automations.tsx` and its types in `ui/src/doc.ts` |
| Change what the house learns from history | `src/house/insight.rs` |
| Change what a reviewer may adjust | `insight::Amendment` — and think hard before adding a field that names a device |
| Change when the house speaks unprompted | `src/house/moment.rs` |
| Add a tool the assistant can call | `src/api/ai.rs` — `TOOLS` is the whole surface |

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
| `history.rs` | What gets written down, and — the part that matters — *why* it happened |
| `automation_timers.rs` | Rules that wait, sensors that clear themselves, and the sun |
| `insight.rs` | What the miner finds, what it does not, and the review gate |
| `moment.rs` | When the house may speak up — mostly tests that it stays quiet |
| `api_http.rs` | The framing an outside client actually meets |
| `common/mod.rs` | Shared fixtures — the relay board, the fireplace, and a hall with a lamp and an occupancy sensor |

If something needs private access to be tested, that is usually a sign it should be public
or should not be tested directly.

**`routing.rs` is the one to read first.** It is the whole architecture in one file: a
fireplace driver that knows only "I need a relay", a relay board that has never heard of
fireplaces, and core resolving one to the other because someone drew a line in the UI.

**`moment.rs` is almost entirely tests that the house says nothing**, and that ratio is correct:
an assistant that volunteers a question mid-film is an assistant people unplug, and the cost of
never speaking is one unused feature against the cost of speaking badly, which is the product.

**`insight.rs` is the one to read before touching the miner**, and its useful half is the
negative tests. A detector that finds a pattern in noise will find one in every house, and the
first false suggestion spends every bit of credit the feature had — so `noise_produces_nothing`,
`a_rules_own_work_is_not_a_reason_to_write_that_rule` and `things_in_different_rooms_are_never_paired`
are load-bearing in a way the positive cases are not.

## Conventions

- **Collect errors, do not short-circuit.** `validate()` returns every problem. A driver
  author fixing one line at a time is a driver author who gives up.
- **Refuse at the boundary, not in the middle.** A command a device cannot do should not
  exist in its resolved contract. Nothing downstream should ever need to handle it.
- **`ponytail:` comments mark deliberate shortcuts** with the ceiling and the upgrade path.
  Search for them before optimising anything. The tz one in `automation.rs` is now load-bearing
  in a new way: the miner *derives* clock times from timestamps, so a fixed UTC offset makes
  every learned morning rule shift an hour in March. That is the moment the comment was written
  for — sun-relative rules dodge it where a habit plausibly follows the sun, and the rest is
  waiting for somebody to be bitten.
- **New non-trivial logic leaves one runnable check behind.** Not a suite — the smallest test
  that fails if the logic breaks.

## Before you push

```bash
cargo test
cargo run -- docs --check     # fails if proxies/ changed without regenerating the docs repo
cd ui && npx tsc -b && npm run check
```

`tests/leap_setup_flow.rs` needs built `.junodrv` packages in `../dist` and fails in a bare
checkout. That is the packaging, not your change.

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
