//! Reading history back as rules the household already follows by hand.
//!
//! "I noticed you turn off the lamp when you watch TV at night — want me to do that for you?"
//! is a query over `history.db`, and this is the query. It runs offline on a schedule, in Rust,
//! and hands the assistant a **finished candidate**: a compiled [`Automation`] that has already
//! been validated against the proxy contracts, together with the evidence for it. The model's
//! only job is to phrase the question and take an answer.
//!
//! # Two sources of candidates, one standard of proof
//!
//! The detectors below find what they were written to look for: pairwise, same-room, four shapes.
//! That is a ceiling. They will never find a scene, a weather-conditioned habit, or an absence
//! pattern, because none of those is a pair of things in a room.
//!
//! So a model may **propose** as well — see [`propose`] — and its proposal is held to exactly the
//! standard a detector's output is:
//!
//! ```text
//!   detector ──> candidate ──┐
//!                            ├──> core measures the evidence ──> review ──> household
//!   model    ──> candidate ──┘
//! ```
//!
//! **Core computes the evidence; the proposer never does.** A proposal is a rule plus a
//! *checkable claim* about the past, and core counts it with the same SQL the detectors use. The
//! number in the sentence a household hears is always one core measured, so a model cannot assert
//! a habit that did not happen — the worst it can do is guess wrong and be refused.
//!
//! # What makes this trustworthy rather than annoying
//!
//! In order of how badly their absence hurts:
//!
//! 1. **A rule's own output is not evidence.** Every query excludes `cause = 'automation'`.
//!    Without it the first suggestion you accept starts producing the pattern that suggested
//!    it, the next run reads that as fresh confirmation, and it proposes the same rule forever.
//! 2. **A dismissal is permanent**, and applies to proposals too. Suggestions are keyed by a
//!    fingerprint of what they would build, so neither re-mining nor a model rediscovering it can
//!    get a turned-down routine back in front of anybody.
//! 3. **Same-room is a prior, not a wall.** The detectors stay inside a room, because with *B*
//!    bindings there are *B²* pairs and any threshold loose enough to find a real habit finds
//!    nonsense somewhere in a big house. A *proposal* may cross rooms — that is where the good
//!    anticipatory routines live — and pays for it with a higher precision floor.
//! 4. **Risk decides the bar.** A light can afford a routine that is right 80% of the time; a lock
//!    or a thermostat cannot. See [`risk_floor`].
//! 5. **Every routine is replayed before it is offered.** A pattern can clear every threshold and
//!    still be a bad rule, because the rule fires on occasions the pattern never counted. See
//!    [`crate::house::backtest`].
//! 6. **Support and precision are reported, not just thresholded.** "9 of the last 11 evenings"
//!    is the sentence that makes a suggestion credible, and it costs nothing to carry.

use crate::house::automation::{Action, Automation, Cmp, Condition, Trigger};
use crate::house::project::{BindingId, RoomId};
use crate::house::store::Store;
use crate::house::sun::SunEvent;
use crate::runtime::Runtime;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeSet;

/// How far back to look. A month is enough for a weekday pattern to repeat four times, and short
/// enough that a habit somebody has since dropped falls out of the window on its own.
pub const WINDOW_DAYS: i64 = 30;

/// Minimum times a pattern must have been seen.
const MIN_SUPPORT: usize = 5;

/// …across at least this many distinct days. Five occurrences in one evening is one evening, not
/// a habit, and this is the line between them.
const MIN_DAYS: usize = 7;

/// How reliably a pattern has to hold before it is worth offering, for the least consequential
/// kind of device. Below this it is a thing that sometimes happens, and automating it will be
/// wrong often enough to be noticed.
///
/// A floor, not the answer — see [`risk_floor`], which raises it according to what the routine
/// would actually do.
const MIN_PRECISION: f32 = 0.8;

/// The precision a routine needs, given what it touches.
///
/// One flat threshold is calibrated to nothing. Being wrong about a lamp costs somebody reaching
/// for a switch; being wrong about a lock, a garage door, or the heating costs a cold house, a bill,
/// or a way in. The asymmetry is not subtle and the threshold should not pretend otherwise.
///
/// Anything above `light`/`switch`/`blind` also still has to clear the review gate, so this is the
/// arithmetic half of a two-part answer rather than the whole of it.
pub fn risk_floor(rt: &Runtime, draft: &Automation) -> f32 {
    let mut floor = MIN_PRECISION;
    for action in &draft.actions {
        let Action::Device { binding, .. } = action else {
            // A room command fans out to whatever is in the room, including things nobody
            // enumerated. Treated as the middle tier rather than the lowest.
            floor = floor.max(0.9);
            continue;
        };
        let kind = rt
            .project
            .binding(*binding)
            .map(|b| b.proxy_type.clone())
            .unwrap_or_default();
        floor = floor.max(match kind.as_str() {
            // Reaching for a switch.
            "light" | "switch" | "blind" => MIN_PRECISION,
            // A wrong guess is audible or visible to everyone in the room.
            "tv" | "media_player" | "receiver" | "av_switch" => 0.9,
            // A wrong guess costs money or comfort for hours.
            "thermostat" => 0.95,
            // A wrong guess is a way into the house. Realistically this should not be automated
            // from a correlation at all, and the floor says so rather than leaving it to taste.
            "lock" => 0.99,
            _ => 0.9,
        });
    }
    floor
}

/// How long after a sensor trips a light coming on still counts as a response to it.
const RESPONSE_SECONDS: i64 = 60;

/// How much a habit's clock time may wander and still count as "the same time of day".
const HABIT_TOLERANCE_MINUTES: f64 = 45.0;

/// Most suggestions to return from one run. A list of forty is a list nobody reads.
const MAX_SUGGESTIONS: usize = 3;

/// What a household decided about a suggestion.
///
/// Separate from [`Review`], which is what the reviewing model decided. Two axes, because they
/// answer different questions and either can change without the other: a routine can be
/// approved by the reviewer and still turned down by the household, and a routine the household
/// has never seen can be rejected by the reviewer before it ever reaches them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Waiting to be asked about.
    Proposed,
    /// Turned into a real rule. Kept rather than deleted, so re-mining does not offer it again.
    Accepted,
    /// No. Never ask again.
    Dismissed,
    /// Not now. Ask again after the stored deadline.
    Snoozed,
}

/// What the reviewing model decided about a mined routine, before anyone is asked.
///
/// The miner is arithmetic: it finds a correlation that clears a threshold and compiles it into
/// a valid rule. What it cannot do is look at the rule *in the context of this house* and notice
/// that the "hall" sensor is in a corridor people walk through at 3am, that the light it would
/// switch is the only one in a room with no window, or that the household already has a rule
/// covering the same ground by another route. That is a judgement call over the house and its
/// logs, which is what the review pass is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Review {
    /// Mined but not yet looked at. Never offered to anyone in this state.
    Pending,
    /// Offer it as it stands.
    Approved,
    /// The reviewer changed something and the change is stored. Also offerable.
    Amended,
    /// Do not offer this. The reason is kept — it is the most useful signal there is for
    /// tuning a detector, and far better read than a threshold guessed at in the dark.
    Rejected,
    /// Plausible but not yet worth asking about — usually too little evidence. Mined again
    /// later, and re-reviewed when the evidence has moved.
    Held,
}

impl Review {
    pub fn tag(&self) -> &'static str {
        match self {
            Review::Pending => "pending",
            Review::Approved => "approved",
            Review::Amended => "amended",
            Review::Rejected => "rejected",
            Review::Held => "held",
        }
    }

    pub fn parse(s: &str) -> Review {
        match s {
            "approved" => Review::Approved,
            "amended" => Review::Amended,
            "rejected" => Review::Rejected,
            "held" => Review::Held,
            _ => Review::Pending,
        }
    }

    /// Whether a routine in this state may be put to the household.
    pub fn offerable(&self) -> bool {
        matches!(self, Review::Approved | Review::Amended)
    }
}

impl Status {
    pub fn tag(&self) -> &'static str {
        match self {
            Status::Proposed => "proposed",
            Status::Accepted => "accepted",
            Status::Dismissed => "dismissed",
            Status::Snoozed => "snoozed",
        }
    }

    pub fn parse(s: &str) -> Status {
        match s {
            "accepted" => Status::Accepted,
            "dismissed" => Status::Dismissed,
            "snoozed" => Status::Snoozed,
            _ => Status::Proposed,
        }
    }
}

/// A rule the household already follows by hand, and the evidence that they do.
#[derive(Debug, Clone, Serialize)]
pub struct Suggestion {
    /// Assigned by the store. 0 on a freshly mined candidate that has not been saved yet.
    pub id: i64,
    /// Which detector found it — shown in the UI, so a surprising suggestion can be understood.
    pub kind: &'static str,
    /// Stable identity: the same pattern gives the same string, whatever the counts have done.
    pub fingerprint: String,
    /// What would be built. Already compiled and already validated.
    pub draft: Automation,
    /// How many times the pattern was observed.
    pub support: usize,
    /// Across how many distinct days.
    pub days: usize,
    /// Of the occasions where it could have held, how often it did.
    pub precision: f32,
    /// One line, in words, for the model to say and the UI to print.
    pub evidence: String,
    pub status: Status,
    /// What the reviewing model decided. See [`Review`].
    pub review: Review,
    /// Why it decided that, in a sentence. Shown in the configurator beside the routine.
    pub review_notes: String,
    /// The sentence to say out loud when offering this by voice.
    ///
    /// Written at review time rather than composed on the spot, for two reasons: the reviewer
    /// has just read the house and the evidence and is the best-placed thing to phrase it, and
    /// a fixed sentence means the small local model that speaks it cannot embellish a claim
    /// about what the household does.
    pub spoken: String,
}

impl Suggestion {
    /// Whether this is worth showing a person right now.
    pub fn pending(&self, now: i64, snoozed_until: i64) -> bool {
        if !self.review.offerable() {
            return false;
        }
        match self.status {
            Status::Proposed => true,
            Status::Snoozed => now >= snoozed_until,
            Status::Accepted | Status::Dismissed => false,
        }
    }

    /// The sentence to say when offering this aloud.
    ///
    /// Falls back to the evidence when the reviewer wrote nothing, so a voice offer is never
    /// silent — but a reviewed routine should always carry its own phrasing.
    pub fn to_say(&self) -> String {
        if self.spoken.trim().is_empty() {
            format!("{}. Want me to do that for you?", self.evidence)
        } else {
            self.spoken.clone()
        }
    }
}

/// What the reviewer decided, on its way back into the store.
///
/// The amendment is deliberately **not** a whole `Automation`. Every field here is one the
/// reviewer may adjust; there is no field for a binding, a device or a command, so a confused
/// reviewer cannot invent a device or point a routine at the wrong one. What it can do is change
/// the timing, narrow the conditions, and rename — which is the whole of what reviewing a mined
/// routine against a real house turns out to require.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Verdict {
    pub verdict: String,
    #[serde(default)]
    pub notes: String,
    /// The one-sentence spoken offer.
    #[serde(default)]
    pub spoken: String,
    #[serde(default)]
    pub amend: Option<Amendment>,
}

