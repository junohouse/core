//! Dispatch: turning a command on a binding into whatever actually has to happen.
//!
//! The interesting part is that a driver's `Invoke` on a control connection re-enters
//! [`Runtime::dispatch`] against a *different* binding — the provider the installer wired it
//! to. That single recursion is what makes a fireplace driver and a relay-board driver, which
//! have never heard of each other, work together.
//!
//! Everything is synchronous and returns a list of [`Event`]s. Real I/O will hang off the
//! `Tx` events; the routing logic does not change when it does.

use crate::driver::host::HttpRequest;
use crate::driver::manifest::{LocalId, Manifest};
use crate::driver::{
    Args, DeviceId, DriverModule, GroupDisposition, GroupMember, GroupOperation, GroupRequest,
    GroupResponse, HostCall, Instance, SceneAction, SceneEffect, SceneMember, SceneOperation,
    SceneOwnership, ScenePaletteColor, SceneRequest, SceneResponse,
};
use crate::house::project::{BindingId, Project};
use driver_sdk::proxy::{CallError, ProxyRegistry, Resolved};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

/// A chain of control connections deeper than this is a wiring loop, not a design.
const MAX_DEPTH: u32 = 16;

/// How many journalled changes to hold before the oldest are dropped.
///
/// A controller drains this on every background pass, so it never fills in practice. The bound
/// exists for the cases with nobody draining — a test, a `--no-store` run — where an unbounded
/// journal is a slow leak in the one process that must not have any.
const MAX_JOURNAL: usize = 10_000;

/// Hue event streams may be replayed when a socket reconnects. A repeat of one physical button
/// report must not turn into a second `clicked` automation, especially when it toggles a light.
const MAX_SEEN_HUE_BUTTON_REPORTS: usize = 1_000;

/// Notifications are things a person is meant to read, so they are bounded far tighter than
/// logs. Nobody scrolls to the two-hundredth one; if they have piled up that deep, nothing is
/// reading them and the oldest are worth less than the newest.
const MAX_NOTIFICATIONS: usize = 200;

/// Something the house wants to say to a person, held until they have seen it.
///
/// Deliberately not a log line and not a journal entry. A log is for whoever is debugging the
/// controller; the journal is the record of what the house did. This is neither — it is a
/// sentence addressed to somebody, and the thing that makes it different from both is that it
/// can be *dismissed*. Nothing else in the runtime has a read receipt.
///
/// It is also deliberately not a delivery mechanism. Core holds the list and bumps the
/// revision; whatever wants to put it on a phone, a television or a lock screen reads the list
/// like every other view. That keeps the push transport — which is a certificate, a vendor and
/// an outage — outside the runtime, where it can fail without taking the house with it.
#[derive(Debug, Clone, Serialize)]
pub struct Notification {
    pub id: u64,
    pub at: i64,
    /// What sort of thing this is, which is what tells a client whether it can offer an action.
    /// `device_added` is the only one core raises itself; skills will bring their own.
    pub kind: String,
    /// Who it is about, when that is a device. The adopt prompt needs it: browsing a hub for
    /// what is new is a call that takes the hub's device id and nothing else.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<DeviceId>,
    pub title: String,
    pub body: String,
    /// What on the network this is about, when it is about something on the network — an
    /// address. Carried so the prompt can be withdrawn once the thing it offered is in the
    /// project: a bell still ringing for a bridge you added ten minutes ago is a bell you stop
    /// reading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<String>,
    pub seen: bool,
    /// How much it should interrupt. A phone decides from this whether to break through a focus
    /// mode; a screen whether to take over or wait in the bell.
    #[serde(default)]
    pub severity: Severity,
    /// What it is about, in the household's words — `garage`, `doorbell`. Lets a phone group
    /// them and a person mute one kind without muting the rest. Free text: the list of things a
    /// house wants to tell somebody about is the house's, not this file's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    /// The camera this is about, so a screen can show what it sees.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<BindingId>,
    /// Where to fetch a still from that camera as it was when this was raised —
    /// `/notifications/image?id=`, served by the controller with the camera's login, never the
    /// camera's own address. Absent when the camera has not said where its picture is. See
    /// [`Runtime::attach_snapshot`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    /// Put this in front of whoever is in these rooms, now — an announcement, rather than an
    /// entry in a list somebody reads later. Screens in a listed room show it over whatever they
    /// are showing until it is acknowledged (dismissed) or `until` passes. Empty means every room.
    /// Absent means it is not an announcement at all.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rooms: Option<Vec<crate::house::project::RoomId>>,
    /// Unix seconds after which it has stopped being true and is marked seen without anybody
    /// reading it. "Someone is at the back garage" is not news an hour later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<i64>,
}

/// How much a [`Notification`] should interrupt.
///
/// Control4's three, because they are the three a household actually distinguishes: something to
/// know about, something to act on, and something to act on *now*.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    #[default]
    Info,
    Alert,
    Alarm,
}

/// Why something changed.
///
/// Recorded with every state change, because mining a habit out of history means telling a
/// person's own doing from a rule's output. Without that distinction the first rule you accept
/// starts producing the very pattern that suggested it, the miner reads its own work as fresh
/// evidence, and proposes the same rule again forever.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Cause {
    /// A person, and how they asked.
    ///
    /// Split by surface because the surfaces are not equally good evidence. Somebody who *said*
    /// "turn the reading light down" chose that deliberately, out loud, standing in a room — the
    /// strongest habit signal the house gets. Somebody dragging a slider on a dashboard may be
    /// fiddling. A keypad press is somewhere between. Mining that cannot tell them apart is
    /// throwing away the difference between an intention and a fidget.
    Person(Surface),
    /// A rule's action, and which rule. Covers scheduled rules too — the rule's own triggers
    /// already say whether the clock or a sensor started it, so a separate `Schedule` would
    /// record something the automation table already knows.
    Automation(crate::house::automation::AutomationId),
    /// The house reporting itself: a sensor firing, someone at the wall dimmer, a poll finding
    /// the heat turned up.
    Device,
}

/// How a person asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Surface {
    /// Spoken. Deliberate, situated, and the best evidence there is.
    Voice,
    /// The resident dashboard or the configurator.
    Ui,
    /// A wall keypad or a physical control.
    Panel,
    /// Something asked for it and did not say what it was. Treated as `Ui` for weighting.
    Unknown,
}

impl Surface {
    /// Read one back off a request.
    ///
    /// The inverse of [`Surface::tag`], and paired with it deliberately: the intent log and the
    /// journal are two records of the same act, and they disagreeing about where it came from is
    /// how the miner ends up weighing a wall keypad as if somebody had spoken.
    ///
    /// Anything else is `Unknown` rather than an error. A caller that did not say is not a
    /// malformed caller — it is a caller that did not say, and that is what `Unknown` means.
    pub fn from_tag(tag: &str) -> Surface {
        match tag {
            "voice" => Surface::Voice,
            "ui" => Surface::Ui,
            "panel" => Surface::Panel,
            _ => Surface::Unknown,
        }
    }

    pub fn tag(&self) -> &'static str {
        match self {
            Surface::Voice => "voice",
            Surface::Ui => "ui",
            Surface::Panel => "panel",
            Surface::Unknown => "person",
        }
    }

    pub fn parse(s: &str) -> Surface {
        match s {
            "voice" => Surface::Voice,
            "ui" => Surface::Ui,
            "panel" => Surface::Panel,
            _ => Surface::Unknown,
        }
    }
}

impl Cause {
    /// A person, surface unstated. Kept short because it is what most call sites want.
    pub const PERSON: Cause = Cause::Person(Surface::Unknown);

    /// The word stored in `history.db`. Short and stable — it is a query predicate, not prose.
    ///
    /// Every person surface stores its own word, and the miner's "was this a person?" test is
    /// therefore a set rather than an equality — see `store::PERSON_CAUSES`.
    pub fn tag(&self) -> &'static str {
        match self {
            Cause::Person(surface) => surface.tag(),
            Cause::Automation(_) => "automation",
            Cause::Device => "device",
        }
    }

    /// Whether a person did this, however they asked.
    pub fn is_person(&self) -> bool {
        matches!(self, Cause::Person(_))
    }

    /// Which rule, when a rule is responsible.
    pub fn actor(&self) -> Option<crate::house::automation::AutomationId> {
        match self {
            Cause::Automation(id) => Some(*id),
            _ => None,
        }
    }
}

/// One line waiting to be written to `history.db`.
///
/// The journal is drained by whoever holds the store — dispatch decides what happened and puts
/// it here, exactly as it does with `outbox` for I/O. Keeping the runtime ignorant of the disk
/// is what lets a command, a rule, and a sensor push all get recorded without any of them
/// having to remember to ask.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum Journalled {
    /// A state value changed, and why.
    State {
        binding: BindingId,
        key: String,
        value: Value,
        cause: Cause,
        by: By,
    },
    /// A rule ran. Kept so "this rule fires twice a day and is undone every time" is a query
    /// rather than a hunch.
    Fired {
        automation: crate::house::automation::AutomationId,
        name: String,
    },
    /// A rule was eligible and began running, but one or more of its actions could not be
    /// carried out. Kept separately from `Fired`: a fire count says the trigger/conditions
    /// matched, while this is the operational error somebody needs to fix.
    Failed {
        automation: crate::house::automation::AutomationId,
        name: String,
        problems: Vec<String>,
    },
    /// Something happened that left nothing behind to read — a button was pressed, a lock
    /// jammed, a scene was recalled.
    ///
    /// Kept because otherwise it is kept nowhere. A state change can be reconstructed from the
    /// value afterwards; an event cannot, and until this existed a keypad press reached the
    /// rules engine and then vanished — no history row, and not even a revision bump, so a
    /// dashboard watching the house was never told the press had happened at all.
    ///
    /// Only for notifications that are *inherently* events: see [`Runtime::emit`], which decides
    /// from the contract rather than from what changed. A `level_changed` is not one of these,
    /// because the state row beside it already says everything it said, and recording both would
    /// double the history of every dimmer in the house.
    Notification {
        binding: BindingId,
        name: String,
        args: Args,
        cause: Cause,
        by: By,
    },
    /// What a room ended up on: which source it is watching, whether it is on at all.
    ///
    /// A room's own state has always lived in memory and nowhere else, so "what was the living
    /// room watching on Sunday" had no answer — the field is wiped on every restart, and the
    /// binding-level rows underneath it say a receiver switched input without saying the room
    /// resolved to the Roku. This is the resolved fact, which is the one worth keeping and the
    /// one the assistant and the miner can use.
    ///
    /// Deliberately not the route it took to get there. That is a diagnostic with a different
    /// lifetime and it goes to the log ring — see `Runtime::room_command`.
    RoomState {
        room: crate::house::project::RoomId,
        key: String,
        value: Value,
        cause: Cause,
        by: By,
    },
}

/// Who asked, and from what.
///
/// Beside `Cause` rather than inside it, because they answer different questions and are known
/// at different moments: `Cause` is *what kind of thing* is acting and is set by every path that
/// drives the house, while this is *which resident, holding what* and is known only where a
/// request came in off the network. Folding them together would have made `Cause` — which is
/// `Copy`, lives in every journal entry, and is compared all over the rules engine — carry two
/// heap strings that nothing but the history reads.
///
/// Both halves are optional and empty is meaningful, not missing. A house may genuinely not know
/// who pressed something: a wall keypad is a person with no name, and an app whose owner chose
/// "Someone else" is a deliberate refusal to be named rather than a gap to be guessed at. So this
/// is recorded exactly as given and never inferred — an attribution the house invented would be
/// worse than none, because it reads identically to one somebody stood behind.
///
/// `person` is the name rather than a `people` row id, on purpose. It is what the assistant
/// already carries end to end (`ai::Ctx::person`), so nothing has to resolve a name against the
/// household to write a history row — and a resident removed from the household should not
/// silently rewrite who did what last winter.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct By {
    /// The resident, as they are named in the household. Empty for unattributed.
    pub person: Option<String>,
    /// What they were holding: `ios`, `webui`, `osd:Kitchen`, `respeaker:Kitchen`.
    pub origin: Option<String>,
}

impl By {
    pub fn is_empty(&self) -> bool {
        self.person.is_none() && self.origin.is_none()
    }

    /// Read one off a request body. Blank strings are absent — a form that sends `person: ""`
    /// means the same as one that sends nothing, and storing `""` would make "unattributed"
    /// two different values to query for.
    pub fn from_request(req: &Value) -> By {
        let text = |key: &str| {
            req.get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
        };
        By {
            person: text("person"),
            origin: text("origin"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum Event {
    Notification {
        binding: BindingId,
        name: String,
        args: Args,
    },
    /// A state value actually changed. Emitted only on change, so this is the automation
    /// trigger stream and the history feed.
    State {
        binding: BindingId,
        key: String,
        value: Value,
    },
    /// Bytes a driver wants on the wire. Not yet delivered anywhere — the I/O layer will
    /// consume these.
    Tx {
        device: DeviceId,
        control: LocalId,
        data: Vec<u8>,
    },
    Log {
        device: DeviceId,
        level: String,
        msg: String,
    },
    /// A device removed itself because its hardware is gone. By the time this is read the
    /// device is already out of the project, so `device` is an id to report, not one to look up.
    Gone { device: DeviceId, reason: String },
    /// An HTTP request a driver wants made. The I/O layer performs these; the routing logic
    /// does not change when it does.
    /// A picture to fetch and convert for a device that draws it — see `HostCall::Image`.
    Image {
        device: DeviceId,
        url: String,
        tag: String,
        width: u32,
        height: u32,
        format: String,
    },
    Http {
        device: DeviceId,
        request: HttpRequest,
    },
    /// Something a driver wants said or heard on its MQTT connection. Core is the client — see
    /// [`crate::transport::mqtt`] — so this is one connection per device and no broker anywhere.
    Mqtt {
        device: DeviceId,
        /// Empty topic on a subscribe is not a thing; both carry one.
        topic: String,
        /// `None` subscribes, `Some` publishes. One variant rather than two because everything
        /// downstream — the outbox, the pump, the reconnect — treats them identically until the
        /// last line.
        payload: Option<String>,
    },
    /// A Wake-on-LAN magic packet a driver wants broadcast. See
    /// [`driver_sdk::HostCall::Wol`] — there is no connection behind this one, held or
    /// otherwise, so it carries only what a broadcast needs and nothing to reconnect.
    Wol { device: DeviceId, mac: String },
}

#[derive(Debug, PartialEq)]
pub enum DispatchError {
    /// The driver declares no action by that name. Naming it is the whole message: a UI built
    /// against a newer driver is the usual cause.
    NoAction(DeviceId, String),
    /// The action exists and the arguments do not satisfy it.
    BadAction(String, String),
    UnknownBinding(BindingId),
    UnknownProxy(String),
    NoDriver(DeviceId),
    Rejected(BindingId, CallError),
    /// A driver acted on a control connection nobody wired. The installer's problem, but the
    /// driver must not silently do nothing.
    UnwiredControl {
        device: DeviceId,
        control: LocalId,
    },
    /// A driver emitted a notification its declared capabilities do not cover.
    BadNotification(BindingId, CallError),
    TooDeep,
}

impl std::fmt::Display for DispatchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DispatchError::NoAction(d, name) => {
                write!(f, "device {d} has no action `{name}`")
            }
            DispatchError::BadAction(name, why) => write!(f, "action `{name}`: {why}"),
            DispatchError::UnknownBinding(b) => write!(f, "no binding {b}"),
            DispatchError::UnknownProxy(p) => write!(f, "no proxy `{p}` in this core"),
            DispatchError::NoDriver(d) => write!(f, "device {d} has no loaded driver"),
            DispatchError::Rejected(b, e) => write!(f, "binding {b}: {e}"),
            DispatchError::UnwiredControl { device, control } => write!(
                f,
                "device {device} used control connection {control}, which is not wired"
            ),
            DispatchError::BadNotification(b, e) => {
                write!(f, "binding {b} emitted an invalid notification: {e}")
            }
            DispatchError::TooDeep => write!(f, "control connections nest too deeply — a loop?"),
        }
    }
}

impl std::error::Error for DispatchError {}

/// A loaded driver plus the manifest it came from. Shared by every device using it.
#[derive(Clone)]
pub(crate) struct LoadedDriver {
    pub(crate) manifest: Manifest,
    module: Arc<dyn DriverModule>,
    /// Resolved contract per declared proxy, computed once at load.
    contracts: BTreeMap<LocalId, Resolved>,
    /// `built-in`, `package`, or `sideloaded` — shown beside the driver in the configurator.
    pub(crate) origin: String,
    pub(crate) readme: Option<String>,
    /// The `.junodrv` this came from, when it came from one.
    ///
    /// Kept so an export can carry the driver as well as the project. A house restored onto a
    /// fresh controller without its drivers is a list of devices nothing can talk to, and the
    /// version that was running is not always the version the registry offers today.
    pub(crate) source: Option<std::path::PathBuf>,
}

/// How soon to ask again a device that could not answer at startup, and the ceiling its backoff
/// stops at. Five seconds is about how long the rest of a house takes to finish coming up after
/// the controller does; five minutes is long enough for something that has been unplugged not to
/// be asked all afternoon.
const RETRY_BIND: std::time::Duration = std::time::Duration::from_secs(5);
const RETRY_BIND_MAX: std::time::Duration = std::time::Duration::from_secs(300);

/// The longest a poll is allowed to back off to. Five minutes, for the same reason a bind retry
/// stops there: something unplugged should not be asked all afternoon, and something plugged back
/// in should not wait an hour to be noticed.
const POLL_MAX: std::time::Duration = std::time::Duration::from_secs(300);

pub struct Runtime {
    pub proxies: ProxyRegistry,
    /// Packages in the driver directory that would not load — see [`Runtime::unloadable`].
    unloadable: Vec<String>,
    pub project: Project,
    /// A driver changed the project and nothing has written it out yet.
    ///
    /// Every other edit to the project comes through an API handler, which saves before it
    /// answers. A driver's does not: `HostCall::Connections` arrives on the transport pump, in
    /// a loop with no request to answer and no save of its own — so without this the inputs a
    /// television reported are correct until the controller restarts and then silently are not.
    pub project_dirty: bool,
    /// A fingerprint of each device's scratch as it was last written to the store.
    ///
    /// The same problem `project_dirty` solves, in the place it bites hardest. A driver's
    /// scratch is where a session key, a pairing token and a sequence number live, and almost
    /// none of it is written by an API handler: it is set when a *reply* arrives, on the
    /// transport pump, in a loop with no request to answer. Nothing there saved, so a
    /// controller that established a session at start-up and was restarted an hour later came
    /// back having forgotten it — while every ordinary button press rewrote the scratch of
    /// every device in the house, because `save` had no way to tell which had changed.
    ///
    /// A hash rather than a flag because a flag has to be *set*, and it would have to be set
    /// at each of the eight places a driver is handed an instance — seven of which somebody
    /// would remember. Comparing what is there against what was written cannot be forgotten by
    /// a call site that does not exist yet.
    ///
    /// ponytail: hashes the serialized scratch, which means serializing it to decide whether to
    /// write it. Measured in microseconds for the maps drivers actually keep, and it runs on a
    /// five-second cadence rather than the 50 ms tick. If a driver ever keeps something large
    /// in scratch, this wants a cheaper digest rather than a longer interval.
    pub(crate) scratch_saved: BTreeMap<DeviceId, u64>,
    /// State keys a driver has reported itself, per binding — see [`Runtime::derive_state`].
    ///
    /// Core infers some state from other state: a light is on when its level is above zero.
    /// That is right for hardware which cannot separate the two and wrong for hardware which
    /// can, so a driver that reports the key directly takes it over. This is the record of
    /// which ones it has.
    ///
    /// ponytail: in memory, and rebuilt by the driver's next report. A restart falls back to
    /// inferring, which is the answer core would have given before the driver spoke anyway.
    pub(crate) stated: BTreeMap<BindingId, std::collections::BTreeSet<String>>,
    /// One entry per *driver*, not per device. Five Roku TVs share one.
    pub(crate) drivers: BTreeMap<String, LoadedDriver>,
    /// One entry per device — the thing that makes those five TVs different.
    instances: BTreeMap<DeviceId, Instance>,
    state: BTreeMap<BindingId, Args>,
    /// Room-level state. Rooms have no driver, so this is core's own bookkeeping: which
    /// source is selected, which device owns the volume, whether the room is on.
    pub(crate) rooms: BTreeMap<crate::house::project::RoomId, Args>,
    /// What is playing where. Live state like `rooms` and deliberately not in the project: a
    /// controller that came back up and resumed four rooms of music nobody is in the house for
    /// would be worse than one that came back quiet.
    pub(crate) media: BTreeMap<crate::house::media::SessionId, crate::house::media::Session>,
    /// A counter, not a project id. Sessions are not things the house owns — they last as long as
    /// somebody is listening — so they have no business in the numbering an installer's wiring is
    /// remembered by.
    pub(crate) next_media_session: crate::house::media::SessionId,
    /// What each output was last told to host, and under what name — see
    /// [`Runtime::publish_services`]. Live rather than saved: after a restart every output is
    /// told once and lands in the same place, which is cheaper than a stored belief that could
    /// be wrong.
    pub(crate) last_services: BTreeMap<crate::house::project::BindingId, (String, String, String)>,
    /// Private, and it has to stay that way: the compiled program below is derived from this,
    /// and the only thing keeping the two in step is that [`Runtime::rules_mut`] is the sole
    /// way in. Make this `pub(crate)` again and the next mutation site will be the one that
    /// forgets.
    automations: Vec<crate::house::automation::Automation>,
    /// What a press looks up. Derived state — see [`crate::house::program`].
    pub(crate) program: crate::house::program::Program,
    /// The wiring, prebuilt per signal. Derived state too, but validated against the project
    /// on read rather than rebuilt on write — see [`crate::house::path::TopologyCache`].
    ///
    /// Public for its `builds()` counter, which is how anybody — a test, or somebody watching
    /// a live controller — checks that control-plane work has not leaked onto the data plane.
    pub topology: crate::house::path::TopologyCache,
    pub(crate) next_automation: u32,
    plugin_dir: std::path::PathBuf,
    /// Live control frames for devices somebody is looking at — see [`HostCall::Control`].
    ///
    /// A broadcast rather than the revision watch every screen subscribes to, because the two
    /// have opposite requirements: state coalesces (only the latest matters) and input must not
    /// (every press matters, in order). Lagging subscribers lose frames rather than holding the
    /// house up, which is the right failure for input nobody is watching.
    control: tokio::sync::broadcast::Sender<Value>,

    /// Where adapters keep state that must outlive their package. See `Adapter::spawn`.
    adapter_state_dir: std::path::PathBuf,
    /// Where installed `.junodrv` packages are kept, so a driver fetched from the registry
    /// is still there on the next start.
    driver_dir: std::path::PathBuf,
    /// What this controller calls itself to hardware that keeps a table of paired clients.
    ///
    /// Read from the store at start-up and handed to every setup flow — see
    /// `discovery::start_seed_with`. It lives here rather than being read where it is needed
    /// because the store is the API's, not the runtime's, and a setup flow only ever has this.
    ///
    /// Empty until set, which is what a driver sees on a controller too old to send one; every
    /// driver reading it has to have an answer for that.
    install_id: String,
    /// Devices that answered and refused us, and the status they said it with. See
    /// [`Self::note_refused`]. Not persisted: it is a fact about right now, and a controller
    /// coming up asks again within a poll.
    refused: BTreeMap<DeviceId, u16>,
    pub(crate) next_session: u32,
    /// Requests and bytes waiting to go on the wire.
    ///
    /// Dispatch stays synchronous and pure — it decides *what* should happen and puts it
    /// here. [`crate::transport::Io`] drains this and does the blocking part, so one slow bridge
    /// cannot stall a command, and every path (voice, UI, a rule firing) gets its I/O
    /// performed without having to remember to ask.
    outbox: Vec<Event>,
    /// Wake-ups a driver asked for, by device and by the driver's own note. See
    /// [`Runtime::tick_wakeups`] and [`driver_sdk::HostCall::After`].
    ///
    /// Keyed on the note as well as the device so that one driver can have several clocks
    /// running — a keypad with two keys down has two — while asking again with the same note
    /// moves that one rather than queuing another.
    wakeups: BTreeMap<(DeviceId, String), std::time::Instant>,
    /// Fades longer than the light can do alone, being stepped. See [`crate::house::ramp`].
    pub(crate) ramps: Vec<crate::house::ramp::Ramp>,
    /// Set while a ramp sends its own leg, so the leg is not mistaken for somebody touching it.
    pub(crate) ramping: bool,
    /// When each polled device is next due. See [`Runtime::poll_due`].
    next_poll: BTreeMap<DeviceId, std::time::Instant>,
    /// Devices the controller could not reach, and when it noticed.
    ///
    /// Separate from the retry schedule because they answer different questions: `rebind_at`
    /// is when to try again, this is what to tell somebody looking at the tree. A device drops
    /// in here when a request to it fails at the transport — refused, timed out, no route —
    /// and leaves the moment anything from it arrives.
    unreachable_since: BTreeMap<DeviceId, std::time::Instant>,
    /// Consecutive polls of a device that came back with nothing.
    ///
    /// Only the poll's own pacing, which is why it is not `unreachable_since`: a request may fail
    /// without the device being gone — a screen's audio player is a second daemon on the same box
    /// — and that request should still stop being made every ten seconds. Cleared by anything
    /// answering.
    poll_misses: BTreeMap<DeviceId, u32>,
    /// Devices whose last `on_bind` failed, and when to ask them again.
    ///
    /// Startup asks every device where it stands rather than trusting saved state, because the
    /// house kept running while the controller was down. Some of them cannot answer at that
    /// moment: a bridge whose network is still coming up, a television that is asleep. Only
    /// devices declaring a `Poll interval` were ever asked a second time, so everything else
    /// kept whatever it happened to report before the restart — shown as fact, with nothing
    /// saying it was hours old.
    rebind_at: BTreeMap<DeviceId, (std::time::Instant, u32)>,
    /// The wall-clock minute [`Runtime::tick_schedules`] last looked at, so a rule set for
    /// 07:00 runs once and not five times a second.
    pub(crate) last_schedule_minute: Option<i64>,
    /// State changes and rule firings waiting for the store. See [`Journalled`].
    journal: VecDeque<Journalled>,
    /// Recent driver, adapter, and wire diagnostics for the configurator's live Logs page.
    /// Unread and recently-read messages for a person. See [`Notification`].
    ///
    /// ponytail: in memory, so a restart loses them. Acceptable because no notification is the
    /// only copy of anything — a bulb that was offered is still sitting on the hub afterwards,
    /// and browsing it finds the bulb again. Put them in the store when one of them becomes the
    /// record of something rather than a nudge towards it.
    pub(crate) notifications: VecDeque<Notification>,
    next_notification: u64,
    /// The identities of recent Hue button reports, kept only to make reconnection replay safe.
    /// This is runtime state rather than project state: it is a delivery guard, not a record of
    /// what happened in the home.
    seen_hue_button_reports: std::collections::BTreeSet<String>,
    hue_button_report_order: VecDeque<String>,
    /// The last page of browse or search results each binding sent.
    ///
    /// Results arrive as a notification because a command cannot return one, so something has
    /// to hold the answer between the driver sending it and whoever asked reading it. One page
    /// per binding rather than a history: this is a person looking at a list, and the question
    /// is always "what did I just ask for", never "what did I ask for before".
    ///
    /// Not state, and deliberately not journalled. A page of search results is not something
    /// the house *did* — putting it in the history would teach the suggestion miner that
    /// scrolling a music library is a habit, and put a Taylor Swift discography in the record
    /// of what happened in the living room.
    browse: BTreeMap<BindingId, BrowseResults>,
    /// Bumped whenever something a person could see has changed.
    ///
    /// Rendering the house to JSON is a pure function of it, and twenty wall panels polling
    /// were re-deriving the same answer twenty times a second while holding the runtime lock —
    /// measured at 3.6 ms a render on a thirteen-device house, so 73 ms of every second on the
    /// one lock the whole house needs. This is what lets that be rendered once and handed out
    /// many times.
    ///
    /// It is bumped where changes already funnel — the two journal appends, and the recompile
    /// that follows any rule edit — rather than at every call site that might mutate
    /// something. That is a smaller surface than the project's, but it is not zero, so the
    /// cache that reads this also carries a short expiry: a bump that somebody forgets to add
    /// costs a fraction of a second of staleness, not a permanently wrong screen.
    revision: u64,
    /// The API's live-event fanout. Keeping this as a callback rather than making the runtime
    /// depend on HTTP means drivers, rules, and the normal in-process tests still know nothing
    /// about sockets. It is invoked only after the new revision is committed.
    revision_listener: Option<Arc<dyn Fn(u64) + Send + Sync>>,
    /// Why whatever is happening right now is happening. Set for the duration of a call by
    /// [`Runtime::attributed`]; nested calls inherit it, so an automation's room command tags
    /// every device command it fans out to.
    pub(crate) cause: Cause,
    /// Who is behind the current `cause`, where anybody said. Set and restored exactly like
    /// `cause` — see [`Runtime::as_person_from`] — so a room command fanning out to nine lights
    /// attributes all nine to the person who pressed the button.
    by: By,
    /// Timers that are counting down: `StateFor` triggers that have been satisfied, and
    /// boolean sensors that never report their own clear. See [`Runtime::tick_timers`].
    pub(crate) timers: Vec<Pending>,
    /// One-shot command groups waiting for a person-requested deadline. Unlike `timers`, these
    /// are durable: the AI is not the clock, and a controller restart must not strand a lit path.
    pub(crate) scheduled_actions: Vec<crate::house::automation::ScheduledActions>,
    pub(crate) next_scheduled_action: u32,
    /// Alarms, countdown timers, and sleep timers. Separate from delayed automation actions:
    /// these have resident-visible state, ownership, snooze, and output lifecycle.
    pub(crate) scheduled_tasks: Vec<crate::house::scheduled::ScheduledTask>,
    pub(crate) next_scheduled_task: u32,
    /// When a person last asked the house for something, in unix seconds.
    ///
    /// Read by [`Runtime::moment`] to keep the assistant from speaking over somebody who is
    /// mid-task. Only person-caused commands count: a rule firing is not somebody being busy.
    last_person_command: i64,
    /// Where somebody was last detected, and when they were first detected there.
    ///
    /// Not the sensor's own state, which flaps: this is the derived answer to "which room is
    /// somebody in, and how long have they been settled in it".
    presence: BTreeMap<crate::house::project::RoomId, i64>,
    /// When the house last went from empty to occupied after a real absence.
    ///
    /// The signal behind "when they get home from work" — and the reason it is a field rather
    /// than a query is that it depends on how long the *preceding* emptiness lasted, which
    /// history knows but only expensively.
    arrived: Option<i64>,
    /// When the house last had nobody in it. `None` while somebody is home.
    empty_since: Option<i64>,
    /// The clock, pinned for the duration of a tick. `None` means the real one.
    ///
    /// Everything one tick sets off happened at that tick's instant, and has to be timed from
    /// it: a sensor that core clears at 21:10 arms a ten-minute wait due at 21:20, not ten
    /// minutes after whenever the arithmetic happened to run. On a real controller the two are
    /// the same to within a millisecond; in a test they are three hundred seconds apart, which
    /// is how this was noticed.
    clock: Option<i64>,
    /// Protocol stacks running in their own processes. See [`crate::driver::adapter`].
    pub adapters: crate::driver::Adapters,
    /// Frames from every adapter's reader thread, waiting to be applied.
    ///
    /// The queue exists to obey the lock rule at the top of [`crate::driver::adapter`]: a
    /// reader thread must never take the `Runtime` lock, because it is holding a pipe that
    /// dispatch may be trying to write to. So it parks owned frames here and returns, and
    /// [`Runtime::tick_adapters`] — which already holds `Runtime` — drains them. The reader also
    /// wakes the dedicated adapter-event thread, so a Zigbee AP report is not held until the
    /// next housekeeping pass.
    /// Frames parked by adapter reader threads, each with the driver that produced it.
    ///
    /// The driver id rides along because a frame does not say where it came from and, by the
    /// time it is drained, the thread that knew is gone. Without it an adapter's own log lines
    /// are attributed to nobody — which for Zigbee and Z-Wave means the two noisiest drivers in
    /// a house are the two whose level cannot be turned down.
    inbox: Arc<Mutex<std::collections::VecDeque<(String, crate::driver::Up)>>>,
    /// Set by an adapter reader after it has parked a frame in [`Self::inbox`]. Kept separate
    /// from the queue lock so a reader never waits for core to finish applying another report.
    adapter_wake: Arc<(Mutex<bool>, parking_lot::Condvar)>,
    /// Nodes an adapter reported that no device claims yet, per driver.
    ///
    /// Offered rather than adopted, because a coordinator listing something is not consent to
    /// put it in somebody's house. Cleared and rewritten on every `Present`, so a node that
    /// goes away stops being offered.
    pending: BTreeMap<String, Vec<(u32, crate::driver::Node)>>,
    /// What each device has reported it can see and the house does not have — see
    /// [`crate::driver::HostCall::Offers`].
    ///
    /// Beside `pending` because the two are the same idea for the two kinds of child a bridge
    /// can have. A mesh node is driven *through* its coordinator and has no driver of its own,
    /// so it is a `Node`; a Hue bulb is its own device with its own driver, inheriting the
    /// bridge's address and key, so it is a `Candidate` — the same thing a setup flow returns,
    /// adopted down the same path. Both end up as rows in one discovery list.
    ///
    /// Not persisted. It is what a driver can see *now*, and the driver says so again on its
    /// next bind — keeping it across a restart would mean offering hardware that may have been
    /// unpaired while the controller was down.
    offers: BTreeMap<DeviceId, Vec<driver_sdk::Candidate>>,
    /// The resolved contract for a binding an adapter node owns.
    ///
    /// Every other binding takes its contract from the driver's manifest, keyed by the
    /// `[[proxy]] id` it was declared under. An adapter node has no such declaration: its
    /// package declares a coordinator and nothing else, because what a node *is* — a light, a
    /// lock — and what it can do are per device and known only to the adapter. So the contract
    /// is resolved when the node is adopted and kept here, and [`Runtime::contract_of`] looks
    /// here first.
    ///
    /// This is what keeps a plain white bulb and an extended-color bulb from resolving to the
    /// same contract, which is the difference between a color picker that works and one that
    /// silently does nothing.
    node_contracts: BTreeMap<BindingId, Resolved>,
    /// A group's contract, narrowed to what its members can all do. Computed rather than
    /// declared, for the same reason `node_contracts` is: the manifest describes the kind of
    /// thing, and only the project knows which devices ended up inside this one.
    group_contracts: BTreeMap<BindingId, Resolved>,
    /// Present only while the whole house is running against contract-generated stand-ins.
    /// The saved project is untouched; leaving the mode restores this exact operational state.
    testing: Option<TestingSnapshot>,
    /// Per-binding scratch for simulated toggles and other stateful contract behavior. Kept
    /// apart from real driver instances so a test cannot change a pairing token or driver cache.
    simulation_instances: BTreeMap<BindingId, Instance>,
    /// Which of several boxes' `Prime Video` are the same service, and how each platform opens
    /// one. See [`crate::house::apps`].
    ///
    /// Starts as the copy compiled in and is replaced by the published one when the housekeeping
    /// loop manages to fetch it. In memory only: it is derived from a file on the internet, so
    /// persisting it would be a cache of a cache, and the compiled-in copy is already the
    /// offline answer.
    app_catalog: crate::house::apps::Catalog,
}

#[derive(Clone)]
struct TestingSnapshot {
    state: BTreeMap<BindingId, Args>,
    rooms: BTreeMap<crate::house::project::RoomId, Args>,
    browse: BTreeMap<BindingId, BrowseResults>,
    next_poll: BTreeMap<DeviceId, std::time::Instant>,
    timers: Vec<Pending>,
    scheduled_actions: Vec<crate::house::automation::ScheduledActions>,
    next_scheduled_action: u32,
    scheduled_tasks: Vec<crate::house::scheduled::ScheduledTask>,
    next_scheduled_task: u32,
    presence: BTreeMap<crate::house::project::RoomId, i64>,
    arrived: Option<i64>,
    empty_since: Option<i64>,
    last_schedule_minute: Option<i64>,
    automation_runs: BTreeMap<crate::house::automation::AutomationId, (u64, Option<String>)>,
}

/// One page of what a driver was asked to list.
///
/// `items` is passed through untouched. Its shape belongs to a music service rather than to
/// us — a Sonos favourite, a Spotify album and a DLNA folder agree on almost nothing except a
/// name and an id — and core's job is to hold the answer, not to understand it.
#[derive(Debug, Clone, PartialEq)]
pub struct BrowseResults {
    /// Echoed from the `browse` that asked. Empty when the driver was given none, which is
    /// legal: one person at one screen is asking one thing at a time.
    pub token: String,
    pub items: Value,
    /// Across all pages, when the source knows it.
    pub total: Option<u64>,
    pub offset: Option<u64>,
    /// Whether this answered a `search` rather than a `browse`.
    pub from_search: bool,
}

/// A timer waiting for the clock, and what to do when it arrives.
///
/// Wall-clock seconds rather than an `Instant` so a test can hand the runtime a time and watch
/// a ten-minute rule fire without waiting ten minutes.
#[derive(Debug, Clone, PartialEq)]
pub struct Pending {
    pub due: i64,
    pub what: Timer,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Timer {
    /// A [`crate::house::automation::Trigger::StateFor`] has held its value long enough.
    /// Identified by trigger index as well as rule, so a rule with two of them arms each
    /// independently.
    StateFor {
        automation: crate::house::automation::AutomationId,
        trigger: usize,
    },
    /// A boolean sensor whose contract says it self-clears, which has not said so itself.
    AutoClear { binding: BindingId },
}

impl Runtime {
    pub fn new(proxies: ProxyRegistry) -> Self {
        // Here as well as in `main`, because the Logs page is fed by the subscriber: without
        // one installed, every line in the controller goes nowhere and the page is empty. A
        // library installing a global subscriber is impolite, but this is not a library — and
        // the alternative was a `junod::log::init()` that every binary, test and embedder had
        // to remember, discovered by a log page that stayed blank. It is idempotent.
        crate::log::init();
        Runtime {
            unloadable: Vec::new(),
            proxies,
            stated: BTreeMap::new(),
            project: Project::default(),
            project_dirty: false,
            scratch_saved: BTreeMap::new(),
            drivers: BTreeMap::new(),
            instances: BTreeMap::new(),
            state: BTreeMap::new(),
            rooms: BTreeMap::new(),
            media: BTreeMap::new(),
            next_media_session: 0,
            last_services: BTreeMap::new(),
            automations: Vec::new(),
            program: crate::house::program::Program::default(),
            topology: crate::house::path::TopologyCache::default(),
            next_automation: 0,
            plugin_dir: std::env::temp_dir().join("juno-plugins"),
            adapter_state_dir: std::env::temp_dir().join("juno-adapter-state"),
            // Bounded: a screen that stops reading must not grow this without limit. 64 is far
            // more than a finger can produce between polls and small enough to be free.
            control: tokio::sync::broadcast::channel(64).0,
            driver_dir: std::path::PathBuf::from("dist"),
            install_id: String::new(),
            refused: BTreeMap::new(),
            next_session: 0,
            outbox: Vec::new(),
            next_poll: BTreeMap::new(),
            wakeups: BTreeMap::new(),
            ramps: Vec::new(),
            ramping: false,
            rebind_at: BTreeMap::new(),
            unreachable_since: BTreeMap::new(),
            poll_misses: BTreeMap::new(),
            last_schedule_minute: None,
            journal: VecDeque::new(),
            notifications: VecDeque::new(),
            next_notification: 0,
            seen_hue_button_reports: std::collections::BTreeSet::new(),
            hue_button_report_order: VecDeque::new(),
            browse: BTreeMap::new(),
            revision: 0,
            revision_listener: None,
            cause: Cause::PERSON,
            by: By::default(),
            timers: Vec::new(),
            scheduled_actions: Vec::new(),
            next_scheduled_action: 0,
            scheduled_tasks: Vec::new(),
            next_scheduled_task: 0,
            last_person_command: 0,
            presence: BTreeMap::new(),
            arrived: None,
            empty_since: None,
            clock: None,
            adapters: crate::driver::Adapters::new(),
            inbox: Arc::new(Mutex::new(std::collections::VecDeque::new())),
            adapter_wake: Arc::new((Mutex::new(false), parking_lot::Condvar::new())),
            pending: BTreeMap::new(),
            offers: BTreeMap::new(),
            node_contracts: BTreeMap::new(),
            group_contracts: BTreeMap::new(),
            testing: None,
            simulation_instances: BTreeMap::new(),
            app_catalog: crate::house::apps::Catalog::bundled(),
        }
    }

