//! Reading a world model into the floorplan, once, on the way in.
//!
//! There were two drawings of the same house: [`crate::floorplan`] and [`crate::world`]. The
//! floorplan is the one that stays — behaviour hangs off it, and its shapes are parameters
//! rather than the free polygons whose corners drift out of square the first time somebody
//! drags one. But a controller may already hold a populated world model in its project
//! document, and a build that simply stopped reading the field would delete it on the next
//! request that changed anything.
//!
//! So this fold runs where a project arrives — see `Runtime::replace_project`, the one funnel
//! both a restore and an import come through — and it obeys one rule: **anything that cannot be
//! represented is named and counted in the report, never quietly dropped.** The report reaches
//! the installer the way every other restore problem does.
//!
//! # This file is temporary and should be deleted, not maintained
//!
//! It exists for one release, so that an upgrade does not lose a house. When
//! [`crate::world`] goes, so does this and the `world` field on the project — at which point a
//! controller upgrading across both changes loses whatever it had, which is the ordinary cost
//! of a migration nobody ran.

use crate::floorplan::{
    Along, CEILING_MAX, CEILING_MIN, Coverage, CoverageKind, Cut, Going, HALF_WALL_MAX,
    HALF_WALL_MIN, Item, ItemKind, MAX_PLAN, MIN_ITEM, MIN_PLAN, MIN_ROOM, On, Opening,
    OpeningKind, PlanRoom, Pose, Rect, Shape, StairShape, Storey,
};
use crate::house::project::Project;
use crate::world::{BoundaryKind, ConnectorKind, Floor, Point, WorldModel};
use std::collections::BTreeSet;

/// Nothing left to fold. Also what decides whether the legacy field is still written — see the
/// `world` field on [`Project`].
pub fn nothing_in_it(world: &WorldModel) -> bool {
    world.floors.is_empty() && world.placements.is_empty()
}

