//! Protocol stacks that live in their own process.
//!
//! Zigbee and Z-Wave are not Juno's expertise and never will be. `zwave-js` is written by the
//! person who reverse-engineered the protocol; `zigbee-herdsman-converters` is a decade of
//! per-device quirks nobody writes twice. Reimplementing either in Rust buys a smaller process
//! and costs a worse device database — a bad trade at any headcount.
//!
//! So an adapter is a child process on a pipe. Not a socket: there is no port to bind, no group
//! to join, and nothing exists until core decides to spawn it — which is how "no listeners
//! unless a driver asks" stops being a promise and becomes a property of the shape.
//!
//! # Both directions are one-way
//!
//! The load-bearing decision. Core never waits for an adapter to answer. [`RemoteModule`]'s
//! `on_command` queues a frame and returns an empty call list; the light's new level arrives
//! later as an ordinary notification — which is what a radio does anyway. You do not learn a
//! bulb's brightness from the command, you learn it from the attribute report.
//!
//! That rule is what makes a wedged Node process a line in a log rather than a frozen living
//! room, and it is why none of this needs an async runtime.
//!
//! # One process per stack, many coordinators inside it
//!
//! A house can have two Zigbee networks — a second covering a garage, or a split because one
//! mesh got too large to be reliable. Every frame therefore carries a `coord`: the bridge device
//! whose coordinator it concerns. Two networks may legitimately use the same node id, so a node
//! id never identifies anything on its own.
//!
//! What does **not** scale with the number of networks is processes. A Node runtime is 80-150 MB
//! before it has done anything, and one per coordinator would put a two-mesh house 300 MB into
//! the hole on a board where the automation core is supposed to have headroom. So `core-zigbee`
//! is one process holding every Zigbee coordinator, and `core-zwave` is one holding every
//! Z-Wave controller: **two runtimes, whatever the house looks like.**
//!
//! The isolation that is worth paying for survives that. A herdsman fault cannot touch
//! `zwave-js`, because they were never in the same process. What is given up is isolation
//! *between two Zigbee networks*, which are already sharing a library, a version and a set of
//! bugs — so the failure that would have been contained is one they would have had together
//! anyway.
//!
//! The coordinator's address is an ordinary device property. These radios are on the network
//! rather than on a serial port, which is what makes that work — and incidentally removes the
//! whole USB tax: no device passthrough, no `dialout` group, no re-enumeration on replug.
//!
//! # The lock rule
//!
//! **No method here may return a `MutexGuard`, and nothing may hold an [`Adapter`]'s lock while
//! taking the `Runtime` lock.** Dispatch already runs `Runtime -> Adapter` (a command becomes a
//! queued frame). The reader thread must therefore run `Adapter -> (drop) -> Runtime`: drain
//! into owned values, release, *then* deliver. Reversed, it is a textbook ABBA deadlock that
//! shows up only under mesh chatter — that is, in a real house and never in a demo.

use crate::driver::host::{HostCall, Instance};
use crate::driver::manifest::LocalId;
use crate::driver::{Args, DriverModule};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Wire protocol version, sent in [`Up::Hello`].
///
/// Declared independently on both sides, exactly as `ABI_VERSION` already is across the cdylib
/// boundary. Core accepts `PROTOCOL` and `PROTOCOL - 1`, and that one rule is what makes an
/// adapter upgrade and a core upgrade two maintenance windows instead of one. A house where the
/// Zigbee sidecar can be patched without a controller release is one that actually gets patched.
pub const PROTOCOL: u32 = 1;

/// How many frames may sit queued for an adapter before the oldest are dropped.
///
/// A bound rather than a channel that grows: an adapter that has stopped reading is already
/// broken, and the useful failure is "commands were dropped, here is the count" rather than a
/// controller whose memory climbs until the OOM killer picks something at random.
const OUTBOUND_MAX: usize = 512;

/// Lines longer than this are refused rather than buffered.
///
/// A child that starts emitting a gigabyte on one line is malfunctioning, and reading it into
/// memory to find that out is the failure mode this exists to avoid.
const MAX_LINE: u64 = 4 * 1024 * 1024;

// ---------------------------------------------------------------------------------------
// The wire
// ---------------------------------------------------------------------------------------

