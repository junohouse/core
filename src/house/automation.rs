//! The automation engine.
//!
//! **One format, three authors** — the drag-and-drop UI, the assistant, and a person with a
//! text editor. The moment the AI gets its own representation, the UI cannot show what the AI
//! wrote, and "just ask it to automate your house" stops being true.
//!
//! ```toml
//! name = "Motion light"
//! enabled = true
//!
//! [[trigger]]
//! kind = "state"
//! binding = 18
//! key = "detected"
//! to = true
//!
//! [[action]]
//! kind = "device"
//! binding = 22
//! command = "on"
//! ```
//!
//! Actions are validated against the same proxy contracts as everything else, so **the
//! assistant cannot author a command a device cannot execute** — a malformed automation fails
//! when it is written, in front of the person who asked for it, not at 2am.

use crate::driver::Args;
use crate::house::command::{Command, Issued};
use crate::house::program;
use crate::house::project::{BindingId, RoomId};
use crate::house::sun::SunEvent;
use crate::runtime::{Cause, Event, Pending, Runtime, Surface, Timer};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// An automation whose actions re-trigger it is a loop. Run the chain a bounded number of
/// times and stop; a house that flickers is worse than one that misses a rule.
const MAX_CHAIN: u32 = 4;

pub type AutomationId = u32;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Trigger {
    /// A state value changed — the common case, and what a motion sensor produces.
    State {
        binding: BindingId,
        key: String,
        /// Only fire when it becomes this. Absent means any change.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<Value>,
        /// How `to` is compared. `eq` unless said otherwise, so every rule written before this
        /// existed still means what it did — and "when the temperature goes above 24" is now
        /// sayable without a condition doing the real work.
        #[serde(default, skip_serializing_if = "is_default_cmp")]
        op: Cmp,
    },
    /// A state value has *held* for a while — "no motion for ten minutes".
    ///
    /// The only way to say "when they leave", because leaving is not an event any sensor
    /// sends: a room reports motion, and then reports nothing, and the difference between
    /// "stepped out of the beam" and "went to work" is entirely how long the nothing lasts.
    ///
    /// Armed when the state enters the value and **disarmed the moment it leaves**, so a rule
    /// that waits ten minutes is reset by motion at minute nine rather than firing anyway.
    /// See [`Runtime::tick_timers`].
    StateFor {
        binding: BindingId,
        key: String,
        to: Value,
        for_seconds: u32,
    },
    /// A notification, whether or not it changed state — a button press.
    ///
    /// `params` narrows it to notifications carrying particular values: `clicked { key: 2 }` is
    /// the Up key of one keypad, where `clicked` alone is any key of it. Empty means any, which
    /// is right for everything that has one of whatever it is.
    ///
    /// This is what lets a keypad be one device. Without it a four-key remote had to be four
    /// bindings — four tiles, four things that go offline separately, four rows in a list where
    /// somebody is looking for the remote in their hand — purely so that a rule could name one
    /// key. The shape of that contract was a consequence of what a trigger could express, and
    /// this is the expression it was missing.
    ///
    /// A subset match, not an equality one. A notification carrying `{key: 2, count: 1}` matches
    /// a trigger asking for `{key: 2}`: the trigger says what it cares about, and a driver adding
    /// a field later does not silently stop every rule in the house.
    Event {
        binding: BindingId,
        name: String,
        #[serde(default, skip_serializing_if = "Args::is_empty")]
        params: Args,
    },
    /// A time of day, `HH:MM`. Nothing in the house has to happen for this to fire, so it is
    /// driven by [`Runtime::tick_schedules`] rather than by an event.
    Time {
        at: String,
        /// Days it runs on, `0` Sunday to `6` Saturday. Empty means every day.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        days: Vec<u8>,
    },
    /// Sunrise or sunset, give or take some minutes. "Half an hour before sunset" is
    /// `{ event = "sunset", offset = -30 }`.
    ///
    /// Also on the clock, so also driven by [`Runtime::tick_schedules`] — but the minute it
    /// means moves through the year, which is the entire reason to prefer it over `Time` for
    /// anything about dusk.
    Sun {
        event: SunEvent,
        #[serde(default)]
        offset: i32,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        days: Vec<u8>,
    },
}

/// `op` is left out of a serialized rule when it is the default, so the format stays the one
/// people were already writing by hand.
fn is_default_cmp(op: &Cmp) -> bool {
    *op == Cmp::Eq
}

/// How a condition compares. Equality is what most rules want; a thermostat is the reason the
/// rest exist, since `temperature_c == 21.5` is a coin toss.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Cmp {
    #[default]
    Eq,
    Ne,
    Gt,
    Gte,
    Lt,
    Lte,
}

impl Cmp {
    /// Whether `left <op> right` holds, for anything outside this module.
    ///
    /// The backtester replays conditions against recorded state and has to compare them exactly
    /// the way the live engine does — a second implementation of "is this above that" would
    /// eventually disagree with the first, and the disagreement would be invisible.
    pub fn holds_public(self, left: &Value, right: &Value) -> bool {
        self.holds(left, right)
    }

