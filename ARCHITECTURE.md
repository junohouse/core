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

## 0. Execution model — control plane and data plane

**Read this first.** Everything below it is *what* the system models; this is *how it runs*,
and it is the part that is easy to break by accident. Three invariants hold it together, and
each one is enforced by structure rather than by remembering, because each one has already
been broken by somebody who knew the rule.

### The two speeds

| | Control plane | Data plane |
| --- | --- | --- |
| What | Programming changes: a device added, a cable moved, a rule edited, a driver installed | A keypad press, a motion sensor, a remote asking for a source |
| How often | Rarely, and a person is watching | Constantly, and it is the only latency anybody feels |
| Allowed to | Walk every device, rebuild indexes, touch a disk, take a second | Look things up, decide, put bytes on a wire |

The rule that follows from it: **anything whose cost grows with the size of the house belongs
on the control plane.** A house with five hundred rules must not make pressing a light switch
slower than a house with five.

This is what Crestron does by compiling SIMPL, and what Control4 does by resolving bindings at
project-build time. Neither searches a graph when you press a button.

### What the control plane precomputes

Three things used to be worked out on every press. All three are now built when *programming*
changes and looked up when something happens.

**The compiled rule set** — `house::program`. Which rules a signal can wake is a function of
the rule set, not of the press. It used to be a scan of every rule crossed with every trigger
crossed with every pending event, repeated up to `MAX_CHAIN` rounds and again for the timer
pass: the cost of pressing a keypad grew with how much of the house had been programmed. It is
now two hash probes.

The index only *narrows* — `matches` still decides, so `to`, `op` and the order rules fire in
are untouched. Clock triggers are deliberately absent: nothing a device does can wake 07:00,
and the scheduled pass still scans because it runs once a minute. The lookup is nested maps
rather than a `(BindingId, String)` key, because a tuple key can only be probed by *building*
one, and allocating a `String` per state change is the thing this was supposed to remove.

**The wiring** — `house::path::Topology`. `route` rebuilt the whole AV graph per call: every
device crossed with every connection it declares, three fresh `HashMap`s, then a linear scan of
every endpoint to find where to start and another to find where to finish. Then again for the
audio path, and again per room in `devices_in_use_elsewhere`. The module doc had claimed "then
cached" since it was written; there was no cache.

What deliberately did **not** move is the search. Path cost adds two for a device that is cold,
so which path wins depends on what is currently switched on — precomputing routes wholesale
would have frozen that and quietly started waking devices it used to avoid. Only the wiring is
precomputed; the search still runs live. Routing behavior is unchanged, which is why the AV
tests pass untouched.

**The rendered house** — `api::Renders`. `/project` is a pure function of the house, and twenty
panels polling it were re-deriving the same answer twenty times a second while holding the
runtime lock. See §0b.

### What was measured

Every number here came from a test that fails if it regresses, and each was reproduced by
mutating the fix back out. They are in one place because the arguments in this document rest
on them.

| | Before | After |
| --- | --- | --- |
| One unplugged device on a live IP | **5.7 s** of frozen house | its own timeout, nobody else's |
| Four devices at 400 ms each | 1.6 s, serial | ~400 ms, concurrent |
| A driver's single follow-up request | **29 requests** on the wire | 1 |
| `/project`, one poll | 3.8 ms | 193 µs |
| `/project`, twenty panels at 1 Hz | 73 ms of every second | 0.12 ms |
| Installing a driver | house stops answering entirely | answers in < 2 s, work continues |
| Pairing a device | request blocks for the conversation | answers in < 600 ms |
| Waking rules on an event | scan of every rule × trigger × event | two hash probes |
| Working out an AV path | whole graph rebuilt per call | built when the wiring changes |
| Hourly mining | ~33 ms holding the house | unchanged, and now bounded by a test |

The last row is there deliberately. It was *assumed* to be a freeze on the strength of a
comment, measured at 33 ms, and left alone — a bound in `tests/mine_timing.rs` rather than a
fix nobody needed.

### Invariant 1 — the runtime lock is never held while a socket is open

`Runtime` sits behind one lock, and everything needs it: every API request, every rule, every
press. So anything held across a network call is a freeze of *the whole house*, not of the
device involved.

This was broken. `Io::pump` performed HTTP inline while holding the lock, on the 200 ms tick
and again in `settle`, so one unplugged device on a live IP froze every room for the length of
its timeout — **measured at 5.7 seconds**, against a 3 s connect and 6 s read budget.

`transport::pump` is now three phases, and the middle one holds nothing:

```
take     lock, drain the outbox, unlock                    microseconds
perform  no locks at all. HTTP concurrently, one per device seconds, and nobody waits
deliver  lock, feed the answers back, unlock               microseconds
```

HTTP can do this because it needs nothing from `Io` — it never touches the connection map. A
held connection does, so `LineSpec` reads the address and credentials out of the project while
the lock is cheap, and opening the socket then needs no runtime at all.

Anything a reply asks for lands back on the outbox and is taken by the next round: one level
of chaining per round, `MAX_ROUNDS` of them. That bound is load-bearing — see invariant 3.

Reaching it is reported rather than absorbed. A driver answering its own answers forever used
to look, from outside `pump`, exactly like finishing: an empty problem list, and the requests
still queued simply dropped — a device that was never told anything, reported as success. The
same applies to `MAX_CHAIN` in the rule engine, where the truncated thing is a rule that
silently did not run. Both now say what they abandoned.

*Guarded by* `tests/pump.rs`, which measures the wall clock rather than reading the code.
Holding the lock across the perform phase reproduces the 5.7 seconds; making the requests
serial turns four devices at 400 ms into 1.6 seconds instead of 400.

### Invariant 2 — derived state cannot drift from what it is derived from

Two things are computed from the project and cached. Both are on the press path, so both would
be a freeze if rebuilt there, and both would be a *wrong house* if allowed to go stale.

| Derived | From | Kept honest by |
| --- | --- | --- |
| `program.triggers` — which rules a signal can wake | the rule set | `Runtime::rules_mut()`, the only mutable door, which recompiles when it drops |
| `topology` — the wiring, per signal | devices, their drivers, the cables | a fingerprint checked on **every read** |

Two different mechanisms, because the surfaces differ. The rule set is touched in seven
places, so making the field private and routing them through a guard is proportionate — and
the compiler finds every site for you. The project is touched in about two hundred and fifty,
so instead the topology validates itself on read: a fingerprint over exactly what the graph is
built from costs about a microsecond against the tens a rebuild costs, and there is nothing to
forget.

**Why this is structural rather than documented:** three separate places in this codebase
stated an invariant in a comment and broke it on the next line — I/O under the runtime lock, a
"snapshot" that took the lock, and a route cache the doc described and nobody wrote. A rule
that has been broken three times by people who knew it is not a rule, it is a wish.

The exception is deliberate and marked: bumping a rule's run counter after it fires goes
*around* the guard, because that happens on the data plane and recompiling there would be
exactly the mistake this prevents.

### Invariant 3 — a driver's intentions are executed exactly once

`process` puts every `Http` and `Tx` a driver asks for onto the outbox **and** returns it in
the event list. Both are needed — the outbox is the work queue, the returned list is what the
caller reports — but only one of them may be executed.

This was broken too, and it compounded: `flush` carried out the returned list while the same
events sat on the outbox, so every follow-up went out twice, and each execution delivered a
reply that queued another. A driver asking for one thing when its first reply arrived produced
**twenty-nine requests**. That is the ordinary shape of a two-step protocol — a Roku app list,
a receiver echoing status — so it was happening to real devices on every poll.

Deliver, and stop. The next round takes it off the outbox once.

*Guarded by* `tests/pump.rs`, counting what reaches a socket.

### What runs where

**Async shell, synchronous core.** `axum` answers the socket; every route that touches the
house hands straight off to a blocking thread through `api::in_the_house`. Nothing behind that
seam knows tokio exists — dispatch, the rule engine and the drivers are ordinary blocking code,
and the driver ABI is `extern "C"` and could not be awaited even if they were not.

The edge is async because the things at the edge want it: many idle connections, held event
streams, and an MCP server that ships as a tower service. The core is synchronous because the
work is microseconds of decision behind one lock — and because an `.await` in the middle of a
state transition is precisely the hazard invariant 1 exists to prevent. An async mutex held
across an await stalls a house exactly as a blocking one does.

