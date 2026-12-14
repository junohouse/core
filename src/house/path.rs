//! AV pathfinding — the reason nobody programs a button sequence.
//!
//! An installer draws the cables once. After that, "watch the Roku in the living room" is a
//! graph search: from the source's outputs, through whatever switches and receivers are in
//! the way, to the sink the room declares. Add a receiver to the rack, draw three edges, and
//! every existing room button re-solves itself.
//!
//! ```text
//!   Roku ──HDMI──▶ [Receiver] ──HDMI──▶ TV
//!                       └────SPEAKER──▶ (room audio)
//! ```
//!
//! The search runs over **endpoints**, not devices: a node is one jack on one device. Two
//! kinds of edge connect them —
//!
//! - a **cable**, provider → consumer, which is the wiring of the actual house;
//! - an **internal** crosspoint, consumer → provider inside a switch, derived from that
//!   device's declared capabilities.
//!
//! ponytail: Dijkstra over the whole graph per route, then cached. A house has tens of
//! endpoints, not thousands — this is microseconds. Revisit if someone wires a 64×64 Dante
//! plant.

use crate::driver::manifest::{ConnectionDecl, Direction, LocalId};
use crate::driver::{Args, DeviceId};
use crate::house::project::{Binding, BindingId, Project};
use crate::runtime::Runtime;
use serde::Serialize;
use serde_json::json;
use std::collections::{BTreeMap, BinaryHeap, HashMap, HashSet};

/// One jack on one device.
pub type Node = (DeviceId, LocalId);

/// What a signal class can carry. HDMI carries both, which is why an HDMI cable can satisfy
/// a video route and an audio route at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Carries {
    pub video: bool,
    pub audio: bool,
}

pub fn carries(class: &str) -> Carries {
    let (video, audio) = match class.to_ascii_uppercase().as_str() {
        "HDMI" | "HDMI_ARC" | "RF_CABLE" | "RF_UHF_VHF" | "SDI" => (true, true),
        "COMPONENT" | "COMPOSITE" | "VGA" | "DVI" | "DISPLAYPORT" => (true, false),
        "STEREO" | "DIGITAL_OPTICAL" | "DIGITAL_COAX" | "SPEAKER" | "DANTE" | "BALANCED" => {
            (false, true)
        }
        // An unknown class is assumed to carry both rather than being silently unroutable —
        // a driver author inventing a class should get a working path, not a mystery.
        _ => (true, true),
    };
    Carries { video, audio }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Signal {
    Video,
    Audio,
}

impl Signal {
    fn ok(self, class: &str) -> bool {
        let c = carries(class);
        match self {
            Signal::Video => c.video,
            Signal::Audio => c.audio,
        }
    }
}

/// One device the signal passes through.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Hop {
    pub device: DeviceId,
    pub name: String,
    /// Connection the signal arrives on. `None` at the source.
    pub input: Option<LocalId>,
    /// Connection it leaves on. `None` at the sink.
    pub output: Option<LocalId>,
}

/// A command to issue, in order.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Step {
    pub binding: BindingId,
    pub command: String,
    pub args: Args,
    /// Wait this long before the *next* step — a projector that has not warmed up will
    /// silently ignore an input change.
    pub delay_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Plan {
    pub signal: Signal,
    pub hops: Vec<Hop>,
    pub steps: Vec<Step>,
    /// The binding whose volume is the room's volume — the last device on the audio path
    /// that can actually set one.
    pub volume: Option<BindingId>,
    pub cost: u32,
    /// Whether `steps` actually has a command for every hop that needs one to select an input.
    ///
    /// The graph only knows what is wired, not what core can drive. An IR-blaster or serial
    /// matrix routes the moment it is cabled — the cost search sees a crosspoint whether or not
    /// anybody has ever taught core its codes — so a route can come back `Ok` with a hop in the
    /// middle that has no `set_input`/`set_output_input` behind it. `steps` for that hop is
    /// simply short one command, which `route`'s callers used to take as success. This is the
    /// honest answer: a plan that is topologically real but not yet something core can execute
    /// end to end. An IP-driven device is resolved from the moment it exists, because its driver
    /// implements the command directly; this is almost always about the other two.
    pub resolved: bool,
}

