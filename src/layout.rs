//! What connects to what — the house as a graph rather than a picture.
//!
//! [`crate::floorplan`] is a drawing: boxes, doors, flights of stairs, all in metres. This
//! turns that drawing into the two facts an assistant actually needs about a building —
//! **which rooms you can walk between**, and **how you get from one to another** — and nothing
//! else. It is derived, never stored: the plan is the truth, and a cached graph is a second
//! opinion waiting to go stale.
//!
//! # Why this exists
//!
//! Without it, an assistant told "I'm going to get a snack" knows the names of the rooms and
//! nothing about the house. It can guess that a snack means the kitchen — room names carry
//! that much — but it cannot know that getting there from the far bedroom crosses a landing,
//! two flights and a hall, so it lights the kitchen and leaves someone to find the stairs in
//! the dark. Lighting a route is a graph search, and a graph search needs a graph.
//!
//! # Doors, not walls
//!
//! Adjacency comes from **doors**, never from rooms touching. Two bathrooms back to back share
//! a wall and no route; a bedroom and a landing share a wall with a door in it and are one step
//! apart. Deriving this from shared walls instead is the single most tempting shortcut here and
//! it produces routes that send someone to bed through a bathroom — worse than no route at all,
//! because it looks like an answer.
//!
//! # Scenery is part of the house
//!
//! A hall with nothing automated in it is not in [`crate::project`] at all, but it is the way
//! upstairs. So drawn rooms that link to no project room are nodes here too, under
//! [`Place::Drawn`]. A graph that dropped them would report no route between the two ends of
//! most real houses.
//!
//! # Geometry this does not do
//!
//! Core stores shape *parameters* and leaves outlines to whatever draws them — an invariant
//! [`crate::floorplan`] states and this module keeps. All that happens here is asking which
//! room boxes a door's mid-point falls in, and a box is `(x, y, w, h)` after any rotation, so
//! no polygon is ever derived and no trigonometry happens. The cost is one documented edge
//! case: a door hung on the inside face of an L's notch can fall within a neighbouring room's
//! box as well as its own. The exactly-two rule below absorbs it — a door matching three rooms
//! joins nothing, and an unjoined door is a missing edge rather than a wrong one.

use crate::floorplan::{Going, ItemKind, Opening, OpeningKind, PlanRoom};
use crate::project::{Project, RoomId};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Somewhere you can stand.
///
/// Two kinds, because a house has two kinds: rooms the controller knows about and can switch
/// something in, and rooms that are only drawn. Both are places a route goes through; only the
/// first is a place anything can be done.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    /// A room in the project — it has devices, or at least could have.
    Room(RoomId),
    /// A shape on the plan linked to no room. The index is its position in `floorplan.rooms`.
    Drawn(usize),
}

/// How you get from one place to the one next door.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Through a door, on one storey.
    Door,
    /// Up a flight.
    Up,
    /// Down a flight.
    Down,
}

impl Step {
    /// How to say it in a sentence, so the house description reads "up to Landing" rather than
    /// naming a variant.
    pub fn phrase(self) -> &'static str {
        match self {
            Step::Door => "through to",
            Step::Up => "up to",
            Step::Down => "down to",
        }
    }
}

/// One place, as the building presents it.
#[derive(Debug, Clone)]
pub struct Node {
    /// Which storey it is on, from the plan.
    pub level: i32,
    /// What it is called on the drawing. For a project room the project's title wins; this is
    /// what a drawn-only room has instead.
    pub name: String,
    /// Places you can reach in one move, and how.
    pub exits: Vec<(Place, Step)>,
    /// How many windows are drawn in its walls.
    ///
    /// Here because it is the one thing that changes what "turn the light on" means in
    /// daylight, and it is free — a window is already an opening on the plan.
    pub windows: usize,
}

/// The house as a graph. Derive it with [`of`]; it borrows nothing and is cheap to rebuild.
#[derive(Debug, Clone, Default)]
pub struct Layout {
    places: BTreeMap<Place, Node>,
}

