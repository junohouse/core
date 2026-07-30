# Juno Core — Architecture

Internal design document. Core is closed source; the driver-facing contract in
[`docs/`](docs/) is the open part and is what third-party developers see.

Control4/Savant-shaped, not Home Assistant-shaped. Home Assistant models a device as
*whatever its integration happens to expose*, and the UI adapts. Control4 models a device
class **once**, as a proxy contract, and every driver bends to fit it. The second model is
what makes AV pathfinding, room-level buttons, and a small AI tool surface possible at all —
you cannot route a signal through a graph of devices that each describe themselves
differently, and you cannot hand an LLM a stable vocabulary that changes per vendor.

---

## 1. Object model

Five things exist. Nothing else does.

| | What it is | Defined by |
| --- | --- | --- |
| **Proxy** | The contract for a device *class* — commands in, notifications out, capabilities, state | Juno, versioned, `proxies/*.toml` |
| **Driver** | Translates one or more proxy contracts to one real device's protocol | Third party, a `.junodrv` package |
| **Binding** | One live instance of a proxy, backed by one driver | The project |
| **Connection** | A link between two bindings — control or signal | The project (drawn by the installer) |
| **Room** | A set of bindings, itself a proxy, and the unit of user intent | The project |

**Core never speaks a device protocol. The UI, the automation engine, and the AI never
speak to a driver.** Everything crosses the proxy boundary. That one rule is what keeps the
AI tool surface at ~10 tools instead of 400, and it is why a driver author can ship a new
device without anything else in the system knowing.

### Proxies

A proxy is data, not code — TOML in `proxies/`, compiled into the binary, served to the UI,
and rendered into `docs/proxies/` for driver authors. One source of truth, three consumers,
no drift.

```toml
# proxies/light.toml
name = "light"
version = 1
title = "Light"
category = "lighting"

[capabilities]
dimmer         = { type = "bool", default = false, doc = "Supports levels between off and on" }
supports_color = { type = "bool", default = false }
cct_min        = { type = "u32",  default = 2700 }

[commands.set_level]
requires = "dimmer"          # rejected at bind time if the driver didn't declare it
params.level   = { type = "u8",  min = 0, max = 100 }
params.ramp_ms = { type = "u32", optional = true }

[notifications.level_changed]
params.level = { type = "u8", min = 0, max = 100 }

[state]
level  = { type = "u8" }
online = { type = "bool" }
```

`requires` is the whole trick. A driver declares its capabilities; core computes the
**resolved command set** at bind time and *that* is what the UI, the automation editor, and
the AI are ever shown. A command a device cannot honor is not hidden behind an error — it
does not exist. No `NotImplementedError` ever reaches the user's voice.

Adding a capability to a proxy is backward-compatible (defaults apply). Removing one, or
adding a command with no `requires`, is a version bump.

---

## 2. Connections — the proxy inside the proxy

The part worth getting right, and the part Home Assistant has no answer for.

**A driver never owns its transport.** It declares what kind of connection it *needs*; the
installer binds that to something that *provides* it. Providers are themselves ordinary
drivers exposing ordinary proxies.

A projector controlled over RS-232 declares one `serial` consumer. The installer binds it to
a DB9 on the controller, a Global Caché iTach on the network, or a USB dongle — the driver
is byte-identical in all three cases and never learns which. Same for a fireplace on a
relay, a legacy amp on an IR emitter, a garage door on a contact input.

### Control connections

| Class | Provider proxy | Standard interface |
| --- | --- | --- |
| `relay` | `relay` | `close` · `open` · `toggle` · `pulse(ms)` → `relay_changed` |
| `contact` | `contact` | → `contact_changed(closed)` |
| `ir_out` | `ir_out` | `send(code, repeats)` · `start_repeat` · `stop_repeat` |
| `serial` | `serial_port` | `write(data)` · `configure(baud, …)` → `rx(data)` |
| `network` | — | core-provided; TCP/UDP/HTTP, no binding needed |

A device with eight relay outputs is **one driver with eight `relay` proxy instances**,
binding ids 1–8. A device with six IR ports is one driver with six `ir_out` instances. This
is exactly Control4's controller declaring its relay and IR banks, and it means the ESP32
relay board someone builds in a weekend is indistinguishable from a rack-mount unit.

Manifest, consumer side:

