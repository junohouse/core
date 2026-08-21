//! Playing something in rooms — one room, or four of them together.
//!
//! # What this is, and what it is not
//!
//! It is a **coordinator**, not a media server and not a player. It knows which rooms are playing
//! what, it tells each room's outputs to fetch the same thing at the same moment, and it keeps
//! that arrangement while somebody adds a room or takes one away. Every byte of audio goes from
//! wherever it lives to the output that plays it, and never through here — the same rule that
//! keeps a microphone's audio out of this process, for the same reason. A controller with a music
//! stream running through it is a controller that stops answering doors while somebody listens to
//! an album.
//!
//! It also does not own a library. What to play arrives as a URL and some metadata; where that
//! came from — a media server, an internet radio station, a file on a NAS — is somebody else's
//! question, and deliberately so. The engine that resolves "play the Beatles" into a URL is a
//! separate thing that has not been written; this is what it will hand its answer to.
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
use serde::Serialize;
use serde_json::{Value, json};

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
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Source {
    pub url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub artist: String,
    #[serde(skip_serializing_if = "String::is_empty")]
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
        // Which rooms can actually do it. Worked out before anything is torn down, so a request
        // naming one good room and one empty one does not stop the good room's music to find out.
        let mut targets: Vec<(RoomId, Vec<BindingId>)> = Vec::new();
        for room in rooms {
            let name = self
                .project
                .room(*room)
                .map(|r| r.title.clone())
                .unwrap_or_else(|| format!("room {room}"));
            match self.media_outputs_in(*room) {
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
        let session = Session {
            id: self.next_media_session,
            source,
            rooms: targets.iter().map(|(room, _)| *room).collect(),
            at_ms,
            paused: false,
        };

        let args = play_args(&session.source, at_ms);
        for (room, outputs) in &targets {
            for binding in outputs {
                match self.command(*binding, "play", &args) {
                    Ok(events) => out.events.extend(events),
                    Err(e) => out.problems.push(format!("{room}: {e}")),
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

        let outputs = self.media_outputs_in(room);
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
        let args = play_args(&source, now_ms() + LEAD_MS);
        for binding in outputs {
            match self.command(binding, "play", &args) {
                Ok(events) => out.events.extend(events),
                Err(e) => out.problems.push(format!("{room}: {e}")),
            }
            // Joining something that is paused should not start it playing everywhere else's
            // silence. Told to play and then to hold, because there is no "load without playing" —
            // and there should not be one for the sake of this.
            if paused {
                let _ = self.command(binding, "pause", &Args::new());
            }
        }

        if let Some(s) = self.media.get_mut(&session) {
            s.rooms.push(room);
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
        let Some(session) = self.media_session_of(room).map(|s| s.id) else {
            return Vec::new();
        };
        let mut events = Vec::new();
        for binding in self.media_outputs_in(room) {
            if let Ok(e) = self.command(binding, "stop", &Args::new()) {
                events.extend(e);
            }
        }
        if let Some(s) = self.media.get_mut(&session) {
            s.rooms.retain(|r| *r != room);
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
    pub fn media_transport(&mut self, session: SessionId, action: &str) -> Result<Vec<Event>, String> {
        let Some(existing) = self.media.get(&session) else {
            return Err(format!("no session {session}"));
        };
        let rooms = existing.rooms.clone();

        if action == "stop" {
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
        for room in rooms {
            for binding in self.media_outputs_in(room) {
                // An output that cannot pause is not a failure worth refusing the whole session
                // over — `has_pause` is false on plenty of them and the contract gate says so.
                // The rest of the house still does what was asked.
                if let Ok(e) = self.command(binding, cmd, &Args::new()) {
                    events.extend(e);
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
}
