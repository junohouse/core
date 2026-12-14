//! One button for a scene and its undoing — a Pico's "Reading" button.
//!
//! Control4's toggle scenes are an on-state and an off-state behind one keypad press. Here the
//! decision is made from the lights themselves, so what is pinned is that it follows the room as
//! people actually leave it: by hand, halfway, in between presses.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::Args;
use junod::driver::dummy::SET;
use junod::house::scene::SceneStep;
use junod::runtime::Runtime;
use serde_json::{Value, json};

struct Room {
    rt: Runtime,
    room: u32,
    lamp: u32,
    strip: u32,
    keypad: u32,
}

fn args(v: Value) -> Args {
    serde_json::from_value(v).unwrap()
}

fn step(binding: u32, command: &str, a: Value) -> SceneStep {
    SceneStep { binding, command: command.into(), args: args(a) }
}

/// A lounge with a warm lamp and a coloured strip, a "Reading" scene and a "Dim" scene, and a
/// keypad whose first key toggles Reading.
/// A light that dims, tunes, colours and fades — what a Hue bulb declares.
const BULB: &str = r#"
[driver]
id = "test.bulb"
name = "Colour bulb"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "light"
primary = true
capabilities = { dimmer = true, supports_color = true, supports_cct = true, cct_min = 2000, cct_max = 6500, supports_ramp = true, ramp_rate_max_ms = 6553000 }
"#;

/// A Pico. A dummy rather than the virtual keypad, because a dummy has the door presses arrive by.
const PICO: &str = r#"
[driver]
id = "test.pico"
name = "Pico"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "keypad"
primary = true
capabilities = { key_count = 4 }
"#;

fn room() -> Room {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"));
    junod::demo::load(&mut rt).expect("virtual drivers load");
    let contract = rt.proxies.get("light").expect("a light contract").clone();
    rt.load_driver(
        junod::driver::manifest::Manifest::parse(BULB).expect("parses"),
        std::sync::Arc::new(junod::driver::dummy::Dummy::new("Bulb".into(), contract, 1)),
    )
    .expect("loads");
    let keypad = rt.proxies.get("keypad").expect("a keypad contract").clone();
    rt.load_driver(
        junod::driver::manifest::Manifest::parse(PICO).expect("parses"),
        std::sync::Arc::new(junod::driver::dummy::Dummy::new("Pico".into(), keypad, 1)),
    )
    .expect("loads");
    let room = rt.project.add_room("lounge", "Lounge");
    let mut add = |rt: &mut Runtime, driver: &str, name: &str| {
        let device = rt.add_device(driver, name).expect("adds");
        let binding = rt.project.bindings_of(device).next().expect("binding").id;
        rt.project.assign(room, binding);
        (device, binding)
    };
    let (_, lamp) = add(&mut rt, "test.bulb", "Lamp");
    let (_, strip) = add(&mut rt, "test.bulb", "Strip");
    let (keypad, _) = add(&mut rt, "test.pico", "Pico");
    rt.bind_all().expect("binds");

    rt.project.put_scene(
        "Reading",
        vec![room],
        vec![
            step(lamp, "set_level", json!({ "level": 80, "ramp_ms": 500 })),
            step(lamp, "set_cct", json!({ "kelvin": 2700, "ramp_ms": 500 })),
            step(strip, "set_color", json!({ "hue": 358.0, "sat": 60.0, "ramp_ms": 250 })),
        ],
    );
    rt.project.put_scene(
        "Dim",
        vec![room],
        vec![step(lamp, "set_level", json!({ "level": 10 })), step(strip, "off", json!({}))],
    );
    Room { rt, room, lamp, strip, keypad }
}

fn level(rt: &Runtime, b: u32) -> u64 {
    rt.state_of(b).and_then(|s| s.get("level")).and_then(Value::as_u64).unwrap_or(0)
}

fn on(rt: &Runtime, b: u32) -> bool {
    rt.state_of(b).and_then(|s| s.get("on")).and_then(Value::as_bool).unwrap_or(false)
}

fn toggle(r: &mut Room, off: Option<&str>) {
    let mut a = args(json!({ "name": "Reading" }));
    if let Some(off) = off {
        a.insert("off".into(), json!(off));
    }
    let outcome = r.rt.room_command(r.room, "toggle_scene", &a).expect("toggles");
    assert!(outcome.problems.is_empty(), "{:?}", outcome.problems);
}

#[test]
fn a_scene_carries_colour_temperature_colour_and_ramps_per_light() {
    let mut r = room();
    r.rt.room_command(r.room, "activate_scene", &args(json!({ "name": "Reading" }))).expect("on");
    let lamp = r.rt.state_of(r.lamp).cloned().unwrap();
    assert_eq!(lamp.get("level"), Some(&json!(80)));
    assert_eq!(lamp.get("kelvin"), Some(&json!(2700)));
    let strip = r.rt.state_of(r.strip).cloned().unwrap();
    assert_eq!(strip.get("hue").and_then(Value::as_f64), Some(358.0));
}

#[test]
fn pressing_twice_puts_it_on_then_turns_off_what_it_lit() {
    let mut r = room();
    toggle(&mut r, None);
    assert!(r.rt.scene_showing(r.rt.project.scene_named(Some(r.room), "Reading").unwrap()));
    assert_eq!(level(&r.rt, r.lamp), 80);
    toggle(&mut r, None);
    assert!(!on(&r.rt, r.lamp) && !on(&r.rt, r.strip), "second press turns its lights off");
}

#[test]
fn the_off_state_can_be_another_scene() {
    let mut r = room();
    toggle(&mut r, Some("Dim"));
    toggle(&mut r, Some("Dim"));
    assert_eq!(level(&r.rt, r.lamp), 10, "the off-state is Dim");
    assert!(!on(&r.rt, r.strip));
    toggle(&mut r, Some("Dim"));
    assert_eq!(level(&r.rt, r.lamp), 80, "and Reading again from Dim");
}

#[test]
fn leaving_the_scene_by_hand_means_the_next_press_brings_it_back() {
    let mut r = room();
    toggle(&mut r, None);
    // Somebody nudges the lamp at the wall. The room no longer looks like Reading.
    r.rt.simulate_report(r.lamp, "level", json!(45), None).expect("dimmed by hand");
    toggle(&mut r, None);
    assert_eq!(level(&r.rt, r.lamp), 80, "brought back, not turned off");
}

/// The keypad end: an ordinary rule on the key, with the room command as its action.
#[test]
fn a_keypad_key_toggles_it() {
    let mut r = room();
    let rule = junod::house::automation::Automation::parse(&format!(
        r#"
name = "Pico Reading"
[[trigger]]
kind = "event"
binding = {keypad}
name = "clicked"
params = {{ key = 1 }}
[[action]]
kind = "room"
room = {room}
command = "toggle_scene"
args = {{ name = "Reading" }}
"#,
        keypad = r.rt.project.bindings_of(r.keypad).next().unwrap().id,
        room = r.room
    ))
    .expect("parses");
    r.rt.add_automation(rule).expect("valid, including against the room contract");

    let press = Args::from([("key".to_string(), json!("clicked")), ("params".to_string(), json!({ "key": 1 }))]);
    r.rt.deliver_and_fire(r.keypad, SET, &press).expect("pressed");
    assert_eq!(level(&r.rt, r.lamp), 80);
    r.rt.deliver_and_fire(r.keypad, SET, &press).expect("pressed again");
    assert!(!on(&r.rt, r.lamp));
}
