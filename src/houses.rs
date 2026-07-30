//! Four houses to test against, from a one-bedroom flat to a mansion.
//!
//! [`crate::demo`] builds one small flat with no plan, because its job is to give somebody
//! something to draw *against*. This module's job is the opposite: complete buildings, drawn,
//! with doors and stairs, so that everything which reads a layout can be tested on a house
//! rather than on a rectangle.
//!
//! # Why four, and why these
//!
//! Because layout code fails by size and by shape, not by being wrong in general:
//!
//! - [`apartment`] — one storey, five rooms. Everything is two steps from everything.
//! - [`house`] — two storeys, ten rooms, one flight. The first house where a route can be
//!   wrong, because the kitchen and the bedroom are on different floors.
//! - [`townhouse`] — three storeys, twelve rooms, two flights, and a top landing that is
//!   *scenery*: drawn, no devices, not a room the controller has ever heard of. Every route to
//!   the top floor runs through it, so anything that skips unlinked shapes reports no route.
//! - [`mansion`] — three storeys, twenty-six rooms, two staircases. Big enough that a prompt
//!   carrying the whole house has to be measured rather than assumed, and the only one where a
//!   route has a genuine choice of ways round.
//!
//! # Doors are the point
//!
//! Rooms here touch far more often than they connect. The apartment's bathroom shares a wall
//! with the kitchen and has no door to it; the only way between them is out through the hall.
//! That is deliberate in every house, because a layout derived from shared walls instead of
//! doors passes a test built on rooms that all have doors, and then sends somebody to bed
//! through a bathroom in a real one.
//!
//! Doors are declared by naming two rooms — [`Sketch::door`] finds the wall they share and hangs
//! it in the middle. Hand-typed coordinates would put a door in the middle of a floor on the
//! first typo, and the geometry would be wrong in the fixture that exists to prove the geometry
//! is right.

use crate::demo;
use crate::floorplan::{
    Along, Cut, Floorplan, Going, Item, ItemKind, Opening, OpeningKind, PlanRoom, Shape,
};
use crate::project::RoomId;
use crate::proxy::ProxyRegistry;
use crate::runtime::Runtime;

/// Which wall of a room, for putting a window in it.
#[derive(Debug, Clone, Copy)]
pub enum Side {
    North,
    South,
    East,
    West,
}

/// How close two edges must be to count as the same wall. Rooms in these fixtures are laid out
/// to touch exactly; this is here so a rounded coordinate does not silently lose a door.
const SAME: f64 = 1e-6;

struct Placed {
    key: &'static str,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    level: i32,
}

impl Placed {
    fn right(&self) -> f64 {
        self.x + self.w
    }
    fn bottom(&self) -> f64 {
        self.y + self.h
    }
}

/// A house being drawn: core's rooms and the plan of them, built together.
pub struct Sketch<'a> {
    rt: &'a mut Runtime,
    plan: Floorplan,
    placed: Vec<Placed>,
    openings: usize,
    flights: usize,
}

impl<'a> Sketch<'a> {
    /// Start a house on a canvas of `w` × `h` metres, in a runtime that already has
    /// [`crate::demo::load`] run on it.
    ///
    /// Borrows the runtime rather than making one, for the same reason [`crate::demo::seed`]
    /// does: a controller reaches this the other way round. It opens its store, restores
    /// whatever is saved, and only then discovers there is nothing there yet.
    pub fn new(rt: &'a mut Runtime, w: f64, h: f64) -> Self {
        Sketch {
            rt,
            plan: Floorplan {
                w,
                h,
                ..Default::default()
            },
            placed: Vec::new(),
            openings: 0,
            flights: 0,
        }
    }

    /// A room the controller knows about: it exists in the project, it is drawn, and the two are
    /// linked.
    #[allow(clippy::too_many_arguments)]
    pub fn room(
        &mut self,
        key: &'static str,
        title: &str,
        aliases: &[&str],
        level: i32,
        (x, y, w, h): (f64, f64, f64, f64),
    ) -> RoomId {
        let id = self.rt.project.add_room(key, title);
        if let Some(r) = self.rt.project.rooms.iter_mut().find(|r| r.id == id) {
            r.aliases = aliases.iter().map(|a| a.to_string()).collect();
            // The household's word for the storey, beside the plan's number for it. Both,
            // because "the first floor" is what somebody says and `1` is what you sort by.
            r.floor = crate::layout::storey_name(level).to_string();
        }
        self.draw(key, title, level, (x, y, w, h), Some(id));
        id
    }

