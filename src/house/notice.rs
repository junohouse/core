//! Telling somebody something: a notification, and an announcement, which is one with a chime
//! and a room to be said in.
//!
//! # One primitive, not two
//!
//! Control4 has push notifications and announcements as separate agents, and they overlap almost
//! entirely: both are a title, some text, maybe a camera still, and a person acknowledging it. The
//! only difference is *where* — a phone in a pocket, or every screen and speaker in the rooms
//! somebody is standing in. So this is the existing [`Notification`] list with that difference as
//! two optional fields: `rooms` makes it an announcement, `chime` makes it audible. Every client
//! that already reads the list — the phone, the dashboard's bell, a screen — gets both for free,
//! and acknowledging one is the dismiss that already exists.
//!
//! # What it deliberately does not do
//!
//! **Speak the text.** Speech is synthesised by the voice switch, not by core, and core has no
//! door into it that is not a conversational turn. The chime plays; the words are on the screens.
//!
//! **Push.** Delivery to a phone is the phone reading this list over the LAN — see
//! `mobile-ios/Juno/Core/Notices.swift` for what that does and does not cover (a phone that is
//! asleep in a pocket hears nothing until the app runs). `severity` is carried so that the day a
//! push relay exists it has something to decide by; it changes nothing today but what a client
//! draws.

use crate::driver::Args;
use crate::house::project::{BindingId, RoomId};
use crate::runtime::{Event, Notification, Runtime, Severity};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The `kind` a rule's notification carries. Not in the phone's housekeeping list, so it is
/// delivered as an alert — which is what somebody writing a rule to tell them something means.
pub const KIND: &str = "notice";

/// Longest an announcement may stay up. A screen taken over for longer than this by something
/// nobody acknowledged has stopped announcing and started being broken.
const MAX_TIMEOUT_SECONDS: u32 = 24 * 60 * 60;

/// What a rule asks to be said. The `notify` action.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Notice {
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body: String,
    #[serde(default)]
    pub severity: Severity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    /// A camera whose still goes with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<BindingId>,
    /// Announce it in these rooms; empty means every room. See [`Notification::rooms`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rooms: Option<Vec<RoomId>>,
    /// A sound to play first, as a URL a media output can fetch. Played on every output in the
    /// announced rooms that somebody ticked for announcements (`voice_out`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chime: Option<String>,
    /// Withdraw it after this long if nobody has. Absent means it stays until read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<u32>,
}

/// What raising a notice did.
#[derive(Debug, Default)]
pub struct Raised {
    /// `None` when an identical notice is still unread — see [`Runtime::notify_user`].
    pub id: Option<u64>,
    pub events: Vec<Event>,
    pub problems: Vec<String>,
}

impl Runtime {
    /// Everything wrong with a notice, before a rule holding it is saved.
    pub fn check_notice(&self, notice: &Notice) -> Vec<String> {
        let mut problems = Vec::new();
        if notice.title.trim().is_empty() {
            problems.push("a notification needs a title".into());
        }
        if let Some(camera) = notice.camera
            && self.project.binding(camera).is_none()
        {
            problems.push(format!("notification refers to unknown camera {camera}"));
        }
        for room in notice.rooms.iter().flatten() {
            if self.project.room(*room).is_none() {
                problems.push(format!("notification refers to unknown room {room}"));
            }
        }
        if let Some(chime) = &notice.chime
            && !(chime.starts_with("http://") || chime.starts_with("https://"))
        {
            problems.push(format!(
                "`{chime}` is not something a speaker can fetch — a chime is an http(s) URL"
            ));
        }
        if notice.chime.is_some() && notice.rooms.is_none() {
            problems.push("a chime needs rooms to be heard in".into());
        }
        if notice.timeout_seconds.is_some_and(|t| t == 0 || t > MAX_TIMEOUT_SECONDS) {
            problems.push("a notification's timeout must be between 1 second and a day".into());
        }
        problems
    }

    /// Say it: add it to the list everybody reads, and play the chime where it was asked for.
    pub fn raise_notice(&mut self, notice: &Notice) -> Raised {
        let mut raised = Raised {
            id: self.notify_user(KIND, None, &notice.title, &notice.body),
            ..Default::default()
        };
        // Already said and not yet read. Ringing the chime again for the same unread news is the
        // same nuisance the repeat check exists to stop.
        let Some(id) = raised.id else {
            return raised;
        };
        let image = notice.camera.and_then(|c| self.snapshot_of(c));
        let until = notice.timeout_seconds.map(|t| self.now() + i64::from(t));
        if let Some(n) = self.notifications.iter_mut().find(|n| n.id == id) {
            let Notification { severity, category, camera, image: img, rooms, until: u, .. } = n;
            *severity = notice.severity;
            *category = notice.category.clone();
            *camera = notice.camera;
            *img = image;
            *rooms = notice.rooms.clone();
            *u = until;
        }

        if let Some(url) = &notice.chime {
            let mut args = Args::new();
            args.insert("url".into(), json!(url));
            args.insert("title".into(), json!(notice.title));
            for output in self.announcement_outputs(notice.rooms.as_deref().unwrap_or(&[])) {
                match self.command(output, "play", &args) {
                    Ok(events) => raised.events.extend(events),
                    Err(e) => raised.problems.push(format!("chime on {output}: {e}")),
                }
            }
        }
        raised
    }

    /// Mark read whatever has outlived its timeout. Returns whether anything changed.
    pub fn expire_notifications(&mut self) -> bool {
        let now = self.now();
        let due: Vec<u64> = self
            .notifications
            .iter()
            .filter(|n| !n.seen && n.until.is_some_and(|u| u <= now))
            .map(|n| n.id)
            .collect();
        for id in &due {
            self.dismiss_notification(Some(*id));
        }
        !due.is_empty()
    }

    /// Where a still from this camera can be fetched, if it has said.
    ///
    /// ponytail: reads a `snapshot_url` state key, the stub agreed while the camera contract is
    /// being written elsewhere. Swap for whatever that contract names when it lands.
    fn snapshot_of(&self, camera: BindingId) -> Option<String> {
        self.state_of(camera)?
            .get("snapshot_url")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }

    /// The outputs in these rooms (every room, when empty) that somebody allowed announcements
    /// from, and that can play a URL.
    ///
    /// The same tick a voice reply honours — `Binding::voice_out` — because it is the same
    /// question: may something that is not media come out of here. The tick is usually on a
    /// screen's navigator, whose sound comes out of the `media_output` beside it on the same
    /// device, so a media output counts when it or anything on its device is ticked. One nobody
    /// ticked is a ceiling speaker a media server drives, and a doorbell from it at party volume
    /// is not what anybody set up.
    ///
    /// ponytail: `play` takes the output from whatever media it had, rather than ducking under it
    /// the way a voice reply does. Ducking lives in the voice switch; route chimes through it when
    /// that has a door for a sound that is not a reply.
    fn announcement_outputs(&self, rooms: &[RoomId]) -> Vec<BindingId> {
        let ticked = |device| {
            self.project
                .bindings_of(device)
                .any(|b| b.voice_out.is_some())
        };
        self.project
            .rooms
            .iter()
            .filter(|r| rooms.is_empty() || rooms.contains(&r.id))
            .flat_map(|r| r.bindings.iter().copied())
            .filter_map(|b| self.project.binding(b))
            .filter(|b| b.proxy_type == "media_output" && ticked(b.device))
            .map(|b| b.id)
            .collect()
    }
}