/// Adapter to core. One JSON object per line on stdout.
///
/// Deliberately **not** `deny_unknown_fields`, and an unrecognised tag is logged and dropped
/// rather than fatal — the opposite of [`crate::driver::manifest::Manifest`]. A manifest is
/// written by a person and a typo there should fail loudly at install. This is written by a
/// program on the other side of a version boundary, and a newer adapter adding a field must not
/// brick an older core in somebody's house at 9pm.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "f", rename_all = "snake_case")]
pub enum Up {
    /// First line after spawn. Nothing else is accepted before it.
    Hello {
        protocol: u32,
        #[serde(default)]
        name: String,
        #[serde(default)]
        version: String,
    },
    /// One coordinator's whole inventory, as it currently is.
    ///
    /// A snapshot rather than add/remove deltas, because a delta protocol needs a resync path
    /// for the restart case and a resync path is a snapshot protocol with extra steps. After a
    /// crash the adapter simply says what it has, and core reconciles.
    Present {
        /// Which coordinator this is the inventory of.
        coord: u32,
        nodes: Vec<Node>,
    },
    /// Something happened on a device. `calls` are ordinary [`HostCall`]s — the same ones an
    /// in-process driver returns, which is what makes a Zigbee bulb indistinguishable from a Hue
    /// bulb from `Runtime::emit` upward.
    Push {
        coord: u32,
        /// The coordinator's own id for the node, as given in [`Node::node`]. Unique within a
        /// coordinator and nowhere else.
        node: String,
        calls: Vec<HostCall>,
    },
    /// The outcome of a [`Down::Command`] or [`Down::Action`], matched by `token`.
    ///
    /// Commands are fire-and-forget, so this is how a caller learns anything at all. Absence is
    /// not failure — plenty of adapters will never send one.
    Result {
        token: u64,
        ok: bool,
        #[serde(default)]
        detail: String,
    },
    /// Configuration the adapter owns and core must keep.
    ///
    /// The half that closes the loop. `Down::Open` hands an adapter what it was left with; this
    /// is how anything new gets back. A Zigbee coordinator forming a network for the first time
    /// mints its own network key, and a key that never reaches the project is a mesh that
    /// cannot be restored onto a replacement radio — every securely-joined device would need
    /// pairing again, on foot, with the label in hand.
    ///
    /// Core does not read it. It is the adapter's own shape, stored under (driver, coordinator)
    /// and handed straight back on the next `Open`. Storing something one cannot interpret is
    /// the point: the alternative is core learning a schema that changes whenever the adapter
    /// does.
    Config {
        coord: u32,
        config: Value,
    },
    /// A coordinator came up, or went away. Reported rather than inferred: a radio that has
    /// stopped answering is a different thing from one that was never configured, and an
    /// integrator needs to be told which.
    Status {
        coord: u32,
        online: bool,
        #[serde(default)]
        detail: String,
    },
    /// Something worth showing an integrator. Kept separate from stderr so an adapter can be
    /// deliberate about what surfaces in the UI versus what is only in the log.
    Log {
        #[serde(default)]
        level: String,
        message: String,
    },
}

/// One device an adapter is offering, already mapped to Juno's semantics.
///
/// The mapping from a Zigbee cluster or a Z-Wave command class to a proxy contract lives in the
/// **adapter**, never here. Core has no idea what cluster `0x0006` is and must never learn:
/// that knowledge changes with every firmware and every quirk, and putting it in core would mean
/// shipping a controller release to support a new bulb.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Node {
    /// Stable, adapter-assigned. An IEEE address or a Z-Wave node id — something that survives
    /// the device being renamed, re-roomed, or the adapter restarting.
    pub node: String,
    pub name: String,
    #[serde(default)]
    pub manufacturer: String,
    #[serde(default)]
    pub model: String,
    /// Which proxy contract this node is: `light`, `switch`, `sensor`, `lock`.
    pub kind: String,
    /// What *this particular device* can do, resolved against the contract named by `kind`.
    ///
    /// Per node, and that is the whole point rather than a refinement. A mesh is not a fleet of
    /// one product: a plain white bulb and an extended-colour bulb are both `light`, and if they
    /// resolve to the same contract then `set_cct` appears in the UI, in the automation editor
    /// and in the assistant's tool surface for a bulb that cannot do it — and `validate_call`
    /// waves it through to a driver that fails in silence. Somebody then spends an evening
    /// deciding their new bulb is faulty.
    ///
    /// The adapter is the only thing that can fill this in honestly, because the answer lives in
    /// `zigbee-herdsman-converters` — a decade of per-model capability data that is exactly the
    /// driver work nobody should repeat. Core does not have it and should never learn it: that
    /// database changes weekly, and baking it in would mean a controller release per new bulb.
    #[serde(default)]
    pub capabilities: BTreeMap<String, Value>,
    /// Whether the adapter can currently reach it. A battery sensor that has not reported is
    /// not a fault, so this is shown rather than acted on.
    #[serde(default = "yes")]
    pub online: bool,
    /// Where the far side says this device lives. Empty when it has no idea, which is the
    /// normal case for a radio.
    ///
    /// A **suggestion**, and the distinction is the whole reason this is safe. Rooms belong to
    /// the project (`house::project::Room`), and nothing here creates one: an offered node
    /// carries the name through to the moment an installer adopts it, and core matches or
    /// creates only then, with the list on screen. A driver still cannot make a room while
    /// nobody is looking, rename one, or delete one.
    ///
    /// It exists because some systems genuinely know. A Zigbee mesh does not, but a Control4
    /// project does — every device in it is already filed under a room somebody named — and
    /// throwing that away would mean hand-placing several hundred devices to import a house
    /// that had already been commissioned once.
    #[serde(default)]
    pub room: String,
}

