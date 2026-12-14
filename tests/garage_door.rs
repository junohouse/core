//! A garage door built from a relay and a reed switch.
//!
//! What matters is that the door's commands are decided by where it *is*: the opener has one
//! button, so "close" pressed on a shut door opens it. These drive the real builtin driver through
//! a virtual I/O board, the same wiring an installer draws on the connections canvas.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::Args;
use junod::runtime::{Event, Runtime};
use serde_json::{Value, json};

struct Garage {
    rt: Runtime,
    door: u32,
    relay: u32,
    sensor: u32,
}

fn garage(travel_seconds: u64) -> Garage {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"));
    junod::demo::load(&mut rt).expect("virtual drivers load");
    junod::builtin_drivers::load_all(&mut rt).expect("builtin drivers load");

    let io = rt.add_device("juno.virtual.io", "Z-Wave relay").expect("io board");
    let relay = rt.project.binding_of(io, 1).expect("relay 1");
    let sensor = rt.project.binding_of(io, 3).expect("contact 1");

    let device = rt.add_device("juno.garage_door", "Back Garage").expect("garage door");
    rt.set_property(device, "Travel seconds", json!(travel_seconds));
    let manifest = rt.manifest_of(device).expect("manifest").clone();
    rt.project.link_control(&manifest, device, 1, relay).expect("opener wired");
    rt.project.link_control(&manifest, device, 2, sensor).expect("sensor wired");
    rt.bind_all().expect("binds");
    let door = rt.project.binding_of(device, 1).expect("door binding");
    Garage { rt, door, relay, sensor }
}

fn is_open(g: &Garage) -> Option<bool> {
    g.rt.state_of(g.door).and_then(|s| s.get("open")).and_then(Value::as_bool)
}

/// Whether a command pressed the opener: the virtual relay reports closing for the pulse.
fn pressed(events: &[Event], relay: u32) -> bool {
    events.iter().any(|e| matches!(e, Event::State { binding, key, .. } if *binding == relay && key == "closed"))
}

fn sensor(g: &mut Garage, closed: bool) {
    g.rt.simulate_report(g.sensor, "closed", json!(closed), None).expect("sensor reports");
}

#[test]
fn the_sensor_is_the_doors_position_and_rules_can_see_it() {
    let mut g = garage(30);
    assert_eq!(is_open(&g), None, "nothing is claimed before the sensor has spoken");
    sensor(&mut g, false);
    assert_eq!(is_open(&g), Some(true), "reed switch apart: the door is up");
    sensor(&mut g, true);
    assert_eq!(is_open(&g), Some(false));
}

#[test]
fn a_door_already_where_it_was_sent_is_not_pressed() {
    let mut g = garage(30);
    sensor(&mut g, true); // shut

    let events = g.rt.command(g.door, "close", &Args::new()).expect("accepted");
    assert!(!pressed(&events, g.relay), "close on a shut door must not press the button — it would open it");

    let events = g.rt.command(g.door, "open", &Args::new()).expect("accepted");
    assert!(pressed(&events, g.relay), "open on a shut door presses the button");
}

#[test]
fn a_door_that_does_not_arrive_reports_itself_stuck() {
    let mut g = garage(0);
    sensor(&mut g, true);
    g.rt.command(g.door, "open", &Args::new()).expect("accepted");
    // Never opens: the sensor stays closed.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut stuck = false;
    while !stuck && std::time::Instant::now() < deadline {
        stuck = g.rt.tick_wakeups().iter().any(|e| {
            matches!(e, Event::Notification { binding, name, args }
                if *binding == g.door && name == "stuck" && args.get("wanted") == Some(&json!("open")))
        });
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(stuck, "a door that never got there must say so");
}

#[test]
fn a_door_that_arrives_is_not_stuck() {
    let mut g = garage(0);
    sensor(&mut g, true);
    g.rt.command(g.door, "open", &Args::new()).expect("accepted");
    sensor(&mut g, false); // it opened
    for _ in 0..20 {
        let events = g.rt.tick_wakeups();
        assert!(
            !events.iter().any(|e| matches!(e, Event::Notification { name, .. } if name == "stuck")),
            "arrived, so not stuck"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// "Left open for ten minutes" is not a feature of the door, it is a rule over its state — the
/// `state_for` trigger already waits, and is reset by the door closing.
#[test]
fn left_open_is_an_ordinary_rule() {
    let g = garage(30);
    let rule = junod::house::automation::Automation::parse(&format!(
        r#"
name = "Garage left open"
[[trigger]]
kind = "state_for"
binding = {door}
key = "open"
to = true
for_seconds = 600
[[action]]
kind = "notify"
title = "The back garage has been open for ten minutes"
severity = "alert"
category = "garage"
"#,
        door = g.door
    ))
    .expect("parses");
    let rt = g.rt;
    assert_eq!(rt.check_automation(&rule), Vec::<String>::new());
}