    /// A room that is only drawn — a landing, a garage, a hall nobody automated.
    ///
    /// Not in the project, so nothing can be switched in it and no tool will name it. It is
    /// still part of the building, and routes still run through it.
    pub fn scenery(
        &mut self,
        key: &'static str,
        name: &str,
        level: i32,
        (x, y, w, h): (f64, f64, f64, f64),
    ) {
        self.draw(key, name, level, (x, y, w, h), None);
    }

    fn draw(
        &mut self,
        key: &'static str,
        name: &str,
        level: i32,
        (x, y, w, h): (f64, f64, f64, f64),
        room_id: Option<RoomId>,
    ) {
        self.plan.rooms.push(PlanRoom {
            id: key.to_string(),
            name: name.to_string(),
            shape: Shape::Rect,
            x,
            y,
            w,
            h,
            cut: Cut { w: 0.4, h: 0.4 },
            turn: 0,
            level,
            room_id,
        });
        self.placed.push(Placed {
            key,
            x,
            y,
            w,
            h,
            level,
        });
    }

    fn find(&self, key: &str) -> &Placed {
        self.placed
            .iter()
            .find(|p| p.key == key)
            .unwrap_or_else(|| panic!("no room drawn called `{key}`"))
    }

    /// Hang a door in the wall two rooms share.
    ///
    /// Panics when they share no wall, which is the entire reason this takes two names instead
    /// of a position: a fixture that cannot be drawn should fail while it is being built, not
    /// produce a house with a door in the middle of the floor.
    pub fn door(&mut self, a: &str, b: &str) {
        let (a, b) = (self.find(a), self.find(b));
        assert_eq!(
            a.level, b.level,
            "`{}` and `{}` are on different storeys; a door cannot join them — use stairs",
            a.key, b.key
        );

        let overlap = |lo1: f64, hi1: f64, lo2: f64, hi2: f64| {
            let (lo, hi) = (lo1.max(lo2), hi1.min(hi2));
            (hi > lo).then_some((lo + hi) / 2.0)
        };

        let (x, y, along) = if (a.right() - b.x).abs() < SAME {
            (a.right(), overlap(a.y, a.bottom(), b.y, b.bottom()), Along::V)
        } else if (b.right() - a.x).abs() < SAME {
            (b.right(), overlap(a.y, a.bottom(), b.y, b.bottom()), Along::V)
        } else if (a.bottom() - b.y).abs() < SAME {
            (a.bottom(), overlap(a.x, a.right(), b.x, b.right()), Along::H)
        } else if (b.bottom() - a.y).abs() < SAME {
            (b.bottom(), overlap(a.x, a.right(), b.x, b.right()), Along::H)
        } else {
            panic!("`{}` and `{}` do not share a wall", a.key, b.key)
        }
        .into_position(a.key, b.key);

        let level = a.level;
        self.opening(OpeningKind::Door, x, y, 0.9, along, level);
    }

    /// The way out of the house: a door in an outside wall, which joins one room to nothing.
    ///
    /// Worth drawing rather than leaving out, because it is the case that proves a door is not
    /// automatically an edge — a front door touches one room, and a layout that joined whatever
    /// a door touched would connect the hall to the street.
    pub fn front_door(&mut self, key: &str, side: Side) {
        let p = self.find(key);
        let (x, y, along) = p.on(side);
        let level = p.level;
        self.opening(OpeningKind::Door, x, y, 1.0, along, level);
    }

    /// Windows, spread along one wall. Their only job here is to say which rooms have daylight.
    pub fn windows(&mut self, key: &str, side: Side, count: usize) {
        let p = self.find(key);
        let level = p.level;
        let (base_x, base_y, along) = p.on(side);
        let span = match along {
            Along::H => p.w,
            Along::V => p.h,
        };
        // Spread them evenly and inside the wall: `count` windows at 1/(n+1) intervals.
        let spots: Vec<(f64, f64)> = (1..=count)
            .map(|i| {
                let at = span * (i as f64) / (count as f64 + 1.0) - span / 2.0;
                match along {
                    Along::H => (base_x + at, base_y),
                    Along::V => (base_x, base_y + at),
                }
            })
            .collect();
        for (x, y) in spots {
            self.opening(OpeningKind::Window, x, y, 1.2, along, level);
        }
    }

