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

use crate::driver::{Args, DeviceId};
use crate::driver::manifest::{ConnectionDecl, Direction, LocalId};
use crate::house::project::BindingId;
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
}

#[derive(Debug, PartialEq)]
pub enum RouteError {
    NoSource(DeviceId),
    NoSink { room: String, signal: Signal },
    /// The graph is connected but nothing carries this kind of signal to that sink.
    Unreachable { signal: Signal },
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

struct Graph<'a> {
    rt: &'a Runtime,
    /// Every declared endpoint, by node.
    endpoints: HashMap<Node, &'a ConnectionDecl>,
    /// Cables: provider node -> consumer nodes.
    cables: HashMap<Node, Vec<Node>>,
    /// Crosspoints: consumer node -> provider nodes on the same device.
    internal: HashMap<Node, Vec<Node>>,
}

impl<'a> Graph<'a> {
    fn build(rt: &'a Runtime, signal: Signal) -> Graph<'a> {
        let mut endpoints = HashMap::new();
        let mut internal: HashMap<Node, Vec<Node>> = HashMap::new();

        for device in &rt.project.devices {
            let Some(manifest) = rt.manifest_of(device.id) else {
                continue;
            };
            for c in &manifest.connection {
                endpoints.insert((device.id, c.id), c);
            }

            // A device switches if some proxy of it says so. A TV with one input is still a
            // sink; a receiver crosspoints its inputs to its outputs.
            let consumers: Vec<&ConnectionDecl> = manifest
                .connection
                .iter()
                .filter(|c| c.dir == Direction::Consumer && signal.ok(&c.class))
                .collect();
            let providers: Vec<&ConnectionDecl> = manifest
                .connection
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
            let ok = endpoints
                .get(&from)
                .is_some_and(|c| signal.ok(&c.class))
                && endpoints.get(&to).is_some_and(|c| signal.ok(&c.class));
            if ok {
                cables.entry(from).or_default().push(to);
            }
        }

        Graph {
            rt,
            endpoints,
            cables,
            internal,
        }
    }

    /// Cost of arriving at a node. Powering a cold device is worth avoiding; so is taking a
    /// worse cable when a better one exists.
    fn cost(&self, node: Node) -> u32 {
        let mut c = 1;
        if let Some(decl) = self.endpoints.get(&node) {
            // Prefer the good cable when the installer wired both.
            c += match decl.class.to_ascii_uppercase().as_str() {
                "HDMI" | "DANTE" | "SDI" => 0,
                "COMPONENT" | "DIGITAL_OPTICAL" | "DIGITAL_COAX" => 2,
                "COMPOSITE" | "VGA" | "STEREO" => 4,
                _ => 1,
            };
        }
        // An already-on device beats a cold one: fewer things to wake, fewer warmup waits.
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
        if let Some(v) = self.cables.get(&node) {
            out.extend(v.iter().copied());
        }
        if let Some(v) = self.internal.get(&node) {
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
    let room_obj = rt
        .project
        .room(room)
        .ok_or_else(|| RouteError::NoSink {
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

    let graph = Graph::build(rt, signal);

    // Start at every output the source has that carries this signal.
    let starts: Vec<Node> = graph
        .endpoints
        .iter()
        .filter(|((d, _), c)| {
            *d == source && c.dir == Direction::Provider && signal.ok(&c.class)
        })
        .map(|(n, _)| *n)
        .collect();
    if starts.is_empty() {
        return Err(RouteError::NoSource(source));
    }

    // Any input on the sink device that carries this signal is a valid finish.
    let goals: HashSet<Node> = graph
        .endpoints
        .iter()
        .filter(|((d, _), c)| {
            *d == sink_device && c.dir == Direction::Consumer && signal.ok(&c.class)
        })
        .map(|(n, _)| *n)
        .collect();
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
    let steps = to_steps(rt, &hops, signal);
    let volume = volume_owner(rt, &hops);

    Ok(Plan {
        signal,
        hops,
        steps,
        volume,
        cost,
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

/// Turn a path into an ordered command list: power on, wait, switch inputs.
fn to_steps(rt: &Runtime, hops: &[Hop], signal: Signal) -> Vec<Step> {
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
            let warmup = contract
                .cap("warmup_ms")
                .as_u64()
                .unwrap_or(0) as u32;
            steps.push(Step {
                binding: binding.id,
                command: "on".into(),
                args: Args::new(),
                delay_ms: warmup,
            });
        }
    }

    for hop in hops {
        let Some(input) = hop.input else { continue };
        // The source has no input to select, and neither does a device we only pass out of.
        for binding in rt.project.bindings_of(hop.device) {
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
                break;
            }
        }
        let _ = signal;
    }
    steps
}

/// The room's volume is the last thing on the path that can actually set one.
fn volume_owner(rt: &Runtime, hops: &[Hop]) -> Option<BindingId> {
    hops.iter().rev().find_map(|hop| {
        rt.project.bindings_of(hop.device).find_map(|b| {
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
