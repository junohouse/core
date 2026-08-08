//! Keypads, remotes and dials — the first device class that only ever reports.
//!
//! Everything else core models is a thing you can ask for something. A button is not: it drives
//! nothing, holds nothing, and the only interesting question about one is what it just did. That
//! shape is what these check, and the two properties worth protecting are both about *telling
//! things apart* — one button from another, and a click from a hold. Lose either and a four-button
//! dimmer collapses into a device that can only mean one thing, which is the state of affairs the
//! contract exists to end.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::Args;
use junod::driver::dummy::SET;
use junod::house::automation::{Automation, DraftAutomation, Trigger};
use junod::runtime::{Event, Journalled, Runtime};
use serde_json::json;

/// A house with a keypad and a lamp in it.
///
/// `dummy.button` rather than the virtual keypad, because a dummy is the one with a door to push
/// events through — `POST /dev/set`, the same door a real remote's presses arrive by.
fn house() -> (Runtime, u32, u32) {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"));
    rt.load_dummies();
    let keypad = rt.add_device("dummy.button", "Hall Keypad").expect("a keypad");
    let lamp = rt.add_device("dummy.light", "Hall Lamp").expect("a lamp");
    (rt, keypad, lamp)
}

fn binding_of(rt: &Runtime, device: u32) -> u32 {
    rt.project
        .bindings
        .iter()
        .find(|b| b.device == device)
        .expect("the device has a binding")
        .id
}

/// Push an event through the dummy's hand-set door and run the rules on whatever came out.
fn press(rt: &mut Runtime, device: u32, event: &str) -> Vec<Event> {
    let args = Args::from([("key".to_string(), json!(event))]);
    let (events, _fired) = rt.deliver_and_fire(device, SET, &args).expect("delivered");
    events
}

/// Whether the lamp a rule was pointed at actually came on.
///
/// The outcome rather than the paperwork: `deliver_and_fire` hands back the press and the list of
/// rules that ran, and neither of those says the light moved. A rule that fires and achieves
/// nothing is the failure worth catching.
fn is_on(rt: &Runtime, lamp: u32) -> bool {
    rt.state_of(lamp)
        .and_then(|s| s.get("on").cloned())
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// A rule in the shape the editor posts and the store keeps.
fn rule(name: &str, on: u32, event: &str, then: u32) -> Automation {
    serde_json::from_value(json!({
        "name": name,
        "trigger": [{ "kind": "event", "binding": on, "name": event }],
        "action": [{ "kind": "device", "binding": then, "command": "on" }],
    }))
    .expect("the rule parses")
}

fn fired(events: &[Event], name: &str) -> bool {
    events
        .iter()
        .any(|e| matches!(e, Event::Notification { name: n, .. } if n == name))
}

/// A button takes no commands at all, and that is the contract working rather than a gap in it.
///
/// Every command on every other class is gated on a capability; here there is nothing to gate. If
/// this ever resolves to something non-empty, a keypad has grown a control and is pretending to be
/// the load somebody wired it next to.
#[test]
fn a_button_resolves_to_no_commands() {
    let (rt, keypad, _) = house();
    let contract = rt
        .contract_of(binding_of(&rt, keypad))
        .expect("the keypad has a contract");
    assert_eq!(
        contract.commands,
        Vec::<String>::new(),
        "a button drives nothing and must offer nothing to drive"
    );
    assert!(
        contract.notifications.iter().any(|n| n == "clicked"),
        "and it must still be able to say it was clicked"
    );
}

/// A press arrives as an event even though it leaves no state behind.
///
/// This is the path that did not exist before: the dummy resolves a hand-set *state key* back to
/// the notification feeding it, and a button has no state key to resolve from. Naming the event
/// outright is the only handle there is on a device whose whole point is that nothing about it
/// changes.
#[test]
fn a_press_can_be_fired_by_name_on_a_device_with_no_state() {
    let (mut rt, keypad, _) = house();
    let events = press(&mut rt, keypad, "held");
    assert!(
        fired(&events, "held"),
        "naming an event should fire it, got {events:?}"
    );
}

/// The property one-binding-per-button exists for.
///
/// A rule bound to the "brighter" button must not be woken by the "off" button. With a single
/// binding carrying a button number this is impossible to express, because a trigger matches a
/// binding and a notification name and cannot look inside the parameters.
#[test]
fn a_rule_starts_on_one_button_and_not_another() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"));
    rt.load_dummies();
    // Two keypads stand in for two buttons of one: distinct bindings either way, which is the
    // thing under test. A real four-button dimmer is one device with four of them.
    let brighter = rt.add_device("dummy.button", "Brighter").expect("a button");
    let off = rt.add_device("dummy.button", "Off").expect("a button");
    let lamp = rt.add_device("dummy.light", "Hall Lamp").expect("a lamp");
    let (brighter_b, off_b, lamp_b) = (
        binding_of(&rt, brighter),
        binding_of(&rt, off),
        binding_of(&rt, lamp),
    );

    rt.add_automation(rule("Brighter turns the lamp on", brighter_b, "clicked", lamp_b))
        .expect("the rule is valid");

    press(&mut rt, off, "clicked");
    assert!(
        !is_on(&rt, lamp_b),
        "the wrong button must not run the rule"
    );

    press(&mut rt, brighter, "clicked");
    assert!(is_on(&rt, lamp_b), "the right button must run it");
    let _ = off_b;
}

