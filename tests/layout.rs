//! The house as a graph, on four houses.
//!
//! What is checked here is the thing an assistant gets wrong invisibly: not whether a route was
//! *found*, but whether it is the way somebody would actually walk. A route through a bathroom
//! to reach a bedroom is a passing test and a wrong house.
//!
//! Every assertion below is on a fixture from `junod::houses`, so the houses are under test too:
//! a door that does not lie on a wall panics while the fixture is being built.

use junod::houses;
use junod::layout::{self, Place, Step};
use junod::project::RoomId;
use junod::proxy::ProxyRegistry;
use junod::runtime::Runtime;

fn proxies() -> ProxyRegistry {
    ProxyRegistry::load_dir(std::path::Path::new("proxies")).expect("the proxy contracts load")
}

fn find(rt: &Runtime, title: &str) -> RoomId {
    rt.project
        .rooms
        .iter()
        .find(|r| r.title == title)
        .unwrap_or_else(|| {
            panic!(
                "no room called `{title}`. There is: {}",
                rt.project
                    .rooms
                    .iter()
                    .map(|r| r.title.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
        .id
}

/// A route named the way a person would say it, so a failure reads as a walk rather than as a
/// list of numbers.
fn walk(rt: &Runtime, from: &str, to: &str) -> Vec<String> {
    let layout = layout::of(&rt.project);
    let route = layout
        .route(Place::Room(find(rt, from)), Place::Room(find(rt, to)))
        .unwrap_or_else(|| panic!("no route from {from} to {to}"));
    route
        .iter()
        .map(|p| layout.node(*p).expect("a route only visits places").name.clone())
        .collect()
}

fn walks(rt: &Runtime, from: &str, to: &str) -> String {
    walk(rt, from, to).join(" → ")
}

// ---------------------------------------------------------------------------------- one floor

#[test]
fn every_house_is_drawable_and_joined_up() {
    // `finish` refuses a plan that fails `check`, so building at all proves the geometry. What
    // this adds is that nothing is marooned: a room drawn with no door is a plan somebody has
    // not finished, and in a fixture it is a typo that would silently weaken every other test.
    for name in houses::NAMES {
        let rt = houses::named(name, proxies()).unwrap_or_else(|e| panic!("{name}: {e}"));
        let stranded = layout::unreachable(&rt.project);
        assert!(stranded.is_empty(), "{name}: nothing joins {stranded:?}");
    }
}

#[test]
fn a_shared_wall_is_not_a_door() {
    let rt = houses::named("apartment", proxies()).unwrap();
    // The bathroom is an en-suite. It shares a three-metre wall with the kitchen, and the only
    // way between them is back out through the hall — which is the whole reason this house
    // exists. Derive adjacency from touching boxes instead and this route is two rooms long.
    assert_eq!(
        walks(&rt, "Kitchen", "Bathroom"),
        "Kitchen → Living Room → Hall → Bedroom → Bathroom"
    );
}

#[test]
fn a_front_door_joins_a_room_to_nothing() {
    let rt = houses::named("apartment", proxies()).unwrap();
    let plan = layout::of(&rt.project);
    let hall = plan.node(Place::Room(find(&rt, "Hall"))).unwrap();
    // Four openings touch the hall: three internal doors and the front door. Only the internal
    // ones are exits, or the layout would have the hall joined to the street.
    assert_eq!(hall.exits.len(), 2, "the hall's exits: {:?}", hall.exits);
}

#[test]
fn windows_come_off_the_plan_so_a_windowless_room_is_known() {
    let rt = houses::named("apartment", proxies()).unwrap();
    let plan = layout::of(&rt.project);
    assert_eq!(plan.node(Place::Room(find(&rt, "Hall"))).unwrap().windows, 0);
    assert_eq!(
        plan.node(Place::Room(find(&rt, "Living Room"))).unwrap().windows,
        2
    );
}

// ------------------------------------------------------------------------------- two and three

#[test]
fn a_route_upstairs_goes_by_the_stairs() {
    let rt = houses::named("house", proxies()).unwrap();
    assert_eq!(
        walks(&rt, "Kitchen", "Bedroom 1"),
        "Kitchen → Living Room → Hall → Landing → Bedroom 1"
    );
    // And the step onto the landing is a flight, not a doorway. A route that reads as all
    // doors is a route that has quietly lost the stairs.
    let plan = layout::of(&rt.project);
    let hall = plan.node(Place::Room(find(&rt, "Hall"))).unwrap();
    let up = hall
        .exits
        .iter()
        .find(|(_, step)| *step == Step::Up)
        .expect("the hall has stairs going up");
    assert_eq!(up.0, Place::Room(find(&rt, "Landing")));
}

#[test]
fn a_flight_is_a_way_up_from_below_and_down_from_above() {
    let rt = houses::named("house", proxies()).unwrap();
    let plan = layout::of(&rt.project);
    let landing = plan.node(Place::Room(find(&rt, "Landing"))).unwrap();
    assert!(
        landing
            .exits
            .iter()
            .any(|(p, s)| *p == Place::Room(find(&rt, "Hall")) && *s == Step::Down),
        "the landing's exits: {:?}",
        landing.exits
    );
}

#[test]
fn a_route_runs_through_scenery_nobody_automated() {
    let rt = houses::named("townhouse", proxies()).unwrap();
    // The top landing has no light and is not a room in the project. It is still the only way
    // to the loft room, and a graph built from project rooms alone reports no route at all.
    let plan = layout::of(&rt.project);
    let route = plan
        .route(
            Place::Room(find(&rt, "Kitchen")),
            Place::Room(find(&rt, "Bedroom 3")),
        )
        .expect("the loft room is reachable");
    let named: Vec<String> = route
        .iter()
        .map(|p| plan.node(*p).unwrap().name.clone())
        .collect();
    assert_eq!(
        named.join(" → "),
        "Kitchen → Entrance Hall → Landing → Top Landing → Bedroom 3"
    );
    assert!(
        matches!(route[3], Place::Drawn(_)),
        "the top landing is drawn, not a room: {:?}",
        route[3]
    );
}

#[test]
fn three_storeys_are_three_storeys() {
    let rt = houses::named("townhouse", proxies()).unwrap();
    assert_eq!(layout::of(&rt.project).levels(), vec![0, 1, 2]);
    // And the household's word for each floor is on the room, because "upstairs" is not a
    // number and the number is not what anybody says.
    let bed3 = rt.project.room(find(&rt, "Bedroom 3")).unwrap();
    assert_eq!(bed3.floor, "second floor");
}

// ------------------------------------------------------------------------------------- mansion

#[test]
fn the_back_stairs_are_the_short_way_and_are_taken() {
    let rt = houses::named("mansion", proxies()).unwrap();
    // Two ways from the utility to the back bedrooms: up the back stairs, or the length of the
    // gallery and up the main ones. Breadth-first has to find the short one.
    assert_eq!(
        walks(&rt, "Utility", "Bedroom 6"),
        "Utility → Back Landing → Corridor → Bedroom 6"
    );
    // From the drawing room at the other end of the house, the main stairs win instead.
    assert_eq!(
        walks(&rt, "Drawing Room", "Principal Bedroom"),
        "Drawing Room → Gallery → Entrance Hall → Main Landing → Corridor → Principal Bedroom"
    );
}

#[test]
fn a_room_off_another_room_is_not_off_the_corridor() {
    let rt = houses::named("mansion", proxies()).unwrap();
    // The dressing room is through the principal bedroom. An assistant that thinks otherwise
    // lights a corridor and leaves somebody in the dark in the room between.
    assert_eq!(
        walks(&rt, "Corridor", "Dressing Room"),
        "Corridor → Principal Bedroom → Dressing Room"
    );
}

#[test]
fn the_attic_is_reached_by_the_main_stairs_only() {
    let rt = houses::named("mansion", proxies()).unwrap();
    assert_eq!(
        walks(&rt, "Back Landing", "Guest Bedroom"),
        "Back Landing → Corridor → Main Landing → Attic Landing → Guest Bedroom"
    );
}

#[test]
fn a_route_to_where_you_already_are_is_one_room() {
    let rt = houses::named("mansion", proxies()).unwrap();
    assert_eq!(walk(&rt, "Kitchen", "Kitchen"), vec!["Kitchen"]);
}

// ------------------------------------------------------------------------------------ routes

#[test]
fn the_short_way_is_offered_first_and_the_long_way_is_still_offered() {
    let rt = houses::named("mansion", proxies()).unwrap();
    let plan = layout::of(&rt.project);
    let ways = plan.routes(
        Place::Room(find(&rt, "Utility")),
        Place::Room(find(&rt, "Principal Bedroom")),
        3,
    );
    assert_eq!(ways.len(), 2, "two ways up: the back stairs and the main ones");

    let named = |route: &layout::Route| {
        route
            .places
            .iter()
            .map(|p| plan.node(*p).unwrap().name.clone())
            .collect::<Vec<_>>()
            .join(" → ")
    };
    // The back stairs. Offering the length of the gallery first is how half the ground floor
    // gets lit for somebody going to bed.
    assert_eq!(named(&ways[0]), "Utility → Back Landing → Corridor → Principal Bedroom");
    // …and the other way is still there, because the reason to prefer it is not in the geometry.
    assert!(named(&ways[1]).contains("Entrance Hall"), "{}", named(&ways[1]));
    assert!(ways[0].places.len() < ways[1].places.len());
}

#[test]
fn a_flight_is_counted_as_a_flight() {
    let rt = houses::named("townhouse", proxies()).unwrap();
    let plan = layout::of(&rt.project);
    let ways = plan.routes(
        Place::Room(find(&rt, "Kitchen")),
        Place::Room(find(&rt, "Study")),
        1,
    );
    assert_eq!(ways[0].flights(), 2, "the top floor is two flights up");
    assert_eq!(ways[0].steps.len(), ways[0].places.len() - 1);
}

#[test]
fn a_detour_is_not_an_alternative() {
    let rt = houses::named("apartment", proxies()).unwrap();
    let plan = layout::of(&rt.project);
    // A flat laid out off one hall has exactly one way between any two rooms. Asking for four
    // must not manufacture three more by wandering.
    let ways = plan.routes(
        Place::Room(find(&rt, "Kitchen")),
        Place::Room(find(&rt, "Bathroom")),
        4,
    );
    assert_eq!(ways.len(), 1, "there is only one way across this flat");
}

#[test]
fn asking_for_a_route_to_an_unconnected_room_gets_none_rather_than_a_wrong_one() {
    let rt = houses::named("apartment", proxies()).unwrap();
    let mut project = rt.project.clone();
    // Take away the bathroom's only door. That is what an unfinished drawing looks like, and the
    // answer has to be "no way there" rather than the way it would be if the door existed —
    // because the second one gets walked.
    project.floorplan.openings.retain(|o| !(o.x > 5.5 && o.y > 4.0));
    let plan = layout::of(&project);
    let bathroom = Place::Room(find(&rt, "Bathroom"));
    let kitchen = Place::Room(find(&rt, "Kitchen"));
    assert!(plan.route(kitchen, bathroom).is_none(), "the door is gone");
    assert!(plan.routes(kitchen, bathroom, 2).is_empty());
}

#[test]
fn a_house_with_no_plan_has_no_layout_rather_than_a_wrong_one() {
    // The demo house is deliberately undrawn. Nothing here should invent a graph for it — an
    // assistant needs to fall back to naming rooms, not to a house it made up.
    let rt = junod::demo::house(proxies()).unwrap();
    assert!(layout::of(&rt.project).is_empty());
}