    /// Fork the observable house into a request-scoped simulator.
    ///
    /// Driver modules and immutable contracts are cheap `Arc` clones. Mutable project, device,
    /// room, media, rule and scheduler state is copied. Transport queues, adapter processes,
    /// listeners and discovery state deliberately start empty, and Testing Mode is enabled only
    /// on the fork so every command follows the contract simulator path. The live runtime is
    /// never paused or mutated.
    pub(crate) fn fork_for_test(&self) -> Self {
        let mut fork = Runtime::new(self.proxies.clone());
        fork.project = self.project.clone();
        fork.stated = self.stated.clone();
        fork.drivers = self.drivers.clone();
        fork.instances = self.instances.clone();
        fork.state = self.state.clone();
        fork.rooms = self.rooms.clone();
        fork.media = self.media.clone();
        fork.next_media_session = self.next_media_session;
        fork.last_services = self.last_services.clone();
        fork.automations = self.automations.clone();
        fork.program = self.program.clone();
        fork.next_automation = self.next_automation;
        fork.next_session = self.next_session;
        fork.browse = self.browse.clone();
        fork.revision = self.revision;
        fork.timers = self.timers.clone();
        fork.scheduled_actions = self.scheduled_actions.clone();
        fork.next_scheduled_action = self.next_scheduled_action;
        fork.scheduled_tasks = self.scheduled_tasks.clone();
        fork.next_scheduled_task = self.next_scheduled_task;
        fork.last_person_command = self.last_person_command;
        fork.presence = self.presence.clone();
        fork.arrived = self.arrived;
        fork.empty_since = self.empty_since;
        fork.last_schedule_minute = self.last_schedule_minute;
        fork.node_contracts = self.node_contracts.clone();
        fork.group_contracts = self.group_contracts.clone();
        fork.app_catalog = self.app_catalog.clone();
        fork.set_testing_mode(true);
        fork
    }

    /// Which apps are the same service across boxes, and how each platform launches one.
    pub fn app_catalog(&self) -> &crate::house::apps::Catalog {
        &self.app_catalog
    }

    /// Take a freshly fetched catalog. Refused if it is empty, because an empty one would
    /// un-merge every room's app list — a controller keeps the copy it has instead.
    pub fn set_app_catalog(&mut self, catalog: crate::house::apps::Catalog) {
        if catalog.is_empty() {
            return;
        }
        self.app_catalog = catalog;
    }

    /// True when commands and reports are isolated from physical drivers and bridges.
    pub fn testing_mode(&self) -> bool {
        self.testing.is_some()
    }

    /// Enter or leave temporary whole-house simulation.
    ///
    /// Entering snapshots observable state, stops adapter processes, drops queued wire work and
    /// starts simulated bindings from the current readings. Leaving restores the snapshot and
    /// lets normal adapter supervision reconnect on its next tick.
    pub fn set_testing_mode(&mut self, enabled: bool) {
        if enabled == self.testing_mode() {
            return;
        }
        let mut rebind_physical_devices = false;
        self.outbox.clear();
        self.inbox.lock().clear();
        self.simulation_instances.clear();
        if enabled {
            self.adapters.stop_all();
            self.testing = Some(TestingSnapshot {
                state: self.state.clone(),
                rooms: self.rooms.clone(),
                browse: self.browse.clone(),
                next_poll: std::mem::take(&mut self.next_poll),
                timers: self.timers.clone(),
                scheduled_actions: self.scheduled_actions.clone(),
                next_scheduled_action: self.next_scheduled_action,
                scheduled_tasks: self.scheduled_tasks.clone(),
                next_scheduled_task: self.next_scheduled_task,
                presence: self.presence.clone(),
                arrived: self.arrived,
                empty_since: self.empty_since,
                last_schedule_minute: self.last_schedule_minute,
                automation_runs: self
                    .automations
                    .iter()
                    .map(|automation| {
                        (
                            automation.id,
                            (automation.runs, automation.last_run.clone()),
                        )
                    })
                    .collect(),
            });
            self.record_log(
                None,
                "info",
                "testing mode enabled — physical I/O disconnected",
            );
        } else if let Some(snapshot) = self.testing.take() {
            self.state = snapshot.state;
            self.rooms = snapshot.rooms;
            self.browse = snapshot.browse;
            self.next_poll = snapshot.next_poll;
            self.timers = snapshot.timers;
            self.scheduled_actions = snapshot.scheduled_actions;
            self.next_scheduled_action = snapshot.next_scheduled_action;
            self.scheduled_tasks = snapshot.scheduled_tasks;
            self.next_scheduled_task = snapshot.next_scheduled_task;
            self.presence = snapshot.presence;
            self.arrived = snapshot.arrived;
            self.empty_since = snapshot.empty_since;
            self.last_schedule_minute = snapshot.last_schedule_minute;
            for automation in &mut self.automations {
                if let Some((runs, last_run)) = snapshot.automation_runs.get(&automation.id) {
                    automation.runs = *runs;
                    automation.last_run = last_run.clone();
                } else {
                    automation.runs = 0;
                    automation.last_run = None;
                }
            }
            self.record_log(None, "info", "testing mode disabled — real state restored");
            // Entering Testing Mode closes every held physical connection. Stream-owning
            // drivers (Hue in particular) only ask Core to open that connection from
            // `on_bind`; an empty replacement `Io` has no dropped-stream descriptor it can
            // reconnect from. Re-run the ordinary startup hook now so the request is queued
            // and the API's post-route settle opens it against the fresh transport.
            rebind_physical_devices = true;
        }
        if rebind_physical_devices {
            // One unavailable child must not prevent later bridges from reconnecting. This is
            // deliberately per-device rather than `bind_all`, whose fail-fast result is useful
            // during startup diagnostics but is the wrong bargain for recovering a live house.
            let devices = self
                .project
                .devices
                .iter()
                .map(|device| device.id)
                .collect::<Vec<_>>();
            for device in devices {
                if let Err(error) = self.bind_device(device) {
                    self.record_log(
                        Some(device),
                        "warn",
                        format!("device did not restart after testing mode: {error}"),
                    );
                }
            }
        }
        self.touched();
    }

    /// State written to disk while Testing Mode is active must remain the real snapshot.
    pub(crate) fn durable_state(&self) -> &BTreeMap<BindingId, Args> {
        self.testing
            .as_ref()
            .map_or(&self.state, |saved| &saved.state)
    }

    /// Preserve edits to rules made during a test, but never persist their simulated run count.
    pub(crate) fn durable_automations(&self) -> Vec<crate::house::automation::Automation> {
        let mut automations = self.automations.clone();
        if let Some(saved) = &self.testing {
            for automation in &mut automations {
                if let Some((runs, last_run)) = saved.automation_runs.get(&automation.id) {
                    automation.runs = *runs;
                    automation.last_run = last_run.clone();
                } else {
                    automation.runs = 0;
                    automation.last_run = None;
                }
            }
        }
        automations
    }

    /// Testing Mode may create and fire delayed actions while reviewing an AI scenario. Save the
    /// real queue that was snapshotted on entry, never the simulated queue visible to that test.
    pub(crate) fn durable_scheduled_actions(
        &self,
    ) -> &[crate::house::automation::ScheduledActions] {
        self.testing
            .as_ref()
            .map_or(&self.scheduled_actions, |saved| &saved.scheduled_actions)
    }

    pub(crate) fn durable_scheduled_tasks(&self) -> &[crate::house::scheduled::ScheduledTask] {
        self.testing
            .as_ref()
            .map_or(&self.scheduled_tasks, |saved| &saved.scheduled_tasks)
    }

    // -- who is about ------------------------------------------------------------------------
    //
    // Derived from the same occupancy sensors the automation engine already watches, so a house
    // that can light a hall can also tell whether anybody is in it. Read by
    // [`crate::house::moment`].

    /// When somebody last asked the house for something.
    pub(crate) fn last_person_command_at(&self) -> i64 {
        self.last_person_command
    }

    /// A signal that an adapter reader has received a pushed frame.
    ///
    /// The API owns the thread that waits on it. Returning the signal, rather than an adapter
    /// callback that takes `Runtime`, preserves the lock rule: reader threads only park owned
    /// frames and wake a waiter, then the waiter acquires the runtime lock to apply them.
    pub(crate) fn adapter_waker(&self) -> Arc<(Mutex<bool>, parking_lot::Condvar)> {
        Arc::clone(&self.adapter_wake)
    }

    /// When the house last went from empty to occupied after a real absence, if it has.
    pub(crate) fn arrived_at(&self) -> Option<i64> {
        self.arrived
    }

    /// A room somebody is currently in, preferring the one they have been in longest — which is
    /// where they have settled rather than the corridor they last crossed.
    pub(crate) fn occupied_room(&self) -> Option<crate::house::project::RoomId> {
        self.presence
            .iter()
            .min_by_key(|(_, since)| **since)
            .map(|(room, _)| *room)
    }

    /// Since when somebody has been in a room.
    pub(crate) fn present_since(&self, room: crate::house::project::RoomId) -> Option<i64> {
        self.presence.get(&room).copied()
    }

    /// Whether anything in a room is playing — a television on, a player mid-stream.
    ///
    /// The check that stops the assistant talking over a film. Read from the *resolved* state, so
    /// it is true for whatever kind of box the room happens to contain.
    pub(crate) fn room_is_playing(&self, room: crate::house::project::RoomId) -> bool {
        let Some(r) = self.project.room(room) else {
            return false;
        };
        r.bindings.iter().any(|b| {
            let Some(binding) = self.project.binding(*b) else {
                return false;
            };
            if !matches!(binding.proxy_type.as_str(), "tv" | "media_player") {
                return false;
            }
            let state = self.state.get(b);
            let truthy = |key: &str| {
                state
                    .and_then(|s| s.get(key))
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
            };
            truthy("on") || truthy("playing")
        })
    }

    /// Update who is about, from state changes that have just happened.
    ///
    /// Called from the same place the automation engine arms its timers, because it is the same
    /// question asked differently: the engine wants to know that a sensor changed, and this wants
    /// to know what that means about the house.
    pub(crate) fn track_presence(&mut self, events: &[Event]) {
        let now = self.now();
        for event in events {
            let Event::State {
                binding,
                key,
                value,
            } = event
            else {
                continue;
            };
            if key != "detected" {
                continue;
            }
            // Only sensors that report *people*. A door contact or a water leak says nothing
            // about whether anybody is home.
            let is_presence = self.contract_of(*binding).is_some_and(|c| {
                matches!(
                    c.cap("kind").as_str().unwrap_or_default(),
                    "motion" | "occupancy"
                )
            });
            if !is_presence {
                continue;
            }
            let Some(room) = self.project.room_of(*binding) else {
                continue;
            };

            if value == &Value::Bool(true) {
                // Somebody is here. If the house had been empty a while, this is an arrival —
                // the "just got home" signal, and the best moment to say anything.
                if let Some(empty_since) = self.empty_since
                    && now - empty_since >= crate::house::moment::ABSENCE_SECONDS
                {
                    self.arrived = Some(now);
                }
                self.empty_since = None;
                self.presence.entry(room).or_insert(now);
            } else {
                self.presence.remove(&room);
                if self.presence.is_empty() && self.empty_since.is_none() {
                    self.empty_since = Some(now);
                }
            }
        }
    }

    /// Local minutes since midnight, for the hour-of-day checks.
    pub(crate) fn local_minute_of(&self, unix: i64) -> u32 {
        crate::house::clock::minute_of_day(unix)
    }

    /// What time it is, as far as everything reacting to this tick is concerned.
    pub(crate) fn now(&self) -> i64 {
        self.clock
            .unwrap_or_else(crate::house::automation::unix_now)
    }

    /// Run `f` with the clock pinned, so a chain of timers all measures from one instant.
    pub(crate) fn at_time<T>(&mut self, now: i64, f: impl FnOnce(&mut Self) -> T) -> T {
        let previous = self.clock.replace(now);
        let out = f(self);
        self.clock = previous;
        out
    }

    /// The same, for a test that needs to lay down a history — somebody arriving an hour ago,
    /// a room that went quiet at six.
    ///
    /// Public because it is the only way to write those tests against the real code paths rather
    /// than against a mock of them, and a mock of "when did somebody come home" would be testing
    /// the mock.
    pub fn at_time_for_test<T>(&mut self, now: i64, f: impl FnOnce(&mut Self) -> T) -> T {
        self.at_time(now, f)
    }

    /// Run `f` with everything it causes attributed to `cause`.
    ///
    /// Nested calls inherit, which is the whole point: an automation's `room_command` fans out
    /// to a dozen device commands through code that has never heard of automations, and every
    /// one of them has to land in history as the rule's doing rather than a person's.
    /// Run `f` attributed to a cause that arrived with a command rather than being chosen
    /// here. `as_person` and `as_rule` are the ordinary doors; this one exists because a
    /// replayed command carries its own cause, and inventing a fresh one would rewrite whose
    /// doing it was — which is exactly the distinction the miner reads history for.
    pub fn as_caused_by<T>(&mut self, cause: Cause, f: impl FnOnce(&mut Self) -> T) -> T {
        self.attributed(cause, f)
    }

    /// Everything a person could observe about the house, as one value.
    ///
    /// For comparing one house with another — a replica against what it replayed. Only state
    /// is included, not the machinery: two controllers agreeing means agreeing about whether a
    /// light is on, not about how many sessions they have handed out.
    pub fn observable(&self) -> serde_json::Value {
        serde_json::json!({
            "bindings": self.state.iter().collect::<std::collections::BTreeMap<_, _>>(),
            "rooms": self.rooms.iter().collect::<std::collections::BTreeMap<_, _>>(),
        })
    }

    fn attributed<T>(&mut self, cause: Cause, f: impl FnOnce(&mut Self) -> T) -> T {
        let previous = std::mem::replace(&mut self.cause, cause);
        let out = f(self);
        self.cause = previous;
        out
    }

    /// Note a state change for history, with whatever caused it.
    fn journal_state(&mut self, binding: BindingId, key: &str, value: &Value) {
        if self.testing_mode() {
            let device = self.project.binding(binding).map(|item| item.device);
            crate::log::state(device, &format!("test: {key} → {value}"));
            self.bump_revision();
            return;
        }
        // A person doing something is also the signal that they are busy — noted here because
        // this is the one place every state change already passes through with its cause.
        if self.cause.is_person() {
            self.last_person_command = self.now();
        }
        // Adapter heartbeats move constantly and have their own fields in the device status;
        // putting each one in the human log would bury the actual motion, light, and warning
        // entries within seconds. Keep all other state transitions visible in real time.
        if !matches!(key, "last_report_at" | "last_contact_at" | "last_check_at") {
            let device = self.project.binding(binding).map(|item| item.device);
            crate::log::state(device, &format!("{key} → {value}"));
        }
        self.bump_revision();
        if self.journal.len() >= MAX_JOURNAL {
            self.journal.pop_front();
        }
        self.journal.push_back(Journalled::State {
            binding,
            key: key.to_string(),
            value: value.clone(),
            cause: self.cause,
            by: self.by.clone(),
        });
    }

    /// Keep what a room resolved to. See [`Journalled::RoomState`].
    ///
    /// Only worth a row when it moved: a room told to watch what it is already watching is not a
    /// second thing happening, and writing it anyway would fill the history with the same answer
    /// every time somebody pressed a button that changed nothing.
    pub(crate) fn journal_room_state(
        &mut self,
        room: crate::house::project::RoomId,
        key: &str,
        value: &Value,
    ) {
        if self.testing_mode() {
            return;
        }
        if self.room_state(room).get(key) == Some(value) {
            return;
        }
        if self.journal.len() >= MAX_JOURNAL {
            self.journal.pop_front();
        }
        self.journal.push_back(Journalled::RoomState {
            room,
            key: key.to_string(),
            value: value.clone(),
            cause: self.cause,
            by: self.by.clone(),
        });
    }

    /// The room a device being adopted says it lives in, matched or created.
    ///
    /// Shared by the two adoption paths — an adapter's [`crate::driver::Node`] and a setup flow's
    /// [`crate::driver::host::Candidate`] — because a suggestion arriving through one door should
    /// not mean something different from the same suggestion arriving through the other.
    ///
    /// Matched *exactly*, never fuzzily. A driver is not a person typing "kitchn" and hoping; it
    /// is repeating a name somebody already filed the device under. Fuzzy matching here would
    /// quietly merge a real "Study" into an existing "Studio", and the house would be wrong in a
    /// way nobody would think to look for. A name that matches nothing is a room that does not
    /// exist yet, and gets made.
    ///
    /// Called once per device, deliberately. Resolving a batch up front against a snapshot would
    /// see forty bulbs all naming "Kitchen", find no Kitchen forty times, and make forty of them.
    pub(crate) fn room_named(
        &mut self,
        named: &str,
        fallback: Option<crate::house::project::RoomId>,
    ) -> Option<crate::house::project::RoomId> {
        let named = named.trim();
        if named.is_empty() {
            return fallback;
        }
        Some(
            match crate::api::ai::resolve_room_exactly(&self.project, named) {
                Ok(existing) => existing,
                Err(_) => {
                    let key = named.to_lowercase().replace(' ', "_");
                    self.project.add_room(&key, named)
                }
            },
        )
    }

    /// Note an event that leaves no state behind, so it is not lost.
    ///
    /// Bumps the revision like a state change does, and for the same reason: something happened
    /// in the house and every screen watching it should re-read. A press that ticked nothing was
    /// invisible to the dashboard even while it was busy firing rules.
    fn journal_notification(&mut self, binding: BindingId, name: &str, args: &Args) {
        if self.testing_mode() {
            let device = self.project.binding(binding).map(|item| item.device);
            let detail = serde_json::to_string(args).unwrap_or_else(|_| "{}".into());
            crate::log::state(device, &format!("test event `{name}` {detail}"));
            self.bump_revision();
            return;
        }
        if self.cause.is_person() {
            self.last_person_command = self.now();
        }
        let device = self.project.binding(binding).map(|item| item.device);
        let detail = serde_json::to_string(args).unwrap_or_else(|_| "{}".into());
        crate::log::state(device, &format!("event `{name}` {detail}"));
        self.bump_revision();
        if self.journal.len() >= MAX_JOURNAL {
            self.journal.pop_front();
        }
        self.journal.push_back(Journalled::Notification {
            binding,
            name: name.to_string(),
            args: args.clone(),
            cause: self.cause,
            by: self.by.clone(),
        });
    }

    /// Run `f` as the doing of a person at a particular surface.
    ///
    /// The default is `Surface::Unknown`, which is honest for a caller that has not said. The API
    /// layer sets it from how the request arrived.
    pub fn as_person<T>(&mut self, surface: Surface, f: impl FnOnce(&mut Self) -> T) -> T {
        self.attributed(Cause::Person(surface), f)
    }

    /// Run `f` as the doing of somebody in particular, holding something in particular.
    ///
    /// Deliberately separate from [`Runtime::attributed`] rather than folded into `Cause`: the
    /// cause is set and reset many times inside one request — a room command issues a device
    /// command per light, each with its own `Issued` — while who is behind all of that is a fact
    /// about the request and is set once around the outside. Two lifetimes, two fields.
    ///
    /// Restores the previous attribution for the same reason `attributed` restores the cause:
    /// these nest, and a nested call that reset it to nobody on the way out would leave the
    /// second half of a fan-out unsigned while the first half carried a name.
    pub fn attributed_to<T>(&mut self, by: By, f: impl FnOnce(&mut Self) -> T) -> T {
        let previous = std::mem::replace(&mut self.by, by);
        let out = f(self);
        self.by = previous;
        out
    }

    /// Run `f` as the doing of a rule, so everything it causes is attributed to that rule.
    pub(crate) fn as_rule<T>(
        &mut self,
        id: crate::house::automation::AutomationId,
        f: impl FnOnce(&mut Self) -> T,
    ) -> T {
        self.attributed(Cause::Automation(id), f)
    }

    /// Note that a rule ran.
    pub(crate) fn journal_fired(
        &mut self,
        automation: crate::house::automation::AutomationId,
        name: &str,
    ) {
        self.bump_revision();
        if self.testing_mode() {
            return;
        }
        if self.journal.len() >= MAX_JOURNAL {
            self.journal.pop_front();
        }
        self.journal.push_back(Journalled::Fired {
            automation,
            name: name.to_string(),
        });
    }

    /// Keep an automation action failure beside its firing in the durable journal. It does not
    /// bump the revision a second time — `journal_fired` already made the execution observable —
    /// but the detailed failure must survive beyond stderr for the audit trail to be useful.
    pub(crate) fn journal_automation_failed(
        &mut self,
        automation: crate::house::automation::AutomationId,
        name: &str,
        problems: &[String],
    ) {
        if self.testing_mode() {
            return;
        }
        if self.journal.len() >= MAX_JOURNAL {
            self.journal.pop_front();
        }
        self.journal.push_back(Journalled::Failed {
            automation,
            name: name.to_string(),
            problems: problems.to_vec(),
        });
    }

    /// Take everything waiting for `history.db`. Called by whoever holds the store.
    pub fn take_journal(&mut self) -> Vec<Journalled> {
        self.journal.drain(..).collect()
    }

    /// Write a state value on a binding's behalf, as though the device had reported it.
    ///
    /// For the one thing core knows that a device has not said: a sensor whose contract
    /// declares it self-clears, and which has gone quiet. Attributed to the device, because
    /// this stands in for a reading rather than for anybody's request.
    pub(crate) fn force_state(
        &mut self,
        binding: BindingId,
        key: &str,
        value: Value,
    ) -> Vec<Event> {
        let mut events = Vec::new();
        self.attributed(Cause::Device, |rt| {
            let entry = rt.state.entry(binding).or_default();
            if entry.get(key) == Some(&value) {
                return;
            }
            entry.insert(key.to_string(), value.clone());
            rt.journal_state(binding, key, &value);
            events.push(Event::State {
                binding,
                key: key.to_string(),
                value,
            });
            rt.derive_state(binding, key, &mut events);
        });
        events
    }

    pub fn journal_len(&self) -> usize {
        self.journal.len()
    }

    /// Which rules are counting down, and how many seconds each has left.
    ///
    /// A rule that is mid-wait is neither idle nor firing, and until this was visible the editor
    /// could only show the two. "Hall light off when empty — 4 minutes left" is the difference
    /// between a rule somebody trusts and a rule they suspect of doing nothing.
    pub fn waiting(&self) -> Vec<(crate::house::automation::AutomationId, i64)> {
        let now = crate::house::automation::unix_now();
        self.timers
            .iter()
            .filter_map(|p| match p.what {
                Timer::StateFor { automation, .. } => Some((automation, (p.due - now).max(0))),
                // A sensor clearing itself is core's own bookkeeping, not a rule anybody wrote.
                Timer::AutoClear { .. } => None,
            })
            .collect()
    }

    /// Every timer armed, rules and sensor clears alike. For tests and for `/snapshot`.
    pub fn timers_armed(&self) -> usize {
        self.timers.len()
    }