/// The property one-notification-per-action exists for.
///
/// A click steps and a hold ramps — that difference is the whole of what a dimmer's up button is,
/// and it is only expressible because the two arrive under different names.
#[test]
fn a_rule_tells_a_click_from_a_hold() {
    let (mut rt, keypad, lamp) = house();
    let (keypad_b, lamp_b) = (binding_of(&rt, keypad), binding_of(&rt, lamp));

    rt.add_automation(rule("Hold to turn on", keypad_b, "held", lamp_b))
        .expect("the rule is valid");

    press(&mut rt, keypad, "clicked");
    assert!(
        !is_on(&rt, lamp_b),
        "a click must not run a rule written for a hold"
    );
    press(&mut rt, keypad, "held");
    assert!(is_on(&rt, lamp_b), "a hold must");
}

/// A rule naming an event the device does not send is refused at the door.
///
/// Nothing downstream could ever report this: a rule that has not run looks exactly like a rule
/// whose moment has not come, so the only place to catch it is before it is saved.
#[test]
fn a_rule_on_an_event_the_device_does_not_send_is_refused() {
    let (mut rt, keypad, lamp) = house();
    let (keypad_b, lamp_b) = (binding_of(&rt, keypad), binding_of(&rt, lamp));

    let problems = rt
        .add_automation(rule("Quadruple click", keypad_b, "quadruple_clicked", lamp_b))
        .expect_err("an event nothing sends is not a rule");
    assert!(
        problems.iter().any(|p| p.contains("quadruple_clicked")),
        "the refusal should name the event, got {problems:?}"
    );
}

/// The assistant drafting a rule on a keypad without saying which event.
///
/// This used to compile to `Trigger::State { key: "on" }` — inferred from a fallback that was
/// harmless while every class had an `on` — and be saved, reported as created, and never fire. The
/// refusal has to name the events, because that is what lets the model try again.
#[test]
fn drafting_a_keypad_rule_with_no_event_is_refused_and_says_what_to_use() {
    let (rt, _keypad, _lamp) = house();
    let draft: DraftAutomation = serde_json::from_value(json!({
        "name": "Keypad turns the lamp on",
        "when_device": "Hall Keypad",
        "then": [{ "device": "Hall Lamp", "command": "on" }],
    }))
    .expect("the draft parses");

    let refused = draft
        .compile(&rt, None)
        .expect_err("a keypad has no state to trigger on");
    assert!(
        refused.contains("when_event") && refused.contains("clicked"),
        "the refusal must say how to fix it, got {refused:?}"
    );
}

/// And the same draft with the event named compiles to the right trigger.
#[test]
fn drafting_a_keypad_rule_with_an_event_compiles_to_an_event_trigger() {
    let (rt, keypad, _lamp) = house();
    let draft: DraftAutomation = serde_json::from_value(json!({
        "name": "Hold the keypad to turn the lamp on",
        "when_device": "Hall Keypad",
        "when_event": "held",
        "then": [{ "device": "Hall Lamp", "command": "on" }],
    }))
    .expect("the draft parses");

    let compiled = draft.compile(&rt, None).expect("it compiles");
    assert_eq!(
        compiled.triggers,
        vec![Trigger::Event {
            binding: binding_of(&rt, keypad),
            name: "held".into(),
        }]
    );
}

/// A press is written down, because nothing else would ever record it.
///
/// A state change can be reconstructed after the fact — the value is still there to read. An event
/// cannot: there is no "was pressed" to come back to an hour later. Before this, a press reached
/// the rules engine and then vanished, leaving no history row and not even a revision bump, so a
/// dashboard was never told it had happened.
#[test]
fn a_press_is_kept_in_the_journal() {
    let (mut rt, keypad, _) = house();
    let before = rt.revision();
    press(&mut rt, keypad, "held");

    let events: Vec<String> = rt
        .take_journal()
        .into_iter()
        .filter_map(|e| match e {
            Journalled::Notification { name, .. } => Some(name),
            _ => None,
        })
        .collect();
    assert_eq!(events, vec!["held".to_string()]);
    assert!(
        rt.revision() > before,
        "a press has to tick the revision, or no screen watching the house learns of it"
    );
}

/// And a light moving is *not* written down twice.
///
/// `level_changed` carries the level, the level is state, and the state row beside it already says
/// everything the notification said. Recording both would double the history of every dimmer in
/// the house — and on a Hue bridge, which repeats `level_changed` freely, it would be far worse
/// than double.
#[test]
fn a_light_changing_is_recorded_once_as_state() {
    let (mut rt, _keypad, lamp) = house();
    let lamp_b = binding_of(&rt, lamp);
    let _ = rt.take_journal();

    rt.command(lamp_b, "on", &Args::new()).expect("the lamp obeys");

    let (states, events): (Vec<_>, Vec<_>) = rt
        .take_journal()
        .into_iter()
        .partition(|e| matches!(e, Journalled::State { .. }));
    assert!(!states.is_empty(), "the level change is state, and must be kept");
    assert!(
        events
            .iter()
            .all(|e| !matches!(e, Journalled::Notification { .. })),
        "and must not also be kept as an event: {events:?}"
    );
}

/// Naming both a state key and an event is a contradiction, not a preference to resolve quietly.
#[test]
fn a_draft_cannot_name_both_a_state_and_an_event() {
    let (rt, _keypad, _lamp) = house();
    let draft: DraftAutomation = serde_json::from_value(json!({
        "name": "Both",
        "when_device": "Hall Keypad",
        "when_event": "held",
        "when_key": "on",
        "then": [{ "device": "Hall Lamp", "command": "on" }],
    }))
    .expect("the draft parses");
    assert!(draft.compile(&rt, None).is_err());
}
