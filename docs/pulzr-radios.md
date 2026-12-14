# Zigbee and Z-Wave on Pulzr

Status: design, plus a first adapter (`core-pulzr`) that runs against Pulzr's own radio
simulators. Nothing here has touched a real radio.

Juno's Zigbee and Z-Wave today are `core-zigbee` and `core-zwave`: Node child processes
around `zigbee-herdsman` and `zwave-js`. This replaces both with the Pulzr stack, so that a
house's radios run on the same code as a Pulzr gateway, and so a device type written once for
Pulzr is a device Juno can drive.

## What Pulzr already has

Read from the checkouts in `~/Documents/Parkeze` on 2026-12-13. pulzr-edge was at v0.5.24.

| Piece | What it is | Matters here because |
| --- | --- | --- |
| `zigbee-bridge` / `zwave-bridge` (pulzar-net, MIT, crates.io) | Native Rust coordinator stacks: `zigbee-host` (EZSP/ASH, Z-Stack/ZNP, deCONZ), `zwave-host` (Serial API, S0/S2, SmartStart, NVM backup). Each comes with a simulator: `zigbee-sim`, `zwave-sim`. | They own the radio. No Node, no herdsman at runtime. |
| `pulzr-edge` (Apache-2.0, public) | The gateway daemon. A **radio module** per coordinator (`RadioModule`: `call(op)` for network operations, `dispatch(cmd)` for device commands). Everything a module says goes into an `Outbox` as Pulzr protocol v1 messages: `up`, `state`, `event`, `cmd/res`, `topology`. | The whole radio layer, already behind one small trait, already tested against the simulators (`tests/zigbee.rs`, `tests/zwave.rs`). |
| Protocol v1 (`pulzr-protocol`) | Device keys `zigbee:<ieee>` and `zwave:<home>.<node>`. `up.r` carries readings, `up.raw` the frame, `state.interview` what the device said it is. Commands are `cmd {id, name, params}`. | It is the seam Juno consumes. It is the same thing Pulzr Net consumes. |
| Radio-module contract (`PulzrOS/docs/radio-modules.md`) | `status`, `form`, `restore`, `backup`, `permit`, `permit-stop`, `remove`, `grant`, `dsk`, `abort`, `replace`, `channel`, `map`, and so on, for both protocols. Network operations are a person's act. They never arrive over MQTT. | Juno's coordinator actions map onto it one for one. |
| `pulzr-codec` (Apache-2.0) | wasmtime + QuickJS runtime for TTN-style `decodeUplink`/`encodeDownlink` codecs. It runs zigbee-herdsman-converters bundles as "library codecs". | This is where per-device knowledge lives on Pulzr. It is the long-term home of what `core-zigbee/src/map.mjs` does. |
| `parkeze.net/adapter-ingest` (cloud, Python) | It matches an interview to a device definition, decodes raw ZCL through pulzr-codec, and turns a high-level `set` into `zigbee.zcl` steps. | **Cloud only.** This is the piece that does not exist locally. See below. |

The edge decodes only standard clusters on its own. A Zigbee `up.r` carries `state` (On/Off),
temperature, humidity, occupancy, battery, power and similar. Brightness and IAS-zone contact
are not in it. Device commands at the edge are raw: `zigbee.zcl`, `zigbee.zdo`, `zigbee.wait`.
Z-Wave is better off: values arrive named (`current`, `air_temperature`), and `zwave.set
{field, value}` writes them, all locally.

## How Juno hosts it

```
core ──adapter wire (stdio JSON)──▶ core-pulzr ──RadioModule::call/dispatch──▶ pulzr-edge zigbee/zwave module
  ▲                                      │  ▲                                          │
  └──── Present / Push / Config ◀────────┘  └──── Outbox: protocol v1 up/state/event ◀─┘
                                                                     zigbee-host / zwave-host ──▶ radio
                                                                     (/dev/ttyUSB0, or tcp://host:port)
```

`core-pulzr` is an ordinary Juno adapter (`runtime = "adapter"`, driver id `juno.pulzr`). Core
spawns and supervises it exactly as it does `core-zigbee`. **Core does not change.** The
adapter wire, coordinators, offers, adoption and actions are all as they are today.

Inside, the adapter links `pulzr-edge` as a library, with only the `zigbee` and `zwave`
features. For each coordinator in the project it starts that protocol's radio module, drains
the module's outbox, and calls the module's ops directly. There is no MQTT broker, no control
socket, and no cloud.