    /// Write any state key derived from the one that just changed.
    ///
    /// A light is *on* when its level is above zero. That is declared in `proxies/light.toml`
    /// as `truthy_of = "level"` rather than decided here, so the contract stays data and a
    /// tile, a rule, and the miner cannot each arrive at a different idea of what "on" means
    /// for a dimmer. Derivation is one level deep on purpose — a derived key that derives
    /// another is a contract nobody can read.
    /// Remember that a driver stated this key itself, rather than core having worked it out.
    ///
    /// Not persisted. A restart forgets, and the first report from the driver says it again —
    /// until then the fallback applies, which is the same answer core would have given anyway.
    fn mark_stated(&mut self, binding: BindingId, key: &str) {
        self.stated
            .entry(binding)
            .or_default()
            .insert(key.to_string());
    }

    fn derive_state(&mut self, binding: BindingId, from: &str, events: &mut Vec<Event>) {
        let derived: Vec<(String, Value)> = {
            let Some(contract) = self.contract_of(binding) else {
                return;
            };
            let Some(proxy) = self.proxies.get(&contract.proxy_type) else {
                return;
            };
            let Some(source) = self.state.get(&binding).and_then(|s| s.get(from)) else {
                return;
            };
            let truthy = Value::Bool(match source {
                Value::Bool(b) => *b,
                Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
                Value::String(s) => !s.is_empty(),
                Value::Null => false,
                _ => true,
            });
            let source_text = source.as_str().unwrap_or_default().to_string();
            proxy
                .state
                .iter()
                .filter_map(|(key, field)| {
                    if field.truthy_of.as_deref() == Some(from) {
                        return Some((key.clone(), truthy.clone()));
                    }
                    // "One of these values" — for the booleans where truthiness is the wrong
                    // question. `condition = "clear"` is truthy and is not rain.
                    let one_of = field.one_of.as_ref()?;
                    if one_of.key != from {
                        return None;
                    }
                    Some((
                        key.clone(),
                        Value::Bool(one_of.values.iter().any(|v| *v == source_text)),
                    ))
                })
                .collect()
        };

        for (key, value) in derived {
            // The driver said this one itself, so core has nothing to work out. A Hue bulb
            // reports `power_changed` and keeps its brightness while off; deriving `on` from
            // that level would turn the light back on every time somebody switched it off.
            if self
                .stated
                .get(&binding)
                .is_some_and(|keys| keys.contains(&key))
            {
                continue;
            }
            let entry = self.state.entry(binding).or_default();
            if entry.get(&key) == Some(&value) {
                continue;
            }
            entry.insert(key.clone(), value.clone());
            self.journal_state(binding, &key, &value);
            events.push(Event::State {
                binding,
                key,
                value,
            });
        }
    }

    /// Load a driver once. Idempotent: installing a second device with the same driver reuses
    /// the module rather than loading a second copy.
    pub fn load_driver(
        &mut self,
        manifest: Manifest,
        module: Arc<dyn DriverModule>,
    ) -> Result<Vec<String>, Vec<String>> {
        let errs = manifest.validate(&self.proxies);
        if !errs.is_empty() {
            return Err(errs);
        }
        self.load_driver_from(manifest, module, "built-in", None)
    }

    /// Load a driver, recording where it came from.
    pub fn load_driver_from(
        &mut self,
        manifest: Manifest,
        module: Arc<dyn DriverModule>,
        origin: &str,
        readme: Option<String>,
    ) -> Result<Vec<String>, Vec<String>> {
        self.load_driver_sourced(manifest, module, origin, readme, None)
    }

    /// As [`Self::load_driver_from`], remembering which package it came from.
    pub fn load_driver_sourced(
        &mut self,
        manifest: Manifest,
        module: Arc<dyn DriverModule>,
        origin: &str,
        readme: Option<String>,
        source: Option<std::path::PathBuf>,
    ) -> Result<Vec<String>, Vec<String>> {
        let errs = manifest.validate(&self.proxies);
        if !errs.is_empty() {
            return Err(errs);
        }
        let contracts = manifest.resolve_all(&self.proxies)?;
        let warnings = module.unsupported();
        // What this driver's own output is worth, and whether it may be changed at all. Here
        // rather than at install: a driver that was already installed is loaded on every start
        // and would otherwise be adjustable only in the session it arrived in.
        crate::log::declare(
            &manifest.driver.id,
            manifest
                .driver
                .log_level
                .and_then(|level| crate::log::parse(level.as_str())),
        );
        self.drivers.insert(
            manifest.driver.id.clone(),
            LoadedDriver {
                manifest,
                module,
                contracts,
                origin: origin.to_string(),
                readme,
                source: source.clone(),
            },
        );
        Ok(warnings)
    }

    /// Install a `.junodrv`: validate it, load its code, and add it to the available list.
    ///
    /// The manifest is checked against the proxy contracts *before* any driver code runs, so
    /// a bad package is refused without ever executing.
    pub fn install_package(
        &mut self,
        path: &std::path::Path,
        origin: &str,
    ) -> anyhow::Result<String> {
        let pkg = crate::driver::Package::open(path, &self.proxies)?;
        let id = pkg.manifest.driver.id.clone();

        // A native plugin has to exist on disk to be loaded, so keep the extracted copy
        // somewhere stable rather than a temp file that vanishes under us.
        let dir = self.plugin_dir.join(&id);

        use crate::driver::manifest::Runtime;

        // Every driver in the package, lead first.
        let mut all = vec![pkg.manifest];
        all.extend(pkg.extra);

        // An adapter's code is not here — it runs in a child process that
        // `crate::driver::adapter::Adapters` spawns and supervises. So the package is written
        // out whole rather than read into memory: the `exec` in its `[adapter]` table is
        // resolved against this tree, and the process is started later, by
        // `Runtime::tick_adapters`, once somebody adopts a coordinator for it.
        //
        // Once for the package, not once per driver: they share the tree, and unpacking
        // replaces the destination, so doing it per driver would delete the previous one's
        // files out from under it.
        // An extension's tree is unpacked the same way: its code is run by an adapter, out of
        // `<plugins>/<id>`, and is not on disk otherwise.
        if all
            .iter()
            .any(|m| matches!(m.driver.runtime, Runtime::Adapter | Runtime::Extension))
        {
            // Stop what is running out of this tree before replacing it.
            //
            // Unpacking moves the old directory aside and deletes it, and a child process does
            // not notice its own working directory going: it carries on holding the radio,
            // out of a tree that no longer exists, answering to nobody. Updating a driver
            // therefore left one behind every time, and they were found afterwards at 100% of
            // a CPU each. `stop` is a no-op for an adapter that is not running.
            for manifest in &all {
                self.adapters.stop(&manifest.driver.id);
            }
            crate::driver::Package::unpack(path, &dir)?;
        }

        // Declarative decoders the package brought with it, collected where the adapter that
        // needs them will look. A driver owns the description of its own device's frames — see
        // `Package::build` — but the process that applies it is somebody else's, so the two are
        // introduced here rather than by either of them knowing about the other.
        // Best effort: a package whose decoders could not be written is still a working driver
        // for everything that does not need one, and failing the whole install over a data file
        // would be the wrong trade.
        let brought_decoders = self.collect_decoders(path).unwrap_or(false);
        // Noted before the manifests are consumed below.
        let adapters: Vec<String> = all
            .iter()
            .filter(|m| m.driver.runtime == Runtime::Adapter)
            .map(|m| m.driver.id.clone())
            .collect();

        // Each driver is built from the runtime *its own* manifest declares, against the
        // payload `Package::read` resolved for it.
        //
        // This used to read the lead's runtime once and apply it to everything in the package,
        // which was fine while a package was always one runtime and wrong the moment it was not.
        // One product is often reachable two ways — an Apple TV over its Companion link is a
        // plugin, the same television over an IR emitter is a `commands.toml` and no code at all
        // — and those want to be one catalog entry. The other half of the point is what does
        // *not* happen: a house that only ever adopts the IR driver never maps a shared library
        // full of pairing crypto it will never call.
        for manifest in all {
            let this = manifest.driver.id.clone();
            let (payload_name, payload) = pkg.payloads.get(&this).cloned().unwrap_or_default();

            let handle: Arc<dyn DriverModule> = match manifest.driver.runtime {
                Runtime::Declarative => {
                    let spec = String::from_utf8_lossy(&payload).to_string();
                    let primary = manifest.primary_proxy().unwrap_or(1);
                    Arc::new(
                        crate::driver::Declarative::parse(&spec, primary)
                            .map_err(|e| anyhow::anyhow!("{this}: commands.toml: {e}"))?,
                    )
                }
                // A handle each onto the same library, so the payload is told which driver it
                // is answering as. The library itself is mapped once — `Plugin::from_bytes`
                // is content-addressed and the file is already there for the second caller.
                Runtime::Native => Arc::new(
                    crate::driver::Plugin::from_bytes(&payload, &payload_name, &dir)?
                        .for_driver(&this),
                ),
                // The same arrangement as a native plugin — a handle each onto one loaded
                // module — with the module in a sandbox. Compiled once and cached as machine
                // code beside the package, so the second start is a mapping rather than a
                // compile; `driver::wasm` says why that matters on a small controller.
                Runtime::Wasm => Arc::new(
                    crate::driver::WasmDriver::from_bytes(&payload, &payload_name, &dir)?
                        .for_driver(&this),
                ),
                // Nothing to run, and that is the whole shape of it. A mesh device's frames
                // arrive already decoded — the coordinator hands core a cluster and a payload,
                // and the package's `zigbee/<id>.json` says what that means — so there is no
                // module to call and no socket to open. The driver exists to carry a contract
                // and a table, which is what a `remote` on a radio actually is.
                Runtime::Zigbee => Arc::new(crate::driver::Inert),
                // Nothing for core to run either: an adapter runs it (a core-pulzr converter),
                // and finds it through the decoders collected above. Loaded as a driver all the
                // same, so the package shows as installed and can be updated and removed.
                Runtime::Extension => Arc::new(crate::driver::Inert),
                // Every driver in an adapter package addresses the same process; which one a
                // frame is for is carried by `coord`, not by having a module each.
                Runtime::Adapter => Arc::new(crate::driver::RemoteModule::new(
                    this.clone(),
                    self.adapters.handles(),
                    Arc::clone(&self.adapters.node_of),
                )),
                // Named in the manifest format, but nothing here runs them yet. Saying so is
                // the point: the catch-all this replaces handed a `.py` to the native plugin
                // loader, which failed as "not a valid library" — a message about the wrong
                // thing entirely.
                other => anyhow::bail!(
                    "{this} declares runtime `{other:?}`, which this controller cannot run yet"
                ),
            };
            self.load_driver_sourced(
                manifest,
                handle,
                origin,
                pkg.readme.clone(),
                pkg.source.clone(),
            )
            .map_err(|e| anyhow::anyhow!("{this}: {}", e.join("; ")))?;
        }
        // The device this package describes may already be sitting on a mesh, unrecognized,
        // because it joined before its driver existed. Now that the description is installed,
        // ask whoever holds it to look again.
        if brought_decoders {
            self.refresh_adapter_decoders();
        }
        // An adapter is a system, and a system is a device — see `adapter_device`. Made here so
        // it is there to be configured before anybody has a radio to adopt under it.
        for driver_id in adapters {
            let _ = self.ensure_adapter_device(&driver_id);
        }
        Ok(id)
    }

    /// Where extracted plugin payloads live. Set before installing packages.
    /// Where the commit a driver was built from is kept.
    ///
    /// Beside the unpacked driver rather than in the project or the store, because it is a fact
    /// about the *files on disk* — it has to be as replaceable as they are, and it has to
    /// survive a restart without the project having to know anything about builds.
    fn commit_marker(&self, driver_id: &str) -> std::path::PathBuf {
        self.plugin_dir.join(driver_id).join(".commit")
    }

    /// Record which commit an installed driver came from. Best effort: a house whose plugin
    /// directory is read-only still runs, it just cannot answer "is this current".
    pub fn note_commit(&self, driver_id: &str, commit: &str) {
        if commit.trim().is_empty() {
            return;
        }
        let path = self.commit_marker(driver_id);
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, commit.trim());
    }

    /// The commit an installed driver came from, if it is known.
    pub fn commit_of(&self, driver_id: &str) -> String {
        std::fs::read_to_string(self.commit_marker(driver_id))
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    }

    /// Where a driver held back by hand records the version it is held at.
    ///
    /// Beside `.commit` and for the same reason: it is a fact about the files on disk, and it
    /// has to be as replaceable as they are. A pin is what a rollback leaves behind — without
    /// one, going back to the build that worked lasts until the next restart, which walks the
    /// house straight back onto the build it was rolled back from.
    fn pin_marker(&self, driver_id: &str) -> std::path::PathBuf {
        self.plugin_dir.join(driver_id).join(".pin")
    }

    /// Hold a driver at a version, or let it follow the catalog again when `version` is empty.
    pub fn set_pin(&self, driver_id: &str, version: &str) {
        let path = self.pin_marker(driver_id);
        if version.trim().is_empty() {
            let _ = std::fs::remove_file(path);
            return;
        }
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, version.trim());
    }

    /// The version this driver is held at, or empty when it follows the catalog.
    pub fn pin_of(&self, driver_id: &str) -> String {
        std::fs::read_to_string(self.pin_marker(driver_id))
            .map(|s| s.trim().to_string())
            .unwrap_or_default()
    }

    /// Make a combo port present a different contract.
    ///
    /// One physical jack, two things it can be — an IR emitter or a serial lead, decided by
    /// what somebody plugged into it. The driver declares the closed set; this picks from it.
    ///
    /// Refused while the port is wired, rather than cutting the cable on the installer's
    /// behalf. Both are destructive and only one is visible: a link silently dropped is a room
    /// whose television stops responding for no reason anybody can see, while a refusal that
    /// names what to unplug is a sentence somebody can act on.
    pub fn set_binding_type(&mut self, binding: BindingId, want: &str) -> Result<(), String> {
        let Some(b) = self.project.binding(binding) else {
            return Err(format!("no binding {binding}"));
        };
        let (device, local, was) = (b.device, b.local, b.proxy_type.clone());
        if was == want {
            return Ok(());
        }
        let allowed = self
            .manifest_of(device)
            .is_some_and(|m| m.binding_may_be(local, want));
        if !allowed {
            return Err(format!(
                "this port cannot be a `{want}` — its driver offers only what it declared"
            ));
        }
        if let Some((d, c)) = self.project.followers(binding).first().copied() {
            let name = self
                .project
                .device(d)
                .map(|x| x.name.clone())
                .unwrap_or_else(|| format!("device {d}"));
            let what = self
                .manifest_of(d)
                .and_then(|m| m.control(c))
                .map(|decl| decl.name.clone())
                .unwrap_or_else(|| format!("connection {c}"));
            return Err(format!(
                "unplug {name}'s {what} from this port first — changing what it is would leave \
                 that cable pointing at a contract it cannot speak"
            ));
        }
        if let Some(b) = self.project.binding_mut(binding) {
            b.proxy_type = want.to_string();
        }
        Ok(())
    }

    /// Which of a driver's connections this device is reached over.
    ///
    /// The device's own answer when it has one, and otherwise the only connection there is.
    /// That fallback is exact rather than a guess: a driver declaring one connection has
    /// nothing to choose between, and one declaring several is asked about when it is added —
    /// see `Device::connection`. A driver declaring none has nothing to return.
    pub fn connection_of(
        &self,
        device: DeviceId,
    ) -> Option<&crate::driver::manifest::ControlDecl> {
        let manifest = self.manifest_of(device)?;
        match self.project.device(device).and_then(|d| d.connection) {
            Some(id) => manifest.control.iter().find(|c| c.id == id),
            None => match manifest.control.as_slice() {
                [only] => Some(only),
                _ => None,
            },
        }
    }

    /// Record which connection a device is reached over.
    ///
    /// Refused rather than stored blindly: an id the driver does not declare would leave the
    /// device pointing at nothing, and `connection_of` would fall through to a `None` that
    /// reads identically to "never asked" — a device that quietly stops dialling anything.
    pub fn set_connection(&mut self, device: DeviceId, control: LocalId) -> Result<(), String> {
        let ok = self
            .manifest_of(device)
            .is_some_and(|m| m.control.iter().any(|c| c.id == control));
        if !ok {
            return Err(format!("device {device} has no connection {control}"));
        }
        if let Some(d) = self.project.device_mut(device) {
            d.connection = Some(control);
        }
        Ok(())
    }

    pub fn driver_dir(&self) -> std::path::PathBuf {
        self.driver_dir.clone()
    }

    /// See [`Self::install_id`]. Set once at start-up, from the store.
    pub fn set_install_id(&mut self, id: String) {
        self.install_id = id;
    }

    /// What this controller calls itself to third-party hardware. Empty if nothing set one.
    pub fn install_id(&self) -> &str {
        &self.install_id
    }

    pub fn set_driver_dir(&mut self, dir: std::path::PathBuf) {
        self.driver_dir = dir;
    }

    pub fn set_plugin_dir(&mut self, dir: std::path::PathBuf) {
        self.plugin_dir = dir;
    }

    /// Where adapters keep what must outlive their package — identities, device databases,
    /// network keys. Set beside the house so it is backed up and restored with it.
    pub fn set_adapter_state_dir(&mut self, dir: std::path::PathBuf) {
        self.adapter_state_dir = dir;
    }

    /// Watch the live control channel — see [`HostCall::Control`].
    pub fn control_stream(&self) -> tokio::sync::broadcast::Receiver<Value> {
        self.control.subscribe()
    }

    /// Every installed driver's decoders, in one directory for the adapters that read them.
    ///
    /// One directory rather than a path per driver because an adapter matches an unknown device
    /// against all of them at once — it is asking "does anybody describe this?", and that question
    /// has no driver in it.
    pub fn decoder_dir(&self) -> std::path::PathBuf {
        self.plugin_dir.join(".decoders")
    }

    /// Copy a package's decoders into [`Runtime::decoder_dir`].
    ///
    /// Named by driver id so reinstalling a driver replaces its own and touches nobody else's,
    /// and so a decoder left behind by a removed driver is identifiable.
    fn collect_decoders(&self, path: &std::path::Path) -> std::io::Result<bool> {
        let file = std::fs::File::open(path)?;
        let Ok(mut zip) = zip::ZipArchive::new(file) else {
            return Ok(false);
        };
        let mut wrote = false;
        let out = self.decoder_dir();
        for i in 0..zip.len() {
            let mut entry = zip.by_index(i)?;
            let Some(name) = entry.enclosed_name() else {
                continue;
            };
            let Some(file_name) = name.file_name().map(|n| n.to_string_lossy().to_string()) else {
                continue;
            };
            if !name.starts_with("decoders/") || !file_name.ends_with(".json") {
                continue;
            }
            std::fs::create_dir_all(&out)?;
            let mut bytes = Vec::new();
            std::io::Read::read_to_end(&mut entry, &mut bytes)?;
            std::fs::write(out.join(&file_name), bytes)?;
            wrote = true;
        }
        Ok(wrote)
    }

    /// Ask every running adapter to read its decoders again and re-describe what it holds.
    ///
    /// Installing the driver for a device already sitting on a mesh is the case this exists for:
    /// the device joined, nothing could describe it, and it has been sitting there as "no mapping"
    /// ever since. The decoder that explains it has just arrived, so the adapter is asked to look
    /// again rather than being restarted — a restart would drop the radio link and every device
    /// behind it to deliver one file.
    pub fn refresh_adapter_decoders(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        for (_, device) in self.coordinators() {
            // Not every adapter offers this, and one that does not is not an error — it simply
            // has nothing to re-read.
            let _ = self.action(device, "rediscover", &Args::new(), &mut events);
        }
        events
    }

    /// Packages in the driver directory that would not load, by file name.
    ///
    /// Kept because a failure here is invisible to everything downstream: a package that does
    /// not parse contributes no driver, so every later question — is anything out of date, is
    /// this house complete — is answered over a set it was silently dropped from. See
    /// `api::check_for_updates`, which reported that every installed driver was current on a
    /// controller that had just failed to load both of them.
    pub fn unloadable(&self) -> &[String] {
        &self.unloadable
    }

    /// Install every `.junodrv` in a directory. Returns what loaded and what did not.
    pub fn install_dir(
        &mut self,
        dir: &std::path::Path,
        origin: &str,
    ) -> (Vec<String>, Vec<String>) {
        let (mut loaded, mut failed) = (Vec::new(), Vec::new());
        self.unloadable.clear();
        let Ok(entries) = std::fs::read_dir(dir) else {
            return (loaded, failed);
        };
        // Oldest first, so that when a directory holds several builds of the same driver the
        // newest is loaded last and wins.
        //
        // This was sorted by name, and a name is not a version: `vizio-1.0.0-beta.6` sorts
        // after `beta.11`, so a house that had been updated twice ran the *oldest* build it
        // had ever downloaded. Every symptom of that is a fix apparently not working —
        // a television asking for an address after the change that stopped it doing so, an
        // extra screen after the pairing code, five Hue bulb drivers that had been merged into
        // one. Nothing about it is visible from the UI, which lists what loaded and not what
        // lost.
        //
        // By modification time rather than by parsing the version out of a file name: the
        // file's age is what "which of these did we fetch most recently" actually means, and
        // it does not depend on a naming convention the registry is free to change.
        let mut paths: Vec<_> = entries
            .filter_map(std::result::Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "junodrv"))
            .map(|path| {
                let when = std::fs::metadata(&path)
                    .and_then(|m| m.modified())
                    .unwrap_or(std::time::UNIX_EPOCH);
                (when, path)
            })
            .collect();
        paths.sort();
        let paths: Vec<std::path::PathBuf> = paths.into_iter().map(|(_, path)| path).collect();
        for path in paths {
            // Say so when one package takes over a driver another already provided. It is not
            // an error — it is how an update lands — but a silent one is how somebody spends
            // an evening deciding a fix did not work.
            if let Ok(package) = crate::driver::Package::open(&path, &self.proxies) {
                for id in std::iter::once(&package.manifest)
                    .chain(package.extra.iter())
                    .map(|m| m.driver.id.clone())
                    .filter(|id| self.drivers.contains_key(id))
                    .collect::<Vec<_>>()
                {
                    self.record_log_about(
                        &id,
                        None,
                        "warn",
                        format!(
                            "`{id}` comes from more than one package here — using {}. \
                             Delete the older ones from this directory.",
                            path.file_name().unwrap_or_default().to_string_lossy(),
                        ),
                    );
                }
            }
            match self.install_package(&path, origin) {
                Ok(id) => loaded.push(id),
                Err(e) => {
                    self.unloadable.push(
                        path.file_name().unwrap_or_default().to_string_lossy().to_string(),
                    );
                    failed.push(format!("{}: {e}", path.display()));
                }
            }
        }

        // A driver *directory* — a manifest and a compiled library, not zipped. This is the
        // working copy of a driver being written: `cargo build` and restart, with no pack step
        // and nothing to copy. It is the same validation and the same loader; only the
        // container differs, so a driver that works here works packaged.
        //
        // Marked `sideloaded` whatever the caller said, because that is what it is: a local
        // build nobody has certified, and a controller must never present one as though we
        // vouched for it.
        let Ok(entries) = std::fs::read_dir(dir) else {
            return (loaded, failed);
        };
        // One level down as well: a repo shipping more than one driver keeps each in its own
        // subdirectory and has no manifest of its own, so stopping at the top would silently
        // skip exactly the repos with the most in them.
        let mut dirs = Vec::new();
        for path in entries
            .filter_map(std::result::Result::ok)
            .map(|e| e.path())
        {
            if !path.is_dir() {
                continue;
            }
            if Self::looks_like_a_driver(&path) {
                dirs.push(path);
                continue;
            }
            if let Ok(inner) = std::fs::read_dir(&path) {
                dirs.extend(
                    inner
                        .filter_map(std::result::Result::ok)
                        .map(|e| e.path())
                        .filter(|p| p.is_dir() && Self::looks_like_a_driver(p)),
                );
            }
        }
        dirs.sort();
        for path in dirs {
            match self.install_unpacked(&path) {
                Ok(id) => loaded.push(id),
                Err(e) => {
                    self.unloadable.push(
                        path.file_name().unwrap_or_default().to_string_lossy().to_string(),
                    );
                    failed.push(format!("{}: {e:#}", path.display()));
                }
            }
        }

