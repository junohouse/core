//! Playing something in rooms — one room, or four of them together.
//!
//! # What this is, and what it is not
//!
//! It is a **coordinator**, not a media server and not a player. It knows which rooms are playing
//! what and maps those rooms onto project outputs. Music Assistant owns providers, queues and
//! synchronized playback; endpoint renderers receive audio directly from it. Every byte of audio
//! bypasses core — the same rule that keeps a microphone stream out of this process.
//!
//! It also does not own a library. Music Assistant resolves provider media; core only carries a
//! URI plus optional display metadata across the service contract.
//!
//! # Why this is not `listen`
//!
//! A room's [`listen`](super::room) is the **signal graph**: a Roku that is physically cabled to a
//! receiver that is cabled to the speakers, and the pathfinder's job is to power that chain on and
//! switch each box to the right input. Nothing is fetched and nothing is a URL; the audio is on a
//! wire that somebody ran.
//!
//! This is the other kind of house. An output is on the network, it fetches what it is told to,
//! and there is no chain to switch — which is why four of them can play the same thing and a
//! matrix cannot be in four places at once. The two coexist in one house and in one room, and
//! keeping them apart is what stops either becoming a special case of the other.
//!
//! # Rooms, not zones
//!
//! There is no zone object. A session is a set of **rooms**, and a room resolves to whatever
//! outputs are in it — which is already how everything else here addresses the house, and which
//! means a room that gains a second speaker gains it in every session it is part of without
//! anybody re-drawing a group. "Kitchen and living room" is a fact a person says; "zone 3" is a
//! fact a system made up.
//!
//! A room is in at most one session. Two things playing in one room is not a feature anybody
//! asked for, and modelling it would mean deciding which one the volume control means.

use super::project::{BindingId, RoomId};
use crate::driver::Args;
use crate::runtime::{Event, Runtime};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

pub type SessionId = u32;

/// How far ahead outputs are told to start.
///
/// Long enough for the slowest of them to have resolved a hostname, opened a connection and
/// buffered a little; short enough that pressing play does not feel broken. A second and a half is
/// what a Pi on wifi needs for an HTTP stream, measured against nothing — it is a guess, and the
/// symptom of it being too short is one room starting late rather than anything breaking.
///
/// ponytail: one number for every output. A house with a wired Pi and a speaker on a marginal
/// wifi link wants two, and the way to get there is for outputs to say how much lead they need
/// rather than for this to grow a table of them.
const LEAD_MS: i64 = 1_500;

/// Something to play. Whatever produced it — a media server, a radio station's directory, a person
/// pasting a URL — has already done the resolving.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub artist: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub artwork: String,
}

/// One thing playing, in one or more rooms.
#[derive(Debug, Clone, Serialize)]
pub struct Session {
    pub id: SessionId,
    pub source: Source,
    /// In the order they joined. The first is the one somebody started it in, which is the only
    /// thing that makes one room in a session different from another — it is what a screen names
    /// the session after.
    pub rooms: Vec<RoomId>,
    /// When everybody was told to begin, as unix milliseconds. Kept so a room joining later can
    /// be told what it is joining rather than being started from the top.
    pub at_ms: i64,
    pub paused: bool,
    /// The service that owns this queue. `None` is the legacy direct-URL path.
    #[serde(skip)]
    pub service: Option<BindingId>,
    /// Private player ids by room. They address synchronized project outputs inside the service;
    /// they are not project devices and never leave this coordination layer.
    #[serde(skip)]
    pub outputs: BTreeMap<RoomId, Vec<String>>,
}

/// What actually happened, because starting music in four rooms can half-work.
///
/// A room with nothing in it that can play, or an output that has not said where it is reachable,
/// is a problem worth naming rather than a silent absence — "I asked for the kitchen and the
/// kitchen is quiet" is otherwise indistinguishable from a broken speaker.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Started {
    pub session: SessionId,
    pub rooms: Vec<RoomId>,
    pub problems: Vec<String>,
    #[serde(skip)]
    pub events: Vec<Event>,
}

