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
//! # Three things worth knowing
//!
//! **Everything is meters.** Feet are a display concern and never reach this file.
//!
//! **A building is a stack of storeys, and one document.** [`Floorplan`] is the whole
//! building's drawing — one `GET`, one `PUT`, refused or accepted whole — and the floors are
//! inside it. Ids are unique across the document rather than per floor, because [`Placement`]
//! and [`PlanRoom::room_id`] are building-wide keys and a room that had to be found by
//! (storey, id) would make every lookup guess at the floor first.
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
//! restored export, or one `curl` can put a wall six meters thick or a canvas of `NaN` into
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
/// Taller than a house. The count is not a drawing limit — it is a trust boundary, like every
/// other bound here: a document claiming four hundred floors is a fuzzer or a runaway loop, not
/// a building, and every one of them costs a pass in `check` and a canvas in whatever draws.
pub const MAX_STOREYS: usize = 8;
/// Low enough to duck under, high enough for a stairwell to rise through. Bounded rather than
/// taken on trust because a mounting height is measured against it: a sensor recorded three
/// meters up in a room with a 2.4 m ceiling is a typo, and the first place it shows is a coverage
/// answer nobody can trace back to the number that caused it.
pub const CEILING_MIN: f64 = 1.8;
pub const CEILING_MAX: f64 = 8.0;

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
    /// A sofa, a dining table, a fridge. Not a wall and not a floor: a box standing on one,
    /// which is what the other two already are — so furniture is a third kind of [`Item`]
    /// rather than a list of its own on [`Storey`]. That would have been a second box type, a
    /// second id space and a second pass in [`Floorplan::check`], all to say the same thing.
    ///
    /// It is here because "which lights are near the sofa" is a question the house is asked and
    /// cannot answer, and because picking the nearest light by the similarity of its name is
    /// worse than silence. What it needed that an [`ItemKind`] alone could not give is a name:
    /// nothing can ask about a box that has none, so [`Item::name`] is refused empty on this.
    Furniture,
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

/// What a device can see, or light, from where it stands.
///
/// Advisory and deliberately crude: a radius and, for anything pointed, the angle it is pointed
/// through. It is not a lux calculation and it does not know about the wall in the way — it is
/// the difference between "there is a sensor in the kitchen" and "that sensor cannot see the far
/// end of the kitchen", which is the difference between an automation preview that is worth
/// reading and one that is a list of names.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Coverage {
    #[serde(default)]
    pub kind: CoverageKind,
    /// Meters from where the device stands.
    pub range: f64,
    /// How wide the cone is, in degrees. Meaningless for [`CoverageKind::Omni`], and defaulted
    /// rather than required because a `cone` with no angle is a passive infrared sensor and
    /// this is what one of those sees.
    #[serde(default = "default_beam")]
    pub beam_deg: f64,
}

fn default_beam() -> f64 {
    100.0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CoverageKind {
    /// A ceiling lamp, a temperature sensor: something whose direction does not change the
    /// answer.
    #[default]
    Omni,
    /// A spotlight or a sensor that is aimed. [`Pose::heading_deg`] points into the middle of
    /// the cone.
    Cone,
}

/// Where a device stands on a floor, how high, which way it faces, and what it reaches.
///
/// One entry, not a point here and a pose in a second map beside it. Two places recording where
/// a device is are two answers that drift the first time one of them is edited, and the one a
/// reader happens to find is the one it believes.
///
/// Everything past `x`/`y` is optional and left out when it is unset, so an entry nobody has
/// posed serializes as the `{x, y}` it always did, and a plan drawn before any of this existed
/// round-trips byte for byte.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Pose {
    pub x: f64,
    pub y: f64,
    /// Meters above this floor. Zero means nobody has said — not "on the floor", which is where
    /// almost nothing is.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub height: f64,
    /// Which way it faces: degrees clockwise from the page's x axis, 0–360, the same sense
    /// [`Along::H`] runs in. Only read for a [`CoverageKind::Cone`].
    #[serde(default, skip_serializing_if = "is_zero")]
    pub heading_deg: f64,
    /// What it reaches. Absent means nobody has modelled it, which is not the same as a range
    /// of zero — an unmodelled sensor is one to ask about, and a sensor that reaches nothing is
    /// one to move.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<Coverage>,
}

/// An axis-aligned rectangle, in meters. The drawing calls this a box; here it is a `Rect`,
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
    /// The mid-point of the opening, in meters.
    pub x: f64,
    pub y: f64,
    /// How wide, measured along the wall.
    pub width: f64,
    pub along: Along,
    /// How high the sill stands, in meters. Only meaningful for a [`OpeningKind::HalfWall`] —
    /// a pony wall is about 1.1 m and a kitchen island's back is a little lower.
    ///
    /// Zero means "whatever the drawing uses by default", which keeps every plan drawn before
    /// half walls existed valid rather than silently a meter high.
    #[serde(default, skip_serializing_if = "crate::floorplan::is_zero")]
    pub height: f64,
}

pub(crate) fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

fn is_straight(v: &StairShape) -> bool {
    *v == StairShape::Straight
}