    /// Whether `left <op> right` holds. Ordering only means something for numbers; anything
    /// else compares equal or not, because "is this string greater" is a bug, not a question.
    fn holds(self, left: &Value, right: &Value) -> bool {
        match self {
            Cmp::Eq => left == right,
            Cmp::Ne => left != right,
            _ => {
                let (Some(l), Some(r)) = (left.as_f64(), right.as_f64()) else {
                    return false;
                };
                match self {
                    Cmp::Gt => l > r,
                    Cmp::Gte => l >= r,
                    Cmp::Lt => l < r,
                    Cmp::Lte => l <= r,
                    Cmp::Eq | Cmp::Ne => unreachable!(),
                }
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Condition {
    /// Another device must currently be in a given state.
    State {
        binding: BindingId,
        key: String,
        #[serde(default)]
        op: Cmp,
        /// Rules written before comparisons existed say `equals`, and still load.
        #[serde(alias = "equals")]
        value: Value,
    },
    /// Every logical light in a room must currently be off. This is deliberately a room-level
    /// condition rather than a generated list of device conditions: bridge groups can own
    /// their children, imports can change that ownership, and an automation must keep honoring
    /// a manual level after either happens.
    RoomLightsOff { room: RoomId },
    /// Every dimmable light in a room must still be at this level and every binary lighting
    /// load must still be on. Vacancy rules use it as an ownership check: a different current
    /// level is a newer manual/automation choice and automatic off must yield.
    RoomLightsAt { room: RoomId, level: u8 },
    /// Between two times of day, `HH:MM`. Wraps midnight, because "after 10pm" usually means
    /// "until morning".
    TimeRange { after: String, before: String },
    /// Between two solar events, with optional minute offsets. `after = "sunset"`,
    /// `before = "sunrise"` is "while it is dark", and stays true all year without anybody
    /// editing it in October.
    ///
    /// Where the sun does neither — a polar summer — the window is treated as not holding
    /// rather than as holding always: a rule that waits for dark should wait, not fire at noon
    /// because the arithmetic ran out of answers.
    SunRange {
        after: SunEvent,
        #[serde(default)]
        after_offset: i32,
        before: SunEvent,
        #[serde(default)]
        before_offset: i32,
    },
    /// Every one of these must hold. The top-level list is already an `all`; this exists so a
    /// rule can say "A, and either B or C" without a second rule.
    All {
        #[serde(default)]
        of: Vec<Condition>,
    },
    /// Any one of these is enough.
    Any {
        #[serde(default)]
        of: Vec<Condition>,
    },
    /// The opposite of what is inside it.
    Not { of: Box<Condition> },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    Device {
        binding: BindingId,
        command: String,
        #[serde(default)]
        args: Args,
    },
    Room {
        room: RoomId,
        command: String,
        #[serde(default)]
        args: Args,
    },
    /// Tell somebody — a notification, or with `rooms` an announcement. See
    /// [`crate::house::notice`].
    Notify(crate::house::notice::Notice),
}

/// A one-shot group of actions owned by Core until its deadline.
///
/// This is deliberately not an automation: “turn the hall off in two minutes” is one request,
/// not a standing rule that should remain in the household's automation list. It is serialized
/// separately by the store so the AI can disconnect—or Core can restart—without losing it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ScheduledActions {
    pub id: u32,
    pub due: i64,
    pub actions: Vec<Action>,
    pub surface: Surface,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Automation {
    #[serde(default)]
    pub id: AutomationId,
    pub name: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    #[serde(default, rename = "trigger")]
    pub triggers: Vec<Trigger>,
    #[serde(default, rename = "condition")]
    pub conditions: Vec<Condition>,
    #[serde(default, rename = "action")]
    pub actions: Vec<Action>,
    /// Who wrote it: `ai`, `ui`, or `file`. Shown in the editor so nobody wonders where a
    /// rule came from.
    #[serde(default)]
    pub created_by: String,
    /// How many times it has run, and when it last did.
    #[serde(default)]
    pub runs: u64,
    #[serde(default)]
    pub last_run: Option<String>,
}

fn yes() -> bool {
    true
}

impl Automation {
    pub fn parse(src: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(src)
    }

    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_default()
    }
}

/// Minutes to add to UTC to reach this house's wall clock **at a given instant**.
///
/// Instant-specific, because in a DST country it is a different number in June than in December.
/// The old fixed-offset shortcut lived here with a `ponytail:` note; it was cashed in when the
/// miner started *deriving* clock times and `moment` started deciding what hour it was polite to
/// speak — two features standing on an offset that is wrong twice a year. See
/// [`crate::house::clock`].
pub(crate) fn tz_offset_at(unix: i64) -> i64 {
    crate::house::clock::offset_minutes(unix)
}

/// Seconds since the epoch, UTC. The one place the clock is read, so everything that needs the
/// time — schedules, timers, history, the sun — agrees on what it is.
pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Current wall-clock minutes since midnight. Split out so the time condition is testable.
fn minutes_now() -> u32 {
    crate::house::clock::minute_of_day(unix_now())
}

fn parse_hhmm(s: &str) -> Option<u32> {
    let (h, m) = s.split_once(':')?;
    Some(h.trim().parse::<u32>().ok()? * 60 + m.trim().parse::<u32>().ok()?)
}

/// Whether a trigger is the clock striking `of_day` on `day`. Nothing else is ever due.
///
/// `sun` is the day's solar times, already computed for the house's position — passed in rather
/// than looked up so this stays a pure function of "what time is it".
fn is_due(t: &Trigger, of_day: u32, day: u8, sun: &crate::house::sun::SunDay) -> bool {
    match t {
        Trigger::Time { at, days } => {
            parse_hhmm(at) == Some(of_day) && (days.is_empty() || days.contains(&day))
        }
        Trigger::Sun {
            event,
            offset,
            days,
        } => {
            if !(days.is_empty() || days.contains(&day)) {
                return false;
            }
            // No sunset today means nothing is due. A polar-summer rule waits.
            let Some(minutes) = sun.get(*event) else {
                return false;
            };
            (minutes as i64 + *offset as i64).rem_euclid(24 * 60) == of_day as i64
        }
        _ => false,
    }
}

fn in_range(now: u32, after: &str, before: &str) -> bool {
    let (Some(a), Some(b)) = (parse_hhmm(after), parse_hhmm(before)) else {
        return true; // an unparseable window should not silently disable a rule
    };
    in_minute_range(now, a, b)
}

/// Whether `now` is in `[after, before)`, wrapping midnight. Split out because a solar window
/// wraps for exactly the same reason a typed one does, and two copies of this would eventually
/// disagree about the boundary minute.
fn in_minute_range(now: u32, after: u32, before: u32) -> bool {
    if after <= before {
        now >= after && now < before
    } else {
        now >= after || now < before
    }
}

/// Whether a condition, or anything nested inside it, needs to know where the house is.
fn mentions_sun(c: &Condition) -> bool {
    match c {
        Condition::SunRange { .. } => true,
        Condition::State { .. }
        | Condition::RoomLightsOff { .. }
        | Condition::RoomLightsAt { .. }
        | Condition::TimeRange { .. } => false,
        Condition::All { of } | Condition::Any { of } => of.iter().any(mentions_sun),
        Condition::Not { of } => mentions_sun(of),
    }
}

/// What happened when the engine ran. Surfaced to the UI so a person can see their rule fire.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Fired {
    pub automation: AutomationId,
    pub name: String,
    pub actions: Vec<String>,
    pub problems: Vec<String>,
}

impl Runtime {
    /// The only way to change the rule set.
    ///
    /// The trigger index is a pure function of these rules, and keeping it in step is the sort
    /// of obligation that survives three call sites and is forgotten at the fourth. So this is
    /// the single door: the rules cannot be reached mutably except through here, and the guard
    /// recompiles when it goes out of scope. A new mutation site gets the rebuild whether its
    /// author knew about the index or not.
    ///
    /// Deliberately not `pub` — the API layer edits rules through the checked methods, which
    /// validate before they mutate.
    pub(crate) fn rules_mut(&mut self) -> RulesMut<'_> {
        RulesMut { rt: self }
    }

    /// Which rules a signal from this binding would wake, in the order they would run.
    ///
    /// A lookup, not a scan — this is the same index the engine dispatches on, so what it
    /// reports is what would actually happen. The configurator wants it to show a device's
    /// rules; it is also the honest way to check the index has not drifted from the rule set.
    pub fn rules_watching(&self, binding: BindingId, key: &str) -> Vec<AutomationId> {
        let index = &self.program.triggers;
        let mut positions: Vec<usize> = index
            .state(binding, key)
            .iter()
            .chain(index.state_for(binding, key))
            .chain(index.event(binding, key))
            .copied()
            .collect();
        positions.sort_unstable();
        positions.dedup();
        positions
            .into_iter()
            .filter_map(|p| self.automations().get(p))
            .filter(|a| a.enabled)
            .map(|a| a.id)
            .collect()
    }

    pub fn automations(&self) -> &[Automation] {
        self.automations_raw()
    }

    pub fn automation(&self, id: AutomationId) -> Option<&Automation> {
        self.automations().iter().find(|a| a.id == id)
    }

    /// Add an automation, checking every action against the proxy contracts first.
    pub fn add_automation(&mut self, mut a: Automation) -> Result<AutomationId, Vec<String>> {
        let problems = self.check_automation(&a);
        if !problems.is_empty() {
            return Err(problems);
        }
        self.next_automation += 1;
        a.id = self.next_automation;
        let id = a.id;
        self.rules_mut().push(a);
        Ok(id)
    }

    /// Replace a rule in place, keeping its id and run history — what the editor's Save does
    /// when you reopen an existing rule.
    pub fn replace_automation(
        &mut self,
        id: AutomationId,
        mut a: Automation,
    ) -> Result<(), Vec<String>> {
        let problems = self.check_automation(&a);
        if !problems.is_empty() {
            return Err(problems);
        }
        let mut rules = self.rules_mut();
        let Some(slot) = rules.iter_mut().find(|x| x.id == id) else {
            return Err(vec![format!("no automation {id}")]);
        };
        a.id = id;
        a.runs = slot.runs;
        a.last_run = slot.last_run.clone();
        *slot = a;
        Ok(())
    }

    pub fn remove_automation(&mut self, id: AutomationId) -> bool {
        let mut rules = self.rules_mut();
        let before = rules.len();
        rules.retain(|a| a.id != id);
        rules.len() != before
    }

    pub fn set_automation_enabled(&mut self, id: AutomationId, enabled: bool) -> bool {
        match self.rules_mut().iter_mut().find(|a| a.id == id) {
            Some(a) => {
                a.enabled = enabled;
                true
            }
            None => false,
        }
    }

    /// Everything wrong with an automation, before it is ever stored.
    pub fn check_automation(&self, a: &Automation) -> Vec<String> {
        let mut problems = Vec::new();
        if a.name.trim().is_empty() {
            problems.push("an automation needs a name".into());
        }
        if a.triggers.is_empty() {
            problems.push("an automation with no trigger would never run".into());
        }
        if a.actions.is_empty() {
            problems.push("an automation with no action would do nothing".into());
        }

        let bad_days = |days: &[u8], problems: &mut Vec<String>| {
            if let Some(d) = days.iter().find(|d| **d > 6) {
                problems.push(format!("`{d}` is not a day — 0 is Sunday, 6 is Saturday"));
            }
        };

        for t in &a.triggers {
            let binding = match t {
                Trigger::State { binding, .. } | Trigger::Event { binding, .. } => *binding,
                Trigger::StateFor {
                    binding,
                    for_seconds,
                    ..
                } => {
                    // A zero wait is a plain `State` trigger wearing a costume, and it would
                    // arm a timer that is already due — so say which one was meant.
                    if *for_seconds == 0 {
                        problems.push(
                            "a `state_for` trigger that waits no time at all is a `state` trigger"
                                .into(),
                        );
                    }
                    *binding
                }
                Trigger::Time { at, days } => {
                    // A schedule that cannot be read is a rule that silently never runs.
                    if parse_hhmm(at).is_none_or(|m| m >= 24 * 60) {
                        problems.push(format!("`{at}` is not a time of day — use HH:MM"));
                    }
                    bad_days(days, &mut problems);
                    continue;
                }
                Trigger::Sun { offset, days, .. } => {
                    if offset.unsigned_abs() > 12 * 60 {
                        problems.push(format!(
                            "{offset} minutes from sunrise or sunset is more than half a day away"
                        ));
                    }
                    bad_days(days, &mut problems);
                    if !self.project.has_position() {
                        problems.push(
                            "this rule is about the sun, but the house has no location set yet"
                                .into(),
                        );
                    }
                    continue;
                }
            };
            if self.project.binding(binding).is_none() {
                problems.push(format!("trigger refers to unknown device {binding}"));
                continue;
            }
            // An event the device does not send is a rule that can never fire, and nothing
            // downstream would ever say so: a rule that has not run looks exactly like a rule
            // whose moment has not come. Actions are already checked against the contract this
            // way — `validate_call` a few lines below — and a trigger deserves the same.
            //
            // Only events. A state key is left alone deliberately: keys are derived and inherited
            // in ways a saved rule may legitimately predate, and refusing one here would make an
            // old rule unsavable rather than telling anybody anything useful.
            if let Trigger::Event { name, params, .. } = t
                && let Some(contract) = self.contract_of(binding)
            {
                let what = self
                    .project
                    .binding(binding)
                    .map(|b| b.name.clone())
                    .unwrap_or_else(|| binding.to_string());

                if !contract.notifications.iter().any(|n| n == name) {
                    problems.push(format!("{what} does not send `{name}`"));
                } else if let Some(signature) = self
                    .proxies
                    .get(&contract.proxy_type)
                    .and_then(|p| p.notifications.get(name))
                {
                    // A parameter the notification does not carry can never match, so the rule
                    // would sit there for ever looking correct. This is the same failure the
                    // name check above catches, one level in — and it is easier to hit, because
                    // a parameter is a thing somebody types rather than picks.
                    for key in params.keys() {
                        if !signature.params.contains_key(key) {
                            let mut known: Vec<&str> =
                                signature.params.keys().map(String::as_str).collect();
                            known.sort_unstable();
                            problems.push(match known.is_empty() {
                                true => format!("{what}'s `{name}` carries nothing to match on"),
                                false => format!(
                                    "{what}'s `{name}` has no `{key}` — it carries {}",
                                    known.join(", ")
                                ),
                            });
                        }
                    }
                    // And a key the keypad does not have. Four-key remotes are the common case
                    // and `key: 5` on one is a rule that is silent for ever.
                    if let Some(key) = params.get("key").and_then(Value::as_u64)
                        && let Some(count) = contract.cap("key_count").as_u64()
                        && count > 0
                        && (key < 1 || key > count)
                    {
                        problems.push(format!("{what} has {count} keys, so there is no key {key}"));
                    }
                }
            }
        }

        for c in &a.conditions {
            if mentions_sun(c) && !self.project.has_position() {
                problems.push(
                    "this rule is about the sun, but the house has no location set yet".into(),
                );
                break;
            }
            validate_condition_rooms(self, c, &mut problems);
        }

        problems.extend(self.check_actions(&a.actions));
        problems
    }

    /// Validate standalone actions through the same contract gate as automation actions.
    /// One-shot delayed plans use this so time does not become a way around command validation.
    pub fn check_actions(&self, actions: &[Action]) -> Vec<String> {
        let mut problems = Vec::new();
        for action in actions {
            match action {
                Action::Device {
                    binding,
                    command,
                    args,
                } => {
                    let Some(contract) = self.contract_of(*binding) else {
                        problems.push(format!("action refers to unknown device {binding}"));
                        continue;
                    };
                    let Some(proxy) = self.proxies.get(&contract.proxy_type) else {
                        continue;
                    };
                    // The same gate a voice command crosses. An automation the assistant
                    // wrote cannot ask for something the hardware will refuse.
                    if let Err(e) = proxy.validate_call(contract, command, args) {
                        let name = self
                            .project
                            .binding(*binding)
                            .map(|b| b.name.clone())
                            .unwrap_or_default();
                        problems.push(format!("{name}: {e}"));
                    }
                }
                Action::Notify(notice) => problems.extend(self.check_notice(notice)),
                Action::Room { room, command, .. } => {
                    let Some(known) = self.project.room(*room) else {
                        problems.push(format!("action refers to unknown room {room}"));
                        continue;
                    };
                    // The same gate the device arm above applies, and it was missing here: a room
                    // action was checked for the room existing and nothing else. That is how a
                    // rule calling `activate_scene` — a command declared in the contract, drawn in
                    // the editor, and answered by core with an error — saved cleanly and then did
                    // nothing at eleven at night. A command that cannot run is not a rule.
                    //
                    // Checked against the contract rather than a list kept here, so the two cannot
                    // drift apart again in the direction that matters.
                    let title = known.title.clone();
                    if let Some(proxy) = self.proxies.get("room")
                        && !proxy.commands.contains_key(command)
                    {
                        let mut known: Vec<&str> =
                            proxy.commands.keys().map(String::as_str).collect();
                        known.sort_unstable();
                        problems.push(format!(
                            "{title}: no room command `{command}` — there is {}",
                            known.join(", ")
                        ));
                    }
                }
            }
        }
        problems
    }

    /// Keep a one-shot plan until its deadline. The caller supplies resolved ids; Core validates
    /// them now and validates again naturally when each command crosses its normal execution
    /// gate later.
    pub fn schedule_actions(
        &mut self,
        after_seconds: u32,
        actions: Vec<Action>,
        surface: Surface,
    ) -> Result<ScheduledActions, Vec<String>> {
        let mut problems = Vec::new();
        if !(1..=86_400).contains(&after_seconds) {
            problems.push("a delayed action must be between 1 second and 24 hours away".into());
        }
        if actions.is_empty() {
            problems.push("a delayed plan needs at least one action".into());
        }
        if actions.len() > 16 {
            problems.push("a delayed plan may contain at most 16 actions".into());
        }
        for action in &actions {
            if matches!(action, Action::Device { command, .. }
                if matches!(command.as_str(), "unlock" | "open" | "disarm"))
            {
                problems.push(
                    "access and security commands cannot be delayed; ask at the moment instead"
                        .into(),
                );
            }
        }
        problems.extend(self.check_actions(&actions));
        if !problems.is_empty() {
            return Err(problems);
        }

        self.next_scheduled_action = self.next_scheduled_action.saturating_add(1);
        let plan = ScheduledActions {
            id: self.next_scheduled_action,
            due: self.now() + i64::from(after_seconds),
            actions,
            surface,
        };
        self.scheduled_actions.push(plan.clone());
        self.scheduled_actions
            .sort_by_key(|scheduled| (scheduled.due, scheduled.id));
        self.record_log(
            None,
            "info",
            format!("scheduled action {} in {} seconds", plan.id, after_seconds),
        );
        Ok(plan)
    }

    pub fn scheduled_actions(&self) -> &[ScheduledActions] {
        &self.scheduled_actions
    }

    pub fn cancel_scheduled_action(&mut self, id: u32) -> bool {
        let before = self.scheduled_actions.len();
        self.scheduled_actions
            .retain(|scheduled| scheduled.id != id);
        let removed = self.scheduled_actions.len() != before;
        if removed {
            self.record_log(None, "info", format!("cancelled scheduled action {id}"));
        }
        removed
    }

    pub(crate) fn restore_scheduled_actions(&mut self, scheduled: Vec<ScheduledActions>) {
        self.next_scheduled_action = scheduled
            .iter()
            .map(|plan| plan.id)
            .max()
            .unwrap_or_default();
        self.scheduled_actions = scheduled;
        self.scheduled_actions
            .sort_by_key(|plan| (plan.due, plan.id));
    }

    /// Execute every one-shot plan whose deadline has arrived. Returns whether the durable queue
    /// changed, so the housekeeping owner knows to persist it after the in-memory transition.
    pub fn tick_scheduled_actions(&mut self) -> bool {
        self.tick_scheduled_actions_at(self.now())
    }

    pub fn tick_scheduled_actions_at(&mut self, now: i64) -> bool {
        let (due, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.scheduled_actions)
            .into_iter()
            .partition(|plan| plan.due <= now);
        self.scheduled_actions = waiting;
        if due.is_empty() {
            return false;
        }

        for plan in due {
            let mut problems = Vec::new();
            for action in plan.actions {
                let command = match action {
                    Action::Device {
                        binding,
                        command,
                        args,
                    } => Command::Device {
                        binding,
                        command,
                        args,
                    },
                    Action::Room {
                        room,
                        command,
                        args,
                    } => Command::Room {
                        room,
                        command,
                        args,
                    },
                    // Not a `Command`: nothing in the house changes, so there is nothing for a
                    // replica to replay — it is said once, here.
                    Action::Notify(notice) => {
                        let raised = self.at_time(now, |rt| rt.raise_notice(&notice));
                        problems.extend(raised.problems);
                        continue;
                    }
                };
                match Issued::new(command, Cause::Person(plan.surface), now).apply(self) {
                    Ok(outcome) => {
                        problems.extend(outcome.problems);
                        self.fire(&outcome.events);
                    }
                    Err(error) => problems.push(error),
                }
            }
            if problems.is_empty() {
                self.record_log(
                    None,
                    "info",
                    format!("scheduled action {} completed", plan.id),
                );
            } else {
                self.record_log(
                    None,
                    "warn",
                    format!(
                        "scheduled action {} completed with problems: {}",
                        plan.id,
                        problems.join("; ")
                    ),
                );
            }
        }
        true
    }

    fn matches(&self, trigger: &Trigger, event: &Event) -> bool {
        match (trigger, event) {
            (
                Trigger::State {
                    binding,
                    key,
                    to,
                    op,
                },
                Event::State {
                    binding: b,
                    key: k,
                    value,
                },
            ) => binding == b && key == k && to.as_ref().is_none_or(|want| op.holds(value, want)),
            (
                Trigger::Event {
                    binding,
                    name,
                    params,
                },
                Event::Notification {
                    binding: b,
                    name: n,
                    args,
                },
            ) => {
                // Subset, not equality. The trigger says what it cares about and ignores the
                // rest, so a driver that starts carrying an extra field does not silently stop
                // every rule written against it.
                binding == b
                    && name == n
                    && params.iter().all(|(k, want)| args.get(k) == Some(want))
            }
            _ => false,
        }
    }

    fn holds(&self, condition: &Condition) -> bool {
        match condition {
            Condition::State {
                binding,
                key,
                op,
                value,
            } => self
                .state_of(*binding)
                .and_then(|s| s.get(key))
                .is_some_and(|v| op.holds(v, value)),
            // Unknown state blocks the automation. Failing closed here is the important half
            // of the promise: a disconnected lamp must never be mistaken for an invitation to
            // overwrite a level somebody may have chosen at its switch.
            Condition::RoomLightsOff { room } => self.room_lights_are_off(*room),
            Condition::RoomLightsAt { room, level } => self.room_lights_are_at(*room, *level),
            Condition::TimeRange { after, before } => in_range(minutes_now(), after, before),
            Condition::SunRange {
                after,
                after_offset,
                before,
                before_offset,
            } => {
                let sun = self.sun_today();
                // Both ends have to exist. A polar summer has no sunset, so "while it is dark"
                // is not a window that is always open — it is a window that never opens.
                let (Some(a), Some(b)) = (sun.get(*after), sun.get(*before)) else {
                    return false;
                };
                let shift = |m: u32, by: i32| (m as i64 + by as i64).rem_euclid(24 * 60) as u32;
                in_minute_range(
                    minutes_now(),
                    shift(a, *after_offset),
                    shift(b, *before_offset),
                )
            }
            // An empty group holds: "all of nothing" is true, and a rule is not blocked by a
            // box someone has not filled in yet.
            Condition::All { of } => of.iter().all(|c| self.holds(c)),
            Condition::Any { of } => of.is_empty() || of.iter().any(|c| self.holds(c)),
            Condition::Not { of } => !self.holds(of),
        }
    }

    /// Evaluate a draft's conditions against the current house without firing it. The world
    /// simulator uses the same evaluator as the live engine, so its animation cannot disagree
    /// with whether the rule would currently pass its gate.
    pub fn automation_conditions_hold(&self, automation: &Automation) -> bool {
        automation
            .conditions
            .iter()
            .all(|condition| self.holds(condition))
    }

    /// Run every automation triggered by `events`, and by anything those automations cause.
    ///
    /// Called by [`Runtime::command`]'s caller rather than inside it, so a device command and
    /// the rules it sets off stay distinguishable — the UI shows "you did this, and then that
    /// happened".
    pub fn fire(&mut self, events: &[Event]) -> Vec<Fired> {
        let mut fired = Vec::new();
        let mut pending: Vec<Event> = events.to_vec();

        let mut rounds = 0;
        for _ in 0..MAX_CHAIN {
            if pending.is_empty() {
                break;
            }
            rounds += 1;
            // Every round re-arms, because a rule's own actions can satisfy or break another
            // rule's waiting period — a light coming on is exactly what a "has been dark for
            // ten minutes" rule needs to hear about.
            self.arm_timers(&pending);
            // Who is about, from the same events. The engine wants to know a sensor changed;
            // `moment` wants to know what that means about the house.
            self.track_presence(&pending);
            let mut next_round = Vec::new();

            // Data plane. The index answers "which rules named this signal at all", turning
            // what was a scan of every rule crossed with every event into a hash lookup per
            // event. It only *narrows*: `matches` still decides, so `to`, `op` and the rest
            // mean exactly what they did.
            let signals = pending.iter().filter_map(|e| match e {
                Event::State { binding, key, .. } => Some(program::Signal::State {
                    binding: *binding,
                    key,
                }),
                Event::Notification { binding, name, .. } => Some(program::Signal::Event {
                    binding: *binding,
                    name,
                }),
                _ => None,
            });
            let candidates: Vec<AutomationId> =
                program::candidates(&self.program.triggers, signals)
                    .into_iter()
                    .filter_map(|position| self.automations().get(position))
                    .filter(|a| a.enabled)
                    .filter(|a| {
                        a.triggers
                            .iter()
                            .any(|t| pending.iter().any(|e| self.matches(t, e)))
                    })
                    .map(|a| a.id)
                    .collect();

            pending.clear();

            for id in candidates {
                let Some((record, caused)) = self.run_automation(id) else {
                    continue;
                };
                next_round.extend(caused);
                fired.push(record);
            }

            pending = next_round;
        }

        // Reaching the limit with work still queued means a chain was cut, and a rule that
        // silently did not run is the worst kind of not running: the house looks like it
        // ignored somebody. Said out loud rather than left to be inferred from a light that
        // did not come on — the codebase's own rule about caps that truncate.
        if !pending.is_empty() {
            tracing::error!(
                "stopped after {rounds} rounds with {} event(s) still to consider \
                 — a rule's actions are re-triggering rules, which is a loop rather than a \
                 workload. The rules involved will not have run.",
                pending.len()
            );
        }
        fired
    }

    /// Run one automation's actions, if its conditions hold. Returns what it did and whatever
    /// the house reported as a result. The single place an automation is carried out, so a
    /// scheduled rule and a triggered one behave identically.
    fn run_automation(&mut self, id: AutomationId) -> Option<(Fired, Vec<Event>)> {
        let a = self.automation(id).cloned()?;
        if !a.conditions.iter().all(|c| self.holds(c)) {
            return None;
        }

        let mut record = Fired {
            automation: id,
            name: a.name.clone(),
            actions: Vec::new(),
            problems: Vec::new(),
        };
        let mut caused = Vec::new();
        self.journal_fired(id, &a.name);

        for action in &a.actions {
            match action {
                Action::Device {
                    binding,
                    command,
                    args,
                } => {
                    let name = self
                        .project
                        .binding(*binding)
                        .map(|b| b.name.clone())
                        .unwrap_or_default();
                    // Everything this action sets off is the rule's doing, not a person's.
                    // History has to say so, or the miner reads it back as fresh evidence for
                    // the rule that produced it.
                    match self.as_rule(id, |rt| rt.command(*binding, command, args)) {
                        Ok(evts) => {
                            record.actions.push(format!("{name}: {command}"));
                            caused.extend(evts);
                        }
                        Err(e) => record.problems.push(format!("{name}: {e}")),
                    }
                }
                Action::Room {
                    room,
                    command,
                    args,
                } => {
                    let name = self
                        .project
                        .room(*room)
                        .map(|r| r.title.clone())
                        .unwrap_or_default();
                    match self.as_rule(id, |rt| rt.room_command(*room, command, args)) {
                        Ok(outcome) => {
                            record.actions.push(format!("{name}: {command}"));
                            caused.extend(outcome.events);
                            record.problems.extend(outcome.problems);
                        }
                        Err(e) => record.problems.push(format!("{name}: {e}")),
                    }
                }
                Action::Notify(notice) => {
                    let raised = self.as_rule(id, |rt| rt.raise_notice(notice));
                    record.actions.push(format!("notify: {}", notice.title));
                    caused.extend(raised.events);
                    record.problems.extend(raised.problems);
                }
            }
        }
        if !record.problems.is_empty() {
            self.journal_automation_failed(id, &a.name, &record.problems);
        }

        // Raw, deliberately, and not through `rules_mut`: this runs every time any rule
        // fires, and a run counter changes nothing the trigger index is built from. Sending it
        // through the guard would recompile the whole program on the data plane — control-plane
        // work on the hot path, which is the thing this design exists to prevent.
        if let Some(stored) = self.automations_raw_mut().iter_mut().find(|x| x.id == id) {
            stored.runs += 1;
            stored.last_run = Some(now_iso());
        }
        Some((record, caused))
    }

    /// Run anything scheduled for the wall-clock minute we are now in, and whatever that sets
    /// off. Call it often — it does nothing until the minute changes.
    pub fn tick_schedules(&mut self) -> Vec<Fired> {
        // `self.now()`, not `unix_now()`: inside `at_time` the house is being run at a stated
        // instant, and a transition that reaches past that to the wall clock is not replayable.
        // See §0 on why that matters before there is a second controller.
        let now = self.now();
        // The *local* minute, so a rule set for 07:00 fires when the wall clock says so — which
        // on the morning the clocks change is not 3600 seconds after it was yesterday.
        let minute = (now + crate::house::clock::offset_minutes(now) * 60).div_euclid(60);
        if self.last_schedule_minute == Some(minute) {
            return Vec::new();
        }
        // The first tick only records where the clock is. A controller that restarts at 07:00
        // would otherwise run the 07:00 rules again, and doing something twice is worse than
        // missing it by a minute.
        let first = self.last_schedule_minute.is_none();
        self.last_schedule_minute = Some(minute);
        if first {
            return Vec::new();
        }

        let (of_day, day) = (
            crate::house::clock::minute_of_day(now),
            crate::house::clock::weekday(now),
        );
        // Computed once for the minute, not once per rule: every sun trigger in the house is
        // asking about the same sunset.
        let sun = self.sun_today();
        // Not indexed, and it does not need to be: this runs once when the wall-clock minute
        // changes, not per event. A scan of the rule set once a minute is free.
        let due: Vec<AutomationId> = self
            .automations()
            .iter()
            .filter(|a| a.enabled)
            .filter(|a| a.triggers.iter().any(|t| is_due(t, of_day, day, &sun)))
            .map(|a| a.id)
            .collect();

        let mut fired = Vec::new();
        for id in due {
            if let Some((record, caused)) = self.run_automation(id) {
                fired.push(record);
                // A schedule can set off the same chain any other trigger can.
                fired.extend(self.fire(&caused));
            }
        }
        fired
    }

    /// The sun's times for the day the house is currently being run at.
    ///
    /// `self.now()` rather than the wall clock, so replaying a sunset rule against last month
    /// asks about *last month's* sunset. Those are the same instant in a live house, which is
    /// why this was invisible; they are not the same in a backtest, a test, or a replayed
    /// command log.
    pub(crate) fn sun_today(&self) -> crate::house::sun::SunDay {
        self.sun_on(self.now())
    }

    /// The sun's times on the local day containing an instant.
    pub(crate) fn sun_on(&self, unix: i64) -> crate::house::sun::SunDay {
        let (lat, lon) = self.project.position();
        crate::house::sun::times(lat, lon, unix, tz_offset_at(unix))
    }

    /// Today's sunrise and sunset as `HH:MM`, for showing back to whoever set the position.
    /// Confirming the location by reading the times out is how a typo in a longitude gets
    /// caught, rather than by a porch light behaving oddly for a week.
    pub fn sun_times_today(&self) -> (Option<String>, Option<String>) {
        let day = self.sun_today();
        let hhmm = |m: Option<u32>| m.map(|m| format!("{:02}:{:02}", m / 60, m % 60));
        (hhmm(day.sunrise), hhmm(day.sunset))
    }

    // -- waiting -----------------------------------------------------------------------------
    //
    // `StateFor` and a self-clearing sensor are the same shape of problem: something has to
    // happen if nothing else happens first. Both are cancellable timers rather than delays,
    // because the interesting case is the cancellation — motion at minute nine of a ten-minute
    // wait must reset it, not be ignored.

    /// Arm and disarm timers in response to state changes.
    fn arm_timers(&mut self, events: &[Event]) {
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

            // Same narrowing for the waiting rules: only those that named this binding and
            // key can have a timer to arm or disarm.
            let mut arm: Vec<(i64, Timer)> = Vec::new();
            let mut disarm: Vec<Timer> = Vec::new();
            let watching: Vec<usize> = self.program.triggers.state_for(*binding, key).to_vec();
            for a in watching
                .into_iter()
                .filter_map(|position| self.automations().get(position))
                .filter(|a| a.enabled)
            {
                for (index, t) in a.triggers.iter().enumerate() {
                    let Trigger::StateFor {
                        binding: b,
                        key: k,
                        to,
                        for_seconds,
                    } = t
                    else {
                        continue;
                    };
                    if b != binding || k != key {
                        continue;
                    }
                    let timer = Timer::StateFor {
                        automation: a.id,
                        trigger: index,
                    };
                    if to == value {
                        arm.push((now + *for_seconds as i64, timer));
                    } else {
                        // Left the value it was waiting on. This is the line that makes
                        // "no motion for ten minutes" mean what it says.
                        disarm.push(timer);
                    }
                }
            }

            // A boolean sensor whose contract says it self-clears.
            if key == "detected" {
                let seconds = self
                    .contract_of(*binding)
                    .and_then(|c| c.cap("auto_clear_seconds").as_u64())
                    .filter(|s| *s > 0);
                if let Some(seconds) = seconds {
                    let timer = Timer::AutoClear { binding: *binding };
                    if value == &json!(true) {
                        arm.push((now + seconds as i64, timer));
                    } else {
                        // It reported its own clear after all — nothing left to do for it.
                        disarm.push(timer);
                    }
                }
            }

            for timer in disarm {
                self.timers.retain(|p| p.what != timer);
            }
            for (due, what) in arm {
                // Re-arming replaces rather than stacks: entering the value again restarts the
                // clock, and two timers for one trigger would fire the rule twice.
                self.timers.retain(|p| p.what != what);
                self.timers.push(Pending { due, what });
            }
        }
    }

