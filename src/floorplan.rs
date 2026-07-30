//! The drawn plan — what the house *looks like*, and where things sit in it.
//!
//! [`crate::project`] is what exists: rooms, devices, wiring. This is the other half — the
//! shape somebody drew, and the arrangement of core's rooms and bindings inside it. It is
//! pure data like the project is, it lives in the same document, and it therefore backs up,
//! exports, and moves to a new controller with everything else.
//!
//! It used to live in a browser's `localStorage`, which meant a house had as many floorplans
//! as it had laptops and lost all of them when somebody cleared their history. A plan is a
//! fact about the building, not a preference of the machine that drew it.
//!
//! # Two things worth knowing
//!
//! **Everything is metres.** Feet are a display concern and never reach this file.
//!
//! **A house has storeys.** Rooms, openings and items each carry a `level`, and a flight of
//! stairs carries the id of what it `arrives` at on another one. Those two fields are the
//! whole of what makes a plan more than a single sheet — and they are what [`crate::layout`]
//! reads to work out which rooms actually connect, which is the difference between an
//! assistant that knows the house and one that knows a list of names.
//!
//! **A shape is parameters, not points.** An L is a box plus the size of the bite out of it;
//! the polygon is derived when something draws it. Storing the polygon instead would let the
//! corners drift out of square the first time somebody dragged one, which is the one thing a
//! floorplan must not do. That derivation stays in the thing that draws — core stores the
//! parameters and enforces that they are drawable, and does no geometry of its own.
//!
//! # Why core enforces the limits
//!
//! The bounds below were the drawing tool's own, checked as somebody dragged. Now that the
//! plan is a document core hands out, the tool is no longer the only writer: a second UI, a
//! restored export, or one `curl` can put a wall six metres thick or a canvas of `NaN` into
//! the house, and the first anyone would know is a designer that opens to a blank page. So
//! they are checked here, where the document is accepted, rather than where it is drawn.

use crate::project::{BindingId, RoomId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A fresh canvas: about 10.4 × 7.3 m, which is the 34 × 24 ft this used to be.
pub const DEFAULT_PLAN: (f64, f64) = (10.4, 7.3);
/// Wall thickness is architectural rather than structural — it is what makes the drawing read
/// as a plan instead of a diagram.
pub const DEFAULT_WALL: f64 = 0.2;

pub const MIN_PLAN: f64 = 3.0;
pub const MAX_PLAN: f64 = 60.0;
pub const WALL_MIN: f64 = 0.05;
pub const WALL_MAX: f64 = 0.6;
/// Smaller than this is not a room anyone walks into, and is almost always a drag that got
/// away from somebody.
pub const MIN_ROOM: f64 = 1.0;
pub const MIN_ITEM: f64 = 0.4;
pub const STEPS_MIN: u32 = 2;
pub const STEPS_MAX: u32 = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    Rect,
    L,
    U,
    T,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OpeningKind {
    Door,
    Window,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ItemKind {
    Stairs,
    Void,
}

/// Which way a wall runs. A door in a north wall is horizontal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Along {
    H,
    V,
}

/// Where a flight goes from the floor you are looking at. A plan says one or the other,
/// because a flight drawn without it is a flight nobody can read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Going {
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

/// An axis-aligned rectangle, in metres. The drawing calls this a box; here it is a `Rect`,
/// because a type called `Box` in a Rust module shadows the one in the prelude.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// The bite out of a shape's box, as a fraction of it. Meaningless for a rectangle.
///
/// A fraction rather than a length, so resizing a room keeps its proportions instead of
/// turning an L into a rectangle with a nick in it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Cut {
    pub w: f64,
    pub h: f64,
}

/// A door or a window, sitting on a wall.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Opening {
    pub id: String,
    pub kind: OpeningKind,
    /// The mid-point of the opening, in metres.
    pub x: f64,
    pub y: f64,
    /// How wide, measured along the wall.
    pub width: f64,
    pub along: Along,
    /// Which storey this is on. Needed for the same reason rooms carry one: two doors at the
    /// same point on different floors are two doors, and without this the one downstairs would
    /// be read as joining the rooms above it.
    #[serde(default, skip_serializing_if = "is_ground")]
    pub level: i32,
}

/// One drawn room: a shape in a bounding box, with a name, and optionally the id of the core
/// room it *is*.
///
/// Drawing a room called "Kitchen" does not create a kitchen. Core still owns what exists;
/// linking the shape to a room core reports is what makes the live plan use it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanRoom {
    pub id: String,
    pub name: String,
    pub shape: Shape,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub cut: Cut,
    /// Quarter turns clockwise, 0–3. Quarters only, so the box stays square to the page and a
    /// dimension chain along it still means something.
    pub turn: u8,
    /// Which storey this room is on. 0 is the floor you enter at, 1 is above it, -1 below.
    ///
    /// A signed integer rather than a name, because the only thing anything needs to do with
    /// storeys is order them — a flight goes to the next one up. What it is *called* is
    /// [`crate::project::Room::floor`], which is the household's word for it and may well be
    /// "the loft".
    #[serde(default, skip_serializing_if = "is_ground")]
    pub level: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_id: Option<RoomId>,
}