fn yes() -> bool {
    true
}

/// Core to adapter. One JSON object per line on stdin.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "f", rename_all = "snake_case")]
pub enum Down {
    /// Sent once, after [`Up::Hello`] is accepted. Carries the driver-owned configuration held
    /// in the project — a network key, a node database — so the adapter can come up in the
    /// state it was left in rather than forming a new network and orphaning the house.
    Configure { protocol: u32 },
    /// Bring up one coordinator. Sent once per coordinator after [`Down::Configure`], and again
    /// whenever one is added to the project.
    ///
    /// `config` is that coordinator's own driver-owned state from the project — its network key,
    /// its node database. Per coordinator and never shared: two Zigbee networks have two keys,
    /// and mixing them up means a mesh nobody can rejoin.
    Open {
        coord: u32,
        /// `host:port`. These radios are on the network.
        address: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        config: Option<Value>,
        /// The coordinator's properties, as the installer set them.
        ///
        /// `config` is what the *adapter* last saved; this is what a person typed. Both are
        /// needed and neither substitutes for the other: a Zigbee network key is minted by the
        /// radio and comes back through [`Up::Config`], but a shared secret for a bridge on
        /// somebody else's appliance is typed into a form and has no other way in.
        ///
        /// Sent whole rather than as a named credential field, because which properties matter
        /// is the driver's business — the manifest declared them.
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        props: BTreeMap<String, Value>,
    },
    /// Take one coordinator down, leaving the process and any other coordinators alone.
    Close { coord: u32 },
    /// A proxy command for one node. `token` correlates the eventual [`Up::Result`].
    Command {
        token: u64,
        coord: u32,
        node: String,
        proxy: LocalId,
        cmd: String,
        args: Args,
    },
    /// A driver-declared action — `permit_join`, `heal`. See
    /// [`crate::driver::manifest::ActionDecl`] for why these are not commands.
    Action {
        token: u64,
        coord: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        node: Option<String>,
        action: String,
        args: Args,
    },
    /// Asked to stop. The adapter has a grace period to flush and exit before it is killed.
    Shutdown,
}

// ---------------------------------------------------------------------------------------
// The process
// ---------------------------------------------------------------------------------------

/// A running adapter, and everything core knows about its health.
///
/// Every accessor returns owned data. That is not politeness — it is the lock rule at the top
/// of this file made unbreakable: a caller that cannot obtain a guard cannot hold one while
/// reaching for the `Runtime` mutex.
pub struct Adapter {
    pub driver_id: String,
    child: Option<std::process::Child>,
    /// Frames waiting to go out. Bounded; see [`OUTBOUND_MAX`].
    outbound: VecDeque<String>,
    /// What each coordinator last said it had.
    nodes: std::collections::BTreeMap<u32, Vec<Node>>,
    /// Correlation for commands in flight.
    next_token: u64,
    /// Set by the reader thread when the child's stdout closes, which is the only reliable
    /// signal that it has gone — a process can wedge without exiting, but it cannot close
    /// stdout and keep talking.
    ended: Arc<AtomicBool>,
    /// Frames dropped because [`OUTBOUND_MAX`] was reached. Surfaced rather than silent: a
    /// house where commands vanish and nothing says so is undiagnosable.
    pub dropped: u64,
    pub restarts: u32,
    pub last_error: Option<String>,
    pub hello: Option<(String, String)>,
}