    /// Run anything whose wait is over. Call it often; it does nothing until something is due.
    pub fn tick_timers(&mut self) -> Vec<Fired> {
        let now = self.now();
        self.tick_timers_at(now)
    }

    /// The same, at a given time — so a test can watch a ten-minute rule fire without waiting
    /// ten minutes.
    pub fn tick_timers_at(&mut self, now: i64) -> Vec<Fired> {
        let due: Vec<Timer> = self
            .timers
            .iter()
            .filter(|p| p.due <= now)
            .map(|p| p.what.clone())
            .collect();
        if due.is_empty() {
            return Vec::new();
        }
        self.timers.retain(|p| p.due > now);

        // Pinned for the whole cascade: a sensor cleared by this tick arms its rule's wait from
        // *this* moment, not from whenever the arithmetic ran.
        self.at_time(now, |rt| {
            let mut fired = Vec::new();
            for what in due {
                match what {
                    Timer::StateFor { automation, .. } => {
                        // Disabling a rule does not reach into the timer list, so a rule turned
                        // off while it was counting down still has an entry here. Checked at
                        // firing time rather than cleaned up at disable time, because that is
                        // the one place it cannot be got wrong.
                        if !rt.automation(automation).is_some_and(|a| a.enabled) {
                            continue;
                        }
                        // The state is still what it was when this armed — leaving it would have
                        // disarmed us — so there is nothing more to check than the conditions,
                        // which `run_automation` does.
                        if let Some((record, caused)) = rt.run_automation(automation) {
                            fired.push(record);
                            fired.extend(rt.fire(&caused));
                        }
                    }
                    Timer::AutoClear { binding } => {
                        // Core writes the clear the device never sent. Attributed to the device,
                        // because that is whose reading this stands in for.
                        let events = rt.clear_sensor(binding);
                        fired.extend(rt.fire(&events));
                    }
                }
            }
            fired
        })
    }