/// Something in a room that is not the room: a flight of stairs, or a hole in the floor.
///
/// Both are the same object because both are a box drawn over a floor rather than a floor of
/// their own. Neither is a wall, so a door never snaps to one — a stairwell is a place you
/// fall through, not a place you hang a door.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub kind: ItemKind,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    /// Quarter turns clockwise, 0–3. For stairs this is which way the flight runs.
    pub turn: u8,
    /// Stairs only: how many treads to draw.
    pub steps: u32,
    /// Stairs only: where the flight goes.
    pub going: Going,
    /// Which storey this stands on.
    #[serde(default, skip_serializing_if = "is_ground")]
    pub level: i32,
    /// Stairs only: the id of the item this flight *arrives at* — the void it comes up
    /// through, or the flight it continues into, on another storey.
    ///
    /// Stated rather than inferred, and that is the whole design decision here. A flight and
    /// the hole above it usually share a footprint, so the connection looks derivable — until
    /// somebody drags one twenty centimetres and a house silently stops having an upstairs.
    /// An explicit id is a thing that can be checked, and [`Floorplan::check`] checks it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arrives: Option<String>,
}

/// Where core's own rooms and bindings sit on the plan.
///
/// Distinct from [`PlanRoom`], deliberately. A `PlanRoom` is a wall somebody drew; this is
/// the rectangle a room *occupies* and the point a device stands at. Anything core reports
/// that has never been placed is auto-placed by whatever is drawing, so a bulb appears on the
/// plan the moment it is adopted rather than waiting for someone to arrange it — which is why
/// these maps are sparse and a missing entry is normal rather than an error.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    #[serde(default)]
    pub rooms: BTreeMap<RoomId, Rect>,
    /// Keyed by binding id — the thing every command names — not by device.
    #[serde(default)]
    pub devices: BTreeMap<BindingId, Point>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Floorplan {
    /// The canvas, in metres.
    pub w: f64,
    pub h: f64,
    pub wall: f64,
    #[serde(default)]
    pub rooms: Vec<PlanRoom>,
    #[serde(default)]
    pub openings: Vec<Opening>,
    #[serde(default)]
    pub items: Vec<Item>,
    #[serde(default)]
    pub placement: Placement,
}

impl Default for Floorplan {
    fn default() -> Self {
        Floorplan {
            w: DEFAULT_PLAN.0,
            h: DEFAULT_PLAN.1,
            wall: DEFAULT_WALL,
            rooms: Vec::new(),
            openings: Vec::new(),
            items: Vec::new(),
            placement: Placement::default(),
        }
    }
}

impl Floorplan {
    /// Nothing has been drawn. Not the same as "no floorplan": an empty canvas with the
    /// walls set thick is still a decision somebody made.
    pub fn is_empty(&self) -> bool {
        self.rooms.is_empty() && self.openings.is_empty() && self.items.is_empty()
    }

