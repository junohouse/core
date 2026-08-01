//! Proxy contracts: static validation, capability resolution, and the two gates every
//! command and notification crosses.

use junod::proxy::{CallError, Proxy, ProxyRegistry};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const LIGHT: &str = r#"
name = "light"
version = 1
title = "Light"

[capabilities]
dimmer = { type = "bool", default = false }
supports_color = { type = "bool", default = false }
cct_min = { type = "u32", default = 2700 }

[commands.on]

[commands.set_level]
requires = "dimmer"
params.level = { type = "u8", min = 0, max = 100 }
params.ramp_ms = { type = "u32", optional = true }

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
    let dim = p.resolve(&args(&[("dimmer", json!(true))])).unwrap();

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
            &args(&[("level", json!(5)), ("colour", json!("red"))])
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
    let colour = p
        .resolve(&args(&[("supports_color", json!(true))]))
        .unwrap();

    // A driver that did not declare colour must not emit colour.
    assert!(matches!(
        p.validate_notification(&plain, "color_changed", &args(&[("hue", json!(30.0))])),
        Err(CallError::Unsupported { .. })
    ));
    p.validate_notification(&colour, "color_changed", &args(&[("hue", json!(30.0))]))
        .expect("declared, so allowed");
    assert!(matches!(
        p.validate_notification(&colour, "color_changed", &BTreeMap::new()),
        Err(CallError::MissingParam(_))
    ));
}

#[test]
fn contract_errors_are_caught_statically() {
    let bad = Proxy::parse(
        r#"
name = "bad"
version = 1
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