fn is_no_turn(v: &u8) -> bool {
    *v == 0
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
    ///
    /// ponytail: the box, and therefore a frame that runs behind a bite. An archway drawn on the
    /// outer edge of an L where the L has been cut away joins that L to whatever is drawn in the
    /// bite, and the wall it names does not exist. Deriving the outline here would move geometry
    /// into core, which the header says core does not do; the upgrade path is `Shape` growing an
    /// `outline()` this can test against, and that is worth writing the day somebody draws a
    /// house where the fitted rectangles stop being enough.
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

    /// Is the point out in the middle of this room's floor?
    ///
    /// Strictly inside the box, which is the one thing [`Self::touches`] cannot say. A room's box
    /// overlaps another room's only where a shape has been bitten away and something drawn in the
    /// bite, so this is how an opening on the inner wall of an L is told apart from one on an
    /// outside wall: both touch exactly one room, and only the interior one stands in the middle
    /// of somebody else's box.
    fn inside(&self, x: f64, y: f64) -> bool {
        x > self.x && x < self.x + self.w && y > self.y && y < self.y + self.h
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
    /// What this one is, when the kind does not already say it: "Sofa", "Dining table", "Back
    /// stairs". Required of [`ItemKind::Furniture`] and optional on everything else, because a
    /// stairwell is a stairwell and a hole in the floor is a hole in the floor.
    ///
    /// Left out when it is empty, so every plan drawn before furniture existed round-trips
    /// unchanged rather than growing a key.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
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

/// One floor of the building, drawn.
///
/// The canvas and the wall thickness are deliberately not here — they belong to the building,
/// on [`Floorplan`]. A first floor drawn to a different wall thickness than the ground floor is
/// a mistake somebody made rather than a fact about the house, and two canvases free to
/// disagree about how big the page is would put the same stairwell in two different places.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Storey {
    /// Stable, and named by [`Placement`]. Never reused: an entry pointing at a storey that was
    /// deleted and then remade under the same id would arrange a room on a floor nobody put it
    /// on, and nothing about the document would look wrong.
    pub id: String,
    /// What the household calls it — "Ground", "First", "Basement".
    pub name: String,
    /// Where it sits in the stack. Ground is 0 and a basement is negative.
    ///
    /// The stack order is this rather than position in the array, so adding a basement to a
    /// drawn house does not renumber the floors above it — and so a `Going::Up` flight can
    /// eventually be matched to the floor at level + 1 rather than to whatever came next.
    pub level: i32,
    /// Floor to ceiling, in meters. Zero means nobody has measured it, which is most houses —
    /// the zero-is-unstated convention [`Opening::height`] already uses, and safe here for the
    /// same reason: there is no building whose ceiling is really at zero.
    ///
    /// It is here because a mounting height means nothing without it. "The sensor is 2.4 m up"
    /// is a fact about a room, not about a device, and the room is the only thing that knows
    /// whether that is the ceiling or head height.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ceiling_height: f64,
    /// How far this floor stands above the ground-floor datum, in meters.
    ///
    /// [`Self::level`] is still the stack order and still the thing [`Floorplan::check`] refuses
    /// two of; this is the measurement, and it is optional because almost nobody has it. An
    /// `Option` rather than the zero-means-unstated used just above, because zero is the one
    /// elevation that is certainly true — of the ground floor, of every house.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevation: Option<f64>,
    #[serde(default)]
    pub rooms: Vec<PlanRoom>,
    #[serde(default)]
    pub openings: Vec<Opening>,
    #[serde(default)]
    pub items: Vec<Item>,
}

impl Default for Storey {
    /// The floor every building has, and most houses here only have.
    ///
    /// Also what a plan drawn before storeys existed turns out to have been all along, which is
    /// why this is a `Default` rather than a constructor: the fold below builds it with
    /// `..Default::default()` and the ground storey is described in exactly one place.
    fn default() -> Self {
        Storey {
            id: "0".into(),
            name: "Ground".into(),
            level: 0,
            ceiling_height: 0.0,
            elevation: None,
            rooms: Vec::new(),
            openings: Vec::new(),
            items: Vec::new(),
        }
    }
}

impl Storey {
    /// Which room something drawn on this floor stands in.
    ///
    /// The counterpart of [`PlanRoom::touches`], which answers about a wall: an opening sits on a
    /// boundary and is therefore in two rooms at once, whereas a sofa, a stairwell or a sensor is
    /// in one. Boxes rather than outlines, the same simplification and the same ceiling
    /// [`PlanRoom::touches`] carries — a device standing in the bite of an L is reported as being
    /// in the L, and the day that is not good enough is the day `Shape` grows an `outline()`.
    ///
    /// First match wins. Two boxes only overlap where one has been bitten away, and something
    /// standing in the overlap belongs to whichever the plan drew first — a guess, but a stable
    /// one, and the alternative is naming the same sofa in two rooms.
    pub fn room_at(&self, x: f64, y: f64) -> Option<&PlanRoom> {
        self.rooms.iter().find(|r| r.inside(x, y))
    }

    /// Which of this floor's rooms each opening sits on, and what kind of opening it is.
    ///
    /// The only place the `touches` test is run. [`Floorplan::neighbours`] and
    /// [`Floorplan::open_spaces`] both want this reading and want it differently — one keeps the
    /// kind, the other only asks whether it is open — and two loops over the same test are two
    /// answers to "which rooms does this wall separate" that can drift apart, with a fix to one
    /// of them silently missing the other.
    ///
    /// `None` on the right of a pair is an opening touching one room only: an exterior window or
    /// door, which is how a room says it has daylight.
    ///
    /// Takes the wall thickness rather than holding one, because it belongs to the building. A
    /// floor has no opinion on how thick a wall is drawn.
    fn joins(&self, wall: f64) -> Vec<(&str, Option<&str>, OpeningKind)> {
        let mut out = Vec::new();
        for opening in &self.openings {
            // Cheap and good enough at plan sizes: MAX_PLAN is 60 m, so this is tens of rooms
            // crossed with tens of openings, not thousands.
            let touching: Vec<&str> = self
                .rooms
                .iter()
                .filter(|r| r.touches(opening.x, opening.y, wall))
                .map(|r| r.id.as_str())
                .collect();
            match touching.as_slice() {
                [] => {}
                // One room, and not standing in the middle of another one's floor: an outside
                // wall. The guard is what stops the inner wall of an L being called the outdoors
                // — `touches` reads the bounding box, so a study drawn in an L's bite is the only
                // room the door between them lands on, and without this the card would tell the
                // model that study has a door to the garden. It opens into the living room. We
                // cannot say whose wall it is without the outline, and silence is the answer this
                // file prefers to a confident wrong one.
                [only]
                    if !self
                        .rooms
                        .iter()
                        .any(|r| r.id != *only && r.inside(opening.x, opening.y)) =>
                {
                    out.push((*only, None, opening.kind))
                }
                [_] => {}
                // Every pair, not consecutive ones. Three rooms meet at a corner more often than
                // it sounds — an archway there is three neighbours, and `windows(2)` reported two
                // of them, chosen by the order the rooms happened to sit in the array. Reordering
                // the document changed which rooms the model was told are next to each other, and
                // nothing about the document explained why. `open_spaces` is unaffected either
                // way: union-find is transitive, so the extra pairs join nothing new.
                many => {
                    for (i, a) in many.iter().enumerate() {
                        for b in &many[i + 1..] {
                            out.push((*a, Some(*b), opening.kind));
                        }
                    }
                }
            }
        }
        out
    }
}

/// Which storey something is arranged on, and where on it.
///
/// The floor rides on the entry rather than the map being split per floor. A room is on exactly
/// one storey, and a `BTreeMap<StoreyId, BTreeMap<RoomId, Rect>>` would both make "which floor
/// is the kitchen on" a search instead of a lookup and let the same room be arranged on two
/// floors at once — which is not something a room can do.
///
/// Serialized flat, so an entry is the old `{x, y, w, h}` with one key added rather than a
/// nesting every reader would have to learn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct On<T> {
    /// A [`Storey::id`]. Empty only in a document written before storeys existed, and filled in
    /// with the ground floor while that document is read — see [`Wire`].
    #[serde(default)]
    pub storey: String,
    #[serde(flatten)]
    pub at: T,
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
    pub rooms: BTreeMap<RoomId, On<Rect>>,
    /// Keyed by binding id — the thing every command names — not by device.
    #[serde(default)]
    pub devices: BTreeMap<BindingId, On<Pose>>,
}

/// A scan or a photograph to trace over, and where it sits on the canvas.
///
/// The picture itself is **not** here. The project is re-serialized into `config.db` after every
/// non-GET request the controller answers, so a two-megabyte photograph riding in this document
/// would put a two-megabyte write on the path of pressing a light switch. This is where it sits
/// and how faint it is drawn; the bytes live in a row of their own — see `Store::save_underlay`.
///
/// One per building rather than one per storey. Somebody tracing a two-storey house re-drops the
/// first-floor scan when they get to it, which is a drop and a calibration; carrying a picture per
/// floor would mean a document that can hold eight of them and an export that carries all eight
/// long after every wall in the house has been traced.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Underlay {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    /// Quarter turns clockwise, 0–3. A photograph of a paper plan is often sideways; it is almost
    /// never three degrees off, and a picture at three degrees is one to straighten before
    /// importing rather than a rotation to model — a free angle here would be a second geometry
    /// in a file whose whole argument is that a shape is parameters.
    #[serde(default, skip_serializing_if = "is_no_turn")]
    pub turn: u8,
    /// How faint, 0.05–1. Zero means whatever the drawing uses by default, so a plan that says
    /// nothing about it is still a plan rather than an invisible picture.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fade: f64,
}

/// The whole building's drawing: one document, replaced whole.
///
/// Multi-storey, but still one `GET /floorplan` and one `PUT`. A house is drawn by one person
/// at a board and refused or accepted as a piece, and a per-floor endpoint would mean storing
/// the drawable half of a building.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "Wire")]
pub struct Floorplan {
    /// The canvas, in meters. The building's, not a floor's — see [`Storey`].
    pub w: f64,
    pub h: f64,
    pub wall: f64,
    pub storeys: Vec<Storey>,
    pub placement: Placement,
    /// Appended last, and left out entirely when there is none, so that every plan drawn before
    /// tracing existed serializes byte for byte the way it always did — the guard `Opening::height`
    /// and `Item::stair` already carry, for the reason written above them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub underlay: Option<Underlay>,
}