/// The parts of a mined routine a reviewer may change.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Amendment {
    /// Rename it. A mined name is mechanical; a person reads this one.
    #[serde(default)]
    pub name: Option<String>,
    /// Change how long a `state_for` trigger waits. The commonest amendment by far — the
    /// median gap is a fact about the past, and the reviewer can see that the room in question
    /// is a corridor where a shorter wait is kinder.
    #[serde(default)]
    pub for_seconds: Option<u32>,
    /// Change the clock time of a `time` trigger.
    #[serde(default)]
    pub at: Option<String>,
    /// Change the minutes either side of sunrise or sunset.
    #[serde(default)]
    pub offset: Option<i32>,
    /// Restrict it to certain days. `0` Sunday to `6` Saturday; empty means every day.
    #[serde(default)]
    pub days: Option<Vec<u8>>,
    /// Add or replace a darkness condition — the amendment that most often makes a lighting
    /// routine safe to accept.
    #[serde(default)]
    pub only_when_dark: Option<bool>,
    /// Add or replace a clock window, as `["22:00", "06:00"]`.
    #[serde(default)]
    pub only_between: Option<(String, String)>,
}

impl Amendment {
    /// Apply what the reviewer changed. Returns the new draft, or a reason it cannot be applied.
    ///
    /// Whatever comes back still goes through `check_automation` before it is stored — this
    /// narrows what *can* be said, and validation decides whether what was said is allowed.
    pub fn apply(&self, draft: &Automation) -> Result<Automation, String> {
        let mut out = draft.clone();

        if let Some(name) = &self.name {
            if name.trim().is_empty() {
                return Err("a routine needs a name".into());
            }
            out.name = name.trim().to_string();
        }

        if let Some(seconds) = self.for_seconds {
            if seconds == 0 {
                return Err("a wait of no time at all is a plain state trigger".into());
            }
            if seconds > 12 * 3600 {
                return Err("a wait longer than half a day is not a routine anybody wanted".into());
            }
            let mut touched = false;
            out.triggers = out
                .triggers
                .into_iter()
                .map(|t| match t {
                    Trigger::StateFor {
                        binding,
                        key,
                        to,
                        for_seconds: _,
                    } => {
                        touched = true;
                        Trigger::StateFor {
                            binding,
                            key,
                            to,
                            for_seconds: seconds,
                        }
                    }
                    other => other,
                })
                .collect();
            if !touched {
                return Err(
                    "this routine does not wait for anything, so there is no delay to change"
                        .into(),
                );
            }
        }

        if let Some(at) = &self.at {
            let mut touched = false;
            out.triggers = out
                .triggers
                .into_iter()
                .map(|t| match t {
                    Trigger::Time { days, .. } => {
                        touched = true;
                        Trigger::Time {
                            at: at.clone(),
                            days,
                        }
                    }
                    other => other,
                })
                .collect();
            if !touched {
                return Err("this routine does not run on the clock".into());
            }
        }

        if let Some(offset) = self.offset {
            let mut touched = false;
            out.triggers = out
                .triggers
                .into_iter()
                .map(|t| match t {
                    Trigger::Sun { event, days, .. } => {
                        touched = true;
                        Trigger::Sun {
                            event,
                            offset,
                            days,
                        }
                    }
                    other => other,
                })
                .collect();
            if !touched {
                return Err("this routine is not about the sun".into());
            }
        }

        if let Some(days) = &self.days {
            out.triggers = out
                .triggers
                .into_iter()
                .map(|t| match t {
                    Trigger::Time { at, .. } => Trigger::Time {
                        at,
                        days: days.clone(),
                    },
                    Trigger::Sun { event, offset, .. } => Trigger::Sun {
                        event,
                        offset,
                        days: days.clone(),
                    },
                    other => other,
                })
                .collect();
        }

        // A window replaces any window already there rather than stacking, so "only after dark"
        // means that and not "after dark *and* between the two times the miner guessed".
        let replaces_window = self.only_when_dark.is_some() || self.only_between.is_some();
        if replaces_window {
            out.conditions
                .retain(|c| !matches!(c, Condition::TimeRange { .. } | Condition::SunRange { .. }));
        }
        if self.only_when_dark == Some(true) {
            out.conditions.push(Condition::SunRange {
                after: SunEvent::Sunset,
                after_offset: 0,
                before: SunEvent::Sunrise,
                before_offset: 0,
            });
        }
        if let Some((after, before)) = &self.only_between {
            out.conditions.push(Condition::TimeRange {
                after: after.clone(),
                before: before.clone(),
            });
        }

        Ok(out)
    }
}

/// Everything one run of the miner found, and enough context to explain finding nothing.
#[derive(Debug, Clone, Serialize)]
pub struct Mined {
    pub suggestions: Vec<Suggestion>,
    /// How many rows the history holds. A house with almost none is not a house with no habits —
    /// it is a house nobody has watched yet, and the UI has to be able to say which.
    pub events: i64,
    /// Days of history there actually are.
    pub observed_days: i64,
    /// Candidate pairs examined. Reported rather than hidden: a detector that looked at nothing
    /// and a detector that looked at everything and found nothing are different answers.
    pub considered: usize,
}

/// Run every detector and return what is worth asking about.
///
/// Reads history and the project; writes nothing. Persisting is [`mine_and_save`]'s job, so a
/// caller can look at the output without committing to it — which is exactly what you want for
/// the first few weeks of a new detector.
pub fn mine(rt: &Runtime, store: &Store, now: i64) -> Result<Mined> {
    let since = now - WINDOW_DAYS * 86_400;
    let (events, oldest) = store.history_span()?;
    let observed_days = oldest.map(|o| (now - o) / 86_400).unwrap_or(0);

    let mut found = Vec::new();
    let mut considered = 0;

    for (room, bindings) in rooms_with_bindings(rt) {
        considered += sensor_to_load(rt, store, room, &bindings, since, &mut found)?;
        considered += time_of_day_habit(rt, store, &bindings, since, now, &mut found)?;
        considered += co_occurrence(rt, store, &bindings, since, &mut found)?;
    }

    // Rank by how well the evidence supports it, not by which detector ran first: a weak
    // co-occurrence should not crowd out a strong occupancy pattern because rooms happen to
    // iterate in id order.
    found.sort_by(|a, b| {
        let score = |s: &Suggestion| s.precision * s.support as f32;
        score(b)
            .partial_cmp(&score(a))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let held_back = found.len().saturating_sub(MAX_SUGGESTIONS);
    found.truncate(MAX_SUGGESTIONS);
    if held_back > 0 {
        // Said out loud rather than silently truncated. "We found three" and "we found nine and
        // showed you three" are different facts about the house.
        tracing::info!("{held_back} further suggestion(s) held back this run");
    }

    Ok(Mined {
        suggestions: found,
        events,
        observed_days,
        considered,
    })
}

/// Mine, then merge into the store — keeping every decision the household has already made.
pub fn mine_and_save(rt: &Runtime, store: &Store, now: i64) -> Result<Vec<Suggestion>> {
    let mined = mine(rt, store, now)?;
    // Re-mining refreshes evidence for an existing suggestion. That is useful, but logging it
    // hourly would turn the decision trail into noise, so only the first discovery is recorded.
    let known: std::collections::BTreeSet<String> = store
        .suggestions()?
        .into_iter()
        .map(|row| row.fingerprint)
        .collect();
    for s in &mined.suggestions {
        let doc = serde_json::to_string(&Stored {
            kind: s.kind.to_string(),
            draft: s.draft.clone(),
            support: s.support,
            days: s.days,
            precision: s.precision,
            evidence: s.evidence.clone(),
            review_notes: String::new(),
            spoken: String::new(),
        })?;
        let id = store.save_suggestion(&s.fingerprint, &doc, Status::Proposed.tag())?;
        if !known.contains(&s.fingerprint) {
            store.record_automation_audit(
                "discovered",
                "miner",
                None,
                Some(id),
                &s.draft.name,
                "awaiting_review",
                &json!({
                    "kind": s.kind,
                    "evidence": s.evidence,
                    "support": s.support,
                    "days": s.days,
                    "confidence": s.precision,
                }),
            )?;
        }
    }
    pending(rt, store, now)
}

/// The persisted half of a suggestion.
///
/// Separate from [`Suggestion`] because the id and the status belong to the store's own columns,
/// and writing them into the document as well would let the two disagree about what was decided.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Stored {
    kind: String,
    draft: Automation,
    support: usize,
    days: usize,
    precision: f32,
    evidence: String,
    /// What the reviewer wrote. Empty until a review has happened.
    #[serde(default)]
    review_notes: String,
    #[serde(default)]
    spoken: String,
}

/// What a routine would have done, for a household or a reviewer to read.
///
/// Separate from [`pending`] because it is a month of replay per routine and the offer path wants
/// it for one, not for all of them.
pub fn replay(
    rt: &Runtime,
    store: &Store,
    draft: &Automation,
    now: i64,
) -> Result<crate::house::backtest::Backtest> {
    crate::house::backtest::run(rt, store, draft, now - WINDOW_DAYS * 86_400, now)
}

/// Everything currently worth asking about.
pub fn pending(rt: &Runtime, store: &Store, now: i64) -> Result<Vec<Suggestion>> {
    let mut out = Vec::new();
    for row in store.suggestions()? {
        let Some(suggestion) = read(&row) else {
            continue;
        };
        if !suggestion.pending(now, row.until) {
            continue;
        }
        // Only offered while it could still be built. Devices get removed, and asking about a
        // rule that would be refused the moment it was accepted is worse than not asking.
        if !rt.check_automation(&suggestion.draft).is_empty() {
            store.forget_suggestion(suggestion.id)?;
            continue;
        }
        out.push(suggestion);
    }
    Ok(out)
}

/// Routines the reviewer has not looked at yet.
///
/// Held ones come back too, so a routine parked for want of evidence is re-judged once the
/// evidence has moved rather than staying parked forever.
pub fn awaiting_review(rt: &Runtime, store: &Store) -> Result<Vec<Suggestion>> {
    let mut out = Vec::new();
    for row in store.suggestions()? {
        let Some(suggestion) = read(&row) else {
            continue;
        };
        if !matches!(suggestion.review, Review::Pending | Review::Held) {
            continue;
        }
        if suggestion.status != Status::Proposed {
            continue;
        }
        // Nothing goes to a reviewer that could not be installed anyway — reviewing a routine
        // naming a device that has gone is a question with no useful answer.
        if !rt.check_automation(&suggestion.draft).is_empty() {
            store.forget_suggestion(suggestion.id)?;
            continue;
        }
        out.push(suggestion);
    }
    Ok(out)
}

/// Record what the reviewer decided, applying an amendment if it made one.
///
/// The amended draft is validated before it is stored, so an amendment that would produce a rule
/// core would refuse is itself refused — the same boundary every other author crosses.
pub fn record_review(
    rt: &Runtime,
    store: &Store,
    id: i64,
    verdict: &Verdict,
) -> Result<Review, String> {
    let row = store
        .suggestions()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|r| r.id == id)
        .ok_or_else(|| format!("no routine {id}"))?;
    let mut suggestion = read(&row).ok_or("that routine cannot be read")?;

    let review = match verdict.verdict.as_str() {
        "approve" | "approved" => Review::Approved,
        "amend" | "amended" => Review::Amended,
        "reject" | "rejected" => Review::Rejected,
        "hold" | "held" => Review::Held,
        other => {
            return Err(format!(
                "`{other}` is not a verdict — approve, amend, reject or hold"
            ));
        }
    };

    if review == Review::Amended {
        let amendment = verdict
            .amend
            .as_ref()
            .ok_or("an amended routine has to say what changed")?;
        let amended = amendment.apply(&suggestion.draft)?;
        let problems = rt.check_automation(&amended);
        if !problems.is_empty() {
            return Err(format!(
                "that amendment would not run: {}",
                problems.join("; ")
            ));
        }
        suggestion.draft = amended;
    }

    // An approved or amended routine has to have something to say, because the voice path has
    // no UI to fall back on. Refused here rather than papered over at speaking time.
    if review.offerable() && verdict.spoken.trim().is_empty() {
        return Err("an approved routine needs a sentence to say when offering it".into());
    }

    let name = suggestion.draft.name.clone();
    let doc = serde_json::to_string(&Stored {
        kind: suggestion.kind.to_string(),
        draft: suggestion.draft,
        support: suggestion.support,
        days: suggestion.days,
        precision: suggestion.precision,
        evidence: suggestion.evidence,
        review_notes: verdict.notes.trim().to_string(),
        spoken: verdict.spoken.trim().to_string(),
    })
    .map_err(|e| e.to_string())?;

    store
        .set_suggestion_review(id, &doc, review.tag(), &verdict.notes)
        .map_err(|e| e.to_string())?;
    if let Err(e) = store.record_automation_audit(
        "reviewed",
        "reviewer",
        None,
        Some(id),
        &name,
        review.tag(),
        &json!({
            "verdict": verdict.verdict,
            "notes": verdict.notes,
            "spoken": verdict.spoken,
            "amended": verdict.amend.is_some(),
        }),
    ) {
        tracing::error!("automation audit: could not record review: {e:#}");
    }
    Ok(review)
}