impl Adapter {
    /// Spawn the adapter and start its reader thread.
    ///
    /// `on_up` is called from that thread with each parsed frame, and **must not** be holding
    /// any lock this module owns when it takes the `Runtime` lock — see the module docs.
    pub fn spawn(
        driver_id: &str,
        exec: &std::path::Path,
        args: &[String],
        cwd: &std::path::Path,
        on_up: impl Fn(Up) + Send + 'static,
    ) -> std::io::Result<Adapter> {
        use std::process::{Command, Stdio};

        let mut cmd = Command::new(exec);
        cmd.args(args)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        // A child inherits the controller's environment otherwise, which on a real installation
        // includes whatever systemd was given — tokens, paths, and anything the operator
        // exported. An adapter needs none of it.
        cmd.env_clear();
        cmd.env("PATH", "/usr/local/bin:/usr/bin:/bin");
        if let Ok(home) = std::env::var("HOME") {
            cmd.env("HOME", home);
        }

        let mut child = cmd.spawn()?;
        let stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");
        let ended = Arc::new(AtomicBool::new(false));

        // stderr is the child's own log. Captured on its own thread so a chatty adapter cannot
        // fill a pipe buffer and block itself on a write nobody is draining.
        let id = driver_id.to_string();
        std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                eprintln!("{id}: {line}");
            }
        });

        let id = driver_id.to_string();
        let flag = ended.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            loop {
                line.clear();
                // Bounded per line: a child that starts emitting a gigabyte without a newline is
                // malfunctioning, and reading it into memory to discover that is the failure
                // this exists to avoid.
                let mut limited = std::io::Read::take(&mut reader, MAX_LINE);
                match limited.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let text = line.trim();
                if text.is_empty() {
                    continue;
                }
                match serde_json::from_str::<Up>(text) {
                    Ok(frame) => on_up(frame),
                    // A frame from a newer adapter, or a genuine bug. Either way it is one line
                    // dropped, not a dead controller.
                    Err(e) => eprintln!("{id}: unreadable frame ({e})"),
                }
            }
            flag.store(true, Ordering::SeqCst);
        });

        Ok(Adapter {
            driver_id: driver_id.to_string(),
            child: Some(child),
            outbound: VecDeque::new(),
            nodes: std::collections::BTreeMap::new(),
            next_token: 1,
            ended,
            dropped: 0,
            restarts: 0,
            last_error: None,
            hello: None,
        })
    }

    /// Queue a frame. Never blocks, never fails — see the module docs on one-way traffic.
    pub fn send(&mut self, frame: &Down) -> u64 {
        let token = self.next_token;
        self.next_token += 1;
        let Ok(text) = serde_json::to_string(frame) else {
            return token;
        };
        if self.outbound.len() >= OUTBOUND_MAX {
            // Oldest first: a stale command is the one least worth delivering, and dropping the
            // newest would mean the house stops responding to what someone just pressed.
            self.outbound.pop_front();
            self.dropped += 1;
        }
        self.outbound.push_back(text);
        token
    }

    /// Write whatever is queued. Called from the tick, never while the `Runtime` lock is held.
    pub fn flush(&mut self) {
        let Some(child) = self.child.as_mut() else {
            return;
        };
        let Some(stdin) = child.stdin.as_mut() else {
            return;
        };
        while let Some(line) = self.outbound.pop_front() {
            if writeln!(stdin, "{line}").is_err() {
                // The child is gone or its pipe is full. Put it back so it is not lost, and let
                // the supervisor notice on the next tick.
                self.outbound.push_front(line);
                break;
            }
        }
        let _ = stdin.flush();
    }

    pub fn nodes(&self, coord: u32) -> Vec<Node> {
        self.nodes.get(&coord).cloned().unwrap_or_default()
    }

    pub fn set_nodes(&mut self, coord: u32, nodes: Vec<Node>) {
        self.nodes.insert(coord, nodes);
    }

    /// Whether the child has stopped talking. The only signal worth trusting: a process can
    /// wedge without exiting, but it cannot close stdout and keep going.
    pub fn ended(&self) -> bool {
        self.ended.load(Ordering::SeqCst)
    }

    /// Ask it to stop, then make sure. The grace period is short because the alternative to
    /// killing a wedged adapter is a controller that will not shut down.
    pub fn stop(&mut self) {
        self.send(&Down::Shutdown);
        self.flush();
        let Some(mut child) = self.child.take() else {
            return;
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            match child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                _ => break,
            }
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl Drop for Adapter {
    /// A controller that exits leaving a Node process holding a radio is one that cannot be
    /// restarted without a reboot.
    fn drop(&mut self) {
        if self.child.is_some() {
            self.stop();
        }
    }
}

// ---------------------------------------------------------------------------------------
// The shim
// ---------------------------------------------------------------------------------------

/// An adapter, wearing the same interface as an in-process driver.
///
/// Everything above `Runtime::process` therefore treats a Zigbee bulb exactly as it treats a Hue
/// bulb — the dispatch path, the proxy validation, the automation trigger. That is the whole
/// reason the proxy layer exists, and it is why adding a protocol changes no core code.
/// Every adapter process, by driver id.
///
/// Shared between [`Adapters`], which decides what should be running, and every
/// [`RemoteModule`], which needs to find the current process for its driver at the moment it
/// has a frame to send. One map, so a restart is invisible to dispatch.
pub type Handles = Arc<Mutex<std::collections::BTreeMap<String, Arc<Mutex<Adapter>>>>>;

pub struct RemoteModule {
    pub driver_id: String,
    /// Every running adapter, shared with [`Adapters`] rather than copied.
    ///
    /// A handle rather than an `Arc<Mutex<Adapter>>` because of *when* each exists. A driver is
    /// loaded as soon as its package installs; its process starts only once somebody adopts a
    /// coordinator, and starts again under a new handle every time one crashes. Holding the
    /// process itself would mean a module that is unbuildable before the first adopt and stale
    /// after the first restart, so the module holds the registry and looks itself up.
    adapters: Handles,
    /// Where each device lives: which coordinator, and what that coordinator calls it. Written
    /// when [`Up::Present`] is reconciled.
    ///
    /// Two networks may legitimately use the same node id, so a node id alone does not identify
    /// a device and never appears here without its coordinator.
    node_of: Arc<Mutex<std::collections::BTreeMap<u32, (u32, String)>>>,
    /// Bumped whenever a frame is queued, so a caller can see traffic is flowing even when an
    /// adapter never sends [`Up::Result`].
    pub sent: Arc<AtomicU64>,
}

impl RemoteModule {
    pub fn new(
        driver_id: String,
        adapters: Handles,
        node_of: Arc<Mutex<std::collections::BTreeMap<u32, (u32, String)>>>,
    ) -> RemoteModule {
        RemoteModule {
            driver_id,
            adapters,
            node_of,
            sent: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Which coordinator a device is behind, and what that coordinator calls it.
    fn route(&self, device: u32) -> Option<(u32, String)> {
        self.node_of.lock().ok()?.get(&device).cloned()
    }

    /// Queue a frame, holding the adapter lock for exactly as long as the push takes.
    ///
    /// Note what this does not do: take the `Runtime` lock. It is already held by whoever called
    /// into `DriverModule`, and reaching for it here is the deadlock the module docs describe.
    ///
    /// A command for an adapter that is not running is dropped, and that is the honest outcome:
    /// it is the same thing that happens to a command for a radio nobody has plugged in. The
    /// alternative — queueing against a process that may never exist — is a house that replays
    /// an hour of stale commands the moment somebody fixes the address.
    fn queue(&self, frame: &Down) -> bool {
        // Registry, then adapter, and never the other way round. `Runtime` is already held by
        // whoever called into `DriverModule`; reaching for it here is the deadlock the module
        // docs describe.
        let handle = {
            let Ok(map) = self.adapters.lock() else {
                return false;
            };
            map.get(&self.driver_id).cloned()
        };
        let Some(handle) = handle else {
            return false;
        };
        if let Ok(mut a) = handle.lock() {
            a.send(frame);
        }
        self.sent.fetch_add(1, Ordering::Relaxed);
        true
    }
}

impl DriverModule for RemoteModule {
    /// Returns nothing, always.
    ///
    /// Not a stub — the design. The bulb's new level arrives later as an [`Up::Push`], because
    /// that is how a radio works: you learn a device's state from its report, not from the
    /// acknowledgement of your command. Blocking here for an answer would put a radio's latency
    /// inside the `Runtime` lock.
    fn on_command(
        &self,
        inst: &mut Instance,
        proxy: LocalId,
        cmd: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        let Some((coordinator, node)) = self.route(inst.device) else {
            return vec![HostCall::warn(format!(
                "{}: device {} is not behind any running coordinator",
                self.driver_id, inst.device
            ))];
        };
        if !self.queue(&Down::Command {
            token: 0,
            coord: coordinator,
            node,
            proxy,
            cmd: cmd.to_string(),
            args: args.clone(),
        }) {
            return vec![HostCall::warn(format!(
                "{}: adapter is not running, so `{cmd}` was dropped",
                self.driver_id
            ))];
        }
        Vec::new()
    }

    /// An action is either on a node, or on the coordinator itself — `permit_join` is asked of
    /// a coordinator, and a coordinator is a device in its own right, so both arrive here.
    fn on_action(&self, inst: &mut Instance, action: &str, args: &Args) -> Vec<HostCall> {
        let (coordinator, node) = match self.route(inst.device) {
            Some((c, n)) => (c, Some(n)),
            // Not a node, so it is the coordinator being addressed directly.
            None => (inst.device, None),
        };
        if !self.queue(&Down::Action {
            token: 0,
            coord: coordinator,
            node,
            action: action.to_string(),
            args: args.clone(),
        }) {
            return vec![HostCall::warn(format!(
                "{}: adapter is not running, so `{action}` was dropped",
                self.driver_id
            ))];
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let hello = r#"{"f":"hello","protocol":1,"name":"zigbee","version":"1.0.0"}"#;
        assert!(matches!(
            serde_json::from_str::<Up>(hello),
            Ok(Up::Hello { protocol: 1, .. })
        ));

        let present = r#"{"f":"present","coord":4,"nodes":[
            {"node":"0x00124b","name":"Lamp","kind":"light","model":"LED1836"}]}"#;
        let Ok(Up::Present { coord, nodes }) = serde_json::from_str::<Up>(present) else {
            panic!("present should parse");
        };
        assert_eq!(coord, 4, "an inventory belongs to one coordinator, not to the process");
        assert_eq!(nodes[0].node, "0x00124b");
        assert!(nodes[0].online, "a node is present unless it says otherwise");
    }

    /// A newer adapter will send fields and frames this core has never heard of. Dropping one
    /// line is the correct outcome; refusing to run is not.
    #[test]
    fn unknown_frames_and_fields_do_not_break_an_older_core() {
        let future_field = r#"{"f":"hello","protocol":1,"name":"z","version":"9","mood":"blue"}"#;
        assert!(serde_json::from_str::<Up>(future_field).is_ok());

        let future_frame = r#"{"f":"telemetry","rssi":-40}"#;
        assert!(
            serde_json::from_str::<Up>(future_frame).is_err(),
            "unknown frames are rejected at parse and dropped by the reader, not acted upon"
        );
    }

    /// An adapter that stops reading must not be able to grow core's memory without bound.
    #[test]
    fn a_stalled_adapter_drops_the_oldest_frames_and_says_so() {
        let mut a = Adapter {
            driver_id: "t".into(),
            child: None,
            outbound: VecDeque::new(),
            nodes: std::collections::BTreeMap::new(),
            next_token: 1,
            ended: Arc::new(AtomicBool::new(false)),
            dropped: 0,
            restarts: 0,
            last_error: None,
            hello: None,
        };
        for i in 0..OUTBOUND_MAX + 10 {
            a.send(&Down::Action {
                token: 0,
                coord: 1,
                node: None,
                action: format!("a{i}"),
                args: Args::new(),
            });
        }
        assert_eq!(a.outbound.len(), OUTBOUND_MAX, "the queue is bounded");
        assert_eq!(a.dropped, 10, "and what was dropped is counted, not hidden");
        assert!(
            a.outbound.front().unwrap().contains("a10"),
            "the oldest go first — a stale command is the one least worth delivering"
        );
    }
}

// ---------------------------------------------------------------------------------------
// Supervision
// ---------------------------------------------------------------------------------------

/// Every adapter process, and the rule that decides which should exist.
///
/// The rule is one sentence: **an adapter runs if and only if some device in the project uses a
/// driver whose manifest declares one.** Computed by diffing wanted against running on every
/// tick, never stored — so there is no enable flag to drift out of step with reality, nothing
/// to migrate when a project is restored, and no services page to forget. The project *is* the
/// enable state.
///
/// Downloading a Zigbee driver therefore starts nothing. Adopting a coordinator starts one
/// process. Deleting the last coordinator stops it.
pub struct Adapters {
    running: Handles,
    /// Where each device lives, shared with every [`RemoteModule`] so dispatch can route.
    pub node_of: Arc<Mutex<std::collections::BTreeMap<u32, (u32, String)>>>,
    /// Coordinators currently open, per driver. Diffed the same way processes are.
    open: std::collections::BTreeMap<String, std::collections::BTreeSet<u32>>,
    /// When a crashed adapter may next be restarted.
    backoff: std::collections::BTreeMap<String, (std::time::Instant, u32)>,
}

impl Default for Adapters {
    fn default() -> Self {
        Adapters::new()
    }
}

impl Adapters {
    pub fn new() -> Adapters {
        Adapters {
            running: Arc::new(Mutex::new(std::collections::BTreeMap::new())),
            node_of: Arc::new(Mutex::new(std::collections::BTreeMap::new())),
            open: std::collections::BTreeMap::new(),
            backoff: std::collections::BTreeMap::new(),
        }
    }

    /// The registry every [`RemoteModule`] looks itself up in.
    pub fn handles(&self) -> Handles {
        Arc::clone(&self.running)
    }

    pub fn get(&self, driver_id: &str) -> Option<Arc<Mutex<Adapter>>> {
        self.running.lock().ok()?.get(driver_id).cloned()
    }

    /// What each adapter is doing, for the configurator. Owned data, per the lock rule.
    pub fn health(&self) -> Vec<(String, bool, u64, u32)> {
        let Ok(running) = self.running.lock() else {
            return Vec::new();
        };
        running
            .iter()
            .filter_map(|(id, a)| {
                let a = a.lock().ok()?;
                Some((id.clone(), !a.ended(), a.dropped, a.restarts))
            })
            .collect()
    }

    /// Start an adapter that should be running and is not.
    ///
    /// Backoff is per driver and resets on a clean start. Without it, an adapter that dies
    /// during startup — a radio at the wrong address, a Node version too old — is respawned
    /// several times a second for ever, which turns one misconfiguration into a hot CPU and a
    /// log nobody can read.
    pub fn ensure(
        &mut self,
        driver_id: &str,
        decl: &crate::driver::manifest::AdapterDecl,
        cwd: &std::path::Path,
        on_up: impl Fn(Up) + Send + 'static,
    ) -> Option<Arc<Mutex<Adapter>>> {
        {
            let mut running = self.running.lock().ok()?;
            if let Some(existing) = running.get(driver_id) {
                let dead = existing.lock().map(|a| a.ended()).unwrap_or(true);
                if !dead {
                    return Some(existing.clone());
                }
                let restarts = existing.lock().map(|a| a.restarts).unwrap_or(0);
                running.remove(driver_id);
                drop(running);
                let wait = std::time::Duration::from_secs(2u64.saturating_pow(restarts.min(5)));
                self.backoff
                    .insert(driver_id.to_string(), (std::time::Instant::now() + wait, restarts + 1));
                self.open.remove(driver_id);
                eprintln!("{driver_id}: adapter exited, restarting in {}s", wait.as_secs());
                return None;
            }
        }

        if let Some((when, _)) = self.backoff.get(driver_id)
            && std::time::Instant::now() < *when
        {
            return None;
        }
        let restarts = self.backoff.get(driver_id).map(|(_, n)| *n).unwrap_or(0);

        // Where the thing to run actually is, in order:
        //
        // 1. `exec-<os>-<arch>` in the package. A compiled adapter is platform-specific and one
        //    package carries every platform it was built for, exactly as a native driver's
        //    payload does — an x86-64 and an aarch64 binary are both `juno-control4`, and
        //    handing over the wrong one fails with `Exec format error`.
        // 2. `exec` in the package, for an interpreted adapter shipping one entry point.
        // 3. `exec` as given, so `node` and `python3` are still found on PATH.
        //
        // A bare relative path has to be joined rather than passed through: it would otherwise
        // resolve against the *parent's* working directory, not the child's.
        let platform = format!(
            "{}-{}-{}",
            decl.exec,
            std::env::consts::OS,
            std::env::consts::ARCH
        );
        let exec = [cwd.join(&platform), cwd.join(&decl.exec)]
            .into_iter()
            .find(|p| p.is_file())
            .unwrap_or_else(|| std::path::PathBuf::from(&decl.exec));

        match Adapter::spawn(driver_id, &exec, &decl.args, cwd, on_up) {
            Ok(mut adapter) => {
                adapter.restarts = restarts;
                adapter.send(&Down::Configure { protocol: PROTOCOL });
                adapter.flush();
                let handle = Arc::new(Mutex::new(adapter));
                self.running
                    .lock()
                    .ok()?
                    .insert(driver_id.to_string(), handle.clone());
                Some(handle)
            }
            Err(e) => {
                // A backoff on spawn failure too: an exec that does not exist fails instantly
                // and would otherwise be retried on every tick.
                let wait = std::time::Duration::from_secs(2u64.saturating_pow(restarts.min(5)));
                self.backoff
                    .insert(driver_id.to_string(), (std::time::Instant::now() + wait, restarts + 1));
                eprintln!("{driver_id}: could not start adapter: {e}");
                None
            }
        }
    }

    /// Bring a coordinator up, if it is not already.
    pub fn open(
        &mut self,
        driver_id: &str,
        coord: u32,
        address: &str,
        config: Option<Value>,
        props: BTreeMap<String, Value>,
    ) {
        let already = self
            .open
            .get(driver_id)
            .is_some_and(|set| set.contains(&coord));
        if already {
            return;
        }
        let adapter = {
            let Ok(running) = self.running.lock() else {
                return;
            };
            let Some(a) = running.get(driver_id) else {
                return;
            };
            a.clone()
        };
        if let Ok(mut a) = adapter.lock() {
            a.send(&Down::Open {
                coord,
                address: address.to_string(),
                config,
                props,
            });
            a.flush();
        }
        self.open.entry(driver_id.to_string()).or_default().insert(coord);
    }

    /// Take a coordinator down, leaving the process and its other coordinators alone.
    pub fn close(&mut self, driver_id: &str, coord: u32) {
        if let Some(adapter) = self.get(driver_id)
            && let Ok(mut a) = adapter.lock()
        {
            a.send(&Down::Close { coord });
            a.flush();
        }
        if let Some(set) = self.open.get_mut(driver_id) {
            set.remove(&coord);
        }
    }

    /// Stop an adapter that should no longer be running — the last coordinator using it is gone.
    pub fn stop(&mut self, driver_id: &str) {
        let removed = self
            .running
            .lock()
            .ok()
            .and_then(|mut r| r.remove(driver_id));
        if let Some(adapter) = removed
            && let Ok(mut a) = adapter.lock()
        {
            a.stop();
        }
        self.open.remove(driver_id);
        self.backoff.remove(driver_id);
    }

    /// Which drivers are running but no longer wanted.
    pub fn surplus(&self, wanted: &std::collections::BTreeSet<String>) -> Vec<String> {
        let Ok(running) = self.running.lock() else {
            return Vec::new();
        };
        running
            .keys()
            .filter(|id| !wanted.contains(*id))
            .cloned()
            .collect()
    }

    /// Push queued frames. Called from the tick, never under the `Runtime` lock.
    pub fn flush(&self) {
        let Ok(running) = self.running.lock() else {
            return;
        };
        for adapter in running.values() {
            if let Ok(mut a) = adapter.lock() {
                a.flush();
            }
        }
    }

    /// Record what a coordinator says it has, and update the routing table.
    ///
    /// Devices are matched to nodes by the `node` a coordinator reports, which core stores on
    /// the device. A node that matches nothing is not adopted here: a broadcast on a mesh is not
    /// consent to add a device to someone's house, so it is offered and waits.
    pub fn reconcile(&mut self, coord: u32, nodes: &[Node], device_of: &dyn Fn(u32, &str) -> Option<u32>) {
        let Ok(mut map) = self.node_of.lock() else {
            return;
        };
        // Only this coordinator's entries, so a second network's routes are left alone.
        map.retain(|_, (c, _)| *c != coord);
        for node in nodes {
            if let Some(device) = device_of(coord, &node.node) {
                map.insert(device, (coord, node.node.clone()));
            }
        }
    }
}