Why a library, not pulzr-edge's own processes plus a broker:

- **Core is a client and never a broker** (`src/transport/mqtt.rs`). pulzr-edge wants one. A
  mosquitto on every controller, only so two processes on the same box can talk, is a service
  to secure and supervise that buys nothing.
- **Pulzr keeps network operations off MQTT on purpose.** It sends them only over a root-only
  socket, because opening a mesh is a person's act. In Juno that act is an installer pressing an
  action in the configurator, which already reaches the adapter over its pipe. Calling
  `RadioModule::call` from there keeps Pulzr's rule. It does not route around it.
- **The contract is still Pulzr's.** What the adapter reads from the outbox is byte for byte
  what Pulzr Net would receive. So a later opt-in uplink to Pulzr Net is a second consumer of
  the same outbox, not a different integration.
- **One process for every radio,** which is Juno's rule for adapters (see `src/driver/adapter.rs`).
  Both stacks are Rust in tokio tasks, so a panic in one module's task does not end the
  process. Pulzr runs one process per radio on a gateway. That is a choice a gateway can afford
  and a fanless controller should not need.

### Coordinator lifecycle

A coordinator is a Juno device under the adapter, with three properties:

- **Radio address**: `/dev/ttyUSB0`, or `tcp://host:port` for a network-attached radio.
  `tcp://` is a raw serial stream, like ser2net. It is not `zigbee-ap`'s TLS transport.
- **Protocol**: `zigbee` or `zwave`.
- **Channel**: Zigbee only.

1. `Down::Open` → the adapter writes the radio's file (`{radio, protocol}`) under
   `$JUNO_ADAPTER_STATE/<coord>/`. It points `Paths` there and starts the module.
   If that file already names the other protocol, `Open` is refused and nothing on the radio
   changes: pointing a Zigbee coordinator at a Z-Wave stick must not erase either.
2. The adapter waits for the module to report `unformed` (a Z-Wave stick says `down` for a few
   seconds while it starts), then **forms** a network with keys it generates. It then takes a
   `backup` and returns it as `Up::Config`, so the network key lives in the project. That is the
   same promise core-zigbee makes ("the network key is the crown jewels"). The open coordinator
   backup format is the one Zigbee2MQTT and ZHA read, so a mesh can move between systems.
3. If the radio's file is gone but the project still holds a backup (a replaced controller, or
   a reinstalled package), the adapter **restores** it instead of forming. A mesh is never
   orphaned by a reinstall.
4. Inventory: each device's `state.interview` turns into an `Up::Present` node. The node id is
   the Pulzr device key (`zigbee:00124b…`, `zwave:c0ffee01.5`). It is stable and unique across
   networks. The inventory rides in `Up::Config` beside the backup (`{backup, devices}`), so a
   restored controller offers its devices again without re-interviewing each one.
5. `up` → `Up::Push` with ordinary notifications. A `Down::Command` → one or more Pulzr `cmd`s →
   `RadioModule::dispatch`. Its `cmd/res` comes back as `Up::Result`.
6. pulzr-edge takes its own backup after a join (`network.backup`). The adapter forwards it as
   `Up::Config` too, so the project never holds a backup older than its newest device.
7. `Down::Shutdown` waits 2.3 s before exiting. zigbee-host writes its device store 2 s after a
   change, and an adapter that exits sooner forgets the device that just joined. Core's grace
   period is 3 s.

Actions (all `on = "coordinator"`) are the radio ops: `permit_join` → `permit`/`permit-stop`,
`remove_node` → `remove`, `backup` → `backup` (and `Up::Config`), `grant`/`dsk` for S2, and
`rediscover`, which reloads the extensions (core calls it after a driver package is installed).

## A Pulzr device as a Juno proxy

Today the mapping is built in. It covers devices that implement the standard clusters and
command classes, which is what the house's loads are.

