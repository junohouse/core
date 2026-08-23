//! Stopping and starting the controller.
//!
//! The house keeps running while the controller is down, so a restart has to come back able to
//! drive everything it could drive before. The subtle half is devices behind a bridge: a Hue
//! bulb knows its own light id and nothing else, and the address and application key it needs
//! belong to the bridge. Restore it from its own properties alone and it comes back insisting
//! you set an address that has been set all along.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::host::HttpRequest;
use junod::driver::manifest::Manifest;
use junod::driver::{Args, DriverModule, HostCall, Instance};
use junod::house::project::Project;
use junod::house::store::Store;
use junod::house::working_memory::{
    EvidenceMessage, EvidenceRole, MemoryEvidence, MemoryKind, MemoryScope, MemorySource,
    MemorySubject, MemoryWrite,
};
use junod::runtime::Event;
use junod::runtime::Runtime;
use serde_json::json;
use std::sync::Arc;

/// Behaves like a real hop behind a bridge: it can do nothing without the bridge's address and
/// key, and says so rather than failing silently.
struct Bulb;
impl DriverModule for Bulb {
    fn on_command(&self, inst: &mut Instance, _: u32, cmd: &str, _: &Args) -> Vec<HostCall> {
        let (Some(address), Some(key), Some(id)) = (
            inst.property("Bridge address").as_str().map(str::to_string),
            inst.property("Application key")
                .as_str()
                .map(str::to_string),
            inst.property("Light id").as_str().map(str::to_string),
        ) else {
            return vec![HostCall::warn(
                "hue: set Bridge address and Light id on this device first",
            )];
        };
        vec![HostCall::Http(HttpRequest::new(
            "PUT",
            format!("https://{address}/clip/v2/resource/light/{id}?key={key}&cmd={cmd}"),
        ))]
    }
}

struct Bridge;
impl DriverModule for Bridge {
    fn on_command(&self, _: &mut Instance, _: u32, _: &str, _: &Args) -> Vec<HostCall> {
        Vec::new()
    }
}

const BRIDGE: &str = r#"
[driver]
id = "test.bridge"
name = "Bridge"
version = "1.0.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "bridge"
name = "Bridge"
"#;

const BULB: &str = r#"
[driver]
id = "test.bulb"
name = "Bulb"
version = "1.0.0"
runtime = "wasm"
parent = "test.bridge"

[[proxy]]
id = 1
type = "light"
name = "Bulb"
capabilities = { dimmer = true }
"#;

fn controller() -> Runtime {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    rt.load_driver(Manifest::parse(BRIDGE).unwrap(), Arc::new(Bridge))
        .unwrap();
    rt.load_driver(Manifest::parse(BULB).unwrap(), Arc::new(Bulb))
        .unwrap();
    rt
}

/// A bridge holding the credentials, with one bulb behind it — the Hue and Caséta shape.
fn paired(rt: &mut Runtime) -> (u32, u32) {
    let bridge = rt.add_device("test.bridge", "Hue Bridge").unwrap();
    rt.set_property(bridge, "Bridge address", json!("10.0.0.27"));
    rt.set_property(bridge, "Application key", json!("s3cret"));

    let bulb = rt.add_device("test.bulb", "Reading Light").unwrap();
    rt.set_property(bulb, "Light id", json!("abc-123"));
    rt.set_parent(bulb, bridge).unwrap();
    (bridge, bulb)
}

fn urls(events: &[Event]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Http { request, .. } => Some(request.url.clone()),
            _ => None,
        })
        .collect()
}