    fn opening(&mut self, kind: OpeningKind, x: f64, y: f64, width: f64, along: Along, level: i32) {
        self.openings += 1;
        self.plan.openings.push(Opening {
            id: format!("o{}", self.openings),
            kind,
            x,
            y,
            width,
            along,
            level,
        });
    }

    /// A flight from one room to another on a different storey.
    ///
    /// Draws both ends: the flight itself in `from`, and the void it comes up through in `to`.
    /// The box is given once and used for both, because a stairwell is the same hole seen from
    /// two floors — and because the void has to land inside the destination room, which is the
    /// thing worth getting wrong loudly.
    pub fn stairs(&mut self, from: &str, to: &str, (x, y, w, h): (f64, f64, f64, f64)) {
        let (a, b) = (self.find(from), self.find(to));
        assert_ne!(a.level, b.level, "`{}` and `{}` are on one storey", a.key, b.key);
        let inside = |p: &Placed| {
            let (cx, cy) = (x + w / 2.0, y + h / 2.0);
            cx >= p.x && cx <= p.right() && cy >= p.y && cy <= p.bottom()
        };
        assert!(inside(a), "the flight is not inside `{}`", a.key);
        assert!(inside(b), "the void is not inside `{}`", b.key);

        let (up, from_level, to_level) = (b.level > a.level, a.level, b.level);
        self.flights += 1;
        let flight = format!("s{}", self.flights);
        let well = format!("v{}", self.flights);

        self.plan.items.push(Item {
            id: flight,
            kind: ItemKind::Stairs,
            x,
            y,
            w,
            h,
            turn: 0,
            steps: 13,
            going: if up { Going::Up } else { Going::Down },
            level: from_level,
            arrives: Some(well.clone()),
        });
        self.plan.items.push(Item {
            id: well,
            kind: ItemKind::Void,
            x,
            y,
            w,
            h,
            turn: 0,
            steps: 13,
            going: if up { Going::Down } else { Going::Up },
            level: to_level,
            arrives: None,
        });
    }

    /// Put a device in a room.
    pub fn put(&mut self, room: RoomId, driver: &str, name: &str) -> Result<(), String> {
        demo::add(&mut self.rt, room, driver, name)?;
        Ok(())
    }

    /// Make a room's television the room's picture and sound, so "watch something" has an answer
    /// there. Takes the last device added to the room, which is the television that was just put
    /// in it.
    pub fn screen_in(&mut self, room: RoomId) {
        let screen = self
            .rt
            .project
            .rooms
            .iter()
            .find(|r| r.id == room)
            .and_then(|r| {
                r.bindings
                    .iter()
                    .rev()
                    .find(|b| {
                        self.rt
                            .project
                            .binding(**b)
                            .is_some_and(|b| b.proxy_type == "tv")
                    })
                    .copied()
            });
        if let (Some(screen), Some(r)) = (
            screen,
            self.rt.project.rooms.iter_mut().find(|r| r.id == room),
        ) {
            r.video_sink = Some(screen);
            r.audio_sink = Some(screen);
        }
    }

    /// Something true about a room that is not a device: "no window", "the dog sleeps here".
    pub fn note(&mut self, room: RoomId, note: &str) {
        if let Some(r) = self.rt.project.rooms.iter_mut().find(|r| r.id == room) {
            r.context.notes.push(note.to_string());
        }
    }

    /// Hand over the finished house, with the plan on it and everything asked where it stands.
    ///
    /// Checks the plan on the way out. A fixture that cannot be drawn is a broken test rather
    /// than a house, and finding that out here names the room.
    pub fn finish(self) -> Result<(), String> {
        let problems = self.plan.check();
        if !problems.is_empty() {
            return Err(format!("this house cannot be drawn: {}", problems.join("; ")));
        }
        self.rt.project.floorplan = self.plan;
        let _ = self.rt.bind_all();
        Ok(())
    }
}

impl Placed {
    /// The middle of one of my walls, and which way that wall runs.
    fn on(&self, side: Side) -> (f64, f64, Along) {
        match side {
            Side::North => (self.x + self.w / 2.0, self.y, Along::H),
            Side::South => (self.x + self.w / 2.0, self.bottom(), Along::H),
            Side::West => (self.x, self.y + self.h / 2.0, Along::V),
            Side::East => (self.right(), self.y + self.h / 2.0, Along::V),
        }
    }
}

