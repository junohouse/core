//! The HomeKit ecobee's pairing wizard, up to the point a real thermostat is needed.
//!
//! `_hap._tcp` is answered by *every* HomeKit accessory in the house, so what this is really
//! about is the driver not offering someone else's hardware. HomeKit pairing is exclusive and
//! a wrong one is undone with a factory reset, so "found something" is not good enough.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::host::SetupStep;
use junod::runtime::Runtime;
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

/// The screen a fresh flow lands on, for the given mDNS seed.
fn step(rt: &mut Runtime, seed: Value) -> SetupStep {
    rt.setup_start_with("ecobee.hap.thermostat", seed)
        .unwrap()
        .step
}

fn as_form(step: SetupStep) -> (String, Vec<junod::driver::host::Field>) {
    match step {
        SetupStep::Form { body, fields, .. } => (body, fields),
        other => panic!("expected a Form, got {other:?}"),
    }
}

fn as_instruct(step: SetupStep) -> (String, String) {
    match step {
        SetupStep::Instruct { title, body, .. } => (title, body),
        other => panic!("expected an Instruct, got {other:?}"),
    }
}

#[test]
fn the_only_thing_asked_for_is_the_setup_code() {
    // Address and port used to be fields. They are not answerable: a HomeKit accessory picks a
    // new port every pairing window, so anything typed is stale on submit, and a typed address
    // only ever lets someone pair the wrong accessory.
    let Some(mut rt) = rt_with_hap_driver() else {
        return;
    };
    let seed = json!({ "mdns_candidates": [
        announced("My ecobee", "10.0.0.69", 40937, "ECB701", false)
    ]});

    let (body, fields) = as_form(step(&mut rt, seed));
    assert_eq!(fields.len(), 1, "{fields:#?}");
    assert_eq!(fields[0].name, "Setup code");
    assert!(fields[0].required);
    assert_eq!(
        fields[0].kind, "password",
        "a setup code is a secret, not a label"
    );
    // The address is still shown, so the installer can see which thermostat is meant.
    assert!(body.contains("10.0.0.69"), "{body}");
}

#[test]
fn with_nothing_announcing_it_says_how_to_make_it_announce() {
    // The failure this replaced: a form asking for an address, which cannot help, when the
    // real problem is that the thermostat is not advertising at all.
    let Some(mut rt) = rt_with_hap_driver() else {
        return;
    };
    let (title, body) = as_instruct(step(&mut rt, Value::Null));
    assert!(title.to_lowercase().contains("pairing mode"), "{title}");
    assert!(body.contains("Settings › HomeKit"), "{body}");
}

#[test]
fn another_vendors_homekit_accessory_is_not_offered_as_the_thermostat() {
    // The real failure this was found by: a Caséta Smart Bridge answers `_hap._tcp` too, and
    // was being pre-filled as the thermostat to pair against.
    let Some(mut rt) = rt_with_hap_driver() else {
        return;
    };
    let seed = json!({ "mdns_candidates": [
        announced("Smart Bridge 2", "10.0.0.102", 4548, "Smart Bridge 2", false)
    ]});

    let (_, body) = as_instruct(step(&mut rt, seed));
    assert!(body.contains("not an ecobee"), "{body}");
    // Naming what did answer is useful; offering it as the thing to pair is not, and there is
    // no field here that could carry it through.
    assert!(body.contains("Smart Bridge 2"), "{body}");
}

#[test]
fn the_ecobee_is_picked_out_from_everything_else_answering() {
    let Some(mut rt) = rt_with_hap_driver() else {
        return;
    };
    let seed = json!({ "mdns_candidates": [
        announced("Smart Bridge 2", "10.0.0.102", 4548, "Smart Bridge 2", false),
        announced("ecobee", "10.0.0.77", 51826, "ecobee3 lite", false),
        announced("Shapes", "10.0.0.55", 5100, "NL42", false),
    ]});

    let (body, fields) = as_form(step(&mut rt, seed));
    assert_eq!(fields.len(), 1, "only the code is ever asked for");
    assert!(
        body.contains("10.0.0.77"),
        "the ecobee is the one targeted: {body}"
    );
    assert!(
        !body.contains("10.0.0.102"),
        "the Lutron bridge is not: {body}"
    );
    assert!(!body.contains("10.0.0.55"), "nor the Nanoleaf: {body}");
}

#[test]
fn a_newer_model_code_is_still_recognised_as_an_ecobee() {
    // Ecobee's newer thermostats announce a part number rather than a friendly name. A
    // hardcoded list of model names would quietly stop finding them.
    let Some(mut rt) = rt_with_hap_driver() else {
        return;
    };
    let seed = json!({ "mdns_candidates": [
        announced("ecobee Smart", "10.0.0.90", 51827, "EB-STATE5-01", false)
    ]});

    let (body, _) = as_form(step(&mut rt, seed));
    assert!(body.contains("10.0.0.90"), "{body}");
}

#[test]
fn the_model_string_a_real_thermostat_actually_announces_is_recognised() {
    // Taken off the wire, not off a product page: a Smart Thermostat advertising over
    // `_hap._tcp` reports `md=ECB701`. Matching the marketing name (`ecobee…`) or the part
    // number on the box (`EB-STATE…`) misses it, and the wizard then sends the installer off
    // to put a thermostat into a pairing mode it is already in.
    let Some(mut rt) = rt_with_hap_driver() else {
        return;
    };
    let seed = json!({ "mdns_candidates": [
        announced("My ecobee", "10.0.0.69", 38399, "ECB701", false)
    ]});

    let (body, fields) = as_form(step(&mut rt, seed));
    assert_eq!(fields.len(), 1);
    assert!(body.contains("10.0.0.69"), "{body}");
}

#[test]
fn a_thermostat_already_in_apple_home_says_so_before_the_code_is_typed() {
    // HomeKit allows one controller. Finding this out after typing the code, from a raw
    // pairing error, is a bad afternoon.
    let Some(mut rt) = rt_with_hap_driver() else {
        return;
    };
    let seed = json!({ "mdns_candidates": [
        announced("ecobee", "10.0.0.77", 51826, "ecobee3 lite", true)
    ]});

    let (title, body) = as_instruct(step(&mut rt, seed));
    assert!(title.to_lowercase().contains("already paired"), "{title}");
    assert!(
        body.contains("reset the pairing") || body.contains("remove"),
        "{body}"
    );
}

#[test]
fn a_room_sensor_cannot_be_set_up_on_its_own() {
    let Some(mut rt) = rt_with_hap_driver() else {
        return;
    };
    let session = rt
        .setup_start_with("ecobee.hap.sensor", Value::Null)
        .unwrap();
    match session.step {
        SetupStep::Done { devices, .. } => assert!(devices.is_empty()),
        other => panic!("a sensor is found by browsing its thermostat, got {other:?}"),
    }
}