    /// Write `detected = false` for a sensor that does not report its own clear.
    fn clear_sensor(&mut self, binding: BindingId) -> Vec<Event> {
        self.force_state(binding, "detected", json!(false))
    }

    /// Issue a command and run whatever it sets off. What a keypad, the UI, and the assistant
    /// all actually want.
    pub fn command_and_fire(
        &mut self,
        binding: BindingId,
        cmd: &str,
        args: &Args,
    ) -> Result<(Vec<Event>, Vec<Fired>), crate::runtime::DispatchError> {
        let events = self.command(binding, cmd, args)?;
        let fired = self.fire(&events);
        Ok((events, fired))
    }

    /// Feed the outside world in, and run whatever it sets off. This is the path a motion
    /// sensor's report takes.
    pub fn deliver_and_fire(
        &mut self,
        device: crate::driver::DeviceId,
        note: &str,
        args: &Args,
    ) -> Result<(Vec<Event>, Vec<Fired>), crate::runtime::DispatchError> {
        let events = self.deliver(device, note, args)?;
        let fired = self.fire(&events);
        Ok((events, fired))
    }

    /// Say a device reported something, and run whatever that sets off.
    ///
    /// The same ending as [`deliver_and_fire`](Self::deliver_and_fire) from a different
    /// beginning — see [`report_as_device`](crate::runtime::Runtime::report_as_device) for why
    /// the beginning has to be different. Firing the rules is the entire point: a press that
    /// reached the journal and not the engine would test nothing.
    pub fn report_and_fire(
        &mut self,
        binding: BindingId,
        name: &str,
        args: &Args,
        surface: crate::runtime::Surface,
    ) -> Result<(Vec<Event>, Vec<Fired>), crate::runtime::DispatchError> {
        let events = self.report_as_device(binding, name, args, surface)?;
        let fired = self.fire(&events);
        Ok((events, fired))
    }
}