```toml
[[control]]
id = 1
kind = "relay"
name = "Open"
required = true

[[control]]
id = 2
kind = "relay"
name = "Close"
required = true

[[control]]
id = 3
kind = "contact"
name = "Fully open sensor"
required = false
```

Manifest, provider side:

```toml
[[proxy]]
id   = 1
type = "relay"
name = "Relay 1"
capabilities = { supports_pulse = true, max_pulse_ms = 30000 }
# … ×8
```

At runtime the consuming driver calls `host.invoke(control_id, "pulse", {ms: 500})`. Core
resolves `control_id` → the bound provider binding → that driver's `on_command`. Two drivers
that have never heard of each other, connected by a line the installer drew.

> One transport type stays special: `network`. Core owns TCP/UDP/HTTP directly because
> there is no physical port to bind and no second driver in the path. Everything else routes.

### Signal connections

The AV graph, and a separate concern from control. Every endpoint is a **provider** (output)
or **consumer** (input), typed by class: `HDMI` · `HDMI_ARC` · `STEREO` · `DIGITAL_OPTICAL` ·
`DIGITAL_COAX` · `COMPONENT` · `COMPOSITE` · `RF_CABLE` · `SPEAKER` · `DANTE`.

The installer draws provider → consumer edges once: that is the wiring of the actual house.
Switching devices contribute internal edges from each consumer to each provider they can
crosspoint, derived from their capabilities. See §5.

---

## 3. Driver packages

A `.junodrv` is a zip.

```
manifest.toml          required — identity, proxies, control needs, connections, properties, discovery
driver.wasm            } exactly one, matching manifest.runtime
driver.py              }
commands.toml          }
docs/README.md         shown in the UI's driver pane
icons/                 128 / 256 / 512 png
```

Full reference: [`docs/manifest.md`](docs/manifest.md).

### One module, many devices

**A driver is loaded once per driver, not once per device.** Five Roku TVs share one loaded
module; what makes them five different TVs is five *instances* — properties, per-device
scratch state, their own bindings, their own room. The module interface is `&self`, so a
driver structurally cannot hold device state and cannot leak one TV's state into another.

This is not just tidiness. On a fanless Mac-mini-class controller it is the difference
between compiling one WASM module and compiling five, and between one Python subprocess and
five. A house with twenty identical keypads pays for one.

| Loaded once per driver | Created once per device |
| --- | --- |
| Parsed `commands.toml`, compiled WASM module, Python subprocess | Properties, scratch state, control links |
| The resolved contract per declared proxy | Bindings, room assignment, current state |

### Three runtimes, one host ABI

Pick the laziest that works. All three sit behind the **same host interface**, so core has
one code path, not three.

**`declarative`** — no code. IR, RS-232, relay, and dumb HTTP; realistically most of an AV
rack. A proxy command maps to bytes:

```toml
command.on        = { tx = "PWR ON\r",  expect = ":", timeout_ms = 3000 }
command.set_input = { tx = "SOURCE {input:02X}\r" }

[poll.power]
tx       = "PWR?\r"
every_ms = 5000
parse    = { regex = "PWR=(\\d+)", notify = "power_changed", args = { on = "$1 == 1" } }
```

**`python`** — subprocess over the host ABI (stdio, length-prefixed msgpack). For anything
with a vendor SDK. Slow path, and that is fine: a thermostat does not need microseconds.
Out of process so the GIL and dependency hell stay outside core.

**`wasm`** — wasmtime, one instance per driver, fuel-metered, hot-reloadable. For anything
hot and anything that must not be able to take the house down. **A third-party driver must
not be able to segfault the core**, which is the entire reason this is wasm and not a native
`.so`.

Host ABI — the same calls for all three runtimes:

```rust
trait DriverHost {
    fn invoke(&self, control: ControlId, cmd: &str, params: Value);  // relay / ir / serial, routed
    fn net_send(&self, sock: SocketId, data: &[u8]);                 // network is core-owned
    fn notify(&self, binding: BindingId, n: &str, params: Value);
    fn set_state(&self, binding: BindingId, key: &str, v: Value);
    fn get_property(&self, name: &str) -> Value;
    fn set_timer(&self, id: u32, ms: u64, repeat: bool);
    fn persist(&self, key: &str, v: Value);          // survives restart
    fn log(&self, level: Level, msg: &str);
    fn http(&self, req: HttpRequest) -> HttpResponse;
    fn now(&self) -> Timestamp;
}
```

