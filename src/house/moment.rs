//! When it is a good time to say something unprompted.
//!
//! A routine the house has worked out is worth nothing if it is never put to anybody, and the
//! configurator is not where a resident lives. So the assistant has to be able to raise it out
//! loud, with no screen involved — which means core has to be able to answer *when*.
//!
//! Getting this wrong is worse than not having it. An assistant that speaks up while somebody is
//! cooking, halfway through a film, or at two in the morning is an assistant people unplug. The
//! bar is therefore deliberately high, and every condition below is a way of *not* speaking:
//!
//! 1. **Somebody is there.** Talking to an empty room is the clearest possible failure.
//! 2. **They have settled.** Arrival plus two minutes, not arrival — nobody wants a question
//!    while they are still holding the shopping.
//! 3. **They are not busy.** No command in the last minute; nothing playing in the room. A person
//!    mid-task is a person who did not ask for a conversation.
//! 4. **It is a reasonable hour**, sun-aware where the house knows where it is.
//! 5. **Not again today.** One offer per day at most, however many routines are waiting.
//!
//! Core answers the question; it does not do the speaking. `GET /moment` reports whether now is
//! a good time and in which room, and the `ai` layer decides what to do about it — the same
//! division as everywhere else, and the reason core still does not know an LLM exists.

use crate::house::automation::unix_now;
use crate::house::project::RoomId;
use crate::runtime::Runtime;
use serde::Serialize;

/// How long the house must have been empty for a return to count as an arrival.
///
/// Twenty minutes: long enough that stepping into the garden and back is not an arrival, short
/// enough that a trip to the shops is.
pub(crate) const ABSENCE_SECONDS: i64 = 20 * 60;

/// How long after arriving before anybody wants to be spoken to.
const SETTLE_SECONDS: i64 = 2 * 60;

/// An arrival stops being the reason to speak after this long — after which the ordinary
/// "somebody is about and not busy" path takes over.
const ARRIVAL_WINDOW_SECONDS: i64 = 15 * 60;

/// Somebody present and unbothered for this long is a fair moment even without an arrival.
const PRESENT_SECONDS: i64 = 5 * 60;

/// A command this recently means somebody is in the middle of something.
const BUSY_SECONDS: i64 = 60;

/// At most one unprompted offer per day.
///
/// Twenty hours rather than twenty-four so the acceptable window drifts rather than locking to
/// whatever hour the first offer happened to land on.
pub const OFFER_COOLOFF_SECONDS: i64 = 20 * 3600;

/// Earliest and latest a house will volunteer something, in local minutes.
///
/// The floor exists for the days the sun is up at four in the morning; the ceiling because a
/// question at half past eleven is a question nobody wanted.
const EARLIEST_MINUTE: u32 = 8 * 60;
const LATEST_MINUTE: u32 = 21 * 60 + 30;

/// Whether now is a good time to say something, and if not, why not.
///
/// The `why` is not decoration. This is a judgement about somebody's evening, and the only way to
/// tune it is to be able to read back what it decided and disagree.
#[derive(Debug, Clone, Serialize)]
pub struct Moment {
    pub good: bool,
    /// The room to speak in. Where somebody actually is — an offer read out in an empty kitchen
    /// is the same failure as no offer at all.
    pub room: Option<RoomId>,
    pub room_title: Option<String>,
    /// Why this is, or is not, a moment.
    pub why: &'static str,
    /// `arrival` when somebody has just got in, `settled` otherwise. Worth carrying because the
    /// two deserve different phrasing.
    pub kind: &'static str,
}

impl Moment {
    fn no(why: &'static str) -> Moment {
        Moment {
            good: false,
            room: None,
            room_title: None,
            why,
            kind: "none",
        }
    }
}

impl Runtime {
    /// Whether now is a good time to raise something out loud, and where.
    ///
    /// `last_offer_at` is when anything was last put to the household — held by whoever owns the
    /// store, since it has to survive a restart. Zero means never.
    pub fn moment(&self, last_offer_at: i64) -> Moment {
        self.moment_at(unix_now(), last_offer_at)
    }

    /// The same, at a given time, so the whole thing is testable without waiting for evening.
    pub fn moment_at(&self, now: i64, last_offer_at: i64) -> Moment {
        if now - last_offer_at < OFFER_COOLOFF_SECONDS {
            return Moment::no("something was already put to the household today");
        }

        // The hour, before anything else: it is the cheapest check and the one whose failure a
        // person would most obviously agree with.
        let minute = self.local_minute_of(now);
        if minute < EARLIEST_MINUTE || minute > LATEST_MINUTE {
            return Moment::no("it is too early or too late to be starting conversations");
        }
        // Dark outside the summer months is a decent second opinion on "too late", and free.
        if self.project.has_position() {
            let sun = self.sun_today();
            if let Some(sunrise) = sun.sunrise
                && minute < sunrise
            {
                return Moment::no("the sun is not up yet");
            }
        }

        if now - self.last_person_command_at() < BUSY_SECONDS {
            return Moment::no("somebody is in the middle of something");
        }

        let Some(where_they_are) = self.occupied_room() else {
            return Moment::no("nobody is about");
        };

        // Not over the top of whatever they are watching.
        if self.room_is_playing(where_they_are) {
            return Moment::no("something is playing in the room they are in");
        }

        let title = self.project.room(where_they_are).map(|r| r.title.clone());

        // An arrival after a real absence is the best moment there is: they are in, they have
        // put their coat down, and nothing else is going on yet.
        if let Some(arrived) = self.arrived_at() {
            let since = now - arrived;
            if since < SETTLE_SECONDS {
                return Moment::no("they have only just walked in");
            }
            if since <= ARRIVAL_WINDOW_SECONDS {
                return Moment {
                    good: true,
                    room: Some(where_they_are),
                    room_title: title,
                    why: "they got in a few minutes ago and nothing else is going on",
                    kind: "arrival",
                };
            }
        }

        // Otherwise: about, settled, and not busy.
        match self.present_since(where_they_are) {
            Some(since) if now - since >= PRESENT_SECONDS => Moment {
                good: true,
                room: Some(where_they_are),
                room_title: title,
                why: "somebody has been in the room a while and is not busy",
                kind: "settled",
            },
            _ => Moment::no("nobody has settled anywhere yet"),
        }
    }
}
