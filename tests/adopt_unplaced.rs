//! Adopting without a room.
//!
//! Pairing a bridge and saying where its lights live are two different decisions. The person
//! in the loft with the phone knows a Hue bridge answered; they do not know which of its nine
//! bulbs is the landing one. Forcing a room at adopt time meant every bulb landed in whichever
//! room happened to be first in the list, and a wrong room is worse than no room — it looks
//! settled, so nobody goes back and fixes it.

mod common;

use driver_sdk::host::Candidate;
use driver_sdk::proxy::ProxyRegistry;
use junod::driver::manifest::Manifest;
use junod::runtime::Runtime;
use junod::world::DevicePose;
use serde_json::json;
use std::sync::Arc;

fn rt_with_virtual_drivers() -> Runtime {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    junod::demo::load(&mut rt).expect("the virtual drivers load");
    rt
}

fn a_light(label: &str) -> Candidate {
    Candidate {
        label: label.to_string(),
        kind: "light".into(),
        driver_id: "juno.virtual.light".into(),
        properties: Default::default(),
        verified: "test".into(),
        ..Default::default()
    }
}

/// A light that knows where it lives, the way a bulb behind a commissioned hub does.
fn a_light_in(label: &str, room: &str) -> Candidate {
    Candidate {
        room: room.to_string(),
        ..a_light(label)
    }
}

/// The whole point: no room named, so the bindings belong to no room, and the device is still
/// a perfectly ordinary device.
#[test]
fn a_device_adopted_with_no_room_is_unplaced_rather_than_refused() {
    let mut rt = rt_with_virtual_drivers();

    let adopted = rt
        .adopt_under(&a_light("Landing"), "juno.virtual.light", None, None, None)
        .expect("adopts with no room");

    let bindings: Vec<u32> = rt
        .project
        .bindings_of(adopted.device)
        .map(|b| b.id)
        .collect();
    assert!(!bindings.is_empty(), "it still has its bindings");
    for id in &bindings {
        assert!(
            !rt.project.rooms.iter().any(|r| r.bindings.contains(id)),
            "binding {id} was filed into a room nobody chose",
        );
    }
}

/// And the room still works when one *is* named — the unplaced path is an addition, not a
/// replacement.
#[test]
fn a_device_adopted_with_a_room_is_still_put_in_it() {
    let mut rt = rt_with_virtual_drivers();
    let kitchen = rt.project.add_room("kitchen", "Kitchen");

    let adopted = rt
        .adopt_under(
            &a_light("Counter"),
            "juno.virtual.light",
            Some(kitchen),
            None,
            None,
        )
        .expect("adopts into a room");

    let bindings: Vec<u32> = rt
        .project
        .bindings_of(adopted.device)
        .map(|b| b.id)
        .collect();
    assert!(!bindings.is_empty(), "it has bindings to place");
    for id in &bindings {
        assert!(
            rt.project
                .rooms
                .iter()
                .find(|r| r.id == kitchen)
                .is_some_and(|r| r.bindings.contains(id)),
            "binding {id} did not land in the room that was chosen",
        );
    }
}

/// A candidate that knows its own room goes there, and the room is made if it is new.
///
/// This is what makes adopting a commissioned hub bearable. Somebody already filed forty bulbs in
/// the Hue app; without reading that back, adopting the bridge means doing it again from a list
/// where every row says "Hue color lamp".
#[test]
fn a_candidate_that_names_its_room_is_placed_there() {
    let mut rt = rt_with_virtual_drivers();
    let fallback = rt.project.add_room("hall", "Hall");

    let adopted = rt
        .adopt_under(
            &a_light_in("Hue color lamp 3", "Kitchen"),
            "juno.virtual.light",
            Some(fallback),
            None,
            None,
        )
        .expect("adopts");

    assert_eq!(
        adopted.room.as_deref(),
        Some("Kitchen"),
        "and says where it went"
    );
    let kitchen = rt
        .project
        .rooms
        .iter()
        .find(|r| r.title == "Kitchen")
        .expect("a room named by a candidate is created at adopt time");
    let bindings: Vec<u32> = rt
        .project
        .bindings_of(adopted.device)
        .map(|b| b.id)
        .collect();
    for id in &bindings {
        assert!(
            kitchen.bindings.contains(id),
            "binding {id} did not land in the room the bridge named",
        );
        assert!(
            !rt.project
                .rooms
                .iter()
                .find(|r| r.id == fallback)
                .is_some_and(|r| r.bindings.contains(id)),
            "and must not also be in the fallback",
        );
    }
}

