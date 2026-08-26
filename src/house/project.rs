//! The project: what is installed, how it is wired, and which room it is in.
//!
//! This is the document an installer builds and the thing that gets backed up. It is pure
//! data — no driver code, no live state — so it serializes whole, diffs sensibly, and moves
//! to a new controller by itself.
//!
//! # Devices and drivers
//!
//! A [`Device`] names the *driver* it uses, not a copy of it. Five Roku TVs are five devices
//! with the same `driver_id`; core loads that driver once. What separates them is their
//! properties, their bindings, and their room.

use crate::driver::DeviceId;
use crate::driver::manifest::{ConnectionDecl, ControlKind, LocalId, Manifest};
use crate::floorplan::Floorplan;
use crate::world::WorldModel;
use driver_sdk::proxy::Resolved;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// A live instance of one proxy, backed by one device. The unit everything else addresses:
/// automations, the UI, the AI, and the AV router all talk in binding ids.
pub type BindingId = u32;
pub type RoomId = u32;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Device {
    pub id: DeviceId,
    /// Which driver runs this device. Shared with every other device using the same driver.
    pub driver_id: String,
    pub name: String,
    /// Contract-accurate stand-in for a device from the selected driver. Kept on the device so
    /// simulation survives restart without ever binding to or polling physical hardware.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simulation: Option<SimulationDevice>,
    /// Resolved contracts reported for dynamic adapter children.
    ///
    /// An adapter manifest describes its coordinator, not every Zigbee/Z-Wave node behind it.
    /// The node's contract used to live only in `Runtime::node_contracts`, so restarting while
    /// the radio was unavailable made a sensor fall through to the coordinator's `bridge`
    /// contract.  Persist the adapter's last good answer with the project so Testing Mode,
    /// automations and exports remain contract-accurate without a live bridge.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub dynamic_contracts: BTreeMap<LocalId, Resolved>,
    /// The signal connections this device reported having, replacing its manifest's guess.
    ///
    /// A manifest describes a product line, so its `[[connection]]` list is right for no
    /// particular unit: a four-HDMI declaration gives a three-port television a phantom input
    /// the pathfinder will route a room through, and hides the fourth and fifth on a set that
    /// has them. A driver that can ask its hardware answers with `HostCall::Connections` and
    /// that answer lands here.
    ///
    /// Persisted with the project, and for the same reason `dynamic_contracts` is: a controller
    /// that restarts while a television is unplugged must not fall back to the manifest's guess
    /// and quietly re-route the room. Empty means the driver has never said — *not* that the
    /// device has none, which is an empty `Vec` inside a `Some`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dynamic_connections: Option<Vec<ConnectionDecl>>,
    /// What the network calls this device, as opposed to where it currently answers.
    ///
    /// Learned from the survey — see `Sighting::identity` — and kept so the address can follow
    /// it. An address is a lease: every house here runs DHCP, and storing one as though it
    /// were an identity is why a bridge stops working after a router reboot and somebody is
    /// told to go and set a reservation.
    ///
    /// Persisted, because the identity is worth more than the address it was learned beside
    /// and a restart must not have to rediscover it before anything works.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub found_as: Option<String>,
    #[serde(default)]
    pub properties: BTreeMap<String, Value>,
    /// Which of the driver's declared connections this unit is reached over.
    ///
    /// A driver may offer more than one — a Qolsys panel answers a security protocol on one
    /// port and an automation protocol on another, and which of them a particular panel offers
    /// depends on how the dealer configured it, not on what the hardware is. So it is a fact
    /// about this device, chosen when it was added, and not about the driver.
    ///
    /// `None` means it was never asked, which is every device of every single-connection
    /// driver and every device added before this existed. Read through
    /// `Runtime::connection_of`, which falls back to the one connection there is — a fallback
    /// that is exact whenever there is nothing to choose between, and that is the only case it
    /// ever has to cover.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<LocalId>,
    /// The bridge this device lives behind, if any. Its properties are inherited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<DeviceId>,
    /// The group this device is controlled as part of, if any.
    ///
    /// Deliberately not `parent`. A Hue bulb's parent is already its bridge — that is how it is
    /// reached — and being one of the three cans over the island is a different fact about the
    /// same bulb. One field for each, so grouping never has to fight the transport.
    ///
    /// A device belongs to at most one group, which is what makes the tree a tree: three lights
    /// nested under `Island Cans` is the shape the installer drew, and a bulb in two groups
    /// could not be drawn at all. Members stay ordinary devices — individually named, commanded
    /// and spoken to; the group is an addition, never a replacement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<DeviceId>,
    /// Installer-authored meaning for this physical item.
    ///
    /// A driver name says what something is electrically; this says what people call it and
    /// what role it has in the room.  It belongs to the device rather than one binding because
    /// a multi-proxy item (for example a presence sensor with temperature) is still one thing
    /// somebody points at in the house.
    #[serde(default)]
    pub context: ItemContext,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimulationDevice {
    pub source_driver: String,
    pub contracts: BTreeMap<LocalId, Resolved>,
}

/// Authored knowledge about one installed item, injected beside all of its bindings in AI
/// context.  Kept deliberately parallel to [`RoomContext`]: aliases resolve speech, prose helps
/// interpretation, and facts carry compact structured details such as a fixture's purpose.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ItemContext {
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub notes: Vec<String>,
    #[serde(default)]
    pub facts: BTreeMap<String, Value>,
}