| Pulzr device says | Juno node | Readings → notification | Command → Pulzr |
| --- | --- | --- | --- |
| Zigbee Level Control (0x0008) + On/Off | `light {dimmer: true}` | On/Off `state` → `level_changed 0/last`; Level `current_level` → `level_changed` | `on`/`off`/`toggle` → `zigbee.zcl` On/Off; `set_level` → Move to Level (with On/Off) |
| Zigbee On/Off (0x0006) only | `switch` | `state` → `switch_changed` | `on`/`off`/`toggle` → `zigbee.zcl` On/Off |
| Zigbee IAS Zone (0x0500), contact | `sensor {kind: door, is_boolean}` | zone status bit 0 → `detected_changed` (open = detected) | none |
| Zigbee temperature, humidity, occupancy | `sensor {kind: …}` | `up.r` value → `value_changed` / `detected_changed` | none |
| Z-Wave Multilevel Switch (CC 38) | `light {dimmer: true}` | `current` 0–99 → `level_changed` | `on` → `zwave.set current 255`, `set_level` → 0–99 (100 % clamps to 99, never 255) |
| Z-Wave Binary Switch (CC 37) | `switch` | `current` → `switch_changed` | `zwave.set current true/false` |
| Z-Wave Binary Sensor (CC 48) | `sensor {kind: door, is_boolean}` | the boolean → `detected_changed` | none. Notification CC (113) waits for zwave-host to decode it |

Lock, thermostat, blind and remote are not mapped yet. They stay offered-but-unknown rather
than guessed. Locks in particular wait for S2 inclusion to be exercised on a bench.

## How a Juno driver extends a Pulzr device type

This is the point of the move. There are three layers, from no code to code, and each falls
back to the one below it.

1. **The standard mapping** above, built into `core-pulzr`. It covers anything that follows the
   ZCL or Z-Wave specification.

2. **A declarative extension.** A Juno driver ships `decoders/*.json`, the mechanism core
   already has: core collects every installed driver's decoders into one directory and passes
   it to adapters as `JUNO_DECODERS` (`Runtime::collect_decoders`). A Pulzr extension is one of
   those files with a `pulzr` block:

   ```json
   {
     "pulzr": {
       "match": { "protocol": "zigbee", "manufacturer_name": "Acme", "model_id": "AC-DIM-1" },
       "kind": "light",
       "capabilities": { "dimmer": true, "min_on_level": 10 },
       "readings": { "brightness_pct": { "notify": "level_changed", "arg": "level" } },
       "commands": {
         "on":  [{ "name": "zigbee.zcl", "params": { "endpoint": 2, "cluster": 6, "frame": "AQAB" } }]
       }
     }
   }
   ```

   `match` uses what the device told Pulzr in its interview. For Zigbee that is
   `manufacturer_name` and `model_id`. For Z-Wave it is `manufacturer`, `product_type` and
   `product_id`. Anything the file names wins over the standard mapping, and everything it
   leaves out falls through to it. A wrong extension therefore costs one device and never the
   mesh.

3. **A Pulzr device type with a codec.** This needs one piece Pulzr does not have yet (below).
   A device type's `decoder.js`/`encodeDownlink` and its `fieldSchema` are what turn a
   manufacturer's frames into named fields and a `set` into `zigbee.zcl` steps. Once the adapter
   runs pulzr-codec locally, an extension's `match` may instead name a device type, and its
   `readings` map that type's fields. A device author then writes the codec once, for Pulzr, and
   a Juno driver is only the contract mapping on top. That is the "Juno driver as an extension
   of a Pulzr device type" the owner asked for, with Pulzr Net and Juno running the same codec.

### Devices that do not speak standard Zigbee: Control4, and converters as processes