/// One stored row, as a [`Suggestion`]. `None` for a row this build cannot read.
fn read(row: &crate::house::store::StoredSuggestion) -> Option<Suggestion> {
    let stored = serde_json::from_str::<Stored>(&row.doc).ok()?;
    Some(Suggestion {
        id: row.id,
        kind: detector_name(&stored.kind),
        fingerprint: row.fingerprint.clone(),
        draft: stored.draft,
        support: stored.support,
        days: stored.days,
        precision: stored.precision,
        evidence: stored.evidence,
        status: Status::parse(&row.status),
        review: Review::parse(&row.review),
        review_notes: stored.review_notes,
        spoken: stored.spoken,
    })
}

/// Detector names are `&'static str` in memory and text on disk. Mapping back through a known
/// list keeps an unrecognized name — an older or newer build's detector — from becoming a leak.
fn detector_name(stored: &str) -> &'static str {
    const KNOWN: [&str; 6] = [
        "sensor_to_load",
        "load_off_when_empty",
        "time_of_day",
        "co_occurrence",
        "proposed",
        "initial_setup",
    ];
    KNOWN
        .iter()
        .find(|k| **k == stored)
        .copied()
        .unwrap_or("unknown")
}

/// Hold a floorplan-derived initial setup idea for installer approval.
///
/// This deliberately does not claim the household already follows the routine: unlike mined
/// suggestions, its evidence is spatial/design reasoning. Core still performs the same contract,
/// conflict, history, and world-model preflight and stores the result in the same durable review
/// queue. Nothing is activated here; only [`crate::api::accept_suggestion`] may cross that line.
pub fn stage_initial_setup(
    rt: &Runtime,
    store: &Store,
    mut draft: Automation,
    why: &str,
    now: i64,
) -> Result<(Suggestion, Verification), String> {
    draft.id = 0;
    draft.created_by = "ai".into();
    draft.runs = 0;
    draft.last_run = None;
    draft.enabled = true;

    // Geometry can justify convenience, not access or climate policy. Keep those out of this
    // particular queue even if their device contracts are valid; a resident may still author
    // them deliberately through the ordinary editor/assistant flow.
    for action in &draft.actions {
        match action {
            Action::Device { binding, .. } => {
                let kind = rt
                    .project
                    .binding(*binding)
                    .map(|binding| binding.proxy_type.as_str())
                    .unwrap_or_default();
                if matches!(kind, "lock" | "thermostat") {
                    return Err(format!(
                        "initial floor-plan setup does not infer {kind} behavior"
                    ));
                }
            }
            Action::Room { command, .. }
                if !matches!(
                    command.as_str(),
                    "all_lights_on" | "all_lights_off" | "dim_up" | "dim_down"
                ) =>
            {
                return Err(format!(
                    "initial floor-plan setup cannot infer the room command `{command}`"
                ));
            }
            Action::Room { .. } => {}
            Action::Notify(_) => {
                return Err("initial floor-plan setup does not infer notifications".into());
            }
        }
    }

    let verification = verify(rt, Some(store), &draft, now);
    if !verification.ok {
        return Err(verification.problems.join("; "));
    }
    if !verification.conflicts.is_empty() {
        return Err(format!(
            "would fight enabled rule{} {}",
            if verification.conflicts.len() == 1 {
                ""
            } else {
                "s"
            },
            verification.conflicts.join(", ")
        ));
    }
    let fingerprint = fingerprint(&draft);
    if let Some(row) = store
        .suggestions()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|row| row.fingerprint == fingerprint)
    {
        return Err(format!("already {} / {}", row.status, row.review));
    }

    let evidence = why.trim();
    if evidence.is_empty() {
        return Err("the proposal needs a short reason tied to the house layout".into());
    }
    let warning_note = if verification.warnings.is_empty() {
        "Core verified its device contracts and world-model simulation.".to_string()
    } else {
        format!(
            "Core verified it with advisory notes: {}",
            verification.warnings.join(" · ")
        )
    };
    let spoken = format!("Would you like me to add {}?", draft.name);
    let doc = serde_json::to_string(&Stored {
        kind: "initial_setup".into(),
        draft: draft.clone(),
        support: 0,
        days: 0,
        precision: 1.0,
        evidence: evidence.to_string(),
        review_notes: warning_note.clone(),
        spoken: spoken.clone(),
    })
    .map_err(|e| e.to_string())?;
    let id = store
        .save_suggestion(&fingerprint, &doc, Status::Proposed.tag())
        .map_err(|e| e.to_string())?;
    store
        .set_suggestion_review(id, &doc, Review::Approved.tag(), &warning_note)
        .map_err(|e| e.to_string())?;

    let suggestion = Suggestion {
        id,
        kind: "initial_setup",
        fingerprint,
        draft,
        support: 0,
        days: 0,
        precision: 1.0,
        evidence: evidence.to_string(),
        status: Status::Proposed,
        review: Review::Approved,
        review_notes: warning_note,
        spoken,
    };
    store
        .record_automation_audit(
            "proposed",
            "initial_setup_ai",
            None,
            Some(id),
            &suggestion.draft.name,
            verification.status,
            &json!({ "because": suggestion.evidence, "verification": verification }),
        )
        .map_err(|e| e.to_string())?;
    Ok((suggestion, verification))
}

/// Replace the document behind a pending suggestion without activating it.
///
/// The installer review queue is the safety boundary: both a hand edit and an AI-requested
/// change come back here, are checked against the *current* project, and remain a proposed row.
/// Accepting the suggestion is still the only operation that can install the resulting rule.
pub fn revise_suggestion(
    rt: &Runtime,
    store: &Store,
    id: i64,
    mut draft: Automation,
    note: &str,
    source: &str,
    now: i64,
) -> Result<(Suggestion, Verification), String> {
    let row = store
        .suggestions()
        .map_err(|error| error.to_string())?
        .into_iter()
        .find(|row| row.id == id)
        .ok_or_else(|| format!("no suggestion {id}"))?;
    let mut suggestion = read(&row).ok_or("that suggestion cannot be read")?;
    if suggestion.status != Status::Proposed || !suggestion.review.offerable() {
        return Err(format!("suggestion {id} is not waiting for an installer"));
    }

    draft.id = 0;
    draft.created_by = if source == "ai" { "ai" } else { "ui" }.into();
    draft.runs = 0;
    draft.last_run = None;
    if draft.name.trim().is_empty() {
        return Err("a routine needs a name".into());
    }
    draft.name = draft.name.trim().to_string();

    // AI changes to an initial floor-plan proposal keep the same low-risk policy as generation.
    // An installer can still deliberately author other behavior in the ordinary rule editor.
    if source == "ai" && suggestion.kind == "initial_setup" {
        for action in &draft.actions {
            match action {
                Action::Device { binding, .. } => {
                    let kind = rt
                        .project
                        .binding(*binding)
                        .map(|binding| binding.proxy_type.as_str())
                        .unwrap_or_default();
                    if matches!(kind, "lock" | "thermostat") {
                        return Err(format!(
                            "initial floor-plan setup does not infer {kind} behavior"
                        ));
                    }
                }
                Action::Room { command, .. }
                    if !matches!(
                        command.as_str(),
                        "all_lights_on" | "all_lights_off" | "dim_up" | "dim_down"
                    ) =>
                {
                    return Err(format!(
                        "initial floor-plan setup cannot infer the room command `{command}`"
                    ));
                }
                Action::Room { .. } => {}
                Action::Notify(_) => {
                    return Err("initial floor-plan setup does not infer notifications".into());
                }
            }
        }
    }

    let verification = verify(rt, Some(store), &draft, now);
    if !verification.ok {
        return Err(verification.problems.join("; "));
    }
    if !verification.conflicts.is_empty() {
        return Err(format!(
            "would fight enabled rule{} {}",
            if verification.conflicts.len() == 1 {
                ""
            } else {
                "s"
            },
            verification.conflicts.join(", ")
        ));
    }

    let requested = note.trim();
    let verification_note = if verification.warnings.is_empty() {
        "Core re-verified its device contracts and world-model simulation.".to_string()
    } else {
        format!(
            "Core re-verified it with advisory notes: {}",
            verification.warnings.join(" · ")
        )
    };
    let review_notes = if requested.is_empty() {
        verification_note
    } else {
        format!(
            "{} revision: {} {}",
            if source == "ai" { "AI" } else { "Installer" },
            requested,
            verification_note
        )
    };
    let spoken = format!("Would you like me to add {}?", draft.name);
    let doc = serde_json::to_string(&Stored {
        kind: suggestion.kind.to_string(),
        draft: draft.clone(),
        support: suggestion.support,
        days: suggestion.days,
        precision: suggestion.precision,
        evidence: suggestion.evidence.clone(),
        review_notes: review_notes.clone(),
        spoken: spoken.clone(),
    })
    .map_err(|error| error.to_string())?;
    let changed = store
        .set_suggestion_review(id, &doc, Review::Amended.tag(), &review_notes)
        .map_err(|error| error.to_string())?;
    if !changed {
        return Err(format!("no suggestion {id}"));
    }

    suggestion.draft = draft;
    suggestion.review = Review::Amended;
    suggestion.review_notes = review_notes;
    suggestion.spoken = spoken;
    store
        .record_automation_audit(
            "revised",
            if source == "ai" { "assistant" } else { "ui" },
            None,
            Some(id),
            &suggestion.draft.name,
            verification.status,
            &json!({ "request": requested, "verification": verification }),
        )
        .map_err(|error| error.to_string())?;
    Ok((suggestion, verification))
}

// ---------------------------------------------------------------------------------------
// The candidate set
// ---------------------------------------------------------------------------------------

/// Bindings grouped by the room they are in.
///
/// This is the whole defense against spurious correlation: two things in one room plausibly
/// relate, and two things in different rooms mostly do not. A statistical test cannot tell the
/// difference. A floor plan can.
fn rooms_with_bindings(rt: &Runtime) -> Vec<(RoomId, Vec<Candidate>)> {
    rt.project
        .rooms
        .iter()
        .map(|room| {
            let bindings: Vec<Candidate> = room
                .bindings
                .iter()
                .filter_map(|id| {
                    let b = rt.project.binding(*id)?;
                    Some(Candidate {
                        binding: *id,
                        name: b.name.clone(),
                        proxy: b.proxy_type.clone(),
                        kind: rt
                            .contract_of(*id)
                            .and_then(|c| c.cap("kind").as_str().map(str::to_string))
                            .unwrap_or_default(),
                    })
                })
                .collect();
            (room.id, bindings)
        })
        .filter(|(_, bindings)| bindings.len() > 1)
        .collect()
}