/// Approved prose attached to any entity in the house context graph.
///
/// Rooms retain their older `RoomContext::learned` field for archive compatibility. Everything
/// else uses this common attachment: a fixture, doorway, sofa, floor, or the house itself can be
/// described without adding another note field to every physical-model type. `subject` is the
/// stable graph id (`device:12`, `connector:ground:door-3`, and so on), never a display name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextNote {
    /// The proposal id in `config.db`, so review and forgetting can remove exactly this note.
    pub id: i64,
    pub subject: String,
    pub text: String,
    #[serde(default = "assistant_source")]
    pub source: String,
}

fn assistant_source() -> String {
    "assistant".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Binding {
    pub id: BindingId,
    pub device: DeviceId,
    /// The `[[proxy]] id` from the driver's manifest.
    pub local: LocalId,
    pub proxy_type: String,
    pub name: String,
    /// Ticked when replies and announcements may come out of here, and what happens to whatever
    /// is already playing when they do. `None` — the default — means this output carries media
    /// and nothing else.
    ///
    /// Per binding rather than per room because a room can have more than one place sound comes
    /// out of and they are not equally suitable: the Pi behind the television is right for a
    /// reply while somebody is watching, and the ceiling speakers a media server drives are
    /// somewhere nobody wants to be spoken to from. Which of the ticked ones a room actually uses
    /// is worked out at the moment somebody speaks — see [`crate::Runtime::voice_output`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_out: Option<OverMedia>,
}

/// What a voice reply does to media already playing at the same output.
///
/// Which of these an output *can* do is the contract's answer — `has_mixing` and `has_pause` on
/// `media_output` — and this is the one somebody chose. Stored rather than derived because
/// neither is right everywhere: under a film at volume a ducked track still buries a short
/// answer, and a paused internet radio station resumes four seconds into the future.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverMedia {
    /// Quieten the media and speak over it. Needs `has_mixing`.
    Duck,
    /// Stop the media, speak, start it again. The only thing an output with one audio slot can
    /// do, and a legitimate choice on one that could mix.
    Pause,
}

/// A driver's control connection wired to a provider binding — the relay, IR port, or serial
/// port it will actually use. The consuming driver never learns what is on the other end.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlLink {
    pub device: DeviceId,
    pub control: LocalId,
    pub to: BindingId,
}

/// One cable. Provider output → consumer input, drawn once by the installer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SignalLink {
    pub from_device: DeviceId,
    pub from_connection: LocalId,
    pub to_device: DeviceId,
    pub to_connection: LocalId,
}

/// Authored knowledge about a room, beyond its device list. Injected into AI context so
/// "turn on the reading light" resolves without the user learning binding names.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RoomContext {
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub notes: Vec<String>,
    /// What the house worked out about this room by itself, and something approved.
    ///
    /// Kept apart from `notes` — which somebody typed — rather than merged into it, for two
    /// reasons. An installer looking at a room must be able to tell what they said from what the
    /// house decided; and taking back a wrong belief has to be possible without disturbing what a
    /// person wrote. See [`crate::house::memory`] for the gate these come through, and for why
    /// prose needs one at all.
    #[serde(default)]
    pub learned: Vec<String>,
    /// Arbitrary structured facts, passed through verbatim.
    #[serde(default)]
    pub facts: BTreeMap<String, Value>,
}

/// The small amount of authored context that belongs to the house rather than any one room.
///
/// Kept in the project archive so a replacement controller learns the home's identity and clock
/// along with its rooms. Location remains the existing [`Position`] field for archive
/// compatibility; this is the prose and time-zone half of the same settings screen.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HouseSettings {
    #[serde(default = "default_house_name")]
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// Human-readable installation address. Coordinates remain authoritative for calculations;
    /// this is retained so an installer can see what produced them and look it up again.
    #[serde(default)]
    pub address: String,
    /// IANA time-zone name, such as `America/Los_Angeles`. Empty means the controller's
    /// configured/default zone, which preserves projects made before this setting existed.
    #[serde(default)]
    pub timezone: String,
    /// What a resident's home screen shows, in the order it shows it.
    ///
    /// The same shape and the same rules as [`Room::tiles`], one level up: ids in the vocabulary
    /// the screens already speak (`scene:<id>`, `device:<binding>`, `room:<id>`), an id the house
    /// can no longer offer is dropped by whoever draws it, and `None` is a house nobody has
    /// arranged — which draws a sensible default rather than nothing.
    ///
    /// It differs from `Room::tiles` in one way that matters: this one *is* a guest list as well
    /// as an order. A room screen shows everything in the room because that is what a room is; a
    /// home screen showing every device in the house is not a dashboard, it is an inventory. So
    /// an empty list here means "nothing chosen", and it is a decision.
    ///
    /// On the house rather than on each phone, because a household's favourites are a fact about
    /// the household. Two phones with different home screens is two people disagreeing about what
    /// their own house is for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dashboard: Option<Vec<String>>,
}

