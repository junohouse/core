//! What a routine *would have done* if it had already existed.
//!
//! Mining tells you a pattern held. It does not tell you what automating it would have felt like
//! to live with, and those are different questions:
//!
//! - "You turned the hall light off ten minutes after the hall went quiet, 14 times" — the pattern.
//! - "This rule would have fired 31 times last month, and 6 of those were while the television was
//!   on" — what having it would have been like.
//!
//! The second one is the one a household can actually answer. It converts the decision from trust
//! into evidence, it gives the reviewer material instead of vibes, and it is pure SQL over history
//! that was already being written.
//!
//! It also catches a whole class of routine the detectors cannot. A pattern can clear every
//! threshold and still be a bad rule because the *rule* fires far more often than the pattern did:
//! the miner counted the times somebody switched a light off after a quiet hall, and never asked
//! how many times the hall went quiet without anybody wanting anything.
//!
//! # What this is not
//!
//! Not a simulator. It replays triggers and evaluates conditions against recorded state; it does
//! not model what the actions would have *caused*, which would compound guesses. So a routine
//! whose action changes the thing its own condition tests is reported with `self_affecting`, and
//! its firing count read as an upper bound.

use crate::house::automation::{Action, Automation, Condition, Trigger};
use crate::house::clock;
use crate::house::project::BindingId;
use crate::house::store::Store;
use crate::house::sun;
use crate::runtime::Runtime;
use anyhow::Result;
use serde::Serialize;
use serde_json::Value;

/// What a routine would have done.
#[derive(Debug, Clone, Serialize)]
pub struct Backtest {
    /// How many times it would have fired over the window.
    pub fired: usize,
    /// Across how many distinct local days.
    pub days: usize,
    /// Of those firings, how many landed while something was playing in the room it acts on.
    ///
    /// The single most useful number here. A lighting routine that would have interrupted six
    /// evenings in front of the television is a routine somebody should be told about before they
    /// agree to it, however good its correlation was.
    pub while_playing: usize,
    /// How many would have fired between midnight and six.
    pub small_hours: usize,
    /// How many would have done nothing, because the thing they act on was already that way.
    ///
    /// High here is *good*: a routine that mostly agrees with the house is a routine nobody will
    /// notice. All of them being redundant means the rule is pointless.
    pub redundant: usize,
    /// Days of history this was measured over. A verdict on three days of data is not a verdict.
    pub observed_days: i64,
    /// Whether the routine's own action changes something its trigger or condition reads, so the
    /// counts are an upper bound rather than a replay.
    pub self_affecting: bool,
    /// One line, for a person.
    pub summary: String,
}

impl Backtest {
    /// Whether this looks like something worth putting to a household.
    ///
    /// Deliberately about *lived experience* rather than correlation — the correlation was already
    /// checked upstream. A routine that would have fired hundreds of times, or mostly at three in
    /// the morning, or mostly over the top of the television, fails here even with perfect
    /// evidence behind it.
    pub fn plausible(&self) -> Option<&'static str> {
        if self.observed_days < 7 {
            return Some("not enough history to say what this would have done");
        }
        if self.fired == 0 {
            return Some("it would never have fired");
        }
        // More than about eight times a day is a routine nobody experiences as a routine.
        if self.fired as i64 > self.observed_days.max(1) * 8 {
            return Some("it would have fired far more often than the habit it came from");
        }
        if self.while_playing * 4 > self.fired {
            return Some("it would often have interrupted something playing");
        }
        if self.small_hours * 3 > self.fired {
            return Some("it would mostly have fired in the middle of the night");
        }
        if self.redundant == self.fired {
            return Some("it would never have changed anything");
        }
        None
    }
}

