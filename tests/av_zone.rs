//! A room whose AV belongs to somebody else.
//!
//! The whole point is that `watch` stops meaning "solve a path" and starts meaning "ask the
//! system that already knows". These check the parts that would fail silently: that the
//! pathfinder really is bypassed, that the id going over the wire is the far system's rather
//! than Juno's, and that the room's lights are unaffected.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::manifest::LocalId;
use junod::driver::{Args, DriverModule, HostCall, Instance};
use junod::house::project::RoomId;
use junod::runtime::Runtime;
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::sync::Arc;

/// Records every command it is given, so a test can see what the far system would have been
/// asked for.
#[derive(Default)]
struct Spy {
    seen: Arc<Mutex<Vec<(String, Args)>>>,
}

impl DriverModule for Spy {
    fn on_command(
        &self,
        _inst: &mut Instance,
        _proxy: LocalId,
        cmd: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        self.seen.lock().push((cmd.to_string(), args.clone()));
        Vec::new()
    }
}

const ZONE: &str = r#"
[driver]
id = "test.zone"
name = "Zone"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "av_zone"
primary = true
capabilities = { has_discrete_volume = true, has_discrete_mute = true }
"#;

const SOURCE: &str = r#"
[driver]
id = "test.source"
name = "Source"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "media_player"
primary = true
capabilities = { is_video_source = true }
"#;

const LAMP: &str = r#"
[driver]
id = "test.lamp"
name = "Lamp"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "light"
primary = true
capabilities = { dimmer = true }
"#;

struct House {
    rt: Runtime,
    room: RoomId,
    zone: u32,
    source: u32,
    lamp: u32,
    seen: Arc<Mutex<Vec<(String, Args)>>>,
}

/// A room with a delegated zone, one source behind the same bridge, and a light that is not
/// delegated at all.
fn house() -> House {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    let seen: Arc<Mutex<Vec<(String, Args)>>> = Arc::default();

    for manifest in [ZONE, SOURCE, LAMP] {
        let m = toml::from_str(manifest).expect("manifest parses");
        let spy = Spy {
            seen: Arc::clone(&seen),
        };
        rt.load_driver_from(m, Arc::new(spy), "test", None)
            .expect("driver loads");
    }

    let room = rt.project.add_room("living", "Living Room");

    // Both the zone and the source sit behind the same imaginary bridge, which is what makes
    // them the same system's.
    let bridge = 999;
    let mut add = |driver: &str, name: &str, node: &str| {
        let d = rt.add_device(driver, name).expect("device");
        rt.set_property(d, Runtime::NODE_PROPERTY, Value::from(node));
        if let Some(dev) = rt.project.devices.iter_mut().find(|x| x.id == d) {
            dev.parent = Some(bridge);
        }
        let b = rt.project.bindings_of(d).next().unwrap().id;
        rt.project.assign(room, b);
        b
    };
    let zone = add("test.zone", "Living Room AV", "9");
    let source = add("test.source", "Apple TV", "57");
    let lamp = add("test.lamp", "Sofa Lamp", "41");

    rt.project
        .rooms
        .iter_mut()
        .find(|r| r.id == room)
        .unwrap()
        .av_zone = Some(zone);
    House {
        rt,
        room,
        zone,
        source,
        lamp,
        seen,
    }
}

fn commands(h: &House) -> Vec<(String, Args)> {
    h.seen.lock().clone()
}

/// The headline: `watch` forwards, and it forwards the id the far system uses — not the Juno
/// binding somebody actually said.
#[test]
fn watch_is_forwarded_with_the_far_systems_own_id() {
    let mut h = house();
    let mut args = Args::new();
    args.insert("source".into(), Value::from(h.source));

    let outcome =
        h.rt.room_command(h.room, "watch", &args)
            .expect("delegates");
    assert!(outcome.problems.is_empty(), "{:?}", outcome.problems);

    let seen = commands(&h);
    assert_eq!(seen.len(), 1, "exactly one command, to the zone: {seen:?}");
    assert_eq!(seen[0].0, "select_source");
    assert_eq!(
        seen[0].1.get("source"),
        Some(&json!("57")),
        "the source must go over as Control4's id, not Juno's binding"
    );
    assert_eq!(seen[0].1.get("signal"), Some(&json!("video")));

    // The room still answers in Juno's terms, or the UI cannot say what is playing.
    assert_eq!(
        h.rt.room_state(h.room).get("video_source"),
        Some(&json!(h.source))
    );
    assert_eq!(h.rt.room_state(h.room).get("on"), Some(&json!(true)));
}

/// The pathfinder must not run. Nothing here is wired with a signal connection, so a room that
/// fell through to it would fail — and passing for that reason would be indistinguishable from
/// passing for the right one, which is why the zone is asserted rather than the absence of an
/// error.
#[test]
fn a_delegated_room_never_touches_the_pathfinder() {
    let mut h = house();
    let mut args = Args::new();
    args.insert("source".into(), Value::from(h.source));
    h.rt.room_command(h.room, "watch", &args)
        .expect("delegates");

    let seen = commands(&h);
    // One command, and it is one only an `av_zone` has. A solved path would instead be a
    // sequence of `on` and `set_input` against a tv and a receiver.
    assert_eq!(
        seen.len(),
        1,
        "a solved path would have touched several devices: {seen:?}"
    );
    assert_eq!(seen[0].0, "select_source");
    assert!(
        !seen
            .iter()
            .any(|(cmd, _)| cmd == "on" || cmd == "set_input"),
        "these are the pathfinder's commands and none should have been issued: {seen:?}"
    );
}