/// Whether a rule refers to any of these bindings — used when a device goes away, since a
/// rule pointing at nothing would just fail every time it fired.
pub fn mentions(a: &Automation, bindings: &[BindingId]) -> bool {
    let trigger = a.triggers.iter().any(|t| match t {
        Trigger::State { binding, .. }
        | Trigger::StateFor { binding, .. }
        | Trigger::Event { binding, .. } => bindings.contains(binding),
        Trigger::Time { .. } | Trigger::Sun { .. } => false,
    });
    let action = a.actions.iter().any(|act| match act {
        Action::Device { binding, .. } => bindings.contains(binding),
        Action::Room { .. } => false,
        Action::Notify(n) => n.camera.is_some_and(|c| bindings.contains(&c)),
    });
    let condition = a.conditions.iter().any(|c| mentions_condition(c, bindings));
    trigger || action || condition
}

/// Take a device out of a rule rather than throwing the rule away with it.
///
/// A rule is several sentences and only one of them was about the device that went. "When the
/// front door opens, if it is after dark, turn on the hall light and the porch light" should
/// not stop existing because the porch light was replaced — it should turn on the hall light.
/// Deleting the whole rule was the old behaviour and it lost work nobody meant to give up.
///
/// Returns whether anything worth running is left. A rule with no trigger can never fire and a
/// rule with no action would do nothing if it did, so those two go — they are not rules any
/// more, they are wreckage that reads like one.
///
/// A condition that named the device goes too. It can never be evaluated again, and leaving it
/// in makes the rule permanently unable to pass its own guard, which looks exactly like a rule
/// that is broken for no reason. Dropping it widens what the rule allows, which is why it is
/// worth saying out loud: see the count reported by `Runtime::forget`.
pub fn forget_bindings(a: &mut Automation, bindings: &[BindingId]) -> bool {
    a.triggers.retain(|t| match t {
        Trigger::State { binding, .. }
        | Trigger::StateFor { binding, .. }
        | Trigger::Event { binding, .. } => !bindings.contains(binding),
        Trigger::Time { .. } | Trigger::Sun { .. } => true,
    });
    a.actions.retain_mut(|act| match act {
        Action::Device { binding, .. } => !bindings.contains(binding),
        Action::Room { .. } => true,
        // The camera went, not the news: still say it, without the picture.
        Action::Notify(n) => {
            if n.camera.is_some_and(|c| bindings.contains(&c)) {
                n.camera = None;
            }
            true
        }
    });
    a.conditions.retain_mut(|c| keep_condition(c, bindings));
    !a.triggers.is_empty() && !a.actions.is_empty()
}

