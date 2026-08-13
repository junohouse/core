//! Drawing a house that does not have walls where a plan expects them.
//!
//! A kitchen that flows into a living room is the normal way houses are built now, and it was
//! not drawable: the only two openings were a door and a window, so the choice was a solid wall
//! (false) or a doorway (also false). An archway and a half wall are what the space is actually
//! made of, and once they exist the plan can be *asked* which rooms are one space rather than
//! having somebody declare it — which is the whole reason to put the geometry in the controller.

use driver_sdk::proxy::ProxyRegistry;
use junod::floorplan::{
    Along, Coverage, CoverageKind, Cut, Floorplan, Going, Handed, Item, ItemKind, On, Opening,
    OpeningKind, PlanRoom, Pose, Shape, StairShape, Storey,
};
use junod::runtime::Runtime;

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

/// Three rooms in a row: kitchen | dining | living, walls at x=4 and x=8. All on the ground.
fn terrace(joins: Vec<Opening>) -> Floorplan {
    let mut plan = Floorplan::default();
    plan.w = 12.0;
    plan.h = 4.0;
    plan.storeys[0].rooms = vec![
        room("kitchen", 0.0, 4.0),
        room("dining", 4.0, 4.0),
        room("living", 8.0, 4.0),
    ];
    plan.storeys[0].openings = joins;
    plan
}

#[test]
fn an_archway_makes_two_rooms_one_space() {
    let plan = terrace(vec![joining("a1", OpeningKind::Archway, 4.0)]);
    assert!(plan.check().is_empty(), "{:?}", plan.check());
    assert_eq!(
        plan.open_spaces(),
        vec![vec!["kitchen".to_string(), "dining".to_string()]]
    );
}

/// A door is shut. Drawing one between the kitchen and the hall does not make them one room,
/// and if it did, every house would be a single space.
#[test]
fn a_door_joins_nothing() {
    let plan = terrace(vec![joining("d1", OpeningKind::Door, 4.0)]);
    assert!(
        plan.open_spaces().is_empty(),
        "a door is not an opening in this sense"
    );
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
    assert_eq!(
        plan.open_spaces(),
        vec![vec!["kitchen".to_string(), "dining".to_string()]]
    );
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
        vec![vec![
            "kitchen".to_string(),
            "dining".to_string(),
            "living".to_string()
        ]],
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
    assert!(
        !spaces[0].contains(&"living".to_string()),
        "the living room is behind a door"
    );
}

/// A half wall has a height and it has to be a half of one. Everything else does not.
#[test]
fn a_half_wall_is_checked_for_being_half_a_wall() {
    let mut plan = terrace(vec![joining("h1", OpeningKind::HalfWall, 4.0)]);
    plan.storeys[0].openings[0].height = 1.1;
    assert!(plan.check().is_empty(), "a pony wall is about 1.1 m");

    plan.storeys[0].openings[0].height = 2.4;
    assert!(!plan.check().is_empty(), "a half wall at 2.4 m is a wall");

    let mut plan = terrace(vec![joining("d1", OpeningKind::Door, 4.0)]);
    plan.storeys[0].openings[0].height = 1.1;
    assert!(!plan.check().is_empty(), "only a half wall has a height");
}

// ---------------------------------------------------------------------------- storeys

/// The rooms of a terrace, stacked instead of laid out: a kitchen on the ground and a bedroom
/// directly above it, both with an archway on the same wall.
///
/// Nothing joins them. Two rooms whose boxes overlap on the page are one above the other, not
/// next to each other — and if openness carried between floors, a house with a landing would
/// come back as one space and "the lights in here" would mean the whole building.
#[test]
fn an_archway_does_not_join_two_floors() {
    let mut plan = Floorplan::default();
    plan.w = 12.0;
    plan.h = 4.0;
    plan.storeys[0].rooms = vec![room("kitchen", 0.0, 4.0)];
    plan.storeys[0].openings = vec![joining("a1", OpeningKind::Archway, 4.0)];
    plan.storeys.push(Storey {
        id: "1".into(),
        name: "First".into(),
        level: 1,
        ceiling_height: 0.0,
        elevation: None,
        rooms: vec![room("bedroom", 0.0, 4.0)],
        openings: vec![joining("a2", OpeningKind::Archway, 4.0)],
        items: Vec::new(),
    });

    assert!(plan.check().is_empty(), "{:?}", plan.check());
    assert!(
        plan.open_spaces().is_empty(),
        "one room on each floor is one room, twice"
    );
}

