//! Room-level control.
//!
//! A room is the unit of intent. "Watch the Roku" is not a device command — it is a request
//! that resolves, through [`crate::path`], into powering things on, switching inputs, and
//! deciding which box now owns the volume. Nobody programs that sequence.
//!
//! Keypad and remote presses land here too, not on a device, which is what lets the same
//! button mean the right thing in every room.

use crate::driver::{Args, DeviceId};
use crate::path::{self, Plan, Signal};
use crate::project::{BindingId, RoomId};
use crate::runtime::{Event, Runtime};
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Debug, Clone, Default, Serialize)]
pub struct Outcome {
    /// Devices touched, in the order they were commanded.
    pub steps: Vec<String>,
    pub events: Vec<Event>,
    /// What the room's volume now controls.
    pub volume: Option<BindingId>,
    /// Anything that could not be done — a route that does not exist, a device that refused.
    pub problems: Vec<String>,
}

impl Runtime {
    /// Current room state: `on`, `video_source`, `audio_source`, `volume`, `mute`.
    pub fn room_state(&self, room: RoomId) -> Args {
        self.rooms.get(&room).cloned().unwrap_or_default()
    }

    fn set_room_state(&mut self, room: RoomId, key: &str, value: Value) {
        self.rooms.entry(room).or_default().insert(key.into(), value);
    }

