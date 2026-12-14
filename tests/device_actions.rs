//! Which actions a device has, as against which its driver declares.
//!
//! One adapter manifest covers a coordinator and every node behind it, so the driver's list is
//! true of almost none of its devices. Before this resolved per device, a battery sensor offered
//! "Allow devices to join" and the radio offered "Hold presence for" — the driver refused both
//! with a reason, so nothing broke, which is exactly why it survived: a list of buttons that
//! mostly do not work reads as a busy UI rather than a bug.
//!
//! Driven through a real adapter process, because two of the three narrowings depend on facts
//! only an adapter can state — what kind each node is, and which knobs that particular model has.
//! A test that built the project by hand would be asserting against its own fixtures.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::Args;
use junod::runtime::Runtime;
use serde_json::Value;

/// A coordinator with three nodes: a presence sensor with a hold, a PIR that spells the same knob
/// differently, and a door contact with no knobs at all. All three are `sensor`.
const FIXTURE: &str = r#"#!/usr/bin/env python3
import json, sys

def out(o):
    sys.stdout.write(json.dumps(o) + "\n")
    sys.stdout.flush()

out({"f": "hello", "protocol": 1, "name": "fixture", "version": "1.0.0"})

for line in sys.stdin:
    line = line.strip()
    if not line:
        continue
    frame = json.loads(line)
    if frame.get("f") == "shutdown":
        break
    if frame.get("f") == "open":
        out({"f": "present", "coord": frame["coord"], "nodes": [
            {"node": "presence", "name": "Hall Presence", "kind": "sensor",
             "settings": ["occupancy_timeout", "occupancy_sensitivity"]},
            {"node": "pir", "name": "Landing PIR", "kind": "sensor",
             "settings": ["motion_timeout"]},
            {"node": "contact", "name": "Back Door", "kind": "sensor"},
        ]})
    if frame.get("f") == "action":
        out({"f": "result", "token": frame.get("token"), "ok": True})
"#;

const MANIFEST: &str = r#"
[driver]
id = "test.scoped"
name = "Scoped"
manufacturer = "Test"
version = "1.0.0"
runtime = "adapter"

[adapter]
exec = "python3"
args = ["adapter.py"]

[[proxy]]
id = 1
type = "bridge"
primary = true
name = "Coordinator"

# A hub presents what its manifest allows and nothing else — see `ChildrenDecl`.
[children]
proxies = ["sensor"]

[[property]]
name = "Coordinator address"
type = "string"

# The radio's own, and never a node's.
[[action]]
name = "permit_join"
label = "Allow devices to join"
on = "own"

# Every node, whatever kind — and never the radio, which cannot be told to leave its own mesh.
[[action]]
name = "remove_node"
label = "Remove from mesh"
on = "node"

# Sensors, and only the ones with the knob. Two spellings of one setting, which is why the field
# is any-of: a device with either has a hold to set.
[[action]]
name = "set_presence_hold"
label = "Hold presence for"
on = "sensor"
needs_one_of = ["occupancy_timeout", "motion_timeout"]

[[action]]
name = "set_sensitivity"
label = "Sensitivity"
on = "sensor"
needs_one_of = ["occupancy_sensitivity"]

# No scope at all. The default is the driver's own device, which is what a driver with one
# device means — and it must not quietly become "every device".
[[action]]
name = "backup"
label = "Back up the network"
"#;

fn setup(dir: &std::path::Path) -> (Runtime, u32) {
    let src = dir.join("src");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::write(src.join("manifest.toml"), MANIFEST).unwrap();
    std::fs::write(src.join("adapter.py"), FIXTURE).unwrap();

    let built = junod::driver::Package::build(&src, &dir.join("out")).expect("packages");

    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    rt.set_plugin_dir(dir.join("plugins"));
    rt.install_package(&built, "test").expect("installs");

    let room = rt.project.add_room("hall", "Hall");
    let coord = rt.add_device("test.scoped", "Coordinator").expect("adds");
    rt.set_property(coord, "Coordinator address", Value::from("127.0.0.1:1"));
    for b in rt
        .project
        .bindings_of(coord)
        .map(|b| b.id)
        .collect::<Vec<_>>()
    {
        rt.project.assign(room, b);
    }
    (rt, coord)
}

