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

/// The AV half of the same idea: the wiring is control plane, so working out a path must not
/// re-walk every device and every cable on a press.
///
/// `builds()` counts how many times the wiring has actually been walked. What matters is that
/// it moves when somebody re-patches and sits still when somebody uses the house — a count
/// that climbed per press would mean control-plane work had leaked onto the data plane, which
/// is the thing this whole shape exists to prevent. Whether any given route *succeeds* is
/// `routing.rs`'s business; this only watches the rebuilds.
mod topology {
    use driver_sdk::proxy::ProxyRegistry;
    use junod::house::path::{self, Signal};

    #[test]
    fn the_wiring_is_walked_when_it_changes_and_not_when_it_is_used() {
        let mut rt = junod::demo::house(ProxyRegistry::bundled().unwrap()).expect("a demo house");

        // A room that has somewhere for a picture to land, and something to send it.
        let room = rt
            .project
            .rooms
            .iter()
            .find(|r| r.video_sink.is_some())
            .map(|r| r.id)
            .expect("the demo house has a screen");
        let source = rt.project.devices.first().map(|d| d.id).expect("devices");

        let _ = path::route(&rt, source, room, Signal::Video);
        let after_first = rt.topology.builds();
        assert!(after_first > 0, "the first route has to walk the wiring");

        // Using the house repeatedly must not re-walk it.
        for _ in 0..25 {
            let _ = path::route(&rt, source, room, Signal::Video);
        }
        assert_eq!(
            rt.topology.builds(),
            after_first,
            "routing again must not re-walk the wiring"
        );

        // Nor must a device changing state — which is precisely the difference between the
        // wiring and the moment. The path chosen may differ; the topology may not be rebuilt.
        let lamp = rt
            .project
            .bindings
            .first()
            .map(|b| b.id)
            .expect("a binding");
        let _ = rt.command(lamp, "on", &Default::default());
        let _ = path::route(&rt, source, room, Signal::Video);
        assert_eq!(
            rt.topology.builds(),
            after_first,
            "turning something on is not a re-patch"
        );

        // Re-patching is. Anything the graph is built from changing has to be noticed, with
        // nobody having had to remember to say so.
        rt.project
            .signal_links
            .push(junod::house::project::SignalLink {
                from_device: source,
                from_connection: 1,
                to_device: source,
                to_connection: 2,
            });
        let _ = path::route(&rt, source, room, Signal::Video);
        assert!(
            rt.topology.builds() > after_first,
            "a new cable must be noticed without anyone announcing it"
        );
    }
}