impl Runtime {
    /// Every output in a room that can be given media and has said where to send it.
    ///
    /// The same two filters [`Runtime::voice_output`](super::room) applies, and for the same
    /// reasons: an output that cannot play media is not one, and an output that has not reported
    /// an address is one whose driver has not bound yet — sending to it is a failed request rather
    /// than a quiet fall back.
    pub fn media_outputs_in(&self, room: RoomId) -> Vec<BindingId> {
        let Some(here) = self.project.room(room) else {
            return Vec::new();
        };
        here.bindings
            .iter()
            .copied()
            .filter(|b| {
                self.project.binding(*b).map(|x| x.proxy_type.as_str()) == Some("media_output")
                    && self
                        .contract_of(*b)
                        .is_some_and(|c| c.cap("has_media").as_bool() == Some(true))
                    && self
                        .state_of(*b)
                        .and_then(|s| s.get("endpoint"))
                        .and_then(Value::as_str)
                        .is_some_and(|at| !at.is_empty())
            })
            .collect()
    }

    pub fn media_sessions(&self) -> Vec<&Session> {
        self.media.values().collect()
    }

    /// The session a room is currently part of, if any.
    pub fn media_session_of(&self, room: RoomId) -> Option<&Session> {
        self.media.values().find(|s| s.rooms.contains(&room))
    }

