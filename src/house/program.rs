//! The compiled program: what a press *looks up*, rather than what it works out.
//!
//! # Control plane and data plane
//!
//! Two speeds, and they are not the same problem:
//!
//! - **Control plane** — programming changes. A device is added, an HDMI cable is moved to a
//!   different matrix input, a rule is edited. Rare, and allowed to be slow.
//! - **Data plane** — a keypad press, a motion sensor, a remote asking for a source. Constant,
//!   and the only latency a person ever feels.
//!
//! Everything in this module is a pure function of the project and the rule set, built on the
//! control plane so the data plane never has to. Pressing a button is a hash lookup; it does
//! not scan the rules, and it does not search a graph. The IR burst or the HTTP call is then
//! the whole latency budget, which is the floor.
//!
//! This is what Crestron does by compiling SIMPL and what Control4 does by resolving bindings
//! at project-build time. Neither searches a graph when you press a button.
//!
//! # Rebuilt whole, never invalidated in pieces
//!
//! A compiled program is a function of the project version, so a change rebuilds all of it.
//! That sounds wasteful and is not: a large estate is a few thousand entries. Incremental
//! invalidation would buy microseconds nobody can perceive and cost the entire family of
//! stale-entry bugs, which are the ones that show up as "that keypad stopped working in
//! March" — see [`crate::runtime::Runtime::rules_mut`] for how the rebuild is made
//! unforgettable rather than merely documented.

use crate::house::automation::{Automation, Trigger};
use crate::house::project::BindingId;
use std::collections::HashMap;

/// Nested rather than keyed on a `(BindingId, String)` tuple, and that is not a style choice:
/// a tuple key can only be probed by *building* one, which allocates a `String` on every
/// lookup — on the data plane, for every state change in the house. Nesting lets the inner
/// probe borrow the `&str` it already has.
type Watchers = HashMap<BindingId, HashMap<String, Vec<usize>>>;

/// Which rules a given signal could possibly wake.
///
/// A narrowing filter, deliberately, not a decision: the caller still asks the trigger itself
/// whether it matches, so `to`, `op` and every other condition keep their exact meaning. This
/// only answers "which rules are worth asking", turning a scan of every rule into a lookup.
#[derive(Debug, Default, Clone)]
pub struct TriggerIndex {
    /// `Trigger::State` — a value changed. Keyed by the binding and the state key.
    state: Watchers,
    /// `Trigger::StateFor` — a value *held*. Keyed the same way, but read by the timer
    /// arming pass rather than by the firing pass, so it is kept apart.
    state_for: Watchers,
    /// `Trigger::Event` — a notification. Keyed by the binding and the notification name.
    event: Watchers,
}

impl TriggerIndex {
    /// Compile the rule set.
    ///
    /// Positions rather than ids, because the firing order is the order rules are declared in
    /// and a caller merging candidates from several events has to be able to restore it. They
    /// are only valid for the slice they were built from, which is why this is rebuilt with
    /// the rules rather than kept alongside them.
    ///
    /// Disabled rules are indexed too. Whether a rule is switched on is asked at lookup, so
    /// toggling one is not a programming change and cannot leave a stale index behind.
    pub fn build(automations: &[Automation]) -> TriggerIndex {
        let mut index = TriggerIndex::default();
        for (position, automation) in automations.iter().enumerate() {
            for trigger in &automation.triggers {
                let (map, binding, name) = match trigger {
                    Trigger::State { binding, key, .. } => (&mut index.state, *binding, key),
                    Trigger::StateFor { binding, key, .. } => (&mut index.state_for, *binding, key),
                    // Keyed on the binding and the name only — `params` narrows further, and is
                    // applied when the candidate is checked. Indexing it too would mean a lookup
                    // key per distinct parameter set and a miss whenever a notification carried
                    // one extra field, which is the opposite of what the subset match is for.
                    Trigger::Event { binding, name, .. } => (&mut index.event, *binding, name),
                    // Time and sun triggers wait on the clock, not on the house. Nothing a
                    // device does can wake them, so they are not in here at all — that is
                    // `tick_schedules`' job.
                    _ => continue,
                };
                let slot = map
                    .entry(binding)
                    .or_default()
                    .entry(name.clone())
                    .or_default();
                // A rule naming the same binding and key in two triggers must still be one
                // candidate, or it would run twice for one event.
                if slot.last() != Some(&position) {
                    slot.push(position);
                }
            }
        }
        index
    }

    /// Rules whose `State` trigger names this binding and key.
    pub fn state(&self, binding: BindingId, key: &str) -> &[usize] {
        lookup(&self.state, binding, key)
    }

    /// Rules whose `StateFor` trigger names this binding and key.
    pub fn state_for(&self, binding: BindingId, key: &str) -> &[usize] {
        lookup(&self.state_for, binding, key)
    }

    /// Rules whose `Event` trigger names this binding and notification.
    pub fn event(&self, binding: BindingId, name: &str) -> &[usize] {
        lookup(&self.event, binding, name)
    }