#[derive(Debug, Clone)]
struct Candidate {
    binding: BindingId,
    name: String,
    proxy: String,
    /// A sensor's `kind` capability — `motion`, `occupancy`, `temperature`. Empty for anything
    /// that is not a sensor.
    kind: String,
}

impl Candidate {
    /// Whether this reports people being in the room.
    fn is_presence(&self) -> bool {
        self.proxy == "sensor" && matches!(self.kind.as_str(), "motion" | "occupancy")
    }

    /// Whether this is something you switch on and off.
    fn is_load(&self) -> bool {
        matches!(self.proxy.as_str(), "light" | "switch")
    }

    /// The state key that means "this is on".
    ///
    /// `on` for both a switch and a light: a light's is maintained by core from its level, which
    /// is declared `truthy_of = "level"` in the contract. That is the reason this detector does
    /// not have to know that a dimmer at 0% is off.
    fn on_key(&self) -> &'static str {
        "on"
    }
}

/// The house's weather binding, if it has one.
///
/// Not a room member — weather is outside, and putting it in a room to make the detectors see it
/// would be a lie about the house. Found once and offered to the detectors as a *condition* source,
/// which is what it actually is: nobody automates the weather, they automate around it.
fn weather_binding(rt: &Runtime) -> Option<BindingId> {
    rt.project
        .bindings
        .iter()
        .find(|b| b.proxy_type == "weather")
        .map(|b| b.id)
}

/// Was it cold, or wet, when this happened?
///
/// The condition a habit turns out to have been about, far more often than the clock. "They warm
/// the house when they get in" is usually "they warm the house when they get in *and it is cold*",
/// and a routine without that half fires every mild evening in May.
fn weather_at(
    store: &Store,
    weather: BindingId,
    at: i64,
    since: i64,
) -> (Option<f64>, Option<bool>) {
    let temperature = store
        .value_at(weather, "temperature_c", at, since)
        .ok()
        .flatten()
        .and_then(|v| v.as_f64());
    let raining = store
        .value_at(weather, "raining", at, since)
        .ok()
        .flatten()
        .and_then(|v| v.as_bool());
    (temperature, raining)
}

/// A weather condition worth attaching to a routine, if the occasions share one.
///
/// Returns a condition and the words for it. Only fires when the habit is *consistently* in one
/// kind of weather and the house saw the other kind too — otherwise "it was always cold" is just a
/// fact about the month rather than something the household was responding to.
fn weather_condition(
    store: &Store,
    weather: BindingId,
    hits: &[i64],
    all_occasions: &[i64],
    since: i64,
) -> Option<(Condition, String)> {
    if hits.len() < MIN_SUPPORT {
        return None;
    }
    let temps: Vec<f64> = hits
        .iter()
        .filter_map(|at| weather_at(store, weather, *at, since).0)
        .collect();
    if temps.len() < hits.len() {
        return None; // not enough weather recorded to say anything
    }

    // The habit's warmest occasion, against the house's own range. A habit that only ever happened
    // below 12° in a month that reached 22° is a habit about the cold.
    let habit_max = temps.iter().copied().fold(f64::MIN, f64::max);
    let seen: Vec<f64> = all_occasions
        .iter()
        .filter_map(|at| weather_at(store, weather, *at, since).0)
        .collect();
    let overall_max = seen.iter().copied().fold(f64::MIN, f64::max);

    // At least five degrees of headroom, or it is not a distinction the household was drawing.
    if overall_max - habit_max < 5.0 {
        return None;
    }
    let threshold = (habit_max + 2.0).round();
    Some((
        Condition::State {
            binding: weather,
            key: "temperature_c".into(),
            op: Cmp::Lt,
            value: json!(threshold),
        },
        format!("and only when it was below about {threshold}°"),
    ))
}

// ---------------------------------------------------------------------------------------
// Detector 1 — a sensor and a load
// ---------------------------------------------------------------------------------------

/// "The hall light goes on when the hall sensor trips, and off a few minutes after it clears."
///
/// The half worth having is the *off*. Nobody knows what the delay should be; a person guessing
/// picks a round number; history knows the actual gap between the last movement and somebody
/// reaching for the switch. That number is the reason to mine this rather than offer a template.
fn sensor_to_load(
    rt: &Runtime,
    store: &Store,
    room: RoomId,
    bindings: &[Candidate],
    since: i64,
    out: &mut Vec<Suggestion>,
) -> Result<usize> {
    let sensors: Vec<&Candidate> = bindings.iter().filter(|c| c.is_presence()).collect();
    let loads: Vec<&Candidate> = bindings.iter().filter(|c| c.is_load()).collect();
    let mut considered = 0;

    for sensor in &sensors {
        let trips = store.reached(sensor.binding, "detected", &json!(true), since)?;
        let clears = store.reached(sensor.binding, "detected", &json!(false), since)?;
        if trips.len() < MIN_SUPPORT {
            continue;
        }

        for load in &loads {
            considered += 1;
            let ons = store.reached_by_person(load.binding, load.on_key(), &json!(true), since)?;
            let offs =
                store.reached_by_person(load.binding, load.on_key(), &json!(false), since)?;

            // How often a trip was followed by somebody turning the load on.
            let hits: Vec<i64> = trips
                .iter()
                .copied()
                .filter(|t| {
                    ons.iter()
                        .any(|on| *on >= *t && *on - *t <= RESPONSE_SECONDS)
                })
                .collect();
            let precision = hits.len() as f32 / trips.len() as f32;
            if seen_enough(&hits, precision) {
                // Was the habit actually about the weather? Very often it is, and a routine
                // without that half fires on every mild evening the household did nothing.
                let weather = weather_binding(rt)
                    .and_then(|w| weather_condition(store, w, &hits, &trips, since));

                let mut conditions = vec![
                    // Only when it is not already on. Without this the rule fights anybody who
                    // dimmed it by hand: they set it to 20%, the sensor trips again, and it
                    // jumps back to full.
                    Condition::State {
                        binding: load.binding,
                        key: load.on_key().into(),
                        op: Cmp::Eq,
                        value: json!(false),
                    },
                ];
                if let Some((condition, _)) = &weather {
                    conditions.push(condition.clone());
                }
                let qualifier = weather
                    .as_ref()
                    .map(|(_, words)| format!(" {words}"))
                    .unwrap_or_default();

                let rule = Automation {
                    id: 0,
                    name: format!("{} when {} sees someone", load.name, sensor.name),
                    enabled: true,
                    triggers: vec![Trigger::State {
                        binding: sensor.binding,
                        key: "detected".into(),
                        to: Some(json!(true)),
                        op: Cmp::Eq,
                    }],
                    conditions,
                    actions: vec![Action::Device {
                        binding: load.binding,
                        command: "on".into(),
                        args: Default::default(),
                    }],
                    created_by: "suggested".into(),
                    runs: 0,
                    last_run: None,
                };
                let evidence = format!(
                    "{} went on within a minute of {} reporting movement {} times out of {}{qualifier}",
                    load.name,
                    sensor.name,
                    hits.len(),
                    trips.len()
                );
                push(
                    rt,
                    out,
                    "sensor_to_load",
                    rule,
                    hits.len(),
                    &hits,
                    precision,
                    evidence,
                );
            }

            // The companion rule: how long after the room went quiet did somebody switch it off?
            let gaps: Vec<(i64, i64)> = offs
                .iter()
                .filter_map(|off| {
                    let last_clear = clears.iter().rev().find(|c| *c <= off)?;
                    // A trip in between means the room was not empty for that whole gap, so this
                    // tells us nothing about how long people wait.
                    if trips.iter().any(|t| t > last_clear && t < off) {
                        return None;
                    }
                    Some((*off, off - last_clear))
                })
                .filter(|(_, gap)| *gap > 0 && *gap < 4 * 3600)
                .collect();

            if gaps.len() < MIN_SUPPORT {
                continue;
            }
            let waits: Vec<i64> = gaps.iter().map(|(_, gap)| *gap).collect();
            // Rounded to something a person would have chosen, so the rule reads as a decision
            // rather than as the output of a regression.
            let wait = round_duration(median(&waits));
            let hits: Vec<i64> = gaps.iter().map(|(at, _)| *at).collect();
            let precision = gaps.len() as f32 / offs.len().max(1) as f32;
            if !seen_enough(&hits, precision) {
                continue;
            }
            let rule = Automation {
                id: 0,
                name: format!("{} off when {} empties", load.name, room_title(rt, room)),
                enabled: true,
                triggers: vec![Trigger::StateFor {
                    binding: sensor.binding,
                    key: "detected".into(),
                    to: json!(false),
                    for_seconds: wait as u32,
                }],
                conditions: vec![Condition::State {
                    binding: load.binding,
                    key: load.on_key().into(),
                    op: Cmp::Eq,
                    value: json!(true),
                }],
                actions: vec![Action::Device {
                    binding: load.binding,
                    command: "off".into(),
                    args: Default::default(),
                }],
                created_by: "suggested".into(),
                runs: 0,
                last_run: None,
            };
            let evidence = format!(
                "{} is usually switched off about {} after {} goes quiet — {} times",
                load.name,
                spoken_gap(wait),
                sensor.name,
                gaps.len()
            );
            push(
                rt,
                out,
                "load_off_when_empty",
                rule,
                gaps.len(),
                &hits,
                precision,
                evidence,
            );
        }
    }
    Ok(considered)
}

// ---------------------------------------------------------------------------------------
// Detector 2 — the same thing at the same time
// ---------------------------------------------------------------------------------------

