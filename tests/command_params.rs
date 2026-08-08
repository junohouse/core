//! What a command will actually accept, per device.
//!
//! The configurator builds its controls from this and the assistant builds its prompt from it,
//! so both are wrong in the same way when it drifts. A control that offers a range the bulb
//! silently clamps looks broken to the person using it; a channel list that ignores what the
//! box reported sends the model after something that is not installed.

use driver_sdk::proxy::ProxyRegistry;
use junod::api::ai;
use junod::driver::manifest::Manifest;
use junod::driver::{Args, DriverModule, HostCall, Instance};
use junod::runtime::Runtime;
use serde_json::json;
use std::sync::Arc;

/// Does nothing with commands, and reports whatever it is handed straight back as a
/// notification — which is how a real driver turns a device's answer into state.
struct Echo;
impl DriverModule for Echo {
    fn on_command(&self, _: &mut Instance, _: u32, _: &str, _: &Args) -> Vec<HostCall> {
        Vec::new()
    }

    fn on_event(&self, _: &mut Instance, _: u32, note: &str, args: &Args) -> Vec<HostCall> {
        vec![HostCall::notify(1, note, args.clone())]
    }
}

/// A bulb that is warm-white only — 2200K to 4000K, not the 1000-10000 the contract allows.
const WARM_BULB: &str = r#"
[driver]
id = "test.warm.bulb"
name = "Warm Bulb"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "light"
name = "Bulb"
capabilities = { dimmer = true, supports_cct = true, cct_min = 2200, cct_max = 4000 }
"#;

const STAT: &str = r#"
[driver]
id = "test.stat"
name = "Thermostat"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "thermostat"
name = "Thermostat"
capabilities = { has_heat = true, has_cool = true }
"#;

const PLAYER: &str = r#"
[driver]
id = "test.player"
name = "Player"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "media_player"
name = "Player"
capabilities = { has_apps = true }
"#;

/// A thermostat that says what its own display shows, the way the ecobee driver does.
struct Wall;
impl DriverModule for Wall {
    fn on_command(&self, _: &mut Instance, _: u32, _: &str, _: &Args) -> Vec<HostCall> {
        Vec::new()
    }

    fn on_event(&self, _: &mut Instance, _: u32, _: &str, args: &Args) -> Vec<HostCall> {
        vec![HostCall::SetState {
            proxy: 1,
            key: "display_unit".into(),
            value: args.get("unit").cloned().unwrap_or(json!("°F")),
        }]
    }
}

fn runtime(manifest: &str) -> Runtime {
    runtime_of(manifest, Arc::new(Echo))
}

fn runtime_of(manifest: &str, driver: Arc<dyn DriverModule>) -> Runtime {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    rt.load_driver(Manifest::parse(manifest).unwrap(), driver)
        .unwrap();
    rt
}

#[test]
fn a_parameter_is_narrowed_to_what_this_device_accepts() {
    let mut rt = runtime(WARM_BULB);
    let dev = rt.add_device("test.warm.bulb", "Reading Lamp").unwrap();
    let light = rt.project.binding_of(dev, 1).unwrap();

    let kelvin = ai::params(&rt, light, "set_cct")
        .into_iter()
        .find(|p| p.name == "kelvin")
        .expect("a tunable bulb takes a colour temperature");

    // The contract says 1000-10000. This bulb says otherwise, and the bulb wins.
    assert_eq!(
        kelvin.min,
        Some(2200.0),
        "took the contract's floor, not the bulb's"
    );
    assert_eq!(
        kelvin.max,
        Some(4000.0),
        "took the contract's ceiling, not the bulb's"
    );
    assert!(!kelvin.optional);
}

#[test]
fn the_rendered_signature_and_the_structured_params_cannot_disagree() {
    // They are one resolution rendered two ways. If that ever stops being true, the model and
    // the configurator start describing different hardware.
    let mut rt = runtime(WARM_BULB);
    let dev = rt.add_device("test.warm.bulb", "Reading Lamp").unwrap();
    let light = rt.project.binding_of(dev, 1).unwrap();

    assert!(
        ai::signature(&rt, light, "set_cct").contains("kelvin=2200-4000"),
        "{}",
        ai::signature(&rt, light, "set_cct")
    );

    // A command that takes nothing renders as a bare name and resolves to no parameters —
    // which is what tells the configurator to draw a plain button.
    assert_eq!(ai::signature(&rt, light, "on"), "on");
    assert!(ai::params(&rt, light, "on").is_empty());
}

