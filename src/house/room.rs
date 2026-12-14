//! Room-level control.
//!
//! A room is the unit of intent. "Watch the Roku" is not a device command — it is a request
//! that resolves, through [`crate::house::path`], into powering things on, switching inputs, and
//! deciding which box now owns the volume. Nobody programs that sequence.
//!
//! Keypad and remote presses land here too, not on a device, which is what lets the same
//! button mean the right thing in every room.

use crate::driver::{Args, DeviceId, GroupDisposition, SceneOperation, SceneRecall};
use crate::house::path::{self, Plan, Signal};
use crate::house::project::{BindingId, OverMedia, RoomId};
use crate::runtime::{Event, Runtime};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, Serialize)]
pub struct Outcome {
    /// Devices touched, in the order they were commanded.
    pub steps: Vec<String>,
    pub events: Vec<Event>,
    /// What the room's volume now controls.
    pub volume: Option<BindingId>,
    /// Anything that could not be done — a route that does not exist, a device that refused.
    pub problems: Vec<String>,
    /// Rules this woke. Only a device *report* fills this — a command changes state, and it is
    /// the report of that change coming back that triggers rules. Empty for a room command,
    /// which is why it is here rather than in a type of its own.
    pub fired: Vec<crate::house::automation::Fired>,
}

/// Where a voice endpoint's reply is to be played. The answer to one turn's question — see
/// [`Runtime::voice_output`].
///
/// Deliberately not a binding id on its own. The switch that asked has no project and cannot
/// look one up, so everything it needs to act travels with the answer: where to send the audio,
/// what to do about the music, and whether it may wake the room to be heard.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "target", rename_all = "snake_case")]
pub enum VoiceTarget {
    /// Out of the endpoint that heard it. What a house does when nothing else is playing.
    Endpoint,
    /// Out of something else in the room.
    Output {
        binding: BindingId,
        /// As the output reported it. Empty means it has not said, and the switch should fall
        /// back rather than guess.
        endpoint: String,
        over_media: OverMedia,
        /// The room is not on, and this output has been asked to make itself heard anyway.
        wake: bool,
    },
    /// There is nowhere to answer from: a microphone-only array in a room with no voice output.
    /// Worth saying rather than silently choosing the endpoint, because "it heard me and said
    /// nothing" is otherwise indistinguishable from a broken assistant.
    Nowhere,
}

#[derive(Clone, Copy)]
enum LightSetting {
    Off,
    On,
    Level(u8),
}

/// One media player a room could use, and whether anything else is using it.
///
/// The unit of a media *pool*: a rack of four Apple TVs is four of these in every room's list,
/// and which one a request lands on is decided per request rather than wired in. See
/// [`Runtime::room_players`].
#[derive(Debug, Clone, Serialize)]
pub struct PoolPlayer {
    pub binding: BindingId,
    pub name: String,
    pub device: DeviceId,
    /// Bound to this room, rather than reached through the wiring from somewhere else.
    pub here: bool,
    /// Which signal solves a route from here to the room. `None` when the player is in the room
    /// and there is nothing to route.
    pub signal: Option<Signal>,
    /// Another room is on a path through this device right now. Playing something on it would
    /// take it away from whoever is watching.
    pub busy: bool,
    /// This is the player the room is currently on. At most one is, and none is until somebody
    /// has asked for something — an idle rack is idle, not playing to everywhere at once.
    pub feeding: bool,
    /// What it has in the foreground, if it says.
    ///
    /// Here rather than left to be read off the binding, because a player in a rack is in no
    /// room — so a screen drawing this room's devices has no state for it at all, and a channel
    /// rail with nothing marked as playing is a rail that looks broken.
    pub app: Option<String>,
    /// How many apps this box says it has installed, which is not the same as what the room
    /// offers: the room shows its shelf, and this is the long list behind it.
    ///
    /// A count rather than the list. Every screen in the house polls this, and a rack of four
    /// Rokus is two hundred channel names on every poll to draw four tiles that say "All apps".
    /// The list itself is one request when somebody opens one — see the `/player/apps` route.
    /// Zero for a box that will not say, such as a SmartCast set.
    pub app_count: usize,
}

/// Which player has an app, and where it sits in that player's own list.
///
/// The index is what artwork is fetched by — `/artwork?binding=..&i=..` — so it has to travel
/// with the player rather than being looked up again later.
#[derive(Debug, Clone, Serialize)]
pub struct On {
    pub player: BindingId,
    pub index: usize,
}

/// Whether a screen's CEC link is the control path for its television, and why not when it is not.
#[derive(Debug, Clone, Serialize)]
pub struct CecStatus {
    pub in_use: bool,
    /// Empty while it is in use. A sentence, not a code: it is read by somebody looking at a
    /// control that has been stood down and wondering whether that is a fault.
    pub why: String,
}

/// One thing a room can be switched to: a box, or the house's own screen.
///
/// What a room's volume control should be, and where a press on it lands.
///
/// Built rather than persisted — see [`Runtime::room_volume`]. The room's own `volume` key is a
/// record of the last thing asked for; this is what the device says now.
#[derive(Debug, Clone, Serialize)]
pub struct RoomVolume {
    /// The binding a `set_volume` on this room actually reaches.
    pub owner: BindingId,
    /// Whether it takes a number. False means up, down and mute and nothing else, which is a row
    /// of buttons rather than a slider.
    pub discrete: bool,
    /// Where it is, if anything has said. `None` is "not reported yet", not zero — drawing a
    /// slider at the bottom for a device that simply has not answered is worse than drawing it
    /// somewhere neutral.
    pub level: Option<u64>,
    pub muted: Option<bool>,
    /// The top of the scale this device works in. Most are 0–100; a receiver in dB is not.
    pub max: u64,
}

/// Not the same list as its players. A navigator is not a `media_player` — it plays nothing and
/// launches nothing — and it is still one of the two things somebody in the room chooses between,
/// so a list built from players alone offered a television and no way to get back to Juno.
#[derive(Debug, Clone, Serialize)]
pub struct RoomInput {
    pub binding: BindingId,
    pub device: DeviceId,
    pub name: String,
    /// `media_player` or `navigator`, so a screen can tell the house's own from a box.
    pub kind: String,
    /// In this room, rather than reached through the wiring from a rack.
    pub here: bool,
    /// Another room is watching through it. Switching to it would take it from them.
    pub busy: bool,
    /// What the room is on now — the same answer a d-pad press follows, so what is lit is what
    /// the keys are driving.
    pub current: bool,
    /// What it has in the foreground, if it says.
    pub app: Option<String>,
}

/// One device a routed signal passes through, and the cable it leaves that device on — the
/// same information [`crate::house::path::Hop`] carries, spelled with names instead of ids so a
/// client can print it without a second lookup.
#[derive(Debug, Clone, Serialize)]
pub struct PathHop {
    pub device: String,
    /// The connection this hop sends the signal out on, and its class. `None` at the sink,
    /// where the signal arrives and this path ends.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub class: Option<String>,
}

/// One source [`Runtime::room_source_paths`] found for a room, resolved for whichever of video
/// and audio it actually carries there.
#[derive(Debug, Clone, Serialize)]
pub struct SourceRoute {
    pub binding: BindingId,
    pub device: DeviceId,
    pub name: String,
    /// `navigator`, `input`, or `media_player` — see the three groups in `room_source_paths`.
    pub kind: String,
    /// Off this room's own input list — see `Room::hidden_sources` — but still listed here,
    /// switched off, so turning it back on does not mean remembering what it used to be called.
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video: Option<Vec<PathHop>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio: Option<Vec<PathHop>>,
}

/// One app a room can play, however many boxes in the pool happen to have it.
#[derive(Debug, Clone, Serialize)]
pub struct RoomApp {
    /// The catalog's name for it, or the device's own where the catalog has never heard of it.
    pub name: String,
    /// The catalog's stable id, when it is a service the catalog knows.
    pub slug: Option<String>,
    /// Where to get this service's picture, as a path on this controller.
    ///
    /// Core's own `/artwork`, not the brand's URL: a screen is not necessarily on a network that
    /// can reach the internet, and core can already fetch it. Empty where there is no picture to
    /// be had — an HDMI input, a channel nobody has artwork for — which a screen draws as its own
    /// placeholder rather than as a broken image.
    ///
    /// Carried here because a room's apps are drawn as pictures. The list said `{name, slug}` and
    /// nothing else, so every screen showing a room's shelf had a name and no way to find the
    /// artwork for it, and drew rows of empty tiles.
    ///
    /// It carries *both* sources — the catalog's picture for the service and a box's own, in that
    /// order — so a client never has to choose between them or discover the second exists. See
    /// [`Runtime::artwork_path`].
    ///
    /// **A path, not a URL.** Resolve it against the controller you are talking to. A screen is
    /// not always on core's origin — a Pi serves its own bundle from loopback — and pasting this
    /// straight into an `<img src>` there asks the wrong host and draws nothing.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub icon: String,
    /// One device's spelling of it, kept so another device's different spelling can be matched
    /// against this entry. Not for showing to anybody — that is `name`.
    #[serde(skip)]
    reported: String,
    pub on: Vec<On>,
    /// At least one player that has it is free. False means it is here but currently spoken for.
    pub available: bool,
}

impl Runtime {
    /// Current room state: `on`, `video_source`, `audio_source`, `volume`, `mute`.
    pub fn room_state(&self, room: RoomId) -> Args {
        self.rooms.get(&room).cloned().unwrap_or_default()
    }

    /// The room's volume as it is *now*, and whether it can be set to a number.
    ///
    /// `volume` in the persisted room state is only written when somebody calls `set_volume` on
    /// the room, which made it useless for deciding whether to draw a slider: a room nobody had
    /// ever set the volume on had no `volume`, so every screen drew no control, so there was no
    /// way to set it. The value is on the device that owns it and has been all along — read it
    /// from there.
    ///
    /// The owner is whichever box the last route decided owns the volume, and the room's audio
    /// sink before any route has been solved — the same order [`Self::volume`] dispatches on, so
    /// what a screen draws and what a press reaches are the same device.
    ///
    /// `discrete` is the question a screen actually has: a slider is a lie against a box that
    /// can only be nudged up and down, and buttons are a poor showing for one that takes a
    /// number. It is the owner's contract that answers it, so a room whose sound comes out of a
    /// receiver gets a slider and the same room falling back to a television's own speakers may
    /// not.
    pub fn room_volume(&self, room: RoomId) -> Option<RoomVolume> {
        let owner = self
            .room_state(room)
            .get("volume_owner")
            .and_then(Value::as_u64)
            .map(|v| v as BindingId)
            .or_else(|| self.project.room(room).and_then(|r| r.audio_sink))?;
        let contract = self.contract_of(owner)?;
        let discrete = contract.supports("set_volume");
        if !discrete && !contract.supports("volume_up") {
            return None;
        }
        Some(RoomVolume {
            owner,
            discrete,
            // What the box says, falling back to what the room was last told — a device that
            // has not reported yet is not a reason to draw nothing.
            level: self
                .state_of(owner)
                .and_then(|s| s.get("volume").and_then(Value::as_u64))
                .or_else(|| self.room_state(room).get("volume").and_then(Value::as_u64)),
            muted: self
                .state_of(owner)
                .and_then(|s| s.get("mute").and_then(Value::as_bool)),
            max: contract.cap("volume_max").as_u64().unwrap_or(100),
        })
    }

    /// Public for the same reason [`Runtime::set_state`] is: a test that needs a room already on
    /// should not have to solve a route through a rack it does not care about to get there.
    ///
    /// Every room-state write in the house goes through here, which is why the durable record is
    /// taken here and not at the nine call sites above it: one of them would have been forgotten,
    /// and a history missing the one command nobody thought about is worse than no history.
    pub fn set_room_state(&mut self, room: RoomId, key: &str, value: Value) {
        // What the room resolved to, kept. Not the plumbing beside it: `volume_owner` names the
        // binding a level was sent to, and `last_*` is a restore hint this file writes to itself
        // — neither is a fact about the house that anybody, or anything, would ask about later.
        if !key.starts_with("last_") && key != "volume_owner" {
            self.journal_room_state(room, key, &value);
        }
        self.rooms
            .entry(room)
            .or_default()
            .insert(key.into(), value);
    }

    /// A remote's press, routed through the room it is in.
    ///
    /// A remote addresses a room, never a device — see `remote.toml`. Nothing here is bound to
    /// anything: which box a key reaches is derived, per press, from where the remote is and what
    /// the room is currently doing. Add a remote to a room and it works; re-cable the room and it
    /// keeps working.
    ///
    /// The split is by **role along the signal chain**, not by device class, because in
    /// navigator -> receiver -> tv the three roles are three different boxes:
    ///
    /// * **transport** (d-pad, select, back, menu, transport keys) goes to the *source* — the
    ///   thing being watched, which is what those keys are steering.
    /// * **volume** goes to the room's volume owner: the last device on the audio path that can
    ///   actually set one (`path::volume_owner`). With a receiver in the chain that is the
    ///   receiver, and with a bare television it is the television — the same rule either way, so
    ///   ARC needs no special case here: it is a `HDMI_ARC` edge the audio route already walks.
    /// * **power** is the whole chain, not one box: `watch` powers on every hop and switches each
    ///   to the input the next one is wired to, which is what makes "power on" land on the right
    ///   HDMI without anybody having programmed the input number.
    ///
    /// Returns `None` when the press is not one this routes, leaving it to automation rules.
    pub fn route_remote(&mut self, binding: BindingId, name: &str, args: &Args) -> Option<Outcome> {
        let room = self.project.room_of(binding)?;
        // Digits and the keys with no home on an AV contract stay rule-only rather than being
        // mapped to something approximate. A wrong target is worse than an unhandled key.
        // A press that names a service rather than an action. The keys a universal remote has
        // spare — the numbers and the coloured row — are the ones people expect to put a channel
        // on, and what they should put on is what this room actually offers.
        //
        // Bound to the shelf by position rather than to a name typed into a setting, so it is
        // dynamic in the way that matters: shelve Hulu first and `1` is Hulu, in every room, with
        // nothing to configure per handset. Launching it is the target driver's own `launch_app`
        // — core says which service, the driver knows how to open it.
        if let Some(app) = self.button_service(room, name, args) {
            let mut launch = Args::new();
            launch.insert("app".into(), json!(app));
            // Said, not swallowed. `.ok()` here made "this room has nothing that can launch it"
            // identical to "that key means nothing" — and the second is silence by design, so the
            // first would have been silence by accident.
            return Some(match self.room_command(room, "launch_app", &launch) {
                Ok(outcome) => outcome,
                Err(e) => {
                    let mut outcome = Outcome::default();
                    outcome.problems.push(format!("{app}: {e}"));
                    outcome
                }
            });
        }

        let key = match name {
            "command" => args.get("command").and_then(Value::as_str)?,
            _ => return None,
        };
        // A held or released key is a ramp, and only the classes that declare `hold` can take it.
        // Sending the click form on release would fire every step twice.
        match args.get("action").and_then(Value::as_str) {
            None | Some("click") | Some("repeat") => {}
            _ => return None,
        }

        match key {
            // The chain, in one command each. `watch` re-runs the route, which powers on every
            // hop and sets every input along the way.
            "power_on" => {
                // The navigator wins over whatever the room was last left on, and that holds
                // whether or not the television is already awake. Power on a Juno remote is the
                // way home: on a set that somebody left on the cable box, deferring to the
                // remembered source means the button appears to do nothing at all, since the
                // one thing it visibly could have done -- change the input -- is the thing it
                // declined to do. Only a room without a reachable navigator falls back to what
                // it was watching.
                let state = self.room_state(room);
                let source = self
                    .room_navigator(room)
                    .map(|b| json!(b))
                    .or_else(|| {
                        state
                            .get("video_source")
                            .or_else(|| state.get("last_video_source"))
                            .cloned()
                    })
                    // Nothing remembered, which is every room until somebody has watched
                    // something once. Power is the first button anybody presses on a new
                    // install, and "watch/listen needs a source" is not an answer to it.
                    .or_else(|| self.default_source(room).map(|b| json!(b)));
                let mut args = Args::new();
                if let Some(source) = source {
                    args.insert("source".into(), source);
                }
                let mut outcome = self.room_command(room, "watch", &args).unwrap_or_default();
                self.cec_fallback(room, &mut outcome, true);
                Some(outcome)
            }
            "power_off" => {
                let mut outcome = self.room_command(room, "off", &Args::new()).ok()?;
                self.cec_fallback(room, &mut outcome, false);
                Some(outcome)
            }
            "power_toggle" => {
                let on = self.room_state(room).get("on").and_then(Value::as_bool) == Some(true);
                let command = if on { "off" } else { "watch" };
                self.room_command(room, command, &Args::new()).ok()
            }

            // The room already owns "which box is the volume" — see `select_source`.
            "volume_up" | "volume_down" | "mute_toggle" => {
                let command = if key == "mute_toggle" {
                    "set_mute"
                } else {
                    key
                };
                self.room_command(room, command, args).ok()
            }

            // Lights, not AV. A remote's dim keys are the room's, exactly as a keypad's are.
            "dim_up" | "dim_down" => self.room_command(room, key, args).ok(),

            // Everything else steers whatever is being watched.
            _ => self.route_to_source(room, key),
        }
    }