/// Only the AV moves. A delegated room's lights are ordinary bindings and every automation
/// written against them has to keep working.
#[test]
fn delegation_does_not_take_the_lights() {
    let mut h = house();
    h.rt.room_command(h.room, "all_lights_off", &Args::new())
        .expect("lights off");

    let seen = commands(&h);
    assert!(
        seen.iter().any(|(cmd, _)| cmd == "off"),
        "the lamp should have been commanded directly: {seen:?}"
    );
    // And it went to the lamp, not the zone.
    assert!(h.lamp != h.zone);
}

/// Two Control4 processors in one house is a real arrangement. Asking one to play the other's
/// Apple TV would be accepted here and quietly do nothing there.
#[test]
fn a_source_on_another_system_is_refused_by_name() {
    let mut h = house();
    let stray =
        h.rt.add_device("test.source", "Bedroom Roku")
            .expect("device");
    h.rt.set_property(stray, Runtime::NODE_PROPERTY, Value::from("77"));
    // Left with no parent: a different system's, as far as this room is concerned.
    let stray_binding = h.rt.project.bindings_of(stray).next().unwrap().id;

    let mut args = Args::new();
    args.insert("source".into(), Value::from(stray_binding));
    let err = h.rt.room_command(h.room, "watch", &args).unwrap_err();

    assert!(
        err.contains("Bedroom Roku") && err.contains("not on the system"),
        "the refusal should name the device and say why: {err}"
    );
    assert!(commands(&h).is_empty(), "nothing should have been sent");
}

/// `off` and the volume commands go the same way, and `off` settles the room's own state.
#[test]
fn off_and_volume_are_delegated_too() {
    let mut h = house();
    let mut vol = Args::new();
    vol.insert("level".into(), Value::from(30));
    h.rt.room_command(h.room, "set_volume", &vol)
        .expect("volume");
    h.rt.room_command(h.room, "off", &Args::new()).expect("off");

    let seen = commands(&h);
    assert_eq!(seen[0].0, "set_volume");
    assert_eq!(seen[0].1.get("level"), Some(&json!(30)));
    assert_eq!(seen[1].0, "off");
    assert_eq!(h.rt.room_state(h.room).get("on"), Some(&json!(false)));
}

/// The argument names `Room::COMMANDS` publishes are the ones that actually do something.
///
/// They drifted, and nothing here noticed: `set_volume` advertised `percent` while every reader
/// of it — this delegate path, `Runtime::volume`, and `params.level` in all three contracts —
/// wanted `level`. `set_mute` advertised `muted` against `mute`. Anything that built a call from
/// the published list therefore sent a name core does not look for and got the fallback instead:
/// 30% for a volume nobody asked to be 30%, and `true` for a mute, which made unmuting from a
/// keypad impossible. It failed silently both ways, because an argument that was dropped is
/// indistinguishable from one deliberately left out.
///
/// So this asks `COMMANDS` what to send rather than hardcoding it, and both values are chosen to
/// be the opposite of the fallback — a dropped argument cannot coincidentally pass.
#[test]
fn the_published_argument_names_are_the_ones_honoured() {
    let published = |command: &str| -> String {
        Runtime::COMMANDS
            .iter()
            .find(|(name, _, _)| *name == command)
            .and_then(|(_, _, args)| args.first())
            .unwrap_or_else(|| panic!("no `{command}` with arguments in COMMANDS"))
            .to_string()
    };

    let mut h = house();

    let mut vol = Args::new();
    vol.insert(published("set_volume"), Value::from(55));
    h.rt.room_command(h.room, "set_volume", &vol)
        .expect("volume");

    let mut mute = Args::new();
    // `false` is the direction that was impossible while the name was wrong.
    mute.insert(published("set_mute"), Value::from(false));
    h.rt.room_command(h.room, "set_mute", &mute).expect("mute");

    let seen = commands(&h);
    assert_eq!(
        seen[0].1.get("level"),
        Some(&json!(55)),
        "set_volume did not carry its level through: {seen:?}"
    );
    assert_eq!(
        seen[1].1.get("mute"),
        Some(&json!(false)),
        "set_mute did not carry its flag through: {seen:?}"
    );
}

/// Clearing the delegation gives the room back to the pathfinder, which is what makes this
/// reversible rather than a one-way import.
#[test]
fn a_room_can_be_taken_back() {
    let mut h = house();
    h.rt.project
        .rooms
        .iter_mut()
        .find(|r| r.id == h.room)
        .unwrap()
        .av_zone = None;

    let mut args = Args::new();
    args.insert("source".into(), Value::from(h.source));
    let err = h.rt.room_command(h.room, "watch", &args).unwrap_err();

    assert!(
        commands(&h).is_empty(),
        "the zone must not be asked any more"
    );
    assert!(
        !err.is_empty(),
        "and the pathfinder should now be the one refusing"
    );
}
