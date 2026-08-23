//! A command has to run the rules it sets off.
//!
//! This went unnoticed because every path that a *device* takes into the house was tested —
//! a sensor's report fires rules, a rule's own actions fire rules — and the path a *person*
//! takes was not. Turning a lamp on from the configurator wrote `on = true` to state and to
//! history, and a rule reading "when this lamp comes on" never heard about it.

mod common;

use common::*;
use junod::house::command::{Command, Issued};
use junod::runtime::{Cause, Surface};
use serde_json::json;

fn when_lamp_on(lamp: u32, other: u32) -> junod::house::automation::Automation {
    serde_json::from_value(json!({
        "name": "On → on",
        "trigger": [{ "kind": "state", "binding": lamp, "key": "on", "to": true }],
        "action": [{ "kind": "device", "binding": other, "command": "on" }],
    }))
    .unwrap()
}

#[test]
fn turning_a_lamp_on_by_hand_runs_the_rule_watching_it() {
    let mut hall = Hall::build(0);
    let other = hall.add_second_lamp("Right Lamp");
    let lamp = hall.lamp;
    let rt = &mut hall.rt;

    rt.command(lamp, "off", &Default::default())
        .expect("starts off");
    rt.command(other, "off", &Default::default())
        .expect("starts off");

    let id = rt.add_automation(when_lamp_on(lamp, other)).expect("valid");

    // Exactly what the configurator's control does — see `api::ai::device_command`.
    let outcome = Issued::new(
        Command::Device {
            binding: lamp,
            command: "on".into(),
            args: Default::default(),
        },
        Cause::Person(Surface::Ui),
        0,
    )
    .apply(rt)
    .expect("the lamp takes the command");

    assert_eq!(
        outcome.fired.len(),
        1,
        "the rule watching this lamp should have run, got {:?}",
        outcome.fired,
    );
    assert_eq!(outcome.fired[0].automation, id);
    assert_eq!(
        rt.state_of(other).and_then(|s| s.get("on").cloned()),
        Some(json!(true)),
        "and the other lamp should be on, which is the whole point of the rule",
    );
}
