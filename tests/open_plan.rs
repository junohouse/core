//! Drawing a house that does not have walls where a plan expects them.
//!
//! A kitchen that flows into a living room is the normal way houses are built now, and it was
//! not drawable: the only two openings were a door and a window, so the choice was a solid wall
//! (false) or a doorway (also false). An archway and a half wall are what the space is actually
//! made of, and once they exist the plan can be *asked* which rooms are one space rather than
//! having somebody declare it — which is the whole reason to put the geometry in the controller.

use junod::floorplan::{Along, Floorplan, Handed, Item, ItemKind, Opening, OpeningKind, PlanRoom,
                       Shape, StairShape, Going, Cut};

fn room(id: &str, x: f64, w: f64) -> PlanRoom {
    PlanRoom {
        id: id.into(),
        name: id.into(),
        shape: Shape::Rect,
        x,
        y: 0.0,
        w,
        h: 4.0,
        cut: Cut { w: 0.5, h: 0.5 },
        turn: 0,
        room_id: None,
    }
}

/// An opening on the wall between two rooms that meet at `x`.
fn joining(id: &str, kind: OpeningKind, x: f64) -> Opening {
    Opening {
        id: id.into(),
        kind,
        x,
        y: 2.0,
        width: 2.4,
        along: Along::V,
        height: 0.0,
    }
}

/// Three rooms in a row: kitchen | dining | living, walls at x=4 and x=8.
fn terrace(joins: Vec<Opening>) -> Floorplan {
    let mut plan = Floorplan::default();
    plan.w = 12.0;
    plan.h = 4.0;
    plan.rooms = vec![room("kitchen", 0.0, 4.0), room("dining", 4.0, 4.0), room("living", 8.0, 4.0)];
    plan.openings = joins;
    plan
}

#[test]
fn an_archway_makes_two_rooms_one_space() {
    let plan = terrace(vec![joining("a1", OpeningKind::Archway, 4.0)]);
    assert!(plan.check().is_empty(), "{:?}", plan.check());
    assert_eq!(plan.open_spaces(), vec![vec!["kitchen".to_string(), "dining".to_string()]]);
}

/// A door is shut. Drawing one between the kitchen and the hall does not make them one room,
/// and if it did, every house would be a single space.
#[test]
fn a_door_joins_nothing() {
    let plan = terrace(vec![joining("d1", OpeningKind::Door, 4.0)]);
    assert!(plan.open_spaces().is_empty(), "a door is not an opening in this sense");
}

#[test]
fn a_window_between_rooms_joins_nothing_either() {
    let plan = terrace(vec![joining("w1", OpeningKind::Window, 4.0)]);
    assert!(plan.open_spaces().is_empty());
}

/// A half wall is a pony wall or the back of an island: you can see and hear across it.
#[test]
fn a_half_wall_makes_one_space_too() {
    let plan = terrace(vec![joining("h1", OpeningKind::HalfWall, 4.0)]);
    assert_eq!(plan.open_spaces(), vec![vec!["kitchen".to_string(), "dining".to_string()]]);
}

/// The case the whole thing is for: openness runs through. A kitchen open to a dining room that
/// is open to a living room is one space of three, not two spaces of two.
#[test]
fn openness_carries_across_a_middle_room() {
    let plan = terrace(vec![
        joining("a1", OpeningKind::Archway, 4.0),
        joining("a2", OpeningKind::HalfWall, 8.0),
    ]);
    // In the order the plan lists them, so a space reads left-to-right the way it is drawn.
    assert_eq!(
        plan.open_spaces(),
        vec![vec!["kitchen".to_string(), "dining".to_string(), "living".to_string()]],
    );
}

/// A room nobody is open to is not a space of one. The answer is about rooms that share a space.
#[test]
fn a_closed_room_is_not_reported_as_its_own_space() {
    let plan = terrace(vec![
        joining("a1", OpeningKind::Archway, 4.0),
        joining("d1", OpeningKind::Door, 8.0),
    ]);
    let spaces = plan.open_spaces();
    assert_eq!(spaces.len(), 1, "one space, not one per room");
    assert!(!spaces[0].contains(&"living".to_string()), "the living room is behind a door");
}

/// A half wall has a height and it has to be a half of one. Everything else does not.
#[test]
fn a_half_wall_is_checked_for_being_half_a_wall() {
    let mut plan = terrace(vec![joining("h1", OpeningKind::HalfWall, 4.0)]);
    plan.openings[0].height = 1.1;
    assert!(plan.check().is_empty(), "a pony wall is about 1.1 m");

    plan.openings[0].height = 2.4;
    assert!(!plan.check().is_empty(), "a half wall at 2.4 m is a wall");

    let mut plan = terrace(vec![joining("d1", OpeningKind::Door, 4.0)]);
    plan.openings[0].height = 1.1;
    assert!(!plan.check().is_empty(), "only a half wall has a height");
}

// ---------------------------------------------------------------------------- stairs

fn flight(stair: StairShape, landing: f64) -> Floorplan {
    let mut plan = Floorplan::default();
    plan.items = vec![Item {
        id: "s1".into(),
        kind: ItemKind::Stairs,
        x: 1.0,
        y: 1.0,
        w: 1.0,
        h: 3.0,
        turn: 0,
        steps: 13,
        going: Going::Up,
        stair,
        handed: Handed::Right,
        landing,
    }];
    plan
}

/// Real stairwells turn. A straight run is what fits when the wall is long enough, and often
/// it is not.
#[test]
fn a_flight_can_turn_at_a_landing() {
    let plan = flight(StairShape::L, 0.5);
    assert!(plan.check().is_empty(), "{:?}", plan.check());
}

/// A landing at the very end is not a turn — it is a straight run with a step off the side, and
/// it draws as a flight with nothing on one arm.
#[test]
fn a_landing_at_the_end_of_the_run_is_refused() {
    assert!(!flight(StairShape::L, 0.95).check().is_empty());
    assert!(!flight(StairShape::L, 0.05).check().is_empty());
}

/// A plan drawn before any of this existed is still a plan, describing exactly what it did
/// then: a straight flight, and openings with no height.
#[test]
fn a_plan_from_before_these_existed_still_loads() {
    let older = r#"{
      "w": 10, "h": 8, "wall": 0.1,
      "rooms": [{"id":"r1","name":"Kitchen","shape":"rect","x":0,"y":0,"w":4,"h":4,
                 "cut":{"w":0.5,"h":0.5},"turn":0}],
      "openings": [{"id":"o1","kind":"door","x":4,"y":2,"width":0.9,"along":"v"}],
      "items": [{"id":"i1","kind":"stairs","x":5,"y":1,"w":1,"h":3,
                 "turn":0,"steps":13,"going":"up"}]
    }"#;
    let plan: Floorplan = serde_json::from_str(older).expect("an older plan still parses");
    assert!(plan.check().is_empty(), "{:?}", plan.check());
    assert_eq!(plan.items[0].stair, StairShape::Straight, "it was a straight flight, and is");
    assert_eq!(plan.openings[0].height, 0.0);
    assert!(plan.open_spaces().is_empty());
}
