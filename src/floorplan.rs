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

use crate::house::project::{BindingId, RoomId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A fresh canvas: about 10.4 × 7.3 m, which is the 34 × 24 ft this used to be.
pub const DEFAULT_PLAN: (f64, f64) = (10.4, 7.3);
/// Wall thickness is architectural rather than structural — it is what makes the drawing read
/// as a plan instead of a diagram.
pub const DEFAULT_WALL: f64 = 0.2;

pub const MIN_PLAN: f64 = 3.0;
pub const MAX_PLAN: f64 = 60.0;
/// A half wall you can see over but not walk through. Below this it is a kerb; above it, a wall.
pub const HALF_WALL_MIN: f64 = 0.4;
pub const HALF_WALL_MAX: f64 = 1.6;
/// Where an L's landing may sit along the run. Outside this it is not a turn.
pub const LANDING_MIN: f64 = 0.2;
pub const LANDING_MAX: f64 = 0.8;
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
    /// A doorway with no door in it — a cased opening, an archway, a wide gap between two
    /// halves of one space. The thing an open plan is actually made of, and the reason this
    /// enum needed more than two entries: drawing a kitchen that flows into a living room as
    /// two rooms joined by a `Door` says something false about the house, and drawing it with
    /// no opening at all says the wall is solid.
    Archway,
    /// A wall that stops at waist height: a pony wall, the back of a kitchen island, the rail
    /// along a landing. Solid enough to stand behind, open enough to see and hear across.
    HalfWall,
}

impl OpeningKind {
    /// Whether sight and sound pass through this when nobody is touching it.
    ///
    /// A door is shut unless somebody opened it and a window between two rooms is glass in a
    /// wall; an archway and a half wall are permanently open. This is the fact an open plan
    /// turns on — two rooms joined by one of these are one space to whoever is standing in
    /// them, whatever the plan calls them.
    pub fn is_open(self) -> bool {
        matches!(self, OpeningKind::Archway | OpeningKind::HalfWall)
    }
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

/// The plan of a flight, looked at from above.
///
/// A straight run is the easy case and the one every plan started with. Real houses turn:
/// a flight runs to a landing, turns a quarter, and carries on — usually because the stairwell
/// is against two walls and a straight run would not fit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StairShape {
    #[default]
    Straight,
    /// A quarter-turn: two runs meeting at a landing.
    L,
}

/// Which way a flight turns at its landing, facing the way you are walking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Handed {
    #[default]
    Right,
    Left,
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
    /// How high the sill stands, in metres. Only meaningful for a [`OpeningKind::HalfWall`] —
    /// a pony wall is about 1.1 m and a kitchen island's back is a little lower.
    ///
    /// Zero means "whatever the drawing uses by default", which keeps every plan drawn before
    /// half walls existed valid rather than silently a metre high.
    #[serde(default, skip_serializing_if = "crate::floorplan::is_zero")]
    pub height: f64,
}

pub(crate) fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

fn is_straight(v: &StairShape) -> bool {
    *v == StairShape::Straight
}

fn is_right(v: &Handed) -> bool {
    *v == Handed::Right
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_id: Option<RoomId>,
}

impl PlanRoom {
    /// Does this room's boundary run through the given point?
    ///
    /// Openings sit *on* a wall, and a wall is shared, so the same point lands on both rooms it
    /// separates — which is exactly what makes it a join. Compared against the room's bounding
    /// box rather than its outline: a cut corner is where a room is missing, and an opening in
    /// a missing corner is a drawing mistake rather than a doorway.
    pub fn touches(&self, x: f64, y: f64, wall: f64) -> bool {
        let slack = wall.max(0.05);
        let (l, r) = (self.x - slack, self.x + self.w + slack);
        let (t, b) = (self.y - slack, self.y + self.h + slack);
        if x < l || x > r || y < t || y > b {
            return false;
        }
        // On the frame of the box, not somewhere out in the middle of the floor.
        let near_v = (x - self.x).abs() <= slack || (x - (self.x + self.w)).abs() <= slack;
        let near_h = (y - self.y).abs() <= slack || (y - (self.y + self.h)).abs() <= slack;
        near_v || near_h
    }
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
    /// Stairs only: straight, or a quarter-turn at a landing.
    ///
    /// Defaulted so that every plan drawn before L-shaped flights existed is still a valid
    /// plan describing a straight run, which is what it was — and left out when it is
    /// straight, so those plans round-trip byte for byte instead of quietly growing a field.
    #[serde(default, skip_serializing_if = "is_straight")]
    pub stair: StairShape,
    /// L-shaped stairs only: which way the flight turns at the landing.
    #[serde(default, skip_serializing_if = "is_right")]
    pub handed: Handed,
    /// L-shaped stairs only: how far along the run the landing sits, as a fraction.
    ///
    /// A fraction rather than a count of treads, for the reason [`Cut`] is one: resizing a
    /// stairwell should move the landing with it instead of leaving it where it was. Zero means
    /// "halfway", so a flight that says nothing gets an even split.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub landing: f64,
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