/// "The porch light goes on around sunset." Or at 07:10 on weekdays, which is a different rule.
///
/// Fits the timestamps twice — once against a fixed clock time, once against an offset from
/// sunrise or sunset — and keeps whichever is tighter. That comparison is the whole value here: a
/// habit that tracks the sun looks like a *drifting* clock time, and a rule pinned to the clock
/// is two hours wrong six months later.
fn time_of_day_habit(
    rt: &Runtime,
    store: &Store,
    bindings: &[Candidate],
    since: i64,
    now: i64,
    out: &mut Vec<Suggestion>,
) -> Result<usize> {
    let mut considered = 0;
    let (lat, lon) = rt.project.position();
    let tz = crate::house::sun::tz_minutes();
    let window_days = ((now - since) / 86_400).max(1) as usize;

    for candidate in bindings.iter().filter(|c| c.is_load()) {
        for (value, command) in [(json!(true), "on"), (json!(false), "off")] {
            considered += 1;
            let times =
                store.reached_by_person(candidate.binding, candidate.on_key(), &value, since)?;
            if times.len() < MIN_SUPPORT {
                continue;
            }

            // Weekdays and weekends are usually two habits wearing one average. Split, and take
            // whichever half holds up, rather than fitting a mean that describes neither.
            for (days, label) in [
                (vec![1u8, 2, 3, 4, 5], "on weekdays"),
                (vec![0u8, 6], "at weekends"),
                (vec![], "every day"),
            ] {
                let subset: Vec<i64> = times
                    .iter()
                    .copied()
                    .filter(|t| days.is_empty() || days.contains(&weekday_of(*t, tz)))
                    .collect();
                let hit_days = distinct_days(&subset, tz);
                if subset.len() < MIN_SUPPORT || hit_days < MIN_DAYS {
                    continue;
                }

                let clock: Vec<f64> = subset
                    .iter()
                    .map(|t| minutes_of_day(*t, tz) as f64)
                    .collect();
                let clock_spread = spread(&clock);

                // The same timestamps, measured as an offset from that day's sunset or sunrise.
                let solar: Option<(SunEvent, Vec<f64>)> = if rt.project.has_position() {
                    let event = if command == "on" {
                        SunEvent::Sunset
                    } else {
                        SunEvent::Sunrise
                    };
                    let offsets: Vec<f64> = subset
                        .iter()
                        .filter_map(|t| {
                            let day = crate::house::sun::times(lat, lon, *t, tz);
                            let reference = day.get(event)? as f64;
                            let mut diff = minutes_of_day(*t, tz) as f64 - reference;
                            // Nearest, so something just after midnight is not "1400 minutes
                            // after sunset".
                            if diff > 720.0 {
                                diff -= 1440.0;
                            }
                            if diff < -720.0 {
                                diff += 1440.0;
                            }
                            Some(diff)
                        })
                        .collect();
                    (offsets.len() == subset.len()).then_some((event, offsets))
                } else {
                    None
                };

                // A clear win, not a tie broken arbitrarily: a quarter tighter, or it stays on
                // the clock. "At 07:00" is easier to read than "82 minutes after sunrise" and
                // should not be given up for a rounding difference.
                let solar_spread = solar.as_ref().map(|(_, offsets)| spread(offsets));
                let sun_wins = solar_spread.is_some_and(|s| s < clock_spread * 0.75);
                let tightest = if sun_wins {
                    solar_spread.unwrap_or(f64::MAX)
                } else {
                    clock_spread
                };
                if tightest > HABIT_TOLERANCE_MINUTES {
                    continue;
                }

                // Of the days it could have happened on, how many did it? A habit that holds
                // four days in thirty is not a habit, however tightly those four cluster.
                let eligible = if days.is_empty() {
                    window_days
                } else {
                    (window_days * days.len() / 7).max(1)
                };
                let precision = hit_days as f32 / eligible as f32;
                if precision < MIN_PRECISION {
                    continue;
                }

                let (trigger, when) = match (&solar, sun_wins) {
                    (Some((event, offsets)), true) => {
                        let offset = median_f(offsets).round() as i32;
                        (
                            Trigger::Sun {
                                event: *event,
                                offset,
                                days: days.clone(),
                            },
                            match event {
                                SunEvent::Sunset => "around sunset".to_string(),
                                SunEvent::Sunrise => "around sunrise".to_string(),
                            },
                        )
                    }
                    _ => {
                        let minute = median_f(&clock).round() as u32 % (24 * 60);
                        let at = format!("{:02}:{:02}", minute / 60, minute % 60);
                        (
                            Trigger::Time {
                                at: at.clone(),
                                days: days.clone(),
                            },
                            format!("at about {at}"),
                        )
                    }
                };

                let rule = Automation {
                    id: 0,
                    name: format!("{} {command} {when}", candidate.name),
                    enabled: true,
                    triggers: vec![trigger],
                    conditions: Vec::new(),
                    actions: vec![Action::Device {
                        binding: candidate.binding,
                        command: command.into(),
                        args: Default::default(),
                    }],
                    created_by: "suggested".into(),
                    runs: 0,
                    last_run: None,
                };
                let evidence = format!(
                    "you turned {} {command} {when} on {hit_days} of the last {eligible} days {label}",
                    candidate.name
                );
                push(
                    rt,
                    out,
                    "time_of_day",
                    rule,
                    subset.len(),
                    &subset,
                    precision,
                    evidence,
                );
                // One rule per device and direction: having found the weekday pattern, the
                // every-day one is the same habit described worse.
                break;
            }
        }
    }
    Ok(considered)
}

// ---------------------------------------------------------------------------------------
// Detector 3 — two things that happen together
// ---------------------------------------------------------------------------------------

/// "You turn the lamp off when the television goes on, in the evenings."
///
/// The architecture document's own example. Which one is the trigger is decided by direction of
/// intent rather than by the numbers: a television leads and a lamp follows, because nobody turns
/// a lamp off in order to make the TV come on. Letting a correlation pick the direction produces
/// a rule that is right half the time by coincidence.
fn co_occurrence(
    rt: &Runtime,
    store: &Store,
    bindings: &[Candidate],
    since: i64,
    out: &mut Vec<Suggestion>,
) -> Result<usize> {
    let mut considered = 0;
    let tz = crate::house::sun::tz_minutes();

    for lead in bindings {
        if !matches!(lead.proxy.as_str(), "tv" | "media_player") {
            continue;
        }
        let lead_key = if lead.proxy == "tv" { "on" } else { "playing" };
        let starts = store.reached(lead.binding, lead_key, &json!(true), since)?;
        if starts.len() < MIN_SUPPORT {
            continue;
        }

        for follow in bindings.iter().filter(|c| c.is_load()) {
            for (value, command) in [(json!(false), "off"), (json!(true), "on")] {
                considered += 1;
                let responses =
                    store.reached_by_person(follow.binding, follow.on_key(), &value, since)?;

                let hits: Vec<i64> = starts
                    .iter()
                    .copied()
                    .filter(|s| {
                        responses
                            .iter()
                            .any(|r| *r >= *s && *r - *s <= RESPONSE_SECONDS * 2)
                    })
                    .collect();
                let precision = hits.len() as f32 / starts.len() as f32;
                if !seen_enough(&hits, precision) {
                    continue;
                }

                // When does this happen? If every instance was after dark, that is a condition
                // the rule needs — and one nobody would have thought to write by hand.
                let after_dark =
                    rt.project.has_position() && hits.iter().all(|t| is_dark(rt, *t, tz));
                let conditions = if after_dark {
                    vec![Condition::SunRange {
                        after: SunEvent::Sunset,
                        after_offset: 0,
                        before: SunEvent::Sunrise,
                        before_offset: 0,
                    }]
                } else {
                    Vec::new()
                };

                let rule = Automation {
                    id: 0,
                    name: format!("{} {command} when {} starts", follow.name, lead.name),
                    enabled: true,
                    triggers: vec![Trigger::State {
                        binding: lead.binding,
                        key: lead_key.into(),
                        to: Some(json!(true)),
                        op: Cmp::Eq,
                    }],
                    conditions,
                    actions: vec![Action::Device {
                        binding: follow.binding,
                        command: command.into(),
                        args: Default::default(),
                    }],
                    created_by: "suggested".into(),
                    runs: 0,
                    last_run: None,
                };
                let dark = if after_dark {
                    ", always after dark"
                } else {
                    ""
                };
                let evidence = format!(
                    "you turned {} {command} within two minutes of {} starting {} times out of {}{dark}",
                    follow.name,
                    lead.name,
                    hits.len(),
                    starts.len()
                );
                push(
                    rt,
                    out,
                    "co_occurrence",
                    rule,
                    hits.len(),
                    &hits,
                    precision,
                    evidence,
                );
                break;
            }
        }
    }
    Ok(considered)
}

// ---------------------------------------------------------------------------------------
// Closing the loop
// ---------------------------------------------------------------------------------------

/// How long after a rule acts a person's reversal still counts as undoing it.
///
/// Half a minute. Somebody walking in and immediately reaching for the switch is undoing the
/// rule; the same switch an hour later is just the evening going on.
pub const UNDO_GRACE_SECONDS: i64 = 30;

/// Fired often enough that the undo rate means something.
const MIN_FIRINGS_TO_JUDGE: i64 = 5;

/// A rule that keeps being reversed by hand.
#[derive(Debug, Clone, Serialize)]
pub struct Regret {
    pub automation: crate::house::automation::AutomationId,
    pub name: String,
    pub fired: i64,
    pub undone: i64,
    /// What to say about it: this is read by a person deciding whether to keep the rule.
    pub note: String,
}

/// Rules whose every firing is being reversed.
///
/// The cheapest quality signal in the system, and the honest answer to "what if a suggestion was
/// wrong": not better mining, but noticing and offering to stop. Anything above half is reported
/// — a rule undone half the time is a rule that is wrong half the time, and nobody set out to
/// automate a coin toss.
pub fn regrets(rt: &Runtime, store: &Store) -> Result<Vec<Regret>> {
    let mut out = Vec::new();
    for a in rt.automations() {
        let (fired, undone) = store.undo_rate(a.id, UNDO_GRACE_SECONDS)?;
        if fired < MIN_FIRINGS_TO_JUDGE || undone * 2 < fired {
            continue;
        }
        out.push(Regret {
            automation: a.id,
            name: a.name.clone(),
            fired,
            undone,
            note: format!(
                "undone by hand {undone} of the {fired} times it has run — worth changing or turning off"
            ),
        });
    }
    out.sort_by_key(|r| -r.undone);
    Ok(out)
}

// ---------------------------------------------------------------------------------------
// Shared judgement
// ---------------------------------------------------------------------------------------

/// Whether a pattern happened often enough, and across enough separate days.
///
/// The cheap half of the test, so a detector can skip building a draft it is going to throw away.
/// The precision half needs the draft — the bar depends on what the routine would touch — and lives
/// in [`push`], which is the one place every candidate passes through.
fn seen_enough(hits: &[i64], precision: f32) -> bool {
    hits.len() >= MIN_SUPPORT
        // The lowest bar any device gets. `push` raises it per routine.
        && precision >= MIN_PRECISION
        && distinct_days(hits, crate::house::sun::tz_minutes()) >= MIN_DAYS
}

/// Validate and record a candidate.
///
/// A draft core would refuse is dropped here rather than offered and then rejected on accept —
/// refuse at the boundary, the same rule the rest of the system follows.
fn push(
    rt: &Runtime,
    out: &mut Vec<Suggestion>,
    kind: &'static str,
    draft: Automation,
    support: usize,
    hits: &[i64],
    precision: f32,
    evidence: String,
) {
    // The bar this particular routine has to clear, which depends on what it would do. A lamp and
    // a lock are not the same bet, and one flat threshold for both is calibrated to neither.
    let floor = risk_floor(rt, &draft);
    if precision < floor {
        tracing::debug!(
            "dropped a {kind} candidate — {:.0}% is under the {:.0}% this routine needs",
            precision * 100.0,
            floor * 100.0
        );
        return;
    }

    let problems = rt.check_automation(&draft);
    if !problems.is_empty() {
        tracing::debug!(
            "dropped a {kind} candidate — {}",
            problems.join("; ")
        );
        return;
    }
    let fingerprint = fingerprint(&draft);
    // The same pattern can be reached twice in one run: a room with two sensors covering one
    // light. Keep the better-supported one rather than asking twice.
    if let Some(existing) = out.iter_mut().find(|s| s.fingerprint == fingerprint) {
        if support > existing.support {
            existing.support = support;
            existing.precision = precision;
            existing.evidence = evidence;
        }
        return;
    }
    out.push(Suggestion {
        id: 0,
        kind,
        fingerprint,
        draft,
        support,
        days: distinct_days(hits, crate::house::sun::tz_minutes()),
        precision,
        evidence,
        status: Status::Proposed,
        review: Review::Pending,
        review_notes: String::new(),
        spoken: String::new(),
    });
}

