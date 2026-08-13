//! Keypads, remotes and dials — the first device class that only ever reports.
//!
//! Everything else core models is a thing you can ask for something. A button is not: it drives
//! nothing, holds nothing, and the only interesting question about one is what it just did. That
//! shape is what these check, and the two properties worth protecting are both about *telling
//! things apart* — one button from another, and a click from a hold. Lose either and a four-button
//! dimmer collapses into a device that can only mean one thing, which is the state of affairs the
//! contract exists to end.

use driver_sdk::host::{ImportedAction, ImportedRule};
use driver_sdk::proxy::ProxyRegistry;
use junod::driver::Args;
use junod::driver::dummy::SET;
use junod::house::automation::{Automation, DraftAutomation, Trigger};
use junod::runtime::{Cause, Event, Journalled, Runtime, Surface};
use serde_json::json;

/// A four-key remote, declared here rather than taken from `dummy.keypad`.
///
/// The generated dummies turn on every *bool* capability and leave the rest at their contract
/// default, so `dummy.keypad` has one key — and one key cannot demonstrate the thing this whole
/// file is about. Four is a Hue Dimmer, a Pico, and most of what is on a wall.
const FOUR_KEY: &str = r#"
[driver]
id = "test.keypad"
name = "Four-key keypad"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "keypad"
primary = true
capabilities = { key_count = 4, key_labels = "On,Brighter,Dimmer,Off", has_hold = true, has_repeat = true, has_battery = true }
"#;