    /// Which drawn rooms are one space, worked out from the plan rather than declared.
    ///
    /// An open plan is not a kind of room, it is the absence of a wall — so the honest place to
    /// read it off is the drawing, which core already owns. Two rooms joined by an archway or a
    /// half wall are one space to whoever is standing in them; a door or a window does not join
    /// anything, because a door is shut.
    ///
    /// Returned as connected sets, so a kitchen open to a dining room that is open to a living
    /// room comes back as all three. A room with nothing open to it is not returned at all —
    /// the answer is about spaces made of more than one room. Each set is in the order the plan
    /// lists its rooms, so a space reads the way it is drawn rather than the way a hash landed.
    ///
    /// This is what "here" should mean for a voice command: somebody at the kitchen speaker
    /// asking for the lights is standing in one room and looking at three.
    pub fn open_spaces(&self) -> Vec<Vec<String>> {
        // An opening joins the rooms whose outlines it sits on. Cheap and good enough at plan
        // sizes: MAX_PLAN is 60 m, so this is tens of rooms, not thousands.
        let mut parent: BTreeMap<&str, &str> = self.rooms.iter().map(|r| (r.id.as_str(), r.id.as_str())).collect();

        fn find<'a>(parent: &BTreeMap<&'a str, &'a str>, mut id: &'a str) -> &'a str {
            while parent[id] != id {
                id = parent[id];
            }
            id
        }

        for opening in self.openings.iter().filter(|o| o.kind.is_open()) {
            let touching: Vec<&str> = self
                .rooms
                .iter()
                .filter(|r| r.touches(opening.x, opening.y, self.wall))
                .map(|r| r.id.as_str())
                .collect();
            for pair in touching.windows(2) {
                let (a, b) = (find(&parent, pair[0]), find(&parent, pair[1]));
                if a != b {
                    parent.insert(a, b);
                }
            }
        }

        let mut sets: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for room in &self.rooms {
            sets.entry(find(&parent, room.id.as_str()))
                .or_default()
                .push(room.id.clone());
        }
        sets.into_values().filter(|s| s.len() > 1).collect()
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
            // A half wall's height is the one thing about it worth getting wrong: a pony wall
            // is roughly a metre, and a "half wall" at 2.4 m is a wall.
            if opening.kind == OpeningKind::HalfWall && opening.height != 0.0 {
                span(
                    &format!("{at} height"),
                    opening.height,
                    HALF_WALL_MIN,
                    HALF_WALL_MAX,
                    &mut problems,
                );
            } else if opening.kind != OpeningKind::HalfWall && opening.height != 0.0 {
                problems.push(format!("{at}: only a half wall has a height"));
            }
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
            // A landing at the very top or bottom is not a turn, it is a straight run with a
            // step off the side — and it draws as a flight with nothing on one arm.
            if item.stair == StairShape::L && item.landing != 0.0 {
                span(
                    &format!("{at} landing"),
                    item.landing,
                    LANDING_MIN,
                    LANDING_MAX,
                    &mut problems,
                );
            }
            if item.kind != ItemKind::Stairs && item.stair != StairShape::Straight {
                problems.push(format!("{at}: only stairs have a shape"));
            }
            if item.kind == ItemKind::Stairs && !(STEPS_MIN..=STEPS_MAX).contains(&item.steps) {
                problems.push(format!(
                    "{at}: {} treads is outside {STEPS_MIN}–{STEPS_MAX}",
                    item.steps
                ));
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
                stair: StairShape::Straight,
                handed: Handed::Right,
                landing: 0.0,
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
