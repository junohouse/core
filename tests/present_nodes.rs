//! A driver in this process that finds its own children.
//!
//! `adapter_runtime.rs` proves the same journey for a driver in its own process. This is the half
//! that did not exist until `HostCall::Present`: an alarm panel, a hub, anything holding one
//! connection on behalf of things nobody could name when the manifest was written.
//!
//! The three things worth proving, because each of them was impossible before and each fails
//! silently rather than loudly:
//!
//! - a driver can say what it found, and it becomes offers rather than devices;
//! - a command on an adopted node reaches the **parent**, with the node's id, so it goes out the
//!   one socket the parent owns;
//! - a kind the manifest did not allow is refused, which is the whole point of `[children]`.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::{Args, DriverModule, HostCall, Instance, Node};
use junod::runtime::Runtime;
use serde_json::{Value, json};
use std::sync::Arc;

const MANIFEST: &str = r#"
[driver]
id = "test.panel"
name = "Test Panel"
manufacturer = "Test"
version = "1.0.0"
runtime = "builtin"

[[proxy]]
id = 1
type = "bridge"
primary = true
name = "Panel"

# Sensors and partitions, and nothing else. A panel that offers a lock is a panel with a bug.
[children]
proxies = ["sensor", "security_partition"]

[[action]]
name = "identify"
label = "Identify"
description = "Ask a presented sensor to identify itself."
on = "sensor"
"#;

/// A panel with two zones, one partition, and — on purpose — a lock it is not allowed to have.
#[derive(Default)]
struct Panel;

fn zone(id: &str, name: &str) -> Node {
    Node {
        node: id.into(),
        name: name.into(),
        kind: "sensor".into(),
        capabilities: [
            ("kind".to_string(), json!("door")),
            ("is_boolean".to_string(), json!(true)),
        ]
        .into_iter()
        .collect(),
        room: "Hall".into(),
        ..Default::default()
    }
}

impl DriverModule for Panel {
    /// Binding the panel is when it would connect and ask. Here it just says what it "found".
    fn on_bind(&self, _inst: &mut Instance) -> Vec<HostCall> {
        vec![HostCall::Present {
            nodes: vec![
                zone("zone-1", "Front Door"),
                zone("zone-2", "Kitchen Window"),
                Node {
                    node: "partition-0".into(),
                    name: "Downstairs".into(),
                    kind: "security_partition".into(),
                    capabilities: [("has_away".to_string(), json!(true))]
                        .into_iter()
                        .collect(),
                    room: "Downstairs".into(),
                    ..Default::default()
                },
                // Not in [children]. A firmware that starts calling something a lock must not be
                // able to put a front door in somebody's project.
                Node {
                    node: "zwave-9".into(),
                    name: "Back Door Lock".into(),
                    kind: "lock".into(),
                    ..Default::default()
                },
            ],
        }]
    }

    fn on_command(
        &self,
        _inst: &mut Instance,
        _proxy: u32,
        _cmd: &str,
        _args: &Args,
    ) -> Vec<HostCall> {
        vec![HostCall::warn("the panel itself takes no commands")]
    }

    /// The point of the whole exercise: one command, arriving at the parent, naming the node.
    fn on_node_command(
        &self,
        inst: &mut Instance,
        node: &str,
        kind: &str,
        cmd: &str,
        _args: &Args,
    ) -> Vec<HostCall> {
        // Recorded on the *parent's* scratch, which is how the test knows it was the parent's
        // instance and not the node's — the node's would be a different one and start empty.
        inst.scratch
            .insert("last".into(), json!(format!("{node}/{kind}/{cmd}")));
        vec![
            // What the panel would write on its one socket.
            HostCall::Tx {
                control: 0,
                data: format!("{cmd} {node}\n").into_bytes(),
            },
            // And the state it believes results, aimed at the node rather than at itself.
            HostCall::ForNode {
                node: node.to_string(),
                calls: vec![HostCall::Notify {
                    proxy: 1,
                    name: "status_changed".into(),
                    args: [("status".to_string(), json!("armed_away"))]
                        .into_iter()
                        .collect(),
                }],
            },
        ]
    }

    fn on_action(&self, inst: &mut Instance, action: &str, args: &Args) -> Vec<HostCall> {
        let node = args
            .get("node")
            .and_then(Value::as_str)
            .unwrap_or("missing");
        inst.scratch
            .insert("last_action".into(), json!(format!("{action}/{node}")));
        vec![HostCall::Tx {
            control: 0,
            data: format!("{action} {node}\n").into_bytes(),
        }]
    }
}

fn setup_from(manifest_src: &str) -> (Runtime, u32) {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    let manifest = junod::driver::manifest::Manifest::parse(manifest_src).expect("manifest parses");
    rt.load_driver_from(manifest, Arc::new(Panel), "test", None)
        .expect("loads");
    let room = rt.project.add_room("hall", "Hall");
    let panel = rt.add_device("test.panel", "Panel").expect("adds");
    for b in rt
        .project
        .bindings_of(panel)
        .map(|b| b.id)
        .collect::<Vec<_>>()
    {
        rt.project.assign(room, b);
    }
    rt.bind_device(panel).expect("binds");
    (rt, panel)
}