/// Both shapes of the document on the way in, so that reading one cannot lose the other.
///
/// Storeys arrived after houses had been drawn, and the plans already sitting in people's
/// `config.db` are `{w, h, wall, rooms, openings, items, placement}`. A `#[serde(default)]` on
/// `storeys` would have read one of those as a building with no floors — somebody's house
/// deserialized into nothing, and then written back that way by the next request that changes
/// anything, which is most of them. So the old field names are still read and folded onto the
/// ground storey.
///
/// Only the new shape is ever written. Re-emitting the old one for single-storey plans would be
/// two serializers free to disagree, and the disagreement would be silent.
///
/// That trade is one-way, and this is where it is written down. A controller rolled back to a
/// build from before storeys reads a `storeys` document as a house with nothing in it: the old
/// struct carries `#[serde(default)]` on `rooms`, `openings` and `items` and has never heard of
/// `storeys`, so it does not error — and its `check` on that empty plan is empty too, so nothing
/// refuses it. The first request that changes anything then writes the empty drawing back over
/// `config.db`, and nothing journals a plan edit, so the walls are gone in both directions.
/// **Take an `/export` before rolling a controller back past this commit.**
#[derive(Deserialize)]
struct Wire {
    w: f64,
    h: f64,
    wall: f64,
    /// `Option<Vec<_>>` rather than a plain `Vec`: absent and `[]` have to be told apart. Absent
    /// is a plan from before this existed; `[]` is a writer that means it, and `check` refuses
    /// it rather than this quietly inventing a floor. The `#[serde(default)]` is what turns
    /// absent into `None` instead of an error.
    #[serde(default)]
    storeys: Option<Vec<Storey>>,
    #[serde(default)]
    rooms: Vec<PlanRoom>,
    #[serde(default)]
    openings: Vec<Opening>,
    #[serde(default)]
    items: Vec<Item>,
    #[serde(default)]
    placement: Placement,
    /// Carried through rather than reconstructed. Every field of `Floorplan` has to appear here
    /// or it is silently dropped on the way in — `#[serde(from = "Wire")]` means this struct, not
    /// the one above it, is what a `PUT` body is read into — and a drafting aid that vanished on
    /// the first save after it was calibrated would look like the calibration had failed.
    #[serde(default)]
    underlay: Option<Underlay>,
}

impl From<Wire> for Floorplan {
    fn from(wire: Wire) -> Self {
        // A document carrying both is one a new writer produced: `rooms` at the top is what an
        // old writer put there and a new one never does, so `storeys` wins and the stray arrays
        // are dropped rather than folded in as a phantom extra floor.
        let storeys = wire.storeys.unwrap_or(vec![Storey {
            rooms: wire.rooms,
            openings: wire.openings,
            items: wire.items,
            ..Storey::default()
        }]);
        let mut placement = wire.placement;
        // An arrangement written before storeys existed says where but not which floor, and
        // there was only ever one floor for it to have meant.
        let ground = storeys.first().map(|s| s.id.clone()).unwrap_or_default();
        for storey in placement
            .rooms
            .values_mut()
            .map(|on| &mut on.storey)
            .chain(placement.devices.values_mut().map(|on| &mut on.storey))
        {
            if storey.is_empty() {
                *storey = ground.clone();
            }
        }
        Floorplan {
            w: wire.w,
            h: wire.h,
            wall: wire.wall,
            storeys,
            placement,
            underlay: wire.underlay,
        }
    }
}

impl Default for Floorplan {
    fn default() -> Self {
        Floorplan {
            w: DEFAULT_PLAN.0,
            h: DEFAULT_PLAN.1,
            wall: DEFAULT_WALL,
            // A floor, not none. An editor opening onto a building with no storeys has no
            // canvas to draw the first wall on.
            storeys: vec![Storey::default()],
            placement: Placement::default(),
            underlay: None,
        }
    }
}

impl Floorplan {
    /// Nothing has been drawn. Not the same as "no floorplan": an empty canvas with the
    /// walls set thick is still a decision somebody made.
    ///
    /// Storeys with nothing on them do not count as drawn either — a fresh canvas has one, and
    /// this is what gates whether the house has spatial knowledge to offer at all.
    pub fn is_empty(&self) -> bool {
        self.storeys
            .iter()
            .all(|s| s.rooms.is_empty() && s.openings.is_empty() && s.items.is_empty())
    }

    /// Every drawn room in the building, floor by floor.
    ///
    /// A room id is unique across the whole document rather than per storey, so anything
    /// resolving a shape by id wants this rather than a floor to search in — a caller made to
    /// pick the floor first would be guessing at the very thing it was asking about.
    pub fn rooms(&self) -> impl Iterator<Item = &PlanRoom> {
        self.storeys.iter().flat_map(|s| s.rooms.iter())
    }

    /// The storey a core room was drawn on, and the shape that says it is that room.
    ///
    /// `None` for a room nobody has drawn, which is most rooms in most houses — and the caller's
    /// cue to say nothing rather than to guess. The first match wins if two shapes claim the same
    /// room; nothing refuses that, and picking one is better than describing a room twice.
    pub fn drawn(&self, room: RoomId) -> Option<(&Storey, &PlanRoom)> {
        self.storeys.iter().find_map(|s| {
            s.rooms
                .iter()
                .find(|r| r.room_id == Some(room))
                .map(|r| (s, r))
        })
    }

    /// Which drawn rooms share a wall, and what is in it.
    ///
    /// The reading [`Self::open_spaces`] does, kept whole. That one needs to know only whether an
    /// opening joins, so it throws the kind away — but a door and an archway mean genuinely
    /// different things to a request about light or sound, and a door is still the fact that you
    /// can walk from the kitchen to the hall.
    ///
    /// Floor by floor, and pairs come out in plan order, so the answer reads the way the house is
    /// drawn. Two rooms on different storeys are never neighbours however their boxes overlap on
    /// the page: an archway joins two rooms, and what joins two floors is a stairwell.
    ///
    /// `None` on the right of a pair is the outdoors — an opening touching one room only.
    pub fn neighbours(&self) -> Vec<(&str, Option<&str>, OpeningKind)> {
        self.storeys
            .iter()
            .flat_map(|s| s.joins(self.wall))
            .collect()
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
    ///
    /// Read one storey at a time. Two rooms on different floors do not share a wall however
    /// their boxes overlap on the page — the plan is a stack of drawings, not one drawing — so
    /// an archway can never join the kitchen to a bedroom above it. What joins floors is a
    /// stairwell, and a stairwell is not an opening.
    ///
    /// The answer stays one flat list of room ids because a room id is unique across the whole
    /// document, which [`Self::check`] refuses to let slip. Nothing reading a set has to know
    /// which floor it came from in order to look its rooms up.
    ///
    /// The open half of [`Self::neighbours`]: both read the same `Storey::joins`, so they cannot
    /// come to disagree about which rooms a wall separates.
    pub fn open_spaces(&self) -> Vec<Vec<String>> {
        fn find<'a>(parent: &BTreeMap<&'a str, &'a str>, mut id: &'a str) -> &'a str {
            while parent[id] != id {
                id = parent[id];
            }
            id
        }