    /// Everything wrong with this plan, in the order it was found. Empty means drawable.
    ///
    /// Reported as a list rather than one error because a plan arrives whole: an installer who
    /// pasted an export with three bad rooms wants all three, not one per round trip.
    pub fn check(&self) -> Vec<String> {
        let mut problems = Vec::new();

        span("canvas width", self.w, MIN_PLAN, MAX_PLAN, &mut problems);
        span("canvas height", self.h, MIN_PLAN, MAX_PLAN, &mut problems);
        span("wall thickness", self.wall, WALL_MIN, WALL_MAX, &mut problems);

        let mut seen = std::collections::BTreeSet::new();
        for room in &self.rooms {
            let at = format!("room `{}`", label(&room.id, &room.name));
            if !seen.insert(("room", room.id.as_str())) {
                problems.push(format!("{at}: two rooms share the id `{}`", room.id));
            }
            finite(&at, "x", room.x, &mut problems);
            finite(&at, "y", room.y, &mut problems);
            span(&format!("{at} width"), room.w, MIN_ROOM, MAX_PLAN, &mut problems);
            span(&format!("{at} height"), room.h, MIN_ROOM, MAX_PLAN, &mut problems);
            // The cut is clamped to 0.1–0.9 when the outline is derived, so a value outside
            // that is not a shape anyone will see — it is a number that got away.
            span(&format!("{at} cut width"), room.cut.w, 0.1, 0.9, &mut problems);
            span(&format!("{at} cut height"), room.cut.h, 0.1, 0.9, &mut problems);
            turn(&at, room.turn, &mut problems);
        }

        for opening in &self.openings {
            let at = format!("{:?} `{}`", opening.kind, opening.id);
            if !seen.insert(("opening", opening.id.as_str())) {
                problems.push(format!("{at}: two openings share that id"));
            }
            finite(&at, "x", opening.x, &mut problems);
            finite(&at, "y", opening.y, &mut problems);
            span(&format!("{at} width"), opening.width, 0.1, MAX_PLAN, &mut problems);
        }

        for item in &self.items {
            let at = format!("{:?} `{}`", item.kind, item.id);
            if !seen.insert(("item", item.id.as_str())) {
                problems.push(format!("{at}: two items share that id"));
            }
            finite(&at, "x", item.x, &mut problems);
            finite(&at, "y", item.y, &mut problems);
            span(&format!("{at} width"), item.w, MIN_ITEM, MAX_PLAN, &mut problems);
            span(&format!("{at} height"), item.h, MIN_ITEM, MAX_PLAN, &mut problems);
            turn(&at, item.turn, &mut problems);
            if item.kind == ItemKind::Stairs && !(STEPS_MIN..=STEPS_MAX).contains(&item.steps) {
                problems.push(format!(
                    "{at}: {} treads is outside {STEPS_MIN}–{STEPS_MAX}",
                    item.steps
                ));
            }
        }

        // Checked after the loop above, because a flight may name an item drawn before or
        // after it and neither order is wrong.
        for item in &self.items {
            let Some(target) = &item.arrives else { continue };
            let at = format!("{:?} `{}`", item.kind, item.id);
            if item.kind != ItemKind::Stairs {
                problems.push(format!("{at}: only stairs arrive somewhere"));
                continue;
            }
            match self.items.iter().find(|i| &i.id == target) {
                None => problems.push(format!("{at}: arrives at `{target}`, which is not drawn")),
                Some(other) if other.id == item.id => {
                    problems.push(format!("{at}: arrives at itself"));
                }
                Some(other) if other.level == item.level => problems.push(format!(
                    "{at}: arrives at `{target}` on the same storey, so it is not a flight \
                     between two"
                )),
                Some(_) => {}
            }
        }

        for (id, r) in &self.placement.rooms {
            let at = format!("placement of room {id}");
            finite(&at, "x", r.x, &mut problems);
            finite(&at, "y", r.y, &mut problems);
            span(&format!("{at} width"), r.w, 0.0, MAX_PLAN, &mut problems);
            span(&format!("{at} height"), r.h, 0.0, MAX_PLAN, &mut problems);
        }
        for (id, p) in &self.placement.devices {
            let at = format!("placement of binding {id}");
            finite(&at, "x", p.x, &mut problems);
            finite(&at, "y", p.y, &mut problems);
        }

        problems
    }

    /// Forget a core room: unlink any shape claiming to be it, and drop where it sat.
    ///
    /// Called when a room is removed from the project. A shape pointing at a room that no
    /// longer exists is worse than an unlinked one — the live plan would keep drawing it and
    /// nothing would ever fill it in.
    pub fn forget_room(&mut self, room: RoomId) {
        for shape in &mut self.rooms {
            if shape.room_id == Some(room) {
                shape.room_id = None;
            }
        }
        self.placement.rooms.remove(&room);
    }

    /// Forget a binding — a device was removed, so the dot standing for it goes too.
    pub fn forget_binding(&mut self, binding: BindingId) {
        self.placement.devices.remove(&binding);
    }
}

/// A shape's name if it has one, its id otherwise. An unnamed room still has to be findable
/// in an error message.
fn label<'a>(id: &'a str, name: &'a str) -> &'a str {
    if name.is_empty() { id } else { name }
}

/// Whether something is on the floor you walk in at.
///
/// Only here so a `level` of 0 is left out of the document altogether: a single-storey plan —
/// which is most of them, and every plan drawn before storeys existed — then serialises exactly
/// as it did before, and a drawing tool that has never heard of levels round-trips it whole.
fn is_ground(level: &i32) -> bool {
    *level == 0
}

fn finite(at: &str, what: &str, v: f64, out: &mut Vec<String>) {
    if !v.is_finite() {
        out.push(format!("{at}: {what} is not a number"));
    }
}

fn span(what: &str, v: f64, min: f64, max: f64, out: &mut Vec<String>) {
    if !v.is_finite() {
        out.push(format!("{what} is not a number"));
    } else if v < min || v > max {
        out.push(format!("{what} is {v}, outside {min}–{max}"));
    }
}