fn setup() -> (Runtime, u32) {
    setup_from(MANIFEST)
}

#[test]
fn a_driver_offers_what_it_found_and_only_what_it_may() {
    let (rt, _panel) = setup();

    let offered = rt.pending_nodes().get("test.panel").expect("offers");
    let kinds: Vec<&str> = offered.iter().map(|(_, n)| n.kind.as_str()).collect();
    assert_eq!(offered.len(), 3, "three allowed nodes, offered {kinds:?}");
    assert!(
        !kinds.contains(&"lock"),
        "a `lock` is not in [children] and must never be offered: {kinds:?}"
    );

    // Offered, not adopted. A driver listing something is not consent to add it.
    assert_eq!(
        rt.project.devices.len(),
        1,
        "offers must not become devices"
    );
}

#[test]
fn a_node_command_reaches_the_parent_and_its_reply_reaches_the_node() {
    let (mut rt, panel) = setup();

    let hall = rt.project.rooms[0].id;
    let partition = rt.pending_nodes()["test.panel"]
        .iter()
        .map(|(_, n)| n.clone())
        .find(|n| n.kind == "security_partition")
        .expect("a partition was offered");
    let device = rt
        .adopt_node("test.panel", panel, &partition, Some(hall))
        .expect("adopts");
    let binding = rt.project.bindings_of(device).next().unwrap().id;

    let events = rt
        .command(binding, "arm_away", &Args::new())
        .expect("commands");

    // The driver saw the parent's instance, and knew which node it was for.
    assert_eq!(
        rt.instance(panel).map(|i| i.scratch.get("last")).flatten(),
        Some(&json!("partition-0/security_partition/arm_away")),
        "the command should reach the parent, naming the node and its contract"
    );

    // The write went out on the panel's own transport, not the node's — the node has none.
    assert!(
        events
            .iter()
            .any(|e| matches!(e, junod::runtime::Event::Tx { device, .. } if *device == panel)),
        "bytes for a node must leave by the parent's connection"
    );

    // And the state landed on the node's binding rather than the panel's.
    assert_eq!(
        rt.state_of(binding).and_then(|s| s.get("status")),
        Some(&Value::from("armed_away")),
        "ForNode should aim the notification at the node's own binding"
    );
    assert_eq!(
        rt.state_of(binding).and_then(|s| s.get("armed")),
        Some(&Value::Bool(true)),
        "and the contract's derived state should follow"
    );
}

#[test]
fn a_node_action_reaches_the_parent_and_names_the_node() {
    let (mut rt, panel) = setup();
    let hall = rt.project.rooms[0].id;
    let sensor = rt.pending_nodes()["test.panel"]
        .iter()
        .map(|(_, node)| node.clone())
        .find(|node| node.kind == "sensor")
        .expect("a sensor was offered");
    let device = rt
        .adopt_node("test.panel", panel, &sensor, Some(hall))
        .expect("adopts");

    let mut events = Vec::new();
    rt.action(device, "identify", &Args::new(), &mut events)
        .expect("runs action");

    assert_eq!(
        rt.instance(panel)
            .and_then(|instance| instance.scratch.get("last_action")),
        Some(&json!("identify/zone-1")),
        "the parent instance should receive the selected node id"
    );
    assert!(
        events.iter().any(
            |event| matches!(event, junod::runtime::Event::Tx { device, .. } if *device == panel)
        ),
        "action bytes must leave through the parent's transport"
    );
}

#[test]
fn auto_adoption_places_exact_room_matches_and_leaves_mismatches_unplaced() {
    let manifest = MANIFEST.replace(
        "[children]\nproxies = [\"sensor\", \"security_partition\"]",
        "[children]\nproxies = [\"sensor\", \"security_partition\"]\nauto_adopt = true",
    );
    let (rt, panel) = setup_from(&manifest);

    assert!(
        rt.pending_nodes()
            .get("test.panel")
            .is_none_or(Vec::is_empty),
        "auto-adopted nodes must not remain offers"
    );
    assert_eq!(
        rt.project
            .devices
            .iter()
            .filter(|device| device.parent == Some(panel))
            .count(),
        3
    );
    let hall = rt
        .project
        .rooms
        .iter()
        .find(|room| room.title == "Hall")
        .unwrap();
    let matched_children = rt
        .project
        .devices
        .iter()
        .filter(|device| device.parent == Some(panel) && device.name != "Downstairs")
        .filter(|device| {
            rt.project
                .bindings_of(device.id)
                .all(|binding| hall.bindings.contains(&binding.id))
        })
        .count();
    assert_eq!(
        matched_children, 2,
        "the two nodes whose room exactly matches Hall should be filed there"
    );

    let partition = rt
        .project
        .devices
        .iter()
        .find(|device| device.name == "Downstairs")
        .expect("the mismatched node is still adopted as a device");
    let partition_binding = rt.project.bindings_of(partition.id).next().unwrap().id;
    assert!(
        rt.project.room_of(partition_binding).is_none(),
        "a mismatched room name should leave the device ready for the installer to place"
    );
    assert!(
        !rt.project
            .rooms
            .iter()
            .any(|room| room.title == "Downstairs"),
        "auto-adoption must not manufacture a room from a foreign system's unmatched name"
    );
}