/// And a storey's own openings still join its own rooms, with the answer flat because a room id
/// is unique across the building.
#[test]
fn each_floor_reports_its_own_spaces() {
    let mut plan = terrace(vec![joining("a1", OpeningKind::Archway, 4.0)]);
    plan.storeys.push(Storey {
        id: "1".into(),
        name: "First".into(),
        level: 1,
        ceiling_height: 0.0,
        elevation: None,
        rooms: vec![room("bed1", 0.0, 4.0), room("bed2", 4.0, 4.0)],
        openings: vec![joining("a2", OpeningKind::HalfWall, 4.0)],
        items: Vec::new(),
    });

    assert_eq!(
        plan.open_spaces(),
        vec![
            vec!["kitchen".to_string(), "dining".to_string()],
            vec!["bed1".to_string(), "bed2".to_string()],
        ],
        "floor by floor, in the order the building is stacked in the document",
    );
}

// ---------------------------------------------------------------------------- next to

/// The terrace, with each shape linked to a core room of the same name — which is what makes the
/// drawing answerable in the language the rest of the house speaks.
fn wired(joins: Vec<Opening>) -> Runtime {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"));
    let mut plan = terrace(joins);
    for shape in &mut plan.storeys[0].rooms {
        shape.room_id = Some(rt.project.add_room(&shape.id, &shape.name));
    }
    rt.project.floorplan = plan;
    rt
}

fn id_of(rt: &Runtime, key: &str) -> junod::house::project::RoomId {
    rt.project
        .rooms
        .iter()
        .find(|r| r.key == key)
        .expect("a room by that name")
        .id
}

/// `open_spaces` answers "what am I standing in"; this is the other half, and the half a model
/// needs. A door does not make two rooms one space and it is still the fact that you can walk
/// from one to the other, which is exactly what the open-plan reading throws away.
#[test]
fn next_to_names_the_rooms_and_what_is_between() {
    let rt = wired(vec![
        joining("a1", OpeningKind::Archway, 4.0),
        joining("d1", OpeningKind::Door, 8.0),
    ]);
    let (kitchen, dining, living) = (
        id_of(&rt, "kitchen"),
        id_of(&rt, "dining"),
        id_of(&rt, "living"),
    );

    // The middle room sees both walls, each with what is actually in it.
    assert_eq!(
        rt.next_to(dining),
        (
            vec![(kitchen, OpeningKind::Archway), (living, OpeningKind::Door)],
            vec![]
        ),
    );
    // And the ends see one each, so the relation is not being reported one way only.
    assert_eq!(rt.next_to(kitchen).0, vec![(dining, OpeningKind::Archway)]);
    assert_eq!(rt.next_to(living).0, vec![(dining, OpeningKind::Door)]);

    // An opening on a wall with nothing on the other side of it is the outdoors. There is
    // nowhere else in the system that says a room has daylight.
    let rt = wired(vec![joining("w1", OpeningKind::Window, 0.0)]);
    assert_eq!(
        rt.next_to(id_of(&rt, "kitchen")),
        (vec![], vec![OpeningKind::Window])
    );

    // A house nobody has drawn says nothing, rather than saying it does not know.
    let rt = wired(vec![]);
    assert_eq!(rt.next_to(id_of(&rt, "kitchen")), (vec![], vec![]));
}