/// Forty bulbs naming one room make one room, not forty.
///
/// The bug this guards is a real one and easy to write: resolve every suggestion up front against
/// a snapshot of the project, and each candidate finds no Kitchen and makes its own. Resolution has
/// to run per device, against a project that is being mutated as the batch goes.
#[test]
fn a_batch_naming_the_same_new_room_creates_it_once() {
    let mut rt = rt_with_virtual_drivers();

    for label in ["Lamp 1", "Lamp 2", "Lamp 3"] {
        rt.adopt_under(
            &a_light_in(label, "Snug"),
            "juno.virtual.light",
            None,
            None,
            None,
        )
        .expect("adopts");
    }

    let snugs = rt
        .project
        .rooms
        .iter()
        .filter(|r| r.title == "Snug")
        .count();
    assert_eq!(snugs, 1, "three bulbs in the Snug is one Snug");
    let snug = rt.project.rooms.iter().find(|r| r.title == "Snug").unwrap();
    assert_eq!(snug.bindings.len(), 3, "and all three are in it");
}

/// A bridge does not get to invent a room for itself.
///
/// Infrastructure is deliberately outside the room tree — it lives in a cupboard and serves the
/// whole house — and a hub that reported whatever room somebody filed *it* under would put that
/// cupboard in the house as a side effect of being adopted.
#[test]
fn infrastructure_naming_a_room_does_not_create_one() {
    let mut rt = rt_with_virtual_drivers();
    // `dummy.bridge` rather than a virtual one: dummies are generated one per contract, so this
    // exists for certain, where `demo::KINDS` has no bridge in it and the test would quietly
    // pass by never running.
    rt.load_dummies();
    let bridge = Candidate {
        label: "Hue Bridge".into(),
        kind: "bridge".into(),
        driver_id: "dummy.bridge".into(),
        room: "Airing Cupboard".into(),
        ..Default::default()
    };

    let adopted = rt
        .adopt_under(&bridge, "dummy.bridge", None, None, None)
        .expect("a bridge adopts");
    assert!(
        rt.is_infrastructure(adopted.device),
        "the fixture has to actually be infrastructure or this proves nothing",
    );
    assert_eq!(
        adopted.room, None,
        "and it reports having been placed nowhere"
    );
    assert!(
        !rt.project
            .rooms
            .iter()
            .any(|r| r.title == "Airing Cupboard"),
        "a bridge must not create a room by being adopted",
    );
}

/// An unplaced device is filed later by whoever knows where it goes — the same call the
/// configurator's drag and "Move to…" both make.
#[test]
fn an_unplaced_device_can_be_filed_afterwards() {
    let mut rt = rt_with_virtual_drivers();
    let hall = rt.project.add_room("hall", "Hall");

    let adopted = rt
        .adopt_under(&a_light("Landing"), "juno.virtual.light", None, None, None)
        .expect("adopts with no room");

    let bindings: Vec<u32> = rt
        .project
        .bindings_of(adopted.device)
        .map(|b| b.id)
        .collect();
    for id in &bindings {
        rt.project.assign(hall, *id);
    }

    for id in &bindings {
        assert!(
            rt.project
                .rooms
                .iter()
                .find(|r| r.id == hall)
                .is_some_and(|r| r.bindings.contains(id)),
            "binding {id} did not end up in the hall",
        );
    }
}

fn hue_like_child_manifest(id: &str, color: bool) -> Manifest {
    let color = if color { ", supports_color = true" } else { "" };
    Manifest::parse(&format!(
        r#"
[driver]
id = "{id}"
name = "Hue-like test light"
version = "1.0.0"
runtime = "native"
parent = "dummy.bridge"

[[proxy]]
id = 1
type = "light"
capabilities = {{ dimmer = true{color} }}

[[property]]
name = "Light id"
type = "string"
"#
    ))
    .expect("test manifest parses")
}