| | Holds | Does |
| --- | --- | --- |
| tokio executor | nothing | accepts, routes, holds idle connections and event streams |
| Blocking pool (`in_the_house`) | `rt` briefly, per route | decides, queues to the outbox, then `settle` |
| Housekeeping, 200 ms | `rt` briefly | `poll_due`, `tick_schedules`, `tick_timers`, `tick_adapters` — all in-memory |
| Housekeeping, then | nothing, then `rt` | `transport::pump` and `listen`, phases as above |
| Adapter readers, one per coordinator | never `rt` | park frames; `tick_adapters` is the only place their traffic lands |
| Scoped, one per in-flight HTTP | nothing | one request |

Two locks exist. `rt` protects the house; `io` protects the map of held connections. **`io`
may be held while `rt` is not. `rt` must never be held while a socket is open** — and now also:
**never across an `.await`.**

Neither poisons. `std::sync::Mutex` marks itself poisoned if a thread panics while holding it,
and every later `lock()` fails — so one bug in one request took the entire house down until
somebody restarted it, permanently, from a fault that affected a single light. That trade makes
sense for a program that can abort; it is the wrong one for a house. `parking_lot` does not
poison, and the guard is still `!Send`, so the compiler still refuses to let one be held across
an `.await`. Panicking mid-transition may leave a value stale, and the next poll of that device
corrects it — a house that recovers by itself beats one that is certainly dead.

`juno-ui` is the same shape and the same stack — axum, `tower-http`'s `ServeDir` for the
files, `hyper` for the forwarding. It holds no shared state at all, so it needs none of the
lock discipline above; what it needs is to not have been written by hand, which is the whole
of its story. See its module note.

### Known ceilings

Marked in the source with `ponytail:` and collected here because they are the things most
likely to matter next.

- **Writes to held connections are serial**, behind the one `io` lock, each bounded by a 250 ms
  read. The runtime is free throughout. Give `Io` a lock per device if a rack of serial gear
  makes it show up.
- **Mining holds `rt`**, hourly, measured at ~33 ms over a month of history across fourteen
  bindings — imperceptible, and bounded by `tests/mine_timing.rs`. Co-occurrence pairs
  bindings, so an estate with two hundred may behave unlike a house with fourteen; if that
  bound trips, mine against a detached copy rather than raising the number.
- **`POST /setup/adopt` and `POST /import` still hold `rt` while they work.** Adopt is short;
  import unpacks an archive, which is disk rather than network and bounded by the file, but a
  project with its drivers bundled is tens of megabytes.
- **`POST /import` holds `rt` while unpacking an archive.** Disk, not network, and bounded by
  the file — but a project with its drivers bundled is tens of megabytes.
- **One thread per request**, unbounded. Fine at "a person talking" rates.
- **Path cost depends on live state** — `cost` prefers a device that is already on — so routes
  cannot be fully precomputed, only the wiring. Enumerate candidate paths on the control plane
  and score them on the data plane if the search ever matters.

## 0a. Three things, followed all the way through

The invariants above say what may not happen. These say what does. Everything here is one path
through the code, in order, with the reason for each hand-off — because the shape only makes
sense once you have watched something cross it.

### A keypad press turns on a light

1. **The press arrives.** A driver's reader thread has been sitting on a held connection and
   hears a button. It parks a frame; it does not touch the runtime. Reader threads never take
   that lock — `tick_adapters` is the only place their traffic lands, which is what stops a
   chatty device from competing with a person.

2. **The 200 ms tick picks it up.** `housekeeping_loop` takes the runtime, runs `poll_due`,
   `tick_schedules`, `tick_timers`, `tick_adapters`, and releases. All of it is in-memory
   bookkeeping — microseconds — because everything that touches a network is below, with the
   lock released.

3. **The frame becomes an event.** `deliver_and_fire` hands it to the driver, which returns
   `HostCall`s: what it *wants*, never what it did. A `Notification` for the button, perhaps a
   `SetState`. Drivers never open sockets; that is the property that makes the whole rest of
   this possible.

4. **Rules are woken by lookup, not by scanning.** `fire` asks the compiled index which rules
   named this binding and this key. Two hash probes. The index only narrows — `matches` still
   decides, so `to` and `op` mean exactly what they say — and candidates come back in
   declaration order, because a person who wrote "arm the alarm" after "lights off" is entitled
   to that order.

5. **The rule's action dispatches.** `command(binding, "on", …)` crosses the proxy boundary
   into the light's driver, which returns more `HostCall`s. An `Http` or `Tx` among them goes
   onto the **outbox** and is *also* returned. Both are needed — the outbox is the work queue,
   the return value is what the caller reports — and executing both is the bug that once sent
   every follow-up twenty-nine times.

6. **The lock is released.** Nothing has gone on a wire yet.

7. **`transport::pump` performs it.** Take the outbox under the lock; release; run every HTTP
   request *concurrently, holding nothing*; re-acquire only to feed the answers back. A device
   that has been unplugged costs its own timeout and nobody else's.

8. **The answer comes back as an event.** `http_response` is delivered to the driver like any
   other notification. Anything it asks for lands on the outbox for the next round — one level
   of chaining per round, bounded.

9. **The revision moves**, because state changed. Every held `/events` stream sees it within
   50 ms and every screen re-reads a view that costs 193 µs.

10. **History is written later.** The journal is drained by `Housekeeping` with no lock held.
    A light must never wait for a disk.

### Somebody installs a driver

1. **The request returns immediately** with a job id. It does not wait, and that is not about
   locks: a registry fetch can take minutes, and a held socket is a configurator showing a
   spinner and a phone deciding the network is broken.

2. **Asking again joins it.** Keyed on kind and subject. Without this, the fix for the spinner
   *causes* a second download into the same directory.

3. **The job fetches with no runtime at all.** `fetch_for_install` is a free function — the
   compiler cannot stop somebody holding a lock across it, but there is no `self` here to have
   come from a guard.

4. **It says what it is doing** by bumping the revision, so progress arrives on the same
   channel as everything else rather than needing one of its own.

5. **Only the last step takes the house**, and it is the fast one: `install_fetched` registers
   what is already on disk.

### Somebody pairs a device

A pairing is not one long operation. It is turns — "press the link button", then poll until it
has been — with a person in the middle. So:

1. **`/setup/start` answers with a job**, and the turn runs behind it.

2. **The flow drives itself.** `discovery::drive` asks the driver what to do next. `Fetch` and
   `Session` are the two steps core performs itself; everything else means a person is needed.

3. **The lock is taken per driver turn and never for the network.** `drive_shared` gives the
   state machine that policy; the `&mut Runtime` path gives it the other, holding throughout,
   and the tests use that one. One machine, two policies — rather than two machines that drift.

4. **When the flow needs a person it parks**, the job finishes carrying the session, and the
   next request resumes from it. That parking already existed; what changed is that the polling
   *between* parks stopped happening inside a request.

## 0b. Keeping a screen current

Two halves, and they only work together.

**Rendering once per change.** `/project` is a pure function of the house, and twenty panels
polling it were re-deriving the same answer twenty times a second while holding the runtime
lock — 3.6 ms a render on a thirteen-device house, so 73 ms of every second. It is now rendered
when the house changes and handed out as text: 193 µs a poll, which is what `/health` costs.
The win is not that a render got faster, it is that **the cost stopped scaling with how many
people are looking**.

Keyed on `Runtime::revision`, bumped where changes already funnel — the two journal appends,
the recompile behind a rule edit, and `settle` for project edits that change a view without
changing any device's state. A render also expires after 200 ms, as a backstop rather than the
mechanism: that surface is small but not zero, so a bump nobody adds costs a fraction of a
second of staleness instead of a permanently wrong screen.

**Telling the screen.** `GET /events` holds a server-sent-event stream and emits the revision
whenever it moves. It deliberately does not send the change: the screen re-reads a view that
now costs nothing, so there is no incremental state to apply wrongly, no ordering to get wrong,
and a client that misses an event catches up on the next one.

That combination is why the polling half had to come first — push is only cheap because a
re-read is. Latency is under the 50 ms the stream looks at the counter on; a thread per held
stream, asleep, which is nothing for the number of screens a house has.

## 0c. Work that takes longer than an answer should

`driver::adapter` states the rule and calls it load-bearing: **core never waits.** A command to
a radio queues a frame and returns; the light's new level arrives later as an ordinary
notification. That is what makes a wedged Node process a line in a log rather than a frozen
living room.

