//! A property a manifest grows after a device was adopted.
//!
//! `Project::install` seeds a manifest's defaults onto a device at the moment it is added, so a
//! property added afterwards lands on new devices and on no existing one — for ever, because
//! nothing goes back and writes it.
//!
//! That is not a small gap. `Poll interval` is how a driver asks core to re-run `on_bind`, which
//! is the only way a television that pushes nothing is ever asked where it stands again. Adding
//! it to a manifest changed nothing for any set already in a house: they were read once at
//! start-up and then believed for ever, so a television turned on with its own remote stayed
//! "off" in every screen while somebody stood in front of it.

mod common;

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::manifest::Manifest;
use junod::runtime::Runtime;
use std::sync::Arc;

/// The driver as it shipped when the television was added.
const BEFORE: &str = r#"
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

[[property]]
name = "Address"
type = "string"
required = true
"#;

/// The same driver after it learned to be polled.
const AFTER: &str = r#"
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

[[property]]
name = "Address"
type = "string"
required = true

[[property]]
name = "Poll interval"
type = "ranged_int"
min = 5
max = 900
default = 10
unit = "s"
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

#[test]
fn a_default_added_after_adoption_still_applies() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    rt.load_driver(Manifest::parse(BEFORE).expect("parses"), Arc::new(Nothing))
        .expect("loads");
    let set = rt.add_device("test.set", "Television").expect("adds");
    rt.set_property(set, "Address", serde_json::json!("10.0.0.5"));

    // Adopted before the property existed, so nothing about the device stores it — and nothing
    // ever will, which is the point: this is read, not backfilled.
    assert!(
        !rt.project
            .resolved_properties(set)
            .contains_key("Poll interval"),
        "the saved house is not rewritten behind anybody's back",
    );

    // The driver is updated, the way a package update does it.
    rt.load_driver(Manifest::parse(AFTER).expect("parses"), Arc::new(Nothing))
        .expect("reloads");

    assert_eq!(
        rt.resolved_properties(set)
            .get("Poll interval")
            .and_then(serde_json::Value::as_u64),
        Some(10),
        "a default is what a manifest means, not a value a device has to hold",
    );

    // And what was actually set still wins over any default underneath it.
    assert_eq!(
        rt.resolved_properties(set)
            .get("Address")
            .and_then(|v| v.as_str()),
        Some("10.0.0.5"),
    );
    rt.set_property(set, "Poll interval", serde_json::json!(60));
    assert_eq!(
        rt.resolved_properties(set)
            .get("Poll interval")
            .and_then(serde_json::Value::as_u64),
        Some(60),
        "somebody's own answer beats the manifest's",
    );
}