/// A kitchen and the bedroom directly above it are drawn on the same square of the page and are
/// not next to each other. If they were, "the lights in here" would eventually mean the lights
/// upstairs — and the plan would be lying about the one thing it exists to say.
#[test]
fn two_rooms_stacked_on_different_floors_are_not_next_to_each_other() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"));
    let mut plan = Floorplan::default();
    plan.w = 12.0;
    plan.h = 4.0;
    let mut ground = room("kitchen", 0.0, 4.0);
    let mut first = room("bedroom", 0.0, 4.0);
    let (kitchen, bedroom) = (
        rt.project.add_room("kitchen", "Kitchen"),
        rt.project.add_room("bedroom", "Bedroom"),
    );
    ground.room_id = Some(kitchen);
    first.room_id = Some(bedroom);
    plan.storeys[0].rooms = vec![ground];
    // The same archway on the same wall, one floor up. Nothing about the page can tell them
    // apart; only the storey can.
    plan.storeys[0].openings = vec![joining("a1", OpeningKind::Archway, 4.0)];
    plan.storeys.push(Storey {
        id: "1".into(),
        name: "First".into(),
        level: 1,
        ceiling_height: 0.0,
        elevation: None,
        rooms: vec![first],
        openings: vec![joining("a2", OpeningKind::Archway, 4.0)],
        items: Vec::new(),
    });
    rt.project.floorplan = plan;

    assert!(
        rt.project.floorplan.check().is_empty(),
        "{:?}",
        rt.project.floorplan.check()
    );
    // Each archway touches one room on its own floor, so each room has an outside wall and no
    // neighbour. What it must not have is the other one.
    assert_eq!(
        rt.next_to(kitchen).0,
        vec![],
        "the bedroom is above, not beside"
    );
    assert_eq!(rt.next_to(bedroom).0, vec![]);
}

// ---------------------------------------------------------------------------- stairs