fn default_house_name() -> String {
    "Home".into()
}

impl Default for HouseSettings {
    fn default() -> Self {
        Self {
            name: default_house_name(),
            description: String::new(),
            address: String::new(),
            timezone: String::new(),
            dashboard: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Room {
    pub id: RoomId,
    /// Stable import/API identity. This is deliberately not a name people can use to address
    /// the room; imported keys often describe an old name after somebody renames the room.
    pub key: String,
    pub title: String,
    /// Which icon the tree draws. Empty means "work it out from the name", which is right for
    /// every room anybody has ever named Kitchen, and wrong for the one called Zone 3 — so it
    /// is a stored choice only when somebody makes one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub icon: String,
    #[serde(default)]
    pub floor: String,
    /// What this room offers to watch, in the order a screen should draw it.
    ///
    /// `None` is a room nobody has curated: it offers everything its players can reach, which is
    /// a Roku's fifty channels and a SmartCast set's whole platform column, and is the right
    /// answer until somebody says otherwise. `Some` is a decision, and an empty one is still a
    /// decision — a room whose shelf was emptied offers nothing, and putting it back on automatic
    /// is clearing the field rather than emptying it.
    ///
    /// On the room rather than in a device of its own, which is what this was first built as. A
    /// list of services is not a thing with a driver behind it: it has no protocol, nothing to
    /// discover, no state to read back, and being a device meant a row in the item tree that
    /// could be dragged into the wrong room. It is a property of the room, like which television
    /// the picture ends at — and it is heading for the same place those live, the room screen's
    /// own configuration.
    ///
    /// Names, not slugs, matched through [`crate::house::apps`] — so a service the catalog has
    /// never heard of can still be shelved under whatever a box calls it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shelf: Option<Vec<String>>,
    /// What people actually call this room out loud.
    #[serde(default)]
    pub aliases: Vec<String>,
    /// Free-form tags that cut across the room tree: `open-plan`, `upstairs`, `guest`.
    ///
    /// Not a second name and not a room. An alias is another word for *this* room and resolves
    /// to it; a label says something *about* it that several rooms can share, and resolves to
    /// nothing on its own. Kept apart so that naming a room out loud stays unambiguous — a
    /// label that answered to speech would put two rooms behind one word, which is the failure
    /// this house is most sensitive to.
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub context: RoomContext,
    #[serde(default)]
    pub bindings: Vec<BindingId>,
    /// Where video and audio are supposed to end up. The AV router's targets.
    pub video_sink: Option<BindingId>,
    pub audio_sink: Option<BindingId>,
    /// A source with a real, working path into this room that somebody has chosen to keep off
    /// its input list anyway — see [`crate::house::room::Runtime::room_source_paths`].
    ///
    /// Not a wiring fact. The cable and the control both still work; this is purely "don't offer
    /// it here" — a distributed deck three rooms down the hall that this bedroom has no business
    /// switching to. Kept as an allow-to-hide list rather than an allow-to-show one for the same
    /// reason [`Self::shelf`] defaults to everything: a source that becomes reachable after this
    /// room was set up — a matrix input somebody just wired — should show up on its own, not
    /// wait for somebody to remember to opt it in room by room.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hidden_sources: Vec<BindingId>,
    /// This room's AV is routed by somebody else, and this is the handle.
    ///
    /// Set to an [`crate::house::room`]-delegating binding of the `av_zone` proxy and `watch`,
    /// `listen`, `off` and the volume commands stop running the pathfinder — they are forwarded
    /// there instead. See `proxies/av_zone.toml` for why a house that was already commissioned
    /// should not have its signal graph drawn twice.
    ///
    /// Only the AV moves. The room's lights, its sensors, its scenes and every automation
    /// written against them are unaffected, which is what makes this a delegation rather than
    /// a second kind of room.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub av_zone: Option<BindingId>,
    /// Whether a voice reply is worth waking this room's audio for.
    ///
    /// Off by default, and that default is the whole point of the setting. Somebody standing in a
    /// dark bedroom at one in the morning asking what time it is does not want the television to
    /// come on to answer them — and the speaker they asked has one in it. So when nothing in the
    /// room is playing, the reply comes out of the endpoint that heard it and the room is left
    /// alone. Turn this on where the endpoint is a microphone-only array, or where the room's
    /// audio is always on anyway and the small speaker is the worse one.
    ///
    /// Per room because the answer really is per room: it is yes in a kitchen with a soundbar
    /// that is never off, and no in every bedroom in the house.
    #[serde(default)]
    pub voice_wake: bool,
    /// Kept off the room lists in the apps people live in the house with.
    ///
    /// A rack cupboard, a plant room, the zone that is really a pair of speakers in a corridor:
    /// a real room, with real devices, that nobody navigates to. It stays everywhere it is
    /// useful — the configurator, the plan, rules, a voice turn, the assistant's context — and
    /// leaves only the list a resident scrolls, which is the one place it is noise.
    #[serde(default)]
    pub hidden: bool,
    /// What the navigators draw for this room, in the order they draw it.
    ///
    /// A room screen is a launcher: one tile per thing the room can do, all the same size, in
    /// whatever order suits the household. This is that order — a list of tile ids, spelled by
    /// [`crate::house::room`]'s own vocabulary (`lights`, `climate`, `source:<binding>`,
    /// `app:<name>`, …) and read by every screen that draws the room.
    ///
    /// `None` is a room nobody has arranged: it draws everything it has, in the default order,
    /// which is the right answer until somebody says otherwise. `Some` is a decision, and an
    /// empty one is still a decision. Exactly the shape [`Self::shelf`] has, for the same
    /// reasons — including that a tile listed here and no longer possible is simply dropped by
    /// whoever draws it, rather than becoming a tile that does nothing.
    ///
    /// On the room rather than on a navigator: two screens in one house showing the same room
    /// two different ways is a house that disagrees with itself about what the room is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tiles: Option<Vec<String>>,
    /// Bumped every time this room's photograph is replaced or cleared.
    ///
    /// Not a claim that a picture exists — `room_background` remains the only answer to that,
    /// for the reason its schema gives. This is a number that changes when the bytes behind a
    /// URL that never changes do, and it is the whole of what a screen needs to stop showing
    /// last week's picture: without it the OSD paints the background once when a room opens and
    /// has nothing to tell it the installer just chose another one.
    #[serde(default)]
    pub background: u64,
}

impl Room {
    /// Change the household-facing name without making the former name stop working overnight.
    ///
    /// The key is an opaque identity owned by imports and stored references. Human-facing room
    /// resolution uses `title` and `aliases`, so every rename path must retain the previous title
    /// here instead of trying to derive a name from that key later.
    pub fn rename(&mut self, title: &str) -> Result<(), &'static str> {
        let title = title.trim();
        if title.is_empty() {
            return Err("title cannot be empty");
        }

        let previous = std::mem::replace(&mut self.title, title.to_string());
        if !previous.trim().is_empty() && !previous.eq_ignore_ascii_case(title) {
            self.aliases.push(previous.trim().to_string());
        }
        self.tidy_aliases();
        Ok(())
    }

    /// Keep authored and rename-derived speech aliases canonical and distinct from the title.
    pub fn tidy_aliases(&mut self) {
        for alias in &mut self.aliases {
            *alias = alias.trim().to_string();
        }
        self.aliases
            .retain(|alias| !alias.is_empty() && !alias.eq_ignore_ascii_case(&self.title));
        self.aliases.sort_by_key(|alias| alias.to_lowercase());
        self.aliases.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Project {
    /// Identity, global AI context and the wall clock selected for this installation.
    #[serde(default)]
    pub settings: HouseSettings,
    #[serde(default)]
    pub devices: Vec<Device>,
    #[serde(default)]
    pub bindings: Vec<Binding>,
    #[serde(default)]
    pub control_links: Vec<ControlLink>,
    #[serde(default)]
    pub signal_links: Vec<SignalLink>,
    #[serde(default)]
    pub rooms: Vec<Room>,
    /// Named arrangements of a room — see [`crate::house::scene`]. Empty in a project saved
    /// before scenes existed, which is the whole of the migration.
    #[serde(default)]
    pub scenes: Vec<crate::house::scene::Scene>,
    /// What the house looks like. Optional in the sense that a project saved before plans
    /// lived here loads with an empty canvas rather than failing — see [`crate::floorplan`].
    #[serde(default)]
    pub floorplan: Floorplan,
    /// The editable physical model used for floor-aware automation previews, resident lighting
    /// visualization, and spatial assistant context. It remains separate from the legacy
    /// floorplan document: converting free geometry to the floorplan's reduced shape vocabulary
    /// loses walls, rotations, stair links, and fixture coverage.
    #[serde(default)]
    pub world: WorldModel,
    /// Durable facts and preferences learned from household corrections. Conversation excerpts
    /// remain attached as audit evidence and are never mixed into ordinary prompt history.
    #[serde(default)]
    pub memories: Vec<crate::house::working_memory::WorkingMemory>,
    /// Review-approved observations attached to graph entities that do not have a legacy
    /// `learned` field. Pending/rejected prose remains in the notes review table and is never
    /// exposed as current context.
    #[serde(default)]
    pub context_notes: Vec<ContextNote>,
    /// Where the house is, for the rules that are really about daylight.
    ///
    /// One position for the whole project rather than one per room: a house does not span a
    /// timezone, and sunset is the same minute in every room of it. Absent until an installer
    /// sets it, and a sun-based rule is refused rather than guessed at until then — a porch
    /// light that comes on at the wrong hour is worse than one that says why it cannot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<Position>,
    /// Where each device's box sits on the connections diagram.
    ///
    /// Project state, not a browser preference: the arrangement of a rack diagram *is* part of
    /// the drawing — which box is above which, what sits next to the matrix — and the next
    /// person to open the project is usually not the person who drew it. Kept out of
    /// [`Floorplan`] on purpose; where a device stands in a room and where its box reads best
    /// in a wiring diagram are different facts about it.
    ///
    /// Empty for anything never dragged, which lays out on a grid — see the configurator.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub wiring_layout: BTreeMap<DeviceId, Spot>,
    #[serde(default)]
    next_id: u32,
}

/// A point on the connections canvas, in its own coordinates. Not meters, not pixels: the
/// canvas is zoomable and the numbers only ever mean something relative to each other.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Spot {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Position {
    pub latitude: f64,
    pub longitude: f64,
}

#[derive(Debug, PartialEq)]
pub enum WiringError {
    NoSuchDevice(DeviceId),
    NoSuchBinding(BindingId),
    NoSuchControl {
        device: DeviceId,
        control: LocalId,
    },
    /// The installer tried to wire, say, a relay consumer to a serial port.
    WrongProviderType {
        expected: &'static str,
        found: String,
    },
    AlreadyLinked {
        device: DeviceId,
        control: LocalId,
    },
    /// Core opens this connection itself. There is no port on a rack to patch it to.
    NotPatchable {
        device: DeviceId,
        control: LocalId,
    },
}

impl std::fmt::Display for WiringError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WiringError::NoSuchDevice(d) => write!(f, "no device {d}"),
            WiringError::NoSuchBinding(b) => write!(f, "no binding {b}"),
            WiringError::NoSuchControl { device, control } => {
                write!(f, "device {device} has no control connection {control}")
            }
            WiringError::WrongProviderType { expected, found } => {
                write!(
                    f,
                    "needs a `{expected}` provider, but that binding is a `{found}`"
                )
            }
            WiringError::NotPatchable { device, control } => {
                write!(
                    f,
                    "device {device} connection {control} is one the controller opens itself — \
                     there is nothing to wire it to"
                )
            }
            WiringError::AlreadyLinked { device, control } => {
                write!(f, "device {device} control {control} is already wired")
            }
        }
    }
}

