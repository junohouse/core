//! A pane a driver described, resolved against a real device.
//!
//! The point of the whole declarative path is that a driver author writes no code and sees no
//! screen fail — so what they cannot check for themselves has to be checked here: that the three
//! sources read what they say they read, and that a path resolving to nothing is a dash rather
//! than an error, because a battery sensor that has not woken is not a fault.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::manifest::Manifest;
use junod::driver::{Args, DriverModule, HostCall, Instance};
use junod::runtime::Runtime;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;

/// Enough of a driver to be loaded. The pane resolver never calls it.
struct Thing;
impl DriverModule for Thing {
    fn on_command(&self, _: &mut Instance, _: u32, _: &str, _: &Args) -> Vec<HostCall> {
        Vec::new()
    }
}

const MANIFEST: &str = r#"
[driver]
id = "test.panes"
name = "Panes"
manufacturer = "Test"
version = "1.0.0"
runtime = "declarative"

[[proxy]]
id = 1
type = "switch"
primary = true

[[property]]
name = "Controller address"
type = "string"

[[action]]
name = "heal"
label = "Heal"

# Declared, and not for this device. The pane names it anyway, which is the case worth checking:
# a manifest can be honest and a device still not offer the button.
[[action]]
name = "forget_node"
on = "node"
label = "Forget"

[[tab]]
id = "status"
title = "Status"

[[tab.block]]
kind = "stats"
title = "Right now"
[[tab.block.field]]
from = "state.on"
label = "Powered"
format = "bool"
[[tab.block.field]]
from = "property.Controller address"
label = "Address"
[[tab.block.field]]
from = "state.nothing_here"
label = "Missing"

[[tab.block]]
kind = "actions"
action = ["heal", "forget_node"]

[[tab.block]]
kind = "text"
body = "What the button does."
"#;

fn house() -> (Runtime, u32) {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    let manifest = Manifest::parse(MANIFEST).expect("parses");
    rt.load_driver(manifest, Arc::new(Thing)).expect("loads");
    let device = rt.add_device("test.panes", "Thing").expect("adds");
    rt.set_property(device, "Controller address", Value::from("10.0.0.9"));
    (rt, device)
}

fn block(pane: &Value, kind: &str) -> Value {
    pane["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["kind"] == kind)
        .cloned()
        .unwrap_or(Value::Null)
}

#[test]
fn the_three_sources_read_what_they_say_they_read() {
    let (mut rt, device) = house();
    let binding = rt.project.bindings_of(device).next().unwrap().id;
    let mut state: BTreeMap<_, Args> = BTreeMap::new();
    state.insert(binding, [("on".to_string(), Value::Bool(true))].into_iter().collect());
    rt.set_state(state);

    let pane = rt.pane_for(device, "status").expect("the device offers it");
    assert_eq!(pane["title"], "Status");

    let fields = block(&pane, "stats")["fields"].clone();
    assert_eq!(fields[0]["label"], "Powered");
    assert_eq!(fields[0]["value"], json!(true), "state came off the binding");
    assert_eq!(fields[1]["value"], json!("10.0.0.9"), "property came off the device");
    // A path that resolves to nothing is a dash on the screen, not a red box: a device that has
    // not reported and a device with nothing to report look the same from here, and neither is
    // worth interrupting somebody over. The path that could *never* resolve is refused at
    // install instead — see driver-sdk's `panes` tests.
    assert_eq!(fields[2]["value"], Value::Null);
}

#[test]
fn a_button_the_device_cannot_offer_is_not_drawn() {
    // `pane_for` resolves against this device, not the driver's whole list, so a pane can never
    // draw a button that `Runtime::action` would then refuse. The manifest names two, honestly;
    // one of them belongs to nodes, and this device is not one.
    let (rt, device) = house();
    let actions = block(&rt.pane_for(device, "status").unwrap(), "actions");
    let names: Vec<&str> = actions["actions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["heal"]);
}

#[test]
fn the_words_come_through_as_written() {
    let (rt, device) = house();
    assert_eq!(block(&rt.pane_for(device, "status").unwrap(), "text")["body"],
               "What the button does.");
}

#[test]
fn a_pane_this_device_does_not_have_is_not_invented() {
    let (rt, device) = house();
    assert!(rt.pane_for(device, "networks").is_none());
}