// ---------------------------------------------------------------------------------------
// Proposals: the model may propose, core must verify
// ---------------------------------------------------------------------------------------
//
// The detectors above find what they were written to look for. Pairwise, same-room, four shapes —
// and that is a ceiling, not a floor. They will never find a scene ("these five things always
// change together at nine"), a weather-conditioned habit, an absence pattern, or anything whose
// explanation lives outside the correlation.
//
// The fix is not more detectors. It is to let something that can *read a house* propose a
// candidate, and then hold that candidate to exactly the standard a detector's output is held to:
//
//     detector  ──> candidate ──┐
//                               ├──> core verifies the evidence ──> review ──> household
//     model     ──> candidate ──┘
//
// **Core computes the evidence, not the proposer.** A proposal arrives as a rule and a *claim*
// about the past; core checks the claim against history with the same SQL the detectors use, and
// drops the proposal if it does not hold. So the model gets the creativity and none of the
// arithmetic — it cannot assert a habit that did not happen, because the number in the evidence
// sentence is one core measured.
//
// Everything downstream is unchanged. A proposal that verifies is a `Suggestion` like any other:
// fingerprinted, review-gated, dismissible forever, and validated against the proxy contracts.

/// A routine something proposed, and the claim it makes about the past.
///
/// The claim is what makes this safe. Without it a proposal is a model's opinion about a house;
/// with it, the proposal is a hypothesis and core is the one that tests it.
#[derive(Debug, Clone, Deserialize)]
pub struct Proposal {
    /// Why this is being proposed, for the review pane. The proposer's reasoning, kept because it
    /// is often the most interesting thing about a cross-room or scene-shaped routine.
    #[serde(default)]
    pub because: String,
    /// The rule, in the flat shape the assistant already writes for `create_automation`.
    pub routine: crate::house::automation::DraftAutomation,
    /// The claim to check: this trigger's state reaching this value was followed by this other
    /// thing, this often. Core measures it; the proposer only says where to look.
    pub claim: Claim,
}

/// A checkable statement about what the household did.
///
/// Deliberately narrow. It is not "explain your reasoning" — it is a pointer at two things and a
/// window, which core can count. A proposer that cannot express its idea as a claim of this shape
/// does not get to make it, and that is the constraint doing the work.
#[derive(Debug, Clone, Deserialize)]
pub struct Claim {
    /// The device whose change is the occasion, as the proposer names it.
    pub when_device: String,
    #[serde(default)]
    pub when_key: Option<String>,
    #[serde(default)]
    pub when_becomes: Option<Value>,
    /// The device that followed, and how.
    pub then_device: String,
    #[serde(default)]
    pub then_key: Option<String>,
    #[serde(default)]
    pub then_becomes: Option<Value>,
    /// How long afterwards still counts as "followed". Bounded below.
    #[serde(default)]
    pub within_seconds: Option<i64>,
}

/// Why a proposal was turned away. Reported rather than swallowed: a proposer that keeps getting
/// refused for the same reason is a prompt that needs fixing, and it is invisible otherwise.
#[derive(Debug, Clone, Serialize)]
pub struct Refused {
    pub because: &'static str,
    pub detail: String,
}

/// What a rule would actually reach, read off the drawing.
///
/// Advisory and deterministic. It never predicts a person or a light level — it says which drawn
/// rooms the placed sensor and light geometry covers, which is a different question from
/// [`verify`]'s: a rule can be perfectly valid and still watch a corner of the hall nobody walks
/// through, and that is the failure nobody notices until the light stops coming on.
///
/// It used to read a second model of the house that sat beside the plan and could disagree with
/// it. There is one drawing now, so the reach comes off
/// [`crate::floorplan::Floorplan::covered_rooms`], which subtracts the walls by asking which rooms
/// are one open space rather than by tracing a ray against barrier objects a floorplan does not
/// have — a wall here is the edge two rooms share, and what sight passes through is the openings
/// in it.
///
/// **The keys are a contract.** The rule editor renders `observed_spaces`, `illuminated_spaces`
/// and `findings` straight onto the screen and the assistant is handed the same object, so this
/// shape is not free to change with the model behind it.
pub fn preview(rt: &Runtime, doc: &Value) -> Value {
    let plan = &rt.project.floorplan;
    if plan.is_empty() {
        return json!({ "ok": true, "observed_spaces": [], "illuminated_spaces": [],
            "findings": [{ "level": "info",
                "message": "No floorplan has been drawn yet, so spatial impact cannot be assessed." }] });
    }

    let triggers: Vec<BindingId> = doc
        .get("trigger")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|t| t.get("binding").and_then(Value::as_u64))
        .map(|id| id as BindingId)
        .collect();
    let mut targets: BTreeSet<BindingId> = BTreeSet::new();
    for action in doc
        .get("action")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        match action.get("kind").and_then(Value::as_str) {
            Some("device") => {
                if let Some(id) = action.get("binding").and_then(Value::as_u64) {
                    targets.insert(id as BindingId);
                }
            }
            // A room action is every light in the room, so the preview has to expand it or a rule
            // written the way people write them looks like it reaches nothing.
            Some("room") => {
                if let Some(id) = action.get("room").and_then(Value::as_u64)
                    && let Some(room) = rt.project.rooms.iter().find(|r| r.id == id as RoomId)
                {
                    targets.extend(room.bindings.iter().copied());
                }
            }
            _ => {}
        }
    }

    let mut findings = Vec::new();
    let observed = reached(
        rt,
        triggers,
        is_sensor,
        "a trigger",
        "detection",
        &mut findings,
    );
    let lit = reached(rt, targets, is_light, "controlled", "light", &mut findings);

    let missed: Vec<_> = observed.difference(&lit).cloned().collect();
    if !observed.is_empty() && !lit.is_empty() && !missed.is_empty() {
        findings.push(json!({"level": "warning", "spaces": missed,
            "message": "The controlled lights do not cover every space the triggering sensor observes."}));
    }
    json!({
        "ok": true,
        "observed_spaces": observed.into_iter().collect::<Vec<_>>(),
        "illuminated_spaces": lit.into_iter().collect::<Vec<_>>(),
        "findings": findings,
    })
}

/// The named rooms this set of bindings reaches, complaining about the ones that reach nothing.
///
/// Sensors and lights are the same walk twice over, differing in which bindings are worth looking
/// at and in two words of English, so they are one function rather than two loops that would come
/// to disagree about what counts as a warning.
///
/// The two warnings are the useful half of the whole preview. "It is a trigger and nobody has said
/// where it is" and "it is placed and nobody has said what it can see" are the two states in which
/// a rule looks finished and reaches nothing, and neither is visible anywhere else.
fn reached(
    rt: &Runtime,
    bindings: impl IntoIterator<Item = BindingId>,
    wanted: fn(&str) -> bool,
    role: &str,
    sense: &str,
    findings: &mut Vec<Value>,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for id in bindings {
        let Some(binding) = rt.project.binding(id) else {
            continue;
        };
        if !wanted(&binding.proxy_type) {
            continue;
        }
        if !rt.project.floorplan.placement.devices.contains_key(&id) {
            findings.push(json!({"level": "warning", "binding": id,
                "message": format!("{} is {role} but has no place on the floorplan.", binding.name)}));
            continue;
        }
        let rooms = rt.covers(id);
        if rooms.is_empty() {
            findings.push(json!({"level": "warning", "binding": id,
                "message": format!("{} has no configured {sense} coverage.", binding.name)}));
        }
        out.extend(rooms);
    }
    out
}

/// A substring rather than an exact match, because a proxy type is a driver author's word:
/// `occupancy_sensor`, `motion_sensor` and `sensor` are all the same thing to a preview, and a
/// preview that only recognized one of them would silently stop warning about the other two.
fn is_light(kind: &str) -> bool {
    kind.contains("light")
}
fn is_sensor(kind: &str) -> bool {
    kind.contains("sensor") || kind.contains("occupancy")
}

/// A consistent preflight for a rule, whether it was authored in the configurator, requested of
/// the assistant, or offered as a data-backed suggestion.
///
/// `ok` means the runtime can safely install the document. `advisory` is deliberately separate:
/// a new house may not have enough history to replay a perfectly reasonable hand-authored rule,
/// and an absent floor plan must not prevent a person from controlling their own home. Proposals
/// take the stricter path below and require evidence plus a plausible replay before review.
#[derive(Debug, Clone, Serialize)]
pub struct Verification {
    pub ok: bool,
    /// `verified`, `advisory`, or `invalid`.
    pub status: &'static str,
    /// Contract and runtime failures which make the rule impossible to install.
    pub problems: Vec<String>,
    /// Things worth a person's attention before enabling it, never hidden in a generic warning.
    pub warnings: Vec<String>,
    /// Other enabled rules that would pull the same target in the opposite direction.
    pub conflicts: Vec<String>,
    /// A replay of the recorded history when it exists.
    pub backtest: Option<crate::house::backtest::Backtest>,
    /// Advisory coverage read off the floorplan. It remains useful as `ok: true` even when
    /// nobody has drawn one — see [`preview`].
    pub spatial: Value,
}

/// Verify one stored-format rule without changing the project.
///
/// The result is intentionally complete enough to persist as an audit record. That makes a
/// later question — "why did we decide this rule was okay?" — answerable from the controller,
/// instead of depending on an assistant's transient text response.
pub fn verify(rt: &Runtime, store: Option<&Store>, draft: &Automation, now: i64) -> Verification {
    let problems = rt.check_automation(draft);
    let conflicts = conflicts(rt, draft);
    let mut warnings = conflicts
        .iter()
        .map(|name| format!("would fight the enabled rule `{name}`"))
        .collect::<Vec<_>>();
    let spatial = serde_json::to_value(draft)
        .map(|doc| {
            rt.project.world.preview_automation(
                &rt.project,
                rt.all_state(),
                &doc,
                Some(rt.automation_conditions_hold(draft)),
            )
        })
        .unwrap_or_else(|_| json!({ "findings": [] }));
    if let Some(findings) = spatial.get("findings").and_then(Value::as_array) {
        warnings.extend(findings.iter().filter_map(|f| {
            (f.get("level").and_then(Value::as_str) == Some("warning")).then(|| {
                f.get("message")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            })
        }));
    }

    let backtest = if problems.is_empty() {
        store.and_then(|store| match replay(rt, store, draft, now) {
            Ok(result) => {
                if let Some(reason) = result.plausible() {
                    warnings.push(format!("history replay: {reason}"));
                }
                if result.self_affecting {
                    warnings.push(
                        "history replay is an upper bound because this rule changes state it also reads"
                            .into(),
                    );
                }
                Some(result)
            }
            Err(e) => {
                warnings.push(format!("history replay was unavailable: {e}"));
                None
            }
        })
    } else {
        None
    };

    let status = if !problems.is_empty() {
        "invalid"
    } else if warnings.is_empty() {
        "verified"
    } else {
        "advisory"
    };
    Verification {
        ok: problems.is_empty(),
        status,
        problems,
        warnings,
        conflicts,
        backtest,
        spatial,
    }
}