Some devices cannot be described by a mapping table. Control4's SR-260/SR-250 remotes and its
dimmers talk on private profiles (0xC25C carries ASCII text, not ZCL), expect the coordinator to
hold endpoints on those profiles, and fail the standard interview. `control4-z2m` already knows
how to drive them, as Node code. The owner's rule: the stack and the adapter get **generic**
primitives, and everything Control4-specific stays in the converter (`pulzr-control4`, which
hosts control4-z2m's runtime unmodified).

That converter is the fourth extension layer, the equivalent of a Zigbee2MQTT external
extension: **a child process that core-pulzr feeds protocol v1 for the devices it claims.**

- A driver package declares the converter and its claim: the profiles it handles, or IEEE
  prefixes. Core already delivers driver files to the adapter (`JUNO_DECODERS`), so the claim is
  one more `pulzr` block, with an `exec` beside it.
- core-pulzr starts the process and writes it, one JSON line each, the `up`, `state` and `event`
  messages of claimed devices and of the coordinator, unchanged from the outbox.
- The process writes back protocol v1 `cmd`s (`zigbee.aps`, `zigbee.zdo`, …), which core-pulzr
  dispatches and answers with `cmd/res`. It also writes Juno `Present`/`Push` for its nodes. Juno
  commands for a claimed node go to the process instead of the standard mapping.
- A device that fails the standard interview is still kept, and is offered to whichever
  converter claims it. The standard mapping never describes one.

This is built (core-pulzr `src/converter.rs`; the wire and the declaration are documented
there and in its README). It is tested against `zigbee-sim` with a small example converter that
claims a plug by address, drives it, and keeps it across a restart. The coordinator endpoints
a converter declares are added to the radio when it starts (pulzr-edge's `[[zigbee.endpoint]]`,
pulzar-net/pulzr-edge#1), and a text frame a device sends to one on Control4's 0xC25C profile
reaches the converter byte for byte. core-pulzr pins pulzr-edge to that merged commit until a
release is tagged. Control4 is EmberZNet-only for now: Z-Stack allows one profile per endpoint.

What the Control4 converter needs, and where each piece lives (checked against pulzr-edge v0.5.24
and zigbee-host 0.4.2):

| Need | Today | Gap, and where it goes |
| --- | --- | --- |
| 1. Coordinator endpoints on private profiles: 0xC25D on 2 and 0xC4, 0xC25C on 0xC5, 0xC25E for outlets | Only endpoint 1 on Home Automation (`ezsp_adapter.rs`). The NCP drops frames for endpoints it does not have. | **zigbee-bridge:** extra endpoints from the host config (Ember AddEndpoint; ZNP and deCONZ later). **pulzr-edge:** pass them through from the radio's config. Replaces the Control4-only `feat/control4-sr260` branch. |
| 2. Every frame on those profiles up untouched, including non-ZCL text, with link details | `up.raw` plus `link.zigbee` already carry the frame, profile and endpoints, but zigbee-host drops a frame that does not parse as ZCL. | **zigbee-bridge:** emit `HostEvent::Frame` for non-ZCL application frames too. pulzr-edge's `up_body` already handles an unparsed frame. |
| 3. Do not answer Control4 identity reads in the stack | zigbee-host answers every Read Attributes sent to the coordinator (`answer_read`). | **zigbee-bridge, generic:** answer reads and send Default Responses only on endpoints the stack owns. Reads to configured extra endpoints go up as frames like any other. That needs no "a runtime is attached" switch, because the endpoint's owner answers. |
| 4. Raw send on any profile, including Home Automation, with an ack and a delivered/failed result | `zigbee.zcl` takes `profile` and `src_endpoint`, and answers `delivered`/`failed`, but `zcl_raw` overwrites the sequence number. That corrupts non-ZCL payloads and replies that must echo the device's sequence. | **zigbee-bridge:** a raw APS send that leaves the payload as given. **pulzr-edge:** `zigbee.aps {endpoint, src_endpoint, profile, cluster, payload, ack}`. |
| 5. Route refresh, address lookup, bind to the coordinator, standard attribute reads | `zigbee.zdo` covers NWK/IEEE address requests and Bind_req; `zigbee.zcl` covers reads. | **Route refresh** (many-to-one or route discovery) has no op: **zigbee-bridge + pulzr-edge**, as a `zigbee.route` command. |
| 6. Network snapshot plus joined, announce and left events | `topology` (passive and on `map`), `network.joined` and `network.left` exist. zigbee-host emits `DeviceAnnounced`, but pulzr-edge does not publish it. | **pulzr-edge:** a `network.announce` event. |
| 7. Keep Control4 devices that fail the standard interview | pulzr-edge keeps them and publishes `state` with an incomplete interview. | **core-pulzr:** done. They are kept, and offered to a claiming converter. |

Items 1–6 are generic stack changes in pulzar-net. The Control4-on-Pulzr session owns them; this
work does not change zigbee-bridge or pulzr-edge. Their PRs are pulzar-net/zigbee-bridge#15 and
pulzar-net/pulzr-edge#1. Item 7 and the converter seam are core-pulzr's, and are built. Until
the Control4 converter (`pulzr-control4`, a `runtime = "extension"` package) has run against a
real radio, the remotes stay where they are.

## Which repository holds what

**junohouse**

- `core-pulzr`: the adapter, the standard mapping, the extension loader, and its tests against
  `zigbee-sim` and `zwave-sim`.
- `core`: this document. No code change is needed. The adapter seam, `[children]`, actions and
  `JUNO_DECODERS` already do everything required.
- `driver-sdk`: unchanged.

**pulzar-net.** None of this is required for the adapter to run. All of it is what
"run locally" still lacks:

1. **A local device library.** `adapter-ingest/library.py` does identify, decode, configure and
   the `set` → `zigbee.zcl` loop. Today it is cloud Python. It wants to be a Rust crate on top of
   pulzr-codec (say `pulzr-library`), with the herdsman/zwave-js catalog bundles cached on disk
   from `oss.pulzr.net` and pinned. Pulzr Net's ingest and the Juno adapter would then both call
   it. **This is the large change, and it needs the owner's go-ahead before it starts.**
2. **Brightness, color and IAS contact in `zigbee-bridge::exposes`.** These are small and
   standard-cluster only. Until they land, the adapter decodes those few attributes itself from
   `up.raw`.
3. **Control4 radios and devices.** See "Devices that do not speak standard Zigbee" above for the six generic stack changes. EM357 on the EA-1 and SR260 support exist only on zigbee-bridge's local
   branch `feat/control4-sr260`, whose remote branch is gone. They are not in v0.4.2, which is
   what pulzr-edge uses. The Control4-on-Pulzr session owns this.
4. **pulzr-codec as a slim library.** It currently pulls axum, reqwest and tokio for its HTTP
   service. A `default-features = false` runtime-only build would let the adapter embed it.
5. **PulzrOS only:** `edge-config` refuses to start until a gateway is adopted with cloud broker
   credentials. That does not affect Juno, which never runs PulzrOS's wrapper. It would matter if
   a Juno controller should also be a Pulzr gateway.

## Retiring core-zigbee and core-zwave

There is no migration in the code (see `CLAUDE.md`). A project that uses `juno.zigbee` keeps
working, and the new adapter is a different driver beside it.

1. **Now:** `core-pulzr` is installable next to the old adapters. New radios go on it. The
   house has no Juno-managed mesh yet. The 9 Z-Wave loads are on a Vera and the SR-250 remotes
   are the Control4 session's. So the cut-over is a re-inclusion that was going to happen
   anyway, not a move.
2. **Feature parity**, tracked in `core-pulzr`'s README. Needed: locks and thermostats; remotes
   (the Control4 session); the mesh page (`Up::Detail` from `topology`); presence hold and
   sensitivity (core-zigbee's `set_presence_*`), which want layer 3 above.
3. **A deliberate mover**, if one is ever needed for an existing `juno.zigbee` mesh. It is a
   tool somebody runs once: it reads herdsman's `coordinator_backup.json` (open coordinator
   backup, the same format) and calls `restore` on a `juno.pulzr` coordinator. It never runs at
   startup.
4. **Then** the two Node repos are archived and the registry stops offering them. Not before
   there is a project with no `juno.zigbee` or `juno.zwave` device in it.

## What is verified, simulated, and missing

See the `core-pulzr` README for the current list. In short:

- **Verified against the simulators** (`core-pulzr/tests/sim.rs`, through the real pulzr-edge
  modules and the real zigbee-host/zwave-host stacks): forming, permit-join, adoption of a
  Zigbee plug (switch), dimmable lamp (light) and door contact (sensor, IAS), on/off/toggle with
  `Result` and state notifications, a door opening, backup, a restart that keeps the mesh and
  its devices, refusing the wrong protocol, and a restore from the project's backup onto a blank
  radio. Z-Wave: forming, including a switch, on/off.
- **Verified once by hand under core itself:** core's `Runtime` installed the package, spawned
  the adapter against `zigbee-ncp-sim`, stored the network key in "adapter config", and adopted
  and switched a simulated plug. That check is not in CI.
- **Simulated only, or not checked:** no real radio has been opened. Dimmer level is checked to
  the bytes of the Move to Level frame, because `zigbee-sim` has no Level Control. After a
  restore, delivery to a device is not checked, because `zigbee-sim` drops its mesh on restore.
  S2 inclusion, locks and Z-Wave Notification sensors are not exercised (zwave-host does not
  decode Notification CC yet).

## Open questions for the owner

- **openHC's radio.** pulzr-edge takes `/dev/tty…` or `tcp://host:port` as a raw byte stream.
  If openHC only exposes the EA-1's EM357 through MQTT, ASH's millisecond timers will not
  survive the trip. It needs a raw TCP serial endpoint on the box (or pulzr-edge running on the
  EA-1 itself).
- **One process for both protocols, or one each.** One is the default. Splitting into two
  packages from the same crate is cheap if Zigbee and Z-Wave should fail apart.
- **Layer 3 in pulzar-net** (the local device library). It needs the owner's say before it
  starts.