/// A house with a four-key keypad and a lamp in it.
///
/// A dummy rather than the virtual keypad, because a dummy is the one with a door to push events
/// through — `POST /dev/set`, the same door a real remote's presses arrive by.
fn house() -> (Runtime, u32, u32) {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"));
    rt.load_dummies();
    let contract = rt.proxies.get("keypad").expect("a keypad contract").clone();
    rt.load_driver(
        junod::driver::manifest::Manifest::parse(FOUR_KEY).expect("parses"),
        std::sync::Arc::new(junod::driver::dummy::Dummy::new(
            "Four-key keypad".into(),
            contract,
            1,
        )),
    )
    .expect("the keypad loads");
    let keypad = rt
        .add_device("test.keypad", "Hall Keypad")
        .expect("a keypad");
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

/// The same, naming which key of the keypad was touched.
fn press_key(rt: &mut Runtime, device: u32, event: &str, key: u64) -> Vec<Event> {
    let args = Args::from([
        ("key".to_string(), json!(event)),
        ("params".to_string(), json!({ "key": key })),
    ]);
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

/// A rule on one key of one keypad.
fn key_rule(name: &str, on: u32, event: &str, key: u64, then: u32, command: &str) -> Automation {
    serde_json::from_value(json!({
        "name": name,
        "trigger": [{ "kind": "event", "binding": on, "name": event, "params": { "key": key } }],
        "action": [{ "kind": "device", "binding": then, "command": command }],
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

/// One key of one keypad, and not the others.
///
/// The whole reason a keypad can be one device. A remote is one object somebody picks up, and
/// splitting it into four bindings so a rule could name a key made it four tiles that go offline
/// separately. Naming the key in the trigger is what buys back the addressing.
#[test]
fn a_rule_starts_on_one_key_and_not_another() {
    let (mut rt, keypad, lamp) = house();
    let (keypad_b, lamp_b) = (binding_of(&rt, keypad), binding_of(&rt, lamp));

    rt.add_automation(key_rule("Key 2 on", keypad_b, "clicked", 2, lamp_b, "on"))
        .expect("the rule is valid");

    press_key(&mut rt, keypad, "clicked", 4);
    assert!(!is_on(&rt, lamp_b), "another key must not run the rule");

    press_key(&mut rt, keypad, "clicked", 2);
    assert!(is_on(&rt, lamp_b), "its own key must");
}

/// Two keys of one keypad doing opposite things — the four-button dimmer, in miniature.
#[test]
fn two_keys_of_one_keypad_drive_the_same_lamp_opposite_ways() {
    let (mut rt, keypad, lamp) = house();
    let (keypad_b, lamp_b) = (binding_of(&rt, keypad), binding_of(&rt, lamp));

    rt.add_automation(key_rule("On", keypad_b, "clicked", 1, lamp_b, "on"))
        .expect("valid");
    rt.add_automation(key_rule("Off", keypad_b, "clicked", 4, lamp_b, "off"))
        .expect("valid");

    press_key(&mut rt, keypad, "clicked", 1);
    assert!(is_on(&rt, lamp_b), "key 1 turns it on");
    press_key(&mut rt, keypad, "clicked", 4);
    assert!(
        !is_on(&rt, lamp_b),
        "key 4 turns it off, and key 1's rule did not also run"
    );
}

/// A trigger naming no key is any key of the remote, which is what "when I touch it" means.
#[test]
fn a_trigger_with_no_key_answers_to_every_key() {
    let (mut rt, keypad, lamp) = house();
    let (keypad_b, lamp_b) = (binding_of(&rt, keypad), binding_of(&rt, lamp));

    rt.add_automation(rule("Any key", keypad_b, "clicked", lamp_b))
        .expect("valid");
    press_key(&mut rt, keypad, "clicked", 3);
    assert!(is_on(&rt, lamp_b), "an unnarrowed trigger takes any key");
}

/// A key the keypad does not have is refused when the rule is saved.
///
/// `key: 9` on a four-key remote is a rule that is silent for ever, and silence is indisponible
/// from a rule whose moment has not come — so it has to be caught at the door.
#[test]
fn a_rule_naming_a_key_the_keypad_does_not_have_is_refused() {
    let (mut rt, keypad, lamp) = house();
    let (keypad_b, lamp_b) = (binding_of(&rt, keypad), binding_of(&rt, lamp));

    let problems = rt
        .add_automation(key_rule("Key 9", keypad_b, "clicked", 9, lamp_b, "on"))
        .expect_err("there is no key 9");
    assert!(
        problems.iter().any(|p| p.contains("key 9")),
        "the refusal should say so: {problems:?}"
    );
}

/// And a parameter the notification does not carry at all.
#[test]
fn a_rule_matching_a_parameter_that_does_not_exist_is_refused() {
    let (mut rt, keypad, lamp) = house();
    let (keypad_b, lamp_b) = (binding_of(&rt, keypad), binding_of(&rt, lamp));

    let rule: Automation = serde_json::from_value(json!({
        "name": "Nonsense",
        "trigger": [{ "kind": "event", "binding": keypad_b, "name": "clicked",
                      "params": { "colour": "red" } }],
        "action": [{ "kind": "device", "binding": lamp_b, "command": "on" }],
    }))
    .expect("it parses");

    let problems = rt
        .add_automation(rule)
        .expect_err("clicked carries no colour");
    assert!(
        problems.iter().any(|p| p.contains("colour")),
        "the refusal should name it: {problems:?}"
    );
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
        .add_automation(rule(
            "Quadruple click",
            keypad_b,
            "quadruple_clicked",
            lamp_b,
        ))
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
            params: Args::new(),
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

    rt.command(lamp_b, "on", &Args::new())
        .expect("the lamp obeys");

    let (states, events): (Vec<_>, Vec<_>) = rt
        .take_journal()
        .into_iter()
        .partition(|e| matches!(e, Journalled::State { .. }));
    assert!(
        !states.is_empty(),
        "the level change is state, and must be kept"
    );
    assert!(
        events
            .iter()
            .all(|e| !matches!(e, Journalled::Notification { .. })),
        "and must not also be kept as an event: {events:?}"
    );
}

/// Brighter is relative, and that is the whole of why it exists.
///
/// Two lamps left at 20% and 80% are a room somebody arranged. A step keeps them twenty apart;
/// setting both to one number would flatten it, and flattening a room is exactly what a keypad
/// user notices. Absolute levels cannot say "more than now", which is what a brighter button means.
#[test]
fn brighter_steps_each_light_from_where_it_already_is() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"));
    junod::demo::load(&mut rt).expect("virtual drivers load");
    let kitchen = rt.project.add_room("kitchen", "Kitchen");

    let mut lamp = |name: &str, level: u64| {
        let device = rt.add_device("juno.virtual.light", name).expect("a lamp");
        let binding = rt
            .project
            .bindings_of(device)
            .map(|b| b.id)
            .next()
            .expect("one binding");
        rt.project.assign(kitchen, binding);
        let args = Args::from([("level".to_string(), json!(level))]);
        rt.command(binding, "set_level", &args)
            .expect("takes a level");
        binding
    };
    let dim = lamp("Dim", 20);
    let bright = lamp("Bright", 80);

    let level = |rt: &Runtime, b: u32| {
        rt.state_of(b)
            .and_then(|s| s.get("level").cloned())
            .and_then(|v| v.as_u64())
            .unwrap_or(0)
    };

    rt.room_command(kitchen, "dim_up", &Args::new())
        .expect("the room brightens");
    assert_eq!((level(&rt, dim), level(&rt, bright)), (40, 100));

    rt.room_command(
        kitchen,
        "dim_down",
        &Args::from([("step".into(), json!(25))]),
    )
    .expect("and dims by a given step");
    assert_eq!((level(&rt, dim), level(&rt, bright)), (15, 75));
}

/// Plain On is not another spelling of 100%.
///
/// The lamp remembers its own previous level. Only a caller that actually supplied a level may
/// flatten that memory with `set_level`; the room's ordinary On button sends `on`.
#[test]
fn all_lights_on_preserves_the_difference_between_on_and_a_level() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"));
    junod::demo::load(&mut rt).expect("virtual drivers load");
    let room = rt.project.add_room("study", "Study");
    let device = rt
        .add_device("juno.virtual.light", "Desk Lamp")
        .expect("a lamp");
    let binding = rt
        .project
        .bindings_of(device)
        .map(|binding| binding.id)
        .next()
        .unwrap();
    rt.project.assign(room, binding);

    let plain = rt
        .room_command(room, "all_lights_on", &Args::new())
        .expect("turns on");
    assert_eq!(plain.steps, ["Desk Lamp: on"]);

    let explicit = rt
        .room_command(
            room,
            "all_lights_on",
            &Args::from([("level".into(), json!(37))]),
        )
        .expect("sets the requested level");
    assert_eq!(explicit.steps, ["Desk Lamp: 37%"]);
}

/// Down leaves a room dim, not dark.
///
/// `all_lights_off` is a different button. A household that dimmed its way to black and could not
/// find the way back is the failure worth designing out.
#[test]
fn dimming_all_the_way_down_stops_short_of_off() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"));
    junod::demo::load(&mut rt).expect("virtual drivers load");
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let device = rt.add_device("juno.virtual.light", "Lamp").expect("a lamp");
    let binding = rt.project.bindings_of(device).map(|b| b.id).next().unwrap();
    rt.project.assign(kitchen, binding);

    for _ in 0..20 {
        rt.room_command(kitchen, "dim_down", &Args::new())
            .expect("dims");
    }
    let level = rt
        .state_of(binding)
        .and_then(|s| s.get("level").cloned())
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    assert_eq!(
        level, 1,
        "twenty presses of down should leave it on, at the bottom"
    );
}

/// A room command the house cannot honour is refused when the rule is saved.
///
/// Room actions used to be checked for the room existing and nothing else, so a rule naming a
/// command core had no answer for saved cleanly and then did nothing at eleven at night.
#[test]
fn a_rule_calling_a_room_command_that_does_not_exist_is_refused() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"));
    rt.load_dummies();
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let keypad = rt.add_device("dummy.keypad", "Keypad").expect("a keypad");
    let keypad_b = binding_of(&rt, keypad);

    let rule: Automation = serde_json::from_value(json!({
        "name": "Do the thing",
        "trigger": [{ "kind": "event", "binding": keypad_b, "name": "clicked" }],
        "action": [{ "kind": "room", "room": kitchen, "command": "make_tea" }],
    }))
    .expect("it parses");

    let problems = rt
        .add_automation(rule)
        .expect_err("a command the house has no answer for is not a rule");
    assert!(
        problems.iter().any(|p| p.contains("make_tea")),
        "the refusal should name it: {problems:?}"
    );
}

/// And the ones that do exist still save.
#[test]
fn a_rule_calling_a_real_room_command_is_accepted() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"));
    rt.load_dummies();
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let keypad = rt.add_device("dummy.keypad", "Keypad").expect("a keypad");
    let keypad_b = binding_of(&rt, keypad);

    for command in [
        "all_lights_on",
        "all_lights_off",
        "dim_up",
        "dim_down",
        // Back in the contract, and this time with scenes behind it.
        "activate_scene",
    ] {
        let rule: Automation = serde_json::from_value(json!({
            "name": format!("Keypad {command}"),
            "trigger": [{ "kind": "event", "binding": keypad_b, "name": "clicked" }],
            "action": [{ "kind": "room", "room": kitchen, "command": command }],
        }))
        .expect("it parses");
        rt.add_automation(rule)
            .unwrap_or_else(|e| panic!("`{command}` should be a real room command: {e:?}"));
    }
}

/// A rule the bridge already had arrives switched off, with its origin on it.
///
/// The bargain that makes importing safe. A driver's reading of somebody else's automation is an
/// interpretation, and the two systems never mean quite the same thing — so it lands as a proposal
/// on the automations page, not as a house that started behaving differently overnight because a
/// bridge was adopted.
#[test]
fn an_imported_rule_arrives_disabled_and_says_where_it_came_from() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"));
    rt.load_dummies();
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let keypad = rt
        .add_device("dummy.keypad", "Hall Dimmer")
        .expect("a keypad");

    let rule = ImportedRule {
        label: "Hall dimmer — brighter".into(),
        when_device: 0,
        when_proxy: 1,
        when_events: vec!["clicked".into(), "repeating".into()],
        then: vec![ImportedAction::Room {
            room: "Kitchen".into(),
            command: "dim_up".into(),
            args: Args::new(),
        }],
        ..Default::default()
    };

    let (made, problems) = rt.import_rules(&[rule], &[Some(keypad)], "signify.hue.bridge");
    assert_eq!(made, vec!["Hall dimmer — brighter".to_string()]);
    assert!(problems.is_empty(), "{problems:?}");

    let saved = rt.automations().first().cloned().expect("one rule");
    assert!(!saved.enabled, "an imported rule must not start running");
    assert_eq!(saved.created_by, "signify.hue.bridge");
    assert_eq!(
        saved.triggers.len(),
        2,
        "a click and a repeat are one rule, not two"
    );
    assert_eq!(
        saved.actions,
        vec![junod::house::automation::Action::Room {
            room: kitchen,
            command: "dim_up".into(),
            args: Args::new(),
        }]
    );
}