#[derive(Debug, PartialEq)]
pub enum RouteError {
    NoSource(DeviceId),
    NoSink {
        room: String,
        signal: Signal,
    },
    /// The graph is connected but nothing carries this kind of signal to that sink.
    Unreachable {
        signal: Signal,
    },
}

impl std::fmt::Display for RouteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RouteError::NoSource(d) => write!(f, "device {d} has no outputs to route from"),
            RouteError::NoSink { room, signal } => {
                write!(f, "{room} has no {signal:?} sink assigned")
            }
            RouteError::Unreachable { signal } => {
                write!(f, "nothing carries {signal:?} from there to there")
            }
        }
    }
}

impl std::error::Error for RouteError {}

// ---------------------------------------------------------------------------------------
// Graph
// ---------------------------------------------------------------------------------------

/// The wiring, as the router sees it — and nothing about the moment.
///
/// Control plane. This is a function of the devices, their manifests and the cables between
/// them, so it changes when somebody moves an HDMI lead or adds a matrix, and not when
/// somebody presses a button. Building it walks every device crossed with every connection it
/// declares, which is the expensive half of routing and was previously redone on every call.
///
/// What is deliberately *not* in here is whether anything is switched on. That belongs to the
/// search, because it belongs to the moment — see [`Graph::cost`].
pub struct Topology {
    /// The static half of the cost of arriving at a node: cable quality, a property of the
    /// wiring. Precomputed so the search does no string comparison.
    base_cost: HashMap<Node, u32>,
    /// Output jacks per device — where a route from a source can start.
    providers: HashMap<DeviceId, Vec<Node>>,
    /// Input jacks per device — where a route into a sink can finish.
    consumers: HashMap<DeviceId, Vec<Node>>,
    /// Cables: provider node -> consumer nodes.
    cables: HashMap<Node, Vec<Node>>,
    /// Crosspoints: consumer node -> provider nodes on the same device.
    internal: HashMap<Node, Vec<Node>>,
}

/// A prebuilt [`Topology`] per signal, kept only as long as the wiring it was built from.
///
/// **Validated on read, not invalidated on write.** The project is touched in a couple of
/// hundred places, and this codebase has three separate instances of an invariant that is
/// documented and then broken a line later. A rebuild hook is something to remember; a
/// fingerprint is not. Checking it walks the device list and the cable list — about a
/// microsecond — against the tens of microseconds and several allocations that rebuilding
/// costs, and it cannot go stale.
#[derive(Default)]
pub struct TopologyCache {
    /// Indexed by signal. `RefCell` because routing asks through `&Runtime` — a shared
    /// reference held under the runtime's own lock, so this is memoisation, not shared
    /// mutability.
    built: std::cell::RefCell<[Option<(u64, std::sync::Arc<Topology>)>; 2]>,
    /// How many times the wiring has actually been walked. Diagnostic, and the honest way to
    /// ask whether control-plane work has leaked onto the data plane: in a running house this
    /// should climb when somebody edits the project and sit still while people use it.
    builds: std::cell::Cell<u64>,
}

impl TopologyCache {
    fn slot(signal: Signal) -> usize {
        match signal {
            Signal::Video => 0,
            Signal::Audio => 1,
        }
    }

    /// How many times the wiring has been walked since start.
    pub fn builds(&self) -> u64 {
        self.builds.get()
    }

    /// The topology for this signal, rebuilt only if the wiring it was built from has moved.
    fn get(&self, rt: &Runtime, signal: Signal) -> std::sync::Arc<Topology> {
        let now = fingerprint(rt);
        let index = Self::slot(signal);
        if let Some((stamp, topology)) = &self.built.borrow()[index]
            && *stamp == now
        {
            return std::sync::Arc::clone(topology);
        }
        self.builds.set(self.builds.get() + 1);
        let built = std::sync::Arc::new(Topology::build(rt, signal));
        self.built.borrow_mut()[index] = Some((now, std::sync::Arc::clone(&built)));
        built
    }
}

