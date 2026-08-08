//! Turning what somebody said into one device.
//!
//! The case that prompted this: a Hue bridge names bulbs after the room with a number on the
//! end, so a foyer holds `Foyer 1`, `Guest 1`, `Office 1`, `Hallway 1` and five more ending in
//! `1`. Asking for `Foyer 1` — a name read straight off the screen — used to come back
//! "`1` could mean: …" and list all eight, because the room name was split off the front first
//! and the `1` left behind belongs to everything.

use driver_sdk::proxy::ProxyRegistry;
use junod::api::ai::{ResolveError, resolve_device};
use junod::runtime::Runtime;

fn rt() -> Runtime {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies parse"));
    junod::demo::load(&mut rt).expect("the virtual drivers load");
    rt
}

fn add(rt: &mut Runtime, room: u32, name: &str) -> u32 {
    let device = rt.add_device("juno.virtual.light", name).expect("adds");
    let bindings: Vec<u32> = rt.project.bindings_of(device).map(|b| b.id).collect();
    for b in &bindings {
        rt.project.assign(room, *b);
    }
    bindings[0]
}

/// A name given in full is that device, even when a room is called the first half of it.
#[test]
fn a_full_name_wins_over_the_room_hidden_inside_it() {
    let mut rt = rt();
    let foyer = rt.project.add_room("foyer", "Foyer");
    let wanted = add(&mut rt, foyer, "Foyer 1");
    for other in ["Guest 1", "Office 1", "Hallway 1", "Hue color lamp 1"] {
        add(&mut rt, foyer, other);
    }

    assert_eq!(
        resolve_device(&rt, "Foyer 1", Some(foyer)),
        Ok(wanted),
        "the bulb called `Foyer 1` is the one called `Foyer 1`",
    );
}

/// The same from another room. Naming something in full says where it is.
#[test]
fn a_full_name_works_from_anywhere_in_the_house() {
    let mut rt = rt();
    let foyer = rt.project.add_room("foyer", "Foyer");
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let wanted = add(&mut rt, foyer, "Foyer 1");
    add(&mut rt, foyer, "Guest 1");
    add(&mut rt, kitchen, "Kitchen 1");

    assert_eq!(resolve_device(&rt, "Foyer 1", Some(kitchen)), Ok(wanted));
}

/// The exact-match shortcut must not swallow a real ambiguity: two devices genuinely called
/// the same thing is still a question worth asking.
#[test]
fn two_devices_with_one_name_are_still_ambiguous() {
    let mut rt = rt();
    let foyer = rt.project.add_room("foyer", "Foyer");
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    add(&mut rt, foyer, "Ceiling Light");
    add(&mut rt, kitchen, "Ceiling Light");

    // From a room that holds neither, there is nothing to prefer and no answer to give.
    let hall = rt.project.add_room("hall", "Hall");
    assert!(
        matches!(
            resolve_device(&rt, "Ceiling Light", Some(hall)),
            Err(ResolveError::Ambiguous { .. })
        ),
        "two things called the same thing is a question, not a guess",
    );
}

/// And the room-name split still does its job when what follows it is a real name rather than
/// a leftover digit: "kitchen ceiling" said in the bedroom means the kitchen's.
#[test]
fn naming_a_room_still_scopes_the_search() {
    let mut rt = rt();
    let kitchen = rt.project.add_room("kitchen", "Kitchen");
    let bedroom = rt.project.add_room("bedroom", "Bedroom");
    let wanted = add(&mut rt, kitchen, "Ceiling");
    add(&mut rt, bedroom, "Lamp");

    assert_eq!(resolve_device(&rt, "kitchen ceiling", Some(bedroom)), Ok(wanted));
}

/// A bare number still has no good answer. Nothing is called `1`, so this stays the tie it
/// always was — the fix is about names given in full, not about making `1` mean something.
#[test]
fn a_bare_number_is_still_not_a_name() {
    let mut rt = rt();
    let foyer = rt.project.add_room("foyer", "Foyer");
    add(&mut rt, foyer, "Foyer 1");
    add(&mut rt, foyer, "Guest 1");

    assert!(
        matches!(resolve_device(&rt, "1", Some(foyer)), Err(_)),
        "`1` on its own names nothing",
    );
}