/// A drawn room and the place it stands for.
struct Boxed<'a> {
    plan: &'a PlanRoom,
    place: Place,
}

impl Boxed<'_> {
    /// Whether a point is inside the box, with `slack` of tolerance: a door sits *on* the wall,
    /// and the wall is centred on the outline, so the mid-point of a door in a shared wall lies
    /// exactly on the boundary of both rooms.
    fn holds(&self, x: f64, y: f64, slack: f64) -> bool {
        let p = self.plan;
        x >= p.x - slack && x <= p.x + p.w + slack && y >= p.y - slack && y <= p.y + p.h + slack
    }
}

/// Derive the graph. Cheap enough to call per prompt; nothing is cached.
pub fn of(project: &Project) -> Layout {
    let plan = &project.floorplan;
    let mut layout = Layout::default();
    let mut boxed: Vec<Boxed> = Vec::new();

    for (i, room) in plan.rooms.iter().enumerate() {
        // A shape pointing at a room that has been deleted is scenery, not an error.
        let place = match room.room_id.filter(|id| project.room(*id).is_some()) {
            Some(id) => Place::Room(id),
            None => Place::Drawn(i),
        };
        // Two shapes claiming the same room is a drawing mistake rather than a document error,
        // and the first one drawn wins so the graph stays a graph.
        if layout.places.contains_key(&place) {
            continue;
        }
        let name = match (&place, room.name.is_empty()) {
            (Place::Room(id), _) => project
                .room(*id)
                .map(|r| r.title.clone())
                .unwrap_or_default(),
            (Place::Drawn(_), false) => room.name.clone(),
            (Place::Drawn(n), true) => format!("room {}", n + 1),
        };
        layout.places.insert(
            place,
            Node {
                level: room.level,
                name,
                exits: Vec::new(),
                windows: 0,
            },
        );
        boxed.push(Boxed { plan: room, place });
    }

    // A door joins the two rooms whose walls it is in; a window belongs to the ones it lights.
    let slack = (plan.wall / 2.0).max(0.05);
    for opening in &plan.openings {
        let touching = places_at(&boxed, opening, slack);
        match opening.kind {
            OpeningKind::Window => {
                // A window in an outside wall touches one room. One in a wall between two — an
                // internal window, a serving hatch — lights both.
                for place in touching {
                    if let Some(n) = layout.places.get_mut(&place) {
                        n.windows += 1;
                    }
                }
            }
            // Exactly two. One is an external door — the way out of the house, not a way
            // between rooms — and three or more is a door whose position cannot say which pair
            // it joins, so it joins nothing rather than guessing.
            OpeningKind::Door => {
                if let [a, b] = touching[..] {
                    layout.join(a, b, Step::Door);
                }
            }
        }
    }

    // Stairs. A flight stands in one room and arrives in another, on another storey.
    for item in &plan.items {
        if item.kind != ItemKind::Stairs {
            continue;
        }
        let Some(target) = &item.arrives else { continue };
        let Some(other) = plan.items.iter().find(|i| &i.id == target) else {
            continue;
        };
        let (Some(from), Some(to)) = (
            standing_in(&boxed, item.x, item.y, item.w, item.h, item.level),
            standing_in(&boxed, other.x, other.y, other.w, other.h, other.level),
        ) else {
            continue;
        };
        if from == to {
            continue;
        }
        // The flight says which way it runs; `arrives` says where it lands.
        let step = match item.going {
            Going::Up => Step::Up,
            Going::Down => Step::Down,
        };
        layout.join(from, to, step);
    }

    layout
}