    /// How many distinct signals wake anything at all.
    pub fn len(&self) -> usize {
        let count = |w: &Watchers| w.values().map(HashMap::len).sum::<usize>();
        count(&self.state) + count(&self.state_for) + count(&self.event)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Two hash probes, no allocation, and an empty slice for the overwhelmingly common case of a
/// device nothing watches.
fn lookup<'a>(map: &'a Watchers, binding: BindingId, name: &str) -> &'a [usize] {
    map.get(&binding)
        .and_then(|keys| keys.get(name))
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

/// Everything the data plane looks up. One object, one version, replaced whole.
#[derive(Debug, Default, Clone)]
pub struct Program {
    pub triggers: TriggerIndex,
}

impl Program {
    pub fn build(automations: &[Automation]) -> Program {
        Program {
            triggers: TriggerIndex::build(automations),
        }
    }
}

/// Rules that could fire for a batch of signals, in declaration order and each at most once.
///
/// Order is the property under test here as much as membership: rules run in the order they
/// were written, and a person who put "arm the alarm" after "turn the lights off" is entitled
/// to that order however many sensors reported at once.
pub fn candidates<'a>(
    index: &TriggerIndex,
    signals: impl IntoIterator<Item = Signal<'a>>,
) -> Vec<usize> {
    // A sorted set, because the merge is across several events and the answer has to come back
    // in declaration order rather than in the order the events happened to arrive.
    let mut found = std::collections::BTreeSet::new();
    for signal in signals {
        let positions = match signal {
            Signal::State { binding, key } => index.state(binding, key),
            Signal::Event { binding, name } => index.event(binding, name),
        };
        found.extend(positions.iter().copied());
    }
    found.into_iter().collect()
}

/// What a device did, reduced to the two things a trigger can name.
#[derive(Debug, Clone, Copy)]
pub enum Signal<'a> {
    State { binding: BindingId, key: &'a str },
    Event { binding: BindingId, name: &'a str },
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::house::automation::{Action, Automation, AutomationId, Trigger};
    use serde_json::json;

    fn rule(id: AutomationId, triggers: Vec<Trigger>) -> Automation {
        Automation {
            id,
            name: format!("rule {id}"),
            enabled: true,
            triggers,
            conditions: Vec::new(),
            actions: vec![Action::Device {
                binding: 1,
                command: "on".into(),
                args: Default::default(),
            }],
            created_by: "test".into(),
            runs: 0,
            last_run: None,
        }
    }

    fn state(binding: BindingId, key: &str) -> Trigger {
        Trigger::State {
            binding,
            key: key.into(),
            to: None,
            op: Default::default(),
        }
    }

    /// The whole point: a signal reaches only the rules that named it, so adding the five
    /// hundredth rule costs a press nothing.
    #[test]
    fn a_signal_only_wakes_the_rules_that_named_it() {
        let rules = vec![
            rule(1, vec![state(7, "motion")]),
            rule(2, vec![state(9, "level")]),
            rule(
                3,
                vec![Trigger::Event {
                    binding: 7,
                    name: "button_1".into(),
                    params: Default::default(),
                }],
            ),
        ];
        let index = TriggerIndex::build(&rules);

        assert_eq!(index.state(7, "motion"), &[0]);
        assert_eq!(index.state(9, "level"), &[1]);
        assert_eq!(index.event(7, "button_1"), &[2]);
        // The same binding, a key nobody watches.
        assert!(index.state(7, "temperature").is_empty());
        // The right key on the wrong binding.
        assert!(index.state(8, "motion").is_empty());
        // A notification is not a state change, even with the same name.
        assert!(index.state(7, "button_1").is_empty());
    }

    /// Rules run in the order they were written. Merging candidates from several events at
    /// once must not quietly reorder them.
    #[test]
    fn candidates_come_back_in_declaration_order() {
        let rules = vec![
            rule(1, vec![state(1, "a")]),
            rule(2, vec![state(2, "b")]),
            rule(3, vec![state(1, "a")]),
        ];
        let index = TriggerIndex::build(&rules);

        // Ask with the later binding first; the answer must still be 0, 1, 2.
        let got = candidates(
            &index,
            [
                Signal::State {
                    binding: 2,
                    key: "b",
                },
                Signal::State {
                    binding: 1,
                    key: "a",
                },
            ],
        );
        assert_eq!(got, vec![0, 1, 2]);
    }

    /// A rule that names one binding twice is still one candidate — otherwise a single motion
    /// report would run it twice and the house would count the press as two.
    #[test]
    fn a_rule_that_names_a_signal_twice_is_still_one_candidate() {
        let rules = vec![rule(
            1,
            vec![
                state(7, "motion"),
                Trigger::State {
                    binding: 7,
                    key: "motion".into(),
                    to: Some(json!("active")),
                    op: Default::default(),
                },
            ],
        )];
        let index = TriggerIndex::build(&rules);
        assert_eq!(index.state(7, "motion"), &[0]);
        assert_eq!(
            candidates(
                &index,
                [Signal::State {
                    binding: 7,
                    key: "motion"
                }]
            ),
            vec![0]
        );
    }

    /// Clock-driven triggers are `tick_schedules`' business. Indexing them would mean a device
    /// report could wake a rule that only ever waits for 07:00.
    #[test]
    fn clock_triggers_are_not_reachable_from_a_device() {
        let rules = vec![rule(
            1,
            vec![Trigger::Time {
                at: "07:00".into(),
                days: Vec::new(),
            }],
        )];
        let index = TriggerIndex::build(&rules);
        assert!(index.is_empty(), "nothing a device does can wake 07:00");
    }
}
