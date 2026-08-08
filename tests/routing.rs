//! End-to-end: two drivers that have never heard of each other, wired by the installer.
//!
//! This is the test that proves the connections abstraction. The fireplace driver knows only
//! that it needs "a relay". The relay board knows nothing about fireplaces. Core resolves one
//! to the other because someone drew a line in the UI.

mod common;

use common::*;
use driver_sdk::proxy::ProxyRegistry;
use junod::driver::Declarative;
use junod::driver::manifest::Manifest;
use junod::runtime::Runtime;
use junod::runtime::{DispatchError, Event};
use serde_json::json;
use std::sync::Arc;

/// A project with one 8-relay board and one fireplace, valve on relay 3.
fn wired() -> (Runtime, u32, u32) {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());

    let board = Manifest::parse(&RelayBoard::manifest("acme.relay8", 8)).unwrap();
    rt.load_driver(board, Arc::new(RelayBoard)).unwrap();
    let board_dev = rt.add_device("acme.relay8", "Rack Relay Board").unwrap();

    let fireplace = Manifest::parse(FIREPLACE_MANIFEST).unwrap();
    rt.load_driver(
        fireplace,
        Arc::new(Declarative::parse(FIREPLACE_COMMANDS, 1).unwrap()),
    )
    .unwrap();
    let fire_dev = rt
        .add_device("generic.fireplace.relay", "Living Room Fireplace")
        .unwrap();

    let relay3 = rt.project.binding_of(board_dev, 3).unwrap();
    let fire = rt.project.binding_of(fire_dev, 1).unwrap();

    rt.wire(fire_dev, 1, relay3)
        .expect("valve wired to relay 3");
    (rt, fire, relay3)
}

#[test]
fn a_switch_command_travels_through_to_the_relay_and_back() {
    let (mut rt, fire, relay3) = wired();

    let events = rt.command(fire, "on", &empty()).unwrap();

    // The relay closed, said so, and the fireplace mirrored that as its own state.
    assert_eq!(state(&rt, relay3, "closed"), json!(true));
    assert_eq!(state(&rt, fire, "on"), json!(true));

    assert_eq!(
        events,
        vec![
            Event::Notification {
                binding: relay3,
                name: "relay_changed".into(),
                args: args(&[("closed", json!(true))])
            },
            Event::State {
                binding: relay3,
                key: "closed".into(),
                value: json!(true)
            },
            Event::Notification {
                binding: fire,
                name: "switch_changed".into(),
                args: args(&[("on", json!(true))])
            },
            Event::State {
                binding: fire,
                key: "on".into(),
                value: json!(true)
            },
        ]
    );

    rt.command(fire, "off", &empty()).unwrap();
    assert_eq!(state(&rt, relay3, "closed"), json!(false));
    assert_eq!(state(&rt, fire, "on"), json!(false));
}

#[test]
fn the_relay_can_be_driven_directly_and_the_fireplace_still_follows() {
    // Someone hits the relay from the UI, or another automation does. The fireplace's state
    // must not go stale just because the command did not come through it.
    let (mut rt, fire, relay3) = wired();
    rt.command(relay3, "close", &empty()).unwrap();
    assert_eq!(state(&rt, fire, "on"), json!(true));
}

#[test]
fn unchanged_state_produces_no_state_event() {
    let (mut rt, fire, _) = wired();
    rt.command(fire, "on", &empty()).unwrap();
    let again = rt.command(fire, "on", &empty()).unwrap();
    assert!(
        !again.iter().any(|e| matches!(e, Event::State { .. })),
        "a re-issued command must not fake a state change: {again:#?}"
    );
}

#[test]
fn one_module_serves_many_devices_with_separate_state() {
    // Five Roku TVs share one loaded driver. Here: two relay boards, one module, and closing
    // a relay on board A must not touch board B.
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    let board = Manifest::parse(&RelayBoard::manifest("acme.relay8", 8)).unwrap();
    rt.load_driver(board, Arc::new(RelayBoard)).unwrap();

    let a = rt.add_device("acme.relay8", "Rack A").unwrap();
    let b = rt.add_device("acme.relay8", "Rack B").unwrap();
    assert_ne!(a, b);

    let a1 = rt.project.binding_of(a, 1).unwrap();
    let b1 = rt.project.binding_of(b, 1).unwrap();

    rt.command(a1, "close", &empty()).unwrap();
    assert_eq!(state(&rt, a1, "closed"), json!(true));
    assert!(state(&rt, b1, "closed").is_null(), "B is untouched");

    rt.command(b1, "toggle", &empty()).unwrap();
    assert_eq!(state(&rt, b1, "closed"), json!(true));
    assert_eq!(state(&rt, a1, "closed"), json!(true));
}