fn flight(stair: StairShape, landing: f64) -> Floorplan {
    let mut plan = Floorplan::default();
    plan.storeys[0].items = vec![Item {
        id: "s1".into(),
        kind: ItemKind::Stairs,
        name: String::new(),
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
    let ground = &plan.storeys[0];
    assert_eq!(
        ground.items[0].stair,
        StairShape::Straight,
        "it was a straight flight, and is"
    );
    assert_eq!(ground.openings[0].height, 0.0);
    assert!(plan.open_spaces().is_empty());
}

/// A serving hatch beside a door is one wall, and the word for that wall is "door" — you can
/// walk through it. Which of the two the installer happened to draw first must not decide the
/// answer, and while the pick was `is_open` it did: neither a door nor a window is open by that
/// reading, so the first one in the array won and a kitchen with a hatch was reported to the
/// model as having no way into the dining room.
#[test]
fn a_wall_carrying_a_hatch_and_a_door_is_reported_as_a_door() {
    let hatch = Opening {
        y: 0.8,
        ..joining("w1", OpeningKind::Window, 4.0)
    };
    let door = Opening {
        y: 3.2,
        ..joining("d1", OpeningKind::Door, 4.0)
    };

    for drawn in [vec![hatch.clone(), door.clone()], vec![door, hatch]] {
        let rt = wired(drawn);
        let (kitchen, dining) = (id_of(&rt, "kitchen"), id_of(&rt, "dining"));
        assert_eq!(
            rt.next_to(kitchen).0,
            vec![(dining, OpeningKind::Door)],
            "the wall is named by the most open thing in it, not the first one drawn",
        );
    }
}

/// The inner wall of an L touches only the room drawn in the bite, because `touches` reads
/// bounding boxes and that wall is nowhere near the L's own frame. Called the outdoors, it told
/// the model a study has a door to the garden when it opens into the living room — a positive
/// wrong claim where the old behaviour was silence.
#[test]
fn a_door_on_the_inner_wall_of_an_l_is_not_called_the_outdoors() {
    // An 8 x 8 L with the top-right quarter bitten out, and a study drawn in the bite. The one
    // real wall between them is the L's inner segment at x = 4.
    let living = PlanRoom {
        shape: Shape::L,
        w: 8.0,
        h: 8.0,
        ..room("living", 0.0, 8.0)
    };
    let study = room("study", 4.0, 4.0);

    let mut plan = Floorplan::default();
    plan.w = 12.0;
    plan.h = 9.0;
    plan.storeys[0].rooms = vec![living, study];
    plan.storeys[0].openings = vec![joining("d1", OpeningKind::Door, 4.0)];
    assert!(plan.check().is_empty(), "{:?}", plan.check());
    assert!(plan.neighbours().is_empty(), "{:?}", plan.neighbours());

    // And a door on a wall that really is outside still says so, or the guard would have bought
    // the silence by throwing away the daylight with it.
    plan.storeys[0].openings = vec![joining("d2", OpeningKind::Door, 0.0)];
    assert_eq!(plan.neighbours(), vec![("living", None, OpeningKind::Door)]);
}

/// Three rooms meet at a corner and an archway is drawn there. `windows(2)` gave two of the
/// three pairs, and which two depended on the order the rooms sat in the document — so
/// reordering the array changed which rooms the model was told are next to each other, silently.
#[test]
fn three_rooms_at_one_corner_are_three_pairs_however_they_are_listed() {
    let at = |id: &str, x: f64, y: f64| PlanRoom {
        y,
        ..room(id, x, 4.0)
    };
    let (a, b, c) = (at("a", 0.0, 0.0), at("b", 4.0, 0.0), at("c", 0.0, 4.0));

    let pairs = |rooms: Vec<PlanRoom>| {
        let mut plan = Floorplan::default();
        plan.w = 8.0;
        plan.h = 8.0;
        plan.storeys[0].rooms = rooms;
        plan.storeys[0].openings = vec![Opening {
            y: 4.0,
            ..joining("a1", OpeningKind::Archway, 4.0)
        }];
        assert!(plan.check().is_empty(), "{:?}", plan.check());
        let mut named: Vec<String> = plan
            .neighbours()
            .into_iter()
            .map(|(l, r, _)| {
                let mut two = [l, r.expect("two rooms, not the outdoors")];
                two.sort_unstable();
                two.join("-")
            })
            .collect();
        named.sort();
        // And the open-plan reading is the same three rooms in one space whatever the order,
        // which is why the differential fuzz over `open_spaces` never saw any of this.
        assert_eq!(plan.open_spaces().len(), 1);
        named
    };

    let want = vec!["a-b".to_string(), "a-c".to_string(), "b-c".to_string()];
    assert_eq!(pairs(vec![a.clone(), b.clone(), c.clone()]), want);
    assert_eq!(pairs(vec![a.clone(), c.clone(), b.clone()]), want);
    assert_eq!(pairs(vec![b, a, c]), want);
}

// ------------------------------------------------------------------ what a rule actually reaches

/// The terrace, wired, with one device standing in the middle of the dining room.
///
/// A `range` of zero is a device somebody placed and never said what it can see. That is a
/// different thing from one nobody placed at all, and the preview has a different warning for
/// each, because the two are fixed in different places.
fn holding(kind: &str, name: &str, joins: Vec<Opening>, range: f64) -> (Runtime, u32) {
    let mut rt = wired(joins);
    let (_, binding) = rt.project.install_node("test.node", name, kind, 0);
    rt.project.assign(id_of(&rt, "dining"), binding);
    rt.project.floorplan.placement.devices.insert(
        binding,
        On {
            storey: "0".into(),
            at: Pose {
                x: 6.0,
                y: 2.0,
                height: 2.4,
                heading_deg: 0.0,
                coverage: (range > 0.0).then_some(Coverage {
                    kind: CoverageKind::Omni,
                    range,
                    beam_deg: 100.0,
                }),
            },
        },
    );
    assert!(
        rt.project.floorplan.check().is_empty(),
        "{:?}",
        rt.project.floorplan.check()
    );
    (rt, binding)
}

fn when(binding: u32) -> serde_json::Value {
    serde_json::json!({ "trigger": [{ "binding": binding }], "action": [] })
}

fn messages(preview: &serde_json::Value) -> Vec<String> {
    preview["findings"]
        .as_array()
        .expect("findings is a list")
        .iter()
        .map(|f| f["message"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// The whole point of drawing coverage: a sensor in the dining room of an open-plan kitchen sees
/// the kitchen too, so a rule written on it changes a room it is not filed under.
///
/// Both halves are load-bearing. The archway is what widens it — take it away and the same sensor
/// at the same range reports only the room it stands in, because a floorplan has no wall objects
/// and the open-plan reading is what stands in for them.
#[test]
fn a_sensor_reports_every_room_its_coverage_reaches() {
    let open = vec![joining("a1", OpeningKind::Archway, 4.0)];
    let (rt, sensor) = holding("sensor", "Dining Motion", open, 6.0);
    let preview = junod::house::insight::preview(&rt, &when(sensor));

    assert_eq!(preview["ok"], serde_json::json!(true));
    assert_eq!(
        preview["observed_spaces"],
        serde_json::json!(["dining", "kitchen"])
    );
    assert_eq!(preview["illuminated_spaces"], serde_json::json!([]));
    assert!(messages(&preview).is_empty(), "{:?}", messages(&preview));

    // The living room's centre is the same 4 m away and behind a wall, so a range on its own was
    // never the answer.
    let (walled, sensor) = holding("sensor", "Dining Motion", vec![], 6.0);
    let preview = junod::house::insight::preview(&walled, &when(sensor));
    assert_eq!(preview["observed_spaces"], serde_json::json!(["dining"]));
}

/// The two states in which a rule looks finished and reaches nothing. Neither is visible anywhere
/// else in the system, and they are the useful half of the whole preview.
#[test]
fn a_trigger_nobody_placed_and_a_sensor_nobody_gave_a_range_are_different_complaints() {
    let (mut rt, sensor) = holding("sensor", "Dining Motion", vec![], 6.0);
    rt.project.floorplan.placement.devices.remove(&sensor);
    let preview = junod::house::insight::preview(&rt, &when(sensor));
    assert_eq!(
        messages(&preview),
        vec!["Dining Motion is a trigger but has no place on the floorplan."],
    );
    assert_eq!(preview["observed_spaces"], serde_json::json!([]));

    let (rt, sensor) = holding("sensor", "Dining Motion", vec![], 0.0);
    let preview = junod::house::insight::preview(&rt, &when(sensor));
    assert_eq!(
        messages(&preview),
        vec!["Dining Motion has no configured detection coverage."]
    );
}

/// The finding that needs both halves of a rule: the sensor watches two rooms and the light lights
/// one, so somebody walks into the kitchen and stands in the dark.
#[test]
fn a_light_that_misses_a_room_the_sensor_watches_is_reported() {
    let open = vec![joining("a1", OpeningKind::Archway, 4.0)];
    let (mut rt, sensor) = holding("sensor", "Dining Motion", open, 6.0);
    let (_, lamp) = rt
        .project
        .install_node("test.node", "Dining Lamp", "light", 0);
    rt.project.assign(id_of(&rt, "dining"), lamp);
    rt.project.floorplan.placement.devices.insert(
        lamp,
        On {
            storey: "0".into(),
            at: Pose {
                x: 6.0,
                y: 2.0,
                height: 2.4,
                heading_deg: 0.0,
                // Short enough to stay in the room it hangs in.
                coverage: Some(Coverage {
                    kind: CoverageKind::Omni,
                    range: 2.0,
                    beam_deg: 100.0,
                }),
            },
        },
    );

    let doc = serde_json::json!({
        "trigger": [{ "binding": sensor }],
        "action": [{ "kind": "device", "binding": lamp }],
    });
    let preview = junod::house::insight::preview(&rt, &doc);
    assert_eq!(preview["illuminated_spaces"], serde_json::json!(["dining"]));
    assert_eq!(
        messages(&preview),
        vec!["The controlled lights do not cover every space the triggering sensor observes."],
    );
    assert_eq!(
        preview["findings"][0]["spaces"],
        serde_json::json!(["kitchen"])
    );

    // A room action is every light in the room, and a preview that did not expand it would report
    // nothing for a rule written the way people write them.
    let doc = serde_json::json!({
        "trigger": [{ "binding": sensor }],
        "action": [{ "kind": "room", "room": id_of(&rt, "dining") }],
    });
    assert_eq!(
        junod::house::insight::preview(&rt, &doc)["illuminated_spaces"],
        serde_json::json!(["dining"]),
    );
}

/// A house nobody has drawn says so once, as information, and reaches nothing. A warning per
/// device would be forty complaints about one absence, and the absence is not a fault.
#[test]
fn an_undrawn_house_says_so_rather_than_warning_about_every_device() {
    let mut rt = Runtime::new(ProxyRegistry::bundled().expect("bundled proxies load"));
    let (_, sensor) = rt
        .project
        .install_node("test.node", "Dining Motion", "sensor", 0);
    let preview = junod::house::insight::preview(&rt, &when(sensor));
    assert_eq!(preview["ok"], serde_json::json!(true));
    assert_eq!(preview["observed_spaces"], serde_json::json!([]));
    assert_eq!(preview["findings"][0]["level"], serde_json::json!("info"));
}
