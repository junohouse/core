//! Adopting without a room.
//!
//! Pairing a bridge and saying where its lights live are two different decisions. The person
//! in the loft with the phone knows a Hue bridge answered; they do not know which of its nine
//! bulbs is the landing one. Forcing a room at adopt time meant every bulb landed in whichever
//! room happened to be first in the list, and a wrong room is worse than no room — it looks
//! settled, so nobody goes back and fixes it.

use driver_sdk::host::Candidate;
use driver_sdk::proxy::ProxyRegistry;
use junod::runtime::Runtime;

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