/// Fold this project's world model into its floorplan, and say what happened.
///
/// Empty when there was nothing to fold, which is every project written since. Otherwise the
/// first line is what came across and the rest is what did not, one line per thing, named.
///
/// The world model is cleared when it has been folded, which is what "the floorplan is the one
/// document" means in practice: the field then serialises away and the next save is written
/// without it. It is deliberately **kept** in the one case the fold refuses — a project that has
/// both a world model and a drawn floorplan — because dropping it there would lose a house to
/// make a rule tidy, and the report tells the installer what to do about it.
pub fn fold(project: &mut Project) -> Vec<String> {
    let world = std::mem::take(&mut project.world);
    if nothing_in_it(&world) {
        return Vec::new();
    }
    let mut report = Vec::new();

    // Two drawings of one house, and no way to tell whether they are the same house drawn twice
    // or two halves of it. Folding would put every room on the page a second time, and there is
    // no undo for a plan — nothing journals a plan edit.
    if !project.floorplan.is_empty() {
        project.world = world;
        report.push(format!(
            "this project has both a drawn floorplan and a world model of {} floor(s) and {} \
             placed device(s), so the world model was left alone rather than folded in and drawn \
             over the top of it. It is still readable at `GET /world-model`; copy what is missing \
             onto the plan, because the world model is going away.",
            project.world.floors.len(),
            project.world.placements.len(),
        ));
        return report;
    }

    let before = project.floorplan.clone();
    let plan = &mut project.floorplan;

    // The canvas is the building's, and every floor has to fit on it.
    let extent = |of: fn(&Floor) -> f64| {
        world.floors.iter().map(of).fold(MIN_PLAN, f64::max).clamp(MIN_PLAN, MAX_PLAN)
    };
    plan.w = extent(|f| f.width);
    plan.h = extent(|f| f.depth);
    for floor in world.floors.iter().filter(|f| f.width > MAX_PLAN || f.depth > MAX_PLAN) {
        report.push(format!(
            "floor `{}` is {:.1} × {:.1} m and the biggest canvas a plan may have is {MAX_PLAN} m, \
             so anything drawn past that edge is off the page until somebody moves it",
            name_of(&floor.id, &floor.name),
            floor.width,
            floor.depth,
        ));
    }

    // The stack order. A world model orders its floors by measured height and the plan by an
    // integer level that `check` refuses two of, so rank them and put the lowest floor at or
    // above the datum at zero — otherwise a house with a cellar reads as sitting one flight up.
    let mut order: Vec<usize> = (0..world.floors.len()).collect();
    order.sort_by(|a, b| world.floors[*a].elevation.total_cmp(&world.floors[*b].elevation));
    let ground = order.iter().position(|i| world.floors[*i].elevation >= 0.0).unwrap_or(0) as i32;

    let (mut rooms_taken, mut openings_taken, mut items_taken) =
        (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let (mut fitted, mut walls, mut turned) = (0usize, 0usize, 0usize);
    // A stair that names the floor it reaches, waiting for that floor to exist as a storey. See
    // `mirror` below for why the flight is drawn twice.
    let mut mirrors: Vec<(String, Item)> = Vec::new();
    let mut storeys = Vec::new();

    for (n, floor) in world.floors.iter().enumerate() {
        let named = name_of(&floor.id, &floor.name).to_string();
        let id = if floor.id.is_empty() { format!("f{n}") } else { floor.id.clone() };
        let mut storey = Storey {
            id,
            name: floor.name.clone(),
            level: order.iter().position(|i| *i == n).unwrap_or(n) as i32 - ground,
            ceiling_height: in_range(floor.ceiling_height, CEILING_MIN, CEILING_MAX),
            // Only where it cannot contradict the stack: `check` refuses a house whose
            // elevations do not climb with its levels, and two floors measured at the same
            // height would make one of them break that the moment it was saved.
            elevation: (floor.elevation.is_finite()
                && world.floors.iter().filter(|f| f.elevation == floor.elevation).count() == 1)
                .then_some(floor.elevation),
            rooms: Vec::new(),
            openings: Vec::new(),
            items: Vec::new(),
        };
        if storey.elevation.is_none() {
            report.push(format!(
                "floor `{named}` is at {} m, which another floor also claims, so the plan keeps \
                 the stack order and not the measurement",
                floor.elevation,
            ));
        }

        for space in &floor.spaces {
            let space_named = name_of(&space.id, &space.name);
            // ponytail: rectangles only. The plan holds an L, a U and a T as well, and fitting
            // one means inverting the outline the drawing derives — shape recognition, whose
            // failures look plausible and become a wrong adjacency, which becomes what "here"
            // means for a voice command. It is also dead code today: the world editor drew
            // rectangles and a scan import drew no spaces at all. Write the fitter the day a
            // line below names a space somebody actually has.
            let Some(box_) = fits_a_rectangle(&space.points) else {
                report.push(format!(
                    "space `{space_named}` on floor `{named}` is a {}-cornered polygon, and only \
                     a rectangle is folded in — draw it again on the plan, where an L, a U and a \
                     T are all available",
                    space.points.len(),
                ));
                continue;
            };
            let (w, h) = (box_.w.max(MIN_ROOM), box_.h.max(MIN_ROOM));
            if w != box_.w || h != box_.h {
                report.push(format!(
                    "space `{space_named}` on floor `{named}` is {:.2} × {:.2} m and the smallest \
                     room a plan may hold is {MIN_ROOM} m, so it was grown to fit",
                    box_.w, box_.h,
                ));
            }
            fitted += 1;
            storey.rooms.push(PlanRoom {
                id: unique(&mut rooms_taken, &space.id, &storey.id),
                name: space.name.clone(),
                shape: Shape::Rect,
                x: box_.x,
                y: box_.y,
                w,
                h,
                // The bite a rectangle does not have. `check` bounds it for every shape, so the
                // value has to be a drawable one even where nothing reads it.
                cut: Cut { w: 0.4, h: 0.4 },
                turn: 0,
                room_id: space.room_id,
            });
        }

        for boundary in &floor.boundaries {
            let (start, end) = (boundary.start, boundary.end);
            let length = ((end.x - start.x).powi(2) + (end.y - start.y).powi(2)).sqrt();
            if !length.is_finite() || length <= 0.0 {
                continue;
            }
            let along = if (end.y - start.y).abs() <= (end.x - start.x).abs() {
                Along::H
            } else {
                Along::V
            };
            // A plain wall has nowhere to go: the plan draws a wall as the shared edge of the
            // rooms either side of it and has no wall object to put one in. The openings in it
            // do come across, which is the half that carries information.
            let spans = match boundary.kind {
                BoundaryKind::Wall => {
                    walls += 1;
                    None
                }
                // What an open plan is made of. This is the fact `open_spaces` turns on, so
                // losing it would change which rooms "here" means.
                BoundaryKind::Open => Some(OpeningKind::Archway),
                BoundaryKind::HalfWall => Some(OpeningKind::HalfWall),
            };
            if let Some(kind) = spans {
                storey.openings.push(Opening {
                    id: unique(&mut openings_taken, &boundary.id, &storey.id),
                    kind,
                    x: (start.x + end.x) / 2.0,
                    y: (start.y + end.y) / 2.0,
                    width: length.clamp(0.1, MAX_PLAN),
                    along,
                    height: match kind {
                        OpeningKind::HalfWall => in_range(boundary.height, HALF_WALL_MIN, HALF_WALL_MAX),
                        _ => 0.0,
                    },
                });
            }
            for opening in &boundary.openings {
                // World measures an opening from the start of its wall; the plan puts it at an
                // absolute point, because a fraction along a wall is ambiguous about which of
                // the two rooms sharing that wall it is a fraction of — and that sharing is what
                // `PlanRoom::touches` reads to decide an open plan.
                let at = (opening.at + opening.width / 2.0) / length;
                storey.openings.push(Opening {
                    id: unique(&mut openings_taken, &opening.id, &storey.id),
                    kind: match opening.kind {
                        crate::world::OpeningKind::Door => OpeningKind::Door,
                        crate::world::OpeningKind::Window => OpeningKind::Window,
                        crate::world::OpeningKind::Archway => OpeningKind::Archway,
                    },
                    x: start.x + (end.x - start.x) * at,
                    y: start.y + (end.y - start.y) * at,
                    width: opening.width.clamp(0.1, MAX_PLAN),
                    along,
                    height: 0.0,
                });
            }
        }

        for connector in &floor.connectors {
            let stairs = connector.kind == ConnectorKind::Stairs;
            let target = connector.to_floor.as_ref().and_then(|to| world.floor(to));
            let item = Item {
                id: unique(&mut items_taken, &connector.id, &storey.id),
                kind: if stairs { ItemKind::Stairs } else { ItemKind::Void },
                name: String::new(),
                x: connector.rect.x,
                y: connector.rect.y,
                w: connector.rect.w.max(MIN_ITEM),
                h: connector.rect.h.max(MIN_ITEM),
                turn: 0,
                // A count nobody recorded, and the plan needs one to draw treads. Thirteen is a
                // storey of an ordinary house over an ordinary rise; it is a drawing detail, and
                // the alternative is a flight drawn with no steps in it.
                steps: if stairs { 13 } else { 0 },
                going: match target {
                    Some(to) if to.elevation < floor.elevation => Going::Down,
                    _ => Going::Up,
                },
                stair: StairShape::Straight,
                handed: Default::default(),
                landing: 0.0,
            };
            if let (true, Some(target)) = (stairs, target) {
                // The world model said which floor a stair reaches in a field; the plan reads it
                // off the drawing, from an up-flight overlapping a down-flight on the floor above
                // — see `Floorplan::flights_between`. So draw the other end, which is what a
                // two-storey plan has anyway because the stairwell takes floor space on both
                // floors. Without it the link the field carried is simply gone.
                mirrors.push((
                    target.id.clone(),
                    Item {
                        going: match item.going {
                            Going::Up => Going::Down,
                            Going::Down => Going::Up,
                        },
                        ..item.clone()
                    },
                ));
            }
            storey.items.push(item);
        }

        for piece in &floor.furniture {
            // Quarter turns, because the plan holds quarters: a box square to the page keeps a
            // dimension chain along it meaning something. A sofa at 37° is the one thing here
            // that is rounded rather than refused, and it is counted.
            let turn = (piece.heading_deg / 90.0).round().rem_euclid(4.0);
            if (piece.heading_deg - turn * 90.0).abs() > 0.5 {
                turned += 1;
            }
            let (w, h) = (piece.width.max(MIN_ITEM), piece.depth.max(MIN_ITEM));
            storey.items.push(Item {
                id: unique(&mut items_taken, &piece.id, &storey.id),
                kind: ItemKind::Furniture,
                name: readable(&piece.kind),
                // World puts furniture at its centre and the plan puts a box at its corner.
                x: piece.x - w / 2.0,
                y: piece.y - h / 2.0,
                w,
                h,
                turn: if turn.is_finite() { turn as u8 } else { 0 },
                steps: 0,
                going: Going::Up,
                stair: StairShape::Straight,
                handed: Default::default(),
                landing: 0.0,
            });
        }

        storeys.push(storey);
    }

    for (floor, mut item) in mirrors {
        let Some(storey) = storeys.iter_mut().find(|s| s.id == floor) else {
            continue;
        };
        // Unless that floor already drew its own end of the same stairwell, in which case the
        // link is already readable and a second box is a second staircase nobody built.
        if storey.items.iter().any(|drawn| {
            drawn.kind == ItemKind::Stairs
                && drawn.going == item.going
                && drawn.x < item.x + item.w
                && item.x < drawn.x + drawn.w
                && drawn.y < item.y + item.h
                && item.y < drawn.y + drawn.h
        }) {
            continue;
        }
        item.id = unique(&mut items_taken, &format!("{}-other-end", item.id), &storey.id);
        storey.items.push(item);
    }

    if walls > 0 {
        report.push(format!(
            "{walls} wall segment(s) are not folded in: a plan draws a wall as the shared edge of \
             the rooms either side of it, so there is no wall to carry across. The doors, windows \
             and archways in them are"
        ));
    }
    if turned > 0 {
        report.push(format!(
            "{turned} piece(s) of furniture were turned to the nearest quarter, which is all the \
             plan holds"
        ));
    }

    let drawn = storeys.iter().map(|s| s.id.clone()).collect::<BTreeSet<_>>();
    let mut placed = 0usize;
    for (binding, pose) in &world.placements {
        if !drawn.contains(&pose.floor_id) {
            report.push(format!(
                "binding {binding} is placed on floor `{}`, which is not a floor this model has, \
                 so it is not on the plan",
                pose.floor_id,
            ));
            continue;
        }
        if plan.placement.devices.contains_key(binding) {
            report.push(format!(
                "binding {binding} is already arranged on the plan, so where the world model put \
                 it was left behind rather than moving a dot somebody dragged",
            ));
            continue;
        }
        let ceiling = storeys
            .iter()
            .find(|s| s.id == pose.floor_id)
            .map(|s| s.ceiling_height)
            .filter(|h| *h != 0.0)
            .unwrap_or(CEILING_MAX);
        let height = pose.height.clamp(0.0, ceiling);
        if height != pose.height {
            report.push(format!(
                "binding {binding} was recorded {} m up in a room {ceiling} m high, so it was \
                 brought down to the ceiling",
                pose.height,
            ));
        }
        placed += 1;
        plan.placement.devices.insert(
            *binding,
            On {
                storey: pose.floor_id.clone(),
                at: Pose {
                    x: pose.x,
                    y: pose.y,
                    height,
                    heading_deg: if pose.heading_deg.is_finite() {
                        pose.heading_deg.rem_euclid(360.0)
                    } else {
                        0.0
                    },
                    // Zero range is world's "not modelled yet", and the plan says that by having
                    // no coverage at all: a sensor nobody has measured is one to ask about, and a
                    // sensor that reaches nothing is one to move.
                    coverage: (pose.coverage.range > 0.0).then(|| Coverage {
                        kind: match pose.coverage.kind {
                            crate::world::CoverageKind::Omni => CoverageKind::Omni,
                            crate::world::CoverageKind::Cone => CoverageKind::Cone,
                        },
                        range: pose.coverage.range.min(MAX_PLAN),
                        beam_deg: pose.coverage.beam_deg.clamp(1.0, 360.0),
                    }),
                },
            },
        );
    }

    let (openings, items) = (
        storeys.iter().map(|s| s.openings.len()).sum::<usize>(),
        storeys.iter().map(|s| s.items.len()).sum::<usize>(),
    );
    plan.storeys = storeys;

    // The last thing, and the reason the plan was cloned above. A fold that produces a plan the
    // trust boundary refuses is worse than no fold at all: the drawing cannot be saved, so the
    // first edit anybody makes is rejected whole with a list of problems about rooms they never
    // drew — and the world model would already have been thrown away to get there.
    let problems = plan.check();
    if !problems.is_empty() {
        *plan = before;
        project.world = world;
        report.push(format!(
            "the world model does not fold into a drawable plan, so it was left where it is and \
             nothing was changed: {}",
            problems.join("; "),
        ));
        return report;
    }

    report.insert(
        0,
        format!(
            "folded the world model into the floorplan: {} storey(s), {fitted} room(s), \
             {openings} opening(s), {items} item(s), {placed} placed device(s)",
            plan.storeys.len(),
        ),
    );
    report
}

/// The rectangle this polygon *is*, or `None` for any other shape.
///
/// Every corner has to sit on the bounding box, which for four points is the whole of being a
/// rectangle. The tolerance matches the one the world model's own validator squares its edges
/// with, so a scan that is a centimetre out is still the rectangle it was drawn as.
fn fits_a_rectangle(points: &[Point]) -> Option<Rect> {
    if points.len() != 4 || points.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) {
        return None;
    }
    let span = |of: fn(&Point) -> f64| {
        points.iter().map(of).fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)))
    };
    let ((x, right), (y, bottom)) = (span(|p| p.x), span(|p| p.y));
    let near = |v: f64, a: f64, b: f64| (v - a).abs() < 0.0001 || (v - b).abs() < 0.0001;
    if right - x <= 0.0
        || bottom - y <= 0.0
        || !points.iter().all(|p| near(p.x, x, right) && near(p.y, y, bottom))
    {
        return None;
    }
    Some(Rect { x, y, w: right - x, h: bottom - y })
}