impl std::error::Error for WiringError {}

impl Project {
    /// Whether a sun-based rule can be worked out here yet.
    pub fn has_position(&self) -> bool {
        self.position.is_some()
    }

    /// Latitude and longitude, defaulting to the prime meridian at the equator.
    ///
    /// Callers that care whether it was actually set ask [`Self::has_position`] first; this
    /// exists so the solar arithmetic always has numbers to work with rather than an `Option`
    /// threaded through it.
    pub fn position(&self) -> (f64, f64) {
        self.position
            .map(|p| (p.latitude, p.longitude))
            .unwrap_or((0.0, 0.0))
    }

    fn next(&mut self) -> u32 {
        self.next_id += 1;
        self.next_id
    }

    /// An id for a new scene, from the same counter as everything else.
    ///
    /// The same counter deliberately. Devices, bindings, rooms and scenes are all `u32`, and a
    /// second counter is the only way one of them could ever mean two things — which is a bug
    /// that would surface as a scene activating a room, months later, in somebody's house.
    /// Exposed here rather than as a public `next()` because the counter travels in the saved
    /// file and handing it out freely is how it stops being trustworthy.
    pub(crate) fn next_scene_id(&mut self) -> crate::house::scene::SceneId {
        self.next()
    }

    pub(crate) fn next_memory_id(&mut self) -> crate::house::working_memory::MemoryId {
        self.next()
    }