#[test]
fn an_unwired_control_connection_is_an_error_not_silence() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    let fireplace = Manifest::parse(FIREPLACE_MANIFEST).unwrap();
    rt.load_driver(
        fireplace,
        Arc::new(Declarative::parse(FIREPLACE_COMMANDS, 1).unwrap()),
    )
    .unwrap();
    let dev = rt.add_device("generic.fireplace.relay", "Orphan").unwrap();
    let fire = rt.project.binding_of(dev, 1).unwrap();

    assert_eq!(
        rt.command(fire, "on", &empty()),
        Err(DispatchError::UnwiredControl {
            device: dev,
            control: 1
        })
    );

    // And the installer can see it coming.
    let manifest = rt.manifest_of(dev).unwrap().clone();
    assert_eq!(rt.project.unwired(&manifest, dev), vec![1]);
}

#[test]
fn wiring_the_wrong_kind_of_provider_is_refused() {
    let (mut rt, fire, relay3) = wired();

    // The valve is a relay consumer. Pointing it at a `switch` binding must be rejected on
    // type — the installer finds out while drawing the line, not when the fire won't light.
    let dev2 = rt
        .add_device("generic.fireplace.relay", "Second Fireplace")
        .unwrap();
    let err = rt.wire(dev2, 1, fire).unwrap_err();
    assert!(
        err.contains("relay") && err.contains("switch"),
        "expected a type mismatch, got: {err}"
    );

    // Two fireplaces may share one relay's *binding* only once per control connection.
    rt.wire(dev2, 1, relay3).expect("a valid relay is accepted");
    let err = rt.wire(dev2, 1, relay3).unwrap_err();
    assert!(err.contains("already wired"), "{err}");
}

#[test]
fn two_devices_can_follow_the_same_relay() {
    // Nothing stops an installer wiring two consumers to one provider, and both must hear it.
    let (mut rt, fire, relay3) = wired();
    let dev2 = rt
        .add_device("generic.fireplace.relay", "Second Fireplace")
        .unwrap();
    let fire2 = rt.project.binding_of(dev2, 1).unwrap();
    rt.wire(dev2, 1, relay3).unwrap();

    rt.command(relay3, "close", &empty()).unwrap();
    assert_eq!(state(&rt, fire, "on"), json!(true));
    assert_eq!(state(&rt, fire2, "on"), json!(true));
}

#[test]
fn the_proxy_contract_still_gates_commands_at_the_far_end() {
    let (mut rt, fire, relay3) = wired();

    // `switch` has no `set_level` at all.
    assert!(matches!(
        rt.command(fire, "set_level", &args(&[("level", json!(50))])),
        Err(DispatchError::Rejected(_, _))
    ));

    // `pulse` needs supports_pulse, which this board declared.
    assert!(rt.contract_of(relay3).unwrap().supports("pulse"));
    rt.command(relay3, "pulse", &args(&[("ms", json!(500))]))
        .unwrap();

    // ...and its argument is range-checked against the contract.
    assert!(matches!(
        rt.command(relay3, "pulse", &args(&[("ms", json!(999_999))])),
        Err(DispatchError::Rejected(_, _))
    ));
}

#[test]
fn rooms_carry_authored_context_for_the_assistant() {
    let (mut rt, fire, _) = wired();
    let living = rt.project.add_room("living_room", "Living Room");
    rt.project.assign(living, fire);

    let room = rt
        .project
        .rooms
        .iter_mut()
        .find(|r| r.id == living)
        .unwrap();
    room.aliases = vec!["den".into(), "family room".into()];
    room.context.description = "Open-plan, opens onto the kitchen.".into();
    room.context.notes = vec!["The fireplace is under the TV".into()];

    let room = rt.project.room_by_key("living_room").unwrap();
    assert_eq!(room.bindings, vec![fire]);
    assert!(room.aliases.contains(&"den".to_string()));
    assert!(!room.context.description.is_empty());
}