fn warnings(events: &[Event]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match e {
            Event::Log { level, msg, .. } if level == "warn" => Some(msg.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_device_behind_a_bridge_can_still_reach_it_after_a_restart() {
    // The reported bug: stop the controller, start it again, and every Hue and Caséta device
    // asks to be configured. Ecobee survived because nothing it needs lives on a parent.
    let store = Store::memory().unwrap();
    let mut before = controller();
    let (_, bulb) = paired(&mut before);
    let light = before.project.binding_of(bulb, 1).unwrap();
    before.save(&store).unwrap();

    // Everything the process held is gone; only the store crosses the restart.
    let mut after = controller();
    let problems = after.restore(&store).unwrap();
    assert!(problems.is_empty(), "{problems:?}");

    let events = after.command(light, "on", &Args::new()).unwrap();
    assert!(
        warnings(&events).is_empty(),
        "came back asking to be set up: {:?}",
        warnings(&events)
    );
    assert_eq!(
        urls(&events),
        ["https://10.0.0.27/clip/v2/resource/light/abc-123?key=s3cret&cmd=on"],
        "the inherited address and key did not survive the restart"
    );
}

#[test]
fn the_restored_instance_carries_what_it_inherits_not_just_its_own() {
    let store = Store::memory().unwrap();
    let mut before = controller();
    let (_, bulb) = paired(&mut before);
    before.save(&store).unwrap();

    let mut after = controller();
    after.restore(&store).unwrap();

    let inst = after.instance(bulb).expect("the bulb came back");
    assert_eq!(inst.property("Light id"), &json!("abc-123"), "its own");
    assert_eq!(
        inst.property("Bridge address"),
        &json!("10.0.0.27"),
        "the bridge's"
    );
    assert_eq!(
        inst.property("Application key"),
        &json!("s3cret"),
        "the bridge's"
    );
    // The project itself must still record only what the device owns, or editing the bridge
    // would stop reaching the children that copied it.
    let stored = after.project.device(bulb).unwrap();
    assert!(
        !stored.properties.contains_key("Bridge address"),
        "inherited was copied down"
    );
}

#[test]
fn changing_the_bridge_after_a_restart_still_reaches_everything_behind_it() {
    // A bridge that gets a new DHCP lease is the ordinary case. One edit on the bridge has to
    // move every device behind it, restart or no restart.
    let store = Store::memory().unwrap();
    let mut before = controller();
    let (bridge, bulb) = paired(&mut before);
    before.save(&store).unwrap();

    let mut after = controller();
    after.restore(&store).unwrap();
    after.set_property(bridge, "Bridge address", json!("10.0.0.99"));

    let light = after.project.binding_of(bulb, 1).unwrap();
    let events = after.command(light, "on", &Args::new()).unwrap();
    assert_eq!(
        urls(&events),
        ["https://10.0.0.99/clip/v2/resource/light/abc-123?key=s3cret&cmd=on"]
    );
}

#[test]
fn a_device_with_no_parent_is_unaffected() {
    // Ecobee's shape, and the reason the bug looked selective rather than total.
    let store = Store::memory().unwrap();
    let mut before = controller();
    let dev = before.add_device("test.bulb", "Standalone").unwrap();
    before.set_property(dev, "Bridge address", json!("10.0.0.50"));
    before.set_property(dev, "Application key", json!("own-key"));
    before.set_property(dev, "Light id", json!("solo"));
    before.save(&store).unwrap();

    let mut after = controller();
    after.restore(&store).unwrap();

    let light = after.project.binding_of(dev, 1).unwrap();
    let events = after.command(light, "on", &Args::new()).unwrap();
    assert_eq!(
        urls(&events),
        ["https://10.0.0.50/clip/v2/resource/light/solo?key=own-key&cmd=on"]
    );
}

#[test]
fn the_editable_world_model_survives_a_restart_without_being_folded_away() {
    let store = Store::memory().unwrap();
    let mut before = controller();
    before.project.world = serde_json::from_value(json!({
        "version": 1,
        "floors": [{
            "id": "ground", "name": "Ground", "elevation": 0.0,
            "origin": { "x": 1.5, "y": 2.0 }, "heading_deg": 90.0,
            "width": 9.0, "depth": 12.0, "ceiling_height": 2.6,
            "spaces": [{
                "id": "hall", "name": "Hall",
                "points": [
                    { "x": 0.0, "y": 0.0 }, { "x": 3.0, "y": 0.0 },
                    { "x": 2.8, "y": 4.0 }, { "x": 0.0, "y": 4.0 }
                ]
            }],
            "boundaries": [], "connectors": [], "furniture": []
        }],
        "placements": {},
        "microphones": {
            "juno-c59c": {
                "floor_id": "ground", "x": 4.0, "y": 2.25,
                "height": 0.8, "usb_heading_deg": 135.0
            }
        }
    }))
    .unwrap();
    before.save(&store).unwrap();

    let mut after = controller();
    let problems = after.restore(&store).unwrap();

    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(after.project.world, before.project.world);
    assert_eq!(after.project.world.floors[0].heading_deg, 90.0);
    assert_eq!(after.project.world.floors[0].spaces[0].points.len(), 4);
    assert_eq!(
        after.project.world.microphones["juno-c59c"].usb_heading_deg,
        135.0
    );
}

#[test]
fn what_a_driver_was_issued_at_pairing_survives_a_restart() {
    // Scratch is the other half of the credentials — a Caséta certificate, a HomeKit
    // long-term key. Losing it means a factory reset of the accessory, not a re-run wizard.
    struct Keeps;
    impl DriverModule for Keeps {
        fn on_command(&self, inst: &mut Instance, _: u32, _: &str, _: &Args) -> Vec<HostCall> {
            inst.scratch.insert("cert".into(), json!("-----BEGIN"));
            Vec::new()
        }
    }
    // A `light`, not the `bridge` proxy: a bridge contract has no `on`, so the command would
    // be refused before the driver ever ran and the test would prove nothing.
    let store = Store::memory().unwrap();
    let mut before = Runtime::new(ProxyRegistry::bundled().unwrap());
    before
        .load_driver(Manifest::parse(BULB).unwrap(), Arc::new(Keeps))
        .unwrap();
    let dev = before.add_device("test.bulb", "Caseta Dimmer").unwrap();
    let b = before.project.binding_of(dev, 1).unwrap();
    before
        .command(b, "on", &Args::new())
        .expect("the driver ran");
    assert!(
        before.instance(dev).unwrap().scratch.contains_key("cert"),
        "fixture"
    );
    before.save(&store).unwrap();

    let mut after = Runtime::new(ProxyRegistry::bundled().unwrap());
    after
        .load_driver(Manifest::parse(BULB).unwrap(), Arc::new(Keeps))
        .unwrap();
    after.restore(&store).unwrap();

    assert_eq!(
        after.instance(dev).unwrap().scratch.get("cert"),
        Some(&json!("-----BEGIN"))
    );
}

/// The half of scratch that no request ever writes.
///
/// `save` runs when somebody asked for something. A session key is not asked for: a reply
/// lands on the transport pump, the driver derives a key from it, and there is no request to
/// answer and nothing to save. Before `save_scratch` the value sat in memory until somebody
/// happened to press a button, and went with the process if they did not — so a controller
/// that handshook at start-up and was restarted an hour later came back having forgotten it.
#[test]
fn a_key_a_device_handed_back_is_written_without_anybody_pressing_anything() {
    struct Handshakes;
    impl DriverModule for Handshakes {
        fn on_command(&self, _: &mut Instance, _: u32, _: &str, _: &Args) -> Vec<HostCall> {
            Vec::new()
        }

        fn on_event(&self, inst: &mut Instance, _: u32, note: &str, args: &Args) -> Vec<HostCall> {
            if note == "rx"
                && let Some(seed) = args.get("data")
            {
                inst.scratch.insert("session".into(), seed.clone());
            }
            Vec::new()
        }
    }

    let store = Store::memory().unwrap();
    let mut before = Runtime::new(ProxyRegistry::bundled().unwrap());
    before
        .load_driver(Manifest::parse(BULB).unwrap(), Arc::new(Handshakes))
        .unwrap();
    let dev = before.add_device("test.bulb", "Tapo Dimmer").unwrap();
    // The project itself has to be on disk for a restore to find the device at all; that half
    // is a request's job and has already happened by the time a device answers.
    before.save(&store).unwrap();

    // A reply arrives. Nobody asked for anything.
    let mut heard = Args::new();
    heard.insert("data".into(), json!("derived-key"));
    before.deliver(dev, "rx", &heard).expect("the driver ran");
    before.save_scratch(&store).unwrap();

    let mut after = Runtime::new(ProxyRegistry::bundled().unwrap());
    after
        .load_driver(Manifest::parse(BULB).unwrap(), Arc::new(Handshakes))
        .unwrap();
    after.restore(&store).unwrap();
    assert_eq!(
        after.instance(dev).unwrap().scratch.get("session"),
        Some(&json!("derived-key")),
        "a key derived on the pump has to survive the restart that follows it"
    );

    // And only what changed is written. This runs every five seconds forever, so a device
    // whose scratch has not moved must not be a row per pass — which is what it was when
    // `save` wrote every instance on every mutating request.
    let mut planted = std::collections::BTreeMap::new();
    planted.insert("session".to_string(), json!("not written by the runtime"));
    store.save_scratch(dev, &planted).unwrap();
    before.save_scratch(&store).unwrap();
    assert_eq!(
        store
            .load_scratch()
            .unwrap()
            .get(&dev)
            .unwrap()
            .get("session"),
        Some(&json!("not written by the runtime")),
        "a scratch that has not changed since it was written must not be written again"
    );
}

#[test]
fn restoring_reports_a_driver_that_is_no_longer_installed() {
    // The devices stay — their credentials are the expensive part — but somebody has to be
    // told, or the house silently does nothing.
    let store = Store::memory().unwrap();
    let mut before = controller();
    paired(&mut before);
    before.save(&store).unwrap();

    let mut bare = Runtime::new(ProxyRegistry::bundled().unwrap());
    let problems = bare.restore(&store).unwrap();

    assert_eq!(problems.len(), 2, "{problems:?}");
    assert!(
        problems.iter().any(|p| p.contains("Reading Light")),
        "{problems:?}"
    );
    assert_eq!(bare.project.devices.len(), 2, "devices were dropped");
}

/// A scratch directory that cleans itself up. std has no tempdir and the tests do not need a
/// crate for one: a name from the process id and a counter is unique enough for a test binary.
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new(tag: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("juno-test-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn working_memory_and_its_evidence_survive_a_restart() {
    let dir = Scratch::new("working-memory");
    let mut project = Project::default();
    project
        .upsert_memory(
            MemoryWrite {
                id: None,
                scope: MemoryScope::Household,
                person: None,
                subject: MemorySubject::House,
                kind: MemoryKind::Preference,
                key: "night brightness".into(),
                value: json!(20),
                summary: "Use 20% lighting at night".into(),
                applies_to: Vec::new(),
                source: MemorySource::Explicit,
            },
            Some(MemoryEvidence {
                at: 10,
                surface: "voice".into(),
                person: None,
                room: Some("Foyer".into()),
                session_id: Some("session-1".into()),
                messages: vec![EvidenceMessage {
                    role: EvidenceRole::User,
                    content: "That's too bright at nighttime".into(),
                }],
            }),
            10,
        )
        .unwrap();

    Store::open(dir.path())
        .unwrap()
        .save_project(&project)
        .unwrap();
    drop(project);

    let restored = Store::open(dir.path())
        .unwrap()
        .load_project()
        .unwrap()
        .unwrap();
    assert_eq!(restored.memories.len(), 1);
    assert_eq!(restored.memories[0].value, json!(20));
    assert_eq!(restored.memories[0].evidence.len(), 1);
    assert_eq!(
        restored.memories[0].evidence[0].messages[0].content,
        "That's too bright at nighttime"
    );
}

/// Driver-owned configuration: a Zigbee network key, a Z-Wave node cache. Core does not
/// understand it and must still never lose it — losing it is not a nuisance, it is a mesh
/// nobody can rejoin.
#[test]
fn driver_config_survives_a_restart_and_is_scoped_per_coordinator() {
    let dir = Scratch::new("cfg");
    let key_a = serde_json::json!({ "network_key": "AAAA", "pan_id": 1 });
    let key_b = serde_json::json!({ "network_key": "BBBB", "pan_id": 2 });

    {
        let store = junod::house::store::Store::open(dir.path()).unwrap();
        store.set_driver_config("juno.zigbee", 10, &key_a).unwrap();
        store.set_driver_config("juno.zigbee", 20, &key_b).unwrap();
    }

    let store = junod::house::store::Store::open(dir.path()).unwrap();
    // Two networks, two keys. One row for both is how a restore rejoins neither.
    assert_eq!(store.driver_config("juno.zigbee", 10), Some(key_a));
    assert_eq!(store.driver_config("juno.zigbee", 20), Some(key_b.clone()));
    assert_eq!(store.driver_config("juno.zigbee", 99), None);

    // Removing a coordinator takes its key with it, rather than leaving it in every future
    // backup of a house that no longer has that radio.
    store.forget_driver_config("juno.zigbee", 10).unwrap();
    assert_eq!(store.driver_config("juno.zigbee", 10), None);
    assert_eq!(store.driver_config("juno.zigbee", 20), Some(key_b));
}

/// A driver that grows its own configuration without limit would grow the project, and the
/// project is what gets exported and restored. The refusal is loud on purpose: silently keeping
/// the old copy means an adapter believing it persisted a key it did not.
#[test]
fn an_oversized_driver_config_is_refused_rather_than_silently_dropped() {
    let dir = Scratch::new("cfgmax");
    let store = junod::house::store::Store::open(dir.path()).unwrap();

    let small = serde_json::json!({ "ok": true });
    store.set_driver_config("juno.zigbee", 1, &small).unwrap();

    let huge = serde_json::json!({ "blob": "x".repeat(junod::house::store::CONFIG_MAX + 1) });
    let err = store
        .set_driver_config("juno.zigbee", 1, &huge)
        .unwrap_err();
    assert!(
        format!("{err}").contains("limit"),
        "the refusal names the limit: {err}"
    );

    // And the previous value is intact, not half-written.
    assert_eq!(store.driver_config("juno.zigbee", 1), Some(small));
}
