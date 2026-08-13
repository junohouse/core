//! One held-open connection, many devices listening.
//!
//! A Caséta dimmer holds its own line and hears its own zone. A Hue bridge publishes every bulb
//! in the house on a single event stream and expects one subscriber, so the bridge owns the
//! connection and its children read the same frames — each keeping only what names it.
//!
//! What this pins is the rule that makes that safe: a frame goes to the bridge *and* to
//! everything behind it, and a device reports only for itself. A bulb whose id is not in the
//! frame must not move, or one light changing at a wall switch would change all of them.

use driver_sdk::LocalId;
use driver_sdk::host::{Args, DriverModule, HostCall, Instance};
use driver_sdk::proxy::ProxyRegistry;
use junod::runtime::Runtime;
use serde_json::{Value, json};

/// A light that listens to a shared stream and answers only to its own name.
///
/// Stands in for a Hue bulb reading the bridge's event stream: same shape, without a bridge.
struct Listener;

const LISTENER: &str = r#"
[driver]
id = "test.listener.light"
name = "Listening Light (test)"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "light"
primary = true
capabilities = { dimmer = true }

[[property]]
name = "Light id"
type = "string"
"#;

impl DriverModule for Listener {
    fn on_command(
        &self,
        _inst: &mut Instance,
        _proxy: LocalId,
        _cmd: &str,
        _args: &Args,
    ) -> Vec<HostCall> {
        Vec::new()
    }

    /// `id=<light id> level=<n>`, one per line — the shape of an event frame, without the JSON.
    fn on_event(
        &self,
        inst: &mut Instance,
        _control: LocalId,
        note: &str,
        args: &Args,
    ) -> Vec<HostCall> {
        if note != "rx" {
            return Vec::new();
        }
        let Some(text) = args.get("data").and_then(Value::as_str) else {
            return Vec::new();
        };
        let Some(mine) = inst.property("Light id").as_str().map(str::to_string) else {
            return Vec::new();
        };

        let mut out = Vec::new();
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let mut id = None;
            let mut level = None;
            for field in line.split_whitespace() {
                if let Some(v) = field.strip_prefix("id=") {
                    id = Some(v.to_string());
                }
                if let Some(v) = field.strip_prefix("level=") {
                    level = v.parse::<u64>().ok();
                }
            }
            // The whole rule in one line: what does not name me is not mine to report.
            if id.as_deref() != Some(mine.as_str()) {
                continue;
            }
            let Some(level) = level else { continue };
            let mut a = Args::new();
            a.insert("level".into(), json!(level));
            out.push(HostCall::notify(1, "level_changed", a));
        }
        out
    }
}

/// A bridge that owns the connection and reports nothing itself.
struct Hub;

const HUB: &str = r#"
[driver]
id = "test.listener.hub"
name = "Listening Hub (test)"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "bridge"
primary = true
capabilities = { child_driver = "test.listener.light" }

[[property]]
name = "Bridge address"
type = "string"
"#;

impl DriverModule for Hub {
    fn on_command(
        &self,
        _inst: &mut Instance,
        _proxy: LocalId,
        _cmd: &str,
        _args: &Args,
    ) -> Vec<HostCall> {
        Vec::new()
    }
}

fn load(rt: &mut Runtime, manifest: &str, module: std::sync::Arc<dyn DriverModule>) {
    let m = junod::driver::manifest::Manifest::parse(manifest).expect("parses");
    rt.load_driver(m, module).expect("loads");
}

/// A frame arriving on the bridge's connection, delivered the way the transport does it: to the
/// bridge and to everything behind it.
fn push(rt: &mut Runtime, bridge: u32, text: &str) {
    let mut args = Args::new();
    args.insert("data".into(), json!(text));
    let targets: Vec<u32> = std::iter::once(bridge)
        .chain(rt.project.children_of(bridge).map(|c| c.id))
        .collect();
    for target in targets {
        let _ = rt.deliver_and_fire(target, "rx", &args);
    }
}