fn turn(at: &str, turn: u8, out: &mut Vec<String>) {
    if turn > 3 {
        out.push(format!("{at}: turn is {turn}, and there are four quarters"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room(id: &str) -> PlanRoom {
        PlanRoom {
            id: id.into(),
            name: "Kitchen".into(),
            shape: Shape::L,
            x: 0.0,
            y: 0.0,
            w: 4.0,
            h: 3.5,
            cut: Cut { w: 0.4, h: 0.4 },
            turn: 0,
            level: 0,
            room_id: None,
        }
    }

    #[test]
    fn an_empty_plan_is_drawable() {
        assert!(Floorplan::default().check().is_empty());
        assert!(Floorplan::default().is_empty());
    }

    #[test]
    fn a_wall_six_metres_thick_is_refused() {
        let plan = Floorplan { wall: 6.0, ..Default::default() };
        assert_eq!(plan.check().len(), 1);
    }

    #[test]
    fn nan_is_refused_rather_than_stored() {
        let plan = Floorplan {
            rooms: vec![PlanRoom { x: f64::NAN, ..room("a") }],
            ..Default::default()
        };
        assert!(plan.check().iter().any(|p| p.contains("not a number")));
    }

    #[test]
    fn every_problem_is_reported_not_just_the_first() {
        let plan = Floorplan {
            w: 0.0,
            wall: 9.0,
            rooms: vec![PlanRoom { w: 0.1, turn: 7, ..room("a") }],
            ..Default::default()
        };
        assert_eq!(plan.check().len(), 4);
    }

    #[test]
    fn two_rooms_cannot_share_an_id() {
        let plan = Floorplan { rooms: vec![room("a"), room("a")], ..Default::default() };
        assert!(plan.check().iter().any(|p| p.contains("share the id")));
    }

    #[test]
    fn an_id_is_only_unique_among_its_own_kind() {
        // A room and a stair both called `1` is not a clash: nothing ever looks one up
        // without knowing which list it is in.
        let plan = Floorplan {
            rooms: vec![room("1")],
            items: vec![Item {
                id: "1".into(),
                kind: ItemKind::Stairs,
                x: 0.0,
                y: 0.0,
                w: 1.0,
                h: 3.0,
                turn: 0,
                steps: 13,
                going: Going::Up,
                level: 0,
                arrives: None,
            }],
            ..Default::default()
        };
        assert!(plan.check().is_empty());
    }

    #[test]
    fn removing_a_room_unlinks_the_shape_that_was_it() {
        let mut plan = Floorplan {
            rooms: vec![PlanRoom { room_id: Some(7), ..room("a") }],
            ..Default::default()
        };
        plan.placement.rooms.insert(7, Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 });
        plan.forget_room(7);
        assert_eq!(plan.rooms[0].room_id, None);
        assert!(plan.placement.rooms.is_empty());
        // The drawing survives. Losing the walls because a room was deleted would be a
        // strange thing for a floorplan to do.
        assert_eq!(plan.rooms.len(), 1);
    }

    #[test]
    fn it_round_trips_through_the_shape_the_drawing_uses() {
        let json = serde_json::json!({
            "w": 10.4, "h": 7.3, "wall": 0.2,
            "rooms": [{
                "id": "r1", "name": "Kitchen", "shape": "l",
                "x": 1.0, "y": 1.0, "w": 4.0, "h": 3.5,
                "cut": { "w": 0.4, "h": 0.4 }, "turn": 1, "roomId": 3
            }],
            "openings": [{ "id": "o1", "kind": "door", "x": 1.0, "y": 2.0,
                           "width": 0.9, "along": "v" }],
            "items": [{ "id": "i1", "kind": "stairs", "x": 5.0, "y": 1.0, "w": 1.0,
                        "h": 3.0, "turn": 0, "steps": 13, "going": "up" }],
            "placement": { "rooms": { "3": { "x": 1.0, "y": 1.0, "w": 4.0, "h": 3.5 } },
                           "devices": { "11": { "x": 2.0, "y": 2.0 } } }
        });
        let plan: Floorplan = serde_json::from_value(json.clone()).unwrap();
        assert!(plan.check().is_empty());
        assert_eq!(plan.rooms[0].room_id, Some(3));
        assert_eq!(plan.placement.devices[&11].x, 2.0);
        assert_eq!(serde_json::to_value(&plan).unwrap(), json);
    }

    #[test]
    fn a_project_saved_before_plans_existed_still_loads() {
        let plan: Floorplan =
            serde_json::from_value(serde_json::json!({ "w": 10.4, "h": 7.3, "wall": 0.2 }))
                .unwrap();
        assert!(plan.is_empty());
    }
}