/// Replay a draft against history.
///
/// `since`/`until` bound the window. Everything is read from recorded state, so this is honest
/// about what the house actually did rather than about what the draft's author hoped.
pub fn run(
    rt: &Runtime,
    store: &Store,
    draft: &Automation,
    since: i64,
    until: i64,
) -> Result<Backtest> {
    let (_, oldest) = store.history_span()?;
    let observed_days = oldest
        .map(|o| (until - o.max(since)) / 86_400)
        .unwrap_or(0)
        .max(0);

    // When would it have fired?
    let mut moments = Vec::new();
    for trigger in &draft.triggers {
        moments.extend(trigger_moments(rt, store, trigger, since, until)?);
    }
    moments.sort_unstable();
    moments.dedup();

    // Which of those survive the conditions, as the house actually was at the time?
    let mut fired = Vec::new();
    for at in moments {
        if draft
            .conditions
            .iter()
            .all(|c| held_at(rt, store, c, at, since).unwrap_or(false))
        {
            fired.push(at);
        }
    }

    let acts_on = action_bindings(draft);
    let room = acts_on.first().and_then(|b| rt.project.room_of(*b));

    let mut while_playing = 0;
    let mut small_hours = 0;
    let mut redundant = 0;
    for at in &fired {
        if let Some(room) = room
            && room_was_playing(rt, store, room, *at, since)?
        {
            while_playing += 1;
        }
        let minute = clock::minute_of_day(*at);
        if minute < 6 * 60 {
            small_hours += 1;
        }
        if would_change_nothing(rt, store, draft, *at, since)? {
            redundant += 1;
        }
    }

    let days = distinct_days(&fired);
    let self_affecting = self_affecting(draft);
    let summary = describe(fired.len(), days, while_playing, small_hours, observed_days);

    Ok(Backtest {
        fired: fired.len(),
        days,
        while_playing,
        small_hours,
        redundant,
        observed_days,
        self_affecting,
        summary,
    })
}

/// Every moment a trigger would have gone off.
fn trigger_moments(
    rt: &Runtime,
    store: &Store,
    trigger: &Trigger,
    since: i64,
    until: i64,
) -> Result<Vec<i64>> {
    Ok(match trigger {
        Trigger::State {
            binding,
            key,
            to,
            op,
        } => {
            let Some(want) = to else {
                // "Any change" — every recorded change to that key.
                return Ok(store
                    .changes(*binding, key, since)?
                    .into_iter()
                    .filter(|(at, _)| *at <= until)
                    .map(|(at, _)| at)
                    .collect());
            };
            store
                .changes(*binding, key, since)?
                .into_iter()
                .filter(|(at, _)| *at <= until)
                .filter(|(_, value)| op.holds_public(value, want))
                .map(|(at, _)| at)
                .collect()
        }
        Trigger::StateFor {
            binding,
            key,
            to,
            for_seconds,
        } => {
            // The cancellable-timer semantics, replayed: entering the value starts a clock, and
            // leaving it before the clock runs out throws the firing away. Getting this wrong
            // would overstate every "off when the room empties" routine.
            let changes: Vec<(i64, Value)> = store
                .changes(*binding, key, since)?
                .into_iter()
                .filter(|(at, _)| *at <= until)
                .collect();
            let mut out = Vec::new();
            for (index, (at, value)) in changes.iter().enumerate() {
                if value != to {
                    continue;
                }
                let due = at + *for_seconds as i64;
                let left_before_due = changes
                    .get(index + 1..)
                    .map(|rest| rest.iter().any(|(later, v)| *later < due && v != to))
                    .unwrap_or(false);
                if !left_before_due && due <= until {
                    out.push(due);
                }
            }
            out
        }
        // A notification is not kept in history — only state changes are — so an event-triggered
        // routine cannot be replayed. Reported as unbacktestable rather than as never firing,
        // which the caller reads off `fired == 0` together with `observed_days`.
        Trigger::Event { .. } => Vec::new(),
        Trigger::Time { at, days } => {
            let Some((hour, minute)) = at.split_once(':').and_then(|(h, m)| {
                Some((h.trim().parse::<u32>().ok()?, m.trim().parse::<u32>().ok()?))
            }) else {
                return Ok(Vec::new());
            };
            local_days_between(since, until)
                .into_iter()
                .filter(|day| days.is_empty() || days.contains(&clock::weekday(*day)))
                .filter_map(|day| clock::at_local_time(day, hour, minute))
                .filter(|at| *at >= since && *at <= until)
                .collect()
        }
        Trigger::Sun {
            event,
            offset,
            days,
        } => {
            if !rt.project.has_position() {
                return Ok(Vec::new());
            }
            let (lat, lon) = rt.project.position();
            local_days_between(since, until)
                .into_iter()
                .filter(|day| days.is_empty() || days.contains(&clock::weekday(*day)))
                .filter_map(|day| {
                    let tz = sun::tz_minutes_at(day);
                    let minutes = sun::times(lat, lon, day, tz).get(*event)?;
                    let shifted = (minutes as i64 + *offset as i64).rem_euclid(24 * 60);
                    clock::at_local_time(day, (shifted / 60) as u32, (shifted % 60) as u32)
                })
                .filter(|at| *at >= since && *at <= until)
                .collect()
        }
    })
}