fn level(rt: &Runtime, device: u32) -> Value {
    let binding = rt
        .project
        .bindings_of(device)
        .find(|b| b.proxy_type == "light")
        .expect("a light binding")
        .id;
    rt.state_of(binding)
        .and_then(|s| s.get("level").cloned())
        .unwrap_or(json!(null))
}

#[test]
fn one_stream_reaches_every_device_behind_the_bridge() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    load(&mut rt, HUB, std::sync::Arc::new(Hub));
    load(&mut rt, LISTENER, std::sync::Arc::new(Listener));

    let hub = rt.add_device("test.listener.hub", "Bridge").expect("adds");
    let one = rt
        .add_device("test.listener.light", "Landing")
        .expect("adds");
    let two = rt.add_device("test.listener.light", "Porch").expect("adds");
    for (device, id) in [(one, "L1"), (two, "L2")] {
        rt.project
            .devices
            .iter_mut()
            .find(|d| d.id == device)
            .expect("just added")
            .parent = Some(hub);
        rt.set_property(device, "Light id", json!(id));
    }

    // One frame, arriving on the bridge's connection, naming only the landing light.
    push(&mut rt, hub, "id=L1 level=42\n");

    assert_eq!(
        level(&rt, one),
        json!(42),
        "the light the frame named moved"
    );
    assert_eq!(
        level(&rt, two),
        json!(null),
        "the one it did not name did not"
    );

    // And the other, to show it is the id doing the work rather than the order.
    push(&mut rt, hub, "id=L2 level=7\n");
    assert_eq!(level(&rt, two), json!(7));
    assert_eq!(
        level(&rt, one),
        json!(42),
        "unchanged by someone else's frame"
    );
}

/// Several changes in one frame — a scene recalled on the bridge is one push, not four.
#[test]
fn a_frame_carrying_several_changes_updates_each_of_them() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    load(&mut rt, HUB, std::sync::Arc::new(Hub));
    load(&mut rt, LISTENER, std::sync::Arc::new(Listener));

    let hub = rt.add_device("test.listener.hub", "Bridge").expect("adds");
    let one = rt
        .add_device("test.listener.light", "Landing")
        .expect("adds");
    let two = rt.add_device("test.listener.light", "Porch").expect("adds");
    for (device, id) in [(one, "L1"), (two, "L2")] {
        rt.project
            .devices
            .iter_mut()
            .find(|d| d.id == device)
            .expect("just added")
            .parent = Some(hub);
        rt.set_property(device, "Light id", json!(id));
    }

    push(&mut rt, hub, "id=L1 level=10\nid=L2 level=90\n");

    assert_eq!(level(&rt, one), json!(10));
    assert_eq!(level(&rt, two), json!(90));
}

/// A hub's answer is about everything behind it.
///
/// The alternative is what this replaced: twenty-four bulbs each asking the bridge for their own
/// state at every start, simultaneously, which a real Hue bridge answers with 429. One
/// collection read, handed to the children, and each finds its own line.
#[test]
fn a_bridges_answer_reaches_the_devices_it_asked_for() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    load(&mut rt, HUB, std::sync::Arc::new(Hub));
    load(&mut rt, LISTENER, std::sync::Arc::new(Listener));

    let hub = rt.add_device("test.listener.hub", "Bridge").expect("adds");
    let one = rt
        .add_device("test.listener.light", "Landing")
        .expect("adds");
    let two = rt.add_device("test.listener.light", "Porch").expect("adds");
    for (device, id) in [(one, "L1"), (two, "L2")] {
        rt.project
            .devices
            .iter_mut()
            .find(|d| d.id == device)
            .expect("just added")
            .parent = Some(hub);
        rt.set_property(device, "Light id", json!(id));
    }

    // One answer, naming both — the shape of a collection read.
    push(&mut rt, hub, "id=L1 level=20\nid=L2 level=80\n");

    assert_eq!(level(&rt, one), json!(20));
    assert_eq!(level(&rt, two), json!(80));
}
