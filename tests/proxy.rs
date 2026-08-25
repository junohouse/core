//! Proxy contracts: static validation, capability resolution, and the two gates every
//! command and notification crosses.

use driver_sdk::proxy::{CallError, Proxy, ProxyRegistry};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const LIGHT: &str = r#"
name = "light"
title = "Light"

[capabilities]
dimmer = { type = "bool", default = false }
supports_color = { type = "bool", default = false }
supports_ramp = { type = "bool", default = false }
cct_min = { type = "u32", default = 2700 }

[commands.on]

[commands.set_level]
requires = "dimmer"
params.level = { type = "u8", min = 0, max = 100 }
params.ramp_ms = { type = "u32", optional = true, requires = "supports_ramp" }

[commands.set_mode]
params.mode = { type = "string", values = ["fade", "snap"] }

[notifications.color_changed]
requires = "supports_color"
params.hue = { type = "f32" }
"#;

fn light() -> Proxy {
    let p = Proxy::parse(LIGHT).expect("parses");
    assert!(p.validate().is_empty(), "{:?}", p.validate());
    p
}

fn args(pairs: &[(&str, Value)]) -> BTreeMap<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect()
}

#[test]
fn capability_gating_hides_commands_and_notifications() {
    let p = light();

    let plain = p.resolve(&BTreeMap::new()).unwrap();
    assert_eq!(plain.commands, ["on", "set_mode"]);
    assert!(plain.notifications.is_empty());
    assert_eq!(
        plain.cap("cct_min"),
        &json!(2700),
        "defaults survive resolution"
    );

    let fancy = p
        .resolve(&args(&[
            ("dimmer", json!(true)),
            ("supports_color", json!(true)),
        ]))
        .unwrap();
    assert_eq!(fancy.commands, ["on", "set_level", "set_mode"]);
    assert_eq!(fancy.notifications, ["color_changed"]);
}

#[test]
fn bad_capability_declarations_are_rejected() {
    let p = light();
    assert!(
        p.resolve(&args(&[("dimner", json!(true))])).is_err(),
        "typo"
    );
    assert!(
        p.resolve(&args(&[("dimmer", json!("yes"))])).is_err(),
        "wrong type"
    );
}

#[test]
fn unsupported_command_is_absent_not_erroring() {
    let p = light();
    let plain = p.resolve(&BTreeMap::new()).unwrap();
    assert_eq!(
        p.validate_call(&plain, "set_level", &args(&[("level", json!(50))])),
        Err(CallError::Unsupported {
            command: "set_level".into(),
            requires: "dimmer".into()
        })
    );
    assert_eq!(
        p.validate_call(&plain, "nope", &BTreeMap::new()),
        Err(CallError::NoSuchCommand("nope".into()))
    );
}

#[test]
fn params_are_checked_against_the_contract() {
    let p = light();
    let dim = p
        .resolve(&args(&[
            ("dimmer", json!(true)),
            ("supports_ramp", json!(true)),
        ]))
        .unwrap();

    p.validate_call(&dim, "set_level", &args(&[("level", json!(50))]))
        .expect("in range, optional param omitted");
    p.validate_call(
        &dim,
        "set_level",
        &args(&[("level", json!(0)), ("ramp_ms", json!(2000))]),
    )
    .expect("optional param supplied");

    assert!(matches!(
        p.validate_call(&dim, "set_level", &args(&[("level", json!(101))])),
        Err(CallError::OutOfRange { .. })
    ));
    assert!(
        matches!(
            p.validate_call(&dim, "set_level", &args(&[("level", json!(-1))])),
            Err(CallError::BadType { .. })
        ),
        "u8 rejects negatives before the range check"
    );
    assert!(matches!(
        p.validate_call(&dim, "set_level", &args(&[("level", json!("half"))])),
        Err(CallError::BadType { .. })
    ));
    assert!(matches!(
        p.validate_call(&dim, "set_level", &BTreeMap::new()),
        Err(CallError::MissingParam(_))
    ));
    assert!(matches!(
        p.validate_call(
            &dim,
            "set_level",
            &args(&[("level", json!(5)), ("color", json!("red"))])
        ),
        Err(CallError::UnknownParam(_))
    ));
    assert!(matches!(
        p.validate_call(&dim, "set_mode", &args(&[("mode", json!("wobble"))])),
        Err(CallError::NotAllowed { .. })
    ));
}