/// Whether a condition held at an instant, as the house actually was.
fn held_at(
    rt: &Runtime,
    store: &Store,
    condition: &Condition,
    at: i64,
    since: i64,
) -> Result<bool> {
    Ok(match condition {
        Condition::State {
            binding,
            key,
            op,
            value,
        } => match store.value_at(*binding, key, at, since)? {
            Some(was) => op.holds_public(&was, value),
            // Never recorded before that moment. Treated as not holding: a condition on a value
            // the house had never reported is a condition nothing satisfied.
            None => false,
        },
        Condition::RoomLightsOff { room } => {
            let leaves = rt.room_light_leaves(*room);
            if leaves.is_empty() {
                false
            } else {
                let mut all_off = true;
                for binding in leaves {
                    let on = store.value_at(binding, "on", at, since)?;
                    let level = store.value_at(binding, "level", at, since)?;
                    all_off &= match on {
                        Some(Value::Bool(false)) => true,
                        Some(Value::Bool(true)) => false,
                        _ => level
                            .and_then(|value| value.as_u64())
                            .is_some_and(|value| value == 0),
                    };
                }
                all_off
            }
        }
        Condition::RoomLightsAt { room, level } => {
            let leaves = rt.room_light_leaves(*room);
            if leaves.is_empty() {
                false
            } else {
                let mut all_at_level = true;
                for binding in leaves {
                    let on = store.value_at(binding, "on", at, since)? == Some(Value::Bool(true));
                    let dims = rt
                        .contract_of(binding)
                        .is_some_and(|contract| contract.supports("set_level"));
                    let level_matches = !dims
                        || store.value_at(binding, "level", at, since)?
                            == Some(Value::from(*level));
                    all_at_level &= on && level_matches;
                }
                all_at_level
            }
        }
        Condition::TimeRange { after, before } => {
            let minute = clock::minute_of_day(at);
            let parse = |s: &str| {
                s.split_once(':').and_then(|(h, m)| {
                    Some(h.trim().parse::<u32>().ok()? * 60 + m.trim().parse::<u32>().ok()?)
                })
            };
            match (parse(after), parse(before)) {
                (Some(a), Some(b)) if a <= b => minute >= a && minute < b,
                (Some(a), Some(b)) => minute >= a || minute < b,
                _ => true,
            }
        }
        Condition::SunRange {
            after,
            after_offset,
            before,
            before_offset,
        } => {
            if !rt.project.has_position() {
                return Ok(false);
            }
            let (lat, lon) = rt.project.position();
            let day = sun::times(lat, lon, at, sun::tz_minutes_at(at));
            let (Some(a), Some(b)) = (day.get(*after), day.get(*before)) else {
                return Ok(false);
            };
            let shift = |m: u32, by: i32| (m as i64 + by as i64).rem_euclid(24 * 60) as u32;
            let (a, b) = (shift(a, *after_offset), shift(b, *before_offset));
            let minute = clock::minute_of_day(at);
            if a <= b {
                minute >= a && minute < b
            } else {
                minute >= a || minute < b
            }
        }
        Condition::All { of } => {
            let mut all = true;
            for c in of {
                all &= held_at(rt, store, c, at, since)?;
            }
            all
        }
        Condition::Any { of } => {
            if of.is_empty() {
                return Ok(true);
            }
            let mut any = false;
            for c in of {
                any |= held_at(rt, store, c, at, since)?;
            }
            any
        }
        Condition::Not { of } => !held_at(rt, store, of, at, since)?,
    })
}