    /// Reconcile Music Assistant with the project's media outputs.
    ///
    /// Music Assistant owns providers, queues and playback, but it does not own Juno's project.
    /// Every tick derives the complete desired route set from placed `media_output` bindings and
    /// sends that set in both directions: each endpoint learns which Sendspin server/id to use,
    /// and the service learns which private Sendspin ids correspond to allowed project outputs.
    /// No Music Assistant player is imported as a Juno device.
    ///
    /// Full desired state makes room moves, renames, disabled navigator media, reconnects and
    /// controller replacement the same operation. `last_services` prevents the housekeeping tick
    /// from turning that into network traffic when nothing changed.
    pub fn publish_services(&mut self) {
        self.drop_rooms_taken_over();
        let service = self.music_assistant_service();
        let service_endpoint = service.and_then(|binding| self.music_assistant_endpoint(binding));
        let routes = service_endpoint
            .as_ref()
            .map(|_| self.music_assistant_routes())
            .unwrap_or_default();
        let route_by_binding: BTreeMap<BindingId, &Value> = routes
            .iter()
            .filter_map(|route| Some((u32::try_from(route.get("binding")?.as_u64()?).ok()?, route)))
            .collect();

        let output_bindings: Vec<BindingId> = self
            .project
            .bindings
            .iter()
            .filter(|binding| binding.proxy_type == "media_output")
            .map(|binding| binding.id)
            .collect();
        for binding in output_bindings {
            let route = route_by_binding.get(&binding).copied();
            let name = route
                .and_then(|route| route.get("name"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let configuration = match (&service_endpoint, route) {
                (Some((address, port)), Some(route)) => json!({
                    "music_assistant": {
                        "server": format!("{address}:{port}"),
                        "player_id": route.get("player_id").cloned().unwrap_or(Value::Null),
                    }
                })
                .to_string(),
                _ => String::new(),
            };
            let services = if route.is_some() {
                "music_assistant"
            } else {
                ""
            };
            let now = (services.to_string(), name.clone(), configuration.clone());
            let device = self.project.binding(binding).map(|b| b.device);
            // An output that is not answering has not been configured, whatever was sent to it.
            //
            // `command` below succeeds when the *request is queued*; whether the box took it is
            // known later, on the transport, and by then this has already recorded it as done.
            // So a screen adopted before its endpoint is up -- a Pi still booting, an installer
            // who added the device first -- was told once, into a refused connection, and never
            // again: the route set only changes when somebody edits the project. The symptom is
            // a media output that is in the project, looks right, and is silent for ever.
            //
            // Forgetting it while it is unreachable is what makes coming back repair itself,
            // which is what the comment on the error arm below has always claimed happens.
            if device.is_some_and(|d| self.is_unreachable(d)) {
                self.last_services.remove(&binding);
            } else if self.last_services.get(&binding) == Some(&now) {
                continue;
            }
            let mut args = Args::new();
            args.insert("services".into(), json!(services));
            args.insert("name".into(), json!(name));
            args.insert("configuration".into(), json!(configuration));
            match self.command(binding, "set_services", &args) {
                Ok(_) => {
                    self.last_services.insert(binding, now);
                }
                // Left out of `last_services` on purpose, so the next tick tries again. An output
                // that was unreachable for a moment must not be left hosting nothing until
                // somebody edits something.
                Err(e) => self.record_log(
                    self.project.binding(binding).map(|b| b.device),
                    "warn",
                    format!("could not configure media service: {e}"),
                ),
            }
        }

        // A service whose adapter is not running cannot hear any of this, and a command dropped
        // on the way to one still reports success — so recording it as sent would mean the house
        // never says it again. The output set only changes when somebody edits the project, and
        // neither a controller that has just started nor an adapter that has just crashed has
        // been edited: the outputs would stay unknown until the next time one was added or
        // renamed, which could be never.
        //
        // So while it is down, forget what it was last told. Everything is said again the moment
        // it comes back, which is also what a restarted adapter needs — it comes back knowing
        // nothing at all.
        if let Some(service) = service
            && !self.service_is_reachable(service)
        {
            self.last_services.remove(&service);
        }
        if let Some(service) = service.filter(|s| self.service_is_reachable(*s)) {
            let serialized = Value::Array(routes.clone()).to_string();
            let now = ("sync_outputs".into(), serialized.clone(), String::new());
            if self.last_services.get(&service) != Some(&now) {
                let mut args = Args::new();
                args.insert("outputs".into(), json!(serialized));
                match self.command(service, "sync_outputs", &args) {
                    Ok(_) => {
                        self.last_services.insert(service, now);
                    }
                    Err(error) => self.record_log(
                        self.project.binding(service).map(|binding| binding.device),
                        "warn",
                        format!("could not synchronize Music Assistant outputs: {error}"),
                    ),
                }
            }
            self.publish_now_playing(service, &routes);
        }
    }

    /// Put what the service says each output is playing onto that output's own binding.
    ///
    /// # Why the controller owns this and the box does not
    ///
    /// The endpoint has the audio and could read the title off the same socket — the protocol
    /// carries it. It deliberately does not, and this is the other half of that decision.
    ///
    /// A room's screen has to draw what is playing whether or not the media server is reachable
    /// from it, whether or not it holds a credential for it, and whether or not it is the box
    /// with the speaker in it. Every screen in the house asks the controller for the house, so
    /// the answer belongs where the rest of the house is. Two sources for one fact is worse than
    /// either of them alone: the queue moves on and they disagree, and nothing says which is
    /// right.
    ///
    /// The artwork follows the same rule and for a stronger reason — see `artwork_url` in the
    /// API, which serves it through the controller so that a screen never fetches from anything
    /// but the house.
    ///
    /// `force_state` rather than a notification: the service is not the output's driver, and
    /// making it one would mean a Music Assistant driver that can write to any binding it likes.
    fn publish_now_playing(&mut self, service: BindingId, routes: &[Value]) {
        let reported = self
            .state_of(service)
            .and_then(|state| state.get("outputs"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_default();
        let reported: Vec<Value> = serde_json::from_str(&reported).unwrap_or_default();

        for route in routes {
            let Some(binding) = route
                .get("binding")
                .and_then(Value::as_u64)
                .and_then(|b| u32::try_from(b).ok())
            else {
                continue;
            };
            let player = route.get("player_id").and_then(Value::as_str).unwrap_or("");
            let now = reported.iter().find(|entry| {
                entry.get("player_id").and_then(Value::as_str) == Some(player)
            });

            // Absent means the service has not said anything about this output yet, which is a
            // different thing from it having gone quiet — so the last answer stands rather than
            // being cleared on every tick before the first report arrives.
            let Some(now) = now else { continue };
            let text = |key: &str| {
                Value::String(
                    now.get(key)
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                )
            };
            let count = |key: &str| Value::from(now.get(key).and_then(Value::as_u64).unwrap_or(0));
            let playing = now
                .get("playing")
                .and_then(Value::as_bool)
                .unwrap_or(false);

            // `source` is what tells a screen whether it may offer a pause button at all, and it
            // is empty exactly when nothing is playing.
            self.force_state(binding, "source", match playing {
                true => Value::String("music_assistant".into()),
                false => Value::String(String::new()),
            });
            for key in ["url", "title", "artist", "artwork"] {
                self.force_state(binding, key, text(key));
            }
            for key in ["duration", "position"] {
                self.force_state(binding, key, count(key));
            }
        }
    }

    /// Whether the driver behind a service is in a position to be told anything.
    ///
    /// Only adapters can fail this. Everything else is answered through core's own transports,
    /// where an unreachable device is a failed call rather than a frame written into a pipe
    /// nobody is holding.
    fn service_is_reachable(&self, service: BindingId) -> bool {
        let Some(driver_id) = self
            .project
            .binding(service)
            .and_then(|binding| self.project.device(binding.device))
            .map(|device| device.driver_id.clone())
        else {
            return false;
        };
        let is_adapter = self
            .drivers
            .get(&driver_id)
            .is_some_and(|loaded| loaded.manifest.adapter.is_some());
        !is_adapter || self.adapters.get(&driver_id).is_some()
    }

    fn music_assistant_service(&self) -> Option<BindingId> {
        self.project.devices.iter().find_map(|device| {
            (device.driver_id == "music_assistant.server")
                .then(|| {
                    self.project
                        .bindings_of(device.id)
                        .find(|binding| binding.proxy_type == "media_service")
                        .map(|binding| binding.id)
                })
                .flatten()
        })
    }

    fn music_assistant_endpoint(&self, service: BindingId) -> Option<(String, u16)> {
        let binding = self.project.binding(service)?;
        let properties = self.project.resolved_properties(binding.device);
        let address = properties
            .get("Address")
            .and_then(Value::as_str)
            .and_then(media_service_host)
            // Blank means this controller runs the service itself, in the container its driver
            // declares. The endpoints being configured are elsewhere in the house, so loopback is
            // the one answer that cannot work: what they need is the address this controller is
            // reachable at.
            .or_else(|| crate::discovery::probe::local_v4().map(|ip| ip.to_string()))?;
        let port = properties
            .get("Sendspin Port")
            .and_then(Value::as_u64)
            .and_then(|port| u16::try_from(port).ok())
            .filter(|port| *port != 0)
            .unwrap_or(8927);
        Some((address, port))
    }

    fn output_supports_service(&self, binding: BindingId, wanted: &str) -> bool {
        let services = self
            .contract_of(binding)
            .and_then(|contract| contract.cap("services").as_str().map(str::to_string))
            .unwrap_or_default();
        // Packages written before the service capability existed were direct-URL outputs.
        // Keep those working, but an explicit service list is authoritative.
        if services.trim().is_empty() {
            return wanted.eq_ignore_ascii_case("url");
        }
        services
            .split(',')
            .any(|service| service.trim().eq_ignore_ascii_case(wanted))
    }

    fn output_supports_music_assistant(&self, binding: BindingId) -> bool {
        self.output_supports_service(binding, "music_assistant")
    }

    fn music_assistant_player_id(&self, binding: BindingId) -> Option<String> {
        let binding = self.project.binding(binding)?;
        Some(format!("juno-output-{}-{}", binding.device, binding.local))
    }

    fn music_assistant_routes(&self) -> Vec<Value> {
        self.project
            .bindings
            .iter()
            .filter(|binding| binding.proxy_type == "media_output")
            .filter(|binding| {
                self.contract_of(binding.id)
                    .is_some_and(|contract| contract.cap("has_media").as_bool() == Some(true))
            })
            .filter(|binding| self.output_supports_music_assistant(binding.id))
            .filter(|binding| {
                self.state_of(binding.id)
                    .and_then(|state| state.get("endpoint"))
                    .and_then(Value::as_str)
                    .is_some_and(|endpoint| !endpoint.is_empty())
            })
            .filter_map(|binding| {
                let room = self.project.room_of(binding.id)?;
                let room_name = self.project.room(room)?.title.clone();
                Some(json!({
                    "player_id": self.music_assistant_player_id(binding.id)?,
                    "binding": binding.id,
                    "device": binding.device,
                    "name": room_name,
                    "room": room_name,
                }))
            })
            .collect()
    }

    /// Drop a room from its session when somebody's phone has taken the speakers.
    ///
    /// A pushed service does not ask. Somebody picks the kitchen in the Spotify app while the
    /// house is playing something there, and the box gives Spotify the stream — see `claim` in
    /// `juno-audio`. Core would otherwise go on listing a session that is not audible, and
    /// pausing it would pause an mpv that stopped playing ten minutes ago.
    ///
    /// Only on a *named* other source. Empty is what an output reports between tracks and while
    /// paused, and evicting on that would take a room out of its own session every time somebody
    /// pressed pause.
    fn drop_rooms_taken_over(&mut self) {
        let taken: Vec<RoomId> = self
            .media
            .values()
            .flat_map(|s| s.rooms.clone())
            .filter(|room| {
                self.media_outputs_in(*room).iter().any(|b| {
                    self.state_of(*b)
                        .and_then(|s| s.get("source"))
                        .and_then(Value::as_str)
                        .is_some_and(|source| !source.is_empty() && source != "url")
                })
            })
            .collect();
        for room in taken {
            // Not `media_leave`: that would stop the output, and what is playing there is
            // somebody's phone. Only the house's claim on the room is given up.
            let Some(session) = self.media_session_of(room).map(|s| s.id) else {
                continue;
            };
            if let Some(s) = self.media.get_mut(&session) {
                s.rooms.retain(|r| *r != room);
                if s.rooms.is_empty() {
                    self.media.remove(&session);
                }
            }
            self.bump_revision();
        }
    }

    /// Play something in these rooms, together.
    ///
    /// Any room already listening to something else is taken out of that first. Stealing is right
    /// here and wrong in the pathfinder, and the difference is who asked: a matrix input is a
    /// scarce thing two rooms are competing for, and this is somebody standing in a room saying
    /// play this in here. Refusing them because the room is busy would be refusing them the thing
    /// they just asked for.
    pub fn media_play(&mut self, rooms: &[RoomId], source: Source) -> Result<Started, String> {
        if source.url.trim().is_empty() {
            return Err("nothing to play: url is empty".into());
        }
        if rooms.is_empty() {
            return Err("nowhere to play it: no rooms".into());
        }

        let mut out = Started::default();
        let service = self.music_assistant_service();
        if let Some(service) = service
            && self
                .state_of(service)
                .and_then(|state| state.get("online"))
                .and_then(Value::as_bool)
                != Some(true)
        {
            return Err("Music Assistant is configured but not connected".into());
        }
        // Which rooms can actually do it. Worked out before anything is torn down, so a request
        // naming one good room and one empty one does not stop the good room's music to find out.
        let mut targets: Vec<(RoomId, Vec<BindingId>)> = Vec::new();
        for room in rooms {
            let name = self
                .project
                .room(*room)
                .map(|r| r.title.clone())
                .unwrap_or_else(|| format!("room {room}"));
            let outputs: Vec<BindingId> = self
                .media_outputs_in(*room)
                .into_iter()
                .filter(|binding| {
                    if service.is_some() {
                        self.output_supports_music_assistant(*binding)
                    } else {
                        self.output_supports_service(*binding, "url")
                    }
                })
                .collect();
            match outputs {
                outputs if outputs.is_empty() => out
                    .problems
                    .push(format!("{name} has nowhere to play media")),
                outputs => targets.push((*room, outputs)),
            }
        }
        if targets.is_empty() {
            return Err(out.problems.join("; "));
        }

        for (room, _) in &targets {
            self.media_leave(*room);
        }

        let at_ms = now_ms() + LEAD_MS;
        self.next_media_session += 1;
        let session_outputs: BTreeMap<RoomId, Vec<String>> = if service.is_some() {
            targets
                .iter()
                .map(|(room, outputs)| {
                    (
                        *room,
                        outputs
                            .iter()
                            .filter_map(|binding| self.music_assistant_player_id(*binding))
                            .collect(),
                    )
                })
                .collect()
        } else {
            BTreeMap::new()
        };
        let session = Session {
            id: self.next_media_session,
            source,
            rooms: targets.iter().map(|(room, _)| *room).collect(),
            at_ms,
            paused: false,
            service,
            outputs: session_outputs,
        };

        if let Some(service) = service {
            let mut args = play_args(&session.source, at_ms);
            let players: Vec<&String> = session.outputs.values().flatten().collect();
            args.insert("outputs".into(), json!(json!(players).to_string()));
            match self.command(service, "play", &args) {
                Ok(events) => out.events.extend(events),
                Err(error) => out.problems.push(error.to_string()),
            }
        } else {
            let args = play_args(&session.source, at_ms);
            for (room, outputs) in &targets {
                for binding in outputs {
                    match self.command(*binding, "play", &args) {
                        Ok(events) => out.events.extend(events),
                        Err(e) => out.problems.push(format!("{room}: {e}")),
                    }
                }
            }
        }

        out.session = session.id;
        out.rooms = session.rooms.clone();
        self.media.insert(session.id, session);
        self.bump_revision();
        Ok(out)
    }

    /// Add a room to something already playing.
    ///
    /// It is started **now** rather than at the session's original instant, which has long passed.
    /// A room joining an album four minutes in will be four minutes behind the others until the
    /// track changes, and that is a real limitation rather than an oversight: catching up means
    /// telling the output where in the stream to begin, which needs a `seek` the contract does not
    /// have and a source that supports one. Live streams — radio, an announcement — join in sync,
    /// because there is only one place in them to be.
    ///
    /// ponytail: no mid-track catch-up. Add `position` to `play` once something being played is
    /// seekable.
    pub fn media_join(&mut self, session: SessionId, room: RoomId) -> Result<Started, String> {
        let Some(existing) = self.media.get(&session) else {
            return Err(format!("no session {session}"));
        };
        if existing.rooms.contains(&room) {
            return Ok(Started {
                session,
                rooms: vec![room],
                ..Default::default()
            });
        }
        let source = existing.source.clone();
        let paused = existing.paused;
        let service = existing.service;
        let leader = existing.outputs.values().flatten().next().cloned();

        let outputs: Vec<BindingId> = self
            .media_outputs_in(room)
            .into_iter()
            .filter(|binding| {
                if service.is_some() {
                    self.output_supports_music_assistant(*binding)
                } else {
                    self.output_supports_service(*binding, "url")
                }
            })
            .collect();
        if outputs.is_empty() {
            let name = self
                .project
                .room(room)
                .map(|r| r.title.clone())
                .unwrap_or_else(|| format!("room {room}"));
            return Err(format!("{name} has nowhere to play media"));
        }

        self.media_leave(room);

        let mut out = Started {
            session,
            rooms: vec![room],
            ..Default::default()
        };
        let player_ids: Vec<String> = outputs
            .iter()
            .filter_map(|binding| self.music_assistant_player_id(*binding))
            .collect();
        if let Some(service) = service {
            let Some(leader) = leader else {
                return Err("Music Assistant session has no leader output".into());
            };
            let mut args = Args::new();
            args.insert("leader".into(), json!(leader));
            args.insert("outputs".into(), json!(json!(player_ids).to_string()));
            match self.command(service, "join", &args) {
                Ok(events) => out.events.extend(events),
                Err(error) => out.problems.push(error.to_string()),
            }
        } else {
            let args = play_args(&source, now_ms() + LEAD_MS);
            for binding in outputs {
                match self.command(binding, "play", &args) {
                    Ok(events) => out.events.extend(events),
                    Err(e) => out.problems.push(format!("{room}: {e}")),
                }
                if paused {
                    let _ = self.command(binding, "pause", &Args::new());
                }
            }
        }

        if let Some(s) = self.media.get_mut(&session) {
            s.rooms.push(room);
            if service.is_some() {
                s.outputs.insert(room, player_ids);
            }
        }
        self.bump_revision();
        Ok(out)
    }

    /// Take a room out of whatever it is playing, and stop its outputs.
    ///
    /// The last room out ends the session. A session with no rooms in it is not paused music
    /// waiting to be resumed — there is nowhere for it to be playing — and leaving one behind
    /// would give a house a list of things it is not doing.
    pub fn media_leave(&mut self, room: RoomId) -> Vec<Event> {
        let Some(existing) = self.media_session_of(room).cloned() else {
            return Vec::new();
        };
        let session = existing.id;
        let mut events = Vec::new();
        if let Some(service) = existing.service {
            let removed = existing.outputs.get(&room).cloned().unwrap_or_default();
            let remaining: Vec<String> = existing
                .outputs
                .iter()
                .filter(|(candidate, _)| **candidate != room)
                .flat_map(|(_, outputs)| outputs.clone())
                .collect();
            if let Some(leader) = existing.outputs.values().flatten().next() {
                let mut args = Args::new();
                args.insert("leader".into(), json!(leader));
                args.insert("remaining".into(), json!(json!(remaining).to_string()));
                args.insert("removed".into(), json!(json!(removed).to_string()));
                if let Ok(command_events) = self.command(service, "leave", &args) {
                    events.extend(command_events);
                }
            }
        } else {
            let outputs: Vec<_> = self
                .media_outputs_in(room)
                .into_iter()
                .filter(|binding| self.output_supports_service(*binding, "url"))
                .collect();
            for binding in outputs {
                if let Ok(e) = self.command(binding, "stop", &Args::new()) {
                    events.extend(e);
                }
            }
        }
        if let Some(s) = self.media.get_mut(&session) {
            s.rooms.retain(|r| *r != room);
            s.outputs.remove(&room);
            if s.rooms.is_empty() {
                self.media.remove(&session);
            }
        }
        self.bump_revision();
        events
    }

    /// Pause, resume or stop a whole session — every room in it at once.
    ///
    /// Per session rather than per room because that is what somebody means: pausing the music
    /// while the doorbell goes should not leave the kitchen playing to nobody. A single room is
    /// removed with [`media_leave`](Self::media_leave), which is a different thing and reads like
    /// one at the call site.
    pub fn media_transport(
        &mut self,
        session: SessionId,
        action: &str,
    ) -> Result<Vec<Event>, String> {
        let Some(existing) = self.media.get(&session) else {
            return Err(format!("no session {session}"));
        };
        let rooms = existing.rooms.clone();

        if action == "stop" {
            if let Some(service) = existing.service {
                let leader = existing
                    .outputs
                    .values()
                    .flatten()
                    .next()
                    .ok_or_else(|| "Music Assistant session has no leader output".to_string())?
                    .clone();
                let mut args = Args::new();
                args.insert("leader".into(), json!(leader));
                let events = self
                    .command(service, "stop", &args)
                    .map_err(|error| error.to_string())?;
                self.media.remove(&session);
                self.bump_revision();
                return Ok(events);
            }
            let mut events = Vec::new();
            for room in rooms {
                events.extend(self.media_leave(room));
            }
            return Ok(events);
        }

        let paused = match action {
            "pause" => true,
            "resume" | "play" => false,
            other => return Err(format!("`{other}` is not pause, resume or stop")),
        };
        let cmd = if paused { "pause" } else { "resume" };

        let mut events = Vec::new();
        if let Some(service) = existing.service {
            let leader = existing
                .outputs
                .values()
                .flatten()
                .next()
                .ok_or_else(|| "Music Assistant session has no leader output".to_string())?
                .clone();
            let mut args = Args::new();
            args.insert("leader".into(), json!(leader));
            events.extend(
                self.command(service, cmd, &args)
                    .map_err(|error| error.to_string())?,
            );
        } else {
            for room in rooms {
                let outputs: Vec<_> = self
                    .media_outputs_in(room)
                    .into_iter()
                    .filter(|binding| self.output_supports_service(*binding, "url"))
                    .collect();
                for binding in outputs {
                    if let Ok(e) = self.command(binding, cmd, &Args::new()) {
                        events.extend(e);
                    }
                }
            }
        }
        if let Some(s) = self.media.get_mut(&session) {
            s.paused = paused;
        }
        self.bump_revision();
        Ok(events)
    }
}

fn play_args(source: &Source, at_ms: i64) -> Args {
    let mut args = Args::new();
    args.insert("url".into(), json!(source.url));
    args.insert("at".into(), json!(rfc3339_ms(at_ms)));
    for (key, value) in [
        ("title", &source.title),
        ("artist", &source.artist),
        ("artwork", &source.artwork),
    ] {
        if !value.is_empty() {
            args.insert(key.into(), json!(value));
        }
    }
    args
}

fn media_service_host(raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let authority = raw
        .strip_prefix("http://")
        .or_else(|| raw.strip_prefix("https://"))
        .or_else(|| raw.strip_prefix("ws://"))
        .or_else(|| raw.strip_prefix("wss://"))
        .unwrap_or(raw)
        .split('/')
        .next()
        .unwrap_or_default();
    if authority.starts_with('[') {
        return authority
            .find(']')
            .map(|end| authority[1..end].to_string())
            .filter(|host| !host.is_empty());
    }
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') && port.parse::<u16>().is_ok() => host,
        _ => authority,
    };
    (!host.is_empty()).then(|| host.to_string())
}

/// Unix milliseconds. Its own function rather than [`super::automation::unix_now`] because a
/// second is not a useful unit for lining two rooms up — half of one is audible as an echo.
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// `2026-08-21T18:04:05.250Z`, which is what `play`'s `at` is defined as.
///
/// UTC on the wire on purpose: an output that has to work out what the controller's local time was
/// is an output that gets it wrong twice a year.
fn rfc3339_ms(unix_ms: i64) -> String {
    chrono::DateTime::from_timestamp(
        unix_ms.div_euclid(1000),
        (unix_ms.rem_euclid(1000) * 1_000_000) as u32,
    )
    .map(|t| t.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string())
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_instant_is_formatted_the_way_the_contract_says() {
        // Milliseconds are the point of it: a whole second of slack between two rooms is an echo.
        assert_eq!(rfc3339_ms(1_787_000_645_250), "2026-08-17T21:04:05.250Z");
        assert_eq!(rfc3339_ms(0), "1970-01-01T00:00:00.000Z");
    }

    #[test]
    fn metadata_that_is_absent_is_left_out_rather_than_sent_empty() {
        // A driver reading `title` should get nothing rather than the empty string, or every
        // screen in the house draws a blank line where a title would be.
        let args = play_args(
            &Source {
                url: "http://stream".into(),
                title: "Airbag".into(),
                ..Default::default()
            },
            0,
        );
        assert_eq!(args.get("title"), Some(&json!("Airbag")));
        assert!(!args.contains_key("artist"));
        assert!(!args.contains_key("artwork"));
    }

    #[test]
    fn media_service_addresses_are_safe_for_sendspin() {
        assert_eq!(
            media_service_host("http://mass.local:8095/ui"),
            Some("mass.local".into())
        );
        assert_eq!(media_service_host("192.0.2.20"), Some("192.0.2.20".into()));
        assert_eq!(media_service_host(""), None);
    }
}