#[test]
fn notifications_are_gated_the_same_way_as_commands() {
    let p = light();
    let plain = p.resolve(&BTreeMap::new()).unwrap();
    let color = p
        .resolve(&args(&[("supports_color", json!(true))]))
        .unwrap();

    // A driver that did not declare color must not emit color.
    assert!(matches!(
        p.validate_notification(&plain, "color_changed", &args(&[("hue", json!(30.0))])),
        Err(CallError::Unsupported { .. })
    ));
    p.validate_notification(&color, "color_changed", &args(&[("hue", json!(30.0))]))
        .expect("declared, so allowed");
    assert!(matches!(
        p.validate_notification(&color, "color_changed", &BTreeMap::new()),
        Err(CallError::MissingParam(_))
    ));
}

#[test]
fn contract_errors_are_caught_statically() {
    let bad = Proxy::parse(
        r#"
name = "bad"
title = "Bad"
[capabilities]
dimmer = { type = "bool", default = 7 }
count  = { type = "u32", default = 3 }
[commands.a]
requires = "nonexistent"
[commands.b]
requires = "count"
params.x = { type = "u8", min = 90, max = 10 }
[commands.c]
params.y = { type = "u8", values = ["a"] }
"#,
    )
    .unwrap();
    // bad default, unknown requires, non-bool requires, inverted range, values on a u8.
    let errs = bad.validate();
    assert_eq!(errs.len(), 5, "{errs:#?}");
}

#[test]
fn shipped_proxies_are_valid() {
    let reg = ProxyRegistry::bundled().expect("every shipped proxy must validate");
    assert!(reg.len() >= 12);
    // The connection proxies are what device drivers bind to; they must exist.
    for required in ["relay", "contact", "ir_out", "serial_port", "room"] {
        assert!(reg.get(required).is_some(), "missing proxy `{required}`");
    }
}

#[test]
fn every_shipped_proxy_resolves_with_no_declared_capabilities() {
    // A driver that declares nothing must still get a usable contract, never an error.
    let reg = ProxyRegistry::bundled().unwrap();
    for p in reg.iter() {
        let r = p
            .resolve(&BTreeMap::new())
            .unwrap_or_else(|e| panic!("{} failed to resolve bare: {e:?}", p.name));
        assert_eq!(r.proxy_type, p.name);
    }
}

/// Capability values as a driver declares them.
fn caps(pairs: &[(&str, Value)]) -> BTreeMap<String, Value> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_string(), v.clone()))
        .collect()
}

// ---------------------------------------------------------------------------------------
// A sensor that can be adjusted, without any other sensor noticing
// ---------------------------------------------------------------------------------------
//
// `sensor` gained two commands so that a presence sensor's hold is reachable — the setting that
// decides whether a lighting rule works or switches off on somebody sitting still. The whole point
// of putting them in the contract rather than in a vendor action is that they gate: the guarantee
// worth testing is that a device which did not ask for them cannot be sent them, and that a
// temperature probe is as read-only as it was before any of this.

#[test]
fn a_temperature_probe_is_still_read_only() {
    let registry = ProxyRegistry::bundled().unwrap();
    let sensor = registry.get("sensor").expect("a sensor contract");
    let probe = sensor
        .resolve(&caps(&[
            ("kind", json!("temperature")),
            ("unit", json!("°C")),
        ]))
        .expect("a plain probe resolves");

    assert!(
        probe.commands.is_empty(),
        "a probe grew a command: {:?}",
        probe.commands
    );
    assert!(!probe.supports("set_hold_seconds"));
    assert!(!probe.supports("set_sensitivity"));
    // And it cannot be sent one. `requires` means the command does not exist on this device, so
    // nothing downstream ever has to handle a refusal — the whole point of the mechanism.
    assert!(!probe.emits("hold_changed"));
}

#[test]
fn a_presence_sensor_that_asked_for_a_hold_gets_one() {
    let registry = ProxyRegistry::bundled().unwrap();
    let sensor = registry.get("sensor").unwrap();
    let presence = sensor
        .resolve(&caps(&[
            ("kind", json!("occupancy")),
            ("is_boolean", json!(true)),
            ("has_adjustable_hold", json!(true)),
            ("hold_min", json!(15)),
            ("hold_max", json!(3600)),
        ]))
        .expect("a presence sensor resolves");

    assert!(presence.supports("set_hold_seconds"));
    assert!(presence.emits("hold_changed"));
    // Sensitivity was not asked for, so it is not there. Two gates, not one.
    assert!(!presence.supports("set_sensitivity"));
}

