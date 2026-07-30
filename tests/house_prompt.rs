//! What the model is actually handed, and what it costs.
//!
//! The prompt is the assistant's whole world, and it is the one artefact in this repo with no
//! compiler checking it. These tests read it the way the model does — as text — and assert the
//! two things that go wrong silently: that a fact the assistant needs is *in* there, and that
//! carrying the whole house has not quietly become unaffordable.
//!
//! Budgets are in characters, not tokens, because characters are what this can count exactly.
//! A quarter of the character count is a decent estimate of the tokens; the point of a budget is
//! to fail when something doubles, not to be precise.

use junod::ai::{self, Daypart};
use junod::houses;
use junod::project::RoomId;
use junod::proxy::ProxyRegistry;
use junod::runtime::Runtime;

fn proxies() -> ProxyRegistry {
    ProxyRegistry::load_dir(std::path::Path::new("proxies")).expect("the proxy contracts load")
}

fn built(name: &str) -> Runtime {
    houses::named(name, proxies()).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn room(rt: &Runtime, title: &str) -> RoomId {
    rt.project
        .rooms
        .iter()
        .find(|r| r.title == title)
        .unwrap_or_else(|| panic!("no room called `{title}`"))
        .id
}

/// The house description alone, without the rules above it.
fn house(rt: &Runtime, from: &str) -> String {
    ai::house_digest(rt, Some(room(rt, from)))
}

/// The line a room's own entry is on — its name, exits and windows, without its devices.
///
/// Matched on the whole name rather than a prefix, or looking for `Bedroom` in a house with a
/// `Bedroom 1` in it finds the wrong room and the assertion passes for the wrong reason.
fn line_for(text: &str, room: &str) -> String {
    text.lines()
        .find(|l| {
            l.strip_prefix(room)
                .is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric()))
        })
        .unwrap_or_else(|| panic!("no line for `{room}` in:\n{text}"))
        .to_string()
}

// ------------------------------------------------------------------------------ what it contains

#[test]
fn a_room_says_what_it_opens_onto() {
    let rt = built("apartment");
    let text = house(&rt, "Hall");
    // This is the fact the assistant never had: not that a bedroom exists, but that it is
    // through that door and the bathroom is beyond it.
    assert_eq!(
        line_for(&text, "Hall"),
        "Hall (also: hallway, entry) — YOU ARE HERE — through to Living Room, Bedroom — no window"
    );
    assert_eq!(
        line_for(&text, "Bedroom"),
        "Bedroom (also: main bedroom, master) — through to Hall, Bathroom"
    );
}

#[test]
fn the_room_you_are_in_is_marked_and_only_that_one() {
    let rt = built("apartment");
    let text = house(&rt, "Kitchen");
    assert_eq!(text.matches("YOU ARE HERE").count(), 1);
    assert!(line_for(&text, "Kitchen").contains("YOU ARE HERE"));
}

#[test]
fn stairs_read_as_stairs_and_not_as_a_doorway() {
    let rt = built("house");
    let text = house(&rt, "Hall");
    assert!(
        line_for(&text, "Hall").contains("up to Landing"),
        "{}",
        line_for(&text, "Hall")
    );
    assert!(
        line_for(&text, "Landing").contains("down to Hall"),
        "{}",
        line_for(&text, "Landing")
    );
}

#[test]
fn every_storey_is_named_the_way_the_household_names_it() {
    let rt = built("townhouse");
    let text = house(&rt, "Kitchen");
    for heading in ["GROUND FLOOR", "FIRST FLOOR", "SECOND FLOOR"] {
        assert!(text.contains(heading), "no `{heading}` in:\n{text}");
    }
}

#[test]
fn one_storey_gets_no_storey_headings() {
    // A flat is not "the ground floor of a flat". Headings on a single-storey house are noise
    // that every turn pays for.
    let text = house(&built("apartment"), "Hall");
    assert!(!text.contains("GROUND FLOOR"), "{text}");
}

#[test]
fn scenery_says_there_is_nothing_in_it() {
    let rt = built("townhouse");
    let text = house(&rt, "Bedroom 3");
    // The top landing is on the route and has no light. An assistant that assumes otherwise
    // will say it lit the way upstairs.
    assert!(
        text.contains("Top Landing — through to Bedroom 3, Shower Room, Study — down to Landing"),
        "{text}"
    );
    assert!(text.contains("drawn only — nothing here to control"), "{text}");
}

#[test]
fn a_device_carries_its_state_and_what_it_takes() {
    let rt = built("apartment");
    let text = house(&rt, "Hall");
    let lamp = text
        .lines()
        .find(|l| l.contains("Bedside Lamp"))
        .expect("the bedside lamp is in the house");
    assert!(lamp.contains("— light —"), "{lamp}");
    assert!(lamp.contains("off"), "{lamp}");
    // Ranges, and in a room that is not the one being spoken in: a house where only the current
    // room lists commands reads as a house where the others cannot do those things.
    assert!(lamp.contains("set_level(level=0-100"), "{lamp}");
}

#[test]
fn a_windowless_room_is_the_only_kind_that_says_so() {
    let rt = built("apartment");
    let text = house(&rt, "Hall");
    assert!(line_for(&text, "Hall").contains("no window"));
    assert!(!line_for(&text, "Living Room").contains("no window"));
}

#[test]
fn a_house_with_no_plan_says_so_rather_than_inventing_doors() {
    let rt = junod::demo::house(proxies()).unwrap();
    let text = ai::house_digest(&rt, Some(room(&rt, "Kitchen")));
    assert!(text.contains("No plan has been drawn"), "{text}");
    // And it still names every room, which is what it could always do.
    assert!(text.contains("Living Room (also: lounge, front room)"), "{text}");
    assert!(text.contains("Devices:"), "{text}");
}

// ------------------------------------------------------------------------------------- what it costs

/// The measured size of each house's prompt, and the ceiling it must stay under.
///
/// These are deliberately close to the real numbers. A budget with room to spare in it does not
/// fail when somebody doubles the description, which is the only thing it is for.
const BUDGETS: &[(&str, usize)] = &[
    ("apartment", 4_000),
    ("house", 7_000),
    ("townhouse", 8_000),
    ("mansion", 20_000),
];

#[test]
fn carrying_the_whole_house_stays_affordable() {
    for (name, ceiling) in BUDGETS {
        let rt = built(name);
        let first = rt.project.rooms.first().expect("a house has rooms").id;
        let whole = ai::system_prompt(&rt, Some(first), Some(Daypart::Night));
        let described = ai::house_digest(&rt, Some(first));
        println!(
            "{name:<10} whole prompt {:>6} chars (~{:>5} tokens) — the house itself {:>6} \
             (~{:>5}) — {} rooms",
            whole.len(),
            whole.len() / 4,
            described.len(),
            described.len() / 4,
            rt.project.rooms.len(),
        );
        assert!(
            described.len() < *ceiling,
            "{name}: the house description is {} chars, over its {ceiling} budget",
            described.len()
        );
    }
}

#[test]
fn the_rules_above_the_house_are_the_same_for_every_house() {
    // The prompt's cached prefix is worth keeping, and it is only a prefix if it is identical.
    // A rule that interpolated anything about the house would silently end that.
    let cut = |p: String| p.split("\n\nTHE HOUSE").next().unwrap_or_default().to_string();
    let a = cut(ai::system_prompt(&built("apartment"), None, None));
    let b = cut(ai::system_prompt(&built("mansion"), None, None));
    assert_eq!(a, b);
    assert!(a.len() > 5_000, "the rules went missing: {} chars", a.len());
}