    /// The room's own screen, if it has one the video can actually reach.
    ///
    /// Checked against the pathfinder rather than assumed, so a navigator nobody has wired up is
    /// skipped instead of becoming a source that fails every time it is selected.
    fn room_navigator(&self, room: RoomId) -> Option<BindingId> {
        let here = self
            .project
            .room(room)
            .map(|r| r.bindings.clone())
            .unwrap_or_default();
        here.iter().copied().find(|b| {
            let Some(binding) = self.project.binding(*b) else {
                return false;
            };
            binding.proxy_type == "navigator" && self.video_source_connected(room, *b)
        })
    }

    /// What this room shows when nobody has said yet.
    ///
    /// A navigator first, and that ordering is the point: the house's own screen is what a Juno
    /// remote is for, and on a set whose apps are also a `media_player` the two are otherwise
    /// indistinguishable to a first press. Whatever is chosen has to actually be reachable —
    /// asked of the pathfinder rather than assumed — so a box nobody has wired up is skipped
    /// instead of becoming a source that fails every time it is selected.
    fn default_source(&self, room: RoomId) -> Option<BindingId> {
        if let Some(navigator) = self.room_navigator(room) {
            return Some(navigator);
        }

        // Otherwise whatever the room can actually play, which is not the same question as what
        // is *in* the room: on a distributed-video house the players live in a rack and reach the
        // room through the wiring. `room_players` already answers exactly that, including which
        // of them somebody else is currently watching through.
        let mut pool: Vec<PoolPlayer> = self
            .room_players(room)
            .into_iter()
            .filter(|player| self.video_source_connected(room, player.binding))
            .collect();
        pool.sort_by_key(|p| (p.busy, !p.here));
        pool.into_iter().find(|p| !p.busy).map(|p| p.binding)
    }

    /// The service a spare key stands for in this room, if any.
    ///
    /// Position on the shelf, not a name in a setting. A remote is shared by everyone in the
    /// house and outlives any one room's tastes; binding `1` to "Hulu" on the handset would be
    /// wrong the moment it is carried next door, and wrong again when somebody reorders the
    /// shelf. Position follows both for free.
    ///
    /// Only where the room has actually been curated. On an uncurated room the list is whatever
    /// the television reports in whatever order it reports it, and putting the fourth of those on
    /// because somebody pressed `4` is a slot machine.
    fn button_service(&self, room: RoomId, name: &str, args: &Args) -> Option<String> {
        let shelf = self.shelved_apps(room)?;
        let at = match name {
            // `0` is the tenth, the way a channel row is numbered.
            "digit" => match args.get("value").and_then(Value::as_u64)? {
                0 => 9,
                n => (n as usize).checked_sub(1)?,
            },
            // The coloured row, in the order it is printed on every remote ever made.
            "custom" => match args.get("label").and_then(Value::as_str)? {
                "red" => 0,
                "green" => 1,
                "yellow" => 2,
                "blue" => 3,
                _ => return None,
            },
            _ => return None,
        };
        shelf.get(at).cloned()
    }

    /// Send a navigation or transport key to the room's current source.
    ///
    /// `dpad` for the direction and selection keys because that is how both `navigator` and
    /// `media_player` spell them; the transport keys are their own commands and pass through under
    /// their own names. A source that does not declare the command is left alone rather than being
    /// sent something it never claimed.
    fn route_to_source(&mut self, room: RoomId, key: &str) -> Option<Outcome> {
        let (command, args) = match key {
            "up" | "down" | "left" | "right" | "select" | "back" | "menu" | "home" | "info" => {
                let mut a = Args::new();
                a.insert("key".into(), json!(key));
                ("dpad", a)
            }
            "play" | "pause" | "play_pause" | "stop" | "record" | "skip_forward" | "skip_back"
            | "scan_forward" | "scan_reverse" => (key, Args::new()),
            _ => return None,
        };

        // Both kinds of key go to whatever the room is showing. A navigator is a set-top box
        // running Juno's own UI, not a menu floating over somebody else's picture — it is the
        // source, so Play is as much its business as Down is. Where the source genuinely cannot
        // take a transport key, the `supports` check below leaves it alone rather than guessing
        // at another box.
        let source = self.source_binding(room)?;
        let contract = self.contract_of(source)?;
        // `play_pause` on a source that only has the two separate commands is still answerable,
        // and answering it is the difference between a working key and a dead one.
        let command = match (command, contract.supports(command)) {
            (c, true) => c,
            ("play_pause", false) => {
                let playing = self
                    .state_of(source)
                    .and_then(|s| s.get("state"))
                    .and_then(Value::as_str)
                    .map(|s| s == "playing")
                    .unwrap_or(false);
                if playing { "pause" } else { "play" }
            }
            _ => return None,
        };
        if !self.contract_of(source)?.supports(command) {
            return None;
        }

        let mut outcome = Outcome::default();
        match self.command(source, command, &args) {
            Ok(events) => {
                outcome.steps.push(command.to_string());
                outcome.events = events;
            }
            Err(e) => outcome.problems.push(e.to_string()),
        }
        Some(outcome)
    }

