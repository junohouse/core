//! The HomeKit ecobee's pairing wizard, up to the point a real thermostat is needed.
//!
//! `_hap._tcp` is answered by *every* HomeKit accessory in the house, so what this is really
//! about is the driver not offering someone else's hardware. HomeKit pairing is exclusive and
//! a wrong one is undone with a factory reset, so "found something" is not good enough.

use junod::Runtime;
use junod::driver::host::SetupStep;
use junod::proxy::ProxyRegistry;
use serde_json::{Value, json};

fn rt_with_hap_driver() -> Option<Runtime> {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    let dist = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../dist");
    let (loaded, _failed) = rt.install_dir(&dist, "package");
    loaded
        .iter()
        .any(|id| id == "ecobee.hap.thermostat")
        .then_some(rt)
}

/// An mDNS answer shaped the way core's scan produces one.
fn announced(name: &str, address: &str, port: u16, model: &str, paired: bool) -> Value {
    json!({
        "name": format!("{name}._hap._tcp.local."),
        "address": address,
        "port": port,
        "txt": { "md": model, "sf": if paired { "0" } else { "1" }, "id": "aa:bb:cc:dd:ee:ff" }
    })
}

fn form(rt: &mut Runtime, seed: Value) -> (String, Vec<junod::driver::host::Field>) {
    let session = rt.setup_start_with("ecobee.hap.thermostat", seed).unwrap();
    match session.step {
        SetupStep::Form { body, fields, .. } => (body, fields),
        other => panic!("expected a Form, got {other:?}"),
    }
}

fn default_of(fields: &[junod::driver::host::Field], name: &str) -> Option<Value> {
    fields.iter().find(|f| f.name == name)?.default.clone()
}

#[test]
fn another_vendors_homekit_accessory_is_not_offered_as_the_thermostat() {
    // The real failure this was found by: a Caséta Smart Bridge answers `_hap._tcp` too, and
    // was being pre-filled as the address to pair an ecobee driver against.
    let Some(mut rt) = rt_with_hap_driver() else { return };
    let seed = json!({ "mdns_candidates": [
        announced("Smart Bridge 2", "10.0.0.102", 4548, "Smart Bridge 2", false)
    ]});

    let (body, fields) = form(&mut rt, seed);
    assert_eq!(
        default_of(&fields, "Address"),
        None,
        "a Lutron bridge must not be the default address for an ecobee"
    );
    assert!(
        body.contains("did not identify"),
        "the wizard should say what it found is unrecognised: {body}"
    );
}

#[test]
fn the_ecobee_is_picked_out_from_everything_else_answering() {
    let Some(mut rt) = rt_with_hap_driver() else { return };
    let seed = json!({ "mdns_candidates": [
        announced("Smart Bridge 2", "10.0.0.102", 4548, "Smart Bridge 2", false),
        announced("ecobee", "10.0.0.77", 51826, "ecobee3 lite", false),
        announced("Shapes", "10.0.0.55", 5100, "NL42", false),
    ]});

    let (body, fields) = form(&mut rt, seed);
    assert_eq!(default_of(&fields, "Address"), Some(json!("10.0.0.77")));
    assert_eq!(default_of(&fields, "Port"), Some(json!(51826)));
    assert!(body.contains("ecobee"), "{body}");
    assert!(!body.contains("10.0.0.102"), "the Lutron bridge is not offered: {body}");
}

#[test]
fn a_newer_model_code_is_still_recognised_as_an_ecobee() {
    // Ecobee's newer thermostats announce a part number rather than a friendly name. A
    // hardcoded list of model names would quietly stop finding them.
    let Some(mut rt) = rt_with_hap_driver() else { return };
    let seed = json!({ "mdns_candidates": [
        announced("ecobee Smart", "10.0.0.90", 51827, "EB-STATE5-01", false)
    ]});

    let (_, fields) = form(&mut rt, seed);
    assert_eq!(default_of(&fields, "Address"), Some(json!("10.0.0.90")));
}

#[test]
fn the_model_string_a_real_thermostat_actually_announces_is_recognised() {
    // Taken off the wire, not off a product page: a Smart Thermostat advertising over
    // `_hap._tcp` reports `md=ECB701`. Matching the marketing name (`ecobee…`) or the part
    // number on the box (`EB-STATE…`) misses it, and the wizard then refuses to pre-fill the
    // one device the installer is standing in front of.
    let Some(mut rt) = rt_with_hap_driver() else { return };
    let seed = json!({ "mdns_candidates": [
        announced("My ecobee", "10.0.0.69", 38399, "ECB701", false)
    ]});

    let (body, fields) = form(&mut rt, seed);
    assert_eq!(default_of(&fields, "Address"), Some(json!("10.0.0.69")));
    assert_eq!(default_of(&fields, "Port"), Some(json!(38399)));
    assert!(
        !body.contains("did not identify"),
        "a real ecobee must not be reported as unrecognised: {body}"
    );
}

#[test]
fn a_thermostat_already_in_apple_home_says_so_before_the_code_is_typed() {
    // HomeKit allows one controller. Finding this out after typing the code, from a raw
    // pairing error, is a bad afternoon.
    let Some(mut rt) = rt_with_hap_driver() else { return };
    let seed = json!({ "mdns_candidates": [
        announced("ecobee", "10.0.0.77", 51826, "ecobee3 lite", true)
    ]});

    let (body, _) = form(&mut rt, seed);
    assert!(
        body.contains("already paired") && body.contains("Apple Home"),
        "{body}"
    );
}

#[test]
fn with_nothing_on_the_network_it_still_asks_rather_than_giving_up() {
    let Some(mut rt) = rt_with_hap_driver() else { return };
    let (body, fields) = form(&mut rt, Value::Null);

    assert_eq!(default_of(&fields, "Address"), None);
    assert!(fields.iter().any(|f| f.name == "Setup code" && f.required));
    assert!(body.contains("Settings › HomeKit"), "{body}");
}

#[test]
fn a_room_sensor_cannot_be_set_up_on_its_own() {
    let Some(mut rt) = rt_with_hap_driver() else { return };
    let session = rt.setup_start_with("ecobee.hap.sensor", Value::Null).unwrap();
    match session.step {
        SetupStep::Done { devices } => assert!(devices.is_empty()),
        other => panic!("a sensor is found by browsing its thermostat, got {other:?}"),
    }
}