/// One condition, with the device taken out of it. `false` means the condition itself should
/// go. A group that loses every member goes with them: an `all` of nothing passes always and an
/// `any` of nothing passes never, and neither is what the person who wrote it meant.
fn keep_condition(c: &mut Condition, bindings: &[BindingId]) -> bool {
    match c {
        Condition::State { binding, .. } => !bindings.contains(binding),
        Condition::RoomLightsOff { .. }
        | Condition::RoomLightsAt { .. }
        | Condition::TimeRange { .. }
        | Condition::SunRange { .. } => true,
        Condition::All { of } | Condition::Any { of } => {
            of.retain_mut(|x| keep_condition(x, bindings));
            !of.is_empty()
        }
        Condition::Not { of } => keep_condition(of, bindings),
    }
}

/// Conditions nest, so this recurses into `all`/`any`/`not` groups.
fn mentions_condition(c: &Condition, bindings: &[BindingId]) -> bool {
    match c {
        Condition::State { binding, .. } => bindings.contains(binding),
        Condition::RoomLightsOff { .. }
        | Condition::RoomLightsAt { .. }
        | Condition::TimeRange { .. }
        | Condition::SunRange { .. } => false,
        Condition::All { of } | Condition::Any { of } => {
            of.iter().any(|x| mentions_condition(x, bindings))
        }
        Condition::Not { of } => mentions_condition(of, bindings),
    }
}

/// Validate room references at every nesting level. A condition that silently never passes is
/// harder to diagnose than a rejected draft, especially when it exists solely to protect a
/// person's manual lighting choice.
fn validate_condition_rooms(rt: &Runtime, condition: &Condition, problems: &mut Vec<String>) {
    match condition {
        Condition::RoomLightsOff { room } | Condition::RoomLightsAt { room, .. } => {
            if rt.project.room(*room).is_none() {
                problems.push(format!("condition refers to unknown room {room}"));
            } else if rt.room_light_roots(*room).is_empty() {
                let name = rt
                    .project
                    .room(*room)
                    .map(|known| known.title.clone())
                    .unwrap_or_else(|| room.to_string());
                problems.push(format!(
                    "{name} has no lights to test before changing their level"
                ));
            }
        }
        Condition::All { of } | Condition::Any { of } => {
            for nested in of {
                validate_condition_rooms(rt, nested, problems);
            }
        }
        Condition::Not { of } => validate_condition_rooms(rt, of, problems),
        Condition::State { .. } | Condition::TimeRange { .. } | Condition::SunRange { .. } => {}
    }
}

/// UTC, RFC 3339 — `2026-08-07T14:30:00Z`. Only ever read by a person, but it is a rule's
/// "when did this last fire", so it has to be a date somebody can act on.
pub fn now_iso() -> String {
    jiff::Timestamp::now().to_string()
}

/// A friendlier shape for the assistant to emit, compiled into the real format.
///
/// A local 8B model writing nested tagged unions gets it wrong often enough to matter; naming
/// devices in words and letting core resolve them is far more reliable.
#[derive(Debug, Clone, Deserialize)]
pub struct DraftAutomation {
    pub name: String,
    /// Device whose change starts it. Absent when the rule runs on the clock instead.
    #[serde(default)]
    pub when_device: Option<String>,
    /// Room containing the trigger device. Kept separate from `when_device` because imported
    /// devices commonly share a generic name (`Occupancy sensor`) across every room.
    #[serde(default)]
    pub when_room: Option<String>,
    /// Time of day it runs, `HH:MM`. "Every morning at seven" names no device at all.
    #[serde(default)]
    pub when_time: Option<String>,
    /// Days the time applies to, `0` Sunday to `6` Saturday. Empty means every day.
    #[serde(default)]
    pub when_days: Vec<u8>,
    /// State key — `detected`, `level`, `on`.
    #[serde(default)]
    pub when_key: Option<String>,
    /// Notification that starts it, for a device that reports events rather than state —
    /// `clicked`, `held`. A keypad has no `when_key` to give: a press happens and is over, and
    /// nothing about the keypad is different afterwards. Mutually exclusive with `when_key`.
    #[serde(default)]
    pub when_event: Option<String>,
    /// Which one, when the device is several things — `{"key": 2}` for the Up key of a keypad.
    ///
    /// A keypad is one binding with however many keys on it, so naming the binding says which
    /// remote and nothing about which key. Omitted means any key of it, which is what somebody
    /// asking for "when I touch the hall dimmer" meant.
    #[serde(default)]
    pub when_params: Args,
    /// Value it must become.
    #[serde(default)]
    pub when_becomes: Option<Value>,
    /// Seconds it must stay that way first. "When the kitchen has been empty for ten minutes"
    /// is `when_becomes = false`, `when_for_seconds = 600`.
    #[serde(default)]
    pub when_for_seconds: Option<u32>,
    /// Sunrise or sunset instead of a clock time, with `when_offset_minutes`.
    #[serde(default)]
    pub when_sun: Option<SunEvent>,
    #[serde(default)]
    pub when_offset_minutes: i32,
    #[serde(default)]
    pub only_between: Option<(String, String)>,
    /// `["sunset", "sunrise"]` — only while it is dark, all year, without editing.
    #[serde(default)]
    pub only_between_sun: Option<(SunEvent, SunEvent)>,
    /// Levels an automatic off action is allowed to clear. If the current level differs, a
    /// person or another rule took ownership after the corresponding arrival rule.
    #[serde(default)]
    pub only_if_levels: Vec<u8>,
    pub then: Vec<DraftAction>,
    /// Who wrote it — `ai` when the assistant did, `ui` when someone built it by hand.
    /// Shown in the editor so nobody has to wonder where a rule came from.
    #[serde(default = "authored_by_ai")]
    pub created_by: String,
}

fn authored_by_ai() -> String {
    "ai".into()
}

#[derive(Debug, Clone, Deserialize)]
pub struct DraftAction {
    /// An individual device or an existing device-group name. Optional only when
    /// `target_room` names a whole-room action.
    #[serde(default)]
    pub device: String,
    /// A room whose devices should be addressed together. This is the clear spelling exposed to
    /// AI tools; `is_room` plus `device = <room>` remains accepted for older callers.
    #[serde(default)]
    pub target_room: Option<String>,
    /// Room containing this particular device. Each lookup carries its own scope so a bathroom
    /// sensor may drive a hall light without either generic device name becoming ambiguous.
    #[serde(default)]
    pub room: Option<String>,
    pub command: String,
    #[serde(default)]
    pub args: Args,
    #[serde(default)]
    pub is_room: bool,
}

impl DraftAutomation {
    /// Every device this draft names, as its author wrote them.
    ///
    /// So a caller can check the names against the house *before* [`Self::compile`] resolves them
    /// generously. A person saying roughly the right thing should be understood; a machine naming a
    /// device that does not exist should be told so.
    pub fn device_names(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(device) = &self.when_device {
            out.push(device.clone());
        }
        for action in &self.then {
            if action.target_room.is_none() && !action.is_room && !action.device.is_empty() {
                out.push(action.device.clone());
            }
        }
        out
    }