/// Turn the result of the wall search into a position, complaining usefully if the two rooms
/// touch along a line of zero length — which is two rooms meeting at a corner, not a wall.
trait Position {
    fn into_position(self, a: &str, b: &str) -> (f64, f64, Along);
}

impl Position for (f64, Option<f64>, Along) {
    fn into_position(self, a: &str, b: &str) -> (f64, f64, Along) {
        let (fixed, along_wall, along) = self;
        let at = along_wall.unwrap_or_else(|| {
            panic!("`{a}` and `{b}` meet at a corner, so there is no wall to put a door in")
        });
        match along {
            Along::V => (fixed, at, along),
            Along::H => (at, fixed, along),
        }
    }
}

const LIGHT: &str = "juno.virtual.light";
const SWITCH: &str = "juno.virtual.switch";
const TV: &str = "juno.virtual.tv";
const THERMOSTAT: &str = "juno.virtual.thermostat";
const MOTION: &str = "juno.virtual.motion";
const TEMPERATURE: &str = "juno.virtual.temperature";
const LOCK: &str = "juno.virtual.lock";
const BLIND: &str = "juno.virtual.blind";

/// Every house here, by the name the `--house` flag takes.
pub const NAMES: &[&str] = &["apartment", "house", "townhouse", "mansion"];

/// Put one of these houses into a runtime that already has [`crate::demo::load`] run on it.
pub fn seed(name: &str, rt: &mut Runtime) -> Result<(), String> {
    match name {
        "apartment" => apartment(rt),
        "house" => house(rt),
        "townhouse" => townhouse(rt),
        "mansion" => mansion(rt),
        _ => Err(format!(
            "no house called `{name}`. There is: {}",
            NAMES.join(", ")
        )),
    }
}

/// Build one from nothing — a runtime, the virtual drivers, and the house. What tests use.
pub fn named(name: &str, proxies: ProxyRegistry) -> Result<Runtime, String> {
    let mut rt = Runtime::new(proxies);
    demo::load(&mut rt)?;
    seed(name, &mut rt)?;
    Ok(rt)
}

/// A one-bedroom flat on one floor: a hall spine, and everything off it.
///
/// The bathroom is an en-suite, which is what makes this house worth testing: it shares a long
/// wall with the kitchen and the only way between the two is back out through the hall.
pub fn apartment(rt: &mut Runtime) -> Result<(), String> {
    let mut s = Sketch::new(rt, 9.0, 7.0);

    let hall = s.room("hall", "Hall", &["hallway", "entry"], 0, (0.0, 0.0, 2.0, 7.0));
    let living = s.room(
        "living",
        "Living Room",
        &["lounge", "front room", "sitting room"],
        0,
        (2.0, 0.0, 4.0, 4.0),
    );
    let kitchen = s.room("kitchen", "Kitchen", &[], 0, (6.0, 0.0, 3.0, 4.0));
    let bedroom = s.room(
        "bedroom",
        "Bedroom",
        &["main bedroom", "master"],
        0,
        (2.0, 4.0, 4.0, 3.0),
    );
    let bathroom = s.room("bathroom", "Bathroom", &["en-suite"], 0, (6.0, 4.0, 3.0, 3.0));

    s.door("hall", "living");
    s.door("hall", "bedroom");
    s.door("living", "kitchen");
    s.door("bedroom", "bathroom");
    // Deliberately no kitchen–bathroom door. They share a three-metre wall.
    s.front_door("hall", Side::West);

    s.windows("living", Side::North, 2);
    s.windows("kitchen", Side::North, 1);
    s.windows("bedroom", Side::South, 1);
    s.windows("bathroom", Side::East, 1);
    // The hall gets none, which is what makes it the room a light belongs on in daylight.

    s.put(hall, LIGHT, "Ceiling Light")?;
    s.put(hall, LOCK, "Front Door")?;
    s.put(hall, MOTION, "Hall Motion")?;

    s.put(living, LIGHT, "Ceiling Light")?;
    s.put(living, LIGHT, "Floor Lamp")?;
    s.put(living, TV, "Television")?;
    s.screen_in(living);

    s.put(kitchen, LIGHT, "Ceiling Light")?;
    s.put(kitchen, SWITCH, "Extractor Fan")?;
    s.put(kitchen, TEMPERATURE, "Temperature")?;

    s.put(bedroom, LIGHT, "Ceiling Light")?;
    s.put(bedroom, LIGHT, "Bedside Lamp")?;

    s.put(bathroom, LIGHT, "Ceiling Light")?;

    // No thermostat anywhere in this flat. "I'm cold" has no honest answer but "I can't
    // control that", and a house that cannot heat is the one that catches an assistant
    // reaching for a lamp instead.
    s.finish()
}