/// Everything [`Topology::build`] reads, reduced to one number.
///
/// Devices and the driver behind each — because the driver's manifest is where the jacks come
/// from, so swapping a driver rewires the graph — and every cable. Nothing else can change
/// what the router sees, and anything else changing must not cost a rebuild.
fn fingerprint(rt: &Runtime) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    rt.project.devices.len().hash(&mut h);
    for device in &rt.project.devices {
        device.id.hash(&mut h);
        device.driver_id.hash(&mut h);
        // The inputs a device reported having, which are the topology's own nodes — see
        // `Project::connections`. Without this a television that answers with its real input
        // list changes the graph and not the fingerprint, so the cache keeps serving the
        // manifest's guess for as long as the controller stays up.
        match &device.dynamic_connections {
            None => 0u8.hash(&mut h),
            Some(connections) => {
                1u8.hash(&mut h);
                connections.len().hash(&mut h);
                for c in connections {
                    c.id.hash(&mut h);
                    c.proxy.hash(&mut h);
                    c.class.hash(&mut h);
                    // `dir` is the one field that decides whether a node is a provider or a
                    // consumer, so it belongs here even though it rarely changes.
                    matches!(c.dir, Direction::Provider).hash(&mut h);
                }
            }
        }
    }
    rt.project.signal_links.len().hash(&mut h);
    for link in &rt.project.signal_links {
        link.from_device.hash(&mut h);
        link.from_connection.hash(&mut h);
        link.to_device.hash(&mut h);
        link.to_connection.hash(&mut h);
    }
    h.finish()
}

/// The search: a borrowed topology plus the runtime it is being searched against.
struct Graph<'a> {
    rt: &'a Runtime,
    topology: &'a Topology,
}

impl Topology {
    fn build(rt: &Runtime, signal: Signal) -> Topology {
        let mut base_cost: HashMap<Node, u32> = HashMap::new();
        let mut providers: HashMap<DeviceId, Vec<Node>> = HashMap::new();
        let mut consumers: HashMap<DeviceId, Vec<Node>> = HashMap::new();
        let mut carried: HashMap<Node, bool> = HashMap::new();
        let mut internal: HashMap<Node, Vec<Node>> = HashMap::new();

        for device in &rt.project.devices {
            let Some(manifest) = rt.manifest_of(device.id) else {
                continue;
            };
            // What this unit actually has, not what its product line's manifest guessed — see
            // `Project::connections`. Routing a room through a phantom fourth HDMI is exactly
            // the failure that distinction exists to stop.
            let connections = Project::connections(device, manifest);
            for c in connections {
                let node = (device.id, c.id);
                base_cost.insert(node, cable_cost(&c.class));
                carried.insert(node, signal.ok(&c.class));
                if signal.ok(&c.class) {
                    // Exhaustive on purpose: a third direction should stop the build here
                    // rather than quietly route nothing.
                    match c.dir {
                        Direction::Provider => providers.entry(device.id).or_default().push(node),
                        Direction::Consumer => consumers.entry(device.id).or_default().push(node),
                    }
                }
            }

            // A device switches if some proxy of it says so. A TV with one input is still a
            // sink; a receiver crosspoints its inputs to its outputs.
            let consumers: Vec<&ConnectionDecl> = connections
                .iter()
                .filter(|c| c.dir == Direction::Consumer && signal.ok(&c.class))
                .collect();
            let providers: Vec<&ConnectionDecl> = connections
                .iter()
                .filter(|c| c.dir == Direction::Provider && signal.ok(&c.class))
                .collect();

            if providers.is_empty() {
                continue; // a sink: signal arrives and stops
            }
            for con in &consumers {
                let from = (device.id, con.id);
                for pro in &providers {
                    internal.entry(from).or_default().push((device.id, pro.id));
                }
            }
        }

        let mut cables: HashMap<Node, Vec<Node>> = HashMap::new();
        for link in &rt.project.signal_links {
            let from = (link.from_device, link.from_connection);
            let to = (link.to_device, link.to_connection);
            // Only follow a cable that carries what we are routing.
            let ok = carried.get(&from).copied().unwrap_or(false)
                && carried.get(&to).copied().unwrap_or(false);
            if ok {
                cables.entry(from).or_default().push(to);
            }
        }

        Topology {
            base_cost,
            providers,
            consumers,
            cables,
            internal,
        }
    }
}