    /// Where a voice endpoint's reply should come out, decided at the moment somebody speaks.
    ///
    /// Called by the voice switch once per turn, while the person is still talking, because every
    /// input to the answer moves: what is playing, whether the room is on, which outputs are
    /// reachable. Deciding it when a speaker is adopted and pushing the answer at the switch
    /// would mean a reply arriving at a television that was turned off an hour ago.
    ///
    /// The rules, in order:
    ///
    /// 1. An output in the room that somebody ticked for voice, **if the room is already on**.
    ///    Answering out of the speakers somebody is listening to is the point of the feature.
    /// 2. The same output when the room is off but somebody asked for it to be woken — see
    ///    [`Room::voice_wake`](crate::house::project::Room::voice_wake).
    /// 3. Otherwise the endpoint's own speaker, leaving the room alone. That is the default,
    ///    and the bedroom at one in the morning is what it is for.
    /// 4. Failing all three, a ticked output anyway, waking it. A microphone-only array in a
    ///    dark room has nowhere else to answer from, and a house that cannot answer at all
    ///    reads as broken in a way a television coming on does not.
    ///
    /// An output that has not said where it can be reached is not a candidate at any step: a
    /// blank address is a failed request in the middle of a turn, when falling back to the
    /// speaker was available all along.
    ///
    /// The mix mode is the installer's choice narrowed by what the output can actually do. An
    /// output that cannot mix can only pause however the box was ticked, and one that can mix
    /// but cannot resume a stream where it left off can only duck — a paused internet radio
    /// station resumes four seconds into the future, which is worse than being talked over.
    pub fn voice_output(&self, endpoint: BindingId) -> VoiceTarget {
        let has_speaker = self
            .contract_of(endpoint)
            .is_some_and(|c| c.cap("has_speaker").as_bool() == Some(true));
        let fallback = || {
            if has_speaker {
                VoiceTarget::Endpoint
            } else {
                VoiceTarget::Nowhere
            }
        };

        let Some(room) = self.project.room_of(endpoint) else {
            return fallback();
        };
        let Some(here) = self.project.room(room) else {
            return fallback();
        };

        // Ticked, willing to take voice, not known to be offline, and — the one that catches
        // most of them — having said where it can be reached. A driver that has not reported an
        // endpoint has nowhere to send audio, and offering it would mean a failed HTTP request
        // in the middle of a turn instead of a clean fall back to the speaker.
        //
        // `online` is only believed when the driver has said something about it: an output that
        // has never reported is not thereby offline.
        let ticked: Vec<(BindingId, crate::house::project::OverMedia, String)> = here
            .bindings
            .iter()
            .filter_map(|b| Some((*b, self.project.binding(*b)?.voice_out?)))
            .filter(|(b, _)| {
                self.contract_of(*b)
                    .is_some_and(|c| c.cap("has_voice").as_bool() == Some(true))
                    && self
                        .state_of(*b)
                        .and_then(|s| s.get("online"))
                        .and_then(Value::as_bool)
                        != Some(false)
            })
            .filter_map(|(b, mode)| {
                let at = self
                    .state_of(b)
                    .and_then(|s| s.get("endpoint"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                (!at.is_empty()).then_some((b, mode, at))
            })
            .collect();

        let Some((binding, wanted, at)) = ticked.first().cloned() else {
            return fallback();
        };

        let room_on = self.room_state(room).get("on").and_then(Value::as_bool) == Some(true);
        if !room_on && !here.voice_wake && has_speaker {
            return VoiceTarget::Endpoint;
        }

        let contract = self.contract_of(binding);
        let can_mix = contract.is_some_and(|c| c.cap("has_mixing").as_bool() == Some(true));
        let can_pause = contract.is_some_and(|c| c.cap("has_pause").as_bool() == Some(true));
        let over_media = match wanted {
            _ if !can_mix => OverMedia::Pause,
            OverMedia::Pause if !can_pause => OverMedia::Duck,
            chosen => chosen,
        };

        VoiceTarget::Output {
            binding,
            // As the output itself reported it. Core never builds this: a Sonos or a media-server
            // player is reached some other way, and an address assembled here out of a property
            // and a port would only ever be right for the one device it was written for.
            endpoint: at,
            over_media,
            // Whether the output has to bring the room up before anything is audible. The Pi
            // behind a television has a CEC link and can; saying so here is what lets it.
            wake: !room_on,
        }
    }

    /// Work out where a room's picture and sound end up, from what is in it and how it is wired.
    ///
    /// A room with no sinks has nowhere to route to — `path::route` answers `NoSink` and every
    /// "watch this" fails — and until now nothing ever set them outside the demo house. They are
    /// inferrable, so they are inferred: a television is where the picture ends, and sound ends at
    /// the receiver when there is one because that is the last box that can set a volume.
    ///
    /// ARC needs no special case, and that is the point of deriving this from the graph rather
    /// than from a list of classes: a set wired back to a receiver over `HDMI_ARC` is a set whose
    /// audio leaves it again, and the receiver is found as the audio sink for exactly the same
    /// reason it would be if the cable ran the other way.
    ///
    /// Only ever fills a blank. Somebody who has said which television is the room's has said
    /// something this cannot work out, and re-deriving over it would undo that on the next device
    /// added.
    pub fn infer_room_endpoints(&mut self, room: RoomId) {
        let Some(here) = self.project.room(room) else {
            return;
        };
        let bindings = here.bindings.clone();
        // Old projects could name a navigator or a media player here because the picker offered
        // them. Keeping that value would leave the room looking configured while every route
        // ended at a source, so invalid legacy choices are handed back to inference.
        let mut video = here
            .video_sink
            .filter(|binding| bindings.contains(binding) && self.is_video_sink(*binding));
        let mut audio = here.audio_sink;
        let kind = |b: &BindingId| {
            self.project
                .binding(*b)
                .map(|x| x.proxy_type.clone())
                .unwrap_or_default()
        };

        // The picture ends only at something whose contract says it is a display. Sources do not
        // become sinks because they happen to be the only video-shaped binding in the room.
        if video.is_none() {
            video = bindings
                .iter()
                .find(|binding| self.is_video_sink(**binding))
                .copied();
        }

        // Sound ends at whatever can still set a volume after it. A receiver in the room is that
        // box; failing one, the television is.
        //
        // A receiver also takes it *back* from the television, which is the one case this
        // deliberately re-decides. The television is a fallback, not a choice — it is only ever
        // here because there was nothing better when the room was last looked at, and the day
        // somebody adds a receiver is the day there is. Told apart from a real choice by being
        // the video sink: a room whose sound was deliberately pointed anywhere else keeps it.
        let receiver = bindings.iter().find(|b| kind(b) == "receiver").copied();
        if audio.is_none() || (audio == video && receiver.is_some()) {
            audio = receiver.or(video);
        }

        if let Some(r) = self.project.rooms.iter_mut().find(|r| r.id == room) {
            r.video_sink = video;
            r.audio_sink = audio;
        }
    }

    /// Whether this binding may be the final destination of a room's picture.
    ///
    /// A capability rather than a proxy-name list: a projector or a future display driver opts
    /// in from its own contract, while navigators and media players remain sources no matter what
    /// a configurator happens to offer.
    pub fn is_video_sink(&self, binding: BindingId) -> bool {
        self.contract_of(binding)
            .is_some_and(|contract| contract.cap("is_video_sink").as_bool() == Some(true))
    }

    /// The room's usable video sink. Invalid persisted choices do not make controls appear.
    pub fn room_video_sink(&self, room: RoomId) -> Option<BindingId> {
        let here = self.project.room(room)?;
        let sink = here.video_sink?;
        (here.bindings.contains(&sink) && self.is_video_sink(sink)).then_some(sink)
    }

    /// The coordinator and any node it presents are one physical product for internal AV.
    ///
    /// Both television drivers now declare their screen and their launcher as two proxies on one
    /// device, so the common case is `root(d) == root(d)` and trivially true. The walk is for the
    /// shape Roku used to have and any driver may still take: a coordinator that *presents* its
    /// screen as a child device after asking the hardware what it is.
    fn same_device_family(&self, left: DeviceId, right: DeviceId) -> bool {
        let root = |mut device: DeviceId| {
            // A malformed parent loop must not hang a controls poll. Projects are tiny, and after
            // one pass over every device there cannot be another legitimate ancestor.
            for _ in 0..=self.project.devices.len() {
                let Some(parent) = self.project.device(device).and_then(|item| item.parent) else {
                    break;
                };
                device = parent;
            }
            device
        };
        root(left) == root(right)
    }

    /// Whether one declared video source has a real, *drivable* path to this room's display —
    /// not just a wired one. See [`path::Plan::resolved`]: a matrix or receiver behind IR or
    /// serial can be topologically routable long before core has been taught the codes to
    /// actually switch it, and offering that as a working input is worse than not listing it.
    ///
    /// Integrated smart-TV launchers are the one no-cable case: their player and display are two
    /// bindings on the same physical device, and `open_app_launcher` is the driver's declaration
    /// that it knows how to switch to that internal source. Every separate box must solve through
    /// the signal graph.
    pub fn video_source_connected(&self, room: RoomId, source: BindingId) -> bool {
        let Some(sink) = self.room_video_sink(room) else {
            return false;
        };
        let Some(binding) = self.project.binding(source) else {
            return false;
        };
        if !self
            .contract_of(source)
            .is_some_and(|contract| contract.cap("is_video_source").as_bool() == Some(true))
        {
            return false;
        }
        let integrated = self
            .project
            .binding(sink)
            .is_some_and(|display| self.same_device_family(display.device, binding.device))
            && self
                .contract_of(source)
                .is_some_and(|contract| contract.supports("open_app_launcher"));
        integrated
            || path::route(self, binding.device, room, Signal::Video).is_ok_and(|p| p.resolved)
    }

    /// Reach the television over CEC when the room's own route could not do it.
    ///
    /// A fallback and not a first choice: a set with a working driver is driven by that driver,
    /// and this runs only where that left problems behind — no route, or a television that refused.
    /// Sending both would make a set that answers to each toggle itself back off.
    fn cec_fallback(&mut self, room: RoomId, outcome: &mut Outcome, on: bool) {
        if outcome.problems.is_empty() {
            return;
        }
        let Some(screen) = self.cec_controller(room) else {
            return;
        };
        let mut args = Args::new();
        args.insert("on".into(), json!(on));
        if let Ok(events) = self.command(screen, "tv_power", &args) {
            outcome.steps.push("tv_power".into());
            outcome.events.extend(events);
            // Waking the set is only half of it: CEC's Active Source is what puts the television
            // on the input this screen is plugged into, which is the whole reason it is here.
            if on && let Ok(more) = self.command(screen, "tv_select", &Args::new()) {
                outcome.steps.push("tv_select".into());
                outcome.events.extend(more);
            }
            // The route failing is why this ran; saying so twice would make a working power key
            // look broken.
            outcome.problems.clear();
        }
    }

    /// The CEC link that should drive this room's television, if one should.
    ///
    /// Found through the wiring rather than by looking around the room. A CEC line reaches the
    /// set at the far end of the lead it is plugged into and no other — a screen in the den
    /// cannot put the kitchen's television into standby, and a room with two sets has two answers
    /// rather than one. So: which television is this room's, and is there a link wired to it that
    /// should be the control path.
    pub fn cec_controller(&self, room: RoomId) -> Option<BindingId> {
        let television = self.room_television(room)?;
        let link = self.cec_link_into(television)?;
        self.cec_status(link)
            .is_some_and(|status| status.in_use)
            .then_some(link)
    }

    /// The television this room's picture ends at.
    ///
    /// The stated sink first, because a room with two sets is a choice somebody made rather than
    /// one to re-derive. Otherwise the one `tv` in the room — and with several, none, because
    /// guessing which television a command was meant for is how it lands on the wrong one.
    pub fn room_television(&self, room: RoomId) -> Option<DeviceId> {
        let here = self.project.room(room)?;
        if let Some(sink) = here.video_sink
            && let Some(binding) = self.project.binding(sink)
            && binding.proxy_type == "tv"
        {
            return Some(binding.device);
        }
        let mut sets = here
            .bindings
            .iter()
            .filter_map(|b| self.project.binding(*b))
            .filter(|b| b.proxy_type == "tv")
            .map(|b| b.device);
        let only = sets.next()?;
        sets.all(|other| other == only).then_some(only)
    }

    /// A CEC link plugged into this television.
    ///
    /// Walked from the set backwards: every lead into it, the device at the other end, and the
    /// link hanging under that device. Which is what makes this true rather than nearly true —
    /// the screen that can drive a television is the one whose cable reaches it.
    pub fn cec_link_into(&self, television: DeviceId) -> Option<BindingId> {
        self.project
            .signal_links
            .iter()
            .filter(|link| link.to_device == television)
            .find_map(|link| self.cec_link_of(link.from_device))
    }

    /// This screen's CEC line, if it has one.
    ///
    /// A binding on the screen itself, beside the picture and the sound — one box, one cable,
    /// three things travelling on it. It was a child device for a day, which made a wire look
    /// like a machine.
    pub fn cec_link_of(&self, screen: DeviceId) -> Option<BindingId> {
        self.project
            .bindings_of(screen)
            .find(|b| b.proxy_type == "cec_link")
            .map(|b| b.id)
    }

    /// Whether a CEC link is what drives its television, and if not, why not.
    ///
    /// `None` for anything that is not one — there is no question to answer about a light.
    ///
    /// Two conditions, and they are different questions. The switch is whether this installation
    /// wants CEC to be the control path; it lives on the screen and is inherited, because it is a
    /// decision about that screen rather than about the wire. The second is the one nobody should
    /// have to answer by hand: a television with a driver that can be *asked* is a better control
    /// path than a wire that can only be shouted down, so a room that has one takes CEC out of the
    /// way by itself.
    ///
    /// "Can be asked" is read off the television's manifest rather than off what it has happened
    /// to say. A set that has not reported yet still has two-way control — it may have been
    /// unplugged since breakfast — and deciding this on the last thing heard would flip the
    /// control path back and forth as a television goes on and off.
    ///
    /// The reason travels with the answer because it is the whole of what somebody looking at a
    /// struck-out device needs: "off" is a state, "the VIZIO drives this set" is an explanation,
    /// and only one of them stops them turning it back on and breaking it again.
    pub fn cec_status(&self, binding: BindingId) -> Option<CecStatus> {
        let contract = self.contract_of(binding)?;
        if contract.proxy_type != "cec_link" {
            return None;
        }
        let device = self.project.binding(binding)?.device;

        // Absent means on: a screen wired into a set is the common case, and a property nobody
        // has touched should behave the way its tooltip says.
        let wanted = self.instance(device).is_none_or(|inst| {
            inst.property("Control the television over CEC")
                .as_bool()
                .unwrap_or(true)
        });
        if !wanted {
            return Some(CecStatus {
                in_use: false,
                why: "Switched off on this screen — the television is driven some other way."
                    .to_string(),
            });
        }

        // Which set this line can actually reach: the one at the far end of this screen's lead.
        // Plugged into nothing it drives nothing, and saying so is more use than leaving it
        // looking ready — the fix is a cable on the connections canvas, and nothing else says so.
        let screen = device;
        let Some(television) = self.television_at_the_end_of(screen) else {
            return Some(CecStatus {
                in_use: false,
                why: "This screen is not wired to a television, so its CEC line reaches nothing. \
                      Draw the lead on the connections canvas."
                    .to_string(),
            });
        };

        match self.answers_for_itself(television) {
            Some(name) => Some(CecStatus {
                in_use: false,
                why: format!("{name} has its own driver, which can be asked. CEC cannot."),
            }),
            None => Some(CecStatus {
                in_use: true,
                why: String::new(),
            }),
        }
    }

    /// The television at the far end of this screen's lead.
    ///
    /// Followed through the wiring, because that is the only set this screen's CEC line can
    /// reach. Asking the room instead was nearly right, and wrong in the two houses that matter:
    /// one with two televisions, where it took whichever was listed first, and a screen wired to
    /// a matrix rather than straight to a set, where it named a television the cable never
    /// touches.
    fn television_at_the_end_of(&self, screen: DeviceId) -> Option<DeviceId> {
        self.project
            .signal_links
            .iter()
            .filter(|link| link.from_device == screen)
            .map(|link| link.to_device)
            .find(|to| self.project.bindings_of(*to).any(|b| b.proxy_type == "tv"))
    }

    /// Whether a television answers for itself: it can be asked, not only told.
    ///
    /// Read off the manifest rather than off what the set has happened to say. One that has not
    /// reported yet still has two-way control — it may have been unplugged since breakfast — and
    /// deciding this on the last thing heard would flip the control path back and forth as a
    /// television goes on and off.
    ///
    /// A declared transport is the line. A driver with one holds a conversation with the set —
    /// core opens the socket and the driver can ask as well as tell; one with only an emitter is
    /// shouting at it from across the room and cannot tell whether anything happened, which is
    /// the same thing CEC does and so no reason to prefer it.
    ///
    /// Presence, not `kind`. This read `kind == "network"` and so answered "no" for a Hisense,
    /// whose transport says `mqtt`, and for a Qolsys panel, whose says `tcp` — both two-way
    /// drivers that were being offered CEC as though they were IR. Nothing in core dispatches on
    /// that word (the socket comes from `port`/`tls`, and MQTT is chosen by the driver's own
    /// `HostCall::Publish`), so matching on it was matching on a comment.
    fn answers_for_itself(&self, television: DeviceId) -> Option<String> {
        let powered = self
            .project
            .bindings_of(television)
            .filter(|b| b.proxy_type == "tv")
            .any(|b| {
                self.contract_of(b.id)
                    .is_some_and(|c| c.supports("on") || c.supports("power_toggle"))
            });
        if !powered {
            return None;
        }
        self.manifest_of(television)
            .is_some_and(|m| m.control.iter().any(|c| c.kind.is_dialled()))
            .then(|| self.project.device(television).map(|d| d.name.clone()))
            .flatten()
    }

    /// What the room is watching: the source it was last put on, or the one thing it could be.
    ///
    /// The fallback matters on a room nobody has pressed `watch` in yet — a d-pad press there
    /// would otherwise do nothing at all, which reads as a broken remote rather than as an
    /// unmade choice. With exactly one navigable source in the room there is no choice to make.
    fn source_binding(&self, room: RoomId) -> Option<BindingId> {
        self.room_video_sink(room)?;
        if let Some(b) = self
            .room_state(room)
            .get("video_source")
            .and_then(Value::as_u64)
            .map(|binding| binding as BindingId)
            .filter(|binding| self.video_source_connected(room, *binding))
        {
            return Some(b);
        }
        // Nobody has pressed `watch` in this room, which is most rooms most of the time — a
        // television gets turned on with its own remote and Juno is asked to drive whatever is
        // already up. So ask the screen what it is showing, the same question a person answers by
        // looking at it.
        if let Some(b) = self.showing_on_sink(room) {
            return Some(b);
        }
        // Nothing said and nothing to read. With exactly one navigable thing in the room there is
        // still no choice to make; with two there is, and guessing is how a d-pad press lands on
        // the box nobody is watching.
        let here = self.project.room(room)?;
        let mut navigable = here.bindings.iter().copied().filter(|b| {
            self.contract_of(*b)
                .map(|c| c.supports("dpad"))
                .unwrap_or(false)
                && self.video_source_connected(room, *b)
        });
        let only = navigable.next()?;
        navigable.next().is_none().then_some(only)
    }

    /// What the room's screen is currently showing, read off the screen itself.
    ///
    /// A television reports which of its inputs it is on. Follow the wiring back from that input
    /// and you have the box somebody is looking at — which is the thing a d-pad press is for, and
    /// it is knowable without anybody having told Juno anything.
    ///
    /// The set's own apps are the case that has no wire: a VIZIO on SmartCast is on none of its
    /// HDMI inputs, and the thing being driven is the same device's own player. So an input
    /// nothing is wired to falls back to the screen's own player rather than to nothing, which is
    /// the difference between a working Down key and "nothing this room is showing takes `down`".
    fn showing_on_sink(&self, room: RoomId) -> Option<BindingId> {
        let sink = self.room_video_sink(room)?;
        let screen = self.project.binding(sink)?.device;
        // Off is not showing anything, and a key sent at a dark television is a key nobody meant.
        if self.state_of(sink)?.get("on").and_then(Value::as_bool) != Some(true) {
            return None;
        }

        let navigable = |device: DeviceId| -> Option<BindingId> {
            self.project
                .bindings_of(device)
                .map(|b| b.id)
                .find(|b| self.contract_of(*b).is_some_and(|c| c.supports("dpad")))
        };

        // Which input it is on, and what is plugged into it.
        if let Some(on) = self
            .state_of(sink)
            .and_then(|s| s.get("connection"))
            .and_then(Value::as_u64)
        {
            let wired = self
                .project
                .signal_links
                .iter()
                .find(|link| link.to_device == screen && u64::from(link.to_connection) == on);
            if let Some(link) = wired
                && let Some(b) = navigable(link.from_device)
            {
                return Some(b);
            }
        }

        // On itself: a smart set showing its own apps, which is where a d-pad press goes.
        navigable(screen)
    }

    /// What the room's screen is showing, when it is not showing one of the room's sources.
    ///
    /// The set's own answer to "what is on", for the cases where nothing else in Juno has one.
    /// A television on AirPlay, or on an HDMI port nobody has drawn a cable to, is showing
    /// something real — and every screen in the house said "Nothing playing", because the only
    /// things they knew how to name were sources the room could be switched to.
    ///
    /// `None` where something else already answers: a routed box is named by the pool, and a
    /// jack with a cable in it resolves through the wiring to whatever is on the far end. This
    /// is only the gap.
    ///
    /// **Showable, not pickable.** It deliberately does not go through `room_inputs`: nothing is
    /// wired to AirPlay and no command switches a set to it, so offering it as a source would be
    /// a tile that can only disappoint. What somebody wants from it is the answer to "what am I
    /// looking at", which is a label.
    pub fn room_showing(&self, room: RoomId) -> Option<String> {
        let sink = self.room_video_sink(room)?;
        // Off is showing nothing, and naming an input on a dark television is worse than saying
        // so — the same test `showing_on_sink` opens with.
        if self.state_of(sink)?.get("on").and_then(Value::as_bool) != Some(true) {
            return None;
        }

        // One of the set's own — AirPlay, a built-in free-TV app. The set names it; this does
        // not keep a list. See the `tv` contract's `built_in_sources`.
        if let Some(source) = self
            .state_of(sink)
            .and_then(|s| s.get("source"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(source.to_string());
        }

        // Otherwise the jack it is on, but only where nothing is wired to it: with a cable
        // drawn, the box on the far end is the answer and the pool already gives its name.
        let on = self
            .state_of(sink)
            .and_then(|s| s.get("connection"))
            .and_then(Value::as_u64)
            .filter(|c| *c > 0)?;
        let screen = self.project.binding(sink)?.device;
        let wired = self
            .project
            .signal_links
            .iter()
            .any(|link| link.to_device == screen && u64::from(link.to_connection) == on);
        if wired {
            return None;
        }
        // Its name as the set reported it — "HDMI 3", not the number a project wired against.
        self.connections_of(screen)
            .iter()
            .find(|c| u64::from(c.id) == on)
            .map(|c| c.name.clone())
    }

    /// Run a room command. The single entry point for keypads, the UI, automations, and the
    /// assistant.
    ///
    /// Wrapped so the route it took is written down. `Outcome::steps` has always held the devices
    /// a room command touched, in order, and it was handed to the caller and then dropped — so
    /// "why did the bedroom end up on the wrong input" was answerable only by whoever happened to
    /// be holding the response. It goes to the log ring, at debug, because it is a diagnostic:
    /// what the controller did on the way to an answer. What the room *ended up on* is a
    /// different fact with a different lifetime, and is not this.
    pub fn room_command(
        &mut self,
        room: RoomId,
        command: &str,
        args: &Args,
    ) -> Result<Outcome, String> {
        let result = self.run_room_command(room, command, args);
        let title = self
            .project
            .room(room)
            .map(|r| r.title.clone())
            .unwrap_or_else(|| format!("room {room}"));
        match &result {
            Ok(outcome) if !outcome.steps.is_empty() => crate::log::line(
                None,
                tracing::Level::DEBUG,
                &format!(
                    "{title}: {command} via {}{}",
                    outcome.steps.join(" → "),
                    match outcome.problems.is_empty() {
                        true => String::new(),
                        // The half that says why it is not what somebody expected — a set that
                        // would not take `info`, a box another room is holding.
                        false => format!(" — {}", outcome.problems.join("; ")),
                    }
                ),
            ),
            // A command that touched nothing is not worth a line; one that could not run is.
            Err(why) => crate::log::line(
                None,
                tracing::Level::DEBUG,
                &format!("{title}: {command} did not run — {why}"),
            ),
            Ok(_) => {}
        }
        result
    }

    fn run_room_command(
        &mut self,
        room: RoomId,
        command: &str,
        args: &Args,
    ) -> Result<Outcome, String> {
        // A room whose AV belongs to another system hands these five over and keeps the rest.
        // Lights, scenes and every automation written against them are untouched — see
        // `Room::av_zone`.
        if let Some(zone) = self.project.room(room).and_then(|r| r.av_zone) {
            match command {
                "watch" => return self.delegate_source(room, zone, args, Signal::Video),
                "listen" => return self.delegate_source(room, zone, args, Signal::Audio),
                "off" => return self.delegate(room, zone, "off", Args::new()),
                "set_volume" | "volume_up" | "volume_down" | "set_mute" => {
                    return self.delegate(room, zone, command, args.clone());
                }
                _ => {}
            }
        }
        match command {
            "watch" => self.select_source(room, args, Signal::Video),
            "listen" => self.select_source(room, args, Signal::Audio),
            "off" => Ok(self.shut_down(room)),
            "all_lights_off" => Ok(self.lights_off(room)),
            "launch_app" => self.launch_app(room, args),

            // Navigation and transport, at the room. The same keys a media player takes, asked of
            // the room instead of the box — which is the only way to press Down without first
            // knowing which of four Apple TVs the room is currently on.
            //
            // Routed by `route_to_source`, which is the same path a Juno remote's keys already
            // take. One route, so a key that works on the remote works from a phone, a rule and
            // the assistant, and a source that never declared the command is left alone rather
            // than sent something it would refuse.
            "dpad" => {
                let key = args
                    .get("key")
                    .and_then(Value::as_str)
                    .ok_or("dpad needs a key")?;
                self.route_to_source(room, key)
                    .ok_or_else(|| format!("nothing this room is showing takes `{key}`"))
            }
            "play" | "pause" | "play_pause" | "stop" | "skip_forward" | "skip_back"
            | "scan_forward" | "scan_reverse" => self
                .route_to_source(room, command)
                .ok_or_else(|| format!("nothing this room is showing takes `{command}`")),
            "all_lights_on" => {
                // No level means the ordinary `on` signal. A dimmer owns the level it comes
                // back at; substituting 100% here destroys that remembered setting. An explicit
                // percentage remains an intentional `set_level` command.
                let setting = args
                    .get("level")
                    .and_then(Value::as_u64)
                    .map(|l| l.min(100) as u8)
                    .map_or(LightSetting::On, LightSetting::Level);
                Ok(self.lights(room, setting))
            }
            "dim_up" | "dim_down" => {
                // A step, not a destination. Twenty is the size of a notch on most keypads: it
                // takes a sensible number of presses to cross the range without any one of them
                // being a jolt, and it is what webui's Dimmer/Brighter chips already send.
                let step = args
                    .get("step")
                    .and_then(Value::as_u64)
                    .map(|s| s.clamp(1, 100) as i16)
                    .unwrap_or(20);
                Ok(self.nudge(room, if command == "dim_up" { step } else { -step }))
            }
            "activate_scene" => {
                let id = self.scene_arg(room, args.get("name"))?;
                let mode = match args.get("mode").and_then(Value::as_str) {
                    Some("dynamic") => SceneRecall::Dynamic,
                    _ => SceneRecall::Static,
                };
                Ok(self.activate_scene_with_mode(id, mode))
            }
            // A Pico's one button for a scene: on if the room is not showing it, otherwise off.
            // Read from the lights rather than remembered from the last press — see
            // `scene_showing` — so somebody who left the scene by hand gets it back on the next
            // press instead of a room turned off underneath them.
            "toggle_scene" => {
                let id = self.scene_arg(room, args.get("name"))?;
                if !self.scene_showing(id) {
                    return Ok(self.activate_scene(id));
                }
                if args.contains_key("off") {
                    let off = self.scene_arg(room, args.get("off"))?;
                    return Ok(self.activate_scene(off));
                }
                // No off-scene: turn off what this one lit, and nothing else in the room.
                let mut outcome = Outcome::default();
                let lit: Vec<BindingId> = self
                    .project
                    .scene(id)
                    .map(|s| s.steps.iter().filter(|s| s.command != "off").map(|s| s.binding).collect())
                    .unwrap_or_default();
                for binding in lit {
                    let name = self.project.binding(binding).map(|b| b.name.clone()).unwrap_or_default();
                    match self.command(binding, "off", &Args::new()) {
                        Ok(events) => {
                            outcome.steps.push(format!("{name}: off"));
                            outcome.events.extend(events);
                        }
                        Err(e) => outcome.problems.push(format!("{name}: {e}")),
                    }
                }
                Ok(outcome)
            }
            "set_volume" | "volume_up" | "volume_down" | "set_mute" => {
                self.volume(room, command, args)
            }
            other => Err(format!("no room command `{other}`")),
        }
    }

    // -- delegated AV ------------------------------------------------------------------------

    /// Send one command straight to the zone that owns this room's AV.
    fn delegate(
        &mut self,
        room: RoomId,
        zone: BindingId,
        command: &str,
        args: Args,
    ) -> Result<Outcome, String> {
        let mut outcome = Outcome::default();
        let name = self
            .project
            .binding(zone)
            .map(|b| b.name.clone())
            .unwrap_or_else(|| format!("zone {zone}"));
        match self.command(zone, command, &args) {
            Ok(events) => {
                outcome.steps.push(format!("{name}: {command}"));
                outcome.events = events;
                // The zone owns the volume by definition — there is no path for the
                // pathfinder to have picked a device off.
                outcome.volume = Some(zone);
                if command == "off" {
                    self.set_room_state(room, "on", Value::Bool(false));
                }
            }
            Err(e) => outcome.problems.push(format!("{name}: {e}")),
        }
        Ok(outcome)
    }

    /// Play a source in a room whose AV belongs to somebody else.
    ///
    /// The translation that makes this bearable: everyone above still asks in Juno's terms —
    /// a binding id, resolved from "the Apple TV" the way every other command is — and the id
    /// that goes over the wire is the far system's own, read off the device it named.
    ///
    /// A source that system has never heard of is refused here rather than sent into the dark.
    /// A Juno-native player in a Control4-routed room is a real mistake somebody can make, and
    /// the honest answer is that Control4 cannot play it, not silence.
    fn delegate_source(
        &mut self,
        room: RoomId,
        zone: BindingId,
        args: &Args,
        signal: Signal,
    ) -> Result<Outcome, String> {
        let source = args
            .get("source")
            .and_then(Value::as_u64)
            .ok_or("watch/listen needs a source")? as u32;

        let device = self
            .project
            .binding(source)
            .map(|b| b.device)
            .or_else(|| self.project.device(source).map(|d| d.id))
            .ok_or_else(|| format!("no source {source}"))?;

        let zone_device = self
            .project
            .binding(zone)
            .map(|b| b.device)
            .ok_or_else(|| format!("no zone {zone}"))?;

        // Both have to be behind the same bridge. Two Control4 processors in one house is a
        // real arrangement, and asking one to play the other's Apple TV would be accepted here
        // and quietly do nothing there.
        let parent_of = |d| self.project.device(d).and_then(|d| d.parent);
        if parent_of(device) != parent_of(zone_device) {
            return Err(format!(
                "{} is not on the system that routes this room",
                self.project
                    .device(device)
                    .map(|d| d.name.clone())
                    .unwrap_or_else(|| source.to_string())
            ));
        }

        let far = self
            .project
            .device(device)
            .and_then(|d| d.properties.get(Runtime::NODE_PROPERTY).cloned())
            .and_then(|v| v.as_str().map(str::to_string))
            .ok_or_else(|| {
                format!(
                    "{} has no id on that system",
                    self.project
                        .device(device)
                        .map(|d| d.name.clone())
                        .unwrap_or_else(|| source.to_string())
                )
            })?;

        let mut call = Args::new();
        call.insert("source".into(), Value::from(far));
        call.insert(
            "signal".into(),
            Value::from(match signal {
                Signal::Video => "video",
                Signal::Audio => "audio",
            }),
        );

        let outcome = self.delegate(room, zone, "select_source", call)?;
        if outcome.problems.is_empty() {
            // Kept in Juno's own terms. The zone reports the far system's id back, and a room
            // that stored *that* could not tell the UI which device is playing.
            let key = match signal {
                Signal::Video => "video_source",
                Signal::Audio => "audio_source",
            };
            self.set_room_state(room, key, Value::from(source));
            self.set_room_state(room, "on", Value::Bool(true));
        }
        Ok(outcome)
    }

    /// Solve a source into this room and execute the plan.
    ///
    /// Video implies audio: asking to *watch* something and getting no sound is not a
    /// partial success, so both paths are solved and the audio failure is reported rather
    /// than swallowed.
    fn select_source(
        &mut self,
        room: RoomId,
        args: &Args,
        primary: Signal,
    ) -> Result<Outcome, String> {
        let source = args
            .get("source")
            .and_then(Value::as_u64)
            .ok_or("watch/listen needs a source")? as u32;

        // The assistant passes a binding; the pathfinder works in devices.
        let device = self
            .project
            .binding(source)
            .map(|b| b.device)
            .or_else(|| self.project.device(source).map(|d| d.id))
            .ok_or_else(|| format!("no source {source}"))?;

        // An integrated launcher originates picture and sound inside the television, so it has
        // no provider jack for the signal graph to start at. The opt-in command is the driver's
        // statement that this media-player binding is still a real room source, and that it
        // knows how to select itself — Home on some sets, a dedicated input on others.
        //
        // Only a binding placed in this room gets the no-jack exception. A launcher in a rack is
        // still a physical source and must prove a cable path to this room like every other box.
        let app_launcher = self
            .contract_of(source)
            .is_some_and(|c| c.supports("open_app_launcher"));
        let local_launcher = app_launcher
            && self.room_video_sink(room).and_then(|sink| {
                self.project
                    .binding(sink)
                    .map(|display| self.same_device_family(display.device, device))
            }) == Some(true);

        let mut outcome = Outcome::default();
        let mut plans: Vec<Plan> = Vec::new();

        let signals = match primary {
            Signal::Video => vec![Signal::Video, Signal::Audio],
            Signal::Audio => vec![Signal::Audio],
        };
        for signal in signals {
            match path::route(self, device, room, signal) {
                Ok(plan) => plans.push(plan),
                Err(path::RouteError::NoSource(from)) if local_launcher && from == device => {
                    // The driver command below is the route for an integrated source.
                }
                Err(e) => {
                    if signal == primary {
                        return Err(e.to_string());
                    }
                    outcome.problems.push(e.to_string());
                }
            }
        }

        // Deduplicate: video and audio usually share most of their path, and issuing the same
        // power-on twice is how a toggle-only device ends up back off.
        let mut issued: Vec<(BindingId, String)> = Vec::new();
        for plan in &plans {
            for step in &plan.steps {
                let key = (step.binding, step.command.clone());
                if issued.contains(&key) {
                    continue;
                }
                issued.push(key);
                match self.command(step.binding, &step.command, &step.args) {
                    Ok(events) => {
                        let name = self
                            .project
                            .binding(step.binding)
                            .map(|b| b.name.clone())
                            .unwrap_or_default();
                        outcome.steps.push(format!("{name}: {}", step.command));
                        outcome.events.extend(events);
                    }
                    Err(e) => outcome.problems.push(e.to_string()),
                }
            }
            if let Some(v) = plan.volume {
                outcome.volume = Some(v);
            }
        }

        // Routable boxes use the ordinary signal plan above and then open Home. Integrated
        // launchers use the same command after taking the no-jack exception. The driver owns
        // both implementations; core only preserves the order: route first, select Home second.
        if app_launcher {
            match self.command(source, "open_app_launcher", &Args::new()) {
                Ok(events) => {
                    let name = self
                        .project
                        .binding(source)
                        .map(|b| b.name.clone())
                        .unwrap_or_default();
                    outcome.steps.push(format!("{name}: open_app_launcher"));
                    outcome.events.extend(events);
                }
                Err(e) => outcome.problems.push(e.to_string()),
            }
        }

        let key = if primary == Signal::Video {
            "video_source"
        } else {
            "audio_source"
        };
        self.set_room_state(room, key, json!(source));
        self.set_room_state(room, "on", json!(true));
        if let Some(v) = outcome.volume {
            self.set_room_state(room, "volume_owner", json!(v));
        }
        Ok(outcome)
    }

    /// Turn the room off, leaving alone anything another room is still using.
    fn shut_down(&mut self, room: RoomId) -> Outcome {
        let mut outcome = Outcome::default();
        let in_use = self.devices_in_use_elsewhere(room);

        let bindings: Vec<BindingId> = self
            .project
            .room(room)
            .map(|r| r.bindings.clone())
            .unwrap_or_default();

        for b in bindings {
            let Some(binding) = self.project.binding(b) else {
                continue;
            };
            let device = binding.device;
            let kind = binding.proxy_type.clone();
            let name = binding.name.clone();

            // Lights are not part of "off" for an AV room — that is `all_lights_off`, and
            // conflating them is how a room goes dark when someone stops the music.
            //
            // A keypad is here for the same reason a sensor is: there is nothing to turn off. It
            // would fall through harmlessly — it has no commands to find — but a keypad whose
            // device happened to be in use would be reported as "left on", which is not a thing a
            // keypad can be.
            if matches!(
                kind.as_str(),
                "light" | "switch" | "thermostat" | "sensor" | "lock" | "keypad"
            ) {
                continue;
            }
            if in_use.contains(&device) {
                outcome
                    .problems
                    .push(format!("{name} left on — another room is using it"));
                continue;
            }
            let Some(contract) = self.contract_of(b) else {
                continue;
            };
            // A source has no power to cut. `media_player` declares no `off` at all — it
            // plays, pauses and stops — so testing only for `off` skipped it silently and
            // "turn the room off" darkened the television while the streamer carried on
            // behind it. Whatever the contract's word for stopping is, use that one.
            let stop = if contract.supports("off") {
                "off"
            } else if contract.supports("stop") {
                "stop"
            } else {
                continue;
            };
            match self.command(b, stop, &Args::new()) {
                Ok(events) => {
                    outcome.steps.push(format!("{name}: {stop}"));
                    outcome.events.extend(events);
                }
                Err(e) => outcome.problems.push(e.to_string()),
            }
        }

        self.set_room_state(room, "on", json!(false));
        // What it was watching, kept across the off so turning the room back on resumes it. The
        // live keys still clear — nothing is selected while the room is off, and every reader of
        // `video_source` means "on and showing this" — but a remote's power key would otherwise
        // have nothing to go back to and would turn the room on to a blank input.
        for key in ["video_source", "audio_source"] {
            if let Some(was) = self.rooms.entry(room).or_default().remove(key) {
                self.set_room_state(room, &format!("last_{key}"), was);
            }
        }
        outcome
    }

    /// Devices another *active* room still has selected. Shared racks are the norm, and
    /// powering off a matrix because one room finished is the classic integration bug.
    fn devices_in_use_elsewhere(&self, room: RoomId) -> Vec<DeviceId> {
        let mut out = Vec::new();
        for (other, state) in &self.rooms {
            if *other == room || state.get("on").and_then(Value::as_bool) != Some(true) {
                continue;
            }
            for key in ["video_source", "audio_source"] {
                let Some(source) = state.get(key).and_then(Value::as_u64) else {
                    continue;
                };
                let Some(device) = self.project.binding(source as u32).map(|b| b.device) else {
                    continue;
                };
                for signal in [Signal::Video, Signal::Audio] {
                    if let Ok(plan) = path::route(self, device, *other, signal) {
                        out.extend(plan.hops.iter().map(|h| h.device));
                    }
                }
            }
        }
        out
    }

    fn lights_off(&mut self, room: RoomId) -> Outcome {
        self.lights(room, LightSetting::Off)
    }

    /// Put a room into a scene.
    ///
    /// Every step is tried even when one fails, the same bargain the rest of this module makes: a
    /// bulb somebody unplugged should not leave the other five where they were. What went wrong
    /// lands in `problems`, and the room still ends up as close to the scene as it can get.
    ///
    /// A step naming a binding that has since been removed is skipped rather than reported. A
    /// scene outliving one of its lights is ordinary — somebody replaced a lamp — and it is not
    /// something the person who just pressed the button can do anything about.
    /// What a room can be asked to do, with the arguments each one takes.
    ///
    /// One list, here, because there were two: the assistant's error message carried one and
    /// the configurator would have carried another, and a command added to the match above
    /// would have quietly gone missing from both. Anything that drives a room — a voice turn,
    /// a rule, a keypad button drawn on the connections canvas — reads this.
    pub const COMMANDS: &'static [(&'static str, &'static str, &'static [&'static str])] = &[
        ("off", "Everything off", &[]),
        ("all_lights_on", "All lights on", &["level"]),
        ("all_lights_off", "All lights off", &[]),
        ("dim_up", "Dim up", &["step"]),
        ("dim_down", "Dim down", &["step"]),
        ("activate_scene", "Scene", &["name"]),
        ("toggle_scene", "Toggle scene", &["name", "off"]),
        ("watch", "Watch", &["source"]),
        ("listen", "Listen", &["source"]),
        (
            "launch_app",
            "Channel",
            &["app", "content_id", "content_kind"],
        ),
        // `level` and `mute`, not `percent` and `muted`. These two said the latter while
        // `volume` below has always read the former, so anything that built a call from this
        // list — the assistant, a voice turn, a keypad button on the connections canvas — sent
        // an argument core did not look for and got the default instead: 30% for a volume
        // nobody asked to be 30%, and `true` for a mute, which made unmuting from a keypad
        // impossible. It failed silently in both directions, because a missing argument here is
        // indistinguishable from one deliberately omitted.
        //
        // `level`/`mute` win because they are what the *contracts* say: `params.level` and
        // `params.mute` in tv.toml and media_player.toml, which is what `volume` forwards to the
        // device. Renaming those instead would have been three repos and a driver ABI.
        ("set_volume", "Set volume", &["level"]),
        ("volume_up", "Volume up", &[]),
        ("volume_down", "Volume down", &[]),
        ("set_mute", "Mute", &["mute"]),
        // The keys somebody holds a remote to press. At the room because that is the level a
        // person thinks at — "down", not "down on the Apple TV in the rack" — and core already
        // knows which box the room is watching. See the `dpad` arm in `room_command`.
        ("dpad", "Navigate", &["key"]),
        ("play", "Play", &[]),
        ("pause", "Pause", &[]),
        ("play_pause", "Play or pause", &[]),
        ("stop", "Stop", &[]),
        ("skip_forward", "Next", &[]),
        ("skip_back", "Previous", &[]),
        ("scan_forward", "Fast forward", &[]),
        ("scan_reverse", "Rewind", &[]),
    ];

    pub fn activate_scene(&mut self, scene: crate::house::scene::SceneId) -> Outcome {
        self.activate_scene_with_mode(scene, SceneRecall::Static)
    }

    pub fn activate_scene_with_mode(
        &mut self,
        scene: crate::house::scene::SceneId,
        mode: SceneRecall,
    ) -> Outcome {
        let mut outcome = Outcome::default();
        let Some(document) = self.project.scene(scene).cloned() else {
            outcome.problems.push(format!("no scene {scene}"));
            return outcome;
        };

        // Borrowed scenes always recall their untouched provider resource. Juno scenes opt into
        // the same one-request path when native animation/effects are enabled. Core never tries
        // to reproduce a dynamic palette with repeated REST commands.
        if (document.authority == crate::house::scene::SceneAuthority::Borrowed
            || document.animation.enabled
            || mode == SceneRecall::Dynamic)
            && !self.testing_mode()
        {
            match self.scene_native(scene, SceneOperation::Recall { mode }) {
                Ok((response, events))
                    if matches!(
                        response.disposition,
                        GroupDisposition::Handled | GroupDisposition::Queued
                    ) =>
                {
                    outcome.steps.push(format!(
                        "{}: Hue {} recall",
                        document.title,
                        match mode {
                            SceneRecall::Static => "static",
                            SceneRecall::Dynamic => "dynamic",
                        }
                    ));
                    outcome.events.extend(events);
                }
                Ok((response, _)) => outcome.problems.push(
                    response
                        .problem
                        .unwrap_or_else(|| "the scene has no available native controller".into()),
                ),
                Err(problem) => outcome.problems.push(problem),
            }
            return outcome;
        }

        // Isolated test sessions must never emit a provider request. Borrowed scenes carry the
        // exact device steps used by preview/deployment, so applying those steps to dummy state
        // is both safe and faithful. An empty borrowed scene produces an empty outcome, which the
        // AI surface reports as a failure rather than a green receipt for no state change.

        for step in document.steps {
            let Some(name) = self.project.binding(step.binding).map(|b| b.name.clone()) else {
                continue;
            };
            match self.command(step.binding, &step.command, &step.args) {
                Ok(events) => {
                    outcome.steps.push(format!("{name}: {}", step.command));
                    outcome.events.extend(events);
                }
                Err(e) => outcome.problems.push(format!("{name}: {e}")),
            }
        }
        outcome
    }

    /// The scene a room command's argument names, or why there is none.
    fn scene_arg(
        &self,
        room: RoomId,
        name: Option<&Value>,
    ) -> Result<crate::house::scene::SceneId, String> {
        let Some(name) = name.and_then(Value::as_str) else {
            return Err("which scene?".into());
        };
        self.project.scene_named(Some(room), name).ok_or_else(|| {
            let known = crate::house::scene::titles(&self.project, room);
            match known.is_empty() {
                true => format!("there is no scene called `{name}`, and none here yet"),
                false => format!("there is no scene called `{name}` — there is {}", known.join(", ")),
            }
        })
    }

    /// Whether every light in a scene is where the scene puts it, near enough.
    ///
    /// Near enough because hardware rounds: a scene saying 40% reads back 39 from one dimmer and
    /// 41 from another, and a colour temperature comes back through mireds. A step this cannot
    /// judge (anything but on, off, level, colour temperature and colour) does not count against
    /// it. A scene with nothing to judge is not showing — the press should do something.
    pub fn scene_showing(&self, scene: crate::house::scene::SceneId) -> bool {
        let Some(scene) = self.project.scene(scene) else {
            return false;
        };
        let near = |state: &Args, key: &str, want: Option<&Value>, by: f64| {
            match (state.get(key).and_then(Value::as_f64), want.and_then(Value::as_f64)) {
                (Some(is), Some(want)) => (is - want).abs() <= by,
                _ => false,
            }
        };
        let on = |state: &Args| {
            state.get("on").and_then(Value::as_bool).unwrap_or_else(|| {
                state.get("level").and_then(Value::as_f64).is_some_and(|l| l > 0.0)
            })
        };
        let mut judged = 0;
        for step in &scene.steps {
            if self.project.binding(step.binding).is_none() {
                continue;
            }
            let state = self.state_of(step.binding).cloned().unwrap_or_default();
            let holds = match step.command.as_str() {
                "off" => !on(&state),
                "on" => on(&state),
                "set_level" => near(&state, "level", step.args.get("level"), 2.0),
                "set_cct" => near(&state, "kelvin", step.args.get("kelvin"), 100.0),
                // Hue is an angle: 359 and 1 are two degrees apart, not 358.
                "set_color" => {
                    let hue = match (
                        state.get("hue").and_then(Value::as_f64),
                        step.args.get("hue").and_then(Value::as_f64),
                    ) {
                        (Some(is), Some(want)) => {
                            let d = (is - want).rem_euclid(360.0);
                            d.min(360.0 - d) <= 3.0
                        }
                        _ => false,
                    };
                    hue && near(&state, "sat", step.args.get("sat"), 3.0)
                }
                _ => continue,
            };
            if !holds {
                return false;
            }
            judged += 1;
        }
        judged > 0
    }

    /// The rooms that are one space with this one, worked out from the plan.
    ///
    /// A kitchen open to a dining room is two rooms and one space, and the floorplan already
    /// knows which — an opening that is an archway or a half wall joins them, a door does not,
    /// because a door is shut. This is the first thing to ask it, and the question its
    /// `open_spaces` was written for: what somebody standing at the kitchen speaker is looking at.
    ///
    /// Just the room itself where the plan says nothing, which covers every house that has not
    /// been drawn.
    pub fn open_space_of(
        &self,
        room: crate::house::project::RoomId,
    ) -> Vec<crate::house::project::RoomId> {
        let plan = &self.project.floorplan;
        let of_plan = |id: &String| plan.rooms().find(|r| r.id == *id).and_then(|r| r.room_id);
        for space in plan.open_spaces() {
            let ids: Vec<_> = space.iter().filter_map(of_plan).collect();
            if ids.contains(&room) {
                return ids;
            }
        }
        vec![room]
    }

    /// The rooms next to this one, and what is between them.
    ///
    /// [`Self::open_space_of`] answers "what am I standing in"; this answers "what is around me",
    /// which is the other half and the one a model needs to be any use about a house it cannot
    /// see. Empty for a house nobody has drawn, which is most of them — a guess about what is
    /// next to the kitchen is worse than not knowing, because the guess gets acted on.
    ///
    /// The second list is this room's openings that touch nothing else: the outdoors. A window on
    /// an outside wall is how a room says it has daylight, and there is nowhere else in the
    /// system that fact is written down.
    pub fn next_to(
        &self,
        room: crate::house::project::RoomId,
    ) -> (
        Vec<(crate::house::project::RoomId, crate::floorplan::OpeningKind)>,
        Vec<crate::floorplan::OpeningKind>,
    ) {
        let plan = &self.project.floorplan;
        // Building-wide, and safe to be: a shape id is unique across the document and
        // `neighbours` never pairs two floors, so a pair resolved here cannot cross one.
        // A shape nobody linked to a core room is dropped silently, exactly as `open_space_of`
        // drops it — a wall somebody drew and never said what it was is not a room yet.
        let of_plan = |id: &str| plan.rooms().find(|r| r.id == id).and_then(|r| r.room_id);
        let mut inside = Vec::new();
        let mut outside = Vec::new();
        for (a, b, kind) in plan.neighbours() {
            match b {
                None => {
                    if of_plan(a) == Some(room) {
                        outside.push(kind);
                    }
                }
                Some(b) => {
                    let (Some(a), Some(b)) = (of_plan(a), of_plan(b)) else {
                        continue;
                    };
                    // Two shapes both linked to one core room is not refused anywhere, and it
                    // would otherwise report the kitchen as being next to the kitchen.
                    if a == b {
                        continue;
                    }
                    let other = if a == room {
                        b
                    } else if b == room {
                        a
                    } else {
                        continue;
                    };
                    // One wall often carries a door and a hatch. The room is named once, by the
                    // most open thing between the two — "Dining (open), Dining (door)" reads as
                    // two rooms.
                    //
                    // Ranked rather than asked `is_open`, which answers a different question and
                    // put a door and a window on the same footing: neither is open, so whichever
                    // was drawn first won. A kitchen with a serving hatch beside its door came
                    // back as "Dining (window)" or "Dining (door)" depending on the order the
                    // installer happened to draw them in, and the first of those tells the model
                    // it cannot walk into the dining room.
                    match inside.iter_mut().find(|(id, _)| *id == other) {
                        Some(seen) if openness(kind) > openness(seen.1) => seen.1 = kind,
                        Some(_) => {}
                        None => inside.push((other, kind)),
                    }
                }
            }
        }
        (inside, outside)
    }

    /// The drawn rooms a placed device can see, or light, named the way somebody would say them.
    ///
    /// [`Self::next_to`] answers what is around a room. This answers what a *device* reaches,
    /// which is the one spatial question no amount of reading a room's name can settle: a sensor
    /// in the corner of a through-room does not see the far end of it, and a lamp in the hall
    /// does not light the landing. The geometry is [`crate::floorplan::Floorplan::covered_rooms`];
    /// what is here is the join back onto the words people use, because a drawn shape's id is not
    /// one of them.
    ///
    /// Empty for a device nobody has placed, and empty for one nobody has given a coverage to —
    /// which is most of them, and is why every caller says nothing rather than saying "nowhere".
    pub fn covers(&self, binding: BindingId) -> Vec<String> {
        let plan = &self.project.floorplan;
        let Some(on) = plan.placement.devices.get(&binding) else {
            return Vec::new();
        };
        plan.covered_rooms(on)
            .into_iter()
            .map(|id| self.drawn_name(id))
            .collect()
    }

    /// What to call a drawn shape out loud: the core room it is linked to, the name somebody
    /// wrote on it, or its id — in that order.
    ///
    /// The link wins because the rest of the house calls that room by its core title, and a card
    /// that reaches "Kitchen" while everything else says "Kitchen (also: galley)" is two names for
    /// one place. The id is the last resort and never a good answer; it is here so that an
    /// unnamed shape is still identifiable rather than reported as an empty string.
    fn drawn_name(&self, shape: &str) -> String {
        let Some(shape) = self.project.floorplan.rooms().find(|r| r.id == shape) else {
            return shape.into();
        };
        shape
            .room_id
            .and_then(|id| self.project.room(id))
            .map(|room| room.title.clone())
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| match shape.name.is_empty() {
                true => shape.id.clone(),
                false => shape.name.clone(),
            })
    }

    /// Write down what a room is doing now, under a name.
    ///
    /// Only the bindings in the room, and only what each is currently reporting — a device that
    /// has said nothing since the controller started contributes nothing, because guessing at it
    /// would bake a default into a scene somebody thinks they captured from the room in front of
    /// them.
    pub fn capture_scene(
        &mut self,
        rooms: &[crate::house::project::RoomId],
        title: &str,
    ) -> Result<crate::house::scene::SceneId, String> {
        use crate::house::scene::{SceneStep, capture_binding, worth_capturing};

        if title.trim().is_empty() {
            return Err("a scene needs a name".into());
        }

        // One room that is part of an open space captures the space. Somebody standing in a
        // kitchen that flows into the dining room and saying "save this as Relax" is looking at
        // both, and a scene that kept half of what they were looking at would be wrong in a way
        // they would only find out about later. The rooms it ended up covering are recorded on
        // the scene, so what happened is visible rather than magic.
        let covered: Vec<crate::house::project::RoomId> = match rooms {
            [] => Vec::new(),
            [one] => self.open_space_of(*one),
            several => several.to_vec(),
        };

        let bindings: Vec<BindingId> = match covered.as_slice() {
            // A scene of the whole house is every binding that is in a room. Anything unplaced is
            // left out: a device nobody has filed is not part of an arrangement of the house.
            [] => self
                .project
                .rooms
                .iter()
                .flat_map(|r| r.bindings.clone())
                .collect(),
            some => {
                let mut out = Vec::new();
                for r in some {
                    let room = self
                        .project
                        .room(*r)
                        .ok_or_else(|| format!("no room {r}"))?;
                    out.extend(room.bindings.clone());
                }
                out
            }
        };

        let mut steps = Vec::new();
        for b in bindings {
            let Some(contract) = self.contract_of(b).cloned() else {
                continue;
            };
            let Some(proxy) = self.proxies.get(&contract.proxy_type) else {
                continue;
            };
            let state = self.state_of(b);
            if !worth_capturing(state) {
                continue;
            }
            for (command, args) in capture_binding(&contract, proxy, state.expect("checked")) {
                steps.push(SceneStep {
                    binding: b,
                    command,
                    args,
                });
            }
        }

        if steps.is_empty() {
            return Err("nothing in that room is reporting anything to save".into());
        }
        Ok(self.project.put_scene(title, covered, steps))
    }

    /// Every dimmable light in the room a step from where it already is.
    ///
    /// Per light, and read back from state rather than tracked here, because the whole point of a
    /// brighter button is that it is relative to what somebody is looking at. Two lamps left at
    /// 20% and 80% stay twenty apart after a press; setting them both to one number would flatten
    /// a room somebody had arranged, and that is what a keypad user notices immediately.
    ///
    /// A light already at the top does not stop the others moving, and does not report a problem
    /// either — pressing brighter in a bright room is not a failure, it is just nothing left to
    /// give. It clamps into 1..=100 rather than reaching 0, because a dimmer's down button should
    /// leave a room dim and not dark: `all_lights_off` is a different button, and a household that
    /// cannot find its way back to the switch is the failure mode worth avoiding.
    fn nudge(&mut self, room: RoomId, step: i16) -> Outcome {
        let mut outcome = Outcome::default();
        let bindings: Vec<BindingId> = self
            .project
            .room(room)
            .map(|r| r.bindings.clone())
            .unwrap_or_default();

        for b in bindings {
            let Some(binding) = self.project.binding(b) else {
                continue;
            };
            if !matches!(binding.proxy_type.as_str(), "light" | "switch") {
                continue;
            }
            // A group has a derived average level and fans its command out to its members.
            // Nudging that average first and then nudging the members would both flatten the
            // room and address every grouped light twice. Relative changes belong to the
            // physical lights; the group state follows them automatically.
            if self.is_group(binding.device) {
                continue;
            }
            // A switch has no level to step. Skipped rather than turned on or off, because
            // "brighter" said about something with two positions means nothing.
            if !self.contract_of(b).is_some_and(|c| c.supports("set_level")) {
                continue;
            }
            let name = binding.name.clone();
            let now = self
                .state_of(b)
                .and_then(|s| s.get("level").cloned())
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as i16;
            let next = (now + step).clamp(1, 100) as u8;
            if i16::from(next) == now {
                continue;
            }

            let args: Args = [("level".to_string(), Value::from(next))]
                .into_iter()
                .collect();
            match self.command(b, "set_level", &args) {
                Ok(events) => {
                    outcome.steps.push(format!("{name} {next}%"));
                    outcome.events.extend(events);
                }
                Err(e) => outcome.problems.push(e.to_string()),
            }
        }
        outcome
    }

    /// Logical lighting roots in a room: every group once, plus physical loads that no group
    /// in this room owns. Sending both a group command and commands to its children races the
    /// same bridge loads and is the reason a bulk On/Off could occasionally leave one behind.
    ///
    /// If a member's group is absent from this room, keep the member addressable here. That
    /// protects imperfect imports and cross-room configurations instead of silently skipping a
    /// real light merely because its owner was assigned elsewhere.
    pub(crate) fn room_light_roots(&self, room: RoomId) -> Vec<BindingId> {
        let bindings = self
            .project
            .room(room)
            .map(|r| r.bindings.clone())
            .unwrap_or_default();

        bindings
            .iter()
            .copied()
            .filter(|binding_id| {
                let Some(binding) = self.project.binding(*binding_id) else {
                    return false;
                };
                if !matches!(binding.proxy_type.as_str(), "light" | "switch") {
                    return false;
                }

                self.group_binding_of(*binding_id)
                    .is_none_or(|group| !bindings.contains(&group))
            })
            .collect()
    }

    /// Physical state leaves behind the room's logical lighting controls. Commands go to roots,
    /// but an ownership guard reads leaves: bridge/group state can lag the member reports whose
    /// actual levels the person sees.
    pub(crate) fn room_light_leaves(&self, room: RoomId) -> Vec<BindingId> {
        let mut leaves = Vec::new();
        for root in self.room_light_roots(room) {
            let Some(binding) = self.project.binding(root) else {
                continue;
            };
            if self.is_group(binding.device) {
                let members = self.member_bindings_of(root);
                // An empty/unresolved group remains as an unknown state and therefore blocks the
                // condition instead of making an empty room look safely dark.
                if members.is_empty() {
                    leaves.push(root);
                } else {
                    leaves.extend(members);
                }
            } else {
                leaves.push(root);
            }
        }
        leaves.sort_unstable();
        leaves.dedup();
        leaves
    }

    /// Whether the room is safe for an automatic lighting level to take ownership.
    ///
    /// A known non-zero `level` or `on: true` means somebody (or another rule) already chose
    /// the room's state. Missing state also returns false: connection loss is not evidence that
    /// the lights are off. Group roots are used so a native bridge group and its children do not
    /// disagree merely because their reports arrived a few milliseconds apart.
    pub(crate) fn room_lights_are_off(&self, room: RoomId) -> bool {
        let leaves = self.room_light_leaves(room);
        !leaves.is_empty()
            && leaves.into_iter().all(|binding| {
                let Some(state) = self.state_of(binding) else {
                    return false;
                };
                match state.get("on").and_then(Value::as_bool) {
                    Some(false) => true,
                    Some(true) => false,
                    None => state
                        .get("level")
                        .and_then(Value::as_u64)
                        .is_some_and(|level| level == 0),
                }
            })
    }

    /// Whether an automatic lighting policy still owns the room at one exact level.
    /// Dimmable loads must match; binary switches only need to remain on because they cannot
    /// encode a percentage. Missing state fails closed, just like the off guard.
    pub(crate) fn room_lights_are_at(&self, room: RoomId, expected: u8) -> bool {
        let leaves = self.room_light_leaves(room);
        !leaves.is_empty()
            && leaves.into_iter().all(|binding| {
                let Some(state) = self.state_of(binding) else {
                    return false;
                };
                if state.get("on").and_then(Value::as_bool) != Some(true) {
                    return false;
                }
                if self
                    .contract_of(binding)
                    .is_some_and(|contract| contract.supports("set_level"))
                {
                    state.get("level").and_then(Value::as_u64) == Some(u64::from(expected))
                } else {
                    true
                }
            })
    }

    /// Every media player this room could actually play something on.
    ///
    /// Not the same list as "the players in this room". A rack with four Apple TVs behind a
    /// matrix has none of them in any room, and every one of them can reach every screen in the
    /// house — which is the whole reason somebody wired it that way. A pool of players is what
    /// distributed video *is*, and a room asking for Netflix should be handed a free one rather
    /// than the one whose name somebody happens to know.
    ///
    /// Reachability is the pathfinder's answer, not a guess: a player is in a room's pool if it
    /// is bound to the room, or if a signal from it solves a route to that room's sink.
    pub fn room_players(&self, room: RoomId) -> Vec<PoolPlayer> {
        let here: Vec<BindingId> = self
            .project
            .room(room)
            .map(|r| r.bindings.clone())
            .unwrap_or_default();
        let in_use = self.devices_in_use_elsewhere(room);
        let state = self.room_state(room);
        let selected: Vec<BindingId> = ["video_source", "audio_source"]
            .iter()
            .filter_map(|k| state.get(*k).and_then(Value::as_u64))
            .map(|b| b as BindingId)
            .collect();

        let is_player = |me: &Self, b: BindingId| {
            me.project
                .binding(b)
                .is_some_and(|x| x.proxy_type == "media_player")
        };

        let mut pool: Vec<PoolPlayer> = Vec::new();
        for binding in &self.project.bindings {
            let b = binding.id;
            if !is_player(self, b) {
                continue;
            }
            // A player in the room needs no route: it is plugged into the television in front of
            // the person asking. Anything else has to prove it can get there.
            let signal = if here.contains(&b) {
                None
            } else {
                // Video first, because a video route implies its audio and a room's `watch` is
                // what most of these are for. An audio-only player — a streamer feeding a
                // distributed audio matrix — is still in the pool, reached the other way.
                match [Signal::Video, Signal::Audio]
                    .into_iter()
                    .find(|s| path::route(self, binding.device, room, *s).is_ok())
                {
                    Some(s) => Some(s),
                    None => continue,
                }
            };
            pool.push(PoolPlayer {
                binding: b,
                name: binding.name.clone(),
                device: binding.device,
                here: signal.is_none(),
                signal,
                busy: in_use.contains(&binding.device),
                feeding: selected.contains(&b),
                app: self
                    .state_of(b)
                    .and_then(|s| s.get("app"))
                    .and_then(Value::as_str)
                    .map(|a| self.app_catalog().canonical(a)),
                app_count: self.reported_apps(b).len(),
            });
        }

        // Stable, and in the order a person would expect to be offered them: what is free before
        // what is not, what is in the room before what is down the hall, and then by id so the
        // same house answers the same way twice. Every screen in the house polls this.
        pool.sort_by_key(|p| (p.busy, !p.here, p.binding));
        pool
    }

    /// What this room can play, as one app per service rather than one per box.
    ///
    /// The point of the whole catalog. Four boxes with Netflix on them are one `Netflix` here,
    /// under the name the catalog gives it — so a screen offers "Netflix" and not "the Roku's
    /// Netflix" beside "the Apple TV's Netflix", and nobody is asked a question about which
    /// television's copy of an app they meant.
    ///
    /// Order is stable: first appearance walking the pool, which is itself stably ordered. A rail
    /// of channel artwork that reshuffles between polls is unusable.
    ///
    /// # A room with a shelf shows its shelf
    ///
    /// Everything below builds what the room *could* play, which is the honest answer and a bad
    /// menu: a Roku brings fifty channels and a SmartCast set brings its platform's whole column.
    /// Where somebody has put a shelf in the room, that is the menu instead — see
    /// [`Self::shelved_apps`] — and the long lists are still one press away, per box, under their
    /// own artwork. A room with no shelf is unchanged, which is what every house had before.
    pub fn room_apps(&self, room: RoomId) -> Vec<RoomApp> {
        let catalog = self.app_catalog();
        let out = self.room_playable(room);

        // No shelf in this room: everything it could play, in the order the pool was walked.
        let Some(shelf) = self.shelved_apps(room) else {
            return out;
        };

        // A shelf, so the shelf is the menu — in the order somebody shelved it, and only the
        // entries a player in this room can actually reach. A shelved app with nothing to play
        // it is dropped rather than drawn: pressing a tile that cannot work is worse than not
        // being offered it, and the shelf is a statement about the house, not about this room's
        // wiring.
        //
        // An empty shelf offers nothing, deliberately. Emptying the den's shelf means the den
        // offers nothing; putting the den back on automatic is deleting the shelf, which is the
        // same gesture as deleting any other device.
        shelf
            .iter()
            .filter_map(|want| {
                out.iter()
                    .find(|app| catalog.same(&app.reported, want))
                    .cloned()
            })
            .collect()
    }

    /// Which on-screen display *draws* this room, which is a different question from which one
    /// is standing in it.
    ///
    /// [`Self::room_navigator`] answers the second and is what the pathfinder wants: a screen in
    /// here, wired so the picture reaches the television. This one answers "whose launcher shows
    /// this room", and a house with a matrix separates the two — one Pi in a rack, its picture
    /// routed to four rooms, and every one of those has a navigator without having one in it.
    ///
    /// Worked out rather than chosen. This was a field somebody set on the room, which meant a
    /// house with a screen behind every television still had a row asking which one — and the
    /// answer was the television it was plugged into every time. The wiring already knows: the
    /// nearest navigator by the same pathfinder that solves every other signal in this house, so
    /// a screen on the box wired straight to the set beats the same model sitting in a rack four
    /// hops away through a matrix.
    ///
    /// Two rooms that could draw on the same screen take one each where there is a second to take,
    /// so a pair of Pis in a rack feeding a pair of rooms does not leave one of them idle while
    /// both rooms queue for the other.
    ///
    /// Which means this cannot be answered for one room alone: "is that screen spoken for" is a
    /// question about every other room's answer, and answering it per-room independently gave two
    /// rooms the same screen — each one stepping off the first candidate because the *other* room
    /// was assumed to want it. So the whole house is assigned in one pass, in project room order,
    /// and this returns the one row it was asked about. Deterministic, and no room's answer
    /// depends on being asked first.
    pub fn navigator_of(&self, room: RoomId) -> Option<BindingId> {
        self.navigators_by_room().remove(&room)
    }

    /// Every room's screen, decided together. See [`Self::navigator_of`].
    fn navigators_by_room(&self) -> BTreeMap<RoomId, BindingId> {
        let mut claimed: Vec<BindingId> = Vec::new();
        let mut out = BTreeMap::new();
        for here in &self.project.rooms {
            let mut ranked = self.navigator_distances(here.id);
            // Distance first, then binding id — the id only to break a tie the wiring cannot, so
            // that the same house always answers the same way rather than however the device list
            // happened to be ordered.
            ranked.sort_by_key(|(binding, hops)| (*hops, *binding));
            // Sharing is legitimate — one Pi feeding four rooms is the case the matrix exists for
            // — so a room whose every candidate is claimed still gets its nearest rather than
            // nothing.
            let Some(pick) = ranked
                .iter()
                .find(|(binding, _)| !claimed.contains(binding))
                .or_else(|| ranked.first())
                .map(|(binding, _)| *binding)
            else {
                continue;
            };
            claimed.push(pick);
            out.insert(here.id, pick);
        }
        out
    }

    /// Every navigator in the house that could draw this room, and how far away it is.
    ///
    /// The whole house, not this room's own bindings: a matrix feeding four rooms off one Pi is
    /// the case where the right screen is standing somewhere else entirely.
    ///
    /// A screen in the room that the picture cannot reach is still a candidate, ranked behind
    /// every one that routes. That is a Pi somebody has adopted and not finished plugging in, and
    /// it is the whole of what a fresh house looks like — dropping it left a room with a screen
    /// standing in it reporting no screen at all, which takes the arranging tab away at exactly
    /// the moment somebody is trying to set it up.
    fn navigator_distances(&self, room: RoomId) -> Vec<(BindingId, usize)> {
        let sink_device = self
            .room_video_sink(room)
            .and_then(|sink| self.project.binding(sink))
            .map(|display| display.device);
        let here = self
            .project
            .room(room)
            .map(|r| r.bindings.clone())
            .unwrap_or_default();
        self.project
            .devices
            .iter()
            .flat_map(|device| self.project.bindings_of(device.id))
            .filter(|binding| binding.proxy_type == "navigator")
            .filter_map(|binding| {
                // A screen built into the television it draws has no cable to solve and is as
                // close as anything gets — see `video_source_connected`, which makes the same
                // exception for the same reason.
                if sink_device.is_some_and(|sink| self.same_device_family(sink, binding.device)) {
                    return Some((binding.id, 0));
                }
                match path::route(self, binding.device, room, Signal::Video) {
                    Ok(plan) => Some((binding.id, plan.hops.len())),
                    Err(_) if here.contains(&binding.id) => Some((binding.id, usize::MAX)),
                    Err(_) => None,
                }
            })
            .collect()
    }

    /// Everything this room can be switched to, in the order somebody would be offered them.
    ///
    /// The screen in the room first, because the house's own is what a Juno remote is for, then
    /// the boxes — free ones before busy, in the room before down the hall. Which is the same
    /// order [`Self::room_players`] already sorts by, with the navigators put in front.
    pub fn room_inputs(&self, room: RoomId) -> Vec<RoomInput> {
        if self.room_video_sink(room).is_none() {
            return Vec::new();
        }
        let current = self.source_binding(room);
        let mut out: Vec<RoomInput> = Vec::new();

        let here = self
            .project
            .room(room)
            .map(|r| r.bindings.clone())
            .unwrap_or_default();
        for b in &here {
            let Some(binding) = self.project.binding(*b) else {
                continue;
            };
            if binding.proxy_type != "navigator" {
                continue;
            }
            // A placed panel with no channel back to it cannot be switched to and driven; it is
            // a thing on a wall that says where it is. Offering it would be offering a dead end.
            if !self.contract_of(*b).is_some_and(|c| c.supports("dpad")) {
                continue;
            }
            if !self.video_source_connected(room, *b) {
                continue;
            }
            out.push(RoomInput {
                binding: *b,
                device: binding.device,
                name: binding.name.clone(),
                kind: binding.proxy_type.clone(),
                here: true,
                busy: false,
                current: current == Some(*b),
                app: None,
            });
        }

        // Everything plugged in that Juno cannot talk to — a games console, a disc player, a
        // laptop on a lead. See `crate::builtin_drivers::input`.
        //
        // Offered on the same terms as everything else and no others: it has to be wired to this
        // room's display, which `video_source_connected` is. What it does *not* have to do is
        // answer for itself, which is the whole point — there is no protocol to prove reachable
        // and nothing to ask. Switching to one is the television's job and the pathfinder's, and
        // neither needs the source to cooperate.
        //
        // Not filtered on being in the room. A console on a matrix in the rack is a source for
        // every room the matrix can reach, exactly as a streamer there is.
        for b in &self.project.bindings {
            if b.proxy_type != "input" || !self.video_source_connected(room, b.id) {
                continue;
            }
            out.push(RoomInput {
                binding: b.id,
                device: b.device,
                name: b.name.clone(),
                kind: b.proxy_type.clone(),
                here: here.contains(&b.id),
                busy: false,
                current: current == Some(b.id),
                // What is on the end of the cable, so a screen draws a console rather than the
                // word "Input". The driver reports it on every bind — see its `kind_changed`.
                app: self
                    .state_of(b.id)
                    .and_then(|s| s.get("kind"))
                    .and_then(Value::as_str)
                    .map(str::to_string),
            });
        }

        for player in self
            .room_players(room)
            .into_iter()
            .filter(|player| self.video_source_connected(room, player.binding))
        {
            out.push(RoomInput {
                binding: player.binding,
                device: player.device,
                name: player.name,
                kind: "media_player".to_string(),
                here: player.here,
                busy: player.busy,
                current: current == Some(player.binding),
                app: player.app,
            });
        }
        // An installer's own call, not a wiring fact — see `Room::hidden_sources`.
        if let Some(hidden) = self.project.room(room).map(|r| &r.hidden_sources) {
            out.retain(|i| !hidden.contains(&i.binding));
        }
        out
    }

    /// Every source with a working, *drivable* path into this room — the sheet an installer
    /// reads to answer "why can't this room see the den's Apple TV," with the exact hops core
    /// would switch and the cable class each one leaves on.
    ///
    /// Deliberately not [`Self::room_inputs`] filtered down: that list is video-only, because it
    /// is what a remote offers to *watch*, and drops a source reached purely through a
    /// distributed audio matrix — a zone with no picture at all, which still belongs on this
    /// sheet. The three groups of candidate binding are the same ones `room_inputs` considers,
    /// kept separate here rather than shared because the two filter on different signals.
    ///
    /// `enabled` reflects `Room::hidden_sources`, but unlike `room_inputs` a hidden source is
    /// still returned — switched off — because this list *is* the control for that flag; hiding
    /// the row would remove the only way to find it again.
    pub fn room_source_paths(&self, room: RoomId) -> Vec<SourceRoute> {
        let Some(room_obj) = self.project.room(room) else {
            return Vec::new();
        };
        let hidden = room_obj.hidden_sources.clone();
        let here = room_obj.bindings.clone();

        let mut candidates: Vec<(BindingId, DeviceId, String, &'static str)> = Vec::new();
        for b in &here {
            let Some(binding) = self.project.binding(*b) else {
                continue;
            };
            if binding.proxy_type != "navigator" {
                continue;
            }
            if !self.contract_of(*b).is_some_and(|c| c.supports("dpad")) {
                continue;
            }
            candidates.push((*b, binding.device, binding.name.clone(), "navigator"));
        }
        for b in &self.project.bindings {
            if b.proxy_type == "input" {
                candidates.push((b.id, b.device, b.name.clone(), "input"));
            }
        }
        for player in self.room_players(room) {
            candidates.push((player.binding, player.device, player.name, "media_player"));
        }

        let mut out = Vec::new();
        for (binding, device, name, kind) in candidates {
            let plans = path::route_both(self, device, room);
            let resolved = |signal: &str| {
                plans
                    .get(signal)
                    .and_then(|r| r.as_ref().ok())
                    .filter(|p| p.resolved)
                    .map(|p| self.hop_details(&p.hops))
            };
            let video = resolved("video");
            let audio = resolved("audio");
            if video.is_none() && audio.is_none() {
                continue;
            }
            out.push(SourceRoute {
                binding,
                device,
                name,
                kind: kind.to_string(),
                enabled: !hidden.contains(&binding),
                video,
                audio,
            });
        }
        out
    }

    fn hop_details(&self, hops: &[path::Hop]) -> Vec<PathHop> {
        hops.iter()
            .map(|h| {
                let outgoing = h
                    .output
                    .and_then(|id| self.connections_of(h.device).iter().find(|c| c.id == id));
                PathHop {
                    device: h.name.clone(),
                    via: outgoing.map(|c| c.name.clone()),
                    class: outgoing.map(|c| c.class.clone()),
                }
            })
            .collect()
    }

    /// Show or hide one source from this room's own input list without touching a single cable
    /// — see `Room::hidden_sources`. `false` means the room does not exist.
    pub fn set_source_hidden(&mut self, room: RoomId, binding: BindingId, hidden: bool) -> bool {
        let Some(r) = self.project.rooms.iter_mut().find(|r| r.id == room) else {
            return false;
        };
        let has = r.hidden_sources.contains(&binding);
        if hidden && !has {
            r.hidden_sources.push(binding);
        } else if !hidden && has {
            r.hidden_sources.retain(|b| *b != binding);
        }
        true
    }

    /// Everything this room could play, shelf or no shelf.
    ///
    /// What [`Self::room_apps`] filters down. Separate because two other things want the
    /// unfiltered answer and would otherwise reimplement it: the assistant, when the shelf does
    /// not have what was asked for, and the picker somebody adds to a shelf from — which must
    /// not offer an app that would be dropped the moment it was chosen.
    pub fn room_playable(&self, room: RoomId) -> Vec<RoomApp> {
        let catalog = self.app_catalog();
        let mut out: Vec<RoomApp> = Vec::new();

        for player in self
            .room_players(room)
            .into_iter()
            .filter(|player| self.video_source_connected(room, player.binding))
        {
            if !self
                .contract_of(player.binding)
                .is_some_and(|c| c.supports("launch_app"))
            {
                continue;
            }
            let reported = self.playable_apps(player.binding);

            for (index, entry) in reported.iter().enumerate() {
                let spelling = entry.trim();
                if spelling.is_empty() {
                    continue;
                }
                match out.iter_mut().find(|a| catalog.same(&a.reported, spelling)) {
                    Some(app) => {
                        app.on.push(On {
                            player: player.binding,
                            index,
                        });
                        app.available |= !player.busy;
                    }
                    None => out.push(RoomApp {
                        name: catalog.canonical(spelling),
                        slug: catalog.find(spelling).map(|a| a.slug.clone()),
                        // Filled in below, once `on` is complete: the fallback is a picture off
                        // one of the boxes, and which box has one is not known until every player
                        // has been walked.
                        icon: String::new(),
                        // Kept so a second box's different spelling can be matched against this
                        // entry — `same` compares what devices said, and the canonical name is
                        // not always one of those spellings.
                        reported: spelling.to_string(),
                        on: vec![On {
                            player: player.binding,
                            index,
                        }],
                        available: !player.busy,
                    }),
                }
            }
        }

        for app in &mut out {
            app.icon = self.artwork_path(app);
        }
        out
    }

    /// Where to get one app's picture, as a path on this controller.
    ///
    /// Both halves in one query, because core is what decides between them and a client that had
    /// to try one and fall back to the other would need a round trip to find out. The catalog
    /// first — one tile per *service*, so a house's Netflix looks the same whichever box ends up
    /// playing it — and a box's own artwork second, which is all there is for a sideloaded player
    /// or a regional channel the catalog has never seen. See the `/artwork` route, which reads
    /// them in that order.
    ///
    /// A **path**, not a URL, and every caller has to resolve it against the controller it is
    /// talking to. That is not a detail: a screen is not always on core's origin — a Pi serves its
    /// own bundle from loopback and core is somewhere else entirely — and an artwork path pasted
    /// into an `<img src>` there asks the wrong host and draws nothing. Empty when there is no
    /// picture to be had, which is an HDMI input or a channel nobody has artwork for.
    fn artwork_path(&self, app: &RoomApp) -> String {
        let catalog = self.app_catalog();
        // The slug where the catalog knows this service, because it is short and stable; the name
        // otherwise, which is all an uncatalogued app has. Escaped either way — plenty of these
        // have a `+` in them and one is literally "Paramount+".
        let service = catalog.icon(&app.reported).is_some().then(|| {
            let key = app
                .slug
                .clone()
                .unwrap_or_else(|| catalog.canonical(&app.reported));
            format!(
                "app={}",
                form_urlencoded::byte_serialize(key.as_bytes()).collect::<String>()
            )
        });
        // The first box that has a picture for it. Any would do; the first is stable, which is
        // what stops a rail flickering between polls.
        let device = app.on.iter().find_map(|o| {
            let has = self
                .state_of(o.player)
                .and_then(|s| s.get("app_icons").cloned())
                .and_then(|icons| icons.as_array()?.get(o.index)?.as_str().map(str::to_string))
                .is_some_and(|url| !url.trim().is_empty());
            has.then(|| format!("binding={}&i={}", o.player, o.index))
        });

        match (service, device) {
            (None, None) => String::new(),
            (service, device) => format!(
                "/artwork?{}",
                [service, device]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join("&")
            ),
        }
    }

    /// What one box says it has installed, in its own spelling and its own order.
    ///
    /// Its own spelling on purpose. This is the list a person is shown when they open that box's
    /// apps, beside that box's own artwork, and both have to be indexed by position in the list
    /// the device gave us — so canonicalising here would rename tiles away from the pictures
    /// beside them. The catalog's spelling is what [`Self::room_apps`] is for.
    ///
    /// Empty for a box that cannot list what it has, which is not the same as a box with nothing.
    pub fn reported_apps(&self, player: BindingId) -> Vec<String> {
        self.state_of(player)
            .and_then(|s| s.get("apps"))
            .and_then(Value::as_array)
            .map(|apps| {
                apps.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// What one box can be asked to open — reported if it will say, its platform's otherwise.
    ///
    /// The answer to "which channels can I offer here", and the one everything that offers a
    /// channel should be asking: [`Self::room_playable`], the `launch_app` parameter the
    /// assistant and the configurator are handed, and any screen drawing a rail for one box.
    ///
    /// A set that *can* launch an app and has no local way to say which it has is the whole
    /// reason for the second half. A VIZIO is the case — SmartCast takes `/app/launch` all day
    /// and its app list lives in VIZIO's cloud — so left to the device, every surface in Juno
    /// drew an empty channel list beside a television full of apps.
    ///
    /// Deliberately weaker than a reported list and deliberately second to it. This says "a set
    /// like this can run these", not "this box has these": an app it does not have will fail at
    /// the television, which is the honest place for it to fail, and any box that answers for
    /// itself is believed instead, every time.
    ///
    /// Not the same question as [`Self::reported_apps`], and the difference is load-bearing. That
    /// one is what this box *said*, and it is what indexes `app_icons` — so it is what a per-box
    /// browser lists, and what `app_count` counts. A VIZIO reports nothing, has no artwork of its
    /// own, and is rightly not offered a "everything on this box" screen; this must not be what
    /// decides that.
    pub fn playable_apps(&self, player: BindingId) -> Vec<String> {
        let reported = self.reported_apps(player);
        if !reported.is_empty() {
            return reported;
        }
        let Some(platform) = self
            .project
            .binding(player)
            .map(|b| b.device)
            .and_then(|d| self.manifest_of(d))
            .and_then(|m| m.driver.app_platform.clone())
        else {
            return reported;
        };
        self.app_catalog()
            .on_platform(&platform)
            .map(|a| a.name.clone())
            .collect()
    }

    /// What this room's shelf says it offers, in shelf order, each service once.
    ///
    /// `None` where the room has no shelf at all, which is not the same as an empty one: no shelf
    /// means nobody has curated this room and it falls back to everything its players can do; an
    /// empty shelf is somebody having taken everything off it.
    ///
    /// See [`crate::house::project::Room::shelf`] for why this lives on the room.
    pub fn shelved_apps(&self, room: RoomId) -> Option<Vec<String>> {
        self.project.room(room).and_then(|r| r.shelf.clone())
    }

    /// Put an app on — or take it off — the shelves of several rooms at once.
    ///
    /// The gesture the shelf model would otherwise be missing. Per-room is right for what a room
    /// *shows*: the den watches something the kitchen never does, and a house that could only
    /// have one menu would have the wrong one everywhere. But almost every edit starts life
    /// house-wide — a new subscription belongs in every room that has a screen — and doing that
    /// one room at a time is the kind of chore that ends with three rooms out of date.
    ///
    /// So: add everywhere, then go and take it off the two rooms that should not have it. That is
    /// this, twice, and there is deliberately no inheritance behind it — no "this room overrides
    /// the house", nothing to explain when a room stops matching, and what a room offers is only
    /// ever what is written on its own shelf.
    ///
    /// Adding to a room with no shelf **starts** one, because otherwise "add Netflix everywhere"
    /// would silently skip exactly the rooms nobody has curated yet. Removing never starts one: a
    /// room with no shelf is not offering the app *from* a shelf, and giving it an empty one
    /// would turn its whole rail off as a side effect of tidying somewhere else.
    ///
    /// Returns the rooms it actually changed, so a caller can say what happened rather than
    /// claiming the house was edited when nothing moved.
    pub fn shelve(&mut self, app: &str, rooms: &[RoomId], add: bool) -> Vec<String> {
        // The catalog's spelling, so a shelf reads the same however it was asked for and two
        // spellings of one service cannot both end up on it.
        let wanted = self.app_catalog().canonical(app);
        let mut changed = Vec::new();

        for &room in rooms {
            let Some(current) = self.project.room(room).map(|r| r.shelf.clone()) else {
                continue;
            };
            let next = match current {
                None if add => vec![wanted.clone()],
                None => continue,
                Some(list) => {
                    let mut next: Vec<String> = list
                        .iter()
                        .filter(|have| !self.app_catalog().same(have, &wanted))
                        .cloned()
                        .collect();
                    // Appended rather than inserted: a shelf is in the order somebody built it,
                    // and the newest subscription is not automatically the one they reach for.
                    if add {
                        next.push(wanted.clone());
                    }
                    if next == list {
                        continue;
                    }
                    next
                }
            };
            if let Some(r) = self.project.rooms.iter_mut().find(|r| r.id == room) {
                r.shelf = Some(next);
                changed.push(r.title.clone());
            }
        }
        changed
    }

    /// Put something on in a room without knowing — or caring — which box plays it.
    ///
    /// "Netflix in the bedroom" is a room-level thought, and making it a room-level command
    /// is the difference between one call and a look-up followed by a device name. The
    /// assistant reaches for this shape on its own; the surface may as well have it.
    ///
    /// `content_id` carries it further: "play Severance in the den" is the same one call, with
    /// the title resolved to whatever the service calls it.
    ///
    /// Which box it lands on is [`Self::room_players`]'s pool, scored below. On a rack of four
    /// Apple TVs that means the second person to ask for something gets a different one, instead
    /// of both of them fighting over whichever was listed first — and a player that is not
    /// already feeding this room is routed to it before it is asked to play anything.
    fn launch_app(&mut self, room: RoomId, args: &Args) -> Result<Outcome, String> {
        let app = args
            .get("app")
            .and_then(Value::as_str)
            .ok_or("launch_app needs an app")?
            .to_string();
        let content_id = args
            .get("content_id")
            .and_then(Value::as_str)
            .map(str::to_string);
        let content_kind = args
            .get("content_kind")
            .and_then(Value::as_str)
            .map(str::to_string);

        let candidates: Vec<PoolPlayer> = self
            .room_players(room)
            .into_iter()
            .filter(|p| {
                self.contract_of(p.binding)
                    .is_some_and(|c| c.supports("launch_app"))
            })
            .collect();

        // What makes one player in the pool better than another, most important first. Every
        // term is a correctness rule rather than a preference:
        //
        // - **Free.** Stealing the box another room is watching is the failure pooling exists to
        //   prevent, and it is the one a person notices immediately — from another room.
        // - **Has the app.** A box that never reported this app will refuse, or open something
        //   else. A box that reported nothing at all is not penalised: plenty of players cannot
        //   list what they have, and treating silence as "does not have it" would rule out every
        //   one of them.
        // - **Can deep link**, when a title was asked for. Landing a `content_id` on a box that
        //   ignores it opens the app's home screen and reports success — which reads as working
        //   right up until somebody looks at the television.
        // - **In the room.** A box already wired to this screen needs no matrix switched, so it
        //   is both faster and less to go wrong. Last, because a free box down the hall beats
        //   interrupting the one in here.
        let catalog_has = |me: &Self, p: &PoolPlayer| {
            let listed = me
                .state_of(p.binding)
                .and_then(|s| s.get("apps"))
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if listed.is_empty() {
                return true;
            }
            listed
                .iter()
                .filter_map(|v| v.as_str())
                .any(|s| me.app_catalog().same(s, &app))
        };
        let deep = |me: &Self, p: &PoolPlayer| {
            content_id.is_none()
                || me
                    .contract_of(p.binding)
                    .is_some_and(|c| c.cap("has_deep_link").as_bool() == Some(true))
        };

        let mut best: Option<&PoolPlayer> = None;
        let mut best_score = None;
        for p in &candidates {
            let score = (!p.busy, catalog_has(self, p), deep(self, p), p.here);
            if best_score.is_none_or(|b| score > b) {
                best_score = Some(score);
                best = Some(p);
            }
        }

        let Some(chosen) = best.cloned() else {
            // A dead end that names the way out. The assistant asked the wrong room — usually
            // the room the conversation was about rather than the room with the television in
            // it — and this is what lets it fix that in one more call instead of giving up
            // mid-sentence.
            let elsewhere: Vec<String> = self
                .project
                .rooms
                .iter()
                .map(|r| r.id)
                .filter(|r| *r != room && !self.room_players(*r).is_empty())
                .filter_map(|r| self.project.room(r).map(|r| r.title.clone()))
                .collect();
            return Err(if elsewhere.is_empty() {
                "nothing in this house can play that".to_string()
            } else {
                format!(
                    "nothing in this room can play that. Rooms that can: {}",
                    elsewhere.join(", ")
                )
            });
        };

        let mut outcome = Outcome::default();

        // Every player in the pool is already in use. Still played, because the person asking is
        // standing in this room and it is their house — but said out loud, because the thing that
        // just happened is visible in another room and this is the only warning anybody gets.
        if chosen.busy {
            outcome.problems.push(format!(
                "{} was playing somewhere else — every player is in use",
                chosen.name
            ));
        }

        // A box in the rack is no use to this room until the signal gets here. Doing this first
        // and separately, rather than letting the launch imply it, is what makes the failure
        // legible: a matrix that refused is a different problem from an app that would not open.
        if let Some(signal) = chosen.signal
            && self.room_state(room).get(match signal {
                Signal::Video => "video_source",
                Signal::Audio => "audio_source",
            }) != Some(&json!(chosen.binding))
        {
            let mut route = Args::new();
            route.insert("source".into(), json!(chosen.binding));
            let routed = self.select_source(room, &route, signal)?;
            outcome.steps.extend(routed.steps);
            outcome.events.extend(routed.events);
            outcome.problems.extend(routed.problems);
            outcome.volume = routed.volume.or(outcome.volume);
        }

        let target = chosen.binding;
        let name = chosen.name.clone();
        let mut call = Args::new();
        call.insert("app".into(), Value::from(app.clone()));
        if let Some(id) = &content_id {
            call.insert("content_id".into(), Value::from(id.clone()));
        }
        if let Some(kind) = &content_kind {
            call.insert("content_kind".into(), Value::from(kind.clone()));
        }

        // The step reads as what was asked for, not as what was sent: "Netflix" when it was the
        // app, "Netflix (a title)" when a content id came too. Naming the id itself would put a
        // service's internal guid in front of somebody, which tells them nothing.
        let what = if content_id.is_some() {
            format!("{app} (a title)")
        } else {
            app.clone()
        };

        match self.command(target, "launch_app", &call) {
            Ok(events) => {
                outcome.steps.push(format!("{name}: {what}"));
                outcome.events.extend(events);
                Ok(outcome)
            }
            Err(e) => Err(e.to_string()),
        }
    }

    /// Every light in a room, together. Plain On preserves a dimmer's remembered level; an
    /// explicit percentage sets one; Off is dark.
    ///
    /// A room's lights are a thing people speak about as one — "light the kitchen", "lights
    /// out downstairs" — and without this the assistant has to learn the room's device names
    /// first and then issue one call per lamp, which is two round trips to do what the room
    /// already knows. It is also the difference between lighting a room and lighting
    /// whichever lamp happened to be listed first.
    fn lights(&mut self, room: RoomId, setting: LightSetting) -> Outcome {
        let mut outcome = Outcome::default();
        let bindings = self.room_light_roots(room);

        for b in bindings {
            let Some(binding) = self.project.binding(b) else {
                continue;
            };
            if !matches!(binding.proxy_type.as_str(), "light" | "switch") {
                continue;
            }
            let name = binding.name.clone();
            let dims = self.contract_of(b).is_some_and(|c| c.supports("set_level"));

            let (command, args, said) = match setting {
                LightSetting::Off => ("off", Args::new(), "off".to_string()),
                LightSetting::On => ("on", Args::new(), "on".to_string()),
                // A switch has no level, and asking one for 30% is a refusal rather than a
                // light coming on. On is the honest approximation.
                LightSetting::Level(pct) if dims => (
                    "set_level",
                    [("level".to_string(), Value::from(pct))]
                        .into_iter()
                        .collect(),
                    format!("{pct}%"),
                ),
                LightSetting::Level(_) => ("on", Args::new(), "on".to_string()),
            };

            match self.command(b, command, &args) {
                Ok(events) => {
                    outcome.steps.push(format!("{name}: {said}"));
                    outcome.events.extend(events);
                }
                Err(e) => outcome.problems.push(e.to_string()),
            }
        }
        outcome
    }

    /// Volume goes to whichever device the last route decided owns it.
    fn volume(&mut self, room: RoomId, command: &str, args: &Args) -> Result<Outcome, String> {
        let owner = self
            .room_state(room)
            .get("volume_owner")
            .and_then(Value::as_u64)
            .map(|v| v as BindingId)
            .or_else(|| self.project.room(room).and_then(|r| r.audio_sink))
            .ok_or("nothing in this room owns the volume — select a source first")?;

        let contract = self
            .contract_of(owner)
            .ok_or("the room's volume device is not loaded")?;

        // Translate the room's vocabulary into whatever this device actually supports.
        let (cmd, mut out_args) = match command {
            "set_volume" => {
                let level = args.get("level").cloned().unwrap_or(json!(30));
                if contract.supports("set_volume") {
                    let mut a = Args::new();
                    a.insert("level".into(), level);
                    ("set_volume", a)
                } else {
                    return Err("this room's volume device cannot be set to a level".into());
                }
            }
            "set_mute" => {
                if contract.supports("set_mute") {
                    let mut a = Args::new();
                    a.insert(
                        "mute".into(),
                        args.get("mute").cloned().unwrap_or(json!(true)),
                    );
                    ("set_mute", a)
                } else {
                    ("mute_toggle", Args::new())
                }
            }
            other => (other, Args::new()),
        };
        if cmd == "volume_up" || cmd == "volume_down" {
            out_args = Args::new();
        }

        let events = self
            .command(owner, cmd, &out_args)
            .map_err(|e| e.to_string())?;

        if command == "set_volume"
            && let Some(level) = args.get("level")
        {
            self.set_room_state(room, "volume", level.clone());
        }

        let name = self
            .project
            .binding(owner)
            .map(|b| b.name.clone())
            .unwrap_or_default();
        Ok(Outcome {
            steps: vec![format!("{name}: {cmd}")],
            events,
            volume: Some(owner),
            ..Outcome::default()
        })
    }
}

/// How much of a way through a wall each kind of opening is.
///
/// Not [`crate::floorplan::OpeningKind::is_open`], which asks whether sight and sound pass with
/// nobody touching the thing — true of an archway, false of a door and a window alike. That is
/// the right question for an open plan and the wrong one for "which of these two openings should
/// name the wall": a door is how you get to the next room and a window is not, so they cannot
/// tie. `api::ai::between` gives them different words for the same reason.
fn openness(kind: crate::floorplan::OpeningKind) -> u8 {
    use crate::floorplan::OpeningKind::*;
    match kind {
        Archway | HalfWall => 2,
        Door => 1,
        Window => 0,
    }
}