fn variable_light_manifest() -> Manifest {
    Manifest::parse(
        r#"
[driver]
id = "test.variable.light"
name = "Variable-capability test light"
version = "1.0.0"
runtime = "native"

[[proxy]]
id = 1
type = "light"
capabilities = { dimmer = true }
"#,
    )
    .expect("test manifest parses")
}

/// Re-running a bridge's recognition must narrow the configured driver's contract in place.
/// Binding ids are the references used by rooms, world placement, rules and scenes, while the
/// device carries installer-authored context; replacing either object would quietly erase work.
#[test]
fn an_existing_bridge_child_is_reclassified_without_replacing_project_state() {
    let mut rt = rt_with_virtual_drivers();
    rt.load_dummies();
    rt.load_driver(
        hue_like_child_manifest("test.hue.color", true),
        Arc::new(common::Lamp),
    )
    .expect("old color driver loads");
    rt.load_driver(
        hue_like_child_manifest("test.hue.white", false),
        Arc::new(common::Lamp),
    )
    .expect("new white driver loads");

    let bridge = rt
        .adopt_under(
            &Candidate {
                label: "Bridge".into(),
                kind: "bridge".into(),
                driver_id: "dummy.bridge".into(),
                ..Default::default()
            },
            "dummy.bridge",
            None,
            None,
            None,
        )
        .expect("bridge adopts")
        .device;
    let room = rt.project.add_room("study", "Study");
    let original = rt
        .adopt_under(
            &Candidate {
                label: "Reading lamp".into(),
                kind: "light".into(),
                driver_id: "test.hue.color".into(),
                properties: [("Light id".into(), json!("stable-resource-id"))]
                    .into_iter()
                    .collect(),
                verified: "reported color at first pairing".into(),
                ..Default::default()
            },
            "test.hue.color",
            Some(room),
            None,
            Some(bridge),
        )
        .expect("child adopts");
    let binding = rt
        .project
        .bindings_of(original.device)
        .next()
        .expect("light binding")
        .id;
    let configured = rt
        .project
        .devices
        .iter_mut()
        .find(|device| device.id == original.device)
        .unwrap();
    configured.name = "Desk reading lamp".into();
    configured.context.description = "Warm task light beside the desk".into();
    configured.context.aliases = vec!["reading light".into()];
    configured.context.notes = vec!["Do not rename from Hue".into()];
    rt.project.world.placements.insert(
        binding,
        DevicePose {
            floor_id: "1f".into(),
            additional_floor_ids: Vec::new(),
            x: 1.25,
            y: 3.5,
            mount: Default::default(),
            height: 0.8,
            heading_deg: 45.0,
            coverage: Default::default(),
        },
    );
    assert!(rt.contract_of(binding).unwrap().supports("set_color"));

    let before_count = rt.project.devices.len();
    let mut expected = serde_json::to_value(&rt.project).unwrap();
    let expected_device = expected["devices"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|device| device["id"] == json!(original.device))
        .unwrap();
    expected_device["driver_id"] = json!("test.hue.white");

    let refreshed = rt
        .adopt_under(
            &Candidate {
                // Neither a vendor-side rename nor vendor-side room filing may overwrite the
                // installer's authored project during recognition.
                label: "Hue white lamp 7".into(),
                room: "Vendor Room".into(),
                kind: "light".into(),
                driver_id: "test.hue.white".into(),
                properties: [
                    ("Bridge address".into(), json!("192.0.2.1")),
                    ("Application key".into(), json!("inherited-not-identity")),
                    ("Light id".into(), json!("stable-resource-id")),
                ]
                .into_iter()
                .collect(),
                verified: "dimmable white".into(),
                ..Default::default()
            },
            "test.hue.white",
            None,
            None,
            Some(bridge),
        )
        .expect("existing child reconciles");

    assert_eq!(refreshed.device, original.device, "device id is stable");
    assert_eq!(
        rt.project.devices.len(),
        before_count,
        "no duplicate was made"
    );
    assert_eq!(
        rt.project.bindings_of(original.device).next().unwrap().id,
        binding,
        "binding id is stable"
    );
    assert!(
        !rt.contract_of(binding).unwrap().supports("set_color"),
        "the white-only contract replaces the stale color contract"
    );
    assert_eq!(
        serde_json::to_value(&rt.project).unwrap(),
        expected,
        "only the driver's capability classification changes in project data"
    );
}