    /// Resolve names to bindings and pick a sensible default trigger key.
    pub fn compile(&self, rt: &Runtime, room: Option<RoomId>) -> Result<Automation, String> {
        let resolve_scope = |named: &Option<String>| -> Result<Option<RoomId>, String> {
            named
                .as_ref()
                .map(|name| {
                    crate::api::ai::resolve_room(&rt.project, name).map_err(|e| e.to_string())
                })
                .transpose()
        };

        // A model may express “bathroom lights” as a room action while calling its trigger only
        // “Zigbee occupancy sensor”. If exactly one room is explicit anywhere in that draft, it
        // is safe and considerably more useful to scope the unnamed lookup there. More than one
        // room remains explicit-per-device territory and is never guessed.
        let mut named_scopes = Vec::new();
        if let Some(id) = resolve_scope(&self.when_room)? {
            named_scopes.push(id);
        }
        for action in &self.then {
            let candidate = action
                .target_room
                .as_ref()
                .or_else(|| action.is_room.then_some(&action.device))
                .or(action.room.as_ref());
            if let Some(name) = candidate {
                let id =
                    crate::api::ai::resolve_room(&rt.project, name).map_err(|e| e.to_string())?;
                if !named_scopes.contains(&id) {
                    named_scopes.push(id);
                }
            }
        }
        let draft_scope = resolve_scope(&self.when_room)?
            .or_else(|| (named_scopes.len() == 1).then(|| named_scopes[0]))
            .or(room);

        let trigger = match (&self.when_sun, &self.when_time, &self.when_device) {
            (Some(event), _, _) => Trigger::Sun {
                event: *event,
                offset: self.when_offset_minutes,
                days: self.when_days.clone(),
            },
            (None, Some(at), _) => Trigger::Time {
                at: at.clone(),
                days: self.when_days.clone(),
            },
            (None, None, Some(device)) => {
                let binding = crate::api::ai::resolve_device(rt, device, draft_scope)
                    .map_err(|e| e.to_string())?;

                // A press is not a state, so it is named outright instead of inferred. There is
                // nothing about a keypad that is different after somebody uses it, and so nothing
                // for a state trigger to watch: `clicked` happens and is over.
                if let Some(name) = self.when_event.clone().filter(|n| !n.is_empty()) {
                    if self.when_key.is_some() {
                        return Err(
                            "a rule starts on a state change or on an event, not both — give \
                             when_key or when_event"
                                .into(),
                        );
                    }
                    let sends = rt
                        .contract_of(binding)
                        .map(|c| c.notifications.clone())
                        .unwrap_or_default();
                    if !sends.iter().any(|n| *n == name) {
                        return Err(match sends.is_empty() {
                            true => format!("{device} does not send anything to trigger on"),
                            false => format!(
                                "{device} does not send `{name}` — it sends {}",
                                sends.join(", ")
                            ),
                        });
                    }
                    Trigger::Event {
                        binding,
                        name,
                        params: self.when_params.clone(),
                    }
                } else {
                    // "when the motion sensor is triggered" does not name a state key. Infer it
                    // from what the device actually reports rather than making the model guess.
                    let key = match &self.when_key {
                        Some(k) => k.clone(),
                        None => {
                            let kind = rt
                                .project
                                .binding(binding)
                                .map(|b| b.proxy_type.clone())
                                .unwrap_or_default();
                            match kind.as_str() {
                                "sensor" => "detected",
                                "light" | "switch" => "on",
                                "lock" => "locked",
                                "contact" => "closed",
                                _ => "on",
                            }
                            .to_string()
                        }
                    };

                    // Refuse a state key the device does not have, rather than saving a rule that
                    // can never fire. The inference above falls back to `on`, which was harmless
                    // while every class had one and is not once a class reports only events: a
                    // keypad would take `on`, pass every check, be reported back as created, and
                    // then sit there for good. Naming what it *does* send is what lets the model
                    // try again with `when_event` instead of the household finding out in a month.
                    // State belongs to the binding's declared proxy type, even when a dynamic
                    // adapter child's narrowed contract has not been re-inventoried yet. Falling
                    // through `contract_of` used the coordinator manifest after a disconnected
                    // restart, so an occupancy binding was told it had bridge events such as
                    // `child_count_changed` and no `detected` state. The project binding is the
                    // durable semantic identity; capabilities only narrow commands/events.
                    if let Some(states) = rt
                        .project
                        .binding(binding)
                        .and_then(|record| rt.proxies.get(&record.proxy_type))
                        .map(|p| p.state.keys().cloned().collect::<Vec<_>>())
                        && !states.iter().any(|s| *s == key)
                    {
                        let sends = rt
                            .contract_of(binding)
                            .map(|c| c.notifications.clone())
                            .unwrap_or_default();
                        return Err(match (states.is_empty(), sends.is_empty()) {
                            (_, false) => format!(
                                "{device} has no `{key}` to watch — it reports events, so use \
                                 when_event with one of: {}",
                                sends.join(", ")
                            ),
                            (false, true) => {
                                format!(
                                    "{device} has no `{key}` — it reports {}",
                                    states.join(", ")
                                )
                            }
                            (true, true) => format!("{device} reports nothing to trigger on"),
                        });
                    }

                    // Tool callers occasionally wrap a scalar as `{ "value": false }`, the
                    // same shape used by several event APIs. The friendly draft contract asks
                    // for the scalar itself; unwrap that harmless single-field spelling. Reject
                    // every other object: `{ "false": true }` is not a state and accepting it
                    // creates a rule that can never fire while reporting success to the resident.
                    let to = self.when_becomes.clone().unwrap_or(json!(true));
                    let to = match to {
                        Value::Object(mut object) if object.len() == 1 && object.contains_key("value") => {
                            object.remove("value").expect("value key checked")
                        }
                        Value::Object(_) => {
                            return Err("when_becomes must be a scalar value such as true or false, not an object".into());
                        }
                        other => other,
                    };
                    match self.when_for_seconds.filter(|s| *s > 0) {
                        Some(for_seconds) => Trigger::StateFor {
                            binding,
                            key,
                            to,
                            for_seconds,
                        },
                        None => Trigger::State {
                            binding,
                            key,
                            to: Some(to),
                            op: Cmp::Eq,
                        },
                    }
                }
            }
            (None, None, None) => {
                return Err(
                    "a rule needs something to start it: a device, a time, or the sun".into(),
                );
            }
        };

        let mut actions = Vec::new();
        for a in &self.then {
            if let Some(room_name) = a
                .target_room
                .as_ref()
                .or_else(|| a.is_room.then_some(&a.device))
            {
                let room_id = crate::api::ai::resolve_room(&rt.project, room_name)
                    .map_err(|e| e.to_string())?;
                actions.push(Action::Room {
                    room: room_id,
                    command: a.command.clone(),
                    args: a.args.clone(),
                });
            } else {
                if a.device.trim().is_empty() {
                    return Err("each action needs a device/group or target_room".into());
                }
                let action_scope = resolve_scope(&a.room)?.or(draft_scope);
                let binding = crate::api::ai::resolve_device(rt, &a.device, action_scope)
                    .map_err(|e| e.to_string())?;
                actions.push(Action::Device {
                    binding,
                    command: a.command.clone(),
                    // A rule is written in the words someone spoke — "set it to seventy" on
                    // a Fahrenheit thermostat — and stored for months. Convert now, or it
                    // misbehaves the first night it fires and nobody is awake to hear why.
                    args: crate::api::ai::to_wire_units(&a.args),
                });
            }
        }

        let mut conditions = Vec::new();
        if let Some((after, before)) = &self.only_between {
            conditions.push(Condition::TimeRange {
                after: after.clone(),
                before: before.clone(),
            });
        }
        if let Some((after, before)) = &self.only_between_sun {
            conditions.push(Condition::SunRange {
                after: *after,
                after_offset: 0,
                before: *before,
                before_offset: 0,
            });
        }
        protect_automatic_light_off_levels(rt, &actions, &self.only_if_levels, &mut conditions);

        protect_automatic_light_levels(
            rt,
            std::slice::from_ref(&trigger),
            &actions,
            &mut conditions,
        );

        Ok(Automation {
            id: 0,
            name: self.name.clone(),
            enabled: true,
            triggers: vec![trigger],
            conditions,
            actions,
            created_by: self.created_by.clone(),
            runs: 0,
            last_run: None,
        })
    }
}

/// Add fail-closed ownership guards to lighting actions that happen without a person pressing a
/// button at that moment.
///
/// This is a compiler policy as well as prompt guidance. A model omitting one field must not turn
/// into an occupancy rule flattening the level somebody selected manually. Keypad/event rules are
/// exempt because applying the selected scene/level is the person's immediate action.
pub(crate) fn protect_automatic_light_levels(
    rt: &Runtime,
    triggers: &[Trigger],
    actions: &[Action],
    conditions: &mut Vec<Condition>,
) {
    if triggers
        .iter()
        .all(|trigger| matches!(trigger, Trigger::Event { .. }))
    {
        return;
    }

    for action in actions {
        let guard = match action {
            Action::Room { room, command, .. } if command == "all_lights_on" => {
                Some(Condition::RoomLightsOff { room: *room })
            }
            Action::Device {
                binding, command, ..
            } if matches!(command.as_str(), "on" | "set_level")
                && rt.project.binding(*binding).is_some_and(|known| {
                    matches!(known.proxy_type.as_str(), "light" | "switch")
                }) =>
            {
                Some(Condition::State {
                    binding: *binding,
                    key: "on".into(),
                    op: Cmp::Eq,
                    value: Value::Bool(false),
                })
            }
            _ => None,
        };
        if let Some(guard) = guard.filter(|guard| !conditions.contains(guard)) {
            conditions.push(guard);
        }
    }
}

