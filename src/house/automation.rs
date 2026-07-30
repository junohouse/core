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
use crate::house::project::{BindingId, RoomId};
use crate::runtime::{Event, Runtime};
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
    },
    /// A notification, whether or not it changed state — a button press.
    Event {
        binding: BindingId,
        name: String,
    },
    /// A time of day, `HH:MM`. Nothing in the house has to happen for this to fire, so it is
    /// driven by [`Runtime::tick_schedules`] rather than by an event.
    Time {
        at: String,
        /// Days it runs on, `0` Sunday to `6` Saturday. Empty means every day.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        days: Vec<u8>,
    },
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
    /// Between two times of day, `HH:MM`. Wraps midnight, because "after 10pm" usually means
    /// "until morning".
    TimeRange { after: String, before: String },
    /// Every one of these must hold. The top-level list is already an `all`; this exists so a
    /// rule can say "A, and either B or C" without a second rule.
    All { #[serde(default)] of: Vec<Condition> },
    /// Any one of these is enough.
    Any { #[serde(default)] of: Vec<Condition> },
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

/// Minutes to add to UTC to get this house's wall clock.
///
/// ponytail: `JUNO_TZ_OFFSET` (minutes, e.g. `-300`), read once. std has no local-time API and
/// a real timezone database is a dependency and a data file; a fixed offset is wrong twice a
/// year in DST countries. The knob exists because "at 22:00" has to mean the clock on the wall
/// — swap this for a tz crate when someone is bitten by the March change.
fn tz_offset() -> i64 {
    use std::sync::OnceLock;
    static OFFSET: OnceLock<i64> = OnceLock::new();
    *OFFSET.get_or_init(|| {
        std::env::var("JUNO_TZ_OFFSET")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(0)
    })
}

/// Local seconds since the epoch — UTC shifted onto the wall clock.
fn local_now() -> i64 {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    secs + tz_offset() * 60
}

/// Current wall-clock minutes since midnight. Split out so the time condition is testable.
fn minutes_now() -> u32 {
    ((local_now().rem_euclid(86_400)) / 60) as u32
}

/// Day of the week, `0` Sunday to `6` Saturday. The epoch was a Thursday.
fn weekday(local_secs: i64) -> u8 {
    ((local_secs.div_euclid(86_400) + 4).rem_euclid(7)) as u8
}

fn parse_hhmm(s: &str) -> Option<u32> {
    let (h, m) = s.split_once(':')?;
    Some(h.trim().parse::<u32>().ok()? * 60 + m.trim().parse::<u32>().ok()?)
}

/// Whether a trigger is the clock striking `of_day` on `day`. Nothing else is ever due.
fn is_due(t: &Trigger, of_day: u32, day: u8) -> bool {
    match t {
        Trigger::Time { at, days } => {
            parse_hhmm(at) == Some(of_day) && (days.is_empty() || days.contains(&day))
        }
        _ => false,
    }
}

fn in_range(now: u32, after: &str, before: &str) -> bool {
    let (Some(a), Some(b)) = (parse_hhmm(after), parse_hhmm(before)) else {
        return true; // an unparseable window should not silently disable a rule
    };
    if a <= b { now >= a && now < b } else { now >= a || now < b }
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
    pub fn automations(&self) -> &[Automation] {
        &self.automations
    }

    pub fn automation(&self, id: AutomationId) -> Option<&Automation> {
        self.automations.iter().find(|a| a.id == id)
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
        self.automations.push(a);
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
        let Some(slot) = self.automations.iter_mut().find(|x| x.id == id) else {
            return Err(vec![format!("no automation {id}")]);
        };
        a.id = id;
        a.runs = slot.runs;
        a.last_run = slot.last_run.clone();
        *slot = a;
        Ok(())
    }

    pub fn remove_automation(&mut self, id: AutomationId) -> bool {
        let before = self.automations.len();
        self.automations.retain(|a| a.id != id);
        self.automations.len() != before
    }

    pub fn set_automation_enabled(&mut self, id: AutomationId, enabled: bool) -> bool {
        match self.automations.iter_mut().find(|a| a.id == id) {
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

        for t in &a.triggers {
            let binding = match t {
                Trigger::State { binding, .. } | Trigger::Event { binding, .. } => *binding,
                Trigger::Time { at, days } => {
                    // A schedule that cannot be read is a rule that silently never runs.
                    if parse_hhmm(at).is_none_or(|m| m >= 24 * 60) {
                        problems.push(format!("`{at}` is not a time of day — use HH:MM"));
                    }
                    if let Some(d) = days.iter().find(|d| **d > 6) {
                        problems.push(format!("`{d}` is not a day — 0 is Sunday, 6 is Saturday"));
                    }
                    continue;
                }
            };
            if self.project.binding(binding).is_none() {
                problems.push(format!("trigger refers to unknown device {binding}"));
            }
        }

        for action in &a.actions {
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
                Action::Room { room, .. } => {
                    if self.project.room(*room).is_none() {
                        problems.push(format!("action refers to unknown room {room}"));
                    }
                }
            }
        }
        problems
    }

    fn matches(&self, trigger: &Trigger, event: &Event) -> bool {
        match (trigger, event) {
            (
                Trigger::State { binding, key, to },
                Event::State {
                    binding: b,
                    key: k,
                    value,
                },
            ) => binding == b && key == k && to.as_ref().is_none_or(|want| want == value),
            (
                Trigger::Event { binding, name },
                Event::Notification {
                    binding: b,
                    name: n,
                    ..
                },
            ) => binding == b && name == n,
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
            Condition::TimeRange { after, before } => in_range(minutes_now(), after, before),
            // An empty group holds: "all of nothing" is true, and a rule is not blocked by a
            // box someone has not filled in yet.
            Condition::All { of } => of.iter().all(|c| self.holds(c)),
            Condition::Any { of } => of.is_empty() || of.iter().any(|c| self.holds(c)),
            Condition::Not { of } => !self.holds(of),
        }
    }

    /// Run every automation triggered by `events`, and by anything those automations cause.
    ///
    /// Called by [`Runtime::command`]'s caller rather than inside it, so a device command and
    /// the rules it sets off stay distinguishable — the UI shows "you did this, and then that
    /// happened".
    pub fn fire(&mut self, events: &[Event]) -> Vec<Fired> {
        let mut fired = Vec::new();
        let mut pending: Vec<Event> = events.to_vec();

        for _ in 0..MAX_CHAIN {
            if pending.is_empty() {
                break;
            }
            let mut next_round = Vec::new();

            let candidates: Vec<AutomationId> = self
                .automations
                .iter()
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
                    match self.command(*binding, command, args) {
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
                    match self.room_command(*room, command, args) {
                        Ok(outcome) => {
                            record.actions.push(format!("{name}: {command}"));
                            caused.extend(outcome.events);
                            record.problems.extend(outcome.problems);
                        }
                        Err(e) => record.problems.push(format!("{name}: {e}")),
                    }
                }
            }
        }

        if let Some(stored) = self.automations.iter_mut().find(|x| x.id == id) {
            stored.runs += 1;
            stored.last_run = Some(now_iso());
        }
        Some((record, caused))
    }

    /// Run anything scheduled for the wall-clock minute we are now in, and whatever that sets
    /// off. Call it often — it does nothing until the minute changes.
    pub fn tick_schedules(&mut self) -> Vec<Fired> {
        let now = local_now();
        let minute = now.div_euclid(60);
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

        let (of_day, day) = ((now.rem_euclid(86_400) / 60) as u32, weekday(now));
        let due: Vec<AutomationId> = self
            .automations
            .iter()
            .filter(|a| a.enabled)
            .filter(|a| a.triggers.iter().any(|t| is_due(t, of_day, day)))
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
}

/// Whether a rule refers to any of these bindings — used when a device goes away, since a
/// rule pointing at nothing would just fail every time it fired.
pub fn mentions(a: &Automation, bindings: &[BindingId]) -> bool {
    let trigger = a.triggers.iter().any(|t| match t {
        Trigger::State { binding, .. } | Trigger::Event { binding, .. } => {
            bindings.contains(binding)
        }
        Trigger::Time { .. } => false,
    });
    let action = a.actions.iter().any(|act| match act {
        Action::Device { binding, .. } => bindings.contains(binding),
        Action::Room { .. } => false,
    });
    let condition = a.conditions.iter().any(|c| mentions_condition(c, bindings));
    trigger || action || condition
}

/// Conditions nest, so this recurses into `all`/`any`/`not` groups.
fn mentions_condition(c: &Condition, bindings: &[BindingId]) -> bool {
    match c {
        Condition::State { binding, .. } => bindings.contains(binding),
        Condition::TimeRange { .. } => false,
        Condition::All { of } | Condition::Any { of } => {
            of.iter().any(|x| mentions_condition(x, bindings))
        }
        Condition::Not { of } => mentions_condition(of, bindings),
    }
}

pub fn now_iso() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // Enough for display and ordering without pulling in a date library.
    let days = secs / 86_400;
    let (h, m, s) = ((secs % 86_400) / 3600, (secs % 3600) / 60, secs % 60);
    format!("day{days} {h:02}:{m:02}:{s:02}Z")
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
    /// Time of day it runs, `HH:MM`. "Every morning at seven" names no device at all.
    #[serde(default)]
    pub when_time: Option<String>,
    /// Days the time applies to, `0` Sunday to `6` Saturday. Empty means every day.
    #[serde(default)]
    pub when_days: Vec<u8>,
    /// State key — `detected`, `level`, `on`.
    #[serde(default)]
    pub when_key: Option<String>,
    /// Value it must become.
    #[serde(default)]
    pub when_becomes: Option<Value>,
    #[serde(default)]
    pub only_between: Option<(String, String)>,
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
    /// A device name, or a room name when `is_room` is set.
    pub device: String,
    pub command: String,
    #[serde(default)]
    pub args: Args,
    #[serde(default)]
    pub is_room: bool,
}

impl DraftAutomation {
    /// Resolve names to bindings and pick a sensible default trigger key.
    pub fn compile(
        &self,
        rt: &Runtime,
        room: Option<RoomId>,
    ) -> Result<Automation, String> {
        let trigger = match (&self.when_time, &self.when_device) {
            (Some(at), _) => Trigger::Time {
                at: at.clone(),
                days: self.when_days.clone(),
            },
            (None, Some(device)) => {
                let binding = crate::api::ai::resolve_device(rt, device, room)
                    .map_err(|e| e.to_string())?;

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
                Trigger::State {
                    binding,
                    key,
                    to: self.when_becomes.clone().or(Some(json!(true))),
                }
            }
            (None, None) => {
                return Err("a rule needs something to start it: a device or a time".into());
            }
        };

        let mut actions = Vec::new();
        for a in &self.then {
            if a.is_room {
                let room_id = crate::api::ai::resolve_room(&rt.project, &a.device)
                    .map_err(|e| e.to_string())?;
                actions.push(Action::Room {
                    room: room_id,
                    command: a.command.clone(),
                    args: a.args.clone(),
                });
            } else {
                let binding = crate::api::ai::resolve_device(rt, &a.device, room)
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

        let conditions = self
            .only_between
            .as_ref()
            .map(|(after, before)| {
                vec![Condition::TimeRange {
                    after: after.clone(),
                    before: before.clone(),
                }]
            })
            .unwrap_or_default();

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

#[cfg(test)]
mod time_tests {
    use super::{Cmp, Trigger, in_range, is_due, weekday};
    use serde_json::json;

    #[test]
    fn a_schedule_knows_what_day_it_is() {
        // The epoch was a Thursday, and Sunday is 0.
        assert_eq!(weekday(0), 4);
        assert_eq!(weekday(3 * 86_400), 0);
        // Just before midnight is still the same day; a negative offset must not wrap wrong.
        assert_eq!(weekday(86_399), 4);
        assert_eq!(weekday(-1), 3);
    }

    #[test]
    fn a_schedule_is_due_on_its_own_days_only() {
        let weekdays = Trigger::Time { at: "07:00".into(), days: vec![1, 2, 3, 4, 5] };
        let daily = Trigger::Time { at: "07:00".into(), days: vec![] };
        // 07:00 is minute 420. Monday is 1, Sunday is 0.
        assert!(is_due(&weekdays, 420, 1));
        assert!(!is_due(&weekdays, 420, 0));
        assert!(!is_due(&weekdays, 419, 1));
        assert!(is_due(&daily, 420, 0));
        // A time nobody can read is never due, rather than due every minute.
        assert!(!is_due(&Trigger::Time { at: "seven".into(), days: vec![] }, 420, 1));
        // And nothing else is ever on the clock.
        assert!(!is_due(&Trigger::Event { binding: 1, name: "x".into() }, 420, 1));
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
        let old: super::Condition =
            toml::from_str(r#"kind = "state"
binding = 3
key = "detected"
equals = true"#).expect("old spelling parses");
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
