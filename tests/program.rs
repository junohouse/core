//! The compiled program, checked through the editing API rather than through its own internals.
//!
//! `house::program` tests the index itself. What matters here is the thing that has gone wrong
//! three times in this codebase already: derived state kept in step by remembering to update
//! it. A rule that is edited, disabled or deleted must stop waking the signal it used to name,
//! and it must do so via the same API the configurator calls — not via a private rebuild
//! somebody has to know about.

mod common;

use common::*;
use junod::house::automation::Automation;
use serde_json::json;

fn watching(binding: u32, key: &str, lamp: u32) -> Automation {
    serde_json::from_value(json!({
        "name": "watcher",
        "trigger": [{ "kind": "state", "binding": binding, "key": key }],
        "action": [{ "kind": "device", "binding": lamp, "command": "on" }],
    }))
    .unwrap()
}

#[test]
fn editing_a_rule_cannot_leave_the_index_behind() {
    let mut hall = Hall::build(0);
    let (sensor, lamp) = (hall.sensor, hall.lamp);
    let rt = &mut hall.rt;

    assert!(
        rt.rules_watching(sensor, "detected").is_empty(),
        "nothing watches the sensor yet"
    );

    let id = rt
        .add_automation(watching(sensor, "detected", lamp))
        .expect("a rule against real devices is valid");
    assert_eq!(rt.rules_watching(sensor, "detected"), vec![id]);

    // Re-pointed at a different signal. The old one must stop waking it — this is the case a
    // stale index gets wrong, and it is invisible until somebody's light stops responding.
    rt.replace_automation(id, watching(lamp, "on", lamp))
        .expect("still valid");
    assert!(
        rt.rules_watching(sensor, "detected").is_empty(),
        "the trigger it no longer has must not still reach it"
    );
    assert_eq!(rt.rules_watching(lamp, "on"), vec![id]);

    // Switched off. Still indexed, but not woken.
    assert!(rt.set_automation_enabled(id, false));
    assert!(
        rt.rules_watching(lamp, "on").is_empty(),
        "a disabled rule is not woken"
    );
    assert!(rt.set_automation_enabled(id, true));
    assert_eq!(rt.rules_watching(lamp, "on"), vec![id]);

    // Deleted.
    assert!(rt.remove_automation(id));
    assert!(
        rt.rules_watching(lamp, "on").is_empty(),
        "a deleted rule must not stay reachable"
    );
}

/// Order is part of the contract: rules run in the order they were written, however many of
/// them name the same signal.
#[test]
fn rules_wake_in_the_order_they_were_written() {
    let mut hall = Hall::build(0);
    let (sensor, lamp) = (hall.sensor, hall.lamp);
    let rt = &mut hall.rt;

    let first = rt
        .add_automation(watching(sensor, "detected", lamp))
        .unwrap();
    let second = rt
        .add_automation(watching(sensor, "detected", lamp))
        .unwrap();
    let third = rt
        .add_automation(watching(sensor, "detected", lamp))
        .unwrap();

    assert_eq!(
        rt.rules_watching(sensor, "detected"),
        vec![first, second, third]
    );
}