/// Which drawn rooms an opening lies in. At most two are useful; more means the position does
/// not identify a pair.
fn places_at(boxed: &[Boxed], opening: &Opening, slack: f64) -> Vec<Place> {
    let mut found: Vec<Place> = boxed
        .iter()
        .filter(|b| b.plan.level == opening.level && b.holds(opening.x, opening.y, slack))
        .map(|b| b.place)
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

/// The room a box stands in — the one whose own box holds the middle of it.
///
/// Used for stairs and voids, which stand *on* a floor: a flight's midpoint is inside the room
/// it rises from, with no slack needed, because it is not on a wall.
fn standing_in(boxed: &[Boxed], x: f64, y: f64, w: f64, h: f64, level: i32) -> Option<Place> {
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    boxed
        .iter()
        .find(|b| b.plan.level == level && b.holds(cx, cy, 0.0))
        .map(|b| b.place)
}

impl Layout {
    fn join(&mut self, a: Place, b: Place, step: Step) {
        let back = match step {
            Step::Door => Step::Door,
            Step::Up => Step::Down,
            Step::Down => Step::Up,
        };
        for (from, to, how) in [(a, b, step), (b, a, back)] {
            if let Some(node) = self.places.get_mut(&from) {
                if !node.exits.iter().any(|(place, _)| *place == to) {
                    node.exits.push((to, how));
                }
            }
        }
    }

    /// Nothing has been drawn. Callers fall back to naming rooms rather than describing a
    /// house that is not there.
    pub fn is_empty(&self) -> bool {
        self.places.is_empty()
    }

    pub fn node(&self, place: Place) -> Option<&Node> {
        self.places.get(&place)
    }

    /// Every place on the plan, ordered by storey and then by id — so anything built from this
    /// is byte-stable between turns, which is what keeps the prompt's cached prefix alive.
    pub fn places(&self) -> Vec<(Place, &Node)> {
        let mut all: Vec<(Place, &Node)> = self.places.iter().map(|(p, n)| (*p, n)).collect();
        all.sort_by_key(|(place, node)| (node.level, *place));
        all
    }

    /// The storeys in the house, lowest first.
    pub fn levels(&self) -> Vec<i32> {
        self.places
            .values()
            .map(|n| n.level)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    /// The way from one place to another, both ends included. `None` when the plan does not
    /// join them — which is a real answer rather than a failure: a garage you reach by going
    /// outside is not connected, and saying so beats inventing a door.
    ///
    /// Breadth-first, so the route has the fewest rooms in it. Distance in metres would be the
    /// wrong objective — nobody minds a longer walk through a lit hall, and what this is for is
    /// deciding what to switch on.
    pub fn route(&self, from: Place, to: Place) -> Option<Vec<Place>> {
        if from == to {
            return self.places.contains_key(&from).then(|| vec![from]);
        }
        self.places.get(&from)?;
        self.places.get(&to)?;

        let mut came_from: BTreeMap<Place, Place> = BTreeMap::new();
        let mut queue = VecDeque::from([from]);
        let mut seen = BTreeSet::from([from]);

        while let Some(at) = queue.pop_front() {
            for (next, _) in &self.places[&at].exits {
                if !seen.insert(*next) {
                    continue;
                }
                came_from.insert(*next, at);
                if *next == to {
                    let mut path = vec![to];
                    while let Some(prev) = came_from.get(path.last().unwrap()) {
                        path.push(*prev);
                    }
                    path.reverse();
                    return Some(path);
                }
                queue.push_back(*next);
            }
        }
        None
    }
}

/// One way through the house, and what taking it involves.
#[derive(Debug, Clone, PartialEq)]
pub struct Route {
    /// Every place on it, both ends included.
    pub places: Vec<Place>,
    /// How each move is made. One shorter than `places`.
    pub steps: Vec<Step>,
}

impl Route {
    /// How many flights of stairs are on it.
    pub fn flights(&self) -> usize {
        self.steps
            .iter()
            .filter(|s| matches!(s, Step::Up | Step::Down))
            .count()
    }
}

/// How much longer than the shortest way a route may be and still be worth offering.
///
/// Two rooms. One is not an alternative, it is the same route with a detour; much more and the
/// list fills with ways round the house nobody would walk, and every one of them costs tokens
/// the assistant has to read.
const DETOUR: usize = 2;

/// A cap on the search, because a mansion's corridor is a hub and the number of simple paths
/// through a hub grows the way you would expect. Reached only by houses far larger than any of
/// the fixtures, and reaching it means the shortest routes are already found.
const EFFORT: usize = 50_000;

/// What a household calls a storey, when nobody has said.
///
/// A naming convention rather than a fact about the building, and the fallback rather than the
/// answer: [`crate::project::Room::floor`] is what somebody actually typed, and it wins wherever
/// it is set — a house whose top floor is "the loft" should not be told it is the second.
pub fn storey_name(level: i32) -> &'static str {
    match level {
        i32::MIN..=-2 => "lower basement",
        -1 => "basement",
        0 => "ground floor",
        1 => "first floor",
        2 => "second floor",
        3 => "third floor",
        _ => "top floor",
    }
}

impl Layout {
    /// Several ways from one place to another, shortest first.
    ///
    /// # Why more than one
    ///
    /// Because the shortest way is not always the right one, and the reason it is not is never in
    /// the geometry. A route through the nursery is shorter and wrong at ten at night. A route
    /// through a room with no light in it leaves a gap. A route past the boot room where the dogs
    /// sleep is one somebody would rather not take at two in the morning.
    ///
    /// None of that is knowable here — it is in what the household wrote about its rooms, and in
    /// what the person just said. So this offers the ways and declines to choose, which is the
    /// same division of labour as everywhere else in this file: core says what the building is,
    /// and the assistant decides what to do about it.
    ///
    /// Only routes within [`DETOUR`] rooms of the shortest are offered — beyond that they stop
    /// being alternatives and start being detours.
    pub fn routes(&self, from: Place, to: Place, want: usize) -> Vec<Route> {
        if want == 0 || !self.places.contains_key(&from) || !self.places.contains_key(&to) {
            return Vec::new();
        }
        if from == to {
            return vec![Route { places: vec![from], steps: Vec::new() }];
        }
        let Some(shortest) = self.route(from, to) else {
            return Vec::new();
        };
        let limit = shortest.len() + DETOUR;

        // Depth-first over simple paths, pruned at `limit`. A house is tens of rooms and the
        // graph is sparse, so this is cheaper than it looks and simpler than Yen's algorithm —
        // which needs edge weights this graph does not have, every door being one door.
        let mut found: Vec<Route> = Vec::new();
        let mut effort = 0usize;
        let mut path = vec![from];
        let mut steps: Vec<Step> = Vec::new();
        // One cursor per level of the path: how far through that place's exits we have looked.
        let mut cursor = vec![0usize];

        while let Some(&at) = path.last() {
            effort += 1;
            if effort > EFFORT {
                break;
            }
            let exits = &self.places[&at].exits;
            let i = *cursor.last().expect("a cursor per place on the path");

            if i >= exits.len() || path.len() >= limit {
                path.pop();
                cursor.pop();
                steps.pop();
                continue;
            }
            *cursor.last_mut().expect("a cursor per place") += 1;
            let (next, step) = exits[i];

            if next == to {
                let mut places = path.clone();
                places.push(to);
                let mut how = steps.clone();
                how.push(step);
                found.push(Route { places, steps: how });
                continue;
            }
            // Simple paths only. Walking through a room twice is not a route.
            if path.contains(&next) {
                continue;
            }
            path.push(next);
            steps.push(step);
            cursor.push(0);
        }

        // Shortest first, then by the fewest flights — given two ways of equal length, the one
        // with less stair on it is the one somebody carrying a cup of tea would pick.
        found.sort_by_key(|r| (r.places.len(), r.flights()));
        found.truncate(want);
        found
    }
}

/// Where the project's own idea of a room and the drawing disagree about connection.
///
/// Split out of [`of`] so the configurator can say "this room is drawn but has no door" without
/// the assistant having to care: an unreachable room is a drawing that is not finished, and the
/// person who can fix it is looking at the Designer, not talking to Juno.
pub fn unreachable(project: &Project) -> Vec<String> {
    let layout = of(project);
    let places = layout.places();
    let Some((first, _)) = places.first() else {
        return Vec::new();
    };
    places
        .iter()
        .filter(|(place, _)| layout.route(*first, *place).is_none())
        .map(|(_, node)| node.name.clone())
        .collect()
}