        let mut spaces = Vec::new();
        for storey in &self.storeys {
            // An opening joins the rooms whose outlines it sits on.
            let mut parent: BTreeMap<&str, &str> = storey
                .rooms
                .iter()
                .map(|r| (r.id.as_str(), r.id.as_str()))
                .collect();

            // One storey at a time rather than off `neighbours`, because the union-find below is
            // per floor and `find` would index a room that is not in this floor's map.
            for (a, b, _) in storey
                .joins(self.wall)
                .into_iter()
                .filter(|(_, b, kind)| b.is_some() && kind.is_open())
            {
                let (a, b) = (find(&parent, a), find(&parent, b.expect("filtered")));
                if a != b {
                    parent.insert(a, b);
                }
            }

            let mut sets: BTreeMap<&str, Vec<String>> = BTreeMap::new();
            for room in &storey.rooms {
                sets.entry(find(&parent, room.id.as_str()))
                    .or_default()
                    .push(room.id.clone());
            }
            spaces.extend(sets.into_values().filter(|s| s.len() > 1));
        }
        spaces
    }

    /// Which floors the drawing joins, and therefore where you can walk from one to another.
    ///
    /// Derived rather than declared, for the reason [`Self::open_spaces`] is derived: a
    /// `to_floor` on a stairwell would be a second fact about the same flight, free to name a
    /// floor the drawing plainly does not reach, and nothing in the document could say which of
    /// the two was wrong. A flight going up out of one floor and a flight coming down onto the
    /// floor above, drawn over the same piece of the page, are the two ends of one staircase —
    /// and that is how a two-storey plan is drawn anyway, because the stairwell takes floor
    /// space on both floors and something has to be drawn in it.
    ///
    /// What it costs is a house whose upstairs nobody drew: nothing overlaps, so nothing is
    /// reported. That is the answer this file prefers — a link asserted by a field no one
    /// checked against the walls is how "the light at the top of the stairs" comes to mean a
    /// light in a different room.
    ///
    /// Pairs are `(lower, upper)` storey ids, one per pair of floors however many flights run
    /// between them: two staircases are not two connections, they are one fact twice.
    pub fn flights_between(&self) -> Vec<(&str, &str)> {
        fn flights(storey: &Storey, going: Going) -> impl Iterator<Item = &Item> {
            storey
                .items
                .iter()
                .filter(move |i| i.kind == ItemKind::Stairs && i.going == going)
        }
        let mut out = Vec::new();
        for lower in &self.storeys {
            // The floor above is the one a level up, not the next in the array. Adding a
            // basement to a drawn house does not move the first floor.
            let Some(upper) = self.storeys.iter().find(|s| s.level == lower.level + 1) else {
                continue;
            };
            let joined = flights(lower, Going::Up).any(|up| {
                // Boxes, not outlines. A flight is a rectangle on the page, and a stairwell
                // drawn on two floors is the same rectangle twice give or take where somebody
                // stopped dragging — so overlap, not equality.
                flights(upper, Going::Down).any(|down| {
                    up.x < down.x + down.w
                        && down.x < up.x + up.w
                        && up.y < down.y + down.h
                        && down.y < up.y + up.h
                })
            });
            if joined {
                out.push((lower.id.as_str(), upper.id.as_str()));
            }
        }
        out
    }

    /// Which drawn rooms a placed device can see, or light, from where it stands.
    ///
    /// The question [`Coverage`] exists for, and the one thing on this plan that no amount of
    /// reading a room's name can answer: a sensor in the corner of a through-room does not see
    /// the far end of it, and a lamp in the hall does not light the landing.
    ///
    /// Two facts decide it, and both are already drawn:
    ///
    /// **Reach** — the room's center is inside the radius, and inside the beam if the device is
    /// pointed. The center of the *box*, not of the shape, which is the simplification
    /// [`PlanRoom::touches`] makes and carries the same ceiling: on an L whose bite is most of the
    /// box, the point measured to is not standing in the room.
    ///
    /// **Walls** — a floorplan has no wall objects, because a wall here is the edge two rooms
    /// share. So what sight passes through is read off the openings in those edges, which is
    /// exactly what [`Self::open_spaces`] already computes: an archway or a half wall joins two
    /// rooms into one space and a shut door does not. That is the same answer a ray traced against
    /// barriers gave, out of the drawing rather than out of a second geometry — and it is why a
    /// range alone is never enough, a 6 m sensor being a very different thing in a bedroom than in
    /// an open plan.
    ///
    /// Empty for a device nobody has given a coverage to, which is most of them, and empty for a
    /// range of zero — both mean "not modelled", and a caller can say so rather than implying the
    /// device is blind.
    pub fn covered_rooms(&self, on: &On<Pose>) -> Vec<&str> {
        let Some(coverage) = on.at.coverage else {
            return Vec::new();
        };
        let Some(storey) = self.storeys.iter().find(|s| s.id == on.storey) else {
            return Vec::new();
        };
        // A device standing in no drawn room — dropped in a hall nobody outlined — is taken at
        // its reach alone. There are no walls recorded between it and anything, so there is
        // nothing to subtract; the alternative is calling a sensor somebody placed and posed
        // blind, which is the less useful of the two imperfect answers.
        let space = storey.room_at(on.at.x, on.at.y).map(|here| {
            self.open_spaces()
                .into_iter()
                .find(|space| space.iter().any(|id| *id == here.id))
                .unwrap_or_else(|| vec![here.id.clone()])
        });
        storey
            .rooms
            .iter()
            .filter(|r| covers(&on.at, &coverage, r.x + r.w / 2.0, r.y + r.h / 2.0))
            .filter(|r| space.as_ref().is_none_or(|space| space.contains(&r.id)))
            .map(|r| r.id.as_str())
            .collect()
    }

    /// Everything wrong with this plan, in the order it was found. Empty means drawable.
    ///
    /// Reported as a list rather than one error because a plan arrives whole: an installer who
    /// pasted an export with three bad rooms wants all three, not one per round trip.
    pub fn check(&self) -> Vec<String> {
        let mut problems = Vec::new();

        span("canvas width", self.w, MIN_PLAN, MAX_PLAN, &mut problems);
        span("canvas height", self.h, MIN_PLAN, MAX_PLAN, &mut problems);
        span(
            "wall thickness",
            self.wall,
            WALL_MIN,
            WALL_MAX,
            &mut problems,
        );

        if self.storeys.is_empty() {
            problems.push("a building with no storeys has nowhere to draw".into());
        }
        if self.storeys.len() > MAX_STOREYS {
            problems.push(format!(
                "{} storeys, and a house has at most {MAX_STOREYS}",
                self.storeys.len()
            ));
        }

        // One set for the whole document, not one per floor. A room id is what `Placement` and
        // `PlanRoom::room_id` key on, so the same id on two floors is two shapes answering to
        // one name — and whichever of them a lookup found first would win silently.
        let mut seen = std::collections::BTreeSet::new();
        let mut levels = std::collections::BTreeSet::new();
        for storey in &self.storeys {
            let floor = format!("storey `{}`", label(&storey.id, &storey.name));
            if storey.id.is_empty() {
                // An empty id is also how an arrangement says "nobody has told me which floor",
                // so a storey with one would swallow every unplaced entry in the document.
                problems.push(format!(
                    "{floor}: a storey needs an id, because a placement names one"
                ));
            }
            if !seen.insert(("storey", storey.id.as_str())) {
                problems.push(format!("{floor}: two storeys share the id `{}`", storey.id));
            }
            if !levels.insert(storey.level) {
                problems.push(format!(
                    "{floor}: two storeys are at level {}",
                    storey.level
                ));
            }
            if storey.ceiling_height != 0.0 {
                span(
                    &format!("{floor} ceiling height"),
                    storey.ceiling_height,
                    CEILING_MIN,
                    CEILING_MAX,
                    &mut problems,
                );
            }
            if let Some(elevation) = storey.elevation {
                finite(&floor, "elevation", elevation, &mut problems);
            }

            for room in &storey.rooms {
                let at = format!("room `{}`", label(&room.id, &room.name));
                if !seen.insert(("room", room.id.as_str())) {
                    problems.push(format!("{at}: two rooms share the id `{}`", room.id));
                }
                finite(&at, "x", room.x, &mut problems);
                finite(&at, "y", room.y, &mut problems);
                span(
                    &format!("{at} width"),
                    room.w,
                    MIN_ROOM,
                    MAX_PLAN,
                    &mut problems,
                );
                span(
                    &format!("{at} height"),
                    room.h,
                    MIN_ROOM,
                    MAX_PLAN,
                    &mut problems,
                );
                // The cut is clamped to 0.1–0.9 when the outline is derived, so a value outside
                // that is not a shape anyone will see — it is a number that got away.
                span(
                    &format!("{at} cut width"),
                    room.cut.w,
                    0.1,
                    0.9,
                    &mut problems,
                );
                span(
                    &format!("{at} cut height"),
                    room.cut.h,
                    0.1,
                    0.9,
                    &mut problems,
                );
                turn(&at, room.turn, &mut problems);
            }

            for opening in &storey.openings {
                let at = format!("{:?} `{}`", opening.kind, opening.id);
                if !seen.insert(("opening", opening.id.as_str())) {
                    problems.push(format!("{at}: two openings share that id"));
                }
                finite(&at, "x", opening.x, &mut problems);
                finite(&at, "y", opening.y, &mut problems);
                span(
                    &format!("{at} width"),
                    opening.width,
                    0.1,
                    MAX_PLAN,
                    &mut problems,
                );
                // A half wall's height is the one thing about it worth getting wrong: a pony
                // wall is roughly a meter, and a "half wall" at 2.4 m is a wall.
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

            for item in &storey.items {
                let at = format!("{:?} `{}`", item.kind, item.id);
                if !seen.insert(("item", item.id.as_str())) {
                    problems.push(format!("{at}: two items share that id"));
                }
                finite(&at, "x", item.x, &mut problems);
                finite(&at, "y", item.y, &mut problems);
                span(
                    &format!("{at} width"),
                    item.w,
                    MIN_ITEM,
                    MAX_PLAN,
                    &mut problems,
                );
                span(
                    &format!("{at} height"),
                    item.h,
                    MIN_ITEM,
                    MAX_PLAN,
                    &mut problems,
                );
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
                // The one thing furniture is for. A box in the corner of the dining room called
                // nothing answers no question anybody has; it is the name that makes "where is
                // the sofa" answerable, and an unnamed one is a drag somebody abandoned.
                if item.kind == ItemKind::Furniture && item.name.trim().is_empty() {
                    problems.push(format!("{at}: furniture needs a name to be worth drawing"));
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
        }

        // `level` is the stack order and `elevation` is the measurement, and two facts about the
        // same thing can disagree. A first floor measured below the ground floor makes "the floor
        // above" and "the floor higher up" different answers to one question, and neither storey
        // looks wrong on its own. Only the floors that state one are compared: a house that has
        // measured half its floors is an ordinary half-finished survey, not a contradiction.
        let mut stack: Vec<(i32, f64)> = self
            .storeys
            .iter()
            .filter_map(|s| s.elevation.map(|e| (s.level, e)))
            .collect();
        stack.sort_by_key(|(level, _)| *level);
        if stack.windows(2).any(|pair| pair[1].1 <= pair[0].1) {
            problems.push("the storeys' elevations do not climb with their levels".into());
        }

        let drawn = |storey: &str| self.storeys.iter().any(|s| s.id == storey);
        for (id, on) in &self.placement.rooms {
            let at = format!("placement of room {id}");
            if !drawn(&on.storey) {
                problems.push(format!("{at}: there is no storey `{}`", on.storey));
            }
            // Naming a storey that exists is not enough when a shape already says which floor
            // this room is on. The room card reads one fact from each — the rectangle from here,
            // the floor's name from the shape — so a document where the two disagree reports a
            // first-floor rectangle as being on the ground, in one sentence, with neither half
            // flagged. No editor writes that today; `Placement` is reached over `PUT /floorplan`
            // and the storey key is new, so nothing has ever had to agree before.
            if let Some((s, _)) = self.drawn(*id)
                && s.id != on.storey
            {
                problems.push(format!(
                    "{at}: arranged on storey `{}` but its shape is drawn on `{}`",
                    on.storey, s.id
                ));
            }
            finite(&at, "x", on.at.x, &mut problems);
            finite(&at, "y", on.at.y, &mut problems);
            // MIN_ROOM rather than zero. A zero-area arrangement is not an arrangement, it is a
            // drag that never started — and whatever draws divides by it to lay the devices out
            // inside, which puts every one of them outside the room.
            span(
                &format!("{at} width"),
                on.at.w,
                MIN_ROOM,
                MAX_PLAN,
                &mut problems,
            );
            span(
                &format!("{at} height"),
                on.at.h,
                MIN_ROOM,
                MAX_PLAN,
                &mut problems,
            );
        }
        for (id, on) in &self.placement.devices {
            let at = format!("placement of binding {id}");
            let storey = self.storeys.iter().find(|s| s.id == on.storey);
            if storey.is_none() {
                problems.push(format!("{at}: there is no storey `{}`", on.storey));
            }
            finite(&at, "x", on.at.x, &mut problems);
            finite(&at, "y", on.at.y, &mut problems);
            // Against this floor's own ceiling where it has one, and the tallest a ceiling may
            // be where it has not. A sensor recorded above the ceiling is not a mounting height,
            // it is a number in the wrong box — and it is the number every coverage answer about
            // that sensor is then computed from.
            let ceiling = storey
                .map(|s| s.ceiling_height)
                .filter(|h| *h != 0.0)
                .unwrap_or(CEILING_MAX);
            span(
                &format!("{at} height"),
                on.at.height,
                0.0,
                ceiling,
                &mut problems,
            );
            span(
                &format!("{at} heading"),
                on.at.heading_deg,
                0.0,
                360.0,
                &mut problems,
            );
            if let Some(coverage) = &on.at.coverage {
                // MAX_PLAN rather than a bound of its own: the widest canvas is 60 m, so a range
                // past it is "everywhere" written twice, and a range of 4,000 is a unit mistake
                // — someone's millimeters — which is exactly what this file exists to catch.
                span(
                    &format!("{at} coverage range"),
                    coverage.range,
                    0.0,
                    MAX_PLAN,
                    &mut problems,
                );
                span(
                    &format!("{at} coverage beam"),
                    coverage.beam_deg,
                    1.0,
                    360.0,
                    &mut problems,
                );
            }
        }

        if let Some(u) = &self.underlay {
            let at = "underlay";
            finite(at, "x", u.x, &mut problems);
            finite(at, "y", u.y, &mut problems);
            // 0.1 rather than MIN_ROOM. A mis-calibration that collapses the picture to nothing is
            // worth refusing — it is unrecoverable by dragging, because there is nothing left on
            // screen to take hold of — but an underlay is not a room and has no floor to inherit
            // one from: a photograph of a single doorway is a legitimate thing to trace over.
            span("underlay width", u.w, 0.1, MAX_PLAN, &mut problems);
            span("underlay height", u.h, 0.1, MAX_PLAN, &mut problems);
            turn(at, u.turn, &mut problems);
            if u.fade != 0.0 {
                span("underlay fade", u.fade, 0.05, 1.0, &mut problems);
            }
        }

        problems
    }

    /// Forget a core room: unlink any shape claiming to be it, and drop where it sat.
    ///
    /// Called when a room is removed from the project. A shape pointing at a room that no
    /// longer exists is worse than an unlinked one — the live plan would keep drawing it and
    /// nothing would ever fill it in.
    pub fn forget_room(&mut self, room: RoomId) {
        // Every floor. A shape's link is building-wide, so the one claiming this room is not
        // necessarily on the floor anybody was looking at when the room was deleted.
        for shape in self.storeys.iter_mut().flat_map(|s| &mut s.rooms) {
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

/// Does this device's coverage reach that point?
///
/// `!(range > 0.0)` rather than `range <= 0.0`, so a `NaN` that got past `check` — a document
/// written by something that is not the editor — reaches nothing instead of everything.
fn covers(pose: &Pose, coverage: &Coverage, x: f64, y: f64) -> bool {
    if !(coverage.range > 0.0) {
        return false;
    }
    let (dx, dy) = (x - pose.x, y - pose.y);
    if dx.hypot(dy) > coverage.range {
        return false;
    }
    if coverage.kind == CoverageKind::Omni {
        return true;
    }
    // Half the beam either side of where it points, on a circle: the `+ 540` before the modulo is
    // what folds a difference of 350° into the 10° it really is, so a cone pointed just past north
    // still covers what is just before it.
    let off = ((dy.atan2(dx).to_degrees() - pose.heading_deg + 540.0) % 360.0 - 180.0).abs();
    off <= coverage.beam_deg / 2.0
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

    /// The ground floor with something on it. Most of these are about one storey, because most
    /// of what `check` looks at does not care which floor it is standing on.
    fn floor(rooms: Vec<PlanRoom>) -> Vec<Storey> {
        vec![Storey {
            rooms,
            ..Default::default()
        }]
    }

    /// The legacy document shape, verbatim: no `storeys`, everything at the top.
    ///
    /// The same fixture `tests/floorplan_api.rs` sends over a socket, and the shape sitting in
    /// every `config.db` written before this change.
    fn as_drawn_before_storeys() -> serde_json::Value {
        serde_json::json!({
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
        })
    }

    #[test]
    fn an_empty_plan_is_drawable() {
        assert!(Floorplan::default().check().is_empty());
        assert!(Floorplan::default().is_empty());
    }

    #[test]
    fn a_wall_six_meters_thick_is_refused() {
        let plan = Floorplan {
            wall: 6.0,
            ..Default::default()
        };
        assert_eq!(plan.check().len(), 1);
    }

    #[test]
    fn nan_is_refused_rather_than_stored() {
        let plan = Floorplan {
            storeys: floor(vec![PlanRoom {
                x: f64::NAN,
                ..room("a")
            }]),
            ..Default::default()
        };
        assert!(plan.check().iter().any(|p| p.contains("not a number")));
    }

    #[test]
    fn every_problem_is_reported_not_just_the_first() {
        let plan = Floorplan {
            w: 0.0,
            wall: 9.0,
            storeys: floor(vec![PlanRoom {
                w: 0.1,
                turn: 7,
                ..room("a")
            }]),
            ..Default::default()
        };
        assert_eq!(plan.check().len(), 4);
    }

    #[test]
    fn two_rooms_cannot_share_an_id() {
        let plan = Floorplan {
            storeys: floor(vec![room("a"), room("a")]),
            ..Default::default()
        };
        assert!(plan.check().iter().any(|p| p.contains("share the id")));
    }

    /// Building-wide, not per floor. A room id is what `Placement` and `PlanRoom::room_id` key
    /// on, so the same one upstairs and down is two shapes answering to one name and whichever
    /// a lookup reached first would win.
    #[test]
    fn a_room_id_cannot_be_reused_on_another_storey() {
        let plan = Floorplan {
            storeys: vec![
                Storey {
                    rooms: vec![room("a")],
                    ..Default::default()
                },
                Storey {
                    id: "1".into(),
                    name: "First".into(),
                    level: 1,
                    rooms: vec![room("a")],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert!(plan.check().iter().any(|p| p.contains("share the id")));
    }

    #[test]
    fn two_storeys_cannot_share_an_id_or_a_level() {
        let twice = |id: &str, level: i32| Floorplan {
            storeys: vec![
                Storey::default(),
                Storey {
                    id: id.into(),
                    name: "First".into(),
                    level,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert!(
            twice("0", 1)
                .check()
                .iter()
                .any(|p| p.contains("share the id"))
        );
        assert!(
            twice("1", 0)
                .check()
                .iter()
                .any(|p| p.contains("at level 0"))
        );
        assert!(
            twice("1", 1).check().is_empty(),
            "a second floor is not a problem"
        );
    }

    #[test]
    fn a_tower_block_is_refused() {
        let plan = Floorplan {
            storeys: (0..MAX_STOREYS as i32 + 1)
                .map(|n| Storey {
                    id: n.to_string(),
                    name: n.to_string(),
                    level: n,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        assert!(plan.check().iter().any(|p| p.contains("at most")));
    }

    /// `storeys: []` is a writer that meant it, and a building with no floors has no canvas to
    /// draw the first wall on. Distinct from a document with no `storeys` key at all, which is
    /// an old plan and becomes the ground floor.
    #[test]
    fn a_building_with_no_floors_is_refused() {
        let plan: Floorplan = serde_json::from_value(serde_json::json!(
            { "w": 10.4, "h": 7.3, "wall": 0.2, "storeys": [] }
        ))
        .unwrap();
        assert!(plan.check().iter().any(|p| p.contains("no storeys")));
    }

    #[test]
    fn an_arrangement_on_a_storey_nobody_drew_is_refused() {
        let mut plan = Floorplan::default();
        plan.placement.rooms.insert(
            7,
            On {
                storey: "attic".into(),
                at: Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 3.0,
                    h: 3.0,
                },
            },
        );
        assert!(plan.check().iter().any(|p| p.contains("no storey `attic`")));
    }

    /// Naming a storey that exists is not enough. The room card reads the rectangle from the
    /// arrangement and the floor's name from the shape, so a document where those two disagree
    /// reports a first-floor rectangle as being on the ground — one sentence, two floors, and
    /// neither half looks wrong on its own.
    #[test]
    fn a_room_arranged_on_one_floor_and_drawn_on_another_is_refused() {
        let mut plan = Floorplan {
            storeys: vec![
                Storey {
                    rooms: vec![PlanRoom {
                        room_id: Some(7),
                        ..room("a")
                    }],
                    ..Default::default()
                },
                Storey {
                    id: "1".into(),
                    name: "First".into(),
                    level: 1,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        plan.placement.rooms.insert(
            7,
            On {
                storey: "1".into(),
                at: Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 9.9,
                    h: 9.9,
                },
            },
        );
        assert!(
            plan.check().iter().any(|p| p.contains("drawn on `0`")),
            "{:?}",
            plan.check()
        );

        // Agreeing is not a problem, and neither is an arrangement for a room nobody drew —
        // that is the ordinary sparse case this map is built for.
        plan.placement.rooms.get_mut(&7).unwrap().storey = "0".into();
        assert!(plan.check().is_empty(), "{:?}", plan.check());
    }

    /// A zero-area arrangement is a drag that never started, and whatever draws divides by it
    /// to lay out the devices inside — which throws every one of them outside the room.
    #[test]
    fn a_room_arranged_into_nothing_is_refused() {
        let mut plan = Floorplan::default();
        plan.placement.rooms.insert(
            7,
            On {
                storey: "0".into(),
                at: Rect {
                    x: 1.0,
                    y: 1.0,
                    w: 0.0,
                    h: 0.0,
                },
            },
        );
        assert_eq!(plan.check().len(), 2, "{:?}", plan.check());
    }

    #[test]
    fn an_id_is_only_unique_among_its_own_kind() {
        // A room and a stair both called `1` is not a clash: nothing ever looks one up
        // without knowing which list it is in.
        let plan = Floorplan {
            storeys: vec![Storey {
                rooms: vec![room("1")],
                items: vec![Item {
                    id: "1".into(),
                    kind: ItemKind::Stairs,
                    name: String::new(),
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
            }],
            ..Default::default()
        };
        assert!(plan.check().is_empty());
    }

    #[test]
    fn removing_a_room_unlinks_the_shape_that_was_it() {
        let mut plan = Floorplan {
            storeys: floor(vec![PlanRoom {
                room_id: Some(7),
                ..room("a")
            }]),
            ..Default::default()
        };
        plan.placement.rooms.insert(
            7,
            On {
                storey: "0".into(),
                at: Rect {
                    x: 0.0,
                    y: 0.0,
                    w: 1.0,
                    h: 1.0,
                },
            },
        );
        plan.forget_room(7);
        assert_eq!(plan.storeys[0].rooms[0].room_id, None);
        assert!(plan.placement.rooms.is_empty());
        // The drawing survives. Losing the walls because a room was deleted would be a
        // strange thing for a floorplan to do.
        assert_eq!(plan.rooms().count(), 1);
    }

    #[test]
    fn it_round_trips_through_the_shape_the_drawing_uses() {
        let json = serde_json::json!({
            "w": 10.4, "h": 7.3, "wall": 0.2,
            "storeys": [{
                "id": "0", "name": "Ground", "level": 0,
                "rooms": [{
                    "id": "r1", "name": "Kitchen", "shape": "l",
                    "x": 1.0, "y": 1.0, "w": 4.0, "h": 3.5,
                    "cut": { "w": 0.4, "h": 0.4 }, "turn": 1, "roomId": 3
                }],
                "openings": [{ "id": "o1", "kind": "door", "x": 1.0, "y": 2.0,
                               "width": 0.9, "along": "v" }],
                "items": [{ "id": "i1", "kind": "stairs", "x": 5.0, "y": 1.0, "w": 1.0,
                            "h": 3.0, "turn": 0, "steps": 13, "going": "up" }]
            }],
            "placement": {
                "rooms": { "3": { "storey": "0", "x": 1.0, "y": 1.0, "w": 4.0, "h": 3.5 } },
                "devices": { "11": { "storey": "0", "x": 2.0, "y": 2.0 } }
            }
        });
        let plan: Floorplan = serde_json::from_value(json.clone()).unwrap();
        assert!(plan.check().is_empty());
        assert_eq!(plan.storeys[0].rooms[0].room_id, Some(3));
        assert_eq!(plan.placement.devices[&11].at.x, 2.0);
        assert_eq!(serde_json::to_value(&plan).unwrap(), json);
    }

    /// The one that matters. Every plan in every `config.db` today is the shape below, and
    /// reading it as a building with no floors would delete somebody's house on the next
    /// request that touched the project — silently, and with no journal to recover it from.
    #[test]
    fn a_plan_drawn_before_storeys_existed_keeps_its_rooms() {
        let plan: Floorplan = serde_json::from_value(as_drawn_before_storeys()).unwrap();

        assert_eq!(
            plan.storeys.len(),
            1,
            "one floor, because that is what it had"
        );
        let ground = &plan.storeys[0];
        assert_eq!(
            (ground.id.as_str(), ground.name.as_str(), ground.level),
            ("0", "Ground", 0)
        );
        assert_eq!(ground.rooms.len(), 1);
        assert_eq!(ground.rooms[0].id, "r1");
        assert_eq!(
            ground.rooms[0].room_id,
            Some(3),
            "the link to core's kitchen survives"
        );
        assert_eq!(ground.openings.len(), 1);
        assert_eq!(ground.openings[0].id, "o1");
        assert_eq!(ground.items.len(), 1);
        assert_eq!(ground.items[0].id, "i1");

        // And the arrangement, which is the half that could not survive unaltered: it said
        // where without saying which floor, and there was only one floor for it to have meant.
        assert_eq!(plan.placement.rooms[&3].storey, "0");
        assert_eq!(plan.placement.rooms[&3].at.w, 4.0);
        assert_eq!(plan.placement.devices[&11].storey, "0");
        assert_eq!(plan.placement.devices[&11].at.x, 2.0);

        assert!(plan.check().is_empty(), "{:?}", plan.check());
        assert!(!plan.is_empty());
    }

    /// Two halves of one promise. A plan with nothing to trace over grows no `underlay` key —
    /// every fixture in this file and in `tests/floorplan_api.rs` is compared byte for byte, and a
    /// document that quietly gained a `null` would fail all of them — and one with a picture on it
    /// comes back with the picture where it was left.
    #[test]
    fn an_underlay_round_trips_and_a_plan_without_one_grows_no_key() {
        let bare: Floorplan = serde_json::from_value(as_drawn_before_storeys()).unwrap();
        let out = serde_json::to_value(&bare).unwrap();
        assert!(out.get("underlay").is_none(), "{out}");

        let json = serde_json::json!({
            "w": 10.4, "h": 7.3, "wall": 0.2,
            "storeys": [{ "id": "0", "name": "Ground", "level": 0,
                          "rooms": [], "openings": [], "items": [] }],
            "placement": { "rooms": {}, "devices": {} },
            "underlay": { "x": 0.0, "y": 0.0, "w": 10.0, "h": 7.0 }
        });
        let plan: Floorplan = serde_json::from_value(json.clone()).unwrap();
        assert!(plan.check().is_empty(), "{:?}", plan.check());
        assert_eq!(plan.underlay.unwrap().w, 10.0);
        // A square turn and a default fade are left out again, so a picture nobody rotated does
        // not make the document grow two keys the moment it is dropped.
        assert_eq!(serde_json::to_value(&plan).unwrap(), json);
    }

    /// The two ways a calibration goes wrong: a scale factor that collapses the picture to a
    /// speck, and a fade that hides it. Both leave nothing on screen to drag, so refusing is what
    /// keeps the drawing recoverable.
    #[test]
    fn an_underlay_scaled_into_nothing_is_refused() {
        let with = |u: Underlay| Floorplan {
            underlay: Some(u),
            ..Default::default()
        };
        let ok = Underlay {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 7.0,
            turn: 0,
            fade: 0.35,
        };
        assert!(with(ok).check().is_empty());
        assert!(
            with(Underlay { w: 0.0, ..ok })
                .check()
                .iter()
                .any(|p| p.contains("underlay width"))
        );
        assert!(
            with(Underlay { fade: 0.01, ..ok })
                .check()
                .iter()
                .any(|p| p.contains("fade"))
        );
        assert!(
            with(Underlay { turn: 4, ..ok })
                .check()
                .iter()
                .any(|p| p.contains("four quarters"))
        );
        // Zero fade is "whatever the drawing uses", not a hidden picture.
        assert!(with(Underlay { fade: 0.0, ..ok }).check().is_empty());
    }

    /// The pose rides on the entry that already says where the device is, and an entry nobody
    /// has posed is the `{storey, x, y}` it always was. Both halves matter: the first is why
    /// there is one answer to where a device stands rather than two, and the second is why every
    /// plan already drawn round-trips byte for byte.
    #[test]
    fn a_pose_rides_on_the_placement_and_a_bare_dot_grows_no_keys() {
        let json = serde_json::json!({
            "w": 10.4, "h": 7.3, "wall": 0.2,
            "storeys": [{ "id": "0", "name": "Ground", "level": 0, "ceiling_height": 2.5,
                          "rooms": [], "openings": [], "items": [] }],
            "placement": { "rooms": {}, "devices": {
                "11": { "storey": "0", "x": 2.0, "y": 2.0 },
                "12": { "storey": "0", "x": 3.0, "y": 1.0, "height": 2.4, "heading_deg": 45.0,
                        "coverage": { "kind": "cone", "range": 6.0, "beam_deg": 90.0 } },
            } }
        });
        let plan: Floorplan = serde_json::from_value(json.clone()).unwrap();
        assert!(plan.check().is_empty(), "{:?}", plan.check());
        assert_eq!(
            plan.placement.devices[&11].at.coverage, None,
            "nobody has modelled that one"
        );
        assert_eq!(plan.placement.devices[&12].at.coverage.unwrap().range, 6.0);
        assert_eq!(serde_json::to_value(&plan).unwrap(), json);
    }

    /// Every one of these is a number somebody types, and each of them is read straight into an
    /// answer about what a sensor can see. A mounting height above the ceiling is the one worth
    /// having the storey for: it is only wrong relative to the room it is in.
    #[test]
    fn a_pose_out_of_its_room_is_refused() {
        let posed = |at: Pose| {
            let mut plan = Floorplan {
                storeys: vec![Storey {
                    ceiling_height: 2.4,
                    ..Default::default()
                }],
                ..Default::default()
            };
            plan.placement.devices.insert(
                9,
                On {
                    storey: "0".into(),
                    at,
                },
            );
            plan.check()
        };
        let ok = Pose {
            x: 1.0,
            y: 1.0,
            height: 2.3,
            heading_deg: 0.0,
            coverage: None,
        };
        assert!(posed(ok).is_empty());
        assert!(
            posed(Pose { height: 2.9, ..ok })
                .iter()
                .any(|p| p.contains("height"))
        );
        assert!(
            posed(Pose {
                heading_deg: 400.0,
                ..ok
            })
            .iter()
            .any(|p| p.contains("heading"))
        );

        let seeing = |c: Coverage| {
            posed(Pose {
                coverage: Some(c),
                ..ok
            })
        };
        let sees = Coverage {
            kind: CoverageKind::Cone,
            range: 6.0,
            beam_deg: 90.0,
        };
        assert!(seeing(sees).is_empty());
        // Millimeters, which is the unit mistake this bound exists to catch.
        assert!(
            seeing(Coverage {
                range: 6000.0,
                ..sees
            })
            .iter()
            .any(|p| p.contains("range"))
        );
        assert!(
            seeing(Coverage {
                beam_deg: 0.0,
                ..sees
            })
            .iter()
            .any(|p| p.contains("beam"))
        );
    }

    /// A ceiling height and an elevation are both optional and both bounded, and the elevations
    /// have to agree with the stack: a first floor measured below the ground floor makes "the
    /// floor above" and "the floor higher up" two different answers.
    #[test]
    fn a_storey_measured_wrongly_is_refused() {
        let stack = |lower: Option<f64>, upper: Option<f64>, ceiling: f64| {
            Floorplan {
                storeys: vec![
                    Storey {
                        elevation: lower,
                        ceiling_height: ceiling,
                        ..Default::default()
                    },
                    Storey {
                        id: "1".into(),
                        name: "First".into(),
                        level: 1,
                        elevation: upper,
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }
            .check()
        };
        assert!(stack(Some(0.0), Some(2.8), 2.4).is_empty());
        // Half a survey is an ordinary half-finished survey, not a contradiction.
        assert!(stack(Some(0.0), None, 0.0).is_empty());
        assert!(
            stack(Some(0.0), Some(-2.8), 0.0)
                .iter()
                .any(|p| p.contains("climb"))
        );
        assert!(
            stack(None, None, 0.9)
                .iter()
                .any(|p| p.contains("ceiling height"))
        );
    }

    /// The whole reason furniture is on the plan is that somebody can ask where the sofa is, and
    /// an [`ItemKind`] on its own could not say which box was the sofa.
    #[test]
    fn furniture_without_a_name_is_refused() {
        let sofa = |name: &str| {
            Floorplan {
                storeys: vec![Storey {
                    items: vec![Item {
                        id: "f1".into(),
                        kind: ItemKind::Furniture,
                        name: name.into(),
                        x: 1.0,
                        y: 1.0,
                        w: 2.2,
                        h: 0.9,
                        turn: 1,
                        steps: 0,
                        going: Going::Up,
                        stair: StairShape::Straight,
                        handed: Handed::Right,
                        landing: 0.0,
                    }],
                    ..Default::default()
                }],
                ..Default::default()
            }
            .check()
        };
        assert!(sofa("Sofa").is_empty(), "{:?}", sofa("Sofa"));
        assert!(sofa(" ").iter().any(|p| p.contains("needs a name")));
    }

    /// Read off the drawing, not declared. Two flights over the same piece of the page, one
    /// going up and one coming down, are the two ends of one staircase.
    #[test]
    fn a_flight_meeting_the_one_above_it_joins_two_floors() {
        let flight = |id: &str, going, x: f64| Item {
            id: id.into(),
            kind: ItemKind::Stairs,
            name: String::new(),
            x,
            y: 1.0,
            w: 1.0,
            h: 3.0,
            turn: 0,
            steps: 13,
            going,
            stair: StairShape::Straight,
            handed: Handed::Right,
            landing: 0.0,
        };
        let house = |up: Vec<Item>, down: Vec<Item>| Floorplan {
            storeys: vec![
                Storey {
                    items: up,
                    ..Default::default()
                },
                Storey {
                    id: "1".into(),
                    name: "First".into(),
                    level: 1,
                    items: down,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        let joined = house(
            vec![flight("s1", Going::Up, 1.0)],
            vec![flight("s2", Going::Down, 1.0)],
        );
        assert!(joined.check().is_empty(), "{:?}", joined.check());
        assert_eq!(joined.flights_between(), vec![("0", "1")]);

        // A stairwell drawn on the ground floor and nowhere else says nothing about upstairs.
        // Silence, rather than a link nobody drew.
        assert!(
            house(vec![flight("s1", Going::Up, 1.0)], vec![])
                .flights_between()
                .is_empty()
        );
        // And two flights that miss each other are two flights, not a staircase.
        let apart = house(
            vec![flight("s1", Going::Up, 1.0)],
            vec![flight("s2", Going::Down, 6.0)],
        );
        assert!(apart.flights_between().is_empty());
    }

    /// The two facts `covered_rooms` is made of, each on its own: how far a device reaches, and
    /// what it reaches *through*.
    ///
    /// The wall is the half worth pinning. A floorplan has no wall objects, so a range alone
    /// would say a 6 m sensor in the kitchen sees the bedroom on the other side of it — the
    /// answer that made a range useless. What stops it is the open-plan reading: the sensor sees
    /// the rooms in its own space and no further, so drawing the archway is what widens it.
    #[test]
    fn a_sensor_sees_through_an_archway_and_not_through_a_wall() {
        // Three boxes in a row, four meters each, wall to wall.
        let box_ = |id: &str, x: f64| PlanRoom {
            id: id.into(),
            name: id.into(),
            shape: Shape::Rect,
            x,
            y: 0.0,
            w: 4.0,
            h: 4.0,
            cut: Cut { w: 0.4, h: 0.4 },
            turn: 0,
            room_id: None,
        };
        let gap = |id: &str, kind, x: f64| Opening {
            id: id.into(),
            kind,
            x,
            y: 2.0,
            width: 1.0,
            along: Along::V,
            height: 0.0,
        };
        let terrace = |openings: Vec<Opening>, at: Pose| {
            let mut plan = Floorplan {
                w: 12.0,
                h: 4.0,
                storeys: vec![Storey {
                    rooms: vec![box_("a", 0.0), box_("b", 4.0), box_("c", 8.0)],
                    openings,
                    ..Default::default()
                }],
                ..Default::default()
            };
            plan.placement.devices.insert(
                7,
                On {
                    storey: "0".into(),
                    at,
                },
            );
            assert!(plan.check().is_empty(), "{:?}", plan.check());
            let on = plan.placement.devices[&7].clone();
            plan.covered_rooms(&on)
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>()
        };

        // Standing in the middle room, reaching well into both its neighbours.
        let sees = Coverage {
            kind: CoverageKind::Omni,
            range: 6.0,
            beam_deg: 100.0,
        };
        let middle = Pose {
            x: 6.0,
            y: 2.0,
            height: 2.4,
            heading_deg: 0.0,
            coverage: Some(sees),
        };
        assert_eq!(terrace(vec![], middle), vec!["b"], "a wall is a wall");
        assert_eq!(
            terrace(vec![gap("o1", OpeningKind::Door, 4.0)], middle),
            vec!["b"],
            "a door is shut"
        );
        assert_eq!(
            terrace(vec![gap("o1", OpeningKind::Archway, 4.0)], middle),
            vec!["a", "b"],
            "an archway is what makes two rooms one space"
        );

        // Nobody has said what it can see, which is not the same as it seeing nothing.
        assert!(
            terrace(
                vec![],
                Pose {
                    coverage: None,
                    ..middle
                }
            )
            .is_empty()
        );
        // In one space with both neighbours, and short of the far one anyway.
        let both = vec![
            gap("o1", OpeningKind::Archway, 4.0),
            gap("o2", OpeningKind::Archway, 8.0),
        ];
        let near = Pose {
            coverage: Some(Coverage { range: 3.0, ..sees }),
            ..middle
        };
        assert_eq!(terrace(both, near), vec!["b"], "range still bounds it");
    }

    /// A pointed device does not see behind itself. Moved here from `world.rs` with the geometry.
    #[test]
    fn a_cone_does_not_see_behind_itself() {
        let at = Pose {
            x: 0.0,
            y: 0.0,
            height: 2.0,
            heading_deg: 0.0,
            coverage: Some(Coverage {
                kind: CoverageKind::Cone,
                range: 5.0,
                beam_deg: 90.0,
            }),
        };
        let sees = at.coverage.expect("posed");
        assert!(covers(&at, &sees, 3.0, 0.0));
        assert!(!covers(&at, &sees, -3.0, 0.0));
        // Just past north, and the fold either side of the circle still reaches back over it.
        let round = Pose {
            heading_deg: 350.0,
            ..at
        };
        assert!(covers(&round, &sees, 3.0, 0.5));
    }

    #[test]
    fn a_project_saved_before_plans_existed_still_loads() {
        let plan: Floorplan =
            serde_json::from_value(serde_json::json!({ "w": 10.4, "h": 7.3, "wall": 0.2 }))
                .unwrap();
        assert!(plan.is_empty());
        // A floor, not none: an editor opening onto a building with no storeys has no canvas.
        assert_eq!(plan.storeys.len(), 1);
        assert_eq!(plan, Floorplan::default());
    }
}