/// Whether anything in a room was playing at an instant.
fn room_was_playing(
    rt: &Runtime,
    store: &Store,
    room: crate::house::project::RoomId,
    at: i64,
    since: i64,
) -> Result<bool> {
    let Some(r) = rt.project.room(room) else {
        return Ok(false);
    };
    for binding in &r.bindings {
        let Some(b) = rt.project.binding(*binding) else {
            continue;
        };
        if !matches!(b.proxy_type.as_str(), "tv" | "media_player") {
            continue;
        }
        for key in ["on", "playing"] {
            if store.value_at(*binding, key, at, since)? == Some(Value::Bool(true)) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Whether the routine's actions would have been no-ops at that moment.
fn would_change_nothing(
    _rt: &Runtime,
    store: &Store,
    draft: &Automation,
    at: i64,
    since: i64,
) -> Result<bool> {
    let mut any_action = false;
    for action in &draft.actions {
        let Action::Device {
            binding, command, ..
        } = action
        else {
            // A room command fans out to whatever is in the room; not worth guessing at.
            return Ok(false);
        };
        // Only the two commands whose effect on state is unambiguous. Anything else counts as a
        // change, which is the conservative direction — overstating redundancy would hide a
        // routine that does something.
        let expected = match command.as_str() {
            "on" => Value::Bool(true),
            "off" => Value::Bool(false),
            _ => return Ok(false),
        };
        any_action = true;
        if store.value_at(*binding, "on", at, since)? != Some(expected) {
            return Ok(false);
        }
    }
    Ok(any_action)
}

/// Whether a routine's own action feeds back into its trigger or conditions.
fn self_affecting(draft: &Automation) -> bool {
    let acts_on = action_bindings(draft);
    let reads: Vec<BindingId> = draft
        .triggers
        .iter()
        .filter_map(|t| match t {
            Trigger::State { binding, .. }
            | Trigger::StateFor { binding, .. }
            | Trigger::Event { binding, .. } => Some(*binding),
            _ => None,
        })
        .chain(draft.conditions.iter().flat_map(condition_bindings))
        .collect();
    acts_on.iter().any(|b| reads.contains(b))
}

fn condition_bindings(c: &Condition) -> Vec<BindingId> {
    match c {
        Condition::State { binding, .. } => vec![*binding],
        Condition::RoomLightsOff { .. } => Vec::new(),
        Condition::RoomLightsAt { .. } => Vec::new(),
        Condition::All { of } | Condition::Any { of } => {
            of.iter().flat_map(condition_bindings).collect()
        }
        Condition::Not { of } => condition_bindings(of),
        Condition::TimeRange { .. } | Condition::SunRange { .. } => Vec::new(),
    }
}

fn action_bindings(draft: &Automation) -> Vec<BindingId> {
    draft
        .actions
        .iter()
        .filter_map(|a| match a {
            Action::Device { binding, .. } => Some(*binding),
            Action::Room { .. } | Action::Notify(_) => None,
        })
        .collect()
}

/// Local midnights in a window, as instants — the days a schedule would have run on.
fn local_days_between(since: i64, until: i64) -> Vec<i64> {
    let mut out = Vec::new();
    let mut at = since;
    let mut guard = 0;
    while at <= until && guard < 500 {
        out.push(at);
        // Step by a day and re-anchor to local noon, so a DST day does not drift the walk.
        at = clock::at_local_time(at + 86_400, 12, 0).unwrap_or(at + 86_400);
        guard += 1;
    }
    out
}

fn distinct_days(times: &[i64]) -> usize {
    let mut days: Vec<i64> = times.iter().map(|t| clock::local_day(*t)).collect();
    days.sort_unstable();
    days.dedup();
    days.len()
}

fn describe(
    fired: usize,
    days: usize,
    while_playing: usize,
    small_hours: usize,
    observed_days: i64,
) -> String {
    if observed_days < 7 {
        return format!("only {observed_days} days of history to check this against");
    }
    if fired == 0 {
        return "it would not have fired at all over the last month".into();
    }
    let mut out = format!(
        "it would have run {fired} time{} across {days} day{}",
        if fired == 1 { "" } else { "s" },
        if days == 1 { "" } else { "s" },
    );
    if while_playing > 0 {
        out += &format!(", {while_playing} of them while something was playing");
    }
    if small_hours > 0 {
        out += &format!(", {small_hours} in the small hours");
    }
    out
}