Two things never got the rule. Installing a driver crosses the internet twice; pairing a device
is a conversation with a bridge. Both ran inside a request, holding the house — measured at a
total stall, `tests/install.rs`.

Releasing the lock fixes the freeze and leaves four problems standing, which is why that alone
was not the answer:

- **The request still hangs.** Five minutes of held socket is a configurator showing a spinner
  and a phone deciding the network is broken.
- **Nothing can say how it is going.** "Fetching the index", "downloading", "installing" are
  all the same blank wait.
- **Nothing can be cancelled.** A download nobody wants finishes anyway.
- **A retry starts a second one**, into the same directory. That is how a spinner becomes a
  corrupted install.

So slow work stops being request-scoped. A request *starts* a job (`api::job`) and answers
immediately with its id; the job runs on its own thread, taking the house only for the fast
steps; and progress is published by bumping the revision — so a screen hears about it over
`/events`, the same way it hears about everything else. No second channel, no polling loop, no
mechanism to keep in step with the first one.

Two details that are the difference between this working and merely existing:

- **Asking twice joins the job already running**, keyed on kind and subject. This is the
  retry case, and without it the fix for the spinner *causes* the corrupted install.
- **A running job is never forgotten**, however old, because something is still holding a
  thread for it. Only finished ones age out.

Not a queue, not a scheduler, and not persisted: a job lost to a restart should be started
again rather than resumed, because half an install is not a thing to pick up in the middle.

**Pairing is the case that shaped this.** A conversation with a bridge is *not* one long
operation: it is turns — "press the link button", then poll until it has been — with a person
in the middle. So a job here runs one turn and finishes, carrying the session in its result;
the next request resumes from it. The flow already parked when it needed a person, which is
why this fitted: what changed is that the *polling between* parks stopped happening inside the
request, and stopped holding the house. `discovery::drive` is the state machine and has no
opinion about locking; `drive_shared` gives it one lock per driver turn and none for the
network in between, so the same machine runs under a held lock in a test and a per-turn one in
production rather than there being two of it to disagree.

**Not a child process**, and the distinction is worth stating because adapters are. An adapter
is a child because it runs *somebody else's* protocol stack — `zwave-js`, `zigbee-herdsman` —
so the isolation is about foreign code and unbounded memory. A download is our own code doing
I/O; a process would buy IPC to debug and nothing else. What the child was there for is the
rule, not the mechanism.

## 0d. Where a cluster would attach

Not built, and worth knowing the shape before it is. The reason `Runtime` is moving toward
being an actor — one owner, an ordered command stream — is that **an actor is a replicated
state machine**: ordered commands in, deterministic transitions out. Swap the channel for a
replicated log and the state logic does not change. A `Mutex<Runtime>` can never be clustered,
because there is no command stream to replicate.

Two things must be true before that is possible, and both are cheap now and expensive later:

- **Commands must be data.** `house::command::Command` is that type: what a keypad, a rule,
  the assistant or a device report does, expressed as something that crosses a wire. Data
  rather than closures for two reasons, and the second is the one that decided it. A channel of
  closures gives a single owner but enforces nothing — code can open a socket, and running it
  on the owning thread blocks that thread exactly as holding the lock blocked every caller. A
  command has no body to put a network call inside, so the thing invariant 1 forbids becomes
  unsayable rather than discouraged. And a boxed closure does not cross a wire, so it could
  never be replayed.

  `tests` in that module hold the property the whole design rests on: the same commands, in
  the same order, at the same instants, reach the same house — checked *through the serialized
  form*, because that is what a replica would actually receive.

  It **is** the dispatch path. Every runtime write enters through `Issued::apply`: the tool
  surface's device and room commands, and every device report — which is the largest share of
  the stream in a running house. `Runtime::deliver_and_fire` has exactly one caller left, which
  is what makes that structural rather than a convention.

  Two things a rule's own commands are deliberately *not* in the stream. A replica replaying a
  report runs the same rules against the same state and issues the same commands itself;
  recording them separately would apply every automation twice. So `fire` stays inside the
  transition, and `Runtime::command` stays directly reachable from the rule engine.

  Wiring it found a live bug rather than only preparing for a cluster. Nothing on the way in
  had ever set a cause, so every command from every door landed in history as
  `Person(Unknown)` — not by anyone's decision, but because that is what `Runtime` happens to
  default to. The intent log knew which surface a request arrived on and the journal did not,
  so the two records of the same act disagreed, and the miner reads both: a wall keypad weighed
  as if somebody had spoken is a habit promoted to a deliberate instruction. `ai::Ctx` now
  carries a `Surface`, which is a field rather than a default so the compiler asks every door.
  *Guarded by* `tests/ai_tools.rs`.

- **Transitions must be deterministic.** No wall clock or randomness *inside* a transition;
  time arrives as part of the command. `Runtime::now()` reads an injectable clock, `at_time`
  pins it, and the transition path honours it — `tick_schedules`, `tick_timers` and the solar
  conditions all ask the instant the house is being run at rather than reaching past it to the
  wall. `tests/determinism.rs` holds that: replaying a sunset rule at midwinter and midsummer
  must reach opposite conclusions, and the same question at the same instant must always give
  the same answer.

  Two wall-clock reads remain, deliberately. `Runtime::waiting()` reports how many seconds a
  rule has left, which is a live query for the editor rather than a transition — it does mean
  a countdown can sit still for up to the render expiry, which is what that backstop is for.
  `poll_due` schedules polling off an `Instant`, and polling is a node-local decision about
  which controller talks to which device, so it would not be replicated anyway.
- **Commands must be serializable.** Effectively true.

Clustering here is for **reach and resilience, not load**: radios have range, wings have their
own switches, and a large install should not have one box whose failure is a dark house.
Control4 runs thousands of devices through a single Director, so CPU is not the constraint.

The decision to make before writing any of it: whether a keypad may act on a light in the same
room *without* the leader. Saying yes means the log carries facts as well as requests, which is
a different schema — retrofitting it later is a rewrite of the replication layer.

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

A proxy is data, not code — TOML in the SDK's `proxies/`, compiled into the binary, served to
the UI, and rendered into the docs site for driver authors. One source of truth, three
consumers, no drift.