fn settle(rt: &mut Runtime, mut done: impl FnMut(&Runtime) -> bool) -> bool {
    for _ in 0..100 {
        rt.tick_adapters();
        if done(rt) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    false
}

fn names(rt: &Runtime, device: u32) -> Vec<String> {
    rt.actions_for(device)
        .iter()
        .map(|a| a.name.clone())
        .collect()
}

#[test]
fn an_action_belongs_to_the_devices_it_applies_to() {
    let tmp = std::env::temp_dir().join(format!("juno-scoped-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let (mut rt, coord) = setup(&tmp);

    assert!(
        settle(&mut rt, |rt| rt
            .pending_nodes()
            .get("test.scoped")
            .is_some_and(|n| n.len() == 3)),
        "the adapter should have offered its three nodes"
    );

    let room = rt.project.rooms[0].id;
    let offers = rt.pending_nodes().get("test.scoped").cloned().unwrap();
    let mut adopted = std::collections::BTreeMap::new();
    for (c, node) in &offers {
        let id = rt
            .adopt_node("test.scoped", *c, node, Some(room))
            .expect("adopts");
        adopted.insert(node.node.clone(), id);
    }

    // The radio. Its own actions, and nothing that belongs to a node — it cannot be removed
    // from its own mesh, and it has no presence to hold.
    let radio = names(&rt, coord);
    assert!(radio.contains(&"permit_join".to_string()));
    assert!(radio.contains(&"backup".to_string()), "no scope means own");
    assert!(!radio.contains(&"remove_node".to_string()));
    assert!(!radio.contains(&"set_presence_hold".to_string()));

    // A presence sensor: both knobs, because it reported both settings.
    let presence = names(&rt, adopted["presence"]);
    assert!(presence.contains(&"set_presence_hold".to_string()));
    assert!(presence.contains(&"set_sensitivity".to_string()));
    assert!(
        presence.contains(&"remove_node".to_string()),
        "it is a node"
    );
    assert!(
        !presence.contains(&"permit_join".to_string()),
        "opening the mesh is the radio's, not a sensor's"
    );
    assert!(
        !presence.contains(&"backup".to_string()),
        "no scope means own"
    );

    // A PIR spells the hold differently and still gets it — the list is alternatives. It has no
    // sensitivity, so it is not offered one.
    let pir = names(&rt, adopted["pir"]);
    assert!(
        pir.contains(&"set_presence_hold".to_string()),
        "motion_timeout is the same knob under another name"
    );
    assert!(!pir.contains(&"set_sensitivity".to_string()));

    // A door contact is a `sensor` too, and has neither knob. This is the case the proxy type
    // alone cannot decide, and the whole reason the adapter reports settings per node.
    let contact = names(&rt, adopted["contact"]);
    assert!(contact.contains(&"remove_node".to_string()));
    assert!(!contact.contains(&"set_presence_hold".to_string()));
    assert!(!contact.contains(&"set_sensitivity".to_string()));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn dispatch_refuses_an_action_the_device_does_not_have() {
    // Refused at the boundary rather than left to the UI. The configurator is not the only
    // caller — the assistant and a shell both reach the same entry point — and a driver asked
    // to do something it was never written to be asked is a fault report from the wrong layer.
    let tmp = std::env::temp_dir().join(format!("juno-scoped-d-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let (mut rt, coord) = setup(&tmp);

    assert!(settle(&mut rt, |rt| rt
        .pending_nodes()
        .get("test.scoped")
        .is_some_and(|n| n.len() == 3)));

    let room = rt.project.rooms[0].id;
    let offers = rt.pending_nodes().get("test.scoped").cloned().unwrap();
    let contact = offers.iter().find(|(_, n)| n.node == "contact").unwrap();
    let device = rt
        .adopt_node("test.scoped", contact.0, &contact.1, Some(room))
        .expect("adopts");

    let mut events = Vec::new();
    let err = rt
        .action(device, "permit_join", &Args::new(), &mut events)
        .expect_err("a sensor cannot open the mesh");
    assert!(
        err.to_string().contains("permit_join"),
        "the refusal should name what was refused, got {err}"
    );

    // And the one it does have still works, so the guard is a filter and not a wall.
    rt.action(coord, "permit_join", &Args::new(), &mut events)
        .expect("the radio can");

    let _ = std::fs::remove_dir_all(&tmp);
}