#[test]
fn the_hold_range_is_the_devices_own_not_the_contracts() {
    // An SNZB-06P accepts 15..65535 and a PIR accepts 5..60. Advertising one range for both would
    // mean a UI offering a value the hardware silently clamps, which is the class of lie
    // `min_cap`/`max_cap` exists to prevent — the same mechanism a bulb's kelvin range uses.
    let registry = ProxyRegistry::bundled().unwrap();
    let sensor = registry.get("sensor").unwrap();
    let param = sensor
        .commands
        .get("set_hold_seconds")
        .expect("set_hold_seconds")
        .params
        .get("seconds")
        .expect("a seconds param");

    assert_eq!(param.min_cap.as_deref(), Some("hold_min"));
    assert_eq!(param.max_cap.as_deref(), Some("hold_max"));

    let mmwave = caps(&[("hold_min", json!(15)), ("hold_max", json!(65535))]);
    assert_eq!(param.range(&mmwave), (Some(15.0), Some(65535.0)));

    let pir = caps(&[("hold_min", json!(5)), ("hold_max", json!(60))]);
    assert_eq!(param.range(&pir), (Some(5.0), Some(60.0)));
}

#[test]
fn a_hold_the_device_manages_is_not_core_clearing_it() {
    // Two different mechanisms that would be easy to conflate, and conflating them fights the
    // device: `auto_clear_seconds` is core clearing a detection the device will never clear, and a
    // hold is the device's own timer. A sensor holding for 90s and reporting its own clear wants
    // both facts stated, and they do not mean the same thing.
    let registry = ProxyRegistry::bundled().unwrap();
    let sensor = registry.get("sensor").unwrap();
    let resolved = sensor
        .resolve(&caps(&[
            ("is_boolean", json!(true)),
            ("has_adjustable_hold", json!(true)),
            ("auto_clear_seconds", json!(0)),
        ]))
        .unwrap();

    assert_eq!(
        resolved.cap("auto_clear_seconds"),
        &json!(0),
        "the device reports its own clear"
    );
    assert_eq!(resolved.cap("has_adjustable_hold"), &json!(true));
    assert!(sensor.capabilities.contains_key("hold_min"));
    assert!(sensor.capabilities.contains_key("hold_max"));
}

#[test]
fn sensitivity_is_three_steps_because_the_scale_is_arbitrary() {
    // Vendor sensitivity scales are not comparable between devices, so offering a number would
    // imply a precision that does not exist.
    let registry = ProxyRegistry::bundled().unwrap();
    let sensor = registry.get("sensor").unwrap();
    let level = sensor.commands["set_sensitivity"]
        .params
        .get("level")
        .unwrap();
    assert_eq!(level.values, vec!["low", "medium", "high"]);
}

/// A parameter a device does not honour is not a parameter.
///
/// A Tapo dimmer takes `set_level` and keeps its fade time in the switch's own settings, so a
/// `ramp_ms` sent at it was accepted, dropped, and reported as success — and the pane drew a
/// box for it. Gated one level below the command, because the command itself is fine.
#[test]
fn a_parameter_the_device_does_not_honour_is_refused() {
    let p = light();
    let plain = p.resolve(&args(&[("dimmer", json!(true))])).unwrap();
    let ramps = p
        .resolve(&args(&[("dimmer", json!(true)), ("supports_ramp", json!(true))]))
        .unwrap();

    let with_ramp = args(&[("level", json!(50)), ("ramp_ms", json!(2000))]);
    p.validate_call(&plain, "set_level", &args(&[("level", json!(50))]))
        .expect("the command itself is untouched");
    assert!(
        matches!(
            p.validate_call(&plain, "set_level", &with_ramp),
            Err(CallError::UnknownParam(_))
        ),
        "no `supports_ramp`, no fade time"
    );
    p.validate_call(&ramps, "set_level", &with_ramp)
        .expect("declared, so accepted");
}

/// `requires` on a required parameter would leave a command nobody could call.
#[test]
fn gating_a_required_parameter_is_a_contract_error() {
    let p = Proxy::parse(
        r#"
name = "light"
title = "Light"
[capabilities]
supports_ramp = { type = "bool", default = false }
[commands.set_level]
params.level = { type = "u8", min = 0, max = 100, requires = "supports_ramp" }
"#,
    )
    .expect("parses");
    assert!(
        p.validate().iter().any(|e| e.contains("not optional")),
        "{:?}",
        p.validate()
    );
}