        (loaded, failed)
    }

    /// A directory holding a manifest and at least one payload.
    fn looks_like_a_driver(dir: &std::path::Path) -> bool {
        dir.join("manifest.toml").is_file() || dir.join("manifests").is_dir()
    }

    /// Install a driver straight from its source directory, without packaging it first.
    ///
    /// Assembled somewhere else, never in the driver's own directory. That directory is
    /// someone's working copy and is often mounted read-only — a dev loop that writes into
    /// your source tree in order to read it back is one that breaks the moment you protect it.
    ///
    /// It packages in memory and hands the result to the ordinary loader, so the shortcut
    /// cannot accept a driver the packaged path would reject.
    pub fn install_unpacked(&mut self, dir: &std::path::Path) -> anyhow::Result<String> {
        self.install_unpacked_as(dir, "sideloaded")
    }

    /// The same, under an origin the caller chooses.
    ///
    /// For a developer's machine, where the stacks that ship inside the container are two
    /// checkouts beside this one — see `run.sh`. Installed as `bundled` they behave exactly as
    /// they do in a house: present at every start, and refused by the Drivers page's Trash
    /// button, which is the behaviour worth having the same in both places.
    pub fn install_unpacked_as(
        &mut self,
        dir: &std::path::Path,
        origin: &str,
    ) -> anyhow::Result<String> {
        use anyhow::Context;

        let out = std::env::temp_dir();

        // An adapter ships a whole tree — its `exec` (e.g. `node src/main.mjs`) with its source and
        // node_modules — not a manifest plus a compiled library. `Package::build` already packs an
        // adapter's tree in place, so build straight from the working copy: there is nothing to
        // build for this machine, and the manifest-only staging below would leave its code behind.
        let is_adapter = std::fs::read_to_string(dir.join("manifest.toml"))
            .unwrap_or_default()
            .contains("runtime = \"adapter\"");

        let (built, staging) = if is_adapter {
            let built = crate::driver::Package::build(dir, &out)
                .with_context(|| format!("packaging adapter {}", dir.display()))?;
            (built, None)
        } else {
            let staging = std::env::temp_dir().join(format!(
                "juno-dev-{}",
                dir.file_name().unwrap_or_default().to_string_lossy()
            ));
            let _ = std::fs::remove_dir_all(&staging);
            std::fs::create_dir_all(staging.join("manifests"))?;

            let mut manifests = 0;
            if dir.join("manifest.toml").is_file() {
                std::fs::copy(dir.join("manifest.toml"), staging.join("manifest.toml"))?;
                manifests += 1;
            }
            if dir.join("README.md").is_file() {
                std::fs::copy(dir.join("README.md"), staging.join("README.md"))?;
            }
            if let Ok(entries) = std::fs::read_dir(dir.join("manifests")) {
                for entry in entries.filter_map(std::result::Result::ok) {
                    let path = entry.path();
                    if path.extension().is_some_and(|x| x == "toml") {
                        std::fs::copy(&path, staging.join("manifests").join(entry.file_name()))?;
                        manifests += 1;
                    }
                }
            }
            if manifests == 0 {
                anyhow::bail!("no manifest.toml and no manifests/*.toml");
            }

            // Whatever cargo last built, under the name this platform looks for. This is the step
            // that makes the loop "cargo build, restart": cargo writes `libjuno_driver_roku.so`
            // and the package format wants `driver-linux-aarch64.so`.
            let payload = crate::driver::package::platform_payload();
            if dir.join(&payload).is_file() {
                std::fs::copy(dir.join(&payload), staging.join(&payload))?;
            } else if let Some(built) = Self::newest_built_library(dir) {
                std::fs::copy(&built, staging.join(&payload))?;
            } else {
                anyhow::bail!(
                    "nothing built for this machine — expected {payload}, or a cdylib in \
                     target/release. Has `cargo build --release` run for this platform?"
                );
            }

            let built = crate::driver::Package::build(&staging, &out)
                .with_context(|| format!("packaging {}", dir.display()))?;
            (built, Some(staging))
        };

        let id = self.install_package(&built, origin);
        let _ = std::fs::remove_file(&built);
        if let Some(staging) = staging {
            let _ = std::fs::remove_dir_all(&staging);
        }

        // `node_modules` is excluded from every package (it is bloat, never payload), but an
        // interpreted adapter cannot start without it. For a sideloaded working copy the deps are
        // already installed beside the source, so link the run dir at them — no network fetch, and
        // it tracks the source as the dev edits it. Re-made each start because the unpack above
        // replaces the run dir.
        #[cfg(unix)]
        if is_adapter {
            if let Ok(installed) = &id {
                let dest = self.plugin_dir.join(installed).join("node_modules");
                let src = dir.join("node_modules");
                if src.is_dir() {
                    if let Ok(src) = src.canonicalize() {
                        // Clear any stale link or leftover first: a broken symlink reads as absent
                        // yet still refuses `symlink` with EEXIST, which left the run dir with no
                        // deps and the adapter crash-looping on a missing import until something
                        // happened to replace it. Unconditional, so the link is correct the instant
                        // install returns — before the adapter is ever spawned.
                        let _ = std::fs::remove_file(&dest);
                        let _ = std::fs::remove_dir_all(&dest);
                        let _ = std::os::unix::fs::symlink(&src, &dest);
                    }
                }
            }
        }
        id
    }

    /// The most recently built cdylib belonging to this driver.
    ///
    /// Looks in the crate's own `target/` and its workspace's, because a driver in a
    /// multi-package repo shares one — and takes the newest, since a stale per-crate target
    /// left from before the workspace existed would otherwise shadow the build that just ran.
    fn newest_built_library(dir: &std::path::Path) -> Option<std::path::PathBuf> {
        let ext = crate::driver::package::platform_payload()
            .rsplit('.')
            .next()?
            .to_string();

        let mut best: Option<(std::time::SystemTime, std::path::PathBuf)> = None;
        for target in [dir.join("target/release"), dir.join("../target/release")] {
            let Ok(entries) = std::fs::read_dir(&target) else {
                continue;
            };
            for entry in entries.filter_map(std::result::Result::ok) {
                let path = entry.path();
                if path.extension().is_some_and(|x| x == ext.as_str())
                    && crate::driver::package::belongs_to(&path, dir)
                {
                    let when = entry
                        .metadata()
                        .and_then(|m| m.modified())
                        .unwrap_or(std::time::UNIX_EPOCH);
                    if best.as_ref().is_none_or(|(b, _)| when > *b) {
                        best = Some((when, path));
                    }
                }
            }
        }
        best.map(|(_, p)| p)
    }

    /// Load the contract-generated simulator catalog available in every project.
    ///
    /// Every proxy is available under Dummy, not just switches and sensors. The same generic
    /// behavior powers persistent copies and whole-house Testing Mode, so a new proxy becomes
    /// simulatable without a second implementation here.
    pub fn load_simulators(&mut self) -> usize {
        self.load_dummy_manifests(crate::driver::dummy::simulator_manifests(&self.proxies))
    }

    /// Compatibility spelling for callers that used to request the full dev-only catalog.
    /// The ordinary simulator set is now already complete.
    pub fn load_dummies(&mut self) -> usize {
        self.load_dummy_manifests(crate::driver::dummy::manifests(&self.proxies))
    }

    fn load_dummy_manifests(&mut self, manifests: Vec<crate::driver::manifest::Manifest>) -> usize {
        let mut loaded = 0;
        for manifest in manifests {
            let Some(contract) = manifest
                .proxy
                .first()
                .and_then(|p| self.proxies.get(&p.ty))
                .cloned()
            else {
                continue;
            };
            let module: Arc<dyn DriverModule> =
                if manifest.driver.id == crate::driver::dummy::DEVICE_DRIVER {
                    Arc::new(crate::driver::dummy::DeviceCopy)
                } else {
                    Arc::new(crate::driver::dummy::Dummy::new(
                        manifest.driver.name.clone(),
                        contract,
                        1,
                    ))
                };
            if self
                .load_driver_from(manifest, module, crate::driver::dummy::ORIGIN, None)
                .is_ok()
            {
                loaded += 1;
            }
        }
        loaded
    }

    /// The settings page a driver ships, if it ships one.
    ///
    /// An adapter package is unpacked whole (see [`Self::install_package`]), so a
    /// `ui/index.html` inside the `.junodrv` is already sitting on disk next to the binary it
    /// belongs to. It is handed back as *text* rather than served as a page: the controller
    /// serves no HTML, and the configurator is what renders a driver's screen.
    ///
    /// The lookup is the guard. `driver_id` arrives from a caller, and joining it into a path
    /// unchecked would be a traversal; refusing anything that is not an installed driver means
    /// the only paths ever built are ones this controller wrote itself.
    pub fn driver_ui(&self, driver_id: &str) -> Option<String> {
        if !self.drivers.contains_key(driver_id) {
            return None;
        }
        std::fs::read_to_string(
            self.plugin_dir
                .join(driver_id)
                .join("ui")
                .join("index.html"),
        )
        .ok()
    }

    /// What one coordinator's adapter last published about itself — see [`crate::driver::Up`]'s
    /// `Detail`. `None` when the adapter has never sent one, which is every adapter but the
    /// ones that ship a screen.
    pub fn adapter_detail(&self, coord: DeviceId) -> Option<Value> {
        let driver_id = self.project.device(coord).map(|d| d.driver_id.clone())?;
        self.adapters.coordinator_detail(&driver_id, coord)
    }

    /// Every user-installable driver this controller can use — the list the configurator adds
    /// devices from.
    ///
    /// Core's group and simulation implementations are registered as drivers because their
    /// bindings need ordinary proxy contracts at runtime. Neither is hardware: groups are made
    /// through the group workflow, and simulation is a mode on a real driver.
    pub fn available_drivers(&self) -> Vec<crate::driver::Available> {
        self.drivers
            .values()
            .filter(|driver| {
                driver.origin != crate::driver::dummy::ORIGIN
                    && driver.manifest.driver.id != crate::group::DRIVER_ID
            })
            .map(|d| crate::driver::Available {
                driver_id: d.manifest.driver.id.clone(),
                name: d.manifest.driver.name.clone(),
                manufacturer: d.manifest.driver.manufacturer.clone(),
                version: d.manifest.driver.version.clone(),
                runtime: format!("{:?}", d.manifest.driver.runtime).to_lowercase(),
                proxies: d.manifest.proxy.iter().map(|p| p.ty.clone()).collect(),
                origin: d.origin.clone(),
                // Shipping inside core is how a driver arrives, not what it is. See
                // `DriverMeta::internal`; absent for every driver that has no opinion.
                internal: d.manifest.driver.internal,
                parent: d.manifest.driver.parent.clone(),
                product: d.manifest.driver.product.clone(),
                // Resolved here rather than passed through, so a driver written before `kind`
                // existed still lands in a group instead of nowhere.
                kind: d.manifest.kind().map(str::to_string),
                variant_of: d.manifest.driver.variant_of.clone(),
                connections: d
                    .manifest
                    .control
                    .iter()
                    .map(|c| crate::driver::Connection {
                        id: c.id,
                        kind: c.kind.as_str().to_string(),
                        name: c.name.clone(),
                        patched: c.kind.is_patched(),
                    })
                    .collect(),
                devices: self
                    .project
                    .devices
                    .iter()
                    .filter(|x| x.driver_id == d.manifest.driver.id)
                    .count(),
                readme: d.readme.clone(),
                commit: self.commit_of(&d.manifest.driver.id),
                pinned: self.pin_of(&d.manifest.driver.id),
                // By file name: it is the same string for every driver in the package, which
                // is all anything needs it for, and it is not a path off this machine.
                package: d
                    .source
                    .as_ref()
                    .and_then(|source| source.file_name())
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_default(),
            })
            .collect()
    }

    /// Whether a loaded driver has declared itself sensibly, and what looks wrong if not.
    ///
    /// Advisory, never a refusal — see [`crate::driver::lint`]. Read at adoption and by the driver
    /// pane, because a light that forgot to say it dims shows up three layers away as a missing
    /// slider, and the installer standing in front of the device is the only person who can fix it.
    pub fn driver_findings(&self, driver_id: &str) -> Vec<crate::driver::lint::Finding> {
        self.drivers
            .get(driver_id)
            .map(|d| crate::driver::lint::check(&d.manifest, &self.proxies))
            .unwrap_or_default()
    }

    /// Everything that goes when `driver_id` goes.
    ///
    /// Two reasons a driver cannot leave on its own, and both are ordinary rather than special
    /// cases for any one vendor.
    ///
    /// **It shares a file.** One `.junodrv` carries a whole product line — a Hue package is a
    /// bridge, a light, a motion sensor and four remotes. Half a file cannot be deleted, so
    /// removing one of them and leaving the rest loaded means the rest come back at the next
    /// restart, when the package is read again.
    ///
    /// **It is somewhere else's child.** A driver that declares `parent` cannot be adopted
    /// without one, so a bulb driver whose bridge driver has gone is a row in a catalog that
    /// can never become a device. Transitive, because a child may itself be a parent.
    pub fn removal_set(&self, driver_id: &str) -> Vec<String> {
        let Some(driver) = self.drivers.get(driver_id) else {
            return Vec::new();
        };
        // Everything out of the same package. A driver with no file behind it — built in, or
        // loaded from a directory — is only itself.
        let mut going: std::collections::BTreeSet<String> = match &driver.source {
            None => [driver_id.to_string()].into_iter().collect(),
            Some(source) => self
                .drivers
                .values()
                .filter(|other| other.source.as_ref() == Some(source))
                .map(|other| other.manifest.driver.id.clone())
                .collect(),
        };
        // Then anything orphaned by that, and anything orphaned by *those*.
        loop {
            let orphans: Vec<String> = self
                .drivers
                .values()
                .filter(|other| !going.contains(&other.manifest.driver.id))
                .filter(|other| {
                    other
                        .manifest
                        .driver
                        .parent
                        .as_ref()
                        .is_some_and(|parent| going.contains(parent))
                })
                .map(|other| other.manifest.driver.id.clone())
                .collect();
            if orphans.is_empty() {
                return going.into_iter().collect();
            }
            going.extend(orphans);
        }
    }

    /// Remove a driver, and everything that cannot survive without it — see [`Self::removal_set`].
    ///
    /// Refused while any device still uses any of them, otherwise the project would reference
    /// something that no longer exists. The count is over the whole set: refusing on behalf of
    /// only the named driver would leave the bulbs behind a bridge stranded.
    pub fn remove_driver(&mut self, driver_id: &str) -> Result<(), String> {
        let going = self.removal_set(driver_id);
        if going.is_empty() {
            return Err(format!("`{driver_id}` is not installed"));
        }

        // A driver that ships with the controller is not somebody's to remove. It would come
        // back at the next restart anyway — the file is in the image, not in the house — so the
        // only thing a removal achieves is a controller with no Zigbee until it is restarted,
        // and a project full of devices whose driver has gone. Refused with the reason, because
        // a disabled button that does not say why is a bug report.
        if let Some(bundled) = going.iter().find(|id| {
            self.drivers
                .get(*id)
                .is_some_and(|d| d.origin == crate::driver::BUNDLED_ORIGIN)
        }) {
            return Err(format!(
                "`{bundled}` ships with this controller and cannot be removed from it"
            ));
        }

        let in_use: Vec<(String, usize)> = going
            .iter()
            .map(|id| {
                let count = self
                    .project
                    .devices
                    .iter()
                    .filter(|d| &d.driver_id == id)
                    .count();
                (id.clone(), count)
            })
            .filter(|(_, count)| *count > 0)
            .collect();
        if !in_use.is_empty() {
            let total: usize = in_use.iter().map(|(_, count)| count).sum();
            let which = in_use
                .iter()
                .map(|(id, count)| format!("{count} × `{id}`"))
                .collect::<Vec<_>>()
                .join(", ");
            return Err(format!(
                "{total} device(s) still use this package ({which}) — remove them first"
            ));
        }

        // The file last, and only once nothing refused: leaving it would bring every driver in
        // it back at the next restart, which is the whole reason removal is per package.
        let source = self
            .drivers
            .get(driver_id)
            .and_then(|driver| driver.source.clone());
        for id in &going {
            self.drivers.remove(id);
        }
        // Only a file this controller wrote. A package installed by path is somebody's own
        // copy sitting wherever they keep it, and unloading a driver is not permission to
        // delete a file out of their downloads.
        if let Some(source) = source
            && source.starts_with(&self.driver_dir)
        {
            let _ = std::fs::remove_file(source);
        }

        // Said out loud, because until now it was not. A removal takes a package off the
        // controller and deletes its file, and it left no trace anywhere: a house that lost
        // seven of them had seven fewer files in a directory and nothing else to go on, and
        // answering "why is Zigbee gone" meant reading a mtime. Every other irreversible thing
        // here is journalled and most are announced; this is both.
        let names = going.join(", ");
        self.record_log(None, "warn", format!("removed driver package: {names}"));
        self.notify_user(
            "driver_removed",
            None,
            match going.as_slice() {
                [one] => format!("{one} was removed"),
                _ => format!("{} drivers were removed", going.len()),
            },
            format!(
                "{names} — the package is off this controller and its file is deleted. Adding it \
                 again fetches it from the catalog, or it can be uploaded on the Drivers page."
            ),
        );
        Ok(())
    }

    /// Add a device running an already-loaded driver.
    pub fn add_device(&mut self, driver_id: &str, name: &str) -> Result<DeviceId, String> {
        let loaded = self
            .drivers
            .get(driver_id)
            .ok_or_else(|| format!("driver `{driver_id}` is not loaded"))?;
        let manifest = loaded.manifest.clone();
        // Installing an adapter package creates its parentless system device. Any later device
        // added from that same manifest is a physical coordinator beneath the system. Adapter
        // manifests cannot declare themselves as their own parent, so this relationship has to
        // be made here rather than through `set_parent`.
        let adapter_parent = (manifest.driver.runtime == crate::driver::manifest::Runtime::Adapter)
            .then(|| self.adapter_device(driver_id))
            .flatten();
        let device = self.project.install(&manifest, Some(name));
        if let Some(parent) = adapter_parent
            && let Some(record) = self.project.device_mut(device)
        {
            record.parent = Some(parent);
        }
        self.instances.insert(device, Instance::new(device));
        Ok(device)
    }

    /// Add a device shaped like a real driver but permanently handled by Core's simulator.
    ///
    /// This is intentionally not `add_device` followed by a mode change. The real driver never
    /// receives `on_bind`, never opens a transport, and never gets a chance to touch hardware.
    pub fn add_simulated_device(
        &mut self,
        driver_id: &str,
        room: Option<crate::house::project::RoomId>,
    ) -> Result<DeviceId, String> {
        if let Some(room) = room
            && self.project.room(room).is_none()
        {
            return Err(format!("no room {room}"));
        }

        let (driver_name, definitions) = {
            let loaded = self
                .drivers
                .get(driver_id)
                .ok_or_else(|| format!("driver `{driver_id}` is not loaded"))?;
            if loaded.origin == crate::driver::dummy::ORIGIN {
                return Err("choose a real driver to simulate".into());
            }
            if driver_id == crate::group::DRIVER_ID {
                return Err("light groups are created from devices, not added as drivers".into());
            }
            if loaded.manifest.driver.parent.is_some() {
                return Err(format!(
                    "{} is provided by its parent driver and cannot be added directly",
                    loaded.manifest.driver.name
                ));
            }

            let mut definitions = Vec::new();
            for decl in &loaded.manifest.proxy {
                let contract = loaded.contracts.get(&decl.id).cloned().ok_or_else(|| {
                    format!(
                        "{} has no resolved contract for proxy {}",
                        loaded.manifest.driver.name, decl.id
                    )
                })?;
                definitions.push((
                    decl.id,
                    decl.ty.clone(),
                    decl.name
                        .clone()
                        .unwrap_or_else(|| loaded.manifest.driver.name.clone()),
                    contract,
                ));
            }
            if definitions.is_empty() {
                return Err(format!(
                    "{} does not declare a device to simulate",
                    loaded.manifest.driver.name
                ));
            }
            (loaded.manifest.driver.name.clone(), definitions)
        };

        let existing = self
            .project
            .devices
            .iter()
            .filter(|device| {
                device
                    .simulation
                    .as_ref()
                    .is_some_and(|simulation| simulation.source_driver == driver_id)
            })
            .count();
        let name = if existing == 0 {
            format!("{driver_name} (Simulated)")
        } else {
            format!("{driver_name} (Simulated {})", existing + 1)
        };
        let (device, bindings) = self
            .project
            .install_simulation(&name, driver_id, &definitions);
        if let Some(room) = room {
            for binding in bindings {
                self.project.assign(room, binding);
            }
            self.infer_room_endpoints(room);
        }
        self.instances.insert(device, Instance::new(device));
        Ok(device)
    }

    /// Make a persistent simulated copy of any configured device, retaining all of its resolved
    /// bindings/capabilities, room assignments, world placement, context and current state.
    pub fn clone_as_dummy(&mut self, source: DeviceId) -> Result<DeviceId, String> {
        let source_device = self
            .project
            .device(source)
            .cloned()
            .ok_or_else(|| format!("no device {source}"))?;
        if source_device.simulation.is_some() {
            return Err("that device is already simulated".into());
        }
        let source_bindings: Vec<_> = self.project.bindings_of(source).cloned().collect();
        if source_bindings.is_empty() {
            return Err("that device has no controllable or reportable bindings".into());
        }
        let mut definitions = Vec::new();
        for binding in &source_bindings {
            let contract = self
                .contract_of(binding.id)
                .cloned()
                .ok_or_else(|| format!("{} has no resolved contract", binding.name))?;
            let binding_name = if binding.name == source_device.name {
                format!("{} (Simulated)", source_device.name)
            } else {
                format!("{} (Simulated)", binding.name)
            };
            definitions.push((
                binding.local,
                binding.proxy_type.clone(),
                binding_name,
                contract,
            ));
        }
        let name = format!("{} (Simulated)", source_device.name);
        let (device, added) =
            self.project
                .install_simulation(&name, &source_device.driver_id, &definitions);
        if let Some(copy) = self
            .project
            .devices
            .iter_mut()
            .find(|item| item.id == device)
        {
            copy.context = source_device.context;
        }
        for (original, copied) in source_bindings.iter().zip(added.iter()) {
            if let Some(room) = self
                .project
                .rooms
                .iter()
                .find(|room| room.bindings.contains(&original.id))
                .map(|room| room.id)
            {
                self.project.assign(room, *copied);
            }
            if let Some(pose) = self.project.world.placements.get(&original.id).cloned() {
                self.project.world.placements.insert(*copied, pose);
            }
            if let Some(state) = self.state.get(&original.id).cloned() {
                self.state.insert(*copied, state);
            }
        }
        self.instances.insert(device, Instance::new(device));
        Ok(device)
    }

    pub fn manifest_of(&self, device: DeviceId) -> Option<&Manifest> {
        let driver_id = &self.project.device(device)?.driver_id;
        Some(&self.drivers.get(driver_id)?.manifest)
    }

    /// This device's signal connections: what its driver reported, or its manifest's guess.
    ///
    /// The one call anything outside the pathfinder should use. A manifest describes a product
    /// line — see [`crate::house::project::Device::dynamic_connections`] — so reading
    /// `manifest.connection` directly shows an installer four HDMI ports on a set that has
    /// three, and offers the fourth as somewhere to draw a cable.
    pub fn connections_of(&self, device: DeviceId) -> &[crate::driver::manifest::ConnectionDecl] {
        let Some(manifest) = self.manifest_of(device) else {
            return &[];
        };
        match self.project.device(device) {
            Some(record) => crate::house::project::Project::connections(record, manifest),
            None => &manifest.connection,
        }
    }

    pub fn manifest_of_driver(&self, driver_id: &str) -> Option<&Manifest> {
        Some(&self.drivers.get(driver_id)?.manifest)
    }

    /// The actions *this device* can be asked to perform.
    ///
    /// Resolved per device, exactly as the command set is, and for the same reason: one adapter
    /// manifest covers a coordinator and every node behind it, so the driver's whole list is
    /// true of almost none of them. Unfiltered, a battery sensor offered "Allow devices to join"
    /// and the radio offered "Hold presence for". The driver refuses both with a reason, so
    /// nothing broke — which is worse, because a list of buttons that mostly do not work is one
    /// nobody reads, and the two that do work are hidden in it.
    ///
    /// Three narrowings, in the order they can be known:
    ///
    /// 1. `on` — whether this is the driver's own device or something behind it. Static.
    /// 2. `on = "<proxy>"` — the device carries a binding of that type. From the project.
    /// 3. `needs` — the device reported those settings. From the adapter, at adopt time.
    pub fn actions_for(&self, device: DeviceId) -> Vec<&crate::driver::manifest::ActionDecl> {
        use crate::driver::manifest::ActionOn;

        let Some(d) = self.project.device(device) else {
            return Vec::new();
        };
        if d.simulation.is_some() {
            return Vec::new();
        }
        let Some(manifest) = self.manifest_of(device) else {
            return Vec::new();
        };

        // An adopted node is one core routes by node id. That is the same test `device_of_node`
        // makes, so "is a node" cannot drift between the two.
        let is_node = d.properties.contains_key(Self::NODE_PROPERTY);

        // Absent and empty are different answers, and conflating them breaks one case each way.
        //
        // `None` — no adapter ever said. Older adapters do not report settings at all, and
        // hiding a working button on every node adopted before they did would be a silent
        // regression nobody could trace. Keep everything the scope allows.
        //
        // `Some([])` — an adapter looked and this device has no knobs. A door contact is a
        // `sensor` like a presence sensor is, and it is exactly the case the proxy type cannot
        // decide. Filter.
        let reported: Option<Vec<&str>> = d
            .properties
            .get(Self::SETTINGS_PROPERTY)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).collect());

        let kinds: Vec<&str> = self
            .project
            .bindings_of(device)
            .map(|b| b.proxy_type.as_str())
            .collect();

        manifest
            .action
            .iter()
            .filter(|a| self.in_scope(&a.on, device, is_node, &kinds))
            .filter(|a| {
                if a.needs_one_of.is_empty() {
                    return true;
                }
                match &reported {
                    None => true,
                    Some(have) => a.needs_one_of.iter().any(|n| have.contains(&n.as_str())),
                }
            })
            .collect()
    }

    /// Whether one scope covers this device. Shared by actions and tabs, which narrow the same
    /// way and must not drift — a driver that scopes a button to its radios and a pane to the
    /// same radios should not need to know that only one of them was believed.
    fn in_scope(
        &self,
        on: &crate::driver::manifest::ActionOn,
        device: DeviceId,
        is_node: bool,
        kinds: &[&str],
    ) -> bool {
        use crate::driver::manifest::ActionOn;
        match on {
            ActionOn::Own => !is_node,
            ActionOn::Node => is_node,
            // The two an adapter needs, and the reason they exist: an adapter and its radios are
            // one driver id, so `Own` covers both and cannot tell "the process" from "one mesh".
            ActionOn::Adapter => self
                .project
                .device(device)
                .is_some_and(|d| d.parent.is_none()),
            ActionOn::Coordinator => self.project.device(device).is_some_and(|d| {
                !is_node && d.parent.is_some_and(|p| self.adapter_device(&d.driver_id) == Some(p))
            }),
            ActionOn::Proxy(p) => kinds.iter().any(|k| k == p),
        }
    }

    /// The panes this device's driver offers, for the configurator's tab strip.
    ///
    /// Resolved per device for the same reason actions are: one adapter manifest covers the
    /// process and every radio behind it, and a strip listing every pane on every device would
    /// offer "Converters" on a light.
    pub fn tabs_for(&self, device: DeviceId) -> Vec<&crate::driver::manifest::TabDecl> {
        let Some(d) = self.project.device(device) else {
            return Vec::new();
        };
        if d.simulation.is_some() {
            return Vec::new();
        }
        let Some(manifest) = self.manifest_of(device) else {
            return Vec::new();
        };
        let is_node = d.properties.contains_key(Self::NODE_PROPERTY);
        let kinds: Vec<&str> = self
            .project
            .bindings_of(device)
            .map(|b| b.proxy_type.as_str())
            .collect();
        manifest
            .tab
            .iter()
            .filter(|t| self.in_scope(&t.on, device, is_node, &kinds))
            .collect()
    }

    /// A declared pane, with the values filled in.
    ///
    /// Resolved here rather than in the configurator, so the little path language has one
    /// implementation with tests behind it instead of one per screen that reads it. What comes
    /// back is drawing instructions: labels and values, rows and columns, and the actions
    /// resolved for this device — nothing the browser has to interpret.
    pub fn pane_for(&self, device: DeviceId, tab: &str) -> Option<Value> {
        use serde_json::json;
        let decl = self.tabs_for(device).into_iter().find(|t| t.id == tab)?;
        let blocks: Vec<Value> = decl.block.iter().map(|b| self.block(device, b)).collect();
        Some(json!({ "id": decl.id, "title": decl.title, "blocks": blocks }))
    }

    fn block(&self, device: DeviceId, block: &crate::driver::manifest::BlockDecl) -> Value {
        use crate::driver::manifest::BlockDecl;
        use serde_json::json;
        match block {
            BlockDecl::Stats { title, field } => json!({
                "kind": "stats",
                "title": title,
                "fields": field.iter().map(|f| json!({
                    "label": f.label,
                    "value": self.source(device, &f.from),
                    "unit": f.unit,
                    "format": f.format,
                })).collect::<Vec<_>>(),
            }),
            BlockDecl::Table { title, from, column } => {
                // Absent and empty are the same drawing here — "nothing to list" — but they are
                // not the same fault, so the count is what the pane shows and the reason is not
                // invented. A radio that has not published yet has no array and no rows.
                let rows: Vec<Value> = self
                    .source(device, from)
                    .as_array()
                    .map(|rows| {
                        rows.iter()
                            .map(|row| {
                                column
                                    .iter()
                                    .map(|c| Self::dig(row, &c.path).cloned().unwrap_or(Value::Null))
                                    .collect::<Vec<_>>()
                                    .into()
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                json!({
                    "kind": "table",
                    "title": title,
                    "columns": column.iter().map(|c| json!({
                        "label": c.label, "format": c.format,
                    })).collect::<Vec<_>>(),
                    "rows": rows,
                })
            }
            // Resolved against this device, not the driver's whole list, so a pane cannot offer
            // a button `Runtime::action` would then refuse.
            BlockDecl::Actions { title, action } => {
                let offered = self.actions_for(device);
                json!({
                    "kind": "actions",
                    "title": title,
                    "actions": action
                        .iter()
                        .filter_map(|name| offered.iter().find(|a| &a.name == name))
                        .collect::<Vec<_>>(),
                })
            }
            BlockDecl::Text { title, body } => json!({
                "kind": "text", "title": title, "body": body,
            }),
        }
    }

    /// One `state.` / `property.` / `detail.` path, against this device.
    ///
    /// `Null` for anything that does not resolve, and that is the whole error handling: a
    /// battery sensor that has not woken has no reading, and the pane draws a dash. A path that
    /// could *never* resolve is a different thing and is refused at install — see
    /// `Manifest::validate`.
    fn source(&self, device: DeviceId, from: &str) -> Value {
        let Some((source, path)) = from.split_once('.') else {
            return Value::Null;
        };
        match source {
            // The device's own binding. Its first: a device with several is a television with a
            // remote in it, and the pane that names `state.on` means the thing it leads with.
            "state" => self
                .project
                .bindings_of(device)
                .next()
                .and_then(|b| self.state_of(b.id))
                .and_then(|state| state.get(path).cloned())
                .unwrap_or(Value::Null),
            // Resolved, not the device's own: a hop behind a bridge keeps only its own id, and
            // the address it is reached on lives on the bridge.
            "property" => self
                .resolved_properties(device)
                .get(path)
                .cloned()
                .unwrap_or(Value::Null),
            "detail" => self
                .adapter_detail(device)
                .as_ref()
                .and_then(|d| Self::dig(d, path).cloned())
                .unwrap_or(Value::Null),
            _ => Value::Null,
        }
    }

    /// Wire a device's control connection to a provider binding.
    pub fn wire(
        &mut self,
        device: DeviceId,
        control: LocalId,
        to: BindingId,
    ) -> Result<(), String> {
        let manifest = self
            .manifest_of(device)
            .ok_or_else(|| format!("no device {device}"))?
            .clone();
        self.project
            .link_control(&manifest, device, control, to)
            .map_err(|e| e.to_string())
    }

    /// Put a request to a driver directly. The setup flow is a conversation with the driver
    /// rather than a command to a device, so it needs this rather than `command`.
    pub fn ask_driver(
        &self,
        driver_id: &str,
        request: crate::driver::host::Request,
    ) -> Result<crate::driver::host::Response, String> {
        let loaded = self
            .drivers
            .get(driver_id)
            .ok_or_else(|| format!("no driver `{driver_id}` is installed"))?;
        let mut response = crate::driver::host::dispatch(loaded.module.as_ref(), request);
        self.name_candidate_kinds(&mut response);
        Ok(response)
    }

    /// Say what each finished candidate *is*, where its driver did not.
    ///
    /// `Candidate::kind` is the driver's to set and almost none of them do, because a driver
    /// writing its own manifest knows what it built and has no reason to repeat it. What reads
    /// this is the screen, and the screen has no manifest — so a setup ending in a bridge was
    /// indistinguishable from one ending in a light, and the wizard asked which room to put a
    /// TP-Link account in. Core already throws that answer away (see `adopt_under`: a bridge is
    /// infrastructure and filing it under a room says something untrue), which made it a
    /// question with no consequence, asked of somebody who had no way to know that.
    ///
    /// Filled from the manifest rather than guessed, and only where the driver said nothing.
    fn name_candidate_kinds(&self, response: &mut crate::driver::host::Response) {
        let Some(crate::driver::host::SetupStep::Done { devices, .. }) = response.step.as_mut()
        else {
            return;
        };
        for candidate in devices.iter_mut().filter(|c| c.kind.is_empty()) {
            let Some(manifest) = self.manifest_of_driver(&candidate.driver_id) else {
                continue;
            };
            if let Some(primary) = manifest.primary_proxy()
                && let Some(proxy) = manifest.proxy.iter().find(|p| p.id == primary)
            {
                candidate.kind = proxy.ty.clone();
            }
        }
    }

    /// Remove a device because its hardware is gone, and say so afterwards.
    ///
    /// The saying-so is not decoration. [`Runtime::forget_device`] deletes every rule that
    /// mentions the device, and a house losing an automation is not something to discover weeks
    /// later when the hall light stops coming on — the person who unpaired one bulb at the hub
    /// did not necessarily mean to give up the rule that used it. The notification carries the
    /// count so it can be rebuilt deliberately.
    ///
    /// A hub is refused, for the same reason `POST /device/remove` refuses one: everything
    /// behind it would be stranded with no parent and no way to reach its address. In practice a
    /// hub does not report its own removal — it is not a resource on its own stream — so this is
    /// a guard against a driver that gets it wrong, not a case that arises.
    fn forget(&mut self, device: DeviceId, reason: &str) {
        let Some(gone) = self.project.device(device) else {
            return; // already removed; a stream that repeats a delete must not be an error
        };
        let name = gone.name.clone();
        let children = self.project.children_of(device).count();
        if children > 0 {
            self.record_log(
                Some(device),
                "warn",
                format!("{name} says it is gone, but {children} device(s) live behind it — kept"),
            );
            return;
        }

        let bindings: Vec<BindingId> = self.project.bindings_of(device).map(|b| b.id).collect();
        let touched = self
            .automations
            .iter()
            .filter(|a| crate::house::automation::mentions(a, &bindings))
            .count();
        let before = self.automations.len();

        self.forget_device(device);
        // Most rules that used it survive with that much of themselves removed; the ones that
        // cannot run without it are gone. Both are worth saying, and saying "1 rule" about an
        // edit reads as a deletion to the person who has to decide whether to rebuild it.
        let dropped = before - self.automations.len();
        let edited = touched - dropped;
        self.record_log(None, "info", format!("removed {name} — {reason}"));
        // Named "device_removed" rather than reusing "device_added"'s kind so a client can style
        // the two differently: one is an offer with a button, this one is already done.
        self.notify_user(
            "device_removed",
            None,
            format!("{name} was removed"),
            {
                let mut said = format!("{reason}. It has been taken out of the house");
                if dropped > 0 {
                    said += &format!(", with {dropped} rule(s) that could not run without it");
                }
                if edited > 0 {
                    said += &format!("; {edited} other rule(s) kept, without it");
                }
                said + "."
            },
        );
    }

    /// Remove a device and everything core remembers about it.
    ///
    /// Dropping it from the project alone leaves its instance, its scratch, and its state
    /// behind — invisible until an id is reused and a brand new device inherits an old one's
    /// memory.
    pub fn forget_device(&mut self, device: DeviceId) {
        let bindings: Vec<BindingId> = self.project.bindings_of(device).map(|b| b.id).collect();

        // A bridge that is gone is not still offering the things it could see. Left behind,
        // those rows would sit in the discovery list with an Add button that adopts a child
        // under a parent that no longer exists.
        self.forget_offers(device);

        for room in self.project.rooms.iter_mut() {
            room.bindings.retain(|b| !bindings.contains(b));
        }
        // Anything wired to this device's bindings is now wired to nothing.
        self.project
            .control_links
            .retain(|l| l.device != device && !bindings.contains(&l.to));
        self.project
            .signal_links
            .retain(|l| l.from_device != device && l.to_device != device);
        // Its box on the connections diagram too, or the next device to be issued this id
        // opens on top of where the old one stood.
        self.project.wiring_layout.remove(&device);
        // A rule pointing at a device that no longer exists would fail on every run — but only
        // the part of it that pointed there. `forget_bindings` edits the rule and says whether
        // what is left can still run; a rule with no trigger or no action left is the only one
        // that goes. Through `rules_mut` so the trigger index is recompiled: this used to write
        // the field directly and left `program` dispatching at rules that were no longer there.
        self.rules_mut()
            .retain_mut(|a| crate::house::automation::forget_bindings(a, &bindings));

        // Same rule for scenes: an "Evening" that set six fixtures should still set the five
        // that are still there. One left with no steps at all does nothing when activated,
        // which is worse than not being in the list — but only the ones this emptied, since a
        // scene somebody has not filled in yet is theirs to finish.
        self.project.scenes.retain_mut(|scene| {
            let before = scene.steps.len();
            scene.steps.retain(|step| !bindings.contains(&step.binding));
            scene.steps.len() == before || !scene.steps.is_empty()
        });

        // Removing a group releases its members rather than taking them with it — they are
        // ordinary lights that were being controlled together, and the grouping is the only
        // thing being undone. Left set, they would point at a device that no longer exists and
        // the tree would stop drawing them at all.
        for d in self.project.devices.iter_mut() {
            if d.group == Some(device) {
                d.group = None;
            }
        }
        // A member leaving changes what its group can do, so anything this device was in has
        // to be worked out again — after it is gone, below.
        let was_in = self.project.device(device).and_then(|d| d.group);

        for b in &bindings {
            self.state.remove(b);
            self.simulation_instances.remove(b);
            self.group_contracts.remove(b);
            // Its dot on the plan too, or the next device to be issued this id inherits
            // where the old one stood.
            self.project.floorplan.forget_binding(*b);
            self.project.world.placements.remove(b);
        }
        for floor in &mut self.project.world.floors {
            for boundary in &mut floor.boundaries {
                for opening in &mut boundary.openings {
                    if opening
                        .contact_binding
                        .is_some_and(|binding| bindings.contains(&binding))
                    {
                        opening.contact_binding = None;
                    }
                }
            }
        }
        self.project.bindings.retain(|b| b.device != device);
        self.project.devices.retain(|d| d.id != device);
        self.instances.remove(&device);

        // Losing a member can only widen what the group offers — three dimmers and a plain
        // light become three dimmers, and the slider comes back.
        if let Some(group) = was_in {
            self.recompute_group_contract(group);
        }
    }

    /// Remove a device and everything behind it, deepest first.
    ///
    /// A bridge on its own cannot go: its children would be left with a parent id that resolves
    /// to nothing and an address they can only reach through it. So the choice is not "refuse or
    /// strand" — it is "refuse, or take the subtree". Recursive rather than one level, because
    /// an adapter holds radios which hold nodes, and stopping at the first level would strand
    /// the third.
    pub fn forget_subtree(&mut self, device: DeviceId) {
        let children: Vec<DeviceId> = self.project.children_of(device).map(|d| d.id).collect();
        for child in children {
            self.forget_subtree(child);
        }
        self.forget_device(device);
    }

    /// Every loaded driver's manifest. What the controller can already drive, as opposed to
    /// what the catalog says exists.
    pub fn manifests(&self) -> impl Iterator<Item = &Manifest> {
        self.drivers.values().map(|d| &d.manifest)
    }

    pub fn driver_loaded(&self, driver_id: &str) -> bool {
        self.drivers.contains_key(driver_id)
    }

    /// Bind one device — ask it where it stands. Used when a device is adopted after start-up.
    pub fn bind_device(&mut self, device: DeviceId) -> Result<Vec<Event>, DispatchError> {
        if self
            .project
            .device(device)
            .is_some_and(|device| device.simulation.is_some())
        {
            return Ok(Vec::new());
        }
        let mut events = Vec::new();
        let Some((module, _)) = self.driver_for(device) else {
            return Err(DispatchError::NoDriver(device));
        };
        let Some(inst) = self.instances.get_mut(&device) else {
            return Err(DispatchError::NoDriver(device));
        };
        let calls = module.on_bind(inst);
        self.process(device, calls, 0, &mut events)?;
        Ok(events)
    }

    /// Run every loaded device's `on_bind`. Serial ports get configured here.
    pub fn bind_all(&mut self) -> Result<Vec<Event>, DispatchError> {
        let mut events = Vec::new();
        // A house is not a transaction. One bridge being offline at startup must not keep
        // every device after it from binding — especially integrations whose own transports
        // would otherwise never be opened. Preserve the first error for callers that care,
        // but finish the pass so each independent device gets its chance to recover.
        let mut first_error = None;
        for device in self
            .project
            .devices
            .iter()
            .filter(|device| device.simulation.is_none())
            .map(|d| d.id)
            .collect::<Vec<_>>()
        {
            let Some((module, _)) = self.driver_for(device) else {
                continue;
            };
            let Some(inst) = self.instances.get_mut(&device) else {
                continue;
            };
            let calls = module.on_bind(inst);
            match self.process(device, calls, 0, &mut events) {
                // Ask again shortly. Nothing else would: a device with no poll interval is
                // asked exactly once, at startup, and that is the moment most likely to catch
                // a house that is not up yet.
                Err(error) => {
                    self.rebind_at
                        .insert(device, (std::time::Instant::now() + RETRY_BIND, 1));
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
                Ok(()) => {
                    self.rebind_at.remove(&device);
                }
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => Ok(events),
        }
    }

    /// Whether the controller can currently reach this device, and what it knows about why.
    ///
    /// Two sources, and both are needed. A driver that has an `online` state key is the
    /// authority on its own device — an adapter reports each Zigbee node's reachability, and
    /// a bridge knows which of its bulbs answered. Most drivers have no such key at all, and
    /// for those the only evidence is whether the controller's own last attempt to talk to
    /// them worked: `on_bind` is the question "where do you stand", and a device that cannot
    /// answer it is not there.
    ///
    /// Without the second source, everything without an `online` key was drawn as present
    /// forever, whatever had happened to it — a television unplugged at the wall looked exactly
    /// like one that was on, which is worse than saying nothing.
    /// Something from this device arrived. Whatever it was, it is there.
    ///
    /// Every answer counts, including an HTTP error: a television replying 403 is a television
    /// that is plugged in and on the network, which is the only thing being asked here.
    /// This device answered, and refused us. Recorded because nothing else can see it.
    ///
    /// A 401 or a 403 is the one failure that looks like success from every other angle: the
    /// request reached the hardware and came back, so the device is reachable, the transport is
    /// fine, and the driver is talking to the right box on the right port. What is wrong is the
    /// credential — expired, revoked, or superseded by the same thing being paired somewhere
    /// else — and until this the only trace was one warning line per request in the log.
    ///
    /// Recorded once. A television refusing a poll every ten seconds must not write a line every
    /// ten seconds, and "since when" is the useful half anyway. Cleared by any reply that is not
    /// a refusal, so a device works again the moment it is re-paired without anybody clearing a
    /// flag by hand.
    pub fn note_refused(&mut self, device: DeviceId, status: u16) {
        if self.refused.insert(device, status).is_none() {
            self.record_log(
                Some(device),
                "warn",
                format!(
                    "answering, but refusing this controller (HTTP {status}). Its credentials \
                     are no longer accepted — run its setup again to pair it."
                ),
            );
            self.touched();
        }
    }

    /// A reply that was not a refusal. Clears [`Self::note_refused`].
    pub fn note_accepted(&mut self, device: DeviceId) {
        if self.refused.remove(&device).is_some() {
            self.record_log(Some(device), "info", "accepting this controller again".to_string());
            self.touched();
        }
    }

    /// Why this device is refusing us, if it is. The HTTP status it answered with.
    pub fn refused(&self, device: DeviceId) -> Option<u16> {
        self.refused.get(&device).copied()
    }

    pub fn note_reachable(&mut self, device: DeviceId) {
        if self.unreachable_since.remove(&device).is_some() {
            self.record_log(Some(device), "info", "reachable again".to_string());
        }
    }

    /// A request to this device failed at the transport — refused, timed out, no route.
    ///
    /// Recorded once. A bridge that has been off for a week must not write a line a second
    /// into the log, and "since when" is the useful half of this anyway.
    /// A request to this device came back with nothing. Paces the poll and nothing else.
    pub fn note_request_failed(&mut self, device: DeviceId) {
        *self.poll_misses.entry(device).or_insert(0) += 1;
    }

    /// Something answered. Whatever it was, the device is talking, so the poll goes back to the
    /// interval its driver asked for.
    pub fn note_request_answered(&mut self, device: DeviceId) {
        self.poll_misses.remove(&device);
    }

    /// Whether this device is currently not answering.
    ///
    /// Read by [`crate::house::media`], which must not treat a message queued for a box that is
    /// not there as a message that arrived.
    pub(crate) fn is_unreachable(&self, device: DeviceId) -> bool {
        self.unreachable_since.contains_key(&device)
    }

    pub fn note_unreachable(&mut self, device: DeviceId, why: &str) {
        if !self.unreachable_since.contains_key(&device) {
            self.unreachable_since
                .insert(device, std::time::Instant::now());
            self.record_log(Some(device), "warn", format!("cannot be reached: {why}"));
            self.touched();
        }
    }

    pub fn reachable(&self, device: DeviceId) -> bool {
        // A simulation is as reachable as the thing it stands in for. Nothing is being
        // contacted, so "cannot reach it" would be a fact about hardware that does not exist.
        if self
            .project
            .device(device)
            .is_some_and(|record| record.simulation.is_some())
        {
            return true;
        }
        if self.rebind_at.contains_key(&device) || self.unreachable_since.contains_key(&device) {
            return false;
        }
        // A driver's own word, where it has one. Silence is not a claim: a binding with no
        // `online` key says nothing either way, and only an explicit `false` is a denial.
        !self
            .project
            .bindings_of(device)
            .filter_map(|binding| self.state_of(binding.id))
            .any(|state| state.get("online").and_then(Value::as_bool) == Some(false))
    }

    /// Make every pending re-bind due now. For tests, which cannot wait five seconds, and for
    /// anything that knows the house just changed underneath it.
    pub fn retry_binds_now(&mut self) {
        let now = std::time::Instant::now();
        for (at, _) in self.rebind_at.values_mut() {
            *at = now;
        }
    }

    /// Wake whatever asked to be woken, and is due.
    ///
    /// Driven from the same fifty-millisecond tick as the schedules, which is the resolution a
    /// driver gets and is stated as such on [`driver_sdk::HostCall::After`]: this is for
    /// human-scale timing — how long a button has been down — and not for anything that would
    /// notice the difference.
    pub fn tick_wakeups(&mut self) -> Vec<Event> {
        let now = std::time::Instant::now();
        let mut due: Vec<(DeviceId, String)> = self
            .wakeups
            .iter()
            .filter(|(_, at)| **at <= now)
            .map(|((device, note), _)| (*device, note.clone()))
            .collect();
        // A stable order, so two keys coming due in the same tick are always resolved the same
        // way rather than by however the map happened to be walked.
        due.sort();

        let mut events = Vec::new();
        for (device, note) in due {
            self.wakeups.remove(&(device, note.clone()));
            let mut args = Args::new();
            args.insert("note".into(), Value::String(note));
            // Through the same path a frame takes. A wake-up is the house speaking for itself
            // in exactly the way a sensor tripping is: nobody asked for it now.
            match self.deliver(device, "timer", &args) {
                Ok(more) => events.extend(more),
                // A device removed while its clock was running. Not worth a warning: forgetting
                // the device is what cancelled the timer, and saying so twice helps nobody.
                Err(DispatchError::NoDriver(_)) => {}
                Err(e) => tracing::warn!(device, "waking a driver: {e:?}"),
            }
        }
        events
    }

    /// Re-bind every device whose poll interval has come due.
    ///
    /// A device that only answers when asked — a cloud API, a HomeKit accessory reached one
    /// request at a time — has no way to tell the house that someone turned the heat up at the
    /// wall. Without this its state is whatever it was at startup, forever.
    ///
    /// A driver opts in by declaring a `Poll interval` property; that is the whole contract,
    /// so core needs no list of which drivers poll. `on_bind` is reused deliberately rather
    /// than inventing an `on_poll`: "tell me where you stand" is the same question.
    pub fn poll_due(&mut self) -> Vec<Event> {
        if self.testing_mode() {
            return Vec::new();
        }
        let now = std::time::Instant::now();
        let due: Vec<(DeviceId, u64)> = self
            .project
            .devices
            .iter()
            .filter(|device| device.simulation.is_none())
            .map(|d| d.id)
            .collect::<Vec<_>>()
            .into_iter()
            .filter_map(|device| {
                let seconds = self
                    .resolved_properties(device)
                    .get("Poll interval")
                    .and_then(Value::as_u64)
                    .filter(|s| *s > 0)?;
                match self.next_poll.get(&device) {
                    // First sight of a polled device: schedule it rather than firing now.
                    // Adoption already binds it, and a restart should not stampede every
                    // cloud API at once.
                    None => {
                        self.next_poll
                            .insert(device, now + std::time::Duration::from_secs(seconds));
                        None
                    }
                    Some(at) if *at <= now => Some((device, seconds)),
                    Some(_) => None,
                }
            })
            .collect();

        let mut events = Vec::new();
        // Anything that could not answer at startup, once its moment has come. Backed off so a
        // bridge that is genuinely gone is not asked every few seconds for the rest of the day,
        // and dropped from the list as soon as it answers.
        let retries: Vec<DeviceId> = self
            .rebind_at
            .iter()
            .filter(|(_, (at, _))| *at <= now)
            .map(|(device, _)| *device)
            .collect();
        for device in retries {
            let tries = self.rebind_at.get(&device).map(|(_, n)| *n).unwrap_or(1);
            match self.attributed(Cause::Device, |rt| rt.bind_device(device)) {
                Ok(e) => {
                    events.extend(e);
                    self.rebind_at.remove(&device);
                }
                Err(_) => {
                    let wait = RETRY_BIND * 3u32.saturating_pow(tries.min(4));
                    self.rebind_at
                        .insert(device, (now + wait.min(RETRY_BIND_MAX), tries + 1));
                }
            }
        }

        for (device, seconds) in due {
            // Doubling per consecutive failure, up to five minutes, and back to the declared
            // interval the moment anything answers.
            //
            // A poll had no backoff at all: a screen whose audio player is stopped refused the
            // same request every ten seconds, forever, and wrote a line about it every time. The
            // controller survives that; the log does not, and neither does anybody reading it.
            let missed = self.poll_misses.get(&device).copied().unwrap_or(0);
            let wait = std::time::Duration::from_secs(seconds)
                .saturating_mul(2u32.saturating_pow(missed.min(6)))
                .min(POLL_MAX);
            self.next_poll.insert(device, now + wait);
            // A poll asks a device where it stands. Anything it reports is the house's own
            // news, however it was changed — usually by a person at the wall, which is
            // precisely what a habit is made of.
            match self.attributed(Cause::Device, |rt| rt.bind_device(device)) {
                Ok(e) => events.extend(e),
                // A device that cannot be reached must not stop the ones that can, and it is
                // already due to be tried again on its own schedule.
                Err(e) => {
                    let msg = format!("poll failed: {e}");
                    self.record_log(Some(device), "warn", msg.clone());
                    events.push(Event::Log {
                        device,
                        level: "warn".into(),
                        msg,
                    });
                }
            }
        }
        events
    }

    /// Feed something from the outside world to a device's driver: bytes off its network
    /// socket (`rx`), or a reply to a request it made (`http_response`).
    ///
    /// Control-connection traffic does not come through here — that arrives as a notification
    /// from the provider binding and routes itself. This is only for the transports core owns
    /// directly, where there is no second driver in the path.
    pub fn deliver(
        &mut self,
        device: DeviceId,
        note: &str,
        args: &Args,
    ) -> Result<Vec<Event>, DispatchError> {
        if self.testing_mode()
            || self
                .project
                .device(device)
                .is_some_and(|device| device.simulation.is_some())
        {
            return Ok(Vec::new());
        }
        let mut events = Vec::new();
        let Some((module, _)) = self.driver_for(device) else {
            return Err(DispatchError::NoDriver(device));
        };
        let Some(inst) = self.instances.get_mut(&device) else {
            return Err(DispatchError::NoDriver(device));
        };
        let calls = module.on_event(inst, 0, note, args);
        // Whatever arrives this way is the house speaking for itself — a sensor tripping,
        // someone at the wall dimmer — not anybody asking for it.
        self.attributed(Cause::Device, |rt| {
            rt.process(device, calls, 0, &mut events)
        })?;
        Ok(events)
    }

    /// Report a notification on a binding as though the device had sent it.
    ///
    /// The commissioning door. A rule that starts with a keypad press cannot be tried without
    /// pressing the keypad, which means walking to it — and for the four-button dimmer at the
    /// top of the stairs, walking to it four times. This fires the same event the remote would,
    /// through the same gate, so everything downstream is the real thing: the automation engine
    /// runs, the journal records it, the revision moves, dashboards notice.
    ///
    /// Deliberately **not** [`deliver`](Self::deliver). That hands the note to the driver, which
    /// is right for a dummy — it has a door for exactly this — and useless for everything else:
    /// a Hue driver has nothing to do with a note core invented, and no bridge in the world can
    /// be told one of its remotes was pressed. Going straight to `emit` is what makes this work
    /// on the device somebody actually owns.
    ///
    /// Attributed to a person at a screen, because that is what happened. Recording it as
    /// [`Cause::Device`] would put a press in the history that nobody made, and the habit miner
    /// reads that history — a fortnight of testing would teach the house a routine out of
    /// rehearsals. `Person(Ui)` is both true and already understood everywhere.
    ///
    /// Refuses an event the contract does not declare, and parameters it does not accept: the
    /// gate in [`emit`](Self::emit) is the same one a driver's own notifications pass, so this
    /// cannot inject something a real device could never have said.
    pub fn report_as_device(
        &mut self,
        binding: BindingId,
        name: &str,
        args: &Args,
        surface: Surface,
    ) -> Result<Vec<Event>, DispatchError> {
        // A key this remote does not have. Bounded *here* rather than in `emit`, and the
        // asymmetry is deliberate: the contract leaves `key` open at the top on purpose — "a
        // keypad reporting a key beyond it is a driver bug worth seeing rather than hiding" — so
        // a real driver saying `key: 9` must still get through and be visible. Nobody learns
        // anything from a person at a screen saying it, though. That is not a discovery, it is a
        // typo, and the rule editor already refuses the matching rule.
        if let Some(key) = args.get("key").and_then(Value::as_u64)
            && let Some(contract) = self.contract_of(binding)
            && let Some(count) = contract.cap("key_count").as_u64()
            && count > 0
            && (key < 1 || key > count)
        {
            return Err(DispatchError::BadNotification(
                binding,
                CallError::OutOfRange {
                    param: "key".into(),
                    value: key as f64,
                    min: 1.0,
                    max: count as f64,
                },
            ));
        }

        let mut events = Vec::new();
        self.attributed(Cause::Person(surface), |rt| {
            rt.emit(binding, name, args, 0, &mut events)
        })?;
        Ok(events)
    }

    /// Commit a notification that was positively decoded from a device protocol envelope.
    ///
    /// Unlike [`report_as_device`](Self::report_as_device), this is a physical device report,
    /// so it is attributed to [`Cause::Device`]. It is intentionally narrow: transports use it
    /// only for a standard wire vocabulary that an installed driver did not yet understand.
    ///
    /// Public because the voice switch is in the same position and reports through the same door:
    /// it holds the endpoint's socket, and whether a conversation is still going is a fact only it
    /// has. What arrives that way really is the house speaking for itself, which is what separates
    /// it from `report_as_device` — that one is somebody at a screen, and says so, because a
    /// fortnight of rehearsals attributed to a device would teach the habit miner a routine
    /// nobody has.
    pub fn report_from_device(
        &mut self,
        binding: BindingId,
        name: &str,
        args: &Args,
    ) -> Result<Vec<Event>, DispatchError> {
        if self.testing_mode() {
            return Ok(Vec::new());
        }
        let mut events = Vec::new();
        self.attributed(Cause::Device, |rt| {
            rt.emit(binding, name, args, 0, &mut events)
        })?;
        Ok(events)
    }

    /// Return whether this Hue report identity has not been applied in this process yet.
    ///
    /// Hue provides a per-report `updated` timestamp. We retain that exact identity, rather
    /// than debouncing by a time window, so an intentional hold/repeat remains observable.
    pub(crate) fn accept_hue_button_report(&mut self, identity: String) -> bool {
        if !self.seen_hue_button_reports.insert(identity.clone()) {
            return false;
        }
        self.hue_button_report_order.push_back(identity);
        if self.hue_button_report_order.len() > MAX_SEEN_HUE_BUTTON_REPORTS
            && let Some(oldest) = self.hue_button_report_order.pop_front()
        {
            self.seen_hue_button_reports.remove(&oldest);
        }
        true
    }

    /// Installer-set values from the manifest's `property` blocks.
    pub fn set_property(&mut self, device: DeviceId, name: &str, value: Value) {
        if let Some(d) = self.project.devices.iter_mut().find(|d| d.id == device) {
            d.properties.insert(name.to_string(), value);
        }
        // Editing a bridge changes every device behind it, so refresh them all rather than
        // just the one that was touched.
        self.refresh_properties(device);
        for child in self
            .project
            .children_of(device)
            .map(|c| c.id)
            .collect::<Vec<_>>()
        {
            self.refresh_properties(child);
        }
    }

    /// What a device's properties resolve to: its own, its bridge's, and its manifest's defaults.
    ///
    /// The last of those is why this exists rather than `Project::resolved_properties` being
    /// used everywhere. `Project::install` seeds a manifest's defaults onto a device *at the
    /// moment it is added*, so a property the manifest grows afterwards lands on new devices and
    /// on no existing one — for ever, because nothing goes back.
    ///
    /// That is not a small gap. `Poll interval` is how a driver asks core to re-run `on_bind`,
    /// which is the only way a television that pushes nothing is ever asked where it stands
    /// again. Adding it to a manifest changed nothing for any set already in a house: they were
    /// read once at start-up and then believed for ever, so a television turned on with its own
    /// remote stayed "off" in every screen in the house while somebody stood in front of it.
    ///
    /// Read rather than written, deliberately. Backfilling the project on load is a migration,
    /// and the rule here is that a saved house is not rewritten behind somebody's back — see
    /// CLAUDE.md. A default is a thing a manifest *means*, not a value a device has to store,
    /// and resolving it at the point of use makes an old device and a new one behave the same
    /// without either of them being edited.
    pub fn resolved_properties(&self, device: DeviceId) -> BTreeMap<String, Value> {
        let mut out: BTreeMap<String, Value> = self
            .manifest_of(device)
            .map(|m| {
                m.property
                    .iter()
                    .filter_map(|p| p.default.clone().map(|d| (p.name.clone(), d)))
                    .collect()
            })
            .unwrap_or_default();
        // Underneath, so anything actually set — on the device or inherited from its bridge —
        // wins. A default is only ever the answer where nobody has given one.
        out.extend(self.project.resolved_properties(device));
        out
    }

    /// Rebuild a device's instance properties from the project, parent included.
    pub(crate) fn refresh_properties(&mut self, device: DeviceId) {
        let resolved = self.resolved_properties(device);
        if let Some(inst) = self.instances.get_mut(&device) {
            inst.properties = resolved;
        }
    }

    /// Attach a device to a bridge. Its properties are inherited from that point on.
    pub fn set_parent(&mut self, device: DeviceId, parent: DeviceId) -> Result<(), String> {
        let expected = self
            .manifest_of(device)
            .and_then(|m| m.needs_parent().map(str::to_string));
        let parent_driver = self
            .project
            .device(parent)
            .map(|d| d.driver_id.clone())
            .ok_or_else(|| format!("no device {parent}"))?;

        match expected {
            Some(want) if want != parent_driver => {
                return Err(format!(
                    "this device belongs behind a `{want}`, not a `{parent_driver}`"
                ));
            }
            None => return Err("this device does not live behind a bridge".into()),
            _ => {}
        }

        if let Some(d) = self.project.devices.iter_mut().find(|d| d.id == device) {
            d.parent = Some(parent);
        }
        self.refresh_properties(device);
        Ok(())
    }

    pub fn instance(&self, device: DeviceId) -> Option<&Instance> {
        self.instances.get(&device)
    }

    /// Restore hooks. Loading a saved project rebuilds these directly rather than replaying
    /// `add_device`, which would allocate fresh ids and lose every binding reference.
    pub(crate) fn put_instance(&mut self, device: DeviceId, inst: Instance) {
        self.instances.insert(device, inst);
    }

    /// Public rather than `pub(crate)` so a test can stand a restored house up without a
    /// store behind it — the state a group is recomputed *from* is exactly what has to be
    /// arranged to test that it is recomputed at all.
    pub fn set_state(&mut self, state: BTreeMap<BindingId, Args>) {
        self.state = state;
    }

    pub(crate) fn put_automation(&mut self, a: crate::house::automation::Automation) {
        self.rules_mut().push(a);
    }

    /// Raw access for [`crate::house::automation::RulesMut`], which is the only caller and
    /// recompiles on drop. Everything else goes through `automations()` or `rules_mut()`.
    pub(crate) fn automations_raw(&self) -> &Vec<crate::house::automation::Automation> {
        &self.automations
    }

    pub(crate) fn automations_raw_mut(&mut self) -> &mut Vec<crate::house::automation::Automation> {
        &mut self.automations
    }

    /// Rebuild the compiled program from the rules. Control plane: called when programming
    /// changes, never on the path of a press.
    pub(crate) fn recompile(&mut self) {
        self.program = crate::house::program::Program::build(&self.automations);
        self.bump_revision();
    }

    /// The last page of results this binding sent, if it has sent one.
    ///
    /// Whoever issued the `browse` reads it from here. Nothing expires it: a stale page is a
    /// list somebody was looking at a minute ago, and showing that beats showing nothing while
    /// a re-fetch runs.
    pub fn browse_results(&self, binding: BindingId) -> Option<&BrowseResults> {
        self.browse.get(&binding)
    }

    /// Forget a binding's page — on a fresh `browse`, so a caller that times out cannot read
    /// the previous answer and believe it is the new one.
    pub fn clear_browse(&mut self, binding: BindingId) {
        self.browse.remove(&binding);
    }

    /// How many observable changes the house has been through.
    ///
    /// Only ever compared for equality, never interpreted: what it answers is "is what I
    /// rendered still current". See the field's own note for what it does and does not cover.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Arrange to be told the moment an observable change is committed.
    ///
    /// The adapter reader deliberately never takes the runtime lock. Its pushed reports reach
    /// `journal_state` during normal runtime processing, which calls this listener after the
    /// state is in place. A screen can therefore re-read a self-consistent project immediately,
    /// with no interval probing either the controller or the Zigbee access point.
    pub fn listen_for_revisions(&mut self, listener: impl Fn(u64) + Send + Sync + 'static) {
        self.revision_listener = Some(Arc::new(listener));
    }

    /// Keep a concise, live diagnostic line for the configurator.
    ///
    /// The line itself is [`crate::log`]'s — it goes to stderr and to the ring the Logs page
    /// reads, in the same shape as everything else in the controller. What this adds is the
    /// two things only the runtime knows: which driver a device belongs to, so the driver's
    /// own level decides whether the line is kept at all, and that an operational line is
    /// observable state, so `/events` wakes and a Logs page updates without polling.
    pub fn record_log(
        &mut self,
        device: Option<DeviceId>,
        level: impl Into<String>,
        message: impl Into<String>,
    ) {
        self.push_log(device, level, message);
        self.bump_revision();
    }

    /// The line without the wake-up, for the callers that are about to bump the revision
    /// themselves as part of committing whatever they are logging about.
    ///
    /// Always core's own voice, even when it names a device. No driver level applies: the way
    /// to stop hearing that a bridge has gone offline must not be to turn its driver down.
    ///
    /// It is still filed under whichever driver owns the device, when there is one. A line
    /// about a device belongs to that device's driver whoever said it — somebody reading the
    /// Logs page filtered to a panel, or opening a device's own Logs tab, is asking "what has
    /// happened to this thing", and a handshake that failed is the answer. Leaving the field
    /// empty put every one of them in a system pile with nothing naming the driver they were
    /// about.
    fn push_log(
        &self,
        device: Option<DeviceId>,
        level: impl Into<String>,
        message: impl Into<String>,
    ) {
        let level = crate::log::parse(&level.into()).unwrap_or(tracing::Level::INFO);
        let message = message.into();
        match device.and_then(|id| self.project.device(id)) {
            Some(d) => crate::log::about(&d.driver_id.clone(), device, level, &message),
            None => crate::log::line(device, level, &message),
        }
    }

    /// Core's own line about a named driver — see [`crate::log::about`].
    ///
    /// Not [`Self::record_driver_log`]: that one is the driver speaking and is held to the
    /// driver's level. This is the controller speaking *about* it, which somebody turning a
    /// driver down has not asked to stop hearing.
    pub(crate) fn record_log_about(
        &mut self,
        driver: &str,
        device: Option<DeviceId>,
        level: impl Into<String>,
        message: impl Into<String>,
    ) {
        let level = crate::log::parse(&level.into()).unwrap_or(tracing::Level::INFO);
        crate::log::about(driver, device, level, &message.into());
        self.bump_revision();
    }

    /// A line the *driver* said, held to that driver's level.
    ///
    /// The counterpart to [`Self::push_log`], and the distinction is the whole of the setting:
    /// this is the driver talking about itself — what it sent, what came back, what it made of
    /// a frame — and how much of it is worth keeping is somebody's choice. Wakes the revision
    /// like any other observable line.
    pub(crate) fn record_driver_log(
        &mut self,
        device: Option<DeviceId>,
        level: tracing::Level,
        message: &str,
    ) {
        let driver = device
            .and_then(|id| self.project.device(id))
            .map(|d| d.driver_id.clone());
        match driver {
            Some(driver) => crate::log::driver_line(&driver, device, level, message),
            // A device that has already been forgotten by the time somebody says why. Nothing
            // left to hold it to, so it is kept.
            None => crate::log::line(device, level, message),
        }
        self.bump_revision();
    }

    /// Newest-first bounded operational log. See [`crate::log::recent`].
    pub fn recent_logs(&self, limit: usize) -> Vec<crate::log::LogEntry> {
        crate::log::recent(limit)
    }

    /// Say something to whoever is home. Returns the id, or `None` if this is a repeat.
    ///
    /// The repeat check is not politeness, it is a correctness guard. A Hue bridge replays its
    /// event stream when the socket reconnects, and a controller that comes up on a flaky
    /// network reconnects several times — without this, one bulb somebody paired last week
    /// arrives as a fresh prompt on every reconnect. It matches on kind, device and title
    /// rather than on a timestamp, so the same offer is the same offer however long ago it
    /// came. Dismissing it is what lets an identical one through again, which is right: a
    /// person who cleared the prompt and then re-paired the bulb does want telling twice.
    ///
    /// See [`Runtime::seen_hue_button_reports`] for the same problem solved at the wire.
    pub fn notify_user(
        &mut self,
        kind: impl Into<String>,
        device: Option<DeviceId>,
        title: impl Into<String>,
        body: impl Into<String>,
    ) -> Option<u64> {
        let (kind, title, body) = (kind.into(), title.into(), body.into());
        if self
            .notifications
            .iter()
            .any(|n| !n.seen && n.kind == kind && n.device == device && n.title == title)
        {
            return None;
        }
        if self.notifications.len() >= MAX_NOTIFICATIONS {
            self.notifications.pop_front();
        }
        self.next_notification += 1;
        let id = self.next_notification;
        self.notifications.push_back(Notification {
            id,
            at: self.now(),
            kind,
            device,
            title,
            body,
            about: None,
            seen: false,
            severity: Severity::Info,
            category: None,
            camera: None,
            image: None,
            rooms: None,
            until: None,
        });
        self.bump_revision();
        Some(id)
    }

    /// Put this camera's picture with a notification, as it looks now.
    ///
    /// Taken now rather than when somebody opens it: "who rang" is a question about the moment
    /// the bell went, and a picture fetched ten minutes later is of an empty porch. Fetched on its
    /// own thread because this runs with the runtime locked, and a recorder can take a second to
    /// answer. Until it has, or if it never does, the image route falls back to the camera as it
    /// is now — late is better than nothing for a person looking at their phone.
    pub fn attach_snapshot(&mut self, id: u64, camera: BindingId) {
        let Some(n) = self.notifications.iter_mut().find(|n| n.id == id) else {
            return;
        };
        n.camera = Some(camera);
        n.image = None;
        if let Some(source) = crate::house::camera::snapshot(self, camera) {
            if let Some(n) = self.notifications.iter_mut().find(|n| n.id == id) {
                n.image = Some(format!("/notifications/image?id={id}"));
            }
            std::thread::spawn(move || match crate::house::camera::fetch(&source) {
                Ok((mime, bytes)) => crate::house::camera::keep(id, mime, bytes),
                Err(e) => tracing::warn!("picture for notification {id}: {e}"),
            });
        }
        self.bump_revision();
    }

    /// Learn where each device is, and follow it when it moves.
    ///
    /// An address is a lease. Every house here runs DHCP, so the number a bridge answers on is
    /// not a fact about the bridge — and a project that stores one as though it were is a
    /// project that breaks on a router reboot, with nothing to say about why. The usual advice
    /// is to go and set a reservation for every device in the house, which is asking somebody
    /// to do the controller's job.
    ///
    /// So: while a device is answering where it is expected, remember what the network calls
    /// it. When it stops and that same identity turns up elsewhere, rewrite the address. The
    /// identity has to be learned *before* the move — nothing can be matched afterwards
    /// otherwise — which is why this runs on every scan rather than only when something looks
    /// broken.
    ///
    /// Only the device's own address property is touched, never an inherited one: a Hue bulb
    /// reads its bridge's address, and the bridge is what moved.
    ///
    /// Returns what was rewritten, for the log.
    pub fn follow_addresses(
        &mut self,
        found: &[crate::discovery::survey::Sighting],
    ) -> Vec<(DeviceId, String, String)> {
        use std::collections::BTreeMap;

        let host = |value: &str| value.split(':').next().unwrap_or(value).trim().to_string();
        let at: BTreeMap<String, &crate::discovery::survey::Sighting> =
            found.iter().map(|s| (s.address.clone(), s)).collect();
        let by_identity: BTreeMap<String, &crate::discovery::survey::Sighting> = found
            .iter()
            .filter_map(|s| s.identity().map(|id| (id, s)))
            .collect();

        // Read first, write second: the borrow checker aside, deciding while iterating over
        // devices whose properties are about to change is how a rename half-applies.
        let mut learn: Vec<(DeviceId, String)> = Vec::new();
        let mut moved: Vec<(DeviceId, String, String, String)> = Vec::new();
        for device in &self.project.devices {
            let Some((key, value)) = device
                .properties
                .iter()
                .find(|(key, _)| key.to_lowercase().contains("address"))
                .and_then(|(key, value)| value.as_str().map(|v| (key.clone(), v.to_string())))
            else {
                continue;
            };
            let where_it_is = host(&value);
            if where_it_is.is_empty() {
                continue;
            }
            match at.get(&where_it_is) {
                // Answering where it is expected. Remember what it is called, so there is
                // something to match on the day it moves.
                Some(sighting) => {
                    if let Some(identity) = sighting.identity()
                        && device.found_as.as_deref() != Some(identity.as_str())
                    {
                        learn.push((device.id, identity));
                    }
                }
                // Gone from where it was. If what it calls itself is answering somewhere else,
                // that is the same device on a new lease.
                None => {
                    if let Some(identity) = &device.found_as
                        && let Some(sighting) = by_identity.get(identity)
                        && sighting.address != where_it_is
                    {
                        // The port is ours, not the lease's: a Hue bridge is `:443` and a Roku
                        // `:8060`, and rewriting the whole value would drop it.
                        let port = value
                            .strip_prefix(&where_it_is)
                            .filter(|rest| rest.starts_with(':'))
                            .unwrap_or("");
                        moved.push((
                            device.id,
                            key,
                            value.clone(),
                            format!("{}{port}", sighting.address),
                        ));
                    }
                }
            }
        }

        for (device, identity) in learn {
            if let Some(record) = self.project.device_mut(device) {
                record.found_as = Some(identity);
                self.project_dirty = true;
            }
        }
        let mut rewritten = Vec::new();
        for (device, key, was, now) in moved {
            let Some(record) = self.project.device_mut(device) else {
                continue;
            };
            record.properties.insert(key, Value::String(now.clone()));
            self.project_dirty = true;
            let name = record.name.clone();
            self.record_log(
                Some(device),
                "info",
                format!("{name} moved from {was} to {now}; following it"),
            );
            rewritten.push((device, was, now));
        }
        if !rewritten.is_empty() {
            self.touched();
        }
        rewritten
    }

    /// Every address the project already reaches something at.
    ///
    /// Read from the devices rather than remembered, because a project can gain a device by
    /// import, by restore, or by another screen — none of which pass through the code that
    /// raised a prompt about it.
    pub fn addresses_in_project(&self) -> std::collections::BTreeSet<String> {
        self.project
            .devices
            .iter()
            .flat_map(|device| self.project.resolved_properties(device.id))
            .filter(|(key, _)| key.to_lowercase().contains("address"))
            .filter_map(|(_, value)| value.as_str().map(str::to_string))
            // A property may carry a port the survey never had.
            .map(|address| {
                address
                    .split(':')
                    .next()
                    .unwrap_or(&address)
                    .trim()
                    .to_string()
            })
            .filter(|address| !address.is_empty())
            .collect()
    }

    /// Say something about a thing at an address, so it can be withdrawn once that thing is in
    /// the project — see [`Runtime::dismiss_about`].
    pub fn notify_about(
        &mut self,
        kind: impl Into<String>,
        address: &str,
        title: impl Into<String>,
        body: impl Into<String>,
    ) -> Option<u64> {
        let id = self.notify_user(kind, None, title, body)?;
        if let Some(n) = self.notifications.iter_mut().find(|n| n.id == id) {
            n.about = Some(address.to_string());
        }
        Some(id)
    }

    /// Withdraw whatever was being said about a thing at this address.
    ///
    /// "Found a Hue bridge" has done its job the moment the bridge is in the project, and
    /// leaving it for somebody to clear by hand is how a bell stops being read. Called when a
    /// device is adopted, against every address it turned out to reach.
    pub fn dismiss_about(&mut self, address: &str) -> bool {
        let ids: Vec<u64> = self
            .notifications
            .iter()
            .filter(|n| !n.seen && n.about.as_deref() == Some(address))
            .map(|n| n.id)
            .collect();
        let hit = !ids.is_empty();
        for id in ids {
            self.dismiss_notification(Some(id));
        }
        hit
    }

    /// Newest first, because a notification list is read from the top and abandoned.
    pub fn notifications(&self, include_seen: bool) -> Vec<Notification> {
        self.notifications
            .iter()
            .rev()
            .filter(|n| include_seen || !n.seen)
            .cloned()
            .collect()
    }

    /// Mark one read, or every one when `id` is `None`. False if there was no such notification.
    ///
    /// Marked rather than removed: a person who dismisses a prompt and then wonders what it
    /// said has somewhere to look, and the ring drops it soon enough anyway.
    pub fn dismiss_notification(&mut self, id: Option<u64>) -> bool {
        let mut hit = false;
        for n in self.notifications.iter_mut() {
            if id.is_none_or(|wanted| n.id == wanted) && !n.seen {
                n.seen = true;
                hit = true;
            }
        }
        if hit {
            self.bump_revision();
        }
        hit
    }

    pub(crate) fn bump_revision(&mut self) {
        self.revision += 1;
        if let Some(listener) = &self.revision_listener {
            listener(self.revision);
        }
    }

    /// Say that something a person could see has changed, where that is not already implied by
    /// a state change or a rule edit — a device renamed, a room created, a driver installed.
    pub fn touched(&mut self) {
        self.bump_revision();
    }

    pub(crate) fn bump_automation_counter(&mut self, seen: u32) {
        self.next_automation = self.next_automation.max(seen);
    }

    /// Take everything waiting for the wire. Called by the I/O layer.
    pub fn take_outbox(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.outbox)
    }

    pub fn outbox_len(&self) -> usize {
        self.outbox.len()
    }

    pub fn state_of(&self, binding: BindingId) -> Option<&Args> {
        self.state.get(&binding)
    }

    /// Every binding's last-known state, for the API and the AI's room digest.
    pub fn all_state(&self) -> &BTreeMap<BindingId, Args> {
        &self.state
    }

    pub fn contract_of(&self, binding: BindingId) -> Option<&Resolved> {
        let binding_record = self.project.binding(binding)?;
        if let Some(contract) = self
            .project
            .device(binding_record.device)
            .and_then(|device| device.simulation.as_ref())
            .and_then(|simulation| simulation.contracts.get(&binding_record.local))
        {
            return Some(contract);
        }
        // Dynamic adapter children carry their last resolved contract in the project.  This is
        // deliberately ahead of the in-memory cache: it survives a restart on a different LAN,
        // where the coordinator cannot re-present its inventory before Testing Mode is enabled.
        if let Some(contract) = self
            .project
            .device(binding_record.device)
            .and_then(|device| device.dynamic_contracts.get(&binding_record.local))
        {
            return Some(contract);
        }
        // An adapter node first: its contract was resolved against what that one device said it
        // could do, and the manifest it would otherwise fall through to describes a coordinator.
        if let Some(resolved) = self.node_contracts.get(&binding) {
            return Some(resolved);
        }
        // A group next, for the same reason: what it can do came from its members, not from the
        // manifest, which describes groups in general.
        if let Some(resolved) = self.group_contracts.get(&binding) {
            return Some(resolved);
        }
        let b = binding_record;
        let driver_id = &self.project.device(b.device)?.driver_id;
        self.drivers.get(driver_id)?.contracts.get(&b.local)
    }

    /// Restore adapter-child contracts before a coordinator has had a chance to inventory.
    ///
    /// New projects persist the exact resolved contract in `Device::dynamic_contracts`. Older
    /// projects do not have that field, so migrate them from the binding kind and durable state.
    /// This inference is intentionally conservative: it restores only capabilities proven by a
    /// value the device already reported. The next live inventory replaces it with the adapter's
    /// exact answer and persists that answer for subsequent restarts.
    pub(crate) fn restore_dynamic_node_contracts(&mut self) {
        let candidates = self
            .project
            .devices
            .iter()
            .filter(|device| {
                device.parent.is_some()
                    && device
                        .properties
                        .get(Self::NODE_PROPERTY)
                        .and_then(Value::as_str)
                        .is_some()
            })
            .filter_map(|device| {
                let binding = self.project.bindings_of(device.id).next()?;
                Some((
                    device.id,
                    binding.id,
                    binding.local,
                    binding.proxy_type.clone(),
                    binding.name.clone(),
                    device.dynamic_contracts.get(&binding.local).cloned(),
                ))
            })
            .collect::<Vec<_>>();

        for (device, binding, local, kind, name, saved) in candidates {
            let resolved = match saved {
                Some(contract) => contract,
                None => {
                    let Some(proxy) = self.proxies.get(&kind) else {
                        continue;
                    };
                    let state = self.state.get(&binding);
                    let mut capabilities = Args::new();
                    match kind.as_str() {
                        "sensor" => {
                            let boolean =
                                state.is_some_and(|values| values.contains_key("detected"));
                            capabilities.insert("is_boolean".into(), Value::Bool(boolean));
                            capabilities.insert(
                                "has_battery".into(),
                                Value::Bool(
                                    state.is_some_and(|values| values.contains_key("battery")),
                                ),
                            );
                            if boolean {
                                capabilities.insert("auto_clear_seconds".into(), Value::from(0));
                                let lower = name.to_ascii_lowercase();
                                let sensor_kind = if lower.contains("motion") {
                                    "motion"
                                } else if lower.contains("door") {
                                    "door"
                                } else if lower.contains("window") {
                                    "window"
                                } else {
                                    "occupancy"
                                };
                                capabilities.insert("kind".into(), Value::from(sensor_kind));
                            }
                        }
                        "light" => {
                            capabilities.insert(
                                "dimmer".into(),
                                Value::Bool(state.is_some_and(|values| {
                                    values.contains_key("level")
                                        || values.contains_key("brightness")
                                })),
                            );
                            capabilities.insert(
                                "supports_cct".into(),
                                Value::Bool(state.is_some_and(|values| {
                                    values.contains_key("kelvin") || values.contains_key("mirek")
                                })),
                            );
                            capabilities.insert(
                                "supports_color".into(),
                                Value::Bool(state.is_some_and(|values| {
                                    (values.contains_key("hue") && values.contains_key("sat"))
                                        || (values.contains_key("x") && values.contains_key("y"))
                                })),
                            );
                        }
                        _ => {}
                    }
                    let Ok(contract) = proxy.resolve(&capabilities) else {
                        continue;
                    };
                    contract
                }
            };
            if let Some(record) = self.project.device_mut(device) {
                record.dynamic_contracts.insert(local, resolved.clone());
            }
            self.node_contracts.insert(binding, resolved);
        }
    }

    // -- groups ----------------------------------------------------------------------------
    //
    // See `crate::group` for what a group is and why the fan-out lives here rather than in a
    // driver module.

    /// Is this device a group?
    pub fn is_group(&self, device: DeviceId) -> bool {
        self.project
            .device(device)
            .is_some_and(|d| d.driver_id == crate::group::DRIVER_ID)
    }

    /// The devices in a group, in project order so the tree does not reshuffle between reads.
    pub fn members_of(&self, group: DeviceId) -> Vec<DeviceId> {
        self.project
            .devices
            .iter()
            .filter(|d| d.group == Some(group))
            .map(|d| d.id)
            .collect()
    }

    /// Put a device in a group, or take it out with `None`.
    ///
    /// Refuses to put a group inside a group. Nesting is not forbidden because it is hard —
    /// `dispatch` already has a depth guard — but because a member is a device someone can
    /// point at, and "the group of groups of lights" is not something anyone points at.
    pub fn set_group(&mut self, member: DeviceId, group: Option<DeviceId>) -> Result<(), String> {
        if let Some(g) = group {
            if !self.is_group(g) {
                return Err(format!("device {g} is not a group"));
            }
            if self.is_group(member) {
                return Err("a group cannot be put inside another group".into());
            }
            if member == g {
                return Err("a group cannot contain itself".into());
            }
        }
        let was = self
            .project
            .devices
            .iter()
            .find(|d| d.id == member)
            .ok_or_else(|| format!("no device {member}"))?
            .group;

        self.project
            .devices
            .iter_mut()
            .find(|d| d.id == member)
            .expect("just found it")
            .group = group;

        // Both ends move: the group it left can do more now, the one it joined possibly less.
        for g in [was, group].into_iter().flatten() {
            self.recompute_group_contract(g);
        }
        Ok(())
    }

    /// Ask the common bridge behind a logical group's members to manage or describe native
    /// grouped control. Drivers that did not opt into `group_control` are indistinguishable from
    /// an unsupported topology, which keeps this additive for every existing group.
    pub fn group_native(
        &mut self,
        group: DeviceId,
        operation: GroupOperation,
    ) -> Result<(GroupResponse, Vec<Event>), String> {
        if !self.is_group(group) {
            return Err(format!("device {group} is not a group"));
        }
        let binding = self
            .project
            .bindings_of(group)
            .next()
            .map(|binding| binding.id)
            .ok_or_else(|| format!("group {group} has no binding"))?;
        let mut events = Vec::new();
        let response = self
            .invoke_native_group(binding, operation, 0, &mut events)
            .map_err(|error| error.to_string())?
            .unwrap_or_default();
        Ok((response, events))
    }

    /// Build one bridge-level request only when every member binding is behind the same provider.
    /// A mixed bridge, a direct light, or a legacy driver returns `None` and takes the established
    /// fan-out path unchanged.
    fn invoke_native_group(
        &mut self,
        binding: BindingId,
        operation: GroupOperation,
        depth: u32,
        events: &mut Vec<Event>,
    ) -> Result<Option<GroupResponse>, DispatchError> {
        let Some(group_binding) = self.project.binding(binding).cloned() else {
            return Err(DispatchError::UnknownBinding(binding));
        };
        if !self.is_group(group_binding.device) {
            return Ok(None);
        }
        let proxy_type = group_binding.proxy_type;
        let mut parent = None;
        let mut members = Vec::new();
        for device in self.members_of(group_binding.device) {
            let Some(record) = self.project.device(device) else {
                return Ok(None);
            };
            let Some(candidate_parent) = record.parent else {
                return Ok(None);
            };
            if parent.is_some_and(|current| current != candidate_parent) {
                return Ok(None);
            }
            parent = Some(candidate_parent);
            let Some(member_binding) = self
                .project
                .bindings_of(device)
                .find(|member| member.proxy_type == proxy_type)
            else {
                return Ok(None);
            };
            let Some(instance) = self.instances.get(&device).cloned() else {
                return Ok(None);
            };
            members.push(GroupMember {
                device,
                proxy: member_binding.local,
                instance,
                state: self
                    .state
                    .get(&member_binding.id)
                    .cloned()
                    .unwrap_or_default(),
            });
        }
        if members.is_empty() {
            return Ok(None);
        }
        let Some(parent) = parent else {
            return Ok(None);
        };
        let Some(provider) = self.project.device(parent) else {
            return Ok(None);
        };
        let Some(loaded) = self.drivers.get(&provider.driver_id) else {
            return Ok(None);
        };
        if !loaded.manifest.driver.group_control {
            return Ok(None);
        }
        let module = loaded.module.clone();
        let request = GroupRequest {
            group: group_binding.device,
            name: self
                .project
                .device(group_binding.device)
                .map(|device| device.name.clone())
                .unwrap_or_default(),
            state: self.state.get(&binding).cloned().unwrap_or_default(),
            members,
            operation,
        };
        let member_devices: std::collections::BTreeSet<DeviceId> =
            request.members.iter().map(|member| member.device).collect();
        let Some(instance) = self.instances.get_mut(&parent) else {
            return Err(DispatchError::NoDriver(parent));
        };
        let mut response = module.on_group(instance, &request);

        // Unsupported/refused means "use the old path". Ignoring calls in that response keeps a
        // buggy provider from both issuing a grouped request and triggering per-member fallback.
        if !matches!(
            response.disposition,
            GroupDisposition::Handled | GroupDisposition::Queued
        ) {
            response.calls.clear();
            response.members.clear();
            return Ok(Some(response));
        }

        self.process(parent, std::mem::take(&mut response.calls), depth, events)?;
        for mut member in std::mem::take(&mut response.members) {
            if !member_devices.contains(&member.device) {
                self.record_log(
                    Some(parent),
                    "warn",
                    format!(
                        "native group provider returned state for non-member device {}",
                        member.device
                    ),
                );
                continue;
            }
            if let Some(scratch) = member.scratch.take()
                && let Some(instance) = self.instances.get_mut(&member.device)
            {
                instance.scratch = scratch;
            }
            let mut safe = Vec::new();
            for call in member.calls {
                if matches!(
                    &call,
                    HostCall::Notify { .. } | HostCall::SetState { .. } | HostCall::Log { .. }
                ) {
                    safe.push(call);
                } else {
                    self.record_log(
                        Some(parent),
                        "warn",
                        format!(
                            "native group provider attempted I/O through member device {}",
                            member.device
                        ),
                    );
                }
            }
            self.process(member.device, safe, depth, events)?;
        }
        Ok(Some(response))
    }

    /// Ask the one controller behind a scene to publish, describe, detach, or recall it.
    pub fn scene_native(
        &mut self,
        scene: crate::house::scene::SceneId,
        operation: SceneOperation,
    ) -> Result<(SceneResponse, Vec<Event>), String> {
        if self.project.scene(scene).is_none() {
            return Err(format!("no scene {scene}"));
        }
        let mut events = Vec::new();
        let response = self
            .invoke_native_scene(scene, operation, 0, &mut events)
            .map_err(|error| error.to_string())?
            .unwrap_or_default();
        Ok((response, events))
    }

    /// Build a provider request only when every scene light resolves to one opted-in controller.
    fn invoke_native_scene(
        &mut self,
        scene_id: crate::house::scene::SceneId,
        operation: SceneOperation,
        depth: u32,
        events: &mut Vec<Event>,
    ) -> Result<Option<SceneResponse>, DispatchError> {
        use crate::house::scene::SceneAuthority;

        let Some(scene) = self.project.scene(scene_id).cloned() else {
            return Ok(None);
        };
        let mut actions: BTreeMap<(DeviceId, LocalId), Vec<SceneAction>> = BTreeMap::new();
        for step in &scene.steps {
            let Some(binding) = self.project.binding(step.binding) else {
                continue;
            };
            actions
                .entry((binding.device, binding.local))
                .or_default()
                .push(SceneAction {
                    command: step.command.clone(),
                    args: step.args.clone(),
                });
        }
        if actions.is_empty() {
            return Ok(None);
        }

        let mut members = Vec::new();
        let mut controllers = Vec::new();
        for ((device, proxy), actions) in actions {
            let Some(instance) = self.instances.get(&device).cloned() else {
                return Ok(None);
            };
            controllers.push(self.project.scene_controller(device));
            members.push(SceneMember {
                device,
                proxy,
                instance,
                actions,
            });
        }
        controllers.sort_unstable();
        controllers.dedup();
        let controller = match &scene.borrowed {
            Some(source) => {
                if controllers
                    .iter()
                    .any(|candidate| *candidate != source.controller)
                {
                    return Ok(None);
                }
                source.controller
            }
            None => {
                let [controller] = controllers.as_slice() else {
                    return Ok(None);
                };
                *controller
            }
        };
        let Some(provider) = self.project.device(controller) else {
            return Ok(None);
        };
        let Some(loaded) = self.drivers.get(&provider.driver_id) else {
            return Ok(None);
        };
        if !loaded.manifest.driver.scene_control {
            return Ok(None);
        }
        let module = loaded.module.clone();
        let effects = scene
            .animation
            .effects
            .iter()
            .filter_map(|effect| {
                let binding = self.project.binding(effect.binding)?;
                Some(SceneEffect {
                    device: binding.device,
                    effect: effect.effect.clone(),
                })
            })
            .collect();
        let request = SceneRequest {
            scene: scene.id,
            name: scene.title.clone(),
            ownership: match scene.authority {
                SceneAuthority::Juno => SceneOwnership::Juno,
                SceneAuthority::Borrowed => SceneOwnership::Borrowed,
            },
            resource: scene
                .borrowed
                .as_ref()
                .map(|source| source.resource.clone()),
            members,
            animation: crate::driver::SceneAnimation {
                enabled: scene.animation.enabled,
                palette: scene
                    .animation
                    .palette
                    .iter()
                    .map(|color| ScenePaletteColor {
                        x: color.x,
                        y: color.y,
                        brightness: color.brightness,
                    })
                    .collect(),
                speed: scene.animation.speed,
                auto_dynamic: scene.animation.auto_dynamic,
                effects,
            },
            operation,
        };
        let member_devices: std::collections::BTreeSet<DeviceId> =
            request.members.iter().map(|member| member.device).collect();
        let Some(instance) = self.instances.get_mut(&controller) else {
            return Err(DispatchError::NoDriver(controller));
        };
        let mut response = module.on_scene(instance, &request);
        if !matches!(
            response.disposition,
            GroupDisposition::Handled | GroupDisposition::Queued
        ) {
            response.calls.clear();
            response.members.clear();
            return Ok(Some(response));
        }

        self.process(
            controller,
            std::mem::take(&mut response.calls),
            depth,
            events,
        )?;
        for mut member in std::mem::take(&mut response.members) {
            if !member_devices.contains(&member.device) {
                self.record_log(
                    Some(controller),
                    "warn",
                    format!(
                        "native scene provider returned state for non-member device {}",
                        member.device
                    ),
                );
                continue;
            }
            if let Some(scratch) = member.scratch.take()
                && let Some(instance) = self.instances.get_mut(&member.device)
            {
                instance.scratch = scratch;
            }
            let safe: Vec<HostCall> = member
                .calls
                .into_iter()
                .filter(|call| {
                    matches!(
                        call,
                        HostCall::Notify { .. } | HostCall::SetState { .. } | HostCall::Log { .. }
                    )
                })
                .collect();
            self.process(member.device, safe, depth, events)?;
        }
        Ok(Some(response))
    }

    /// Work out what a group can do, from who is in it now.
    ///
    /// Called whenever membership changes and once on restore, because a contract computed from
    /// the project cannot be stored with it — the members' own contracts come from drivers,
    /// which are installed afresh at every start.
    pub fn recompute_group_contract(&mut self, group: DeviceId) {
        let bindings: Vec<BindingId> = self.project.bindings_of(group).map(|b| b.id).collect();
        for binding in bindings {
            let Some(proxy_type) = self.project.binding(binding).map(|b| b.proxy_type.clone())
            else {
                continue;
            };

            // A member contributes the binding that speaks the same contract the group does: a
            // group of lights is the intersection of its members *as lights*, and a member that
            // also happens to be a sensor has nothing to say about that.
            let member_bindings: Vec<BindingId> = self
                .members_of(group)
                .into_iter()
                .flat_map(|m| {
                    self.project
                        .bindings_of(m)
                        .map(|b| b.id)
                        .collect::<Vec<_>>()
                })
                .filter(|b| {
                    self.project
                        .binding(*b)
                        .is_some_and(|b| b.proxy_type == proxy_type)
                })
                .collect();

            let contracts: Vec<&Resolved> = member_bindings
                .iter()
                .filter_map(|b| {
                    self.node_contracts.get(b).or_else(|| {
                        let bind = self.project.binding(*b)?;
                        let driver_id = &self.project.device(bind.device)?.driver_id;
                        self.drivers.get(driver_id)?.contracts.get(&bind.local)
                    })
                })
                .collect();

            let resolved = crate::group::intersect(&proxy_type, &contracts);
            self.group_contracts.insert(binding, resolved);
        }
    }

    /// The group binding that speaks for this one, if its device is in a group. In bindings
    /// rather than devices, because that is what a control surface draws.
    pub fn group_binding_of(&self, member: BindingId) -> Option<BindingId> {
        self.group_binding_for(member)
    }

    /// The member bindings this one stands for, empty unless it is a group's.
    pub fn member_bindings_of(&self, group_binding: BindingId) -> Vec<BindingId> {
        let Some(b) = self.project.binding(group_binding) else {
            return Vec::new();
        };
        if !self.is_group(b.device) {
            return Vec::new();
        }
        let proxy_type = b.proxy_type.clone();
        self.members_of(b.device)
            .into_iter()
            .flat_map(|m| {
                self.project
                    .bindings_of(m)
                    .map(|x| x.id)
                    .collect::<Vec<_>>()
            })
            .filter(|x| {
                self.project
                    .binding(*x)
                    .is_some_and(|x| x.proxy_type == proxy_type)
            })
            .collect()
    }

    /// The group binding that speaks for this one, if its device is in a group.
    fn group_binding_for(&self, member: BindingId) -> Option<BindingId> {
        let b = self.project.binding(member)?;
        let group = self.project.device(b.device)?.group?;
        self.project
            .bindings_of(group)
            .find(|g| g.proxy_type == b.proxy_type)
            .map(|g| g.id)
    }

    /// Work out a group's state from its members', and record it as the group's own.
    ///
    /// A group has no hardware to report, so without this its tile reads `—` while the three
    /// lights under it are plainly on. The rules are the ones a person would use looking at the
    /// room: it is **on** if any member is on, because a group with one light lit is not off;
    /// its **level** is the average of the members that are on, because the average of a lit
    /// bulb and a dark one is not what the room looks like. Anything the members disagree about
    /// and that has no sensible middle — a color — is left out rather than guessed at.
    pub fn refresh_group_state(&mut self, group: DeviceId, events: &mut Vec<Event>) {
        let group_bindings: Vec<(BindingId, String)> = self
            .project
            .bindings_of(group)
            .map(|b| (b.id, b.proxy_type.clone()))
            .collect();

        for (binding, proxy_type) in group_bindings {
            let members: Vec<BindingId> = self
                .members_of(group)
                .into_iter()
                .flat_map(|m| {
                    self.project
                        .bindings_of(m)
                        .map(|b| b.id)
                        .collect::<Vec<_>>()
                })
                .filter(|b| {
                    self.project
                        .binding(*b)
                        .is_some_and(|b| b.proxy_type == proxy_type)
                })
                .collect();

            let states: Vec<&Args> = members.iter().filter_map(|b| self.state.get(b)).collect();
            if states.is_empty() {
                continue;
            }

            let on = states
                .iter()
                .any(|s| s.get("on").and_then(Value::as_bool).unwrap_or(false));
            let lit: Vec<u64> = states
                .iter()
                .filter(|s| s.get("on").and_then(Value::as_bool).unwrap_or(false))
                .filter_map(|s| s.get("level").and_then(Value::as_u64))
                .collect();

            let mut next: Vec<(String, Value)> = vec![("on".into(), Value::Bool(on))];
            // A level is always written when the members have one, including zero. Leaving the
            // old value when nothing is lit is not "no opinion" — it is the last opinion, and a
            // group of four dark bulbs went on reading `on 100%` because `on: false` was
            // written over a `level: 100` that nobody cleared.
            if states.iter().any(|s| s.get("level").is_some()) {
                let mean = if lit.is_empty() {
                    0
                } else {
                    lit.iter().sum::<u64>() / lit.len() as u64
                };
                next.push(("level".into(), Value::from(mean)));
            }
            // Online if any member is: a group is reachable while any of it is.
            if states.iter().any(|s| s.get("online").is_some()) {
                let online = states
                    .iter()
                    .any(|s| s.get("online").and_then(Value::as_bool).unwrap_or(false));
                next.push(("online".into(), Value::Bool(online)));
            }

            let entry = self.state.entry(binding).or_default();
            let mut changed = Vec::new();
            for (key, value) in next {
                if entry.get(&key) != Some(&value) {
                    entry.insert(key.clone(), value.clone());
                    changed.push((key, value));
                }
            }
            for (key, value) in changed {
                events.push(Event::State {
                    binding,
                    key,
                    value,
                });
            }
        }
    }

    /// Bring every group back in line with its members: what it can do, and where it stands.
    ///
    /// Both have to happen after a restore, and for the same reason — they are derived from the
    /// members rather than owned by the group, so neither survives being saved. A group's
    /// *contract* cannot, because the members' contracts come from drivers installed afresh at
    /// every start. Its *state* must not, because it was written when the members were last
    /// heard from: a group saved while its lights were on came back claiming `on 100%` over
    /// four bulbs that had since been switched off, and stayed wrong until somebody touched one.
    pub fn refresh_all_groups(&mut self) {
        let mut events = Vec::new();
        let groups: Vec<DeviceId> = self
            .project
            .devices
            .iter()
            .filter(|d| d.driver_id == crate::group::DRIVER_ID)
            .map(|d| d.id)
            .collect();
        for g in groups {
            self.recompute_group_contract(g);
            self.refresh_group_state(g, &mut events);
        }
    }

    /// Recompute every group. For restore, where membership arrives before the drivers do.
    pub fn recompute_all_group_contracts(&mut self) {
        let groups: Vec<DeviceId> = self
            .project
            .devices
            .iter()
            .filter(|d| d.driver_id == crate::group::DRIVER_ID)
            .map(|d| d.id)
            .collect();
        for g in groups {
            self.recompute_group_contract(g);
        }
    }

    // -- adapters --------------------------------------------------------------------------
    //
    // A protocol stack in its own process. Everything here is bookkeeping around
    // `crate::driver::adapter`, which owns the pipe and the supervision; this decides which
    // processes should exist, turns frames into ordinary dispatch, and adopts nodes.

    /// The property an adopted node's adapter id is kept under.
    ///
    /// One name for every adapter, because the routing table is core's and a driver that chose
    /// its own would be a driver core cannot route.
    pub const NODE_PROPERTY: &'static str = "node";

    /// Where an adapter's own state is kept on its device — see `Up::Config`.
    ///
    /// Named here rather than spelled in three places, because one of them is the one that keeps
    /// it out of what a screen is sent.
    pub const ADAPTER_CONFIG_PROPERTY: &'static str = "adapter config";

    /// The property a node's per-device settings are kept under.
    ///
    /// The adapter is the only thing that knows which knobs a given model has — the answer lives
    /// in a converters database that changes weekly — so it is recorded at adopt time and read
    /// back by `actions_for` rather than recomputed.
    pub const SETTINGS_PROPERTY: &'static str = "settings";

    /// Which coordinator devices exist, and for which adapter driver.
    ///
    /// A coordinator is a device on an adapter driver with no parent — the bridge itself. Its
    /// device id doubles as the `coord` on every frame, so there is nothing to allocate and
    /// nothing that can drift out of step with the project.
    fn coordinators(&self) -> Vec<(String, DeviceId)> {
        // Drivers whose adapter says it talks to exactly one thing. For those the device somebody
        // configured *is* the coordinator: a media service has one server and nothing behind it,
        // so waiting for a child would mean an adapter that never starts.
        let single: std::collections::BTreeSet<&str> = self
            .drivers
            .values()
            .filter(|d| {
                d.manifest
                    .adapter
                    .as_ref()
                    .is_some_and(|adapter| adapter.single)
            })
            .map(|d| d.manifest.driver.id.as_str())
            .collect();
        self.project
            .devices
            .iter()
            .filter(|d| d.simulation.is_none())
            // A coordinator is a radio *under* its adapter, not the adapter itself. Both are the
            // same driver, so the parent is what separates them — and it separates a coordinator
            // from a mesh node too, whose parent is the coordinator rather than the adapter.
            .filter(|d| {
                if single.contains(d.driver_id.as_str()) {
                    d.parent.is_none()
                } else {
                    d.parent
                        .is_some_and(|p| self.adapter_device(&d.driver_id) == Some(p))
                }
            })
            .map(|d| (d.driver_id.clone(), d.id))
            .collect()
    }

    /// Nodes an adapter has offered that nothing in the project claims.
    pub fn pending_nodes(&self) -> &BTreeMap<String, Vec<(u32, crate::driver::Node)>> {
        &self.pending
    }

    /// What drivers have reported they can see, minus whatever has since been adopted.
    ///
    /// Filtered on the way out rather than on the way in, so adopting one takes it off the
    /// list immediately instead of at whatever point its bridge next reports. A driver is
    /// therefore free to keep reporting everything it can see and never track what was taken —
    /// which it has no way to know anyway, since the project is not something a driver sees.
    pub fn offered_devices(&self) -> Vec<(DeviceId, &driver_sdk::Candidate)> {
        self.offers
            .iter()
            .flat_map(|(reporter, devices)| devices.iter().map(move |c| (*reporter, c)))
            .filter(|(reporter, candidate)| !self.already_adopted(*reporter, candidate))
            .collect()
    }

    /// Whether this offer is a device the project already has behind that bridge.
    ///
    /// Matched on the identifying properties the *child's own manifest* declares, which is the
    /// same evidence `reconcile_child_candidate` uses when adopting one. A bridge's address and
    /// key travel alongside a child candidate and appear in no child manifest, so they cannot
    /// make every bulb look like the same bulb; `Light id` can and does.
    fn already_adopted(&self, reporter: DeviceId, candidate: &driver_sdk::Candidate) -> bool {
        let Some(manifest) = self.manifest_of_driver(&candidate.driver_id) else {
            return false;
        };
        let identity: Vec<(&str, &Value)> = manifest
            .property
            .iter()
            .filter_map(|property| {
                candidate
                    .properties
                    .get(&property.name)
                    .filter(|value| !value.is_null())
                    .map(|value| (property.name.as_str(), value))
            })
            .collect();
        // Nothing that identifies it means nothing that could match it. Saying "already there"
        // on no evidence would silently hide a device somebody is waiting for.
        if identity.is_empty() {
            return false;
        }
        self.project.children_of(reporter).any(|device| {
            identity
                .iter()
                .all(|(key, value)| device.properties.get(*key) == Some(*value))
        })
    }

    /// Forget what a device was offering — it has gone, or been removed.
    fn forget_offers(&mut self, device: DeviceId) {
        self.offers.remove(&device);
    }

    /// Which device, if any, is the adapter node `node` behind coordinator `coord`.
    fn device_of_node(&self, coord: u32, node: &str) -> Option<DeviceId> {
        self.project
            .devices
            .iter()
            .find(|d| {
                d.parent == Some(coord)
                    && d.properties
                        .get(Self::NODE_PROPERTY)
                        .and_then(Value::as_str)
                        .is_some_and(|n| n == node)
            })
            .map(|d| d.id)
    }

    /// Adopt one offered node into the project.
    ///
    /// `room` is where it goes. A node that named a room of its own gets that one — matched
    /// strictly, created if it is genuinely new — and everything else lands where the caller
    /// said. See [`crate::driver::adapter::Node::room`] for why a suggestion is safe and a
    /// driver making rooms whenever it liked would not be.
    /// `room` is where to put it when the node does not say — and `None` is a real answer.
    ///
    /// Nothing invents one further down. A house's first room is not a guess, it is the order
    /// somebody happened to add rooms in, and a security partition or a panel's own zones filed
    /// into whichever bedroom sorts first is worse than a device sitting unplaced with a label
    /// saying so.
    pub fn adopt_node(
        &mut self,
        driver_id: &str,
        coord: DeviceId,
        node: &crate::driver::Node,
        room: Option<crate::house::project::RoomId>,
    ) -> Result<DeviceId, String> {
        self.adopt_presented_node(driver_id, coord, node, room, true)
    }

    /// The device that *is* an adapter — the process, not a radio it talks to.
    ///
    /// An adapter is a whole foreign system behind a child process, and until now it had no
    /// device at all: the first radio adopted for it stood in as the top of the tree. That left
    /// nowhere to put anything true of the adapter rather than of one radio — how it is
    /// configured, whether the process is up, what it has dropped — and it made a house with two
    /// access points look like two unrelated systems.
    ///
    /// It is the one device of this driver with no parent. Its radios hang under it and their
    /// nodes under those, so the tree says what the system actually is.
    pub fn adapter_device(&self, driver_id: &str) -> Option<DeviceId> {
        self.project
            .devices
            .iter()
            .find(|d| d.driver_id == driver_id && d.parent.is_none() && d.simulation.is_none())
            .map(|d| d.id)
    }

    /// Make sure an installed adapter has its device, and answer with it.
    ///
    /// On install rather than on first adopt: the reason this device exists is to be the place an
    /// adapter is configured, and configuring it is something somebody does *before* there is a
    /// radio to adopt.
    pub fn ensure_adapter_device(&mut self, driver_id: &str) -> Result<DeviceId, String> {
        if let Some(existing) = self.adapter_device(driver_id) {
            return Ok(existing);
        }
        let name = self
            .drivers
            .get(driver_id)
            .map(|l| l.manifest.driver.name.clone())
            .unwrap_or_else(|| driver_id.to_string());
        self.add_device(driver_id, &name)
    }

    /// Adopt an offered node, with control over whether its suggested room may create one.
    ///
    /// Manual adoption treats a commissioned system's room title as authoritative and may make
    /// that room. Automatic adoption is deliberately narrower: it files an exact match, while a
    /// mismatch stays unplaced for the installer to move. That keeps a Sonos player named
    /// "Lounge TV" from manufacturing a second physical room beside "Living Room".
    fn adopt_presented_node(
        &mut self,
        driver_id: &str,
        coord: DeviceId,
        node: &crate::driver::Node,
        fallback: Option<crate::house::project::RoomId>,
        create_suggested_room: bool,
    ) -> Result<DeviceId, String> {
        if self.drivers.get(driver_id).is_none() {
            return Err(format!("driver `{driver_id}` is not loaded"));
        }
        if let Some(existing) = self.device_of_node(coord, &node.node) {
            return Ok(existing);
        }
        // Resolved before anything is created, so a node claiming a proxy this controller does
        // not have leaves no half-built device behind.
        let proxy = self
            .proxies
            .get(&node.kind)
            .ok_or_else(|| format!("`{}` is not a proxy this controller knows", node.kind))?;
        let resolved = proxy
            .resolve(&node.capabilities)
            .map_err(|e| e.join("; "))?;

        let suggested = node.room.trim();
        let target = if create_suggested_room {
            self.room_named(suggested, fallback)
        } else if suggested.is_empty() {
            fallback
        } else {
            self.project
                .rooms
                .iter()
                .find(|room| {
                    room.title.eq_ignore_ascii_case(suggested)
                        || room
                            .aliases
                            .iter()
                            .any(|alias| alias.eq_ignore_ascii_case(suggested))
                })
                .map(|room| room.id)
        };

        let (device, binding) = self
            .project
            .install_node(driver_id, &node.name, &node.kind, coord);
        if let Some(record) = self.project.device_mut(device) {
            record.dynamic_contracts.insert(1, resolved.clone());
        }
        self.node_contracts.insert(binding, resolved);
        self.instances.insert(device, Instance::new(device));
        self.set_property(device, Self::NODE_PROPERTY, Value::from(node.node.clone()));
        // What this node can be *configured* to do, as against commanded. Kept on the device
        // because `actions_for` has to answer for a device the adapter may not have re-offered
        // since the controller started — the offer is gone the moment it is adopted, and asking
        // the adapter again would make the answer depend on whether a radio is awake.
        //
        // Written even when empty. "This device has no knobs" is an answer, and the only thing
        // that distinguishes a door contact from a node adopted before adapters reported any.
        self.set_property(
            device,
            Self::SETTINGS_PROPERTY,
            Value::from(node.settings.clone()),
        );
        if let Some(target) = target {
            self.project.assign(target, binding);
            // A room that has just gained a television or a receiver may now have somewhere for
            // its picture and sound to end up. See `infer_room_endpoints`.
            self.infer_room_endpoints(target);
        }

        // An offered node already said whether the coordinator can reach it. Keep that answer
        // when it becomes a device: otherwise a newly added battery sensor reads "not reported
        // yet" until it happens to wake again, which makes a working device look unfinished.
        let _ = self.force_state(binding, "online", Value::Bool(node.online));

        // Routable immediately, rather than from the next `Present`. Without this a device
        // works only after its coordinator happens to re-inventory, so the first thing anybody
        // does with a freshly adopted node silently does nothing.
        {
            let mut map = self.adapters.node_of.lock();
            map.insert(device, (coord, node.node.clone()));
        }

        // No longer something to offer.
        if let Some(list) = self.pending.get_mut(driver_id) {
            list.retain(|(c, n)| !(*c == coord && n.node == node.node));
        }
        Ok(device)
    }

    /// Start what should be running, stop what should not, and apply whatever arrived.
    ///
    /// Called from the background loop. The adapter's own reader threads never touch `Runtime` —
    /// they park frames on the inbox and return — so this is the only place adapter traffic
    /// becomes state, and it runs with the lock already held, exactly like every other tick.
    pub fn tick_adapters(&mut self) -> Vec<Event> {
        if self.testing_mode() {
            self.inbox.lock().clear();
            self.adapters.stop_all();
            return Vec::new();
        }
        let mut events = Vec::new();
        let coordinators = self.coordinators();

        // An adapter runs if and only if some device uses it. The project is the enable state;
        // there is no flag to drift.
        let wanted: std::collections::BTreeSet<String> =
            coordinators.iter().map(|(id, _)| id.clone()).collect();
        for surplus in self.adapters.surplus(&wanted) {
            self.adapters.stop(&surplus);
        }

        for (driver_id, coord) in &coordinators {
            let Some(loaded) = self.drivers.get(driver_id) else {
                continue;
            };
            let Some(decl) = loaded.manifest.adapter.clone() else {
                continue;
            };
            let cwd = self.plugin_dir.join(driver_id);
            // Beside the house, not inside the package: the package tree is replaced at every
            // start, and an adapter's identity and device database have to survive that.
            let state = self.adapter_state_dir.join(driver_id);
            let decoders = self.decoder_dir();
            let inbox = Arc::clone(&self.inbox);
            let wake = Arc::clone(&self.adapter_wake);
            let started = self
                .adapters
                .ensure(driver_id, &decl, &cwd, &state, &decoders, {
                    let id = driver_id.to_string();
                    move |frame| {
                    inbox.lock().push_back((id.clone(), frame));
                    // The frame is in the queue before notifying, so the worker can never wake
                    // to an empty queue because of this reader. Coalescing is intentional: one
                    // wake drains every report a busy Zigbee mesh delivered back-to-back.
                    let (pending, ready) = &*wake;
                    *pending.lock() = true;
                    ready.notify_one();
                    }
                })
                .is_some();
            if !started {
                continue;
            }
            // Idempotent: `open` returns immediately for a coordinator already up.
            let address = self.address_of(*coord).unwrap_or_default();
            // A service the controller runs itself has no address to enter and never will: its
            // adapter is on the same machine as its container. So core says where it is, from the
            // port the manifest already declares for its web interface — which is the same port
            // its API is on, and is now written in exactly one place. The adapter used to carry a
            // default of its own, which is two numbers to keep in step and one of them silently
            // wrong the first time a port moved.
            let address = match (address.is_empty(), decl.single, decl.web_port) {
                (true, true, Some(port)) => format!("127.0.0.1:{port}"),
                _ => address,
            };
            // A radio with no address is one nobody has finished adding, and opening it would be
            // a connection to nothing.
            if !address.is_empty() || decl.single {
                let config = self
                    .project
                    .device(*coord)
                    .and_then(|d| d.properties.get(Self::ADAPTER_CONFIG_PROPERTY).cloned());
                // Resolved, so a coordinator behind a bridge inherits what it should. The
                // adapter takes what it needs and ignores the rest — which properties matter
                // is the thing its own manifest declared.
                let props = self.project.resolved_properties(*coord);
                self.adapters
                    .open(driver_id, *coord, &address, config, props);
                if decl.single {
                    // Dispatch routes a command by looking the device up in `node_of`, which is
                    // built from what a coordinator reports it has behind it. A service reports
                    // nothing behind it, so without this every command to it is dropped with
                    // "not behind any running coordinator" — which is true of a mesh node and
                    // nonsense about the server itself.
                    self.adapters
                        .node_of
                        .lock()
                        .insert(*coord, (*coord, String::new()));
                }
            }
        }

        self.report_adapter_health(&coordinators, &mut events);
        self.report_blocked_adapters();

        let drained: Vec<(String, crate::driver::Up)> = self.inbox.lock().drain(..).collect();
        for (driver, frame) in drained {
            self.apply_up(&driver, frame, &mut events);
        }

        self.adapters.flush();
        events
    }

    /// What the container behind one adapter has been saying.
    ///
    /// Refused for anything that is not a docker-backed adapter, on the same grounds as
    /// [`Self::reset_adapter_container`]: the set of things a caller can read is the set of
    /// containers this controller started.
    pub fn adapter_container_log(&self, device: DeviceId, lines: u32) -> Result<String, String> {
        let driver_id = self
            .project
            .device(device)
            .map(|d| d.driver_id.clone())
            .ok_or("no such device")?;
        if !self
            .drivers
            .get(&driver_id)
            .and_then(|d| d.manifest.adapter.as_ref())
            .is_some_and(|a| a.docker.is_some())
        {
            return Err("that device's driver does not run a container".into());
        }
        self.adapters.container_log(&driver_id, lines)
    }

    /// Clear the accounts a service is holding, keeping everything else it knows.
    ///
    /// The recovery to reach for first — see [`Self::reset_adapter_container`] for the one that
    /// throws the library away with them, and `DockerDecl::credentials` for why a driver has to
    /// say which files these are.
    ///
    /// The credential the *project* holds is dropped in the same breath. Leaving it would mean an
    /// adapter that comes back, tries a password for an account that no longer exists, is refused,
    /// and reports the same dead end it was just brought out of.
    pub fn forget_adapter_credentials(&mut self, device: DeviceId) -> Result<String, String> {
        let driver_id = self
            .project
            .device(device)
            .map(|d| d.driver_id.clone())
            .ok_or("no such device")?;
        let decl = self
            .drivers
            .get(&driver_id)
            .and_then(|d| d.manifest.adapter.as_ref())
            .and_then(|a| a.docker.clone())
            .ok_or("that device's driver does not run a container")?;
        self.adapters.forget_credentials(&driver_id, &decl)?;
        if let Some(record) = self.project.devices.iter_mut().find(|d| d.id == device) {
            record.properties.remove(Self::ADAPTER_CONFIG_PROPERTY);
            self.project_dirty = true;
        }
        self.refresh_properties(device);
        self.notify_user(
            "adapter_signin_cleared",
            Some(device),
            format!("{driver_id} was signed in again"),
            "Its accounts were cleared and the controller made itself a new one. Everything else \
             the service knows — its library, and anything signed in to it — is untouched.",
        );
        Ok(driver_id)
    }

    /// Throw away the container behind one adapter, and everything it had learned.
    ///
    /// Offered because the alternative is a driver that is installed, correct and silent for ever
    /// — see [`crate::driver::docker::Containers::reset`] for the state this exists to escape.
    /// Refused for anything that is not a docker-backed adapter, so it cannot become a general
    /// "delete this device's data".
    pub fn reset_adapter_container(&mut self, device: DeviceId) -> Result<String, String> {
        let driver_id = self
            .project
            .device(device)
            .map(|d| d.driver_id.clone())
            .ok_or("no such device")?;
        let decl = self
            .drivers
            .get(&driver_id)
            .and_then(|d| d.manifest.adapter.as_ref())
            .and_then(|a| a.docker.clone())
            .ok_or("that device's driver does not run a container")?;
        self.adapters.reset_container(&driver_id, &decl);
        self.notify_user(
            "adapter_reset",
            Some(device),
            format!("{driver_id} was started again from scratch"),
            "Its container and everything it had learned were removed. It comes back in a \
             moment as a new one.",
        );
        Ok(driver_id)
    }

    /// Tell somebody when an adapter cannot start for a reason nothing in the house can fix.
    ///
    /// Docker, in practice: a driver whose manifest names an image, installed onto a controller
    /// that has no container runtime. Everything looks right — the driver is installed, the
    /// device is in the project, the page is there — and nothing will ever happen. A log line is
    /// not enough for that; it has to reach whoever is looking at the house.
    ///
    /// `notify_user` only lets the first of an identical title through, so this being called
    /// several times a second costs one prompt, not a stream of them.
    fn report_blocked_adapters(&mut self) {
        for (driver_id, why) in self.adapters.blocked() {
            let name = self
                .drivers
                .get(&driver_id)
                .map(|d| d.manifest.driver.name.clone())
                .unwrap_or_else(|| driver_id.clone());
            let device = self.adapter_device(&driver_id);
            self.notify_user(
                "adapter_blocked",
                device,
                format!("{name} cannot start"),
                format!("{why}. It stays installed and will start by itself once that is fixed."),
            );
        }
    }

    /// Say whether each adapter's process is up, on the adapter's own device.
    ///
    /// The adapter device is a `bridge` — that is what the manifests declare and what the tree
    /// draws — and a bridge has `online` and `count` in its contract. Nothing was writing either
    /// of them: `Up::Status` reports a *radio*, so a coordinator's binding carried
    /// `online: true` while the adapter above it carried an empty state object for ever. The one
    /// device whose whole reason to exist is "where the process health lives" therefore read as
    /// never having reported, and no rule could act on a protocol stack dying.
    ///
    /// Only on change, and that is why the binding is read back rather than a counter kept: this
    /// runs on every tick, and a notification per tick would fill the journal and the event
    /// stream with an answer that has not moved.
    fn report_adapter_health(
        &mut self,
        coordinators: &[(String, DeviceId)],
        events: &mut Vec<Event>,
    ) {
        use crate::driver::manifest::Runtime as RuntimeKind;

        let alive: std::collections::BTreeSet<String> = self
            .adapters
            .health()
            .into_iter()
            .filter(|(_, running, _, _)| *running)
            .map(|(id, ..)| id)
            .collect();

        let drivers: Vec<String> = self
            .drivers
            .values()
            .filter(|d| d.manifest.driver.runtime == RuntimeKind::Adapter)
            .map(|d| d.manifest.driver.id.clone())
            .collect();

        for driver_id in drivers {
            let Some(device) = self.adapter_device(&driver_id) else {
                continue;
            };
            // An adapter whose manifest presents something other than a bridge has nowhere to be
            // told this, and it is not this function's business to insist that it should.
            let Some((binding, local)) = self
                .project
                .bindings_of(device)
                .find(|b| b.proxy_type == "bridge")
                .map(|b| (b.id, b.local))
            else {
                continue;
            };

            let online = alive.contains(&driver_id);
            let count = coordinators.iter().filter(|(id, _)| *id == driver_id).count() as u64;
            let state = self.state_of(binding);
            let said_online = state.and_then(|s| s.get("online")).and_then(Value::as_bool);
            let said_count = state.and_then(|s| s.get("count")).and_then(Value::as_u64);

            let mut calls = Vec::new();
            if said_online != Some(online) {
                let mut args = Args::new();
                args.insert("online".into(), Value::Bool(online));
                calls.push(HostCall::Notify {
                    proxy: local,
                    name: "online_changed".into(),
                    args,
                });
            }
            if said_count != Some(count) {
                let mut args = Args::new();
                args.insert("count".into(), Value::from(count));
                calls.push(HostCall::Notify {
                    proxy: local,
                    name: "child_count_changed".into(),
                    args,
                });
            }
            if calls.is_empty() {
                continue;
            }
            let before = self.cause;
            self.cause = Cause::Device;
            let _ = self.process(device, calls, 0, events);
            self.cause = before;
        }
    }

    /// Where a coordinator lives. The first string property whose name ends in `address`.
    ///
    /// A convention rather than a fixed key because the word in front of it is the driver's to
    /// choose — "Coordinator address" reads correctly on a radio and "Controller address" on a
    /// Control4 processor, and forcing one of them on the other would put a wrong word in the
    /// one field an installer has to type into.
    fn address_of(&self, device: DeviceId) -> Option<String> {
        let d = self.project.device(device)?;
        let manifest = self.drivers.get(&d.driver_id)?.manifest.clone();
        manifest
            .property
            .iter()
            .find(|p| p.name.to_lowercase().ends_with("address"))
            .and_then(|p| d.properties.get(&p.name))
            .and_then(Value::as_str)
            .map(str::to_string)
    }

    /// Turn one frame from an adapter into whatever it means here.
    fn apply_up(&mut self, driver: &str, frame: crate::driver::Up, events: &mut Vec<Event>) {
        use crate::driver::Up;
        // This is the adapter ingress boundary. Keep the decoded wire frame before a converter,
        // proxy contract, or state comparison can reject part of it: when a mesh device looks
        // stale, the Logs page must be able to answer whether the radio reported anything at
        // all. `Config` can contain a network key, so its contents are deliberately redacted.
        self.trace_adapter_frame(&frame);
        match frame {
            Up::Hello { .. } | Up::Result { .. } => {}
            Up::Log { level, message } => {
                // The adapter's own line, held to the adapter driver's level like anything
                // else it says. Not attributed to a device: an adapter speaks for a radio and
                // everything behind it, and picking one of its nodes would be inventing a
                // source.
                crate::log::driver_line(
                    driver,
                    None,
                    crate::log::parse(&level).unwrap_or(tracing::Level::INFO),
                    &message,
                );
                self.bump_revision();
                events.push(Event::Log {
                    device: 0,
                    level,
                    msg: message,
                });
            }
            Up::Status {
                coord,
                online,
                detail,
            } => {
                if let Some(driver_id) = self.project.device(coord).map(|d| d.driver_id.clone()) {
                    self.adapters
                        .set_coordinator_status(&driver_id, coord, online, detail);
                }
                // A coordinator is a device like any other, so this is an ordinary
                // notification on its bridge binding rather than a second kind of state.
                let local = self
                    .project
                    .bindings_of(coord)
                    .find(|b| b.proxy_type == "bridge")
                    .map(|b| b.local);
                if let Some(local) = local {
                    let mut args = Args::new();
                    args.insert("online".into(), Value::Bool(online));
                    let before = self.cause;
                    self.cause = Cause::Device;
                    let _ = self.process(
                        coord,
                        vec![HostCall::Notify {
                            proxy: local,
                            name: "online_changed".into(),
                            args,
                        }],
                        0,
                        events,
                    );
                    self.cause = before;
                }
                // `detail` carries visible operational phases even when `online` does not change
                // (for example a Zigbee network opening for joins), so it needs its own redraw.
                self.touched();
            }
            Up::Detail { coord, data } => {
                // Straight into the adapter's cache and no further. Core does not know what a
                // driver's screen draws and must not start guessing — this is the same
                // arrangement as `Up::Config`, minus the persistence, because a live view of a
                // radio is worthless the moment the process holding it restarts.
                if let Some(driver_id) = self.project.device(coord).map(|d| d.driver_id.clone()) {
                    self.adapters.set_coordinator_detail(&driver_id, coord, data);
                }
                // Deliberately no `touched()`. Nothing in the house changed, and the only thing
                // that reads this is the driver's own page, which asks for it on its own timer —
                // a mesh under load publishes several times a second, and bumping the revision
                // that often would have every screen in the house re-reading the project to
                // find out that a battery sensor said 84% again.
            }
            Up::Config { coord, config } => {
                // Stored verbatim and never read here — see `Up::Config`. It comes straight
                // back on the next `Open`.
                //
                // And written to disk, which is the whole point of the frame and was missing:
                // `set_property` changes the project in memory and nothing marked it dirty, so a
                // network key or a service credential lived exactly as long as the controller
                // did. The symptom is the one that frame's own documentation warns about — a mesh
                // that cannot be restored onto a replacement radio, every device paired again on
                // foot with the label in hand.
                //
                // Only when it differs. This arrives on every open and on every reconnect, and
                // rewriting the project for an answer identical to the one already held would put
                // a disk write on the reconnect path of a radio that is flapping.
                let unchanged = self
                    .project
                    .device(coord)
                    .and_then(|d| d.properties.get(Self::ADAPTER_CONFIG_PROPERTY))
                    == Some(&config);
                if !unchanged {
                    self.set_property(coord, Self::ADAPTER_CONFIG_PROPERTY, config);
                    self.project_dirty = true;
                }
            }
            Up::Present { coord, nodes } => self.present_nodes(coord, nodes, events),
            Up::Push { coord, node, calls } => {
                // An empty node is the coordinator talking about itself. A radio always has one
                // behind its report; a service has one server and nothing behind it, so there is
                // no name to give and the coordinator is the subject.
                let found = match node.is_empty() {
                    true => self.project.device(coord).map(|d| d.id),
                    false => self.device_of_node(coord, &node),
                };
                let Some(device) = found else {
                    // A node nobody has adopted talking is normal on a mesh — it is in the
                    // offers list, and its reports are not state until somebody says it is
                    // theirs.
                    return;
                };
                // Everything a device says about itself is the device's own doing, whatever
                // set it off. Attribution is what the habit miner runs on.
                let before = self.cause;
                self.cause = Cause::Device;
                // Said out loud when it fails. This was `let _ =`, and a node whose frames core
                // could not apply looked identical to a node that had said nothing: every press
                // on a paired remote arrived here and was dropped in silence, while the mesh, the
                // decoder and the contract all read as healthy. An adapter getting this wrong is
                // a bug in the adapter, and the only way anybody finds out is if core says so.
                if let Err(e) = self.process(device, calls, 0, events) {
                    let name = self
                        .project
                        .device(device)
                        .map(|d| d.name.clone())
                        .unwrap_or_else(|| node.clone());
                    self.record_log(
                        Some(device),
                        "warn",
                        format!("{name}: dropped a pushed report — {e}"),
                    );
                }
                self.cause = before;
            }
        }
    }

    /// One device's whole inventory, as it currently is.
    ///
    /// Shared by [`crate::driver::Up::Present`] and [`HostCall::Present`], because an adapter in
    /// its own process and an in-process driver holding one socket are answering the same
    /// question and must reconcile identically. When they were two code paths only the adapter's
    /// had the settings refresh, and a native bridge's nodes went permanently stale.
    fn present_nodes(
        &mut self,
        coord: DeviceId,
        nodes: Vec<crate::driver::Node>,
        events: &mut Vec<Event>,
    ) {
        let Some(driver_id) = self.project.device(coord).map(|d| d.driver_id.clone()) else {
            return;
        };

        // What the manifest said this driver may grow. A kind that is not on the list is dropped
        // here, at the one door every node comes through, rather than trusted because it arrived
        // over a pipe we opened — the whole point of `[children]` is that a security panel cannot
        // present a `lock`, and a check the adapter path skipped would be no check at all.
        let (allowed, auto_adopt): (Vec<crate::driver::Node>, bool) =
            match self.drivers.get(&driver_id) {
                None => return,
                Some(loaded) => {
                    let manifest = loaded.manifest.clone();
                    let (ok, refused): (Vec<_>, Vec<_>) = nodes
                        .into_iter()
                        .partition(|n| manifest.may_present(&n.kind));
                    for node in refused {
                        self.record_log(
                            Some(coord),
                            "warn",
                            format!(
                                "`{driver_id}` offered `{}` as a `{}`, which its manifest does not \
                             allow it to present — add it to [children] proxies if that is right",
                                node.name, node.kind
                            ),
                        );
                    }
                    (ok, manifest.auto_adopts_children())
                }
            };
        let nodes = allowed;

        {
            // The routing table first, so a command for an already-adopted node works
            // before anybody looks at the offers.
            let known: Vec<(u32, String, Option<DeviceId>)> = nodes
                .iter()
                .map(|n| (coord, n.node.clone(), self.device_of_node(coord, &n.node)))
                .collect();
            self.adapters.reconcile(coord, &nodes, &|c, node| {
                known
                    .iter()
                    .find(|(kc, kn, _)| *kc == c && kn == node)
                    .and_then(|(_, _, d)| *d)
            });

            // Refresh what an already-adopted node says it can be configured to do.
            //
            // Recorded at adopt time too, but not only there: a node adopted before its
            // adapter reported settings has none, and a firmware update or a converters
            // release can add a knob to a device somebody adopted a year ago. An inventory
            // is the adapter's current answer, so taking it here means the actions offered
            // for a device track the device rather than the day it was added.
            for (_, node_id, device) in &known {
                let (Some(device), Some(node)) =
                    (*device, nodes.iter().find(|n| &n.node == node_id))
                else {
                    continue;
                };
                self.set_property(
                    device,
                    Self::SETTINGS_PROPERTY,
                    Value::from(node.settings.clone()),
                );
                let binding = self.project.bindings_of(device).next().map(|b| b.id);
                if let Some(binding) = binding {
                    // An adapter's inventory is its current answer about the far side.
                    // Keep the resolved contract in step too: converters gain device
                    // capabilities over time, and a node paired before that must not stay
                    // permanently generic just because it was already adopted.
                    if let Some(proxy) = self.proxies.get(&node.kind)
                        && let Ok(resolved) = proxy.resolve(&node.capabilities)
                    {
                        let local = self
                            .project
                            .binding(binding)
                            .map(|record| record.local)
                            .unwrap_or(1);
                        if let Some(record) = self.project.device_mut(device) {
                            record.dynamic_contracts.insert(local, resolved.clone());
                        }
                        self.node_contracts.insert(binding, resolved);
                    }
                    events.extend(self.force_state(binding, "online", Value::Bool(node.online)));
                }
            }
            // Rewritten rather than merged: a node that has left the mesh stops being
            // offered, which a merge would never notice.
            let offers: Vec<(u32, crate::driver::Node)> = nodes
                .into_iter()
                .filter(|n| self.device_of_node(coord, &n.node).is_none())
                .map(|n| (coord, n))
                .collect();
            let automatic = if auto_adopt {
                offers
                    .iter()
                    .map(|(_, node)| node.clone())
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            let entry = self.pending.entry(driver_id.clone()).or_default();
            entry.retain(|(c, _)| *c != coord);
            entry.extend(offers);
            // Inventories carry the driver's live answer about nodes that are not adopted
            // yet as well as reachability and capabilities of those that are. There may be
            // no state key to journal for a newly discovered sensor, but the configurator
            // must still redraw the instant the Zigbee access point streams it in.
            self.touched();

            // Some already-commissioned systems own an authoritative device inventory. Their
            // manifest can opt into adopting that snapshot immediately. A node whose current
            // title matches a Juno room is filed there; a mismatch remains an ordinary unplaced
            // device for the installer to move. In particular, a Sonos player named "Lounge TV"
            // must not create a second physical room beside "Living Room". Open mesh/radio
            // drivers leave this false because hearing something is not consent to add it.
            if auto_adopt {
                let fallback = self.project.rooms.first().map(|room| room.id);
                for node in automatic {
                    if node.room.trim().is_empty() && fallback.is_none() {
                        self.record_log(
                            Some(coord),
                            "warn",
                            format!(
                                "`{driver_id}` asked to auto-adopt `{}` without naming a room, \
                                 but the project has no fallback room",
                                node.name
                            ),
                        );
                        continue;
                    }
                    if let Err(error) =
                        self.adopt_presented_node(&driver_id, coord, &node, fallback, false)
                    {
                        self.record_log(
                            Some(coord),
                            "warn",
                            format!("could not auto-adopt `{}`: {error}", node.name),
                        );
                    }
                }
            }
        }
    }

    /// Show the adapter frame that just entered Core, without exposing adapter configuration
    /// secrets. `Up` is the exact protocol object received from the adapter's stdout pipe.
    fn trace_adapter_frame(&mut self, frame: &crate::driver::Up) {
        use crate::driver::Up;
        let coord = match frame {
            Up::Present { coord, .. }
            | Up::Push { coord, .. }
            | Up::Config { coord, .. }
            | Up::Detail { coord, .. }
            | Up::Status { coord, .. } => Some(*coord),
            Up::Hello { .. } | Up::Result { .. } | Up::Log { .. } => None,
        };
        let device = match frame {
            Up::Push { coord, node, .. } => self.device_of_node(*coord, node).or(Some(*coord)),
            _ => coord,
        };
        let source = coord
            .and_then(|id| self.project.device(id))
            .is_some_and(|item| item.driver_id == "juno.zigbee")
            .then_some("Zigbee adapter")
            .unwrap_or("adapter");
        let payload = match frame {
            Up::Config { coord, .. } => {
                format!(r#"{{\"f\":\"config\",\"coord\":{coord},\"config\":\"[redacted]\"}}"#)
            }
            // Summarised, not redacted. A mesh's whole neighbour table is republished whenever
            // anything on the radio moves, and written out in full it is tens of kilobytes a
            // line — enough to push everything worth reading out of the log within a minute.
            Up::Detail { coord, data } => {
                let size = serde_json::to_string(data).map_or(0, |t| t.len());
                format!(r#"{{\"f\":\"detail\",\"coord\":{coord},\"data\":\"[{size} bytes]\"}}"#)
            }
            _ => serde_json::to_string(frame)
                .unwrap_or_else(|_| "[could not serialize frame]".into()),
        };
        // The driver's own wire, so the driver's level decides whether it is kept — this is
        // the raw-printing case, and `debug` is what raw printing is worth.
        self.record_driver_log(device, tracing::Level::DEBUG, &format!("raw {source} ← {payload}"));
    }

    /// A dotted path into a JSON value. `counts.total`, `network.channel`.
    ///
    /// Objects only. An index into an array would need a syntax, and the one place a pane wants
    /// a list is a table — which takes the whole array and walks it itself.
    fn dig<'a>(value: &'a Value, path: &str) -> Option<&'a Value> {
        path.split('.').try_fold(value, |at, key| at.get(key))
    }

/// The module and its driver id for a device. Returns an `Arc` clone so the caller can
    /// then borrow `self` mutably to reach the instance.
    fn driver_for(&self, device: DeviceId) -> Option<(Arc<dyn DriverModule>, String)> {
        let driver_id = self.project.device(device)?.driver_id.clone();
        let loaded = self.drivers.get(&driver_id)?;
        Some((loaded.module.clone(), driver_id))
    }

    // -- dispatch ------------------------------------------------------------------------

    /// Issue a command. The single entry point for the UI, automations, and the AI.
    pub fn command(
        &mut self,
        binding: BindingId,
        cmd: &str,
        args: &Args,
    ) -> Result<Vec<Event>, DispatchError> {
        let mut events = Vec::new();
        self.dispatch(binding, cmd, args, 0, &mut events)?;
        Ok(events)
    }

    /// `args` plus `launch_id`, when this is a `launch_app` at a device that asked for one.
    ///
    /// `None` means nothing was added, so the caller keeps the arguments it already had rather
    /// than paying for a clone on every command in the house.
    ///
    /// A driver only gets this if its manifest declares `[driver] app_platform`, because a box
    /// that reports its own installed apps already knows better than any table — see
    /// [`crate::house::apps`]. An explicit `launch_id` from the caller is left alone: somebody
    /// testing a channel number by hand is the one case where the table should not win.
    fn launch_id_for(&self, device: DeviceId, cmd: &str, args: &Args) -> Option<Args> {
        if cmd != "launch_app" || args.contains_key("launch_id") {
            return None;
        }
        let platform = self.manifest_of(device)?.driver.app_platform.as_deref()?;
        let app = args.get("app").and_then(|a| a.as_str())?;
        let id = self.app_catalog.launch_id(app, platform)?;

        let mut out = args.clone();
        out.insert("launch_id".into(), serde_json::Value::from(id));
        Some(out)
    }

    fn dispatch(
        &mut self,
        binding: BindingId,
        cmd: &str,
        args: &Args,
        depth: u32,
        events: &mut Vec<Event>,
    ) -> Result<(), DispatchError> {
        if depth > MAX_DEPTH {
            return Err(DispatchError::TooDeep);
        }

        let (device, local) = {
            let b = self
                .project
                .binding(binding)
                .ok_or(DispatchError::UnknownBinding(binding))?;
            (b.device, b.local)
        };

        // Hand a launch the string its own platform uses for that app. Done here rather than in
        // the room command because every path arrives here — a keypad, a rule, the assistant, an
        // installer poking one device — and a driver that needs the id needs it from all of them.
        let enriched = self.launch_id_for(device, cmd, args);
        let args = enriched.as_ref().unwrap_or(args);

        // Gate: does this device actually support this command, with these arguments?
        {
            let contract = self
                .contract_of(binding)
                .ok_or(DispatchError::UnknownBinding(binding))?;
            let proxy = self
                .proxies
                .get(&contract.proxy_type)
                .ok_or_else(|| DispatchError::UnknownProxy(contract.proxy_type.clone()))?;
            proxy
                .validate_call(contract, cmd, args)
                .map_err(|e| DispatchError::Rejected(binding, e))?;
        }

        // Somebody else telling this light what to do has ended any fade it was in; a fade
        // longer than it can do alone is stepped by core instead of clamped by the driver.
        self.interrupt_ramp(binding);
        if let Some(started) = self.begin_long_ramp(binding, cmd, args, events) {
            return started;
        }

        // Prefer one vendor-native group request when every member shares an opted-in bridge.
        // Refusal includes stale/mismatched vendor membership, and deliberately falls through to
        // the established per-member behavior so a Hue-side edit never makes the lights unusable.
        if self.is_group(device) {
            if let Some(response) = self.invoke_native_group(
                binding,
                GroupOperation::Command {
                    command: cmd.to_string(),
                    args: args.clone(),
                },
                depth,
                events,
            )? && matches!(
                response.disposition,
                GroupDisposition::Handled | GroupDisposition::Queued
            ) {
                return Ok(());
            }

            // Otherwise fan out. Members go through this same function, so each one is validated
            // against its own contract, journalled with its own cause, and counted in the same
            // event list.
            let proxy_type = self
                .project
                .binding(binding)
                .map(|b| b.proxy_type.clone())
                .unwrap_or_default();
            let members: Vec<BindingId> = self
                .members_of(device)
                .into_iter()
                .flat_map(|m| {
                    self.project
                        .bindings_of(m)
                        .map(|b| b.id)
                        .collect::<Vec<_>>()
                })
                .filter(|b| {
                    self.project
                        .binding(*b)
                        .is_some_and(|b| b.proxy_type == proxy_type)
                })
                .collect();

            // Every member is tried even when one fails: a bulb that has been unplugged should
            // not keep the other two off. The first failure is what the caller hears about,
            // which is the same bargain `validate()` makes elsewhere — say everything you can
            // do, then report what went wrong.
            let mut first_err = None;
            for member in members {
                if let Err(e) = self.dispatch(member, cmd, args, depth + 1, events)
                    && first_err.is_none()
                {
                    first_err = Some(e);
                }
            }
            return match first_err {
                Some(e) => Err(e),
                None => Ok(()),
            };
        }

        if self.testing_mode()
            || self
                .project
                .device(device)
                .is_some_and(|candidate| candidate.simulation.is_some())
        {
            return self.dispatch_simulated(binding, cmd, args, depth, events);
        }

        // A node presented by an in-process driver is driven through its parent, and it has to
        // be: the address, the credential and the open socket belong to the panel, and calls
        // returned here go out on the panel's transport. Sending this to the node's own device
        // would reach the same module with an instance that owns no connection.
        //
        // Adapter nodes do not come this way — `adapters.node_of` routes them down the pipe
        // instead, and the parent process holds the radio for exactly the same reason.
        if let Some((parent, node)) = self.node_parent(device)
            && !self.is_adapter(parent)
        {
            let kind = self
                .project
                .binding(binding)
                .map(|b| b.proxy_type.clone())
                .unwrap_or_default();
            let (module, _) = self
                .driver_for(parent)
                .ok_or(DispatchError::NoDriver(parent))?;
            let inst = self
                .instances
                .get_mut(&parent)
                .ok_or(DispatchError::NoDriver(parent))?;
            let calls = module.on_node_command(inst, &node, &kind, cmd, args);
            return self.process(parent, calls, depth, events);
        }

        let (module, _) = self
            .driver_for(device)
            .ok_or(DispatchError::NoDriver(device))?;
        let inst = self
            .instances
            .get_mut(&device)
            .ok_or(DispatchError::NoDriver(device))?;
        let calls = module.on_command(inst, local, cmd, args);

        self.process(device, calls, depth, events)
    }

    fn dispatch_simulated(
        &mut self,
        binding: BindingId,
        cmd: &str,
        args: &Args,
        depth: u32,
        events: &mut Vec<Event>,
    ) -> Result<(), DispatchError> {
        let (device, local, contract, proxy) = {
            let binding_record = self
                .project
                .binding(binding)
                .ok_or(DispatchError::UnknownBinding(binding))?;
            let contract = self
                .contract_of(binding)
                .cloned()
                .ok_or(DispatchError::UnknownBinding(binding))?;
            let proxy = self
                .proxies
                .get(&contract.proxy_type)
                .cloned()
                .ok_or_else(|| DispatchError::UnknownProxy(contract.proxy_type.clone()))?;
            (binding_record.device, binding_record.local, contract, proxy)
        };
        let seed = self.state.get(&binding).cloned().unwrap_or_default();
        let calls = {
            let instance = self.simulation_instances.entry(binding).or_insert_with(|| {
                let mut instance = Instance::new(device);
                instance.scratch = seed;
                instance
            });
            crate::driver::dummy::Dummy::resolved("Simulation".into(), proxy, local, &contract)
                .on_command(instance, local, cmd, args)
        };
        self.process(device, calls, depth, events)
    }

    /// Set a state key or fire a declared event through the same contract-generated behavior
    /// used by a persistent dummy and Testing Mode.
    pub fn simulate_report(
        &mut self,
        binding: BindingId,
        key: &str,
        value: Value,
        params: Option<Value>,
    ) -> Result<Vec<Event>, DispatchError> {
        let (device, local, contract, proxy) = {
            let binding_record = self
                .project
                .binding(binding)
                .ok_or(DispatchError::UnknownBinding(binding))?;
            let contract = self
                .contract_of(binding)
                .cloned()
                .ok_or(DispatchError::UnknownBinding(binding))?;
            let proxy = self
                .proxies
                .get(&contract.proxy_type)
                .cloned()
                .ok_or_else(|| DispatchError::UnknownProxy(contract.proxy_type.clone()))?;
            (binding_record.device, binding_record.local, contract, proxy)
        };
        let seed = self.state.get(&binding).cloned().unwrap_or_default();
        let mut input = Args::new();
        input.insert("key".into(), Value::String(key.to_string()));
        input.insert("value".into(), value);
        if let Some(params) = params {
            input.insert("params".into(), params);
        }
        let calls = {
            let instance = self.simulation_instances.entry(binding).or_insert_with(|| {
                let mut instance = Instance::new(device);
                instance.scratch = seed;
                instance
            });
            crate::driver::dummy::Dummy::resolved("Simulation".into(), proxy, local, &contract)
                .on_event(instance, 0, crate::driver::dummy::SET, &input)
        };
        let mut events = Vec::new();
        self.process(device, calls, 0, &mut events)?;
        Ok(events)
    }

    /// The coordinator a node belongs to, and the id its driver knows it by.
    ///
    /// `None` for an ordinary device. The test is the same one `device_of_node` makes — a parent
    /// plus a `node` property — so "is a node" cannot mean two things in two places.
    ///
    /// The parent has to still be there. A node whose coordinator was removed is an orphan, and
    /// the useful thing to do with one is treat it as an ordinary device on its own driver rather
    /// than refuse every command with "device 999 has no driver" — which is a true statement
    /// about the wrong device.
    fn node_parent(&self, device: DeviceId) -> Option<(DeviceId, String)> {
        let d = self.project.device(device)?;
        let node = d.properties.get(Self::NODE_PROPERTY)?.as_str()?.to_string();
        let parent = d.parent?;
        self.driver_for(parent)?;
        Some((parent, node))
    }

    fn is_adapter(&self, device: DeviceId) -> bool {
        self.project.device(device).is_some_and(|d| {
            self.drivers.get(&d.driver_id).is_some_and(|l| {
                l.manifest.driver.runtime == crate::driver::manifest::Runtime::Adapter
            })
        })
    }

    /// Run a driver-declared action on a device.
    ///
    /// Addressed by device rather than by binding, and that is the point rather than an
    /// accident: a binding is a device *as a light*, and `permit_join` is not something a light
    /// does. Routing actions through the same door as commands would mean an automation could
    /// bind to one, which is exactly the coupling the proxy layer exists to prevent.
    ///
    /// Validated against the driver's own manifest, since there is no shared contract to check
    /// against — see [`crate::driver::manifest::ActionDecl`].
    pub fn action(
        &mut self,
        device: DeviceId,
        name: &str,
        args: &Args,
        events: &mut Vec<Event>,
    ) -> Result<(), DispatchError> {
        // Resolved for this device, not looked up in the driver's whole list. Refusing here
        // rather than in the UI is the same rule commands follow: an action this device does not
        // have does not exist, whoever is asking — the configurator, the assistant, or curl.
        // Leaving the check to the caller means the one caller that forgets it reaches a driver
        // that was never written to be asked.
        let decl = self
            .actions_for(device)
            .into_iter()
            .find(|a| a.name == name)
            .ok_or_else(|| DispatchError::NoAction(device, name.to_string()))?
            .clone();
        decl.validate_args(args)
            .map_err(|e| DispatchError::BadAction(name.to_string(), e))?;

        if self.testing_mode() {
            let msg = format!("test: device action `{name}` suppressed");
            self.record_log(Some(device), "info", msg.clone());
            events.push(Event::Log {
                device,
                level: "info".into(),
                msg,
            });
            return Ok(());
        }

        // A dynamically presented node owns no transport. Its parent does, so device actions
        // must follow the same route as proxy commands and tell the parent which node was
        // selected. Adapter processes already perform this routing themselves.
        if let Some((parent, node)) = self.node_parent(device)
            && !self.is_adapter(parent)
        {
            let (module, _) = self
                .driver_for(parent)
                .ok_or(DispatchError::NoDriver(parent))?;
            let inst = self
                .instances
                .get_mut(&parent)
                .ok_or(DispatchError::NoDriver(parent))?;
            let mut routed = args.clone();
            routed.insert("node".into(), Value::from(node));
            let calls = module.on_action(inst, name, &routed);
            return self.process(parent, calls, 0, events);
        }

        let (module, _) = self
            .driver_for(device)
            .ok_or(DispatchError::NoDriver(device))?;
        let inst = self
            .instances
            .get_mut(&device)
            .ok_or(DispatchError::NoDriver(device))?;
        let calls = module.on_action(inst, name, args);
        self.process(device, calls, 0, events)
    }

    fn process(
        &mut self,
        device: DeviceId,
        calls: Vec<HostCall>,
        depth: u32,
        events: &mut Vec<Event>,
    ) -> Result<(), DispatchError> {
        for call in calls {
            match call {
                HostCall::Invoke { control, cmd, args } => {
                    // The hinge: resolve the driver's control connection to whatever binding
                    // the installer wired it to, then dispatch there as a normal command.
                    let target = self
                        .project
                        .control_target(device, control)
                        .ok_or(DispatchError::UnwiredControl { device, control })?;
                    self.dispatch(target, &cmd, &args, depth + 1, events)?;
                }
                HostCall::Control { channel, payload } => {
                    // Straight out to whoever is watching this device, and deliberately not
                    // through `emit`: this is not a notification, it leaves no state behind and
                    // earns no journal row. `send` fails only when nobody is subscribed, which
                    // is the normal case for a screen that is switched off.
                    let _ = self.control.send(serde_json::json!({
                        "device": device,
                        "channel": channel,
                        "payload": payload,
                    }));
                }
                HostCall::Notify { proxy, name, args } => {
                    let binding = self
                        .project
                        .binding_of(device, proxy)
                        .ok_or(DispatchError::NoDriver(device))?;
                    self.emit(binding, &name, &args, depth, events)?;
                }
                HostCall::Tx { control, data } => {
                    let e = Event::Tx {
                        device,
                        control,
                        data,
                    };
                    self.outbox.push(e.clone());
                    events.push(e);
                }
                HostCall::Log { level, msg } => {
                    self.record_driver_log(
                        Some(device),
                        crate::log::parse(&level).unwrap_or(tracing::Level::INFO),
                        &msg,
                    );
                    events.push(Event::Log { device, level, msg });
                }
                // The hardware is gone at its source, so the device goes with it. `forget_device`
                // is thorough — it takes the rules that mention it — which is right for somebody
                // who removed a bulb at the hub and wrong for anything less certain, hence the
                // narrowness insisted on at `HostCall::Gone`.
                //
                // Nothing after this call in the same batch can mean anything: it would be
                // addressed to a device that no longer exists, and `binding_of` would resolve
                // against a project that has already dropped it. So the batch stops here.
                HostCall::Gone { reason } => {
                    self.forget(device, &reason);
                    events.push(Event::Gone { device, reason });
                    break;
                }
                HostCall::Image {
                    url,
                    tag,
                    width,
                    height,
                    format,
                } => {
                    // Queued exactly like an HTTP request, because that is what it starts as —
                    // a fetch, then a decode and a resize, all far too slow to do while the
                    // runtime lock is held. The answer comes back as an `image_response` event.
                    let e = Event::Image {
                        device,
                        url,
                        tag,
                        width,
                        height,
                        format,
                    };
                    self.outbox.push(e.clone());
                    events.push(e);
                }
                HostCall::Http(request) => {
                    let e = Event::Http { device, request };
                    self.outbox.push(e.clone());
                    events.push(e);
                }
                HostCall::Publish { topic, payload } => {
                    let e = Event::Mqtt {
                        device,
                        topic,
                        payload: Some(payload),
                    };
                    self.outbox.push(e.clone());
                    events.push(e);
                }
                HostCall::Subscribe { topic } => {
                    let e = Event::Mqtt {
                        device,
                        topic,
                        payload: None,
                    };
                    self.outbox.push(e.clone());
                    events.push(e);
                }
                HostCall::After { ms, note } => {
                    // In-memory and not persisted, deliberately. A wake-up is about something
                    // happening right now — a thumb on a button — and a controller that
                    // restarts has forgotten the press along with the timer.
                    let at = std::time::Instant::now()
                        + std::time::Duration::from_millis(u64::from(ms));
                    self.wakeups.insert((device, note), at);
                }
                HostCall::Wol { mac } => {
                    let e = Event::Wol { device, mac };
                    self.outbox.push(e.clone());
                    events.push(e);
                }
                // What this device has behind it, from a driver running in this process. The
                // adapter path arrives at the same function — see `present_nodes`.
                HostCall::Present { nodes } => self.present_nodes(device, nodes, events),
                // What this device can *see* and the house does not have. A snapshot, so it
                // replaces rather than merges — a bulb unpaired at the hub stops being offered
                // by simply not appearing in the next one, which a merge would never notice.
                //
                // Only when it differs. This arrives on every bind and every poll, and bumping
                // the revision for an answer identical to the one already held would redraw
                // every open discovery pane in the house on a timer.
                HostCall::Offers { devices } => {
                    let changed = self.offers.get(&device) != Some(&devices);
                    if devices.is_empty() {
                        self.offers.remove(&device);
                    } else {
                        self.offers.insert(device, devices);
                    }
                    if changed {
                        self.touched();
                    }
                }
                // Provider-owned scenes found by an already-adopted controller. Resolving stable
                // child properties here keeps Core ids out of the driver ABI and, critically,
                // only creates read-only borrowed handles: this path has no provider write.
                HostCall::BorrowedScenes { scenes } => {
                    self.import_borrowed_scene_snapshots(device, scenes);
                }
                // The inputs this device turned out to have. Replaces the manifest's guess for
                // this one unit — see `Device::dynamic_connections`.
                HostCall::Connections { connections } => {
                    if let Some(record) = self.project.device_mut(device) {
                        // Only when it differs: this arrives on every bind and every reconnect,
                        // and rewriting the project for an answer identical to the one already
                        // held would put a disk write on a path a television walks routinely.
                        if record.dynamic_connections.as_deref() != Some(connections.as_slice()) {
                            record.dynamic_connections = Some(connections);
                            self.project_dirty = true;
                        }
                    }
                }
                // Re-aim at one of this device's nodes. A node nobody has adopted is not an
                // error: it is in the offers list, and what it says is not state until somebody
                // claims it.
                HostCall::ForNode { node, calls } => {
                    if let Some(target) = self.device_of_node(device, &node) {
                        self.process(target, calls, depth + 1, events)?;
                    }
                }
                HostCall::SetState { proxy, key, value } => {
                    let binding = self
                        .project
                        .binding_of(device, proxy)
                        .ok_or(DispatchError::NoDriver(device))?;
                    self.mark_stated(binding, &key);
                    let entry = self.state.entry(binding).or_default();
                    if entry.get(&key) != Some(&value) {
                        entry.insert(key.clone(), value.clone());
                        self.journal_state(binding, &key, &value);
                        events.push(Event::State {
                            binding,
                            key: key.clone(),
                            value,
                        });
                        self.derive_state(binding, &key, events);
                    }
                }
            }
        }
        Ok(())
    }

    /// Reconcile provider scenes discovered by a controller that is already in the project.
    ///
    /// Setup imports refer to the candidate list being adopted. At runtime that list no longer
    /// exists, so a snapshot refers to children by the stable properties the driver installed.
    /// Matching is deliberately confined to this controller's children: a second Hue bridge may
    /// use the same vendor-local id without being allowed to capture this one's scene.
    fn import_borrowed_scene_snapshots(
        &mut self,
        controller: DeviceId,
        scenes: Vec<crate::driver::BorrowedSceneSnapshot>,
    ) {
        let scene_control = self
            .project
            .device(controller)
            .and_then(|device| self.drivers.get(&device.driver_id))
            .is_some_and(|loaded| loaded.manifest.driver.scene_control);
        if !scene_control {
            self.record_log(
                Some(controller),
                "warn",
                "driver attempted to import borrowed scenes without declaring scene_control",
            );
            return;
        }

        let children: Vec<DeviceId> = self.project.children_of(controller).map(|d| d.id).collect();
        for snapshot in scenes {
            if snapshot.title.trim().is_empty() || snapshot.resource.trim().is_empty() {
                self.record_log(
                    Some(controller),
                    "warn",
                    "driver offered a borrowed scene without a name or resource id",
                );
                continue;
            }

            let mut rooms = Vec::new();
            let mut steps = Vec::new();
            for offered in snapshot.steps {
                if offered.properties.is_empty() {
                    continue;
                }
                let matching: Vec<DeviceId> = children
                    .iter()
                    .copied()
                    .filter(|child| {
                        self.project.device(*child).is_some_and(|device| {
                            offered
                                .properties
                                .iter()
                                .all(|(name, value)| device.properties.get(name) == Some(value))
                        })
                    })
                    .collect();
                let [target] = matching.as_slice() else {
                    self.record_log(
                        Some(controller),
                        "warn",
                        format!(
                            "borrowed scene `{}` could not resolve one installed child for {:?}",
                            snapshot.title, offered.properties
                        ),
                    );
                    continue;
                };
                let Some(binding) = self.project.binding_of(*target, offered.proxy) else {
                    continue;
                };
                if let Some(room) = self.project.room_of(binding) {
                    rooms.push(room);
                }
                steps.push(crate::house::scene::SceneStep {
                    binding,
                    command: offered.command,
                    args: offered.args,
                });
            }
            if steps.is_empty() {
                continue;
            }
            rooms.sort_unstable();
            rooms.dedup();
            let borrowed = crate::house::scene::BorrowedScene {
                controller,
                resource: snapshot.resource,
                dynamic_palette: snapshot.dynamic_palette,
            };
            let unchanged = self.project.scenes.iter().any(|scene| {
                scene.authority == crate::house::scene::SceneAuthority::Borrowed
                    && scene.title == snapshot.title.trim()
                    && scene.rooms == rooms
                    && scene.steps == steps
                    && scene.borrowed.as_ref() == Some(&borrowed)
            });
            self.project
                .put_borrowed_scene(&snapshot.title, rooms, steps, borrowed);
            self.project_dirty |= !unchanged;
        }
    }

    fn emit(
        &mut self,
        binding: BindingId,
        name: &str,
        args: &Args,
        depth: u32,
        events: &mut Vec<Event>,
    ) -> Result<(), DispatchError> {
        // Validate and collect what we need while borrowing immutably, then mutate.
        let (state_keys, is_event): (Vec<(String, String)>, bool) = {
            let contract = self
                .contract_of(binding)
                .ok_or(DispatchError::UnknownBinding(binding))?;
            let proxy = self
                .proxies
                .get(&contract.proxy_type)
                .ok_or_else(|| DispatchError::UnknownProxy(contract.proxy_type.clone()))?;
            proxy
                .validate_notification(contract, name, args)
                .map_err(|e| DispatchError::BadNotification(binding, e))?;
            let state_keys: Vec<(String, String)> = proxy
                .state
                .iter()
                .map(|(k, f)| (k.clone(), f.source(k).to_string()))
                .collect();

            // Whether this notification is one that leaves nothing behind to read.
            //
            // Decided from the *contract* — does any parameter it declares feed a state key —
            // and deliberately not from whether this particular one changed anything. Asking
            // "did it change something" would call a repeated `level_changed` an event, and a
            // Hue bridge repeats them constantly: every one would earn a history row saying a
            // light stayed exactly where it was. Asking the contract instead gives a stable
            // answer per notification, so `clicked` is always kept and `level_changed` never is.
            let is_event = proxy
                .notifications
                .get(name)
                .map(|sig| {
                    !sig.params
                        .keys()
                        .any(|p| state_keys.iter().any(|(_, source)| source == p))
                })
                .unwrap_or(false);
            (state_keys, is_event)
        };

        // A page of results is an answer to a question somebody asked, not something the house
        // did. Held so whoever asked can read it, and returned from here before the journal —
        // recording it would put a music library in the history of the living room and teach
        // the suggestion miner that scrolling is a habit.
        if let Some(from_search) = match name {
            "browse_results" => Some(false),
            "search_results" => Some(true),
            _ => None,
        } {
            self.browse.insert(
                binding,
                BrowseResults {
                    token: args
                        .get("token")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                    items: args.get("items").cloned().unwrap_or(Value::Null),
                    total: args.get("total").and_then(Value::as_u64),
                    offset: args.get("offset").and_then(Value::as_u64),
                    from_search,
                },
            );
            self.touched();
            events.push(Event::Notification {
                binding,
                name: name.to_string(),
                args: args.clone(),
            });
            return Ok(());
        }

        // A hub saying it has gained something. Not a device, and deliberately not made into one:
        // a coordinator listing hardware is not consent to put it in somebody's house, and the
        // same rule already governs adapter children — see `Runtime::pending`. So it becomes a
        // prompt, and adopting it stays the wizard it already was.
        //
        // Keyed on the contract's notification name rather than on the driver, so a Lutron
        // processor or a Zigbee coordinator declaring `device_added` gets this for nothing.
        if name == "device_added" {
            let hub = self.project.binding(binding).map(|b| b.device);
            let hub_name = hub
                .and_then(|d| self.project.device(d))
                .map(|d| d.name.clone())
                .unwrap_or_else(|| "a hub".into());
            let added = args
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("A new device");
            self.notify_user(
                "device_added",
                hub,
                format!("{added} was added to {hub_name}"),
                format!("It is paired to {hub_name} but is not part of the house yet."),
            );
        }

        // Somebody at the door. The one camera event worth interrupting a person for, and the
        // one a picture belongs with — what the Control4 doorbell push did, and what this house
        // replaces it with. Keyed on the contract's notification name, like `device_added` above,
        // so every camera with a button gets it. Motion is deliberately not here: a camera facing
        // a road would raise a prompt a minute, and somebody who wants one writes a rule.
        if name == "doorbell_pressed"
            && let Some(b) = self.project.binding(binding)
        {
            let at = self
                .project
                .device(b.device)
                .map(|d| d.name.clone())
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| b.name.clone());
            let device = b.device;
            if let Some(id) = self.notify_user(
                "doorbell",
                Some(device),
                format!("Someone is at the {at}"),
                String::new(),
            ) {
                self.attach_snapshot(id, binding);
            }
        }

        events.push(Event::Notification {
            binding,
            name: name.to_string(),
            args: args.clone(),
        });
        if is_event {
            self.journal_notification(binding, name, args);
        }

        // A remote press is routed to the room it was pressed in — see `Runtime::route_remote`.
        //
        // Here rather than in `deliver_and_fire` because this is the one point every report door
        // passes: a real press, a commissioning test, and a notification decoded straight off the
        // wire all arrive here, so all three route the same way. Derived from a report that is
        // already in the command stream, so it is deliberately not journalled again — a replica
        // replaying the report re-derives these commands, exactly as it re-derives rule firings.
        if depth < MAX_DEPTH
            && self
                .contract_of(binding)
                .is_some_and(|c| c.proxy_type == "remote")
        {
            if let Some(outcome) = self.route_remote(binding, name, args) {
                events.extend(outcome.events);
            }
        }

        // A notification parameter whose name matches a state key updates that state. The
        // proxies are written so these line up: `level_changed{level}` -> state `level`.
        let entry = self.state.entry(binding).or_default();
        let mut changed = Vec::new();
        let mut stated = Vec::new();
        for (key, param) in &state_keys {
            let Some(v) = args.get(param) else { continue };
            // Said by the driver, whether or not it is a change: core must stop deriving this
            // key even when the first thing the driver states matches what was inferred.
            stated.push(key.clone());
            if entry.get(key) != Some(v) {
                entry.insert(key.clone(), v.clone());
                changed.push((key.clone(), v.clone()));
            }
        }
        for key in stated {
            self.mark_stated(binding, &key);
        }
        let any_changed = !changed.is_empty();
        for (key, value) in changed {
            self.ramp_heard(binding, &key, &value);
            self.journal_state(binding, &key, &value);
            events.push(Event::State {
                binding,
                key: key.clone(),
                value,
            });
            self.derive_state(binding, &key, events);
        }

        // A member moving changes what its group looks like. Derived, not journalled: the
        // history of the house is what its devices did, and a group did nothing — recording it
        // would double every dimmer change and teach the suggestion miner a habit nobody has.
        if any_changed
            && let Some(group) = self
                .project
                .binding(binding)
                .and_then(|b| self.project.device(b.device))
                .and_then(|d| d.group)
        {
            self.refresh_group_state(group, events);
        }

        // Anything wired to this binding hears about it. This is the return path that lets a
        // fireplace mirror its relay's state as its own.
        for (fdev, fctl) in self.project.followers(binding) {
            let Some((module, _)) = self.driver_for(fdev) else {
                continue;
            };
            let Some(inst) = self.instances.get_mut(&fdev) else {
                continue;
            };
            let calls = module.on_event(inst, fctl, name, args);
            if !calls.is_empty() {
                self.process(fdev, calls, depth + 1, events)?;
            }
        }
        Ok(())
    }
}