/// A two-storey semi: five rooms down, five up, one staircase out of the hall.
pub fn house(rt: &mut Runtime) -> Result<(), String> {
    let mut s = Sketch::new(rt, 10.0, 9.0);

    let hall = s.room("hall", "Hall", &["hallway", "entry"], 0, (0.0, 0.0, 2.4, 9.0));
    let living = s.room(
        "living",
        "Living Room",
        &["lounge", "front room"],
        0,
        (2.4, 0.0, 4.6, 4.5),
    );
    let dining = s.room("dining", "Dining Room", &["diner"], 0, (2.4, 4.5, 4.6, 4.5));
    let kitchen = s.room("kitchen", "Kitchen", &[], 0, (7.0, 0.0, 3.0, 4.5));
    let utility = s.room("utility", "Utility", &["laundry"], 0, (7.0, 4.5, 3.0, 4.5));

    s.door("hall", "living");
    s.door("hall", "dining");
    s.door("living", "kitchen");
    s.door("dining", "utility");
    s.door("kitchen", "utility");
    s.front_door("hall", Side::West);

    // Upstairs. The landing runs across the middle, so every room opens off it.
    let landing = s.room("landing", "Landing", &["upstairs"], 1, (0.0, 3.5, 10.0, 2.0));
    let bed1 = s.room(
        "bed1",
        "Bedroom 1",
        &["main bedroom", "master", "our room"],
        1,
        (0.0, 0.0, 5.0, 3.5),
    );
    let bed2 = s.room("bed2", "Bedroom 2", &["spare room"], 1, (5.0, 0.0, 5.0, 3.5));
    let bathroom = s.room("bathroom", "Bathroom", &[], 1, (0.0, 5.5, 3.5, 3.5));
    let bed3 = s.room("bed3", "Bedroom 3", &["study", "office"], 1, (3.5, 5.5, 6.5, 3.5));

    s.door("landing", "bed1");
    s.door("landing", "bed2");
    s.door("landing", "bathroom");
    s.door("landing", "bed3");
    // Bedroom 1 and Bedroom 2 share a wall and no door, as bedrooms do.
    s.stairs("hall", "landing", (0.5, 3.7, 1.5, 1.6));

    s.windows("living", Side::North, 2);
    s.windows("dining", Side::South, 1);
    s.windows("kitchen", Side::East, 1);
    s.windows("utility", Side::East, 1);
    s.windows("bed1", Side::North, 1);
    s.windows("bed2", Side::North, 1);
    s.windows("bed3", Side::South, 1);
    s.windows("bathroom", Side::West, 1);

    s.put(hall, LIGHT, "Ceiling Light")?;
    s.put(hall, LOCK, "Front Door")?;
    s.put(hall, MOTION, "Hall Motion")?;

    s.put(living, LIGHT, "Ceiling Light")?;
    s.put(living, LIGHT, "Standard Lamp")?;
    s.put(living, TV, "Television")?;
    s.screen_in(living);
    s.put(living, BLIND, "Blinds")?;
    s.put(living, THERMOSTAT, "Thermostat")?;

    s.put(dining, LIGHT, "Pendant")?;
    s.put(kitchen, LIGHT, "Ceiling Light")?;
    s.put(kitchen, LIGHT, "Under Cupboard")?;
    s.put(kitchen, SWITCH, "Extractor Fan")?;
    s.put(kitchen, TEMPERATURE, "Temperature")?;
    s.put(utility, LIGHT, "Ceiling Light")?;
    s.put(utility, SWITCH, "Towel Rail")?;

    s.put(landing, LIGHT, "Ceiling Light")?;
    s.put(landing, MOTION, "Landing Motion")?;
    s.put(bed1, LIGHT, "Ceiling Light")?;
    s.put(bed1, LIGHT, "Bedside Lamp")?;
    s.put(bed1, BLIND, "Blackout Blind")?;
    s.put(bed2, LIGHT, "Ceiling Light")?;
    s.put(bed3, LIGHT, "Ceiling Light")?;
    s.put(bed3, LIGHT, "Desk Lamp")?;
    s.put(bathroom, LIGHT, "Ceiling Light")?;

    s.note(bed3, "Used as an office in the day.");
    s.finish()
}

