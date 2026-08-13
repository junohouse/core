//! Exporting a house and putting it back.
//!
//! The thing that has to survive is the half nobody looks at: the credentials a driver was
//! *issued* during setup. A bridge key lives in a device property, a pairing certificate lives
//! in the driver's per-device scratch, and an export that carries the room names but loses
//! either of those looks like a backup and is not one.

use driver_sdk::proxy::ProxyRegistry;
use junod::driver::manifest::Manifest;
use junod::driver::{Args, DriverModule, HostCall, Instance};
use junod::house::bundle::{Bundle, FORMAT, ImportError};
use junod::house::working_memory::{
    EvidenceMessage, EvidenceRole, MemoryEvidence, MemoryKind, MemoryScope, MemorySource,
    MemorySubject, MemoryWrite,
};
use junod::runtime::Runtime;
use serde_json::{Value, json};
use std::sync::Arc;

/// Keeps something in scratch the way a real driver keeps what pairing gave it.
struct Pairs;
impl DriverModule for Pairs {
    fn on_command(&self, inst: &mut Instance, _: u32, cmd: &str, _: &Args) -> Vec<HostCall> {
        if cmd == "on" {
            inst.scratch
                .insert("pairing_cert".into(), json!("-----BEGIN CERTIFICATE-----"));
        }
        Vec::new()
    }
}

const BULB: &str = r#"
[driver]
id = "test.bulb"
name = "Bulb"
version = "2.1.0"
runtime = "wasm"

[[proxy]]
id = 1
type = "light"
name = "Bulb"
capabilities = { dimmer = true }
"#;

/// A house with one room, one device, a key in its properties and a cert in its scratch.
fn house() -> (Runtime, u32) {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    rt.load_driver(Manifest::parse(BULB).unwrap(), Arc::new(Pairs))
        .unwrap();
    let room = rt.project.add_room("kitchen", "Kitchen");
    let dev = rt.add_device("test.bulb", "Counter Lights").unwrap();
    rt.set_property(dev, "Application key", json!("s3cret-app-key"));
    rt.set_property(dev, "Bridge address", json!("10.0.0.27"));

    let light = rt.project.binding_of(dev, 1).unwrap();
    rt.project.assign(room, light);
    // Makes the driver write its pairing material, as setup would have.
    rt.command(light, "on", &Args::new()).unwrap();
    (rt, dev)
}

/// A second controller with the same drivers installed and nothing else.
fn fresh_controller() -> Runtime {
    let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
    rt.load_driver(Manifest::parse(BULB).unwrap(), Arc::new(Pairs))
        .unwrap();
    rt
}

#[test]
fn the_credentials_a_driver_was_issued_survive_the_round_trip() {
    // The whole reason the file exists. A Hue key or a HomeKit long-term key cannot be
    // recovered by re-running a wizard — HomeKit allows one controller, so losing it means a
    // factory reset of the accessory.
    let (rt, dev) = house();
    let cert = rt
        .instance(dev)
        .unwrap()
        .scratch
        .get("pairing_cert")
        .cloned();
    assert!(cert.is_some(), "the fixture should have paired");

    let bundle = rt.export();
    let json = serde_json::to_vec(&bundle).unwrap();

    let mut other = fresh_controller();
    let problems = other.import(Bundle::parse(&json).unwrap()).unwrap();
    assert!(problems.is_empty(), "{problems:?}");

    let device = other.project.devices.iter().find(|d| d.id == dev).unwrap();
    assert_eq!(
        device.properties.get("Application key"),
        Some(&json!("s3cret-app-key"))
    );
    assert_eq!(
        other.instance(dev).unwrap().scratch.get("pairing_cert"),
        cert.as_ref(),
        "the pairing material did not come across"
    );
    // The instance has to be rebuilt with its properties too, or the driver can talk to
    // nothing even though the project looks right.
    assert_eq!(
        other
            .instance(dev)
            .unwrap()
            .properties
            .get("Bridge address"),
        Some(&json!("10.0.0.27"))
    );
}

#[test]
fn memories_and_audit_evidence_travel_with_the_project_bundle() {
    let (mut source, _) = house();
    source
        .project
        .upsert_memory(
            MemoryWrite {
                id: None,
                scope: MemoryScope::Household,
                person: None,
                subject: MemorySubject::House,
                kind: MemoryKind::Fact,
                key: "morning_route".into(),
                value: json!("bathroom"),
                summary: "Morning path ends at the bathroom".into(),
                applies_to: Vec::new(),
                source: MemorySource::Inferred,
            },
            Some(MemoryEvidence {
                at: 15,
                surface: "voice".into(),
                person: None,
                room: Some("Foyer".into()),
                session_id: Some("bundle-memory".into()),
                messages: vec![EvidenceMessage {
                    role: EvidenceRole::User,
                    content: "When I say that, I mean the bathroom".into(),
                }],
            }),
            15,
        )
        .unwrap();

    let bytes = serde_json::to_vec(&source.export()).unwrap();
    let mut restored = fresh_controller();
    restored.import(Bundle::parse(&bytes).unwrap()).unwrap();

    assert_eq!(restored.project.memories.len(), 1);
    assert_eq!(restored.project.memories[0].value, json!("bathroom"));
    assert_eq!(restored.project.memories[0].evidence.len(), 1);
    assert_eq!(
        restored.project.memories[0].evidence[0].messages[0].content,
        "When I say that, I mean the bathroom"
    );
}