    /// Run a room command. The single entry point for keypads, the UI, automations, and the
    /// assistant.
    pub fn room_command(
        &mut self,
        room: RoomId,
        command: &str,
        args: &Args,
    ) -> Result<Outcome, String> {
        match command {
            "watch" => self.select_source(room, args, Signal::Video),
            "listen" => self.select_source(room, args, Signal::Audio),
            "off" => Ok(self.shut_down(room)),
            "all_lights_off" => Ok(self.lights_off(room)),
            "launch_app" => self.launch_app(room, args),
            "all_lights_on" => {
                // Default to full. "Dimly" is the caller's word, not this engine's guess.
                let level = args
                    .get("level")
                    .and_then(Value::as_u64)
                    .map(|l| l.min(100) as u8)
                    .unwrap_or(100);
                Ok(self.lights(room, Some(level)))
            }
            "set_volume" | "volume_up" | "volume_down" | "set_mute" => {
                self.volume(room, command, args)
            }
            "activate_scene" => Err("scenes are not implemented yet".into()),
            other => Err(format!("no room command `{other}`")),
        }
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

        let mut outcome = Outcome::default();
        let mut plans: Vec<Plan> = Vec::new();

        let signals = match primary {
            Signal::Video => vec![Signal::Video, Signal::Audio],
            Signal::Audio => vec![Signal::Audio],
        };
        for signal in signals {
            match path::route(self, device, room, signal) {
                Ok(plan) => plans.push(plan),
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
            if matches!(kind.as_str(), "light" | "switch" | "thermostat" | "sensor" | "lock") {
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
        self.rooms.entry(room).or_default().remove("video_source");
        self.rooms.entry(room).or_default().remove("audio_source");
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
        self.lights(room, None)
    }

    /// Put something on in a room without knowing which box plays it.
    ///
    /// "Netflix in the bedroom" is a room-level thought, and making it a room-level command
    /// is the difference between one call and a look-up followed by a device name. The
    /// assistant reaches for this shape on its own; the surface may as well have it.
    fn launch_app(&mut self, room: RoomId, args: &Args) -> Result<Outcome, String> {
        let app = args
            .get("app")
            .and_then(Value::as_str)
            .ok_or("launch_app needs an app")?
            .to_string();

        let bindings: Vec<BindingId> = self
            .project
            .room(room)
            .map(|r| r.bindings.clone())
            .unwrap_or_default();

        // ponytail: first player that can do it. A room with two boxes needs the person to
        // say which, and that is a device_command — not a guess made here.
        let target = bindings
            .into_iter()
            .find(|b| {
                self.project
                    .binding(*b)
                    .is_some_and(|x| x.proxy_type == "media_player")
                    && self.contract_of(*b).is_some_and(|c| c.supports("launch_app"))
            })
            .ok_or_else(|| {
                // A dead end that names the way out. The assistant asked the wrong room —
                // usually the room the conversation was about rather than the room with the
                // television in it — and this is what lets it fix that in one more call
                // instead of giving up mid-sentence.
                let elsewhere: Vec<&str> = self
                    .project
                    .rooms
                    .iter()
                    .filter(|r| {
                        r.bindings.iter().any(|b| {
                            self.project
                                .binding(*b)
                                .is_some_and(|x| x.proxy_type == "media_player")
                        })
                    })
                    .map(|r| r.title.as_str())
                    .collect();
                if elsewhere.is_empty() {
                    "nothing in this house can play that".to_string()
                } else {
                    format!(
                        "nothing in this room can play that. Rooms that can: {}",
                        elsewhere.join(", ")
                    )
                }
            })?;

        let name = self
            .project
            .binding(target)
            .map(|b| b.name.clone())
            .unwrap_or_default();
        let mut call = Args::new();
        call.insert("app".into(), Value::from(app.clone()));

        let mut steps = vec![format!("{name}: {app}")];
        let mut events = match self.command(target, "launch_app", &call) {
            Ok(events) => events,
            Err(e) => return Err(e.to_string()),
        };

        // And turn the screen on, because a player is not a picture.
        //
        // Without this, "put Netflix on" left a television switched off with Netflix playing
        // behind it: every call succeeded, the assistant said it had done it, and the room stayed
        // dark. The room declares where its picture is supposed to end up — that is what
        // `video_sink` is — so there is no guessing involved, and a screen already on is left
        // alone rather than toggled.
        if let Some(screen) = self.project.room(room).and_then(|r| r.video_sink) {
            let already = self
                .state_of(screen)
                .and_then(|s| s.get("on").and_then(Value::as_bool))
                .unwrap_or(false);
            if !already && self.contract_of(screen).is_some_and(|c| c.supports("on")) {
                let label = self
                    .project
                    .binding(screen)
                    .map(|b| b.name.clone())
                    .unwrap_or_default();
                match self.command(screen, "on", &Args::new()) {
                    Ok(more) => {
                        events.extend(more);
                        steps.push(format!("{label}: on"));
                    }
                    // The app is playing either way. A screen that refused is worth reporting
                    // and not worth failing the whole request over.
                    Err(e) => steps.push(format!("{label}: would not turn on ({e})")),
                }
            }
        }

        Ok(Outcome {
            steps,
            events,
            ..Outcome::default()
        })
    }

    /// Every light in a room, together. `level` of `None` is off; `Some(n)` is on at `n`
    /// percent, or plain `on` for a light that does not dim.
    ///
    /// A room's lights are a thing people speak about as one — "light the kitchen", "lights
    /// out downstairs" — and without this the assistant has to learn the room's device names
    /// first and then issue one call per lamp, which is two round trips to do what the room
    /// already knows. It is also the difference between lighting a room and lighting
    /// whichever lamp happened to be listed first.
    fn lights(&mut self, room: RoomId, level: Option<u8>) -> Outcome {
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
            let name = binding.name.clone();
            let dims = self
                .contract_of(b)
                .is_some_and(|c| c.supports("set_level"));

            let (command, args, said) = match level {
                None => ("off", Args::new(), "off".to_string()),
                // A switch has no level, and asking one for 30% is a refusal rather than a
                // light coming on. On is the honest approximation.
                Some(pct) if dims => (
                    "set_level",
                    [("level".to_string(), Value::from(pct))].into_iter().collect(),
                    format!("{pct}%"),
                ),
                Some(_) => ("on", Args::new(), "on".to_string()),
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
                    a.insert("mute".into(), args.get("mute").cloned().unwrap_or(json!(true)));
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
            problems: Vec::new(),
        })
    }
}