/// Prefer the good cable when the installer wired both. A property of the wiring, so it is
/// worked out once with the rest of the topology rather than re-derived from a string on every
/// step of every search.
fn cable_cost(class: &str) -> u32 {
    match class.to_ascii_uppercase().as_str() {
        "HDMI" | "DANTE" | "SDI" => 0,
        "COMPONENT" | "DIGITAL_OPTICAL" | "DIGITAL_COAX" => 2,
        "COMPOSITE" | "VGA" | "STEREO" => 4,
        _ => 1,
    }
}

impl<'a> Graph<'a> {
    /// Cost of arriving at a node. Powering a cold device is worth avoiding; so is taking a
    /// worse cable when a better one exists.
    fn cost(&self, node: Node) -> u32 {
        // The wiring's half, precomputed with the topology.
        let mut c = 1 + self.topology.base_cost.get(&node).copied().unwrap_or(0);
        // The moment's half, which is why this stays in the search: an already-on device beats
        // a cold one — fewer things to wake, fewer warmup waits — and what is on changes
        // between one press and the next.
        if !self.is_on(node.0) {
            c += 2;
        }
        c
    }

    fn is_on(&self, device: DeviceId) -> bool {
        self.rt
            .project
            .bindings_of(device)
            .filter_map(|b| self.rt.state_of(b.id))
            .any(|s| s.get("on").and_then(serde_json::Value::as_bool) == Some(true))
    }

    fn neighbours(&self, node: Node) -> Vec<Node> {
        let mut out = Vec::new();
        if let Some(v) = self.topology.cables.get(&node) {
            out.extend(v.iter().copied());
        }
        if let Some(v) = self.topology.internal.get(&node) {
            out.extend(v.iter().copied());
        }
        out
    }
}

// ---------------------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------------------

#[derive(PartialEq, Eq)]
struct Visit(u32, Node);