/// Enabled rules that use the same trigger and command an overlapping physical load
/// incompatibly. Groups and room actions expand to their member bindings, so a rule addressing
/// `Kitchen lights` cannot silently fight another one addressing a bulb inside that group.
/// Trigger values are part of the identity: occupancy=true/on and occupancy=false/off are a
/// complementary pair, not a conflict.
pub fn conflicts(rt: &Runtime, draft: &Automation) -> Vec<String> {
    use std::collections::BTreeSet;

    #[derive(Clone, Debug, PartialEq)]
    enum Outcome {
        Off,
        On,
        Level(u8),
        Brighter,
        Dimmer,
    }

    let triggers_of = |automation: &Automation| -> BTreeSet<String> {
        automation
            .triggers
            .iter()
            .filter_map(|trigger| serde_json::to_string(trigger).ok())
            .collect()
    };
    let mine = triggers_of(draft);
    if mine.is_empty() {
        return Vec::new();
    }

    let expand_binding = |binding: u32| -> BTreeSet<u32> {
        let Some(record) = rt.project.binding(binding) else {
            return BTreeSet::new();
        };
        if !rt.is_group(record.device) {
            return BTreeSet::from([binding]);
        }
        rt.members_of(record.device)
            .into_iter()
            .flat_map(|device| rt.project.bindings_of(device).map(|member| member.id))
            .collect()
    };
    let outcome = |command: &str, args: &crate::driver::Args| -> Option<Outcome> {
        match command {
            "off" | "all_lights_off" => Some(Outcome::Off),
            "on" | "all_lights_on" => Some(Outcome::On),
            "set_level" => args
                .get("level")
                .and_then(Value::as_u64)
                .map(|level| match level {
                    0 => Outcome::Off,
                    value => Outcome::Level(value.min(100) as u8),
                }),
            "dim_up" => Some(Outcome::Brighter),
            "dim_down" => Some(Outcome::Dimmer),
            _ => None,
        }
    };
    let effects = |automation: &Automation| -> Vec<(BTreeSet<u32>, Outcome)> {
        automation
            .actions
            .iter()
            .filter_map(|action| match action {
                Action::Device {
                    binding,
                    command,
                    args,
                } => outcome(command, args).map(|value| (expand_binding(*binding), value)),
                Action::Room {
                    room,
                    command,
                    args,
                } => {
                    let value = outcome(command, args)?;
                    let targets = rt
                        .project
                        .room(*room)
                        .map(|record| {
                            record
                                .bindings
                                .iter()
                                .flat_map(|binding| expand_binding(*binding))
                                .collect::<BTreeSet<_>>()
                        })
                        .unwrap_or_default();
                    Some((targets, value))
                }
                // Says something, changes nothing, so it cannot contradict another rule.
                Action::Notify(_) => None,
            })
            .collect()
    };
    let incompatible = |left: &Outcome, right: &Outcome| match (left, right) {
        (Outcome::Off, Outcome::Off) | (Outcome::On, Outcome::On) => false,
        (Outcome::Level(a), Outcome::Level(b)) => a != b,
        (Outcome::Brighter, Outcome::Brighter) | (Outcome::Dimmer, Outcome::Dimmer) => false,
        // `on` preserves a fixture's last level, so pairing it with an explicit set_level is
        // deterministic; the level action is the final desired state rather than a fight.
        (Outcome::On, Outcome::Level(_)) | (Outcome::Level(_), Outcome::On) => false,
        _ => true,
    };
    let mine_effects = effects(draft);

    rt.automations()
        .iter()
        .filter(|existing| existing.enabled && !triggers_of(existing).is_disjoint(&mine))
        .filter(|existing| {
            let existing_effects = effects(existing);
            mine_effects.iter().any(|(mine_targets, mine_outcome)| {
                existing_effects
                    .iter()
                    .any(|(other_targets, other_outcome)| {
                        !mine_targets.is_disjoint(other_targets)
                            && incompatible(mine_outcome, other_outcome)
                    })
            })
        })
        .map(|a| a.name.clone())
        .collect()
}

/// Check a proposal against history and, if it holds up, store it for review.
///
/// Returns the stored suggestion, or why it was refused. The order of the checks is the order of
/// how cheap they are and how badly a caller wants to know: does it compile, is it already known,
/// does the claim hold, and would living with it be tolerable.
pub fn propose(
    rt: &Runtime,
    store: &Store,
    proposal: &Proposal,
    now: i64,
) -> std::result::Result<Suggestion, Refused> {
    let refuse = |because: &'static str, detail: String| Refused { because, detail };

    // 1. Does it name devices this house actually has?
    //
    //    Checked strictly and *before* compiling, because `compile` resolves names the way a
    //    spoken request is resolved — generously, on shared words, so that "kitchen lights" finds
    //    the kitchen's `Main Lights`. That generosity is right for a person and wrong for a
    //    machine: a proposer asking for `Porch Light` in a house with no porch would otherwise be
    //    handed `Hall Light` and never know, and every number downstream would be honest evidence
    //    for a routine about the wrong device.
    for named in proposal.routine.device_names() {
        crate::api::ai::resolve_device_exactly(rt, &named).map_err(|e| {
            refuse(
                "that routine does not fit this house",
                format!("`{named}`: {e}"),
            )
        })?;
    }

    // 2. Does it compile, and would it run?
    let draft = proposal
        .routine
        .compile(rt, None)
        .map_err(|e| refuse("that routine does not fit this house", e))?;
    let problems = rt.check_automation(&draft);
    if !problems.is_empty() {
        return Err(refuse("that routine would not run", problems.join("; ")));
    }
    if let Some(clash) = conflicts(rt, &draft).into_iter().next() {
        return Err(refuse(
            "that routine would fight an existing rule",
            format!("it conflicts with enabled rule `{clash}`"),
        ));
    }

    // 3. Has it been asked about before? A proposer re-suggesting something the household already
    //    turned down is the annoyance this whole design exists to avoid, and the fingerprint is
    //    the same one the detectors are keyed on — so a model cannot get around a dismissal by
    //    rediscovering it.
    let fingerprint = fingerprint(&draft);
    if let Ok(rows) = store.suggestions()
        && let Some(seen) = rows.iter().find(|r| r.fingerprint == fingerprint)
    {
        return Err(refuse(
            "that has been suggested before",
            format!("already {} / {}", seen.status, seen.review),
        ));
    }

    // 4. Does the claim describe *this* routine?
    //
    //    Without this a proposer could make a true claim about one pair of devices and attach a
    //    rule about another — and everything downstream would show the household real evidence
    //    for a routine that evidence says nothing about. The most dangerous shape of wrong there
    //    is, because every number on the screen is honest.
    let measured = measure(rt, store, &proposal.claim, now)
        .map_err(|e| refuse("the claim could not be checked", e))?;
    if !describes(&draft, measured.occasion, measured.response) {
        return Err(refuse(
            "the evidence is about different devices from the routine",
            "a claim has to be about the things the routine actually acts on".into(),
        ));
    }

    // 5. Does the claim hold? The load-bearing step: core measures, the proposer does not.
    if let Some(reason) = measured.falls_short() {
        return Err(refuse("the evidence does not hold up", reason));
    }

    // 6. Would living with it be tolerable? A claim can hold and the rule still be a nuisance,
    //    because the rule fires on occasions the claim never counted.
    let window = now - WINDOW_DAYS * 86_400;
    let backtest = crate::house::backtest::run(rt, store, &draft, window, now)
        .map_err(|e| refuse("it could not be replayed", e.to_string()))?;
    if let Some(reason) = backtest.plausible() {
        return Err(refuse(
            "replaying it against the last month says no",
            reason.into(),
        ));
    }

    let mut suggestion = Suggestion {
        id: 0,
        kind: "proposed",
        fingerprint: fingerprint.clone(),
        draft,
        support: measured.hits,
        days: measured.days,
        precision: measured.precision,
        // The proposer's words, with core's numbers. Never the proposer's numbers.
        evidence: measured.evidence.clone(),
        status: Status::Proposed,
        review: Review::Pending,
        review_notes: String::new(),
        spoken: String::new(),
    };

    let doc = serde_json::to_string(&Stored {
        kind: "proposed".into(),
        draft: suggestion.draft.clone(),
        support: suggestion.support,
        days: suggestion.days,
        precision: suggestion.precision,
        evidence: suggestion.evidence.clone(),
        review_notes: String::new(),
        spoken: String::new(),
    })
    .map_err(|e| refuse("it could not be stored", e.to_string()))?;
    let id = store
        .save_suggestion(&fingerprint, &doc, Status::Proposed.tag())
        .map_err(|e| refuse("it could not be stored", e.to_string()))?;
    suggestion.id = id;
    if let Err(e) = store.record_automation_audit(
        "proposed",
        "assistant",
        None,
        Some(id),
        &suggestion.draft.name,
        "verified",
        &json!({
            "because": proposal.because,
            "evidence": suggestion.evidence,
            "support": suggestion.support,
            "days": suggestion.days,
            "confidence": suggestion.precision,
            "backtest": backtest,
        }),
    ) {
        tracing::error!("automation audit: could not record proposal: {e:#}");
    }

    Ok(suggestion)
}

/// Whether a claim is about the same devices the routine acts on.
///
/// The trigger has to read the claim's occasion, and some action has to touch the claim's
/// response. Anything else is evidence for a different routine than the one being proposed.
fn describes(draft: &Automation, occasion: BindingId, response: BindingId) -> bool {
    let triggers_on = draft.triggers.iter().any(|t| match t {
        Trigger::State { binding, .. }
        | Trigger::StateFor { binding, .. }
        | Trigger::Event { binding, .. } => *binding == occasion,
        // A schedule reads nothing, so a claim about a device cannot be evidence for it. Time and
        // sun routines are the detectors' business, where the evidence *is* the timestamps.
        Trigger::Time { .. } | Trigger::Sun { .. } => false,
    });
    let acts_on = draft.actions.iter().any(|a| match a {
        Action::Device { binding, .. } => *binding == response,
        // A room command plausibly includes it; not worth refusing a scene over.
        Action::Room { .. } => true,
        Action::Notify(_) => false,
    });
    triggers_on && acts_on
}

/// What core measured about a claim.
struct Measured {
    hits: usize,
    opportunities: usize,
    days: usize,
    precision: f32,
    evidence: String,
    /// The bindings the claim turned out to be about, so the caller can check it is the same
    /// routine rather than trusting that it is.
    occasion: BindingId,
    response: BindingId,
    /// Whether the two things are in different rooms — a higher bar, because cross-room is where
    /// both the good anticipatory routines and the coincidences live.
    cross_room: bool,
}

impl Measured {
    /// Why this claim is not good enough, with the numbers that say so.
    ///
    /// The numbers are in the message rather than a level above it because this text is what a
    /// proposer gets back, and a proposer that is told only "it did not hold reliably enough" can
    /// do nothing but guess again. `held on 4 of 19 occasions` tells it the shape of its mistake —
    /// usually that the occasion it picked is far commoner than the response.
    fn falls_short(&self) -> Option<String> {
        if self.hits < MIN_SUPPORT {
            return Some(format!(
                "it only happened {} time(s) in the window, and {MIN_SUPPORT} is the floor",
                self.hits
            ));
        }
        if self.days < MIN_DAYS {
            return Some(format!(
                "it happened on {} separate day(s), and {MIN_DAYS} is the floor — \
                 {} times on one day is a session, not a habit",
                self.days, self.hits
            ));
        }
        // Cross-room needs to be visibly stronger, not merely allowed. The same-room prior the
        // detectors rely on is doing real work; a proposal that crosses rooms is giving that up
        // and has to pay for it in evidence.
        let floor = if self.cross_room { 0.85 } else { MIN_PRECISION };
        if self.precision < floor {
            return Some(format!(
                "it held on {} of {} occasions ({:.0}%), and {:.0}% is the floor{}",
                self.hits,
                self.opportunities,
                self.precision * 100.0,
                floor * 100.0,
                if self.cross_room {
                    " for a routine that crosses rooms"
                } else {
                    ""
                }
            ));
        }
        None
    }
}