    /// Install a driver as a new device, creating one binding per declared proxy.
    pub fn install(&mut self, manifest: &Manifest, name: Option<&str>) -> DeviceId {
        let device = self.next();
        let device_name = name.unwrap_or(&manifest.driver.name).to_string();

        self.devices.push(Device {
            connection: None,
            id: device,
            driver_id: manifest.driver.id.clone(),
            name: device_name.clone(),
            simulation: None,
            dynamic_contracts: BTreeMap::new(),
            dynamic_connections: None,
            found_as: None,
            parent: None,
            group: None,
            context: ItemContext::default(),
            properties: manifest
                .property
                .iter()
                .filter_map(|p| p.default.clone().map(|d| (p.name.clone(), d)))
                .collect(),
        });

        for decl in &manifest.proxy {
            let id = self.next();
            self.bindings.push(Binding {
                id,
                device,
                local: decl.id,
                proxy_type: decl.ty.clone(),
                name: decl.name.clone().unwrap_or_else(|| device_name.clone()),
                voice_out: None,
            });
        }
        device
    }

    /// Install one device an adapter reported, with a single binding of the kind it says it is.
    ///
    /// Unlike [`Self::install`], the shape does not come from a manifest. An adapter's package
    /// declares its coordinator and stops there, because what each node behind it *is* — a
    /// light, a lock, a sensor — is discovered rather than declared, and a package that had to
    /// list every kind up front would need a release for every new device.
    ///
    /// The binding's `local` is 1 and means nothing: a node has exactly one proxy, so there is
    /// no second one to tell it apart from.
    /// `parent` is the coordinator, and is set here rather than through
    /// `Runtime::set_parent` on purpose: that checks the child's manifest declares a `parent`,
    /// which is the right question for a Hue bulb and the wrong one here. A node and its
    /// coordinator are the *same* driver, and the link is how frames are routed rather than a
    /// relationship anybody declared.
    pub fn install_node(
        &mut self,
        driver_id: &str,
        name: &str,
        kind: &str,
        parent: DeviceId,
    ) -> (DeviceId, BindingId) {
        let device = self.next();
        self.devices.push(Device {
            connection: None,
            id: device,
            driver_id: driver_id.to_string(),
            name: name.to_string(),
            simulation: None,
            dynamic_contracts: BTreeMap::new(),
            dynamic_connections: None,
            found_as: None,
            parent: Some(parent),
            group: None,
            context: ItemContext::default(),
            properties: BTreeMap::new(),
        });
        let binding = self.next();
        self.bindings.push(Binding {
            id: binding,
            device,
            local: 1,
            proxy_type: kind.to_string(),
            name: name.to_string(),
            voice_out: None,
        });
        (device, binding)
    }

