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

/// A television whose manifest claims four HDMI ports, because manifests describe a product
/// line. This particular set has three and an unused jack.
const TELEVISION: &str = r#"
[driver]
id = "test.tv"
name = "Television"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "tv"
name = "TV"
capabilities = { has_discrete_input = true }

[[connection]]
id = 1001
proxy = 1
dir = "consumer"
class = "HDMI"
name = "HDMI 1"

[[connection]]
id = 1002
proxy = 1
dir = "consumer"
class = "HDMI"
name = "HDMI 2"

[[connection]]
id = 1010
proxy = 1
dir = "provider"
class = "DIGITAL_OPTICAL"
name = "Optical Out"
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
        .expect("a tunable bulb takes a color temperature");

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

/// A box is only offered the keys it has.
///
/// `hold` names the key to hold in a parameter rather than in eight command names, so without
/// per-value gating every device advertises every key. An Apple TV over IR has arrows and no
/// volume at all — the assistant would have been told it could ramp the volume, and the only
/// thing able to say otherwise was the driver, after the fact.
///
/// This is the same rule `set_cct` already follows for a warm-white bulb: never put a value in
/// front of the model that the hardware silently drops.
const IR_REMOTE: &str = r#"
[driver]
id = "test.ir.remote"
name = "IR Remote"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "media_player"
name = "Remote"
capabilities = { has_hold = true, has_dpad = true }
"#;

const NETWORK_BOX: &str = r#"
[driver]
id = "test.net.box"
name = "Network Box"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "media_player"
name = "Box"
capabilities = { has_hold = true, has_dpad = true, has_up_down_volume = true }
"#;

#[test]
fn the_keys_offered_for_a_hold_are_the_ones_the_device_has() {
    let mut rt = runtime(IR_REMOTE);
    let dev = rt.add_device("test.ir.remote", "Apple TV (IR)").unwrap();
    let media = rt.project.binding_of(dev, 1).unwrap();

    let what = ai::params(&rt, media, "hold")
        .into_iter()
        .find(|p| p.name == "what")
        .expect("hold takes a key");

    assert!(
        what.values.contains(&"up".to_string()),
        "arrows are what an IR remote has: {:?}",
        what.values
    );
    assert!(
        !what.values.contains(&"volume_up".to_string()),
        "a box with no volume must not be offered a volume ramp: {:?}",
        what.values
    );
    assert!(
        !what.values.contains(&"scan_forward".to_string()),
        "nor a scan key it has no command for: {:?}",
        what.values
    );

    // The signature the model actually reads has to agree with the list.
    let sig = ai::signature(&rt, media, "hold");
    assert!(!sig.contains("volume_up"), "{sig}");

    // The same contract on a box that does have volume offers it.
    let mut rt = runtime(NETWORK_BOX);
    let dev = rt.add_device("test.net.box", "Apple TV").unwrap();
    let media = rt.project.binding_of(dev, 1).unwrap();
    let what = ai::params(&rt, media, "hold")
        .into_iter()
        .find(|p| p.name == "what")
        .unwrap();
    assert!(what.values.contains(&"volume_up".to_string()));
    assert!(what.values.contains(&"up".to_string()));
}

#[test]
fn choosing_an_input_offers_the_ones_this_set_has_by_name() {
    // `set_input` takes a connection id, which is a number a project was wired against. Left
    // as a bare u32 the control is a box to type 1002 into — nobody knows that, and the set
    // three houses over numbers its ports differently. The choices are the inputs, named.
    let mut rt = runtime(TELEVISION);
    let dev = rt.add_device("test.tv", "Living Room TV").unwrap();
    let tv = rt.project.binding_of(dev, 1).unwrap();

    let connection = ai::params(&rt, tv, "set_input")
        .into_iter()
        .find(|p| p.name == "connection")
        .expect("set_input takes a connection");

    assert_eq!(
        connection.values,
        vec!["1001".to_string(), "1002".to_string()]
    );
    assert_eq!(
        connection.titles,
        vec!["HDMI 1".to_string(), "HDMI 2".to_string()],
        "an input the person picks by name, not by the id underneath it",
    );
    // Outputs are not inputs. Offering the optical out as somewhere to switch *to* would be
    // offering to route the room through a jack.
    assert!(!connection.values.contains(&"1010".to_string()));
}