/// A rule pointing at something nobody adopted is dropped, not half-built.
#[test]
fn an_imported_rule_for_an_unpicked_device_is_skipped_quietly() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"));
    rt.load_dummies();
    rt.project.add_room("kitchen", "Kitchen");

    let rule = ImportedRule {
        label: "A remote nobody wanted".into(),
        when_device: 0,
        when_proxy: 1,
        when_events: vec!["clicked".into()],
        then: vec![ImportedAction::Room {
            room: "Kitchen".into(),
            command: "all_lights_on".into(),
            args: Args::new(),
        }],
        ..Default::default()
    };

    // Unticked in the wizard, so it never became a device.
    let (made, problems) = rt.import_rules(&[rule], &[None], "test");
    assert!(made.is_empty());
    assert!(
        problems.is_empty(),
        "declining a device is an ordinary choice, not a problem to report: {problems:?}"
    );
    assert!(rt.automations().is_empty());
}

/// A room the import names but the house does not have is reported, not invented.
///
/// A rule is not a reason for a room to exist. If nothing in it was adopted, an empty room named
/// after the rule would be worse than saying plainly that it could not be brought over.
#[test]
fn an_imported_rule_naming_an_unknown_room_is_refused() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"));
    rt.load_dummies();
    let keypad = rt.add_device("dummy.keypad", "Keypad").expect("a keypad");

    let rule = ImportedRule {
        label: "Conservatory lights".into(),
        when_device: 0,
        when_proxy: 1,
        when_events: vec!["clicked".into()],
        then: vec![ImportedAction::Room {
            room: "Conservatory".into(),
            command: "all_lights_on".into(),
            args: Args::new(),
        }],
        ..Default::default()
    };

    let (made, problems) = rt.import_rules(&[rule], &[Some(keypad)], "test");
    assert!(made.is_empty());
    assert!(
        problems.iter().any(|p| p.contains("Conservatory")),
        "it should say which room it wanted: {problems:?}"
    );
    assert!(
        !rt.project.rooms.iter().any(|r| r.title == "Conservatory"),
        "and must not have made one",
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

/// A press fired from a screen runs the rule, on hardware nobody is standing next to.
///
/// The commissioning case, and the reason `report_as_device` exists rather than reusing
/// `deliver`: that one hands a note to the driver, which works for a dummy and does nothing at
/// all for a real remote — no bridge can be told one of its buttons was pushed. Going straight
/// at the contract is what makes this testable on the keypad somebody owns.
#[test]
fn a_press_can_be_reported_from_a_screen_and_runs_the_rule() {
    let (mut rt, keypad, lamp) = house();
    let (keypad_b, lamp_b) = (binding_of(&rt, keypad), binding_of(&rt, lamp));

    rt.add_automation(key_rule("Key 2 on", keypad_b, "clicked", 2, lamp_b, "on"))
        .expect("the rule is valid");

    let params = Args::from([("key".to_string(), json!(4))]);
    let (_, fired) = rt
        .report_and_fire(keypad_b, "clicked", &params, Surface::Ui)
        .expect("reported");
    assert!(fired.is_empty(), "the wrong key must not run it");
    assert!(!is_on(&rt, lamp_b));

    let params = Args::from([("key".to_string(), json!(2))]);
    let (_, fired) = rt
        .report_and_fire(keypad_b, "clicked", &params, Surface::Ui)
        .expect("reported");
    assert_eq!(fired.len(), 1, "its own key runs it");
    assert!(is_on(&rt, lamp_b), "and the lamp actually moved");
}

/// It is recorded as a person at a screen, never as the device.
///
/// The habit miner reads the journal. If a fortnight of commissioning wrote `Cause::Device`, the
/// house would learn a routine out of rehearsals and start doing it on its own — so the one
/// thing this must never do is claim the wall was touched.
#[test]
fn a_reported_press_is_attributed_to_the_person_who_asked_for_it() {
    let (mut rt, keypad, _) = house();
    let keypad_b = binding_of(&rt, keypad);

    // `key` is required by the contract, and the gate here is the driver's own — so a press
    // fired by hand has to name a key exactly as a remote's would.
    let params = Args::from([("key".to_string(), json!(1))]);
    rt.report_and_fire(keypad_b, "clicked", &params, Surface::Ui)
        .expect("reported");

    let pressed = rt
        .take_journal()
        .into_iter()
        .find_map(|j| match j {
            Journalled::Notification { name, cause, .. } if name == "clicked" => Some(cause),
            _ => None,
        })
        .expect("the press reached the journal");
    assert_eq!(pressed, Cause::Person(Surface::Ui));
    assert!(pressed.is_person(), "and reads as a person downstream");
}

/// An event the device does not send is refused, the same as a command it cannot take.
#[test]
fn a_reported_event_the_contract_does_not_declare_is_refused() {
    let (mut rt, keypad, _) = house();
    let keypad_b = binding_of(&rt, keypad);

    // `has_double` is off on this remote, so `double_clicked` is not in its resolved contract
    // even though the keypad class declares one.
    let params = Args::from([("key".to_string(), json!(1))]);
    rt.report_and_fire(keypad_b, "double_clicked", &params, Surface::Ui)
        .expect_err("a remote without double-click cannot double-click");
}

/// And a key beyond the ones it has, which is the refusal a rule naming key 9 already gets.
#[test]
fn a_reported_press_on_a_key_the_keypad_lacks_is_refused() {
    let (mut rt, keypad, _) = house();
    let keypad_b = binding_of(&rt, keypad);

    let params = Args::from([("key".to_string(), json!(9))]);
    rt.report_and_fire(keypad_b, "clicked", &params, Surface::Ui)
        .expect_err("there is no key 9 on a four-key remote");
}