```toml
# proxies/light.toml
name = "light"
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

The built-in `juno.garage_door` is exactly that shape: a `relay` control for the opener's button
and a `contact` for the track sensor, presenting the `garage_door` contract. It presses the button
only when the door is not already where it was sent — the opener's one button reverses, so
"close" on a shut door would open it — and reports `stuck` when the door has not arrived after its
travel time. "Left open ten minutes" is then an ordinary `state_for` rule with a `notify`.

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
[junohouse](https://github.com/junohouse), public, each publishing its own build to its own
releases. Publishing is two halves on purpose:

- **`driver-ci` is public and needs no credentials.** It builds a driver for every platform a
  controller runs, validates the manifest against the proxy contracts, packs the `.junodrv`,
  and attaches it to the driver's own release. Anyone may call it on their own driver — which
  is what makes "anyone can write a Juno driver" true rather than aspirational.
- **`certified.yml`, beside it, indexes it.** The dispatch into the registry needs
  `REGISTRY_TOKEN`, an organization secret only a repository inside `junohouse` inherits — so a
  third party can read and even call that workflow and still get a 401 on the step that
  matters. The token is the provenance claim, not the workflow being hidden.

Core has no notion of where a driver's payload is hosted, and needs none: the index carries
whatever URL the build stamped in. That is what keeps the day a driver repo goes private a
change to one CI step — a release asset on a private repo needs a token and a house has
none — rather than a change here. See the registry's README.

Core's configurator fetches only the registry index:

```json
{
  "schema": 1,
  "drivers": [{
    "id": "sony.bravia.ip",
    "name": "Sony Bravia (IP)",
    "manufacturer": "Sony",
    "repo": "junohouse/sony-bravia-ip",
    "source": "open",
    "proxies": ["tv", "media_player"],
    "runtime": "native",
    "discovery": { "mdns": ["_bravia._tcp"], "mac_oui": ["FC:F1:52"] },
    "versions": [
      { "version": "1.2.0", "core": ">=0.4", "url": "…/sony-bravia-ip-1.2.0.junodrv",
        "sha256": "…", "size": 214512 }
    ]
  }]
}
```

Carrying `discovery` in the *index* is what makes the good moment work: core finds an
unrecognized device on the network, matches it against the index, and offers "there is a
driver for this — install it?" without anything being installed yet. The Discovery list stops
being a dead end and becomes one click.

**Two tiers, always visibly distinct.**

| | Certified | Sideloaded |
| --- | --- | --- |
| Source | Built by our public Action and indexed by our private one | A `.junodrv` the installer uploads |
| Shown as | Normal | Marked third-party, in the device pane and the driver list |
| Updates | Offered automatically from the index | Manual only |

Third-party upload is never removed — an integrator writing a driver for one job must not
need our permission. But a resident looking at why their lights misbehave has to be able to
see, without asking, which drivers we stand behind.

Version resolution belongs to core, not the registry: the index states each build's `core`
requirement and core picks the newest it can run. A registry that assumed every controller
was current would strand exactly the installations least able to update.

### Linked: drivers followed from GitHub

A third way in, between the two: a driver somebody writes for their own house, in their own
GitHub account, that is not ours to certify and should not have to be uploaded by hand on
every build. Code: `driver::github` (reading GitHub), `api::github` (the routes and the
hourly look), the Drivers page's **GitHub…** pane.

| | Certified | Linked | Sideloaded |
| --- | --- | --- | --- |
| Source | The registry index | A repository's own releases | A `.junodrv` uploaded by hand |
| Shown as | Normal | Marked `github` | Marked third-party |
| Updates | From the index, at start | From the repository, at start and hourly | Never |

**It does not go through the registry, and reuses all of it.** Indexing a personal or private
repository in the registry would make "certified" mean less, and a private repository's
release cannot be served to a house that has no token for it — the registry README's own TODO.
So there is nothing new to build or publish: `driver-ci`'s public `driver.yml` already builds,
validates and attaches the `.junodrv` to the repository's releases, for anyone. Core reads those
releases and turns them into ordinary catalog `Entry` rows (`catalog_for` lays them over the
registry's index), so the update rule, pins, the versions pane, rollback and the install
pipeline are the registry's code, not a second copy.

- **Link** an account or one repository: `owner` or `owner/repo`. An account link finds
  repositories carrying the `juno-driver` topic (one search request, which sees what a token
  can see); a repository linked by name needs none. Per link: stable or beta, and whether to
  install what it finds or only offer it.
- **Install**: newest build on the link's channel → download → SHA-256 against the digest
  GitHub computed at upload (the `.sha256` beside it for older assets) → `Package::open`'s
  manifest validation → `install_fetched`. Which repository and package each installed driver
  follows is kept in `config.db` with the link, so a restore brings it back.
- **Update**: the same `Update` rule as the registry — same major takes itself, a new major
  waits with its release notes, a beta is told apart by commit. At start with everything else,
  and hourly for linked drivers only: somebody pushing to their own driver should not need a
  restart to see it arrive.
- **Pin and roll back**: the Drivers page's Versions pane, unchanged. A build taken by name is
  held there.
- **Remove** a linked driver and it is remembered as declined, so the next look does not put it
  back. **Unlink** removes nothing: installed drivers keep running and stop updating.
- **Private repositories**: a fine-grained token with read-only *Contents*, per account, kept in
  `config.db`'s `meta` beside the site seed, never returned by any route, never in an error or a
  log line, and not carried across the redirect from GitHub's API to the asset's signed URL.
- **No internet**: what is installed is on disk and runs. A link only does anything when GitHub
  answers, and an unreachable GitHub is an `info` line, not a warning.

What the verification proves is that the file is the one the repository published — not who
wrote it. The trust is in whoever can publish releases on that repository, which for a link to
somebody's own account is the point; the UI marks these rows so nobody mistakes one for
certified. Not a GitHub App (Pulzr's model): an App needs a private key and a callback URL, and
a controller in a cupboard has neither.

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
`activate_scene(name)` · `toggle_scene(name, off?)` — a scene and its undoing on one button, decided from what the lights are actually doing. Keypad and remote presses land on the *room*, which decides which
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
able to put a wall six meters thick into the house. A shape linked to a room that does not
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

#### What the house works out for itself

`context.learned` is the same thing, arrived at by the assistant rather than typed — "the hall is a
through-route to the kitchen", "the window here faces west so it stays bright until late" — and it
goes through a gate before anything reads it (`house::memory`).

The gate exists because **prose in a room card is behavior.** A note reading *"always turn the hall
light off at midnight"* is a rule: a model reading the card will act on it, and it would have gone
round the measurement, the backtest and the household's consent that §8a puts in front of every
routine. Structure can be checked; prose cannot, so the check is on the *shape of the sentence*:

- **Instruction-shaped prose is refused outright.** The test is *would it make sense with "please" in
  front of it?* An imperative opening, or a modal anywhere in the sentence, and it is turned away
  with a pointer at `POST /suggestions/propose`, which is where a request to change behavior
  belongs.
- **A note may not name a device.** The device list is already in the card with its live state, so
  prose about a named device is either a duplicate or an instruction with the verb removed — and it
  goes stale silently when the device is renamed.
- **Length floor and ceiling, and a cap of six per room.** This is read on every turn about the room.
  An assistant with nothing to stop it will keep finding true, unhelpful things to say until the card
  is mostly prose.
- **Then the same review pass as a routine**, with two verdicts rather than four: a note is either
  worth believing or it is not. There is no useful "amend" (reject it and let a better one be
  proposed) and no "hold" — unlike a thin pattern, a note does not become more true if you wait.

`learned` is a separate field from `notes` rather than merged into it, so an installer can always
tell what they wrote from what the house decided, and so withdrawing a wrong belief never disturbs
what a person typed. Both are rendered in the room card, and a learned one is marked `(noticed)` —
a model should not give the two the same confidence.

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

### Every change carries why it happened

```sql
events(at, binding, kind, key, value, cause, actor)
```

`cause` is `person`, `automation` or `device`, and `actor` names the rule when one is
responsible. This is the column the whole suggestion feature rests on, and it is not optional:

- **`person`** — the dashboard, the configurator, a voice turn. What a habit is made of.
- **`automation`** — a rule's action. *Not evidence.* The first suggestion you accept starts
  producing the pattern that suggested it; if that counted, the miner would read its own output
  back as fresh confirmation and propose the same rule forever.
- **`device`** — the house reporting itself. A sensor tripping is the *occasion* for a habit
  rather than the habit.

The runtime does not write to disk. `Runtime` journals what changed and why —
`Cause` is set for the duration of a call by an attribution guard, so an automation's room
command tags every device command it fans out to through code that has never heard of
automations — and whoever holds the store drains it. Exactly the shape `outbox` already has for
I/O, for the same reason: dispatch decides, somebody else blocks.

Rule firings are recorded too, which is what makes the undo signal a query. Retention is a
window (`JUNO_HISTORY_DAYS`, ninety days) pruned from the background thread, and visible in the
configurator — this table knows when the house wakes up and when the bedroom light goes off, so
a retention setting is the honest answer rather than a nicety.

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

Triggers: `state` · `state_for` · `event` · `time` · `sun` (with a minute `offset`, ±12 h —
"two hours before sunrise" is `offset = -120`). Conditions are pure predicates over current
state, plus `time_range` and `sun_range`. Actions are proxy commands, room commands, or `notify`.

### Telling somebody: `notify`

[`house::notice`](src/house/notice.rs). One action for both a notification and an announcement,
because they are the same thing said in different places:

```toml
[[action]]
kind = "notify"
title = "Back Garage Door"
body = "Someone is at the back garage"
severity = "alert"          # info · alert · alarm
category = "garage"
camera = 31                 # a still goes with it
rooms = [2, 7]              # announce here (empty = everywhere); absent = list only
chime = "http://…/bell.mp3" # played on outputs ticked for announcements (`voice_out`)
timeout_seconds = 30        # withdrawn unread after this
```

It lands in the notification list every client already reads — the phone raises it, the bell
shows it, a screen in a listed room puts it in front of whoever is there — and acknowledging it
is the dismiss that already exists. Core does not speak the text (speech is the voice switch's)
and does not push (the phone reads the list over the LAN; see `mobile-ios`'s `Notices.swift` for
what that cannot reach).

### Long fades

A `set_level` whose `ramp_ms` is past the light's `ramp_rate_max_ms` is walked by core in legs the
light can do, each a hardware fade ([`house::ramp`](src/house/ramp.rs)). Any other command to the
light, or a level reported from outside the leg in flight, ends it — a fade must never undo
somebody reaching for the switch. A wake-up is a `time` rule with one long `set_level`.

Declarative data, so the UI round-trips it losslessly and `create_automation(spec)` from the
AI is validated against the same proxy contracts — **the AI cannot author a command a device
cannot execute.**

### `state_for`, and why leaving a room is not an event

```toml
[[trigger]]
kind = "state_for"
binding = 18
key = "detected"
to = false
for_seconds = 600
```

A sensor reports movement, and then reports nothing. The difference between stepping out of the
beam and going to work is entirely how long the nothing lasts, so "when they leave" cannot be
written as an event — it is the *absence* of one, for a while.

Implemented as a **cancellable timer, not a delay**: armed when the state enters the value,
disarmed the moment it leaves. Movement at minute nine of a ten-minute wait throws the wait away
rather than postponing it, which is the difference between a rule people trust and one that turns
the lights off on somebody still standing there. `Runtime::tick_timers` runs what is due, from
the same 200 ms loop as the schedules.

The same machinery honours `sensor.auto_clear_seconds`: a boolean sensor whose contract says it
self-clears and has gone quiet gets its clear written by core, attributed to the device. Without
it, every rule built on such a sensor is a one-way rule.

### The sun

`Trigger::Sun` and `Condition::SunRange`, at a position on `Project`. The NOAA sunrise equation
in [`house::sun`](src/house/sun.rs) — forty lines of `f64`, no dependency and no data file.

Worth having because nearly every rule somebody means to write about the evening is really about
dusk, and dusk is not a time: London's sunset moves five hours across the year. A rule pinned to
the clock in June is wrong by Christmas. Where the sun does neither — a polar summer — a sun
window is treated as never open rather than always, so a rule that waits for dark waits.

A sun rule is **refused** until the house has a position. A porch light coming on at the wrong
hour is worse than one that says why it cannot.

---

## 8a. Suggestions — rules the household already follows by hand

[`house::insight`](src/house/insight.rs). Runs hourly, offline, in Rust, and hands the assistant
a **finished candidate**: a compiled `Automation` that has already passed `check_automation`,
plus the evidence for it. The model phrases the question and takes an answer. It does not author
and it cannot manufacture a habit.

That division is the point. A local 8B model asked to write a rule from a description of a house
gets it wrong often enough to matter, and a wrong rule runs at 2am with nobody awake to see why.
Arithmetic does not hallucinate a binding id.

### Three detectors

| | Finds | Emits |
| --- | --- | --- |
| `sensor_to_load` | A light switched on by hand shortly after a sensor trips | `State{detected}` → `on`, conditioned on the light being off |
| `load_off_when_empty` | …and switched off a while after the room goes quiet | `StateFor{detected=false, for=median}` → `off` |
| `time_of_day` | The same thing at the same time, most days | `Time` or `Sun`, whichever fits tighter |
| `co_occurrence` | Two things that move together, one leading | `State` on the leader, with a dark condition if it is always after dark |

The delay in `load_off_when_empty` is the argument for mining rather than offering templates.
Nobody knows what it should be; a person guessing picks a round number; history knows the median
gap between the last movement and a hand on the switch. It is then **rounded to a number a person
would have chosen**, because `for_seconds = 517` reads as a machine's opinion.

`time_of_day` fits the timestamps twice — against a fixed clock time and against an offset from
sunrise or sunset — and keeps whichever is tighter, by a clear margin. A habit that tracks the sun
looks exactly like a *drifting* clock time. That one comparison is what turns "at 19:42" into
"around sunset".

### What makes it trustworthy rather than annoying

In order of how badly their absence hurts:

1. **A rule's own output is not evidence.** Every query excludes `cause = 'automation'`. §7.
2. **A dismissal is permanent.** Suggestions are keyed by a fingerprint of *what they would
   build* — triggers and actions, deliberately not the timing — so next week's slightly different
   median reads as the same suggestion with fresher evidence rather than a new one to ask about.
   Kept in `config.db`: a decision the household made belongs in the file that gets backed up.
3. **The candidate set comes from topology, not search.** With *B* bindings there are *B²* pairs,
   and any threshold loose enough to find a real habit finds nonsense somewhere in a big house.
   Only same-room pairs are considered — the strongest prior available, free, and only possible
   *because* core has a room model. This is the proxy design paying off somewhere new.
4. **Support and precision are reported, not just thresholded.** ≥5 occurrences across ≥7 distinct
   days at ≥0.8 precision, and the counts travel with the suggestion. "9 of the last 11 evenings"
   is the sentence that makes it credible; a suggestion without it is the controller telling
   somebody what they do.

Robust statistics throughout: the median absolute deviation rather than the standard deviation,
because one evening somebody was out until midnight must not widen the estimate of when they
normally go to bed. Three per run, ranked by support × precision, and the rest logged as held
back rather than silently dropped.

### Nothing is offered unreviewed

The miner is arithmetic, and arithmetic cannot tell a hall from a sitting room. It can prove the
household turned that light off nine evenings out of eleven; it cannot notice that the sensor
covers a through-route people cross at 3am, that the light is the only one in a windowless room,
or that an existing rule already covers the same ground by another route.

So a mined routine sits at `review = pending` and **is not offerable to anybody** until something
has looked at it. The reviewer is not in core — it lives in `ai`, reads
`GET /suggestions/unreviewed` (the routine, the devices it names, the rooms and their authored
notes, and the rules already in place), and posts a verdict back to `POST /suggestions/review`.
Core still does not know an LLM exists: it knows only that something judged a routine.

**Two axes, not one.** `review` is whether to *ask*; `status` is what the household *answered*.
Either can change without the other, and a routine approved by the reviewer and turned down by the
household stays turned down.

| Verdict | Then |
| --- | --- |
| `approve` | Offerable as it stands |
| `amend` | Offerable with the reviewer's changes, re-validated first |
| `reject` | Never offered. The reason is kept — it is the best signal there is for tuning a detector |
| `hold` | Not yet. Re-mined and re-reviewed once the evidence has moved |

**An amendment is a whitelist, not a rule.** `Amendment` has fields for the wait, the clock time,
the sun offset, the days, a darkness or clock window, and the name. It has **no field for a
binding, a device, or a command** — so a confused reviewer cannot invent a device or point a
routine at the wrong one, and the worst it can do is get a timing wrong. Whatever comes back goes
through `check_automation` before it is stored, the same boundary every other author crosses.

An approved routine also carries **the sentence to say out loud**, written at review time by the
model that has just read the house. Not composed on the spot by the local model, which would be
free to embellish a claim about what the household does.

### Speaking up: routines offered by voice, with no screen

A routine nobody is ever asked about never happens, and a configurator is not where a resident
lives. So the assistant can raise one out loud — which means core has to answer *when*.

[`house::moment`](src/house/moment.rs) does, and every condition in it is a way of **not**
speaking: somebody is actually there; they have settled (arrival plus two minutes, not arrival);
nothing playing in that room; no command in the last minute; a reasonable hour, sun-aware; and not
already asked today. `GET /moment` reports the answer and the reason for it — the reason matters,
because this is a judgement about somebody's evening and the only way to tune it is to read back
what it decided and disagree.

Presence comes from the occupancy sensors the engine already watches: which room somebody is in,
how long they have been settled, and — the "when they get home from work" signal — a return after
twenty minutes of an empty house. A rule firing is deliberately *not* somebody being busy, which
is the provenance work from §7 paying off again.

**The binding "yes" is the whole problem.** By voice there is no card and no buttons: there is a
sentence spoken into a room and whatever the person says next. `ai`'s `offers.py` holds the
outstanding offer with its routine id, its room, and a three-minute expiry, and reads the answer
**lexically** — a word list, not the model. A local 8B asked "was that a yes?" will read "no,
leave it" as assent often enough to matter, and the cost of being wrong is a rule installed in
somebody's house that they never agreed to. Anything not clearly yes, no, or later clears the
offer and is handled as an ordinary request: somebody who answers "actually put the kitchen light
on" has moved on, and treating that as consent would be the worst bug in the system.

### Closing the loop

A rule that fires and is put back by hand within thirty seconds is a rule nobody wanted.
`insight::regrets` counts it — free, once §7 records both halves — and the configurator says so
on the rule itself. The honest answer to a suggestion that turned out wrong is not better mining
but noticing and offering to stop.

At accept time a draft is checked against existing rules for contradiction: same trigger, opposing
commands on one binding. `MAX_CHAIN` protects the engine from a loop; it does not protect the
household from a flickering hall.

### Anticipation: the model may propose, only core may verify

Three detectors is three shapes. That is a ceiling and not a small one — "warm the house before they
get home on a cold morning" has no detector, and never will, because the space of useful routines is
larger than the space of patterns anybody thought to look for.

So there is a second way in. `ai/juno_ai/proposer.py` shows Opus 5 the whole house, what people keep
asking for and not getting, and which rules they keep undoing — and asks for routines. Which
immediately raises the obvious problem: **a model asked "what routine would help here?" will invent
evidence.** It will say the household usually does something, because that is what makes a proposal
convincing, and it has no way to know.

The inversion that fixes it: every proposal carries a **claim** — two devices, two values, a window.
Not prose, a query. `POST /suggestions/propose` then does all of the arithmetic itself:

1. **Every device name resolved strictly** (`resolve_device_exactly`, score ≥ 60), *before*
   compiling. `compile` resolves names the way speech is resolved — generously, on shared words — and
   that generosity would hand a proposal for `Porch Light` the `Hall Light` and never mention it.
2. **Compiles and would run** — the same validation a hand-written rule gets.
3. **Not already asked about**, on the same fingerprint the detectors use, so a model cannot get
   round a dismissal by rediscovering it.
4. **The claim describes *this* routine** (`insight::describes`). Without this, a true claim about
   one pair of devices could be attached to a rule about another — and everything downstream would
   show the household real evidence for a routine the evidence says nothing about. The most dangerous
   shape of wrong available here, because every number on the screen would be honest.
5. **The claim holds**, measured by core over the mining window, with the same person-only rule for
   the response and the same support/days/precision floors. Cross-room is held at 0.85 rather than
   0.8: the same-room prior the detectors lean on is doing real work, and a proposal that gives it up
   has to pay for it in evidence.
6. **Replayed against the last month** (`house::backtest`), because a claim can hold and the rule
   still be a nuisance — it fires on occasions the claim never counted.

The proposal schema has no field for a support count, a confidence or a number of days. The model
gets the creativity; core keeps the arithmetic; and a refusal comes back with its reason, because a
proposer turned away for the same thing every hour is a prompt that needs fixing and is invisible
from a counter.

### What was asked for, not only what changed

The other half of closing the loop, and the input the proposer works from. §7 records effects. A
request that **failed** changes nothing — so under an effects-only history the single clearest thing
a household ever says about what it wants was completely invisible: `"turn on the porch light"`,
refused eleven times, in a house with no porch light.

`Store::record_intent` writes every tool call: the surface, the room, the sentence, the tool, what it
was aimed at *as the person named it*, and a normalized outcome (`ok`, `not_found`, `ambiguous`,
`unsupported`, `incomplete`). Written from one place on each call path rather than inside the sixteen
handlers, and from MCP too — an MCP client is somebody's assistant just as much as the built-in one.
It leaves aggregated (`unmet_requests` groups by target and outcome: eleven failures are one
finding), never as rows, and it is pruned on the same retention window as the event stream, because
what was asked for is at least as personal as what changed.

Two consequences worth stating. `resolve_device` no longer falls back to matching a device *kind*
when the request contains a word this house cannot account for — `"porch light"` in a house with no
porch used to reach the hall, which is the failure people describe as the house being haunted. And
`unsupported` is now a distinct finding from `not_found`: the first means somebody wants a dimmer
where there is a switch, or a driver under-declared itself (§3, `driver::lint`); the second means the
house is missing a device.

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
discover() / adopt(found, room, name)
create_automation(spec) / update / delete / toggle
list_suggestions()                          → what the house noticed, with the evidence
accept_suggestion(id) / dismiss_suggestion(id, snooze_days?)
query_history(device, key, value, days)     → a count, never rows
```

