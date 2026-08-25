//! Something plugged in that Juno cannot talk to.
//!
//! A games console on HDMI 3 is not a device in any sense the control system recognises — no
//! protocol, no address, nothing to send. It is still the thing somebody wants to watch, and
//! before this the only place that fact lived was the television's own input list, where the
//! house could not see it.

mod common;

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::manifest::Manifest;
use junod::house::project::SignalLink;
use junod::runtime::Runtime;
use std::sync::Arc;

const SET: &str = r#"
[driver]
id = "test.set"
name = "Set (test)"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "tv"
primary = true
capabilities = { has_discrete_input = true }

[[connection]]
id = 1003
proxy = 1
dir = "consumer"
class = "HDMI"
name = "HDMI 3"
"#;

struct Nothing;
impl driver_sdk::host::DriverModule for Nothing {
    fn on_command(
        &self,
        _i: &mut driver_sdk::host::Instance,
        _p: driver_sdk::LocalId,
        _c: &str,
        _a: &driver_sdk::host::Args,
    ) -> Vec<driver_sdk::host::HostCall> {
        Vec::new()
    }
}

/// A console wired to a television is something the room can be switched to.
#[test]
fn a_basic_input_is_a_room_source_once_it_is_wired() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    junod::builtin_drivers::load_all(&mut rt).expect("the built-ins load");
    rt.load_driver(Manifest::parse(SET).expect("parses"), Arc::new(Nothing))
        .expect("loads");

    let room = rt.project.add_room("den", "Den");
    let set = rt.add_device("test.set", "Television").expect("adds");
    let console = rt
        .add_device(junod::builtin_drivers::input::DRIVER_ID, "PlayStation")
        .expect("the built-in is loadable and addable");
    rt.set_property(console, "What is connected", serde_json::json!("console"));

    for device in [set, console] {
        let bindings: Vec<u32> = rt.project.bindings_of(device).map(|b| b.id).collect();
        for b in bindings {
            rt.project.assign(room, b);
        }
    }
    rt.infer_room_endpoints(room);

    // Nothing offers it yet: a console nobody has drawn a cable for reaches no display, and
    // offering it would be offering a dead end.
    assert!(
        !rt.room_inputs(room).iter().any(|i| i.device == console),
        "an unwired console is not a source",
    );

    // Draw the lead: the console's HDMI out into the set's HDMI 3.
    rt.project.signal_links.push(SignalLink {
        from_device: console,
        from_connection: 1,
        to_device: set,
        to_connection: 1003,
    });

    let offered = rt.room_inputs(room);
    let it = offered
        .iter()
        .find(|i| i.device == console)
        .expect("wired to the room's display, so the room can be switched to it");
    assert_eq!(it.kind, "input");
    assert_eq!(it.name, "PlayStation");

    // And it has nothing to be asked. That is the reason it is not a `media_player` with the
    // capabilities turned off: `play` is ungated on that contract, so every console in the
    // house would have offered a Play button reaching nothing.
    let contract = rt.contract_of(it.binding).expect("a resolved contract");
    assert!(
        contract.commands.is_empty(),
        "a cable takes no commands: {:?}",
        contract.commands,
    );
    assert_eq!(contract.cap("is_video_source").as_bool(), Some(true));
}

/// What is on the end of the cable travels with it, so a screen draws a console and not the
/// word "Input".
#[test]
fn what_is_connected_is_reported_and_offered_with_the_source() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    junod::builtin_drivers::load_all(&mut rt).expect("the built-ins load");

    let console = rt
        .add_device(junod::builtin_drivers::input::DRIVER_ID, "Blu-ray")
        .expect("adds");
    // Seeded from the manifest's default, so a device added and never edited still says
    // something rather than nothing.
    assert_eq!(
        rt.project
            .resolved_properties(console)
            .get("What is connected")
            .and_then(|v| v.as_str()),
        Some("console"),
    );

    rt.set_property(console, "What is connected", serde_json::json!("disc"));
    let binding = rt.project.bindings_of(console).next().expect("one binding").id;
    let _ = rt.bind_all();
    assert_eq!(
        common::state(&rt, binding, "kind").as_str(),
        Some("disc"),
        "reported on bind, so changing the property is enough — swap the console for a laptop \
         and the picture follows",
    );
}

/// A television on something the room cannot be switched to still says what it is showing.
///
/// A set on AirPlay, or on an HDMI port nobody drew a cable to, is showing something real — and
/// every screen in the house said "Nothing playing", because the only things they could name
/// were sources the room can be switched to. Showable, not pickable: it never appears in
/// `room_inputs`, because nothing switches a television to AirPlay and a tile for it could only
/// disappoint.
#[test]
fn a_set_on_an_unconnected_input_says_what_it_is_showing() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    junod::builtin_drivers::load_all(&mut rt).expect("the built-ins load");
    rt.load_driver(Manifest::parse(SET).expect("parses"), Arc::new(Nothing))
        .expect("loads");

    let room = rt.project.add_room("den", "Den");
    let set = rt.add_device("test.set", "Television").expect("adds");
    let screen = rt.project.bindings_of(set).next().expect("one binding").id;
    rt.project.assign(room, screen);
    rt.infer_room_endpoints(room);

    // Off is showing nothing, and naming an input on a dark television is worse than saying so.
    let _ = rt.simulate_report(screen, "connection", serde_json::json!(1003), None);
    assert_eq!(rt.room_showing(room), None, "a dark set shows nothing");

    let _ = rt.simulate_report(screen, "on", serde_json::json!(true), None);
    assert_eq!(
        rt.room_showing(room).as_deref(),
        Some("HDMI 3"),
        "on a jack with no cable drawn to it, the jack is the answer",
    );

    // With a cable, it is not: the box on the far end is, and the pool already names it.
    let console = rt
        .add_device(junod::builtin_drivers::input::DRIVER_ID, "PlayStation")
        .expect("adds");
    rt.project.signal_links.push(SignalLink {
        from_device: console,
        from_connection: 1,
        to_device: set,
        to_connection: 1003,
    });
    assert_eq!(rt.room_showing(room), None, "something else answers now");

    // One of the set's own beats the jack it is nominally on — that is what the set is showing.
    let _ = rt.simulate_report(screen, "source", serde_json::json!("AirPlay"), None);
    assert_eq!(rt.room_showing(room).as_deref(), Some("AirPlay"));

    // And it is never offered as something to switch to.
    assert!(
        !rt.room_inputs(room).iter().any(|i| i.name == "AirPlay"),
        "showable, not pickable",
    );

    // Back on a jack, and the set stops claiming AirPlay.
    let _ = rt.simulate_report(screen, "source", serde_json::json!(""), None);
    assert_eq!(rt.room_showing(room), None);
}