Driver side: `on_command(binding, cmd, params)` · `on_receive(control_or_socket, data)` ·
`on_timer(id)` · `on_property_changed(name)` · `on_bind` / `on_unbind`.

---

### Distribution — the registry

First-party drivers live one-per-repo under
[Juno-Certified-Drivers](https://github.com/Juno-Certified-Drivers). A shared GitHub Action
builds each on tag, validates the manifest against the proxy contracts, and attaches a
`.junodrv` to the release. The **registry** repo aggregates those releases into a published
index and the public catalog site.

Core's configurator fetches only the registry index:

```json
{
  "schema": 1,
  "drivers": [{
    "id": "sony.bravia.ip",
    "name": "Sony Bravia (IP)",
    "manufacturer": "Sony",
    "repo": "Juno-Certified-Drivers/sony-bravia-ip",
    "proxies": ["tv", "media_player"],
    "runtime": "wasm",
    "discovery": { "mdns": ["_bravia._tcp"], "mac_oui": ["FC:F1:52"] },
    "versions": [
      { "version": "1.2.0", "core": ">=0.4", "url": "…/sony-bravia-ip-1.2.0.junodrv",
        "sha256": "…", "size": 214512 }
    ]
  }]
}
```

Carrying `discovery` in the *index* is what makes the good moment work: core finds an
unrecognised device on the network, matches it against the index, and offers "there is a
driver for this — install it?" without anything being installed yet. The Discovery list stops
being a dead end and becomes one click.

**Two tiers, always visibly distinct.**

| | Certified | Sideloaded |
| --- | --- | --- |
| Source | Built by our Action from a known repo | A `.junodrv` the installer uploads |
| Shown as | Normal | Marked third-party, in the device pane and the driver list |
| Updates | Offered automatically from the index | Manual only |

Third-party upload is never removed — an integrator writing a driver for one job must not
need our permission. But a resident looking at why their lights misbehave has to be able to
see, without asking, which drivers we stand behind.

Version resolution belongs to core, not the registry: the index states each build's `core`
requirement and core picks the newest it can run. A registry that assumed every controller
was current would strand exactly the installations least able to update.

---

## 4. Discovery

mDNS + SSDP + SDDP (Control4's; worth speaking, a lot of gear already announces on it) +
ARP sweep with OUI lookup + manual entry. A discovery is matched against every installed
manifest's `[discovery]` block and surfaced as "found, one click to bind". Unmatched
discoveries stay in a list — **that list is the driver backlog**.

---

## 5. AV pathfinding

`route(source, room)`:

1. Dijkstra from the source's provider endpoints to the room's declared sinks (which
   consumer endpoint is the display, which is the audio endpoint). Edges join matching
   classes only.
2. If any device on the path declares `requires_separate_switching`, solve audio and video
   independently and let them diverge — TV for picture, receiver for sound.
3. Cost = `hops + 2·(devices needing power-on) + class_penalty`, so direct HDMI beats a
   matrix hop and an already-on device beats a cold one.
4. Emit an ordered command list: power-ons first, respecting each driver's declared warmup
   delay; then `set_input` / `set_output_input` per switch; then bind room volume to the last
   node on the audio path declaring `has_discrete_volume_control`.
5. Cache per `(source, room)`. Invalidate on topology edit only.

The payoff: **nobody programs a button sequence.** Add a receiver to the rack, draw three
edges, and every existing room button re-solves itself.

> `ponytail:` Dijkstra over the whole graph per route. A house has tens of nodes, not
> thousands — microseconds. Revisit only if someone wires a 64×64 Dante plant.

---

## 6. Rooms

A room is a proxy, and it is the **primary handle** for both the user and the AI. Commands:
`watch(source)` · `listen(source)` · `off` · `volume_up/down/set` · `mute` ·
`activate_scene(name)`. Keypad and remote presses land on the *room*, which decides which
device sees them — Control4's model, and the reason nobody hand-programs a button.

### The floorplan

What the house *looks like* is part of the project, not a preference of the screen that drew
it: the drawn shell, and where each room and device sits inside it. It is one document,
`GET`/`PUT /floorplan`, stored in `config.db` with everything else — so it exports, backs up,
and moves to a new controller for free, and the same plan is on every screen in the house.

It lived in a browser's `localStorage` first, which meant a house had as many floorplans as
it had laptops and lost all of them when somebody cleared their history.

**Core stores parameters and derives nothing.** An L-shaped room is a box plus the size of
the bite out of it; the outline is worked out by whatever draws. Storing the polygon instead
would let the corners drift out of square the first time somebody dragged one, which is the
one thing a floorplan must not do.

**Core does validate.** Canvas and wall bounds, room sizes, quarter turns, unique ids. Those
checks were the drawing tool's own, made as somebody dragged; once the plan is a document the
controller hands out, the tool is no longer the only writer, and one `curl` should not be
able to put a wall six metres thick into the house. A shape linked to a room that does not
exist is unlinked rather than refused — the walls are still worth keeping.

### Room context

A room carries authored knowledge beyond its device list, so the AI has something to reason
with. Free-form and structured, edited in the UI, injected into model context:

```toml
[room.living_room]
title = "Living Room"
floor = "Main"
aliases = ["den", "family room", "the big room"]

[room.living_room.context]
description = """
Open-plan main living space, opens onto the kitchen through a wide arch. Two-storey
windows face west, so it takes hard afternoon sun and the blinds matter more than the
lights until about 7pm.
"""
notes = [
  "TV is above the fireplace — 'the big screen' means this one, not the kitchen display",
  "The lamp by the sofa is the one people mean by 'the reading light'",
]

[room.living_room.facts]      # arbitrary structured key/values, verbatim into context
seating   = 6
has_fireplace = true
```

This is how "turn on the reading light" resolves without the user learning that the binding
is called `Sofa Lamp — Load 3`. Aliases and notes are cheap to author and worth more than
another proxy.

---

## 7. Storage — three SQLite files, deliberately

| File | Contents | Shape |
| --- | --- | --- |
| `config.db` | Rooms, bindings, connections, properties, automations, room context, the floorplan | Small, rarely written, **the backup artifact**, exports as one file |
| `state.db` | Last-known value per binding | Small, hot, snapshot of memory; disposable |
| `history.db` | The event stream | Large, append-only, WAL, pruned on a retention policy |

Separated so that "export this project" is one file with no event noise in it, a corrupt
history cannot take the project with it, and the history writer's WAL churn never blocks a
config read. Restoring a house to a new controller is `config.db` and nothing else.

**History is a product feature, not telemetry.** "I noticed you turn off the lamp when you
watch TV at night — want me to do that for you?" is a query over this table. It exists from
day one or that feature never ships.

---

## 8. Automations

**One format, three authors**: the drag-and-drop UI, the AI, and a human with a text editor.
The moment the AI gets its own representation, the UI cannot show what the AI wrote, and the
whole promise is gone.

```toml
name = "Evening arrival"
enabled = true

[[trigger]]
kind = "state"
binding = 12
key = "presence"
to = "home"
[[condition]]
kind = "time"
after = "sunset"
[[action]]
kind = "room_command"
room = "living_room"
command = "activate_scene"
args = { name = "evening" }

[[action]]
kind = "room_command"
room = "living_room"
command = "listen"
args = { source = 41 }
```

Triggers: state change · event · time/sunrise/sunset · button · presence · voice intent ·
another automation. Conditions are pure predicates over current state. Actions are proxy
commands, room commands, delays, or notifications.

Declarative data, so the UI round-trips it losslessly and `create_automation(spec)` from the
AI is validated against the same proxy contracts — **the AI cannot author a command a device
cannot execute.**

---

## 9. AI interface

Fully abstracted. The model is told *what commands exist*, never how they are carried out.
It does not know a relay from an IR blaster from a Zigbee mesh, and it must not: the same
`light.on` is a Modbus write in one house and a 38 kHz burst in another.

```
list_rooms()                                → rooms, aliases, available sources
get_room(room)                              → context block + devices + resolved command sets
room_command(room, command, args)
list_devices(room?, proxy_type?)
device_command(binding, command, args)      → validated against the resolved contract
create_automation(spec) / list / delete / toggle
query_history(...)                          → aggregates only, never rows
```

**One registry, not a list and a `match`.** Each tool is a single `ai::Tool` — name,
description, JSON Schema, and the handler, in one value. `tools()` and `mcp_tools()` are
*renderings* of that list, and `execute` dispatches through it, so a tool cannot be
advertised with nothing behind it and a schema cannot drift from what its handler reads.
Both failure modes look, from outside, exactly like the model hallucinating, and both used
to be invisible until someone said the sentence that reached them.

### Two ways in

| | For | Shape |
| --- | --- | --- |
| `GET /tools` + `POST /calls` | `ai` | OpenAI function-calling; the cheap path |
| `POST /mcp` | everything that is not `ai` | Model Context Protocol, JSON-RPC 2.0 |

`/calls` takes a whole round's tool calls at once. A model that decides to dim three lights
emits three calls in *one* message; sending them one at a time is three round trips and
three separate grabs of the runtime lock, with the house half-changed in between if one
fails. Results come back in order and carry their own name, because the caller has to pair
each with a `tool_call_id`.

`/mcp` (`src/mcp.rs`) is the same ten tools spoken as MCP, so a client that already knows it —
Claude, an SDK agent, an IDE — points at `http://controller:7420/mcp` and has the house with
no Juno-specific integration in between. Stateless: no session ids, no SSE stream, JSON in
and JSON out. A tool that *refuses* comes back as a result with `isError`, not an RPC error —
the model is meant to read it and retry; only a malformed request earns an error, and
collapsing the two turns a recoverable "no such device" into a dropped connection.

`ai` does not use MCP. It has the leaner path, and the token budget above is the reason.

### Token budget

The model is local, so context is the scarce resource and every design choice below exists
to spend less of it.

1. **House-scoped, and it used to be room-scoped.** The request still arrives with a
   deterministic room (speaker location, or the app's current room) and that room is marked —
   but the whole house goes in the prompt: every storey, every room, what is in it, and what it
   **opens onto**. `ai::house_digest` holds the argument for the reversal; the short version is
   that a request like "I'm going to get a snack" is a question about the layout, an assistant
   given one room cannot answer it, and the layout was the one thing never in context.

   The cost is measured rather than assumed — `tests/house_prompt.rs` prints it per house and
   fails on a regression. A twenty-six room mansion is ~2,100 tokens of house; a flat is ~450.
2. **Derived, not stored.** `layout::of` turns the drawn plan into a graph — doors are edges,
   stairs are edges between storeys, and rooms that merely share a wall are not joined. Nothing
   is cached: the plan is the truth, and a cached graph is a second opinion waiting to go stale.
3. **Names, not prose.** `set_level(level 0-100, ramp_ms?)` — the proxy's `doc` fields are for
   `docs/` and the UI, and are stripped from model context.
4. **History never enters context raw.** `query_history` answers in SQL and returns a single
   aggregate line. The model never sees event rows.
5. **Suggestion mining runs offline.** Correlation over `history.db` is a scheduled SQL job
   in core; the model is only ever handed a finished candidate to phrase.
6. **Stable prefix, as far as it goes.** The rules and the tool definitions are byte-identical
   across turns and across houses, so a local runtime's cached prefix survives; the daypart and
   then the house follow them, in that order. The house description is volatile by nature — it
   changes whenever a light does — which is the one thing carrying the whole house gave up.
   `tests/house_prompt.rs` asserts the prefix really is identical, because a rule that
   interpolated one fact about the building would end this silently.

Transport is HTTP+SSE from the API layer. The `ai` repo consumes it; **core does not know an
LLM exists.**

---

## 10. Two front ends, deliberately

Control4 ships Composer Pro and Navigator, and the split is right: the person who *wires* the
house and the person who *lives* in it want opposite things. Juno keeps that split.

| | Who | Where | Shape |
| --- | --- | --- | --- |
| **Configurator** (`core/ui`) | Installer | Served by core, LAN | Project tree, wiring, drivers, automations |
| **Dashboard** (`webui` repo) | Resident | Served by core, LAN | Rooms, favourites, chat, voice |
| **Mobile** (`mobile-ios` repo) | Resident | iOS | The dashboard, plus a deterministic room signal |

They share core's API and its websocket; nothing is duplicated except the layout. The
configurator is never shown to a resident and the dashboard never exposes a binding id.

### Configurator

React, served by core, live over websocket. VS Code layout — activity bar → tree → central
pane — because it is the right shape for this.

```
Project
├─ Rooms          bindings, sinks, scenes, buttons, context
├─ Devices        by driver, by proxy type
├─ Connections    the graph editor — control bindings and signal edges
├─ Drivers        installed packages, versions, docs, logs
├─ Automations    the editor over §8's format
└─ Discovery      found-but-unbound
```

Two panes earn a real build: the **connections editor** (a node graph — use a library) and
the **automation editor**. Everything else is a form generated from the proxy TOML and the
manifest's `[[property]]` blocks. **Generated forms, not hand-built pages** — otherwise every
new proxy is a UI ticket.

### Dashboard

Room-first, not device-first: you open the room you are in and see what it can do. Favourites
are pinned resolved commands — `room 3 · listen · Kitchen Radio` — stored per user in
`config.db`, because a favourite is project state and belongs in the backup.

Same generated-control principle as the configurator. A tile is rendered from the binding's
*resolved* command set, so a light that cannot dim gets a toggle and no slider, and adding a
proxy never means writing a tile.

Chat and voice sit in the same surface: type it or hold to talk, both land on the same
session in `ai`, and the reply streams back with the actions it took shown inline. A command
issued by the model must be visible as a card, not just narrated — the user needs to see that
"turn the lights down" became `set_level(30)` on three bindings.

### Two assistants, one model

The dashboard's assistant and a general-purpose chatbot are different products that happen to
share a GPU.

| | System prompt | Tools | History |
| --- | --- | --- | --- |
| **Juno** | Terse, spoken-style, room-scoped | Core's tool surface | Short, per-session |
| **General** | Plain assistant | None by default | Long, per-user |

So: `ai` exposes an **OpenAI-compatible endpoint**, and the general case is
[Open WebUI](https://github.com/open-webui/open-webui) pointed at it — a private ChatGPT with
its own history, running on the same box, offline. The dashboard links to it rather than
reimplementing threads, attachments, and history. Building a second chat UI to compete with a
mature one is the definition of work we do not need to do.

The endpoint is the seam. Keeping `ai` OpenAI-shaped costs nothing today and means any client
— Open WebUI, a shortcut, a script — works without a Juno-specific integration.

---

## 11. Repo layout

```
core/
  proxies/*.toml      source of truth for every device class
  docs/               open driver SDK docs; proxies/ subdir is generated from proxies/*.toml
  src/                one crate — model, proxy, bus, state, driver{wasm,py,decl}, path,
                      automation, api, discovery
  ui/                 react
  drivers/            first-party .junodrv sources
```

**One crate to start.** Split into a workspace when compile times hurt, not before.

---

## 12. The other repos

| Repo | Role |
| --- | --- |
| **core** | This document. Devices, rooms, routing, automations, the API, and the installer UI. Closed; `core/docs/` is open. |
| **ai** | STT → LLM → TTS, local models. Consumes core's tool surface. Exposes an OpenAI-compatible endpoint. |
| **voice-switch** | LiveKit. Voice from phones/tablets/remotes/speakers to `ai`; intercom between endpoints. |
| **webui** | Resident dashboard: rooms, favourites, chat, voice. Links out to Open WebUI for general chat. |
| **mobile-ios** | The dashboard on iOS, plus the deterministic room signal that makes voice context reliable. |
| **docs** | The open driver SDK. Docusaurus over plain markdown; the proxy reference is generated from `core/proxies/`. |
| **registry** | Driver catalog site and the index core's configurator fetches. Builds come from per-driver repos in [Juno-Certified-Drivers](https://github.com/Juno-Certified-Drivers). |
| **seeed-respeaker** | **Reference and demo only — frozen.** Its pipeline is the proof the design works; features get rebuilt and scaled in `ai` and `voice-switch`, not moved. |

---

## Decisions defaulted

- **TOML** for manifests, proxies, and automations — one format everywhere, serde-native.
- **wasm over native `.so`** for compiled drivers — sandbox and hot reload beat microseconds.
- **Python drivers out of process.**
- **Three SQLite files** — see §7.
- **One crate** until compile times complain.

## Deliberately not here yet

- Driver *signing*. The registry gives provenance (built by our CI from a known repo);
  cryptographic signing waits until sideloading is common enough to be worth attacking.
- Multi-controller. Single node until someone hits its ceiling.
- Accounts and permissions. One trusted LAN.
- Cloud remote access. Offline-first; remote is a later tunnel, not an architectural constraint.
