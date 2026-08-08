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

    let bindings: Vec<u32> = rt.project.bindings_of(adopted.device).map(|b| b.id).collect();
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
        .adopt_under(&a_light("Counter"), "juno.virtual.light", Some(kitchen), None, None)
        .expect("adopts into a room");

    let bindings: Vec<u32> = rt.project.bindings_of(adopted.device).map(|b| b.id).collect();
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

/// An unplaced device is filed later by whoever knows where it goes — the same call the
/// configurator's drag and "Move to…" both make.
#[test]
fn an_unplaced_device_can_be_filed_afterwards() {
    let mut rt = rt_with_virtual_drivers();
    let hall = rt.project.add_room("hall", "Hall");

    let adopted = rt
        .adopt_under(&a_light("Landing"), "juno.virtual.light", None, None, None)
        .expect("adopts with no room");

    let bindings: Vec<u32> = rt.project.bindings_of(adopted.device).map(|b| b.id).collect();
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