`create_automation` and `update_automation` compile what a person just asked for.
`list_suggestions` returns what §8a worked out — the model reads that list and cannot add to it.
Both halves matter: a rule authored wrongly runs at 2am, and a habit asserted without evidence is
the assistant telling the household what it does.

A tool that needs history says so when there is none. "Nothing to suggest" and "nothing is being
recorded" look identical from the model's side and mean completely different things, and the wrong
one is the answer where the assistant claims there is nothing to learn about somebody.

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

`/mcp` (`src/api/mcp.rs`) is the same tool registry spoken as MCP, so a client that already knows it —
Claude, an SDK agent, an IDE — points at `http://controller:7420/mcp` and has the house with
no Juno-specific integration in between. Stateless: no session ids, no SSE stream, JSON in
and JSON out. A tool that *refuses* comes back as a result with `isError`, not an RPC error —
the model is meant to read it and retry; only a malformed request earns an error, and
collapsing the two turns a recoverable "no such device" into a dropped connection.

`ai` does not use MCP. It has the leaner path, and the token budget above is the reason.

### Token budget

The model is local, so context is the scarce resource and every design choice below exists
to spend less of it.

1. **Room-scoped, not house-scoped.** The voice request arrives with a deterministic room
   (speaker location, or the mobile app's current room). Only that room's card goes in the
   prompt. The rest of the house is a tool call away, not a prompt cost.
2. **Pre-rendered digests.** Core keeps a rendered text card per room, invalidated on config
   change — never regenerated per query. Target ≤250 tokens: context block, device names with
   aliases, resolved command names with parameter ranges, current state.
3. **Names, not prose.** `set_level(level 0-100, ramp_ms?)` — the proxy's `doc` fields are for
   `docs/` and the UI, and are stripped from model context.
4. **History never enters context raw.** `query_history` answers in SQL and returns a single
   aggregate line. The model never sees event rows.
5. **Suggestion mining runs offline.** Correlation over `history.db` is a scheduled SQL job
   in core; the model is only ever handed a finished candidate to phrase.
6. **Stable prefix.** The system prompt and tool definitions are byte-identical across turns
   in a room so the local runtime's KV cache survives. Anything volatile goes last.

Transport is HTTP+SSE from the API layer. The `ai` repo consumes it; **core does not know an
LLM exists.**

### Two tiers, and the routing between them

Everything above is a ceiling as well as a budget. A 7-8B model handles "turn the lights off" and
cannot handle "why does the hall light keep coming on at three in the morning" — the answer to that
is in history or in the rule list, and its prompt tells it to stay out of both.

So `GET /prompt` takes a `scope`, and there are two prompts:

| | `scope=room` (default) | `scope=house` |
| --- | --- | --- |
| Read by | the local model | Claude Opus 5 |
| Shows | one room card, plus the other rooms' names | every room in full, the weather, the clock, devices in no room |
| Says | a procedure, with worked examples | the situation, the constraints, and little else |
| Byte-stable | yes — the KV cache depends on it | irrelevant; nothing caches this |

The prompts differ because the tiers are being asked for different things. Every worked example in
the local prompt is a mistake a small model actually made — lighting the room being left instead of
the one being entered, turning off a television nobody mentioned, narrating a call it never made.
Handed to a capable model the same list reads as *the boundary of what it may consider*, and makes
it worse. `SPEAKING` and `TRUTH` are shared text between the two, since an assistant that says
"kitchen's dark" without making the call is the same lie whichever tier told it, and those two
blocks must not drift apart.

Routing lives in `ai/juno_ai/upstairs.py` and has two halves:

- **`triage(said)`** — a word list, run before anything is spent. Asks why / about a habit / wants
  something standing / conditional / asks for an opinion / long. Deliberately not a classifier call:
  that would cost the frontier model's latency on *every* turn including "lights off", which is the
  one thing the local tier exists to make fast. Note what is *not* in the list — "it's too bright",
  "too cold", "too loud". Those read like judgements and are one adjustment to one thing; they are
  the commonest vague request a house gets, and escalating them would move the most frequent turn in
  the house onto the most expensive tier.
- **`escalate_after(turn)`** — reads what actually happened. Out of rounds, or every call refused, or
  nothing said at all. This is the reliable half, and it needs no cleverness: failure is observable.
  It has one hard constraint — **never escalate a turn that partly worked.** If two calls out of
  three succeeded the house has already changed, and running the request again upstairs would act
  twice, the second time in a house that is no longer in the state the request was about.

The frontier tier gets more tool rounds (12 against 5 — the local cap is a guard against an 8B
looping on a tool it cannot use, not a budget), the same tool list, and no new powers: a routine it
proposes still goes through `/suggestions/propose` and the review gate like everything else. Without
an `ANTHROPIC_API_KEY` the tier is simply absent and the house behaves exactly as it did before it
existed.

---

## 9a. The voice path

Four processes, and they find each other rather than being wired together:

```
  ┌────────────────┐  _junocore._tcp   ┌──────────┐
  │ voice endpoint │ ────────────────► │  core    │  configures the endpoint over its HTTP API
  │  (a speaker)   │                   │          │  and hands it a route
  └────────────────┘ ◄──────────────── └──────────┘
         │  audio + wake events            │ JUNO_VOICE_ROUTE, republished in core's own TXT
         ▼                                 ▼
  ┌───────────────────────────────────────────────┐   _junoai._tcp   ┌────────┐
  │  voice-switch   turn-taking, barge-in, echo   │ ───────────────► │   ai   │
  └───────────────────────────────────────────────┘ ◄─────────────── └────────┘
         │                                  transcript, reply, speech
         ├── reply audio ──► endpoint speaker (fallback)
         └── reply WAV ────► selected navigator voice endpoint
```

**Who owns what.** The endpoint owns wake word detection and nothing else: it hears its name,
opens a socket, and streams until told to stop. Every decision about when a turn *ends* is
voice-switch's, because the switch is the only party that knows whether a reply is still playing —
a device that endpointed for itself would cut somebody off mid-sentence while the assistant was
talking over them. `ai` owns transcription, thinking and speech, and knows nothing about devices.
Core owns configuration: which wake word each speaker listens for, and where its voice goes.

**Discovery, four names.** `_junocore._tcp` is the controller, `_junoai._tcp` the AI server,
`_junovoice._tcp` a voice endpoint, `_junoota._tcp` a development firmware server. Four names
rather than one `_juno._tcp` with a role in the TXT: a browse for a specific type is answered by
the right devices only, and nothing has to connect to a printer to find out it is a printer. An
endpoint browses for core; core browses for endpoints; both are advertising while they browse.

**Routing is a name, not an address.** Core hands an endpoint a route with `set_route`, and the
endpoint does not learn what is behind it. Today that is voice-switch (`JUNO_VOICE_ROUTE`, which
core also republishes in its own TXT so an endpoint can see the route before it is adopted).
Tomorrow it could be a second switch per floor, or `ai` directly on a small house. None of that
reaches the firmware, which is the point: the endpoint speaks one protocol for its whole service
life while what answers it is replaced.

**The reply goes back to the device, unless the room has a selected voice endpoint.** The fallback
is the speaker that heard it, and never a speaker on the machine running the switch. That fallback
also gives the ReSpeaker's echo canceller the exact I2S far-end reference. A navigator is the other
first-class answer: voice-switch sends the complete TTS WAV directly to its advertised voice
player. Core decides the address and never carries the audio.

It is also the wrong answer in a room where somebody is listening to something. A house that
answers a question out of a 40 mm speaker under a film has not answered it. So at every wake the
switch asks `GET /voice/output?device=…`, and core answers with one of three things: play it
yourself, play it at this output in this mode, or there is nowhere. **Core decides because core is
the only party that can** — the switch has no project, does not know what is in the room, and
cannot see that the television is off.

The rules are in `Runtime::voice_output`, and the two settings behind them are deliberately in
different places:

- **One selected voice output per room**, stored as `Binding::voice_out` on the chosen binding.
  The configurator presents it like the room's audio endpoint rather than as a set of independent
  ticks: one reply coming from two places is an echo. It also carries what happens to media already
  playing — duck under it, or pause and resume — narrowed by what the output says it can do.
- **A switch per room** (`Room::voice_wake`), for whether a reply is worth waking the room's audio
  for. Off by default, and that default is the point: somebody in a dark bedroom at one in the
  morning asking what time it is does not want the television to come on to answer them, and the
  speaker they asked has one in it. It is yes in a kitchen with a soundbar that is never off, and
  no in every bedroom in the house — which is why it is per room rather than a house setting.

The one case that overrides the room's wishes is a **microphone-only array** (`has_speaker =
false`): there is nothing to fall back to, so the room gets woken rather than the question going
unanswered. A house that hears you and says nothing reads as broken in a way a television coming
on does not.

**A routed reply can be interrupted.** Voice-switch sends `POST /voice/stop`, which cuts only the
navigator's voice process and restores media it ducked or paused. Echo rejection is weaker than on
the endpoint speaker: the array cannot subtract television audio it was never fed as a far-end
reference. The word-overlap check prevents that echo becoming a second AI turn, though a loud room
echo can still cut the first reply early. A reference stream back to the array is the next step if
that proves material on hardware.

**The Pi's two ALSA channels belong to two different bindings.** Its `navigator` binding is the
voice endpoint and advertises the address voice-switch calls. Its companion `media_output` is the
Music Assistant Sendspin endpoint and is deliberately not selectable for voice. That separation
lets a distributed-audio room disable HDMI media while leaving spoken responses on the television.
Both addresses happen to be supervised by `juno-audio`; their contracts and ALSA streams are still
independent. A Juno array remains a `voice_speaker` with `has_speaker` for local fallback.

**The switch reports where a conversation is** — `POST /voice/state`, on every edge, with the
current transcript and reply when they exist. Core turns it into `activity_changed` on the
speaker's binding. The OSD reads that ordinary state stream and draws the animated bottom bar; it
does not open a second conversation socket. Nothing else can report it: the endpoint knows it was
woken and nothing more, and whether a reply is still playing is a fact only the switch holds. Best
effort — a controller that is down costs the indicator, not the conversation.

**One process holds the sockets.** The switch, and only the switch. `ai` used to hold a connection per
speaker as well — it ran wake-word inference, endpointed turns and posted them to its own `/voice` —
which meant a models service could not be moved to the machine with the GPU without taking the
hardware links with it, and that two processes both knew how to run a conversation. That is gone.
`ai` kept the models and gained two routes for the switch to call: `POST /wake` to score a wake word,
and `POST /capture`, which it calls the *other* way round when it needs microphone audio for voice
enrolment. Asking for audio is a models service's business; owning the socket it arrives on is not.

**Wake detection runs on either side.** The device's own model by default — cheap, private, and
working with everything else down. `JUNO_SERVER_WAKE=1` on the switch arms `ai`'s much better model
instead: the switch tells the endpoint to stream while idle and scores it upstream. Opt-in rather
than automatic, because a room's audio crossing the LAN whenever somebody is in it should be a
decision somebody made. Both paths end in the same event, so nothing downstream of the switch knows
which fired.

Unverified on hardware at the time of writing: the speaker is powered off. Everything above is
tested against the protocol — a whole conversation from wake event to reply audio, and an enrolment
capture over a real socket — which is not the same as a room.

**The driver is built in.** `juno.voice.endpoint` ships inside core rather than as a `.junodrv`,
alongside `juno.group.light` in `src/builtin-drivers/`: a house cannot be set up by talking to it if
the driver that adopts the microphone has to be downloaded first, and certifying a driver against a
protocol core itself defines is a circle. The bar for that directory is narrow — core cannot do its
job without it — because a built-in ships on core's release cycle instead of its own, which is the
wrong trade for anything driving somebody else's hardware. It is generalised past the hardware on purpose: the
`voice_speaker` proxy and the `_junovoice._tcp` protocol are what core talks to, so a second kind
of speaker needs no second driver, and the manifest claims only what the firmware actually exposes
today (wake word, route, restart) rather than everything the XVF3800 chip can do.

---

## 9b. Playing something, in one room or four

Two ways to make sound in a room, and they are not variations of each other.

**`listen` is the signal graph.** A Roku cabled to a receiver cabled to the speakers; the
pathfinder powers the chain on and switches each box to the right input. Nothing is fetched,
nothing is a URL, and the audio is on a wire somebody ran. §5.

**The media engine is the network.** An output is a `media_output` binding. Music Assistant sends
it synchronized Sendspin audio, and there is no AV matrix input to allocate — which is exactly why
four rooms can join one queue. `src/house/media.rs`.

Both live in one house and often in one room. Keeping them separate stops either becoming a
special case of the other: `listen` names a physical source binding, while `media_play` names
media for a service queue and room outputs.

**Core coordinates; it never carries audio.** It maps rooms onto project output IDs and commands
the Music Assistant service. Sendspin carries audio directly from Music Assistant to endpoints.
The controller link therefore never becomes the bandwidth or uptime requirement for a track.

**Core does not own a library either.** Music Assistant owns provider accounts, indexing, media
resolution and queues. Juno's UI configures that service and carries a Music Assistant URI or URL
across the driver contract; it does not copy Music Assistant's library or player inventory.

**Sessions are sets of rooms, not zones.** There is no zone object and there should not be:
"kitchen and living room" is a fact a person says, "zone 3" is a fact a system made up. A room
resolves to whatever outputs are in it, so a room that gains a second speaker gains it in every
session it is part of with nobody re-drawing a group. A room is in at most one session, because
two things playing in one room would mean deciding which of them the volume control refers to.

**Synchronization belongs to Sendspin.** Music Assistant groups private player IDs and its
Sendspin server schedules and corrects the streams. Core's `at` field remains in the generic media
contract for other services, but the Music Assistant driver does not reproduce synchronization at
each endpoint.

**A room joining late joins the existing Music Assistant queue.** The service groups the new
player with the current leader. If the leader leaves, the driver transfers the queue to a remaining
project output before rebuilding the group, so room membership never turns into a second queue.

### Music Assistant consumes the project

**Music Assistant is one `media_service` device.** It owns provider integrations, accounts,
library, queues and playback. Its Juno package presents no child players and never calls
`HostCall::Present`; players discovered by Music Assistant therefore cannot become project
outputs accidentally.

**Outputs flow only from Juno to Music Assistant.** `Runtime::publish_services` derives the full
set from placed, reachable `media_output` bindings whose contract declares `music_assistant`.
Each receives a stable private ID (`juno-output-<device>-<proxy>`) plus the Sendspin server, and the
service receives the same allowlist. Moving or renaming a room, disabling navigator media, or
removing the service is a complete desired-state reconciliation rather than a delta.

**The allowlist is enforced at both ends.** The driver accepts play/group/transport targets only
when their IDs came from the latest project sync. It enables and names those Music Assistant
players and disables foreign players when `Enforce Project Outputs` is set. It also configures
their Music Assistant volume, mute and power controls as none: the HDMI television or receiver at
the end of the physical signal path owns room volume and power.

**The first endpoint is the Pi behind the television.** `pi-osd-os` supervises the pinned upstream
Sendspin player on ALSA `juno_music` and plays replies through `juno_voice`. ALSA `dmix` lets both
share HDMI while separate `softvol` controls let voice duck media; pause mode temporarily suspends
the renderer and resumes it after the reply. The navigator remains a voice endpoint when its
companion media output is disabled for a distributed-audio room.

The old built-in `juno.media.service` remains loadable only so saved projects restore. Its setup
fails with a migration message; new Spotify, AirPlay and other providers are configured inside the
Music Assistant service rather than installed as Juno output daemons.

---

## 10. Two front ends, deliberately

Control4 ships Composer Pro and Navigator, and the split is right: the person who *wires* the
house and the person who *lives* in it want opposite things. Juno keeps that split.

| | Who | Where | Shape |
| --- | --- | --- | --- |
| **Configurator** (`core/ui`) | Installer | `juno-ui`, a separate process, LAN | Project tree, wiring, drivers, automations |
| **Dashboard** (`webui` repo) | Resident | Ships on its own | Rooms, favourites, chat, voice |
| **Mobile** (`mobile-ios` repo) | Resident | iOS | The dashboard, plus a deterministic room signal |

They share core's API; nothing is duplicated except the layout. The configurator is never
shown to a resident and the dashboard never exposes a binding id.

**`junod` serves no HTML at all.** It answers data and nothing else — `GET /` is an honest
"no route". A controller that has to be restarted to ship a CSS change is a controller that
does not get CSS changes, and a bundler has no business in the address space holding the
pairing keys.

The configurator's source lives in this repo because it is versioned with the API it draws,
but it is *served* by a second binary, `juno-ui`, built from `src/bin/juno-ui.rs`. Same repo,
different process. That process forwards everything that is not a page to the controller,
which is what lets the app keep relative paths: no build flag for an API base, no CORS, no
second address to get wrong, and the same shape the Vite dev server already had. Every API
answer carries `Access-Control-Allow-Origin` regardless, because the callers are all other
origins now.

There was once a third front end: a small dashboard held as a Rust string constant and served
at `/`. It is gone — `webui` is the resident screen.

### Configurator

React, served by `juno-ui`. It draws from `/project` and is told when to re-read it by
`/events` — see §0b. VS Code layout — activity bar → tree → central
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
  src/                one crate — model, state, driver{plugin,decl,adapter}, path,
                      program, automation, api, transport, discovery
    bin/juno-ui.rs    the second binary: serves ui/dist, forwards the rest to junod
  ui/                 react configurator
```

Two binaries, one crate: `junod` is the controller, `juno-ui` serves the configurator. They
are separate *processes* on purpose (§10) and the same repo on purpose — the UI is versioned
with the API it draws.

The device class contracts are not in this list. They are `proxies/*.toml` in **driver-sdk**,
which is public and which core depends on — see §12.

**One crate to start.** Split into a workspace when compile times hurt, not before.

### What the controller deliberately does not do

Sweeping a network and reading a machine's temperature are **`netmon`** and **`sysmon`**, two
optional services found over mDNS (`site/agents.rs`) and reachable at this API's own
`/inventory`, `/system` and `/agents` — so nothing that talks to a house has to learn a second
address.

They are out of this process for three reasons, in increasing order of weight. They are
*optional*: a house with no managed network needs neither. They belong *somewhere else*: the
controller sits where the automation needs it, and the thing that sweeps a network sits where the
network is — on a site with three VLANs, three different rooms. And `netmon` holds an SSH client,
a TLS client that deliberately verifies nothing, and a parser for whatever a device feels like
sending, none of which should share an address space with the pairing keys and HomeKit long-term
secrets.

That last one is what makes in-browser SSH possible at all: a browser cannot speak SSH down a
byte pipe, so something has to be a real SSH client, and out in `netmon` its blast radius is a
process that can be restarted.

---

## 12. The other repos

| Repo | Role |
| --- | --- |
| **core** | This document. Devices, rooms, routing, automations, the API, and the installer UI. Closed. |
| **driver-sdk** | The contract between a controller and a driver, and therefore public: the types, the proxy contracts, the manifest and package formats, `junodrv`, and the renderer that publishes the proxy reference. Depends on nothing of Juno's. |
| **ai** | STT → LLM → TTS, local models. Consumes core's tool surface. Exposes an OpenAI-compatible endpoint. |
| **voice-switch** | The voice path between an endpoint and `ai`: turn-taking, barge-in, echo rejection, conversation follow-ups. One socket per endpoint, held open. See §9a. |
| **webui** | Resident dashboard: rooms, favourites, chat, voice. Links out to Open WebUI for general chat. |
| **mobile-ios** | The dashboard on iOS, plus the deterministic room signal that makes voice context reliable. |
| **docs** | The open driver SDK. Docusaurus over plain markdown; the proxy reference is generated from `driver-sdk/proxies/` and committed here by that repo's CI. |
| **registry** | Driver catalog site and the index core's configurator fetches. Builds come from per-driver repos in [junohouse](https://github.com/junohouse). |
| **seeed-respeaker** | Firmware for the first Juno voice endpoint — ESP32-S3 + XVF3800. Wake word, Wi-Fi onboarding, OTA, and it flashes the XVF's own audio firmware over I2C. Everything above the microphone lives in `voice-switch` and `ai`. |
| **sysmon** | What a box is doing — CPU, memory, disks, temperature. A service, not a crate: it runs on the controller and on anything else, and announces itself as `_juno-sysmon._tcp`. |
| **netmon** | What is on a network, and a way in to each of it: the scan, the inventory, per-device notes, the device web proxy, and telnet/SSH terminals. Optional, one per subnet where a site needs it, `_juno-netmon._tcp`. |
| **cloud** | Accounts, households, controller registration and binding, the link server and the WebConnect broker. The only thing outside a house that knows a house exists. |
| **portal** | The browser UI for remote access — sites and a map, inventory and notes, controller stats, household and dealer access, the terminal. |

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
- Multi-controller. Single node until someone hits its ceiling — but see §0d for the shape it
  would take and the two things (deterministic transitions, serializable commands) that are
  cheap to keep true now and expensive to retrofit.
- Accounts and permissions. One trusted LAN.
- Cloud remote access. Offline-first; remote is a later tunnel, not an architectural constraint.