    /// Install a contract-accurate simulated device. Its bindings may come from either a
    /// driver's static manifest or one configured device, so the resolved contracts travel
    /// with it and simulation never depends on live hardware.
    pub(crate) fn install_simulation(
        &mut self,
        name: &str,
        source_driver: &str,
        bindings: &[(LocalId, String, String, Resolved)],
    ) -> (DeviceId, Vec<BindingId>) {
        let device = self.next();
        let contracts = bindings
            .iter()
            .map(|(local, _, _, contract)| (*local, contract.clone()))
            .collect();
        self.devices.push(Device {
            connection: None,
            id: device,
            driver_id: source_driver.to_string(),
            name: name.to_string(),
            simulation: Some(SimulationDevice {
                source_driver: source_driver.to_string(),
                contracts,
            }),
            dynamic_contracts: BTreeMap::new(),
            dynamic_connections: None,
            found_as: None,
            properties: BTreeMap::new(),
            parent: None,
            group: None,
            context: ItemContext::default(),
        });
        let mut added = Vec::new();
        for (local, proxy_type, binding_name, _) in bindings {
            let id = self.next();
            self.bindings.push(Binding {
                id,
                device,
                local: *local,
                proxy_type: proxy_type.clone(),
                name: binding_name.clone(),
                voice_out: None,
            });
            added.push(id);
        }
        (device, added)
    }

    /// Wire a driver's control connection to a provider binding. Checks that the provider is
    /// the right *kind* — a relay consumer cannot be wired to a serial port.
    pub fn link_control(
        &mut self,
        manifest: &Manifest,
        device: DeviceId,
        control: LocalId,
        to: BindingId,
    ) -> Result<(), WiringError> {
        let decl = manifest
            .control(control)
            .ok_or(WiringError::NoSuchControl { device, control })?;
        let target = self.binding(to).ok_or(WiringError::NoSuchBinding(to))?;

        // A dialled connection has no provider at all — nothing in the house can satisfy it,
        // so wiring one is refused here rather than half-succeeding against a binding that
        // happens to have the right name.
        let Some(expected) = decl.kind.provider_proxy() else {
            return Err(WiringError::NotPatchable { device, control });
        };
        if target.proxy_type != expected {
            return Err(WiringError::WrongProviderType {
                expected,
                found: target.proxy_type.clone(),
            });
        }
        if self.control_target(device, control).is_some() {
            return Err(WiringError::AlreadyLinked { device, control });
        }
        self.control_links.push(ControlLink {
            device,
            control,
            to,
        });
        Ok(())
    }