/// Count what a claim asserts, over the mining window.
fn measure(
    rt: &Runtime,
    store: &Store,
    claim: &Claim,
    now: i64,
) -> std::result::Result<Measured, String> {
    let since = now - WINDOW_DAYS * 86_400;
    let within = claim
        .within_seconds
        .unwrap_or(RESPONSE_SECONDS)
        .clamp(1, 3600);

    // Strictly, not the way a spoken request is resolved.
    //
    // `resolve_device` is deliberately generous — it will find `Hall Light` from "kitchen lights"
    // on a shared word, because a person saying roughly the right thing should be understood. That
    // is exactly wrong here: a proposer naming a device this house does not have must be refused,
    // not quietly redirected at whatever was nearest. "Porch Light" becoming "Hall Light" is the
    // whole class of error this design exists to prevent.
    let occasion = crate::api::ai::resolve_device_exactly(rt, &claim.when_device)
        .map_err(|e| format!("`{}`: {e}", claim.when_device))?;
    let response = crate::api::ai::resolve_device_exactly(rt, &claim.then_device)
        .map_err(|e| format!("`{}`: {e}", claim.then_device))?;

    let occasion_key = claim
        .when_key
        .clone()
        .unwrap_or_else(|| default_key(rt, occasion));
    let response_key = claim
        .then_key
        .clone()
        .unwrap_or_else(|| default_key(rt, response));
    let occasion_value = claim.when_becomes.clone().unwrap_or(json!(true));
    let response_value = claim.then_becomes.clone().unwrap_or(json!(true));

    // The occasions, however caused — a sensor tripping or a rule acting are both fair occasions
    // for somebody to do something.
    let occasions = store
        .reached(occasion, &occasion_key, &occasion_value, since)
        .map_err(|e| e.to_string())?;
    // The responses, by a person only. That asymmetry is the whole of §7: a rule's own output is
    // not evidence that anybody wanted the rule.
    let responses = store
        .reached_by_person(response, &response_key, &response_value, since)
        .map_err(|e| e.to_string())?;

    let hits: Vec<i64> = occasions
        .iter()
        .copied()
        .filter(|at| responses.iter().any(|r| *r >= *at && *r - *at <= within))
        .collect();

    let precision = if occasions.is_empty() {
        0.0
    } else {
        hits.len() as f32 / occasions.len() as f32
    };
    let cross_room = rt.project.room_of(occasion) != rt.project.room_of(response);

    let name = |b| {
        rt.project
            .binding(b)
            .map(|x| x.name.clone())
            .unwrap_or_else(|| format!("device {b}"))
    };
    let evidence = format!(
        "{} followed {} within {} on {} of {} occasions",
        name(response),
        name(occasion),
        spoken_gap(within),
        hits.len(),
        occasions.len()
    );

    Ok(Measured {
        hits: hits.len(),
        opportunities: occasions.len(),
        days: distinct_days(&hits, crate::house::sun::tz_minutes()),
        precision,
        evidence,
        occasion,
        response,
        cross_room,
    })
}

/// The state key a device's kind implies, for a claim that did not say.
fn default_key(rt: &Runtime, binding: BindingId) -> String {
    let kind = rt
        .project
        .binding(binding)
        .map(|b| b.proxy_type.clone())
        .unwrap_or_default();
    match kind.as_str() {
        "sensor" => "detected",
        "lock" => "locked",
        "contact" => "closed",
        "media_player" => "playing",
        _ => "on",
    }
    .to_string()
}

/// Routines whose firings the household keeps undoing, packaged for a proposer to fix.
///
/// The other half of closing the loop. `regrets` reports that a rule is wrong; this hands the
/// reviewer enough to *propose an amendment* — when it fires, when it gets undone, and by whom —
/// so "undone every weekend" can become "restrict it to weekdays" rather than a counter in a UI
/// that somebody has to interpret.
pub fn regrets_with_pattern(rt: &Runtime, store: &Store, now: i64) -> Result<Vec<Value>> {
    let since = now - WINDOW_DAYS * 86_400;
    let mut out = Vec::new();
    for regret in regrets(rt, store)? {
        let Some(rule) = rt.automation(regret.automation) else {
            continue;
        };
        // When the undoing happens, by weekday and hour — the shape that tells the difference
        // between "wrong at weekends" and "wrong in the evenings", which are different amendments.
        let undone = store.undo_moments(regret.automation, UNDO_GRACE_SECONDS, since)?;
        let mut by_weekday = [0usize; 7];
        let mut by_hour = [0usize; 24];
        for at in &undone {
            by_weekday[crate::house::clock::weekday(*at) as usize] += 1;
            by_hour[(crate::house::clock::minute_of_day(*at) / 60) as usize] += 1;
        }
        out.push(json!({
            "automation": regret.automation,
            "name": regret.name,
            "rule": crate::api::ai::describe(rt, rule),
            "fired": regret.fired,
            "undone": regret.undone,
            "undone_by_weekday": by_weekday,
            "undone_by_hour": by_hour,
            "note": regret.note,
        }));
    }
    Ok(out)
}

/// A stable identity for what a suggestion would build.
///
/// Triggers and actions only — deliberately not the timing or the counts. Re-mining next week
/// lands on a slightly different median delay, and that has to read as *the same suggestion with
/// fresher evidence* rather than as a new one to ask about again.
pub fn fingerprint(a: &Automation) -> String {
    let mut parts = Vec::new();
    for t in &a.triggers {
        parts.push(match t {
            Trigger::State { binding, key, .. } => format!("s{binding}.{key}"),
            Trigger::StateFor { binding, key, .. } => format!("f{binding}.{key}"),
            // The parameters are part of the identity. Without them "key 2 clicked" and "key 4
            // clicked" are one fingerprint, and the miner would offer a rule for the second
            // having already been told no about the first.
            Trigger::Event {
                binding,
                name,
                params,
            } => {
                let narrowed: Vec<String> =
                    params.iter().map(|(k, v)| format!("{k}={v}")).collect();
                format!("e{binding}.{name}.{}", narrowed.join(","))
            }
            Trigger::Time { days, .. } => format!("t{days:?}"),
            Trigger::Sun { event, days, .. } => format!("u{event:?}{days:?}"),
        });
    }
    parts.push("=>".into());
    for act in &a.actions {
        parts.push(match act {
            Action::Device {
                binding, command, ..
            } => format!("d{binding}.{command}"),
            Action::Room { room, command, .. } => format!("r{room}.{command}"),
            Action::Notify(n) => format!("n.{}", n.title),
        });
    }
    parts.join("|")
}

fn room_title(rt: &Runtime, room: RoomId) -> String {
    rt.project
        .room(room)
        .map(|r| r.title.clone())
        .unwrap_or_else(|| "the room".into())
}

// These three were a second implementation of local time, built on one fixed offset taken from
// `tz_minutes()` — which is the offset *now*. Mining reads months of history, so every timestamp
// on the other side of a clock change came back an hour out: a lamp switched at 7am all winter
// was mined, described and scheduled as 8am, silently, with a rule that then fired an hour wrong
// until spring.
//
// `clock` already resolves each instant against the zone's own DST history. Delegating deletes
// the parallel implementation along with the bug, and the `_tz` parameters are kept only so the
// call sites do not all have to change in the same commit.

fn minutes_of_day(unix: i64, _tz: i64) -> u32 {
    crate::house::clock::minute_of_day(unix)
}

fn weekday_of(unix: i64, _tz: i64) -> u8 {
    crate::house::clock::weekday(unix)
}

/// How many different local days these timestamps fall on.
fn distinct_days(times: &[i64], _tz: i64) -> usize {
    let mut days: Vec<i64> = times
        .iter()
        .map(|t| crate::house::clock::local_day(*t))
        .collect();
    days.sort_unstable();
    days.dedup();
    days.len()
}

fn is_dark(rt: &Runtime, unix: i64, tz_minutes: i64) -> bool {
    let (lat, lon) = rt.project.position();
    let day = crate::house::sun::times(lat, lon, unix, tz_minutes);
    let (Some(sunset), Some(sunrise)) = (day.sunset, day.sunrise) else {
        return false;
    };
    let now = minutes_of_day(unix, tz_minutes);
    now >= sunset || now < sunrise
}

fn median(values: &[i64]) -> i64 {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    sorted.get(sorted.len() / 2).copied().unwrap_or(0)
}

fn median_f(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    sorted.get(sorted.len() / 2).copied().unwrap_or(0.0)
}

/// Median absolute deviation from the median, in the same units.
///
/// Not the standard deviation: one evening somebody was out until midnight must not widen the
/// estimate of when they normally go to bed, and in a month of real data there are always a few of
/// those. A robust measure here is the difference between finding the habit and finding nothing.
fn spread(values: &[f64]) -> f64 {
    if values.is_empty() {
        return f64::MAX;
    }
    let center = median_f(values);
    let deviations: Vec<f64> = values.iter().map(|v| (v - center).abs()).collect();
    median_f(&deviations)
}

/// A delay a person would have picked. Eight minutes and thirty-seven seconds becomes ten
/// minutes, because a rule that says `for_seconds = 517` reads as a machine's opinion.
fn round_duration(seconds: i64) -> i64 {
    const CHOICES: [i64; 10] = [30, 60, 120, 180, 300, 600, 900, 1200, 1800, 3600];
    CHOICES
        .iter()
        .copied()
        .min_by_key(|c| (c - seconds).abs())
        .unwrap_or(600)
}

fn spoken_gap(seconds: i64) -> String {
    match seconds {
        s if s < 60 => format!("{s} seconds"),
        60 => "a minute".into(),
        s if s < 3600 => format!("{} minutes", s / 60),
        3600 => "an hour".into(),
        s => format!("{} hours", s / 3600),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delay_is_rounded_to_something_a_person_would_have_said() {
        assert_eq!(round_duration(517), 600);
        assert_eq!(round_duration(40), 30);
        assert_eq!(round_duration(3400), 3600);
    }

    #[test]
    fn one_late_night_does_not_widen_a_habit() {
        // Five evenings within a few minutes of each other, and then one three hours early. A
        // standard deviation would report over an hour of scatter; the habit is still tight.
        let mut evenings = vec![1380.0, 1385.0, 1382.0, 1378.0, 1381.0];
        assert!(spread(&evenings) < 5.0);
        evenings.push(1200.0);
        assert!(
            spread(&evenings) < 10.0,
            "one outlier should barely move it"
        );
    }

    #[test]
    fn distinct_days_does_not_count_one_evening_five_times() {
        let evening = 1_800_000_000;
        let five_in_one_evening: Vec<i64> = (0..5).map(|i| evening + i * 60).collect();
        assert_eq!(distinct_days(&five_in_one_evening, 0), 1);
        let five_evenings: Vec<i64> = (0..5).map(|i| evening + i * 86_400).collect();
        assert_eq!(distinct_days(&five_evenings, 0), 5);
    }

    #[test]
    fn a_fingerprint_survives_the_evidence_changing() {
        let rule = |wait: u32| Automation {
            id: 0,
            name: "whatever".into(),
            enabled: true,
            triggers: vec![Trigger::StateFor {
                binding: 3,
                key: "detected".into(),
                to: json!(false),
                for_seconds: wait,
            }],
            conditions: Vec::new(),
            actions: vec![Action::Device {
                binding: 7,
                command: "off".into(),
                args: Default::default(),
            }],
            created_by: "suggested".into(),
            runs: 0,
            last_run: None,
        };
        // Next week's median is eleven minutes rather than ten. Same suggestion, fresher
        // evidence — asking about it again would be the bug.
        assert_eq!(fingerprint(&rule(600)), fingerprint(&rule(660)));
    }
}