/// A three-storey terrace, narrow and deep, with two flights stacked in the hall.
///
/// The top landing is scenery — drawn, and unknown to the controller. Every route to the top
/// floor goes through it.
pub fn townhouse(rt: &mut Runtime) -> Result<(), String> {
    let mut s = Sketch::new(rt, 6.0, 12.0);

    let hall = s.room(
        "hall",
        "Entrance Hall",
        &["hall", "hallway", "entry"],
        0,
        (0.0, 0.0, 2.5, 5.0),
    );
    let living = s.room(
        "living",
        "Living Room",
        &["lounge", "front room"],
        0,
        (2.5, 0.0, 3.5, 5.0),
    );
    let kitchen = s.room("kitchen", "Kitchen", &[], 0, (0.0, 5.0, 6.0, 4.0));
    let dining = s.room(
        "dining",
        "Dining Room",
        &["garden room"],
        0,
        (0.0, 9.0, 6.0, 3.0),
    );

    s.door("hall", "living");
    s.door("hall", "kitchen");
    s.door("living", "kitchen");
    s.door("kitchen", "dining");
    s.front_door("hall", Side::North);

    let landing = s.room("landing", "Landing", &["upstairs"], 1, (0.0, 0.0, 2.5, 12.0));
    let bed1 = s.room(
        "bed1",
        "Bedroom 1",
        &["main bedroom", "master"],
        1,
        (2.5, 0.0, 3.5, 4.0),
    );
    let bathroom = s.room("bathroom", "Bathroom", &[], 1, (2.5, 4.0, 3.5, 3.5));
    let bed2 = s.room("bed2", "Bedroom 2", &[], 1, (2.5, 7.5, 3.5, 4.5));

    s.door("landing", "bed1");
    s.door("landing", "bathroom");
    s.door("landing", "bed2");
    s.stairs("hall", "landing", (0.3, 2.0, 1.9, 2.8));

    // The top floor. Its landing is drawn and nothing else — no light, no room in the project.
    s.scenery("top", "Top Landing", 2, (0.0, 0.0, 2.5, 12.0));
    let bed3 = s.room("bed3", "Bedroom 3", &["loft room", "attic room"], 2, (2.5, 0.0, 3.5, 6.0));
    let shower = s.room("shower", "Shower Room", &["top bathroom"], 2, (2.5, 6.0, 3.5, 2.5));
    let study = s.room("study", "Study", &["office"], 2, (2.5, 8.5, 3.5, 3.5));

    s.door("top", "bed3");
    s.door("top", "shower");
    s.door("top", "study");
    s.stairs("landing", "top", (0.3, 6.0, 1.9, 2.8));

    s.windows("living", Side::North, 2);
    s.windows("kitchen", Side::East, 1);
    s.windows("dining", Side::South, 2);
    s.windows("bed1", Side::North, 1);
    s.windows("bed2", Side::South, 1);
    s.windows("bed3", Side::North, 1);
    s.windows("study", Side::South, 1);

    s.put(hall, LIGHT, "Ceiling Light")?;
    s.put(hall, LOCK, "Front Door")?;
    s.put(living, LIGHT, "Ceiling Light")?;
    s.put(living, LIGHT, "Floor Lamp")?;
    s.put(living, TV, "Television")?;
    s.screen_in(living);
    s.put(living, THERMOSTAT, "Thermostat")?;
    s.put(kitchen, LIGHT, "Spots")?;
    s.put(kitchen, LIGHT, "Island")?;
    s.put(kitchen, SWITCH, "Extractor Fan")?;
    s.put(kitchen, TEMPERATURE, "Temperature")?;
    s.put(dining, LIGHT, "Pendant")?;
    s.put(dining, BLIND, "Garden Blind")?;

    s.put(landing, LIGHT, "Ceiling Light")?;
    s.put(landing, MOTION, "Landing Motion")?;
    s.put(bed1, LIGHT, "Ceiling Light")?;
    s.put(bed1, LIGHT, "Bedside Lamp")?;
    s.put(bed1, BLIND, "Blackout Blind")?;
    s.put(bathroom, LIGHT, "Ceiling Light")?;
    s.put(bed2, LIGHT, "Ceiling Light")?;

    s.put(bed3, LIGHT, "Ceiling Light")?;
    s.put(bed3, TV, "Television")?;
    s.screen_in(bed3);
    s.put(shower, LIGHT, "Ceiling Light")?;
    s.put(study, LIGHT, "Ceiling Light")?;
    s.put(study, LIGHT, "Desk Lamp")?;

    s.finish()
}