/// A driver that ships one manifest for a product line still has to say what *this* unit does.
///
/// Philips sells one thing called a light and it comes in several shapes. Before candidates
/// could carry capabilities the only per-device choice a setup could make was which manifest,
/// so the Hue driver shipped five that differed in one capability line each. This is what
/// replaced them — and it has to reach the resolved contract, not just a screen, because the
/// contract is what refuses `set_color` to a fitting that has no color in it.
#[test]
fn a_candidate_says_what_that_one_device_can_do() {
    let mut rt = rt_with_virtual_drivers();
    rt.load_driver(variable_light_manifest(), Arc::new(common::Lamp))
        .expect("variable-capability driver loads");

    let mut color = a_light("Reading Lamp");
    color.driver_id = "test.variable.light".into();
    color
        .capabilities
        .insert("supports_color".into(), json!(true));
    let color = rt
        .adopt_under(&color, "test.variable.light", None, None, None)
        .expect("adopts");
    let binding = rt.project.bindings_of(color.device).next().unwrap().id;
    assert!(
        rt.contract_of(binding)
            .expect("a resolved contract")
            .commands
            .iter()
            .any(|c| c == "set_color"),
        "a light told it has color cannot be asked for one",
    );

    // And the manifest's own claim survives underneath: the candidate answers for what varies
    // between units, not for everything.
    assert!(
        rt.contract_of(binding)
            .unwrap()
            .commands
            .iter()
            .any(|c| c == "set_level"),
        "`dimmer` is declared in the manifest and was dropped on the floor",
    );

    // The plain one on the same manifest, which is the whole point of doing this per device.
    let mut plain = a_light("Hall");
    plain.driver_id = "test.variable.light".into();
    let plain = rt
        .adopt_under(&plain, "test.variable.light", None, None, None)
        .expect("adopts");
    let binding = rt.project.bindings_of(plain.device).next().unwrap().id;
    assert!(
        !rt.contract_of(binding)
            .unwrap()
            .commands
            .iter()
            .any(|c| c == "set_color"),
        "every light on this manifest was offered color",
    );
}

/// Adding a television to a room gives the room somewhere for its picture to end up.
///
/// Not a convenience. Until this ran, `room_video_sink` was `None` for a room that had just
/// gained a set, so nothing in it was routable: the television's own controls worked perfectly
/// while the configurator drew "not connected" against every video source in the room, and the
/// room offered no channels at all. Adopting is the moment the assumption can be made, and it
/// is only ever filling in a choice nobody has made — see `Runtime::infer_room_endpoints`.
#[test]
fn adopting_a_television_gives_its_room_a_video_endpoint() {
    let mut rt = rt_with_virtual_drivers();
    let living = rt.project.add_room("living", "Living Room");

    let set = Candidate {
        label: "Television".into(),
        kind: "tv".into(),
        driver_id: "juno.virtual.tv".into(),
        verified: "test".into(),
        ..Default::default()
    };
    let adopted = rt
        .adopt_under(&set, "juno.virtual.tv", Some(living), None, None)
        .expect("adopts into the room");

    let sink = rt
        .room_video_sink(living)
        .expect("the room has a display now");
    assert_eq!(
        rt.project.binding(sink).map(|b| b.device),
        Some(adopted.device),
        "and it is the set that was just added",
    );
    // Sound ends at the television too, until something better arrives.
    assert_eq!(
        rt.project.room(living).and_then(|r| r.audio_sink),
        Some(sink),
        "a room with no receiver makes its noise through the screen",
    );

    // A receiver takes the sound and leaves the picture alone — the same rule, applied when the
    // room gains one rather than only when somebody opens the room's settings.
    let avr = Candidate {
        label: "Receiver".into(),
        kind: "receiver".into(),
        driver_id: "juno.virtual.receiver".into(),
        verified: "test".into(),
        ..Default::default()
    };
    rt.adopt_under(&avr, "juno.virtual.receiver", Some(living), None, None)
        .expect("adopts into the room");

    let audio = rt
        .project
        .room(living)
        .and_then(|r| r.audio_sink)
        .expect("the room still makes noise somewhere");
    assert_ne!(audio, sink, "the receiver is where the sound ends now");
    assert_eq!(
        rt.room_video_sink(living),
        Some(sink),
        "and the picture still ends at the television",
    );
}