/// Add the other half of automatic ownership: an off action may clear only a level its paired
/// on variant set. A person moving away from that value revokes ownership without another flag.
pub(crate) fn protect_automatic_light_off_levels(
    rt: &Runtime,
    actions: &[Action],
    levels: &[u8],
    conditions: &mut Vec<Condition>,
) {
    if levels.is_empty() {
        return;
    }
    for action in actions {
        let guards: Vec<Condition> = match action {
            Action::Room { room, command, .. } if command == "all_lights_off" => levels
                .iter()
                .map(|level| Condition::RoomLightsAt {
                    room: *room,
                    level: (*level).min(100),
                })
                .collect(),
            Action::Device {
                binding, command, ..
            } if command == "off"
                && rt.project.binding(*binding).is_some_and(|known| {
                    matches!(known.proxy_type.as_str(), "light" | "switch")
                }) =>
            {
                if rt
                    .contract_of(*binding)
                    .is_some_and(|contract| contract.supports("set_level"))
                {
                    levels
                        .iter()
                        .map(|level| Condition::State {
                            binding: *binding,
                            key: "level".into(),
                            op: Cmp::Eq,
                            value: Value::from((*level).min(100)),
                        })
                        .collect()
                } else {
                    vec![Condition::State {
                        binding: *binding,
                        key: "on".into(),
                        op: Cmp::Eq,
                        value: Value::Bool(true),
                    }]
                }
            }
            _ => Vec::new(),
        };
        let guard = match guards.len() {
            0 => None,
            1 => guards.into_iter().next(),
            _ => Some(Condition::Any { of: guards }),
        };
        if let Some(guard) = guard.filter(|guard| !conditions.contains(guard)) {
            conditions.push(guard);
        }
    }
}

#[cfg(test)]
mod time_tests {
    use super::{Cmp, SunEvent, Trigger, in_minute_range, in_range, is_due};
    use crate::house::clock::weekday;
    use serde_json::json;

    #[test]
    fn a_schedule_knows_what_day_it_is() {
        // Answered by the real calendar rather than by dividing seconds, which is what makes it
        // right the week the clocks change.
        //
        // Asserted as a relationship rather than as fixed numbers, because `weekday` reads the
        // *house's* zone: "the epoch was a Thursday" is only true in UTC, and pinning it made
        // this test assert where the developer lives. `clock` covers the zone arithmetic itself
        // against zones it names explicitly.
        let start = weekday(0);
        assert!(start < 7);

        // Seven local days later is the same weekday, whatever zone the house is in and whether
        // or not the clocks changed in between.
        for week in 1..=3 {
            assert_eq!(
                weekday(week * 7 * 86_400),
                start,
                "a week later is the same day of the week"
            );
        }

        // And consecutive days advance by one, wrapping Saturday to Sunday.
        for day in 0..14i64 {
            let today = weekday(day * 86_400);
            let tomorrow = weekday((day + 1) * 86_400);
            assert_eq!(tomorrow, (today + 1) % 7, "day {day} to {}", day + 1);
        }
    }

    /// A day with the sun where the tests want it: up at 06:00, down at 21:00.
    fn a_day() -> crate::house::sun::SunDay {
        crate::house::sun::SunDay {
            sunrise: Some(6 * 60),
            sunset: Some(21 * 60),
        }
    }

    #[test]
    fn a_schedule_is_due_on_its_own_days_only() {
        let sun = a_day();
        let weekdays = Trigger::Time {
            at: "07:00".into(),
            days: vec![1, 2, 3, 4, 5],
        };
        let daily = Trigger::Time {
            at: "07:00".into(),
            days: vec![],
        };
        // 07:00 is minute 420. Monday is 1, Sunday is 0.
        assert!(is_due(&weekdays, 420, 1, &sun));
        assert!(!is_due(&weekdays, 420, 0, &sun));
        assert!(!is_due(&weekdays, 419, 1, &sun));
        assert!(is_due(&daily, 420, 0, &sun));
        // A time nobody can read is never due, rather than due every minute.
        assert!(!is_due(
            &Trigger::Time {
                at: "seven".into(),
                days: vec![]
            },
            420,
            1,
            &sun
        ));
        // And nothing else is ever on the clock.
        assert!(!is_due(
            &Trigger::Event {
                binding: 1,
                name: "x".into(),
                params: Default::default(),
            },
            420,
            1,
            &sun
        ));
    }

    #[test]
    fn a_sun_trigger_is_due_at_the_suns_minute_not_a_fixed_one() {
        let sun = a_day();
        let at_sunset = Trigger::Sun {
            event: SunEvent::Sunset,
            offset: 0,
            days: vec![],
        };
        assert!(is_due(&at_sunset, 21 * 60, 3, &sun));
        assert!(!is_due(&at_sunset, 21 * 60 + 1, 3, &sun));

        // Half an hour before, and half an hour after.
        let before = Trigger::Sun {
            event: SunEvent::Sunset,
            offset: -30,
            days: vec![],
        };
        assert!(is_due(&before, 20 * 60 + 30, 3, &sun));
        let after = Trigger::Sun {
            event: SunEvent::Sunrise,
            offset: 45,
            days: vec![],
        };
        assert!(is_due(&after, 6 * 60 + 45, 3, &sun));

        // An offset that crosses midnight wraps rather than falling off the end of the day.
        let late = Trigger::Sun {
            event: SunEvent::Sunset,
            offset: 200,
            days: vec![],
        };
        assert!(
            is_due(&late, 20, 3, &sun),
            "21:00 plus 200 minutes is 00:20"
        );
    }

    #[test]
    fn a_sun_trigger_waits_when_the_sun_does_not_set() {
        // A polar summer. Firing at whatever minute the arithmetic produced would put a
        // "turn the lights on at dusk" rule at an arbitrary hour of a bright night.
        let midnight_sun = crate::house::sun::SunDay {
            sunrise: None,
            sunset: None,
        };
        let at_sunset = Trigger::Sun {
            event: SunEvent::Sunset,
            offset: 0,
            days: vec![],
        };
        for minute in [0, 6 * 60, 12 * 60, 21 * 60, 23 * 60 + 59] {
            assert!(
                !is_due(&at_sunset, minute, 3, &midnight_sun),
                "minute {minute}"
            );
        }
    }

    #[test]
    fn a_solar_window_wraps_midnight_like_a_typed_one() {
        // Sunset 21:00 to sunrise 06:00 — dark is the window that crosses midnight, and it is
        // the one nearly every suggestion about lighting will carry.
        assert!(in_minute_range(23 * 60, 21 * 60, 6 * 60));
        assert!(in_minute_range(2 * 60, 21 * 60, 6 * 60));
        assert!(!in_minute_range(12 * 60, 21 * 60, 6 * 60));
        // The boundary minute belongs to the window it opens, not the one it closes.
        assert!(in_minute_range(21 * 60, 21 * 60, 6 * 60));
        assert!(!in_minute_range(6 * 60, 21 * 60, 6 * 60));
    }

    #[test]
    fn comparisons_only_order_numbers() {
        assert!(Cmp::Gt.holds(&json!(21.6), &json!(21.5)));
        assert!(!Cmp::Gt.holds(&json!(21.5), &json!(21.5)));
        assert!(Cmp::Lte.holds(&json!(21.5), &json!(21.5)));
        assert!(Cmp::Eq.holds(&json!("heat"), &json!("heat")));
        assert!(Cmp::Ne.holds(&json!("heat"), &json!("cool")));
        // Ordering a string is a bug, not a question — it does not hold either way.
        assert!(!Cmp::Gt.holds(&json!("heat"), &json!("cool")));
        assert!(!Cmp::Lt.holds(&json!("heat"), &json!("cool")));
    }

    #[test]
    fn a_rule_written_before_comparisons_still_loads() {
        let old: super::Condition = toml::from_str(
            r#"kind = "state"
binding = 3
key = "detected"
equals = true"#,
        )
        .expect("old spelling parses");
        assert_eq!(
            old,
            super::Condition::State {
                binding: 3,
                key: "detected".into(),
                op: Cmp::Eq,
                value: json!(true),
            },
        );
    }

    #[test]
    fn a_window_that_wraps_midnight_still_works() {
        // "after 10pm" almost always means "until morning".
        assert!(in_range(23 * 60, "22:00", "06:00"));
        assert!(in_range(2 * 60, "22:00", "06:00"));
        assert!(!in_range(12 * 60, "22:00", "06:00"));
        // And a normal daytime window.
        assert!(in_range(12 * 60, "09:00", "17:00"));
        assert!(!in_range(20 * 60, "09:00", "17:00"));
    }
}

/// Mutable access to the rule set, with the trigger index rebuilt on the way out.
///
/// The whole value is in what it makes impossible. Three separate places in this codebase have
/// documented an invariant and then broken it a line later — I/O under the runtime lock, a
/// "snapshot" that takes the lock, a route cache that was never written. Derived state kept in
/// step by remembering is derived state that drifts, so this one is kept in step by the
/// borrow checker instead.
pub(crate) struct RulesMut<'a> {
    rt: &'a mut Runtime,
}

impl std::ops::Deref for RulesMut<'_> {
    type Target = Vec<Automation>;
    fn deref(&self) -> &Vec<Automation> {
        self.rt.automations_raw()
    }
}

impl std::ops::DerefMut for RulesMut<'_> {
    fn deref_mut(&mut self) -> &mut Vec<Automation> {
        self.rt.automations_raw_mut()
    }
}

impl Drop for RulesMut<'_> {
    fn drop(&mut self) {
        self.rt.recompile();
    }
}