/// Twenty-six rooms over three storeys, with a main staircase and a back one.
///
/// The only house here where a route has a choice: the back stairs mean the kitchen end of the
/// ground floor reaches the bedrooms two ways, and the shorter one is not the one through the
/// front hall.
pub fn mansion(rt: &mut Runtime) -> Result<(), String> {
    let mut s = Sketch::new(rt, 24.0, 14.0);

    // Ground floor: five rooms along the front, a gallery across the middle, five behind.
    let entrance = s.room(
        "entrance",
        "Entrance Hall",
        &["hall", "front hall"],
        0,
        (10.0, 0.0, 4.0, 6.0),
    );
    let drawing = s.room(
        "drawing",
        "Drawing Room",
        &["front room"],
        0,
        (0.0, 0.0, 5.0, 6.0),
    );
    let library = s.room("library", "Library", &["books"], 0, (5.0, 0.0, 5.0, 6.0));
    let dining = s.room("dining", "Dining Room", &[], 0, (14.0, 0.0, 5.0, 6.0));
    let kitchen = s.room("kitchen", "Kitchen", &[], 0, (19.0, 0.0, 5.0, 6.0));
    let gallery = s.room(
        "gallery",
        "Gallery",
        &["corridor", "passage"],
        0,
        (0.0, 6.0, 24.0, 3.0),
    );
    let study = s.room("study", "Study", &["office"], 0, (0.0, 9.0, 5.0, 5.0));
    let music = s.room("music", "Music Room", &["piano room"], 0, (5.0, 9.0, 5.0, 5.0));
    let boot = s.room("boot", "Boot Room", &["mud room"], 0, (10.0, 9.0, 4.0, 5.0));
    let pantry = s.room("pantry", "Pantry", &["larder"], 0, (14.0, 9.0, 5.0, 5.0));
    let utility = s.room("utility", "Utility", &["laundry"], 0, (19.0, 9.0, 5.0, 5.0));

    for room in [
        "drawing", "library", "entrance", "dining", "kitchen", "study", "music", "boot",
        "pantry", "utility",
    ] {
        s.door("gallery", room);
    }
    s.door("dining", "kitchen");
    s.door("pantry", "utility");
    // No kitchen–pantry door, which is not a choice so much as the plan: the gallery runs the
    // width of the house between the front rooms and the back ones, so nothing in one row
    // touches anything in the other. Everything back-of-house is reached across the gallery.
    s.front_door("entrance", Side::North);

    // First floor: bedrooms front and back off one corridor, a landing at each end of it.
    let main_landing = s.room(
        "landing1",
        "Main Landing",
        &["landing", "upstairs"],
        1,
        (10.0, 0.0, 4.0, 6.0),
    );
    let principal = s.room(
        "principal",
        "Principal Bedroom",
        &["main bedroom", "master"],
        1,
        (0.0, 0.0, 5.0, 6.0),
    );
    let dressing = s.room(
        "dressing",
        "Dressing Room",
        &["wardrobe"],
        1,
        (5.0, 0.0, 5.0, 6.0),
    );
    let bed2 = s.room("bed2", "Bedroom 2", &[], 1, (14.0, 0.0, 5.0, 6.0));
    let bed3 = s.room("bed3", "Bedroom 3", &[], 1, (19.0, 0.0, 5.0, 6.0));
    let corridor = s.room(
        "corridor",
        "Corridor",
        &["passage"],
        1,
        (0.0, 6.0, 24.0, 3.0),
    );
    let bed4 = s.room("bed4", "Bedroom 4", &[], 1, (0.0, 9.0, 5.0, 5.0));
    let bed5 = s.room("bed5", "Bedroom 5", &[], 1, (5.0, 9.0, 5.0, 5.0));
    let family_bath = s.room(
        "bath1",
        "Family Bathroom",
        &["big bathroom"],
        1,
        (10.0, 9.0, 4.0, 5.0),
    );
    let bed6 = s.room("bed6", "Bedroom 6", &["nursery"], 1, (14.0, 9.0, 5.0, 5.0));
    let back_landing = s.room(
        "landing2",
        "Back Landing",
        &["back stairs"],
        1,
        (19.0, 9.0, 5.0, 5.0),
    );

    for room in [
        "principal", "landing1", "bed2", "bed3", "bed4", "bed5", "bath1", "bed6", "landing2",
    ] {
        s.door("corridor", room);
    }
    // The dressing room is reached through the principal bedroom, not off the corridor.
    s.door("principal", "dressing");
    s.stairs("entrance", "landing1", (10.5, 1.0, 3.0, 4.0));
    s.stairs("utility", "landing2", (19.5, 9.5, 2.0, 3.0));

    // Second floor: the attic. Reached only by the main stairs continuing up.
    let attic_landing = s.room(
        "landing3",
        "Attic Landing",
        &["top landing"],
        2,
        (10.0, 0.0, 4.0, 6.0),
    );
    let nursery = s.room("nursery", "Nursery", &["playroom"], 2, (5.0, 0.0, 5.0, 6.0));
    let guest = s.room("guest", "Guest Bedroom", &["spare room"], 2, (14.0, 0.0, 5.0, 6.0));
    s.scenery("store", "Attic Store", 2, (0.0, 0.0, 5.0, 6.0));

    s.door("landing3", "nursery");
    s.door("landing3", "guest");
    s.door("nursery", "store");
    s.stairs("landing1", "landing3", (10.5, 1.0, 3.0, 4.0));

    for (room, side, n) in [
        ("drawing", Side::North, 3),
        ("library", Side::North, 2),
        ("dining", Side::North, 2),
        ("kitchen", Side::East, 2),
        ("study", Side::South, 2),
        ("music", Side::South, 2),
        ("pantry", Side::South, 1),
        ("utility", Side::South, 1),
        ("principal", Side::North, 3),
        ("dressing", Side::North, 1),
        ("bed2", Side::North, 2),
        ("bed3", Side::North, 2),
        ("bed4", Side::South, 2),
        ("bed5", Side::South, 2),
        ("bed6", Side::South, 2),
        ("nursery", Side::North, 1),
        ("guest", Side::North, 1),
    ] {
        s.windows(room, side, n);
    }

    for room in [
        entrance,
        drawing,
        library,
        dining,
        kitchen,
        gallery,
        study,
        music,
        boot,
        pantry,
        utility,
        main_landing,
        principal,
        dressing,
        bed2,
        bed3,
        corridor,
        bed4,
        bed5,
        family_bath,
        bed6,
        back_landing,
        attic_landing,
        nursery,
        guest,
    ] {
        s.put(room, LIGHT, "Ceiling Light")?;
    }

    s.put(drawing, LIGHT, "Standard Lamp")?;
    s.put(drawing, TV, "Television")?;
    s.screen_in(drawing);
    s.put(drawing, THERMOSTAT, "Thermostat")?;
    s.put(drawing, BLIND, "Shutters")?;
    s.put(library, LIGHT, "Reading Light")?;
    s.put(library, THERMOSTAT, "Thermostat")?;
    s.put(dining, LIGHT, "Chandelier")?;
    s.put(kitchen, LIGHT, "Island")?;
    s.put(kitchen, SWITCH, "Extractor Fan")?;
    s.put(kitchen, TEMPERATURE, "Temperature")?;
    s.put(gallery, MOTION, "Gallery Motion")?;
    s.put(study, LIGHT, "Desk Lamp")?;
    s.put(music, LIGHT, "Piano Light")?;
    s.put(boot, LOCK, "Side Door")?;
    s.put(entrance, LOCK, "Front Door")?;
    s.put(entrance, MOTION, "Front Door Motion")?;
    s.put(utility, SWITCH, "Towel Rail")?;

    s.put(principal, LIGHT, "Bedside Lamp")?;
    s.put(principal, BLIND, "Blackout Blind")?;
    s.put(principal, THERMOSTAT, "Thermostat")?;
    s.put(principal, TV, "Television")?;
    s.screen_in(principal);
    s.put(bed2, LIGHT, "Bedside Lamp")?;
    s.put(bed3, LIGHT, "Bedside Lamp")?;
    s.put(bed6, LIGHT, "Night Light")?;
    s.put(corridor, MOTION, "Corridor Motion")?;
    s.put(guest, LIGHT, "Bedside Lamp")?;
    s.put(nursery, LIGHT, "Night Light")?;

    s.note(boot, "The dogs sleep here.");
    s.finish()
}