#[test]
fn values_the_device_reported_beat_the_ones_in_the_contract() {
    // A Roku's channels are not knowable when `media_player` is written. Until the box has
    // been asked there is nothing to offer, and once it answers that answer is the truth.
    let mut rt = runtime(PLAYER);
    let dev = rt.add_device("test.player", "Roku").unwrap();
    let media = rt.project.binding_of(dev, 1).unwrap();

    let before = ai::params(&rt, media, "launch_app")
        .into_iter()
        .find(|p| p.name == "app")
        .expect("launch_app takes an app");
    assert!(
        before.values.is_empty(),
        "invented channels before asking the device"
    );

    rt.deliver(
        dev,
        "apps_changed",
        &[("apps".to_string(), json!(["Netflix", "iPlayer"]))]
            .into_iter()
            .collect(),
    )
    .unwrap();

    let after = ai::params(&rt, media, "launch_app")
        .into_iter()
        .find(|p| p.name == "app")
        .unwrap();
    assert_eq!(
        after.values,
        vec!["Netflix".to_string(), "iPlayer".to_string()]
    );
    assert!(ai::signature(&rt, media, "launch_app").contains("app=Netflix|iPlayer"));
}

#[test]
fn a_thermostat_is_written_in_the_unit_it_is_read_in() {
    // The room card says "72°F". If the command next to it still asks for Celsius, the
    // assistant sends 72 and the house tries to reach 161°F — so the unit the device
    // displays has to be the unit the tool surface offers, and the conversion happens here
    // rather than in an 8B model's head.
    let mut rt = runtime_of(STAT, Arc::new(Wall));
    let dev = rt.add_device("test.stat", "Hall Thermostat").unwrap();
    let stat = rt.project.binding_of(dev, 1).unwrap();

    let celsius = ai::params(&rt, stat, "set_heat_setpoint")
        .into_iter()
        .find(|p| p.name == "celsius");
    assert!(
        celsius.is_some(),
        "a thermostat that has not said otherwise speaks Celsius"
    );

    // The thermostat reports what is on its face.
    rt.deliver(
        dev,
        "read",
        &[("unit".to_string(), json!("°F"))].into_iter().collect(),
    )
    .unwrap();

    let f = ai::params(&rt, stat, "set_heat_setpoint")
        .into_iter()
        .find(|p| p.name == "fahrenheit")
        .expect("a thermostat showing °F must take °F");
    // 4–35°C, the contract's range, in the unit the wall shows.
    assert_eq!(
        (f.min.unwrap().round(), f.max.unwrap().round()),
        (39.0, 95.0)
    );
    assert!(ai::signature(&rt, stat, "set_heat_setpoint").contains("fahrenheit="));

    // …and it converts on the way down, because the wire is Celsius everywhere.
    let args: junod::driver::Args = [("fahrenheit".to_string(), json!(72))]
        .into_iter()
        .collect();
    let wire = ai::to_wire_units(&args);
    assert!(
        wire.get("fahrenheit").is_none(),
        "the driver would reject an unknown param"
    );
    assert!(
        (wire["celsius"].as_f64().unwrap() - 22.22).abs() < 0.01,
        "{wire:?}"
    );

    // A device already speaking Celsius is left exactly as it is.
    let plain: junod::driver::Args = [("celsius".to_string(), json!(21.5))].into_iter().collect();
    assert_eq!(ai::to_wire_units(&plain), plain);
}

#[test]
fn a_command_the_device_does_not_have_resolves_to_nothing() {
    // Rather than panicking, or claiming a parameter that has nowhere to go.
    let mut rt = runtime(PLAYER);
    let dev = rt.add_device("test.player", "Roku").unwrap();
    let media = rt.project.binding_of(dev, 1).unwrap();

    assert!(ai::params(&rt, media, "defenestrate").is_empty());
    assert_eq!(ai::signature(&rt, media, "defenestrate"), "defenestrate");
}