/// A value if it is one the plan will accept, and zero — this file's "nobody said" — if not.
fn in_range(value: f64, min: f64, max: f64) -> f64 {
    if value.is_finite() && (min..=max).contains(&value) { value } else { 0.0 }
}

/// An id nothing else in the building has yet.
///
/// World ids are unique per floor and the plan's are unique per building, so two floors that
/// both called a space `s1` would otherwise be one room with two shapes — and whichever a lookup
/// reached first would win. Not reported: an id is a handle, the name is what anybody reads.
fn unique(taken: &mut BTreeSet<String>, want: &str, floor: &str) -> String {
    let mut id = if want.is_empty() { floor.to_string() } else { want.to_string() };
    let mut n = 1;
    while !taken.insert(id.clone()) {
        n += 1;
        id = format!("{floor}-{want}-{n}");
    }
    id
}

fn name_of<'a>(id: &'a str, name: &'a str) -> &'a str {
    if name.is_empty() { id } else { name }
}

/// `dining_table` as somebody would say it. The catalogue id is what the world model recorded
/// and it is the only name furniture has; putting it on the plan verbatim would have the house
/// answering "the dining_table".
fn readable(kind: &str) -> String {
    let mut out = kind.replace(['_', '-'], " ");
    if let Some(first) = out.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    if out.trim().is_empty() { "Furniture".into() } else { out }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A two-storey house as a world model actually holds one: named spaces linked to core's
    /// rooms, wall segments carrying a door and a window, an open boundary and a pony wall, a
    /// stair that names the floor it reaches, furniture, and placed devices with coverage.
    ///
    /// With three things in it the plan cannot take: an L-shaped hall, a sofa at an angle that
    /// is not a quarter turn, and a sensor placed on a floor the model does not have.
    fn a_house_somebody_drew() -> serde_json::Value {
        json!({
            "version": 1,
            "floors": [
                {
                    "id": "ground", "name": "Ground", "elevation": 0.0,
                    "width": 10.0, "depth": 8.0, "ceiling_height": 2.5,
                    "spaces": [
                        { "id": "kitchen", "name": "Kitchen", "room_id": 3,
                          "points": [{"x":0.0,"y":0.0},{"x":4.0,"y":0.0},
                                     {"x":4.0,"y":3.0},{"x":0.0,"y":3.0}] },
                        { "id": "dining", "name": "Dining Room", "room_id": 4,
                          "points": [{"x":4.0,"y":0.0},{"x":8.0,"y":0.0},
                                     {"x":8.0,"y":3.0},{"x":4.0,"y":3.0}] },
                        { "id": "hall", "name": "Hall",
                          "points": [{"x":0.0,"y":3.0},{"x":4.0,"y":3.0},{"x":4.0,"y":6.0},
                                     {"x":2.0,"y":6.0},{"x":2.0,"y":8.0},{"x":0.0,"y":8.0}] }
                    ],
                    "boundaries": [
                        { "id": "north", "kind": "wall",
                          "start": {"x":0.0,"y":0.0}, "end": {"x":10.0,"y":0.0},
                          "openings": [
                            { "id": "front-door", "kind": "door", "at": 2.0, "width": 0.9 },
                            { "id": "bay", "kind": "window", "at": 6.0, "width": 1.2 }
                          ] },
                        { "id": "through", "kind": "open",
                          "start": {"x":4.0,"y":0.0}, "end": {"x":4.0,"y":3.0},
                          "openings": [] },
                        { "id": "pony", "kind": "half_wall", "height": 1.1,
                          "start": {"x":0.0,"y":3.0}, "end": {"x":4.0,"y":3.0},
                          "openings": [] }
                    ],
                    "connectors": [
                        { "id": "stairs", "kind": "stairs", "to_floor": "first",
                          "rect": {"x":8.0,"y":3.0,"w":1.0,"h":3.0} }
                    ],
                    "furniture": [
                        { "id": "f1", "kind": "sofa", "x": 2.0, "y": 1.5,
                          "width": 2.2, "depth": 0.9, "height": 0.8, "heading_deg": 90.0 },
                        { "id": "f2", "kind": "dining_table", "x": 6.0, "y": 1.5,
                          "width": 1.5, "depth": 0.85, "heading_deg": 37.0 }
                    ]
                },
                {
                    "id": "first", "name": "First", "elevation": 2.8,
                    "width": 10.0, "depth": 8.0, "ceiling_height": 2.4,
                    "spaces": [
                        { "id": "bedroom", "name": "Bedroom", "room_id": 5,
                          "points": [{"x":0.0,"y":0.0},{"x":5.0,"y":0.0},
                                     {"x":5.0,"y":4.0},{"x":0.0,"y":4.0}] }
                    ],
                    "boundaries": [], "connectors": [], "furniture": []
                }
            ],
            "placements": {
                "11": { "floor_id": "ground", "x": 2.0, "y": 1.5, "height": 2.4,
                        "coverage": { "kind": "omni", "range": 4.0 } },
                "12": { "floor_id": "ground", "x": 8.5, "y": 0.5, "height": 2.2,
                        "heading_deg": 405.0,
                        "coverage": { "kind": "cone", "range": 6.0, "beam_deg": 90.0 } },
                "13": { "floor_id": "attic", "x": 1.0, "y": 1.0 },
                "14": { "floor_id": "ground", "x": 5.0, "y": 5.0 }
            }
        })
    }

    fn with_a_world_model() -> Project {
        serde_json::from_value(json!({ "world": a_house_somebody_drew() }))
            .expect("a project carrying a world model")
    }

    #[test]
    fn a_populated_world_model_becomes_a_plan_and_says_what_it_could_not_bring() {
        let mut project = with_a_world_model();
        // Realistic, and that includes being slightly wrong: the only thing the world model's
        // own validator objects to is the device left on a floor somebody deleted, which is how
        // one of these ends up in a real project.
        assert_eq!(project.world.check().len(), 1, "{:?}", project.world.check());
        let report = fold(&mut project);
        let plan = &project.floorplan;
        assert!(plan.check().is_empty(), "the fold has to produce a drawable plan: {report:?}");

        // The stack. Levels are the order, elevations the measurement, and the ceiling heights
        // are what make the mounting heights below mean anything.
        let (ground, first) = (&plan.storeys[0], &plan.storeys[1]);
        assert_eq!((ground.id.as_str(), ground.level, ground.elevation), ("ground", 0, Some(0.0)));
        assert_eq!((first.id.as_str(), first.level, first.elevation), ("first", 1, Some(2.8)));
        assert_eq!((ground.ceiling_height, first.ceiling_height), (2.5, 2.4));
        assert_eq!((plan.w, plan.h), (10.0, 8.0), "the canvas holds the widest floor");

        // Two of the three spaces. The hall is an L and this migration fits rectangles.
        assert_eq!(
            ground.rooms.iter().map(|r| (r.name.as_str(), r.room_id)).collect::<Vec<_>>(),
            vec![("Kitchen", Some(3)), ("Dining Room", Some(4))],
        );
        assert_eq!(ground.rooms[1].w, 4.0);
        assert_eq!(first.rooms[0].room_id, Some(5), "the link to core's bedroom survives");

        // The openings, at absolute points. A door 2 m along a 10 m wall, 0.9 m wide, has its
        // middle at 2.45 m — the conversion off world's leading-edge offset.
        let opening = |id: &str| ground.openings.iter().find(|o| o.id == id).expect(id);
        assert_eq!((opening("front-door").kind, opening("front-door").x), (OpeningKind::Door, 2.45));
        assert_eq!((opening("bay").kind, opening("bay").y), (OpeningKind::Window, 0.0));
        // The two that decide what "here" means: an open boundary is the archway an open plan
        // is made of, and a pony wall is a half wall with its height kept.
        assert_eq!(opening("through").kind, OpeningKind::Archway);
        assert_eq!((opening("through").along, opening("through").width), (Along::V, 3.0));
        assert_eq!((opening("pony").kind, opening("pony").height), (OpeningKind::HalfWall, 1.1));
        assert_eq!(plan.open_spaces(), vec![vec!["kitchen".to_string(), "dining".to_string()]]);

        // The furniture, named and cornered. World puts a sofa at its centre.
        let item = |storey: &Storey, id: &str| {
            storey.items.iter().find(|i| i.id == id).unwrap_or_else(|| panic!("{id}")).clone()
        };
        let sofa = item(ground, "f1");
        assert_eq!(sofa.name, "Sofa");
        assert!((sofa.x - 0.9).abs() < 1e-9 && (sofa.y - 1.05).abs() < 1e-9, "{sofa:?}");
        assert_eq!(sofa.turn, 1, "90° is a quarter turn");
        assert_eq!(item(ground, "f2").name, "Dining table");

        // The stair, and the fact it carried: `to_floor` is gone, and the other end of the
        // flight is drawn on the floor above so the link reads off the drawing instead.
        assert_eq!((item(ground, "stairs").going, item(ground, "stairs").steps), (Going::Up, 13));
        assert_eq!(item(first, "stairs-other-end").going, Going::Down);
        assert_eq!(plan.flights_between(), vec![("ground", "first")]);

        // The placed devices, on the one map a device's position lives in.
        let placed = |id| plan.placement.devices.get(&id).cloned().expect("placed");
        assert_eq!(placed(11).storey, "ground");
        assert_eq!(placed(11).at.height, 2.4);
        assert_eq!(placed(11).at.coverage.unwrap().range, 4.0);
        assert_eq!(placed(12).at.heading_deg, 45.0, "405° is 45°, and the plan holds 0–360");
        assert_eq!(placed(12).at.coverage.unwrap().kind, CoverageKind::Cone);
        assert_eq!(placed(14).at.coverage, None, "a range of zero is nobody having modelled it");

        // And the report: the count of what came across, then everything that did not, named.
        assert_eq!(
            report[0],
            "folded the world model into the floorplan: 2 storey(s), 3 room(s), 4 opening(s), \
             4 item(s), 3 placed device(s)",
        );
        let said = |about: &str| {
            report.iter().any(|line| line.contains(about))
                || panic!("nothing in the report about {about}: {report:#?}")
        };
        said("space `Hall`");
        said("6-cornered");
        said("1 wall segment(s) are not folded in");
        said("1 piece(s) of furniture were turned");
        said("binding 13 is placed on floor `attic`");
        assert_eq!(report.len(), 5, "{report:#?}");

        // The field stops being written the moment it has been taken.
        assert!(nothing_in_it(&project.world));
        assert!(serde_json::to_value(&project).unwrap().get("world").is_none());
    }

    /// Two drawings of one house and no way to tell whether they are the same house drawn twice.
    /// Folding would put every room on the page again, and nothing journals a plan edit — so the
    /// world model is kept, written, and reported, rather than either being lost or drawn over
    /// somebody's walls.
    #[test]
    fn a_world_model_is_left_alone_when_the_house_is_already_drawn() {
        let mut project = with_a_world_model();
        project.floorplan.storeys[0].rooms.push(PlanRoom {
            id: "drawn".into(),
            name: "Kitchen".into(),
            shape: Shape::Rect,
            x: 1.0,
            y: 1.0,
            w: 4.0,
            h: 3.0,
            cut: Cut { w: 0.4, h: 0.4 },
            turn: 0,
            room_id: None,
        });

        let report = fold(&mut project);
        assert_eq!(report.len(), 1);
        assert!(report[0].contains("both a drawn floorplan and a world model"), "{report:?}");
        assert_eq!(project.floorplan.storeys.len(), 1, "the drawing is untouched");
        assert_eq!(project.world.floors.len(), 2, "and so is what it could not take");
        assert!(serde_json::to_value(&project).unwrap().get("world").is_some());
    }

    #[test]
    fn a_project_with_no_world_model_is_not_touched() {
        let mut project = Project::default();
        assert!(fold(&mut project).is_empty());
        assert_eq!(project.floorplan, crate::floorplan::Floorplan::default());
    }
}