#[test]
fn importing_replaces_the_house_rather_than_merging_it() {
    // Two houses cannot be reconciled: whether two devices called "Counter Lights" are one
    // device or two is not answerable, and answering it wrong wires a project to the wrong
    // hardware.
    let (source, _) = house();
    let bundle = source.export();

    let mut target = fresh_controller();
    target.project.add_room("garage", "Garage");
    target.add_device("test.bulb", "Bench Lamp").unwrap();

    target.import(bundle).unwrap();

    let rooms: Vec<&str> = target
        .project
        .rooms
        .iter()
        .map(|r| r.title.as_str())
        .collect();
    assert_eq!(rooms, ["Kitchen"], "the old house was left behind");
    let names: Vec<&str> = target
        .project
        .devices
        .iter()
        .map(|d| d.name.as_str())
        .collect();
    assert_eq!(names, ["Counter Lights"]);
}

#[test]
fn a_device_added_after_an_import_does_not_reuse_an_imported_id() {
    // Ids are handed out from a counter that travels in the file. If it did not, the next
    // device added would take an id something already answers to, and two devices would share
    // one binding's state.
    let (source, dev) = house();
    let mut target = fresh_controller();
    target.import(source.export()).unwrap();

    let added = target.add_device("test.bulb", "Another").unwrap();
    assert_ne!(added, dev, "the new device collided with an imported one");
    assert!(
        target
            .project
            .devices
            .iter()
            .filter(|d| d.id == dev)
            .count()
            == 1,
        "an imported device was overwritten"
    );
}

#[test]
fn a_file_from_a_newer_juno_is_refused_rather_than_misread() {
    let (rt, _) = house();
    let mut doc = serde_json::to_value(rt.export()).unwrap();
    doc["juno"] = json!(FORMAT + 1);

    let refused = Bundle::parse(&serde_json::to_vec(&doc).unwrap());
    assert!(
        matches!(refused, Err(ImportError::Format { .. })),
        "a newer file must be refused, not partially read"
    );
    // And the message has to say what to do about it.
    let text = refused.unwrap_err().to_string();
    assert!(text.contains(&(FORMAT + 1).to_string()), "{text}");
}

#[test]
fn something_that_is_not_a_project_file_is_rejected_clearly() {
    assert!(matches!(
        Bundle::parse(b"not json"),
        Err(ImportError::Malformed(_))
    ));
    // Valid JSON, but not ours — the missing version is what gives it away.
    assert!(matches!(
        Bundle::parse(br#"{"rooms": []}"#),
        Err(ImportError::Malformed(_))
    ));
}

#[test]
fn a_missing_driver_is_reported_and_its_device_is_kept() {
    // Dropping the device would destroy the credentials the file exists to carry. The device
    // stays broken-but-present, and installing the driver is what fixes it.
    let (source, dev) = house();
    let bundle = source.export();
    assert_eq!(bundle.drivers.len(), 1);
    assert_eq!(bundle.drivers[0].driver_id, "test.bulb");
    assert_eq!(
        bundle.drivers[0].version, "2.1.0",
        "the version has to travel too"
    );

    let mut bare = Runtime::new(ProxyRegistry::bundled().unwrap());
    let problems = bare.import(bundle).unwrap();

    assert_eq!(problems.len(), 1, "{problems:?}");
    assert!(problems[0].contains("test.bulb"), "{}", problems[0]);
    assert!(problems[0].contains("Counter Lights"), "{}", problems[0]);
    assert_eq!(bare.project.devices.len(), 1, "the device was dropped");
    assert_eq!(
        bare.project.devices[0].properties.get("Application key"),
        Some(&json!("s3cret-app-key")),
        "the credentials went with it"
    );
    assert_eq!(bare.project.devices[0].id, dev);
}

#[test]
fn the_exported_document_is_something_a_person_can_read() {
    // It is the backup artifact. Being able to open it, see the house, and diff two of them
    // is most of why it is JSON rather than a blob.
    let (rt, _) = house();
    let doc: Value = serde_json::to_value(rt.export()).unwrap();

    assert_eq!(doc["juno"], json!(FORMAT));
    assert!(doc["exported_at"].as_i64().unwrap() > 1_700_000_000);
    assert_eq!(doc["project"]["rooms"][0]["title"], json!("Kitchen"));
    assert_eq!(
        doc["project"]["devices"][0]["name"],
        json!("Counter Lights")
    );
}