    pub fn link_signal(&mut self, link: SignalLink) {
        if !self.signal_links.contains(&link) {
            self.signal_links.push(link);
        }
    }

    pub fn add_room(&mut self, key: &str, title: &str) -> RoomId {
        let id = self.next();
        self.rooms.push(Room {
            id,
            key: key.to_string(),
            title: title.to_string(),
            icon: String::new(),
            floor: String::new(),
            shelf: None,
            aliases: Vec::new(),
            labels: Vec::new(),
            context: RoomContext::default(),
            bindings: Vec::new(),
            video_sink: None,
            audio_sink: None,
            hidden_sources: Vec::new(),
            av_zone: None,
            voice_wake: false,
            hidden: false,
            tiles: None,
            background: 0,
        });
        id
    }

    pub fn assign(&mut self, room: RoomId, binding: BindingId) {
        if let Some(r) = self.rooms.iter_mut().find(|r| r.id == room)
            && !r.bindings.contains(&binding)
        {
            r.bindings.push(binding);
        }
    }

    // -- order --------------------------------------------------------------------------

    /// Put these rooms in this order. Rooms not named keep their place.
    pub fn reorder_rooms(&mut self, order: &[RoomId]) {
        reorder_in_place(&mut self.rooms, order, |room| room.id);
    }

    /// Put these devices in this order. Devices not named keep their place.
    ///
    /// The tree draws a room's devices by filtering this list, so a room's own order is a
    /// subsequence of it — which is why reordering a subset in place is the operation, rather
    /// than a per-room index that would have to be kept in step with which room a device is in.
    pub fn reorder_devices(&mut self, order: &[DeviceId]) {
        reorder_in_place(&mut self.devices, order, |device| device.id);
    }

    // -- lookups ------------------------------------------------------------------------

    pub fn device(&self, id: DeviceId) -> Option<&Device> {
        self.devices.iter().find(|d| d.id == id)
    }

    pub(crate) fn device_mut(&mut self, id: DeviceId) -> Option<&mut Device> {
        self.devices.iter_mut().find(|device| device.id == id)
    }

    /// Everything living behind a bridge.
    pub fn children_of(&self, parent: DeviceId) -> impl Iterator<Item = &Device> {
        self.devices
            .iter()
            .filter(move |d| d.parent == Some(parent))
    }

    /// A device's own properties with its bridge's underneath, so a child reads the bridge's
    /// address without holding a copy of it.
    pub fn resolved_properties(&self, device: DeviceId) -> BTreeMap<String, Value> {
        let Some(d) = self.device(device) else {
            return BTreeMap::new();
        };
        let mut out = d
            .parent
            .and_then(|p| self.device(p))
            .map(|p| p.properties.clone())
            .unwrap_or_default();
        // The child wins where both set something.
        out.extend(d.properties.clone());
        out
    }

    pub fn binding(&self, id: BindingId) -> Option<&Binding> {
        self.bindings.iter().find(|b| b.id == id)
    }

    /// The same, to change. Only two things ever do: which contract a combo port presents, and
    /// whether replies may come out of it.
    pub fn binding_mut(&mut self, id: BindingId) -> Option<&mut Binding> {
        self.bindings.iter_mut().find(|b| b.id == id)
    }

    /// Whether this binding is a logical control surface rather than a physical fixture.
    ///
    /// A light group belongs in rooms, scenes, automations and command resolution, but it has no
    /// location of its own: its physical extent is exactly the placements of its member lights.
    /// Keeping this distinction beside the binding lookup gives every world-model boundary the
    /// same answer instead of relying on individual screens to recognize one driver id.
    pub fn is_group_binding(&self, id: BindingId) -> bool {
        self.binding(id)
            .and_then(|binding| self.device(binding.device))
            .is_some_and(|device| device.driver_id == crate::group::DRIVER_ID)
    }

    pub fn room(&self, id: RoomId) -> Option<&Room> {
        self.rooms.iter().find(|r| r.id == id)
    }

    pub fn room_by_key(&self, key: &str) -> Option<&Room> {
        self.rooms.iter().find(|r| r.key == key)
    }

    /// Which room a binding is in, if any.
    ///
    /// The reverse of `Room::bindings`, which is the direction stored — a binding does not name
    /// its room, because a room is a set of bindings and the installer edits it that way.
    pub fn room_of(&self, binding: BindingId) -> Option<RoomId> {
        self.rooms
            .iter()
            .find(|r| r.bindings.contains(&binding))
            .map(|r| r.id)
    }

    /// The binding for one proxy of one device.
    pub fn binding_of(&self, device: DeviceId, local: LocalId) -> Option<BindingId> {
        self.bindings
            .iter()
            .find(|b| b.device == device && b.local == local)
            .map(|b| b.id)
    }

    pub fn bindings_of(&self, device: DeviceId) -> impl Iterator<Item = &Binding> {
        self.bindings.iter().filter(move |b| b.device == device)
    }