impl Ord for Visit {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other.0.cmp(&self.0).then_with(|| self.1.cmp(&other.1)) // min-heap
    }
}
impl PartialOrd for Visit {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// Solve one signal from a source device to a room.
pub fn route(
    rt: &Runtime,
    source: DeviceId,
    room: crate::house::project::RoomId,
    signal: Signal,
) -> Result<Plan, RouteError> {
    let room_obj = rt.project.room(room).ok_or_else(|| RouteError::NoSink {
        room: room.to_string(),
        signal,
    })?;
    let sink_binding = match signal {
        Signal::Video => room_obj.video_sink,
        Signal::Audio => room_obj.audio_sink,
    }
    .ok_or_else(|| RouteError::NoSink {
        room: room_obj.title.clone(),
        signal,
    })?;
    let sink_device = rt
        .project
        .binding(sink_binding)
        .ok_or_else(|| RouteError::NoSink {
            room: room_obj.title.clone(),
            signal,
        })?
        .device;

    // Control plane: the wiring, rebuilt only when the wiring has moved.
    let topology = rt.topology.get(rt, signal);
    let graph = Graph {
        rt,
        topology: &topology,
    };

    // Start at every output the source has that carries this signal.
    let starts: Vec<Node> = topology.providers.get(&source).cloned().unwrap_or_default();
    if starts.is_empty() {
        return Err(RouteError::NoSource(source));
    }

    // Any input on the sink device that carries this signal is a valid finish.
    let goals: HashSet<Node> = topology
        .consumers
        .get(&sink_device)
        .map(|nodes| nodes.iter().copied().collect())
        .unwrap_or_default();
    if goals.is_empty() {
        return Err(RouteError::NoSink {
            room: room_obj.title.clone(),
            signal,
        });
    }

    let mut dist: HashMap<Node, u32> = HashMap::new();
    let mut prev: HashMap<Node, Node> = HashMap::new();
    let mut heap = BinaryHeap::new();
    for s in &starts {
        dist.insert(*s, 0);
        heap.push(Visit(0, *s));
    }

    let mut found = None;
    while let Some(Visit(d, node)) = heap.pop() {
        if d > *dist.get(&node).unwrap_or(&u32::MAX) {
            continue;
        }
        if goals.contains(&node) {
            found = Some((node, d));
            break;
        }
        for next in graph.neighbours(node) {
            let nd = d + graph.cost(next);
            if nd < *dist.get(&next).unwrap_or(&u32::MAX) {
                dist.insert(next, nd);
                prev.insert(next, node);
                heap.push(Visit(nd, next));
            }
        }
    }

    let (goal, cost) = found.ok_or(RouteError::Unreachable { signal })?;

    // Walk back to the source.
    let mut chain = vec![goal];
    let mut cur = goal;
    while let Some(p) = prev.get(&cur) {
        chain.push(*p);
        cur = *p;
    }
    chain.reverse();

    let hops = to_hops(rt, &chain);
    let (steps, resolved) = to_steps(rt, &hops, sink_binding);
    let volume = volume_owner(rt, &hops, sink_binding);

    Ok(Plan {
        signal,
        hops,
        steps,
        volume,
        cost,
        resolved,
    })
}

/// Collapse a node chain into per-device hops. Consecutive nodes on the same device are that
/// device's input and output.
fn to_hops(rt: &Runtime, chain: &[Node]) -> Vec<Hop> {
    let mut hops: Vec<Hop> = Vec::new();
    for &(device, conn) in chain {
        let name = rt
            .project
            .device(device)
            .map(|d| d.name.clone())
            .unwrap_or_default();
        match hops.last_mut() {
            Some(h) if h.device == device => h.output = Some(conn),
            _ => hops.push(Hop {
                device,
                name,
                input: Some(conn),
                output: None,
            }),
        }
    }
    // The first node is the source's *output*, and the last is the sink's *input*.
    if let Some(first) = hops.first_mut()
        && first.output.is_none()
    {
        first.output = first.input.take();
    }
    hops
}

/// Whether a device's own required wiring is in place to actually be driven — as opposed to
/// merely declaring the command that would drive it.
///
/// `set_input` is unconditional on the `receiver`/`tv` contracts: every driver of that shape
/// claims it, on the honest grounds that it always *can* switch, once whatever carries the
/// command is connected. For an IP driver that is true immediately — it dials the device itself,
/// see [`crate::driver::manifest::ControlKind`]'s dialled kinds. For one behind an IR blaster or
/// a serial lead it is not true until an installer has run `/device/wire` and pointed this
/// device's control connection at a real port; before that, `supports("set_input")` is honest
/// about the interface and silent about the fact that nothing is listening on the other end.
fn control_resolved(rt: &Runtime, device: DeviceId) -> bool {
    let Some(manifest) = rt.manifest_of(device) else {
        return true;
    };
    manifest
        .control
        .iter()
        .filter(|c| c.required && c.kind.provider_proxy().is_some())
        .all(|c| {
            rt.project
                .control_links
                .iter()
                .any(|l| l.device == device && l.control == c.id)
        })
}

/// A device's bindings, with the room's own sink binding first when it is one of them.
///
/// The first binding that can switch or set a volume wins, so on a device with several of them
/// the order is the answer. An eight-zone amplifier has a `receiver` binding per zone, and a
/// room whose sound ends there means *its* zone — not zone 1 for every room in the house.
fn bindings_for(rt: &Runtime, device: DeviceId, sink: BindingId) -> Vec<&Binding> {
    let (mut own, rest): (Vec<&Binding>, Vec<&Binding>) =
        rt.project.bindings_of(device).partition(|b| b.id == sink);
    own.extend(rest);
    own
}

/// Turn a path into an ordered command list: power on, wait, switch inputs. The second half of
/// the return is whether every hop that needed a switch command actually got one, on a device
/// that is actually wired to send it — see [`Plan::resolved`].
fn to_steps(rt: &Runtime, hops: &[Hop], sink: BindingId) -> (Vec<Step>, bool) {
    let mut steps = Vec::new();

    for hop in hops {
        // Power on anything that can be, before touching its inputs.
        for binding in rt.project.bindings_of(hop.device) {
            let Some(contract) = rt.contract_of(binding.id) else {
                continue;
            };
            if !contract.supports("on") {
                continue;
            }
            let already = rt
                .state_of(binding.id)
                .and_then(|s| s.get("on"))
                .and_then(serde_json::Value::as_bool)
                == Some(true);
            if already {
                continue;
            }
            let warmup = contract.cap("warmup_ms").as_u64().unwrap_or(0) as u32;
            steps.push(Step {
                binding: binding.id,
                command: "on".into(),
                args: Args::new(),
                delay_ms: warmup,
            });
        }
    }

    let mut resolved = true;
    for hop in hops {
        let Some(input) = hop.input else { continue };
        // The source has no input to select, and neither does a device we only pass out of.
        let mut switched = false;
        for binding in bindings_for(rt, hop.device, sink) {
            let Some(contract) = rt.contract_of(binding.id) else {
                continue;
            };
            if contract.supports("set_output_input")
                && let Some(output) = hop.output
            {
                let mut args = Args::new();
                args.insert("input".into(), json!(input));
                args.insert("output".into(), json!(output));
                steps.push(Step {
                    binding: binding.id,
                    command: "set_output_input".into(),
                    args,
                    delay_ms: contract.cap("switch_delay_ms").as_u64().unwrap_or(0) as u32,
                });
                switched = true;
                break;
            }
            if contract.supports("set_input") {
                let mut args = Args::new();
                // `tv` names the parameter `connection`; switches name it `input`.
                let key = if contract.proxy_type == "tv" {
                    "connection"
                } else {
                    "input"
                };
                args.insert(key.into(), json!(input));
                steps.push(Step {
                    binding: binding.id,
                    command: "set_input".into(),
                    args,
                    delay_ms: contract.cap("switch_delay_ms").as_u64().unwrap_or(0) as u32,
                });
                switched = true;
                break;
            }
        }
        if !switched || !control_resolved(rt, hop.device) {
            resolved = false;
        }
    }
    (steps, resolved)
}

/// The room's volume is the last thing on the path that can actually set one — and on a
/// multi-zone device, the room's own zone of it.
fn volume_owner(rt: &Runtime, hops: &[Hop], sink: BindingId) -> Option<BindingId> {
    hops.iter().rev().find_map(|hop| {
        bindings_for(rt, hop.device, sink)
            .into_iter()
            .find_map(|b| {
                let c = rt.contract_of(b.id)?;
                let discrete = c.cap("has_discrete_volume").as_bool().unwrap_or(false);
                (discrete || c.supports("volume_up")).then_some(b.id)
            })
    })
}

/// Solve both signals for a room. A device declaring `requires_separate_switching` is why
/// these can legitimately diverge — picture from the TV, sound from the receiver.
pub fn route_both(
    rt: &Runtime,
    source: DeviceId,
    room: crate::house::project::RoomId,
) -> BTreeMap<&'static str, Result<Plan, RouteError>> {
    let mut out = BTreeMap::new();
    out.insert("video", route(rt, source, room, Signal::Video));
    out.insert("audio", route(rt, source, room, Signal::Audio));
    out
}