    /// Where a driver's control connection actually goes.
    pub fn control_target(&self, device: DeviceId, control: LocalId) -> Option<BindingId> {
        self.control_links
            .iter()
            .find(|l| l.device == device && l.control == control)
            .map(|l| l.to)
    }

    /// Every device wired *to* this binding, with the control connection it uses. This is how
    /// a relay's state change finds the fireplace driver that owns it.
    pub fn followers(&self, binding: BindingId) -> Vec<(DeviceId, LocalId)> {
        self.control_links
            .iter()
            .filter(|l| l.to == binding)
            .map(|l| (l.device, l.control))
            .collect()
    }

    /// Control connections a device declares as required but that nobody wired. An installer
    /// checklist, and a reason to refuse to arm a driver.
    pub fn unwired(&self, manifest: &Manifest, device: DeviceId) -> Vec<LocalId> {
        manifest
            .control
            .iter()
            .filter(|c| c.required && self.control_target(device, c.id).is_none())
            .map(|c| c.id)
            .collect()
    }

    pub fn providers_of_kind(&self, kind: ControlKind) -> impl Iterator<Item = &Binding> {
        // A dialled connection has no provider to be patched to, so nothing can satisfy it and
        // the list is empty rather than everything.
        let want = kind.provider_proxy();
        self.bindings
            .iter()
            .filter(move |b| want.is_some_and(|w| b.proxy_type == w))
    }

    /// What a device's signal connections actually are: what its driver reported, or its
    /// manifest's declaration if it has never reported any.
    ///
    /// The one place either is read. A manifest describes a product line and a television is a
    /// particular unit — see [`Device::dynamic_connections`] — so a caller reaching past this
    /// into `manifest.connection` gets the guess, silently, and routes a room through an input
    /// that may not exist.
    pub fn connections<'a>(device: &'a Device, manifest: &'a Manifest) -> &'a [ConnectionDecl] {
        device
            .dynamic_connections
            .as_deref()
            .unwrap_or(&manifest.connection)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

}

/// Shuffle the named items into the given order without disturbing anything else.
///
/// The slots the named items occupy stay theirs; only which item sits in which slot changes. A
/// list naming three of nine devices therefore reorders those three among their own three
/// positions and leaves the other six exactly where they were — which is what a drag inside one
/// room has to mean, since the caller has no business asserting anything about the other rooms.
///
/// An id in `order` that is not in `items` is ignored; an item not named keeps its place.
fn reorder_in_place<T>(items: &mut Vec<T>, order: &[u32], id: impl Fn(&T) -> u32) {
    let rank = |item: &T| order.iter().position(|o| *o == id(item));
    if !items.iter().any(|item| rank(item).is_some()) {
        return;
    }
    let mut moving: Vec<T> = Vec::new();
    // `None` marks a slot one of the moving items came out of, so they can be poured back into
    // exactly those positions.
    let mut slots: Vec<Option<T>> = Vec::with_capacity(items.len());
    for item in std::mem::take(items) {
        if order.iter().any(|o| *o == id(&item)) {
            slots.push(None);
            moving.push(item);
        } else {
            slots.push(Some(item));
        }
    }
    moving.sort_by_key(|item| rank(item).unwrap_or(usize::MAX));
    let mut moving = moving.into_iter();
    *items = slots
        .into_iter()
        .map(|slot| slot.unwrap_or_else(|| moving.next().expect("one moved item per hole")))
        .collect();
}

#[cfg(test)]
mod order_tests {
    use super::reorder_in_place;

    /// Ids stand in for whole devices; the point is which slot each ends up in.
    fn ids(v: &[u32]) -> Vec<u32> {
        v.to_vec()
    }

    #[test]
    fn a_full_list_is_a_plain_reorder() {
        let mut items = ids(&[1, 2, 3]);
        reorder_in_place(&mut items, &[3, 1, 2], |n| *n);
        assert_eq!(items, ids(&[3, 1, 2]));
    }

    #[test]
    fn a_subset_moves_only_within_its_own_slots() {
        // 2 and 4 occupy slots 1 and 3. Swapping them must not touch 1, 3 or 5.
        let mut items = ids(&[1, 2, 3, 4, 5]);
        reorder_in_place(&mut items, &[4, 2], |n| *n);
        assert_eq!(items, ids(&[1, 4, 3, 2, 5]));
    }

    #[test]
    fn unknown_ids_are_ignored_rather_than_dropping_anything() {
        let mut items = ids(&[1, 2]);
        reorder_in_place(&mut items, &[99, 2, 1], |n| *n);
        assert_eq!(items, ids(&[2, 1]));
        // And a list naming nothing present leaves the whole thing alone.
        reorder_in_place(&mut items, &[99], |n| *n);
        assert_eq!(items, ids(&[2, 1]));
    }
}
