//! The current house as one small graph.
//!
//! Only three relationships are stored in this view:
//!
//! - [`Relation::Contains`] says where something is;
//! - [`Relation::Connects`] says which spaces a physical connector joins; and
//! - [`Relation::About`] attaches current knowledge to its subject.
//!
//! Visibility, adjacency, reachability and open-plan membership are deliberately derived. They
//! are answers over topology, geometry and live state, not independent facts that can drift from
//! the floor plan. The graph is rebuilt from the current [`Runtime`] whenever it is requested, so
//! it contains the newest state and active memory but never conversation history or evidence.

use crate::floorplan;
use crate::house::project::{BindingId, Project, RoomId};
use crate::house::working_memory::MemorySubject;
use crate::runtime::Runtime;
use crate::world;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub const SCHEMA: &str = "juno.context_graph.v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Relation {
    Contains,
    Connects,
    About,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub attributes: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Edge {
    pub from: String,
    pub relation: Relation,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextGraph {
    pub schema: String,
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VisibleLight {
    pub binding: BindingId,
    pub name: String,
    pub room: RoomId,
    pub room_name: String,
    pub state: String,
    pub on: Option<bool>,
}

#[derive(Default)]
struct Builder {
    nodes: BTreeMap<String, Node>,
    edges: BTreeSet<Edge>,
}

impl Builder {
    fn node(&mut self, id: impl Into<String>, kind: &str) -> &mut Node {
        let id = id.into();
        self.nodes.entry(id.clone()).or_insert_with(|| Node {
            id,
            kind: kind.into(),
            attributes: Map::new(),
        })
    }

    fn attr(&mut self, id: &str, key: &str, value: impl Into<Value>) {
        if let Some(node) = self.nodes.get_mut(id) {
            node.attributes.insert(key.into(), value.into());
        }
    }

    fn edge(&mut self, from: impl Into<String>, relation: Relation, to: impl Into<String>) {
        self.edges.insert(Edge {
            from: from.into(),
            relation,
            to: to.into(),
        });
    }

    fn finish(self) -> ContextGraph {
        ContextGraph {
            schema: SCHEMA.into(),
            nodes: self.nodes.into_values().collect(),
            edges: self.edges.into_iter().collect(),
        }
    }
}

fn room_node(id: RoomId) -> String {
    format!("room:{id}")
}

fn device_node(id: u32) -> String {
    format!("device:{id}")
}

fn binding_node(id: BindingId) -> String {
    format!("binding:{id}")
}

fn value_object<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

fn point_on_segment(point: world::Point, start: world::Point, end: world::Point) -> bool {
    let cross = (point.y - start.y) * (end.x - start.x) - (point.x - start.x) * (end.y - start.y);
    if cross.abs() > 0.03 {
        return false;
    }
    let dot = (point.x - start.x) * (end.x - start.x) + (point.y - start.y) * (end.y - start.y);
    let length = (end.x - start.x).powi(2) + (end.y - start.y).powi(2);
    dot >= -0.03 && dot <= length + 0.03
}

fn in_polygon(point: world::Point, polygon: &[world::Point]) -> bool {
    if polygon.len() < 3 {
        return false;
    }
    if polygon
        .iter()
        .zip(polygon.iter().cycle().skip(1))
        .take(polygon.len())
        .any(|(&a, &b)| point_on_segment(point, a, b))
    {
        return true;
    }
    let mut inside = false;
    let mut previous = polygon[polygon.len() - 1];
    for &current in polygon {
        if (current.y > point.y) != (previous.y > point.y)
            && point.x
                < (previous.x - current.x) * (point.y - current.y) / (previous.y - current.y)
                    + current.x
        {
            inside = !inside;
        }
        previous = current;
    }
    inside
}

fn boundary_point(boundary: &world::Boundary, at: f64) -> world::Point {
    let dx = boundary.end.x - boundary.start.x;
    let dy = boundary.end.y - boundary.start.y;
    let length = dx.hypot(dy);
    if length <= f64::EPSILON {
        return boundary.start;
    }
    world::Point {
        x: boundary.start.x + dx / length * at,
        y: boundary.start.y + dy / length * at,
    }
}

fn world_rooms_at(floor: &world::Floor, point: world::Point) -> Vec<RoomId> {
    let mut rooms = floor
        .spaces
        .iter()
        .filter(|space| in_polygon(point, &space.points))
        .filter_map(|space| space.room_id)
        .collect::<Vec<_>>();
    rooms.sort_unstable();
    rooms.dedup();
    rooms
}

fn contact_open(rt: &Runtime, binding: Option<BindingId>) -> bool {
    let Some(state) = binding.and_then(|id| rt.state_of(id)) else {
        return false;
    };
    state.get("open").and_then(Value::as_bool) == Some(true)
        || state.get("closed").and_then(Value::as_bool) == Some(false)
        || state
            .get("contact")
            .and_then(Value::as_str)
            .is_some_and(|value| matches!(value.to_lowercase().as_str(), "open" | "opened"))
}

fn add_connector(
    builder: &mut Builder,
    id: String,
    floor_id: &str,
    kind: &str,
    point: Value,
    rooms: Vec<RoomId>,
    sight_open: bool,
    passable: bool,
    outside_if_boundary: bool,
) {
    builder.node(id.clone(), "connector");
    builder.attr(&id, "kind", kind);
    builder.attr(&id, "floor", floor_id);
    builder.attr(&id, "position", point);
    builder.attr(&id, "sight_open", sight_open);
    builder.attr(&id, "passable", passable);
    builder.edge(format!("floor:{floor_id}"), Relation::Contains, id.clone());
    // One incident room means an exterior opening. Keep the outdoors as an endpoint so the graph
    // remains topologically complete, but visibility traversal below treats it as a terminal —
    // two windows on opposite sides of a house do not make their rooms mutually visible.
    if outside_if_boundary && rooms.len() < 2 {
        builder.node("outside", "outside");
        builder.edge(id.clone(), Relation::Connects, "outside");
    }
    for room in rooms {
        builder.edge(room_node(room), Relation::Connects, id.clone());
    }
}

fn world_topology(rt: &Runtime, builder: &mut Builder, room_floors: &mut BTreeMap<RoomId, String>) {
    for floor in &rt.project.world.floors {
        let floor_id = format!("floor:{}", floor.id);
        builder.node(floor_id.clone(), "floor");
        builder.attr(&floor_id, "name", floor.name.clone());
        builder.attr(&floor_id, "elevation_m", floor.elevation);
        builder.attr(
            &floor_id,
            "size_m",
            json!({ "width": floor.width, "depth": floor.depth }),
        );
        builder.edge("house", Relation::Contains, floor_id.clone());

        for space in &floor.spaces {
            let Some(room) = space.room_id else { continue };
            let room_id = room_node(room);
            room_floors.insert(room, floor.id.clone());
            builder.attr(&room_id, "space_id", space.id.clone());
            builder.attr(&room_id, "polygon", value_object(&space.points));
            builder.edge(floor_id.clone(), Relation::Contains, room_id);
        }

        for boundary in &floor.boundaries {
            if matches!(
                boundary.kind,
                world::BoundaryKind::Open | world::BoundaryKind::HalfWall
            ) {
                let point = boundary_point(
                    boundary,
                    ((boundary.end.x - boundary.start.x).hypot(boundary.end.y - boundary.start.y))
                        / 2.0,
                );
                let kind = match boundary.kind {
                    world::BoundaryKind::Open => "open_boundary",
                    world::BoundaryKind::HalfWall => "half_wall",
                    world::BoundaryKind::Wall => unreachable!(),
                };
                add_connector(
                    builder,
                    format!("connector:{}:{}", floor.id, boundary.id),
                    &floor.id,
                    kind,
                    value_object(&point),
                    world_rooms_at(floor, point),
                    true,
                    boundary.kind == world::BoundaryKind::Open,
                    true,
                );
            }
            for opening in &boundary.openings {
                let point = boundary_point(boundary, opening.at + opening.width / 2.0);
                let (kind, passable, sight_open) = match opening.kind {
                    world::OpeningKind::Archway => ("archway", true, true),
                    world::OpeningKind::Window => ("window", false, true),
                    world::OpeningKind::Door => {
                        let open = contact_open(rt, opening.contact_binding);
                        ("door", true, open)
                    }
                };
                let id = format!("connector:{}:{}:{}", floor.id, boundary.id, opening.id);
                add_connector(
                    builder,
                    id.clone(),
                    &floor.id,
                    kind,
                    value_object(&point),
                    world_rooms_at(floor, point),
                    sight_open,
                    passable,
                    true,
                );
                if let Some(contact) = opening.contact_binding {
                    builder.attr(&id, "contact_binding", contact);
                    if let Some(state) = rt.state_of(contact) {
                        builder.attr(&id, "current_state", value_object(state));
                    }
                }
            }
        }

        for furniture in &floor.furniture {
            let id = format!("furniture:{}:{}", floor.id, furniture.id);
            builder.node(id.clone(), "furniture");
            builder.attr(&id, "type", furniture.kind.clone());
            builder.attr(
                &id,
                "position",
                json!({ "x": furniture.x, "y": furniture.y }),
            );
            builder.attr(&id, "size_m", json!({ "width": furniture.width, "depth": furniture.depth, "height": furniture.height }));
            let rooms = world_rooms_at(
                floor,
                world::Point {
                    x: furniture.x,
                    y: furniture.y,
                },
            );
            if let Some(room) = rooms.first() {
                builder.edge(room_node(*room), Relation::Contains, id);
            } else {
                builder.edge(floor_id.clone(), Relation::Contains, id);
            }
        }

        for connector in &floor.connectors {
            let id = format!("connector:{}:{}", floor.id, connector.id);
            let point = world::Point {
                x: connector.rect.x + connector.rect.w / 2.0,
                y: connector.rect.y + connector.rect.h / 2.0,
            };
            let kind = match connector.kind {
                world::ConnectorKind::Stairs => "stairs",
                world::ConnectorKind::Void => "void",
                world::ConnectorKind::DoubleHeight => "double_height",
            };
            add_connector(
                builder,
                id.clone(),
                &floor.id,
                kind,
                value_object(&connector.rect),
                world_rooms_at(floor, point),
                false,
                connector.kind == world::ConnectorKind::Stairs,
                false,
            );
            if let Some(to_floor) = &connector.to_floor {
                builder.attr(&id, "to_floor", to_floor.clone());
                if let Some(to_connector) = &connector.to_connector {
                    builder.edge(
                        id,
                        Relation::Connects,
                        format!("connector:{to_floor}:{to_connector}"),
                    );
                }
            }
        }
    }
}

fn legacy_topology(
    project: &Project,
    builder: &mut Builder,
    room_floors: &mut BTreeMap<RoomId, String>,
) {
    for storey in &project.floorplan.storeys {
        let floor_id = format!("floor:{}", storey.id);
        builder.node(floor_id.clone(), "floor");
        builder.attr(&floor_id, "name", storey.name.clone());
        builder.attr(&floor_id, "level", storey.level);
        builder.edge("house", Relation::Contains, floor_id.clone());
        for room in &storey.rooms {
            let Some(id) = room.room_id else { continue };
            let node = room_node(id);
            room_floors.insert(id, storey.id.clone());
            builder.attr(&node, "space_id", room.id.clone());
            builder.attr(&node, "bounds", json!({ "x": room.x, "y": room.y, "width": room.w, "height": room.h, "shape": format!("{:?}", room.shape).to_lowercase() }));
            builder.edge(floor_id.clone(), Relation::Contains, node);
        }
        for opening in &storey.openings {
            let rooms = storey
                .rooms
                .iter()
                .filter(|room| room.touches(opening.x, opening.y, project.floorplan.wall))
                .filter_map(|room| room.room_id)
                .collect::<Vec<_>>();
            let (kind, passable, sight_open) = match opening.kind {
                floorplan::OpeningKind::Archway => ("archway", true, true),
                floorplan::OpeningKind::HalfWall => ("half_wall", false, true),
                floorplan::OpeningKind::Window => ("window", false, true),
                floorplan::OpeningKind::Door => ("door", true, false),
            };
            add_connector(
                builder,
                format!("connector:{}:{}", storey.id, opening.id),
                &storey.id,
                kind,
                json!({ "x": opening.x, "y": opening.y, "width": opening.width }),
                rooms,
                sight_open,
                passable,
                true,
            );
        }
        for item in &storey.items {
            let kind = match item.kind {
                floorplan::ItemKind::Furniture => "furniture",
                floorplan::ItemKind::Stairs | floorplan::ItemKind::Void => "connector",
            };
            let prefix = if kind == "furniture" {
                "furniture"
            } else {
                "connector"
            };
            let id = format!("{prefix}:{}:{}", storey.id, item.id);
            builder.node(id.clone(), kind);
            builder.attr(&id, "name", item.name.clone());
            builder.attr(&id, "type", format!("{:?}", item.kind).to_lowercase());
            builder.attr(
                &id,
                "bounds",
                json!({ "x": item.x, "y": item.y, "width": item.w, "height": item.h }),
            );
            if kind == "connector" {
                builder.attr(&id, "sight_open", false);
                builder.attr(&id, "passable", item.kind == floorplan::ItemKind::Stairs);
                builder.edge(floor_id.clone(), Relation::Contains, id.clone());
            }
            if let Some(room) = storey
                .room_at(item.x + item.w / 2.0, item.y + item.h / 2.0)
                .and_then(|r| r.room_id)
            {
                builder.edge(
                    room_node(room),
                    if kind == "connector" {
                        Relation::Connects
                    } else {
                        Relation::Contains
                    },
                    id,
                );
            } else if kind != "connector" {
                builder.edge(floor_id.clone(), Relation::Contains, id);
            }
        }
    }

    // A flight going up and an overlapping flight going down on the next level are the two ends
    // of one staircase. The legacy plan derives this rather than storing a second to-floor fact.
    for lower in &project.floorplan.storeys {
        let Some(upper) = project
            .floorplan
            .storeys
            .iter()
            .find(|storey| storey.level == lower.level + 1)
        else {
            continue;
        };
        for up in lower.items.iter().filter(|item| {
            item.kind == floorplan::ItemKind::Stairs && item.going == floorplan::Going::Up
        }) {
            for down in upper.items.iter().filter(|item| {
                item.kind == floorplan::ItemKind::Stairs
                    && item.going == floorplan::Going::Down
                    && up.x < item.x + item.w
                    && item.x < up.x + up.w
                    && up.y < item.y + item.h
                    && item.y < up.y + up.h
            }) {
                builder.edge(
                    format!("connector:{}:{}", lower.id, up.id),
                    Relation::Connects,
                    format!("connector:{}:{}", upper.id, down.id),
                );
            }
        }
    }
}

impl ContextGraph {
    /// Build the graph the model should see now. Audit evidence is intentionally omitted.
    pub fn current(rt: &Runtime, person: Option<&str>) -> Self {
        let mut builder = Builder::default();
        builder.node("house", "house");
        builder.attr("house", "name", rt.project.settings.name.clone());
        builder.attr(
            "house",
            "description",
            rt.project.settings.description.clone(),
        );
        builder.attr("house", "address", rt.project.settings.address.clone());
        builder.attr("house", "timezone", rt.project.settings.timezone.clone());

        for room in &rt.project.rooms {
            let id = room_node(room.id);
            builder.node(id.clone(), "room");
            builder.attr(&id, "key", room.key.clone());
            builder.attr(&id, "name", room.title.clone());
            builder.attr(&id, "aliases", value_object(&room.aliases));
            builder.attr(&id, "labels", value_object(&room.labels));
            builder.attr(&id, "description", room.context.description.clone());
            builder.attr(&id, "notes", value_object(&room.context.notes));
            builder.attr(&id, "learned", value_object(&room.context.learned));
            builder.attr(&id, "facts", value_object(&room.context.facts));
        }

        let mut room_floors = BTreeMap::new();
        if rt.project.world.is_empty() {
            legacy_topology(&rt.project, &mut builder, &mut room_floors);
        } else {
            world_topology(rt, &mut builder, &mut room_floors);
        }
        for room in &rt.project.rooms {
            if room_floors.contains_key(&room.id) {
                continue;
            }
            let floor = (!room.floor.trim().is_empty()).then(|| {
                rt.project
                    .world
                    .floors
                    .iter()
                    .find(|floor| {
                        floor.id == room.floor || floor.name.eq_ignore_ascii_case(&room.floor)
                    })
                    .map(|floor| floor.id.clone())
                    .or_else(|| {
                        rt.project
                            .floorplan
                            .storeys
                            .iter()
                            .find(|floor| {
                                floor.id == room.floor
                                    || floor.name.eq_ignore_ascii_case(&room.floor)
                            })
                            .map(|floor| floor.id.clone())
                    })
                    .unwrap_or_else(|| room.floor.clone())
            });
            match floor {
                Some(floor) if builder.nodes.contains_key(&format!("floor:{floor}")) => {
                    builder.edge(
                        format!("floor:{floor}"),
                        Relation::Contains,
                        room_node(room.id),
                    );
                }
                _ => builder.edge("house", Relation::Contains, room_node(room.id)),
            }
        }

        for device in &rt.project.devices {
            let id = device_node(device.id);
            builder.node(id.clone(), "device");
            builder.attr(&id, "name", device.name.clone());
            builder.attr(&id, "driver", device.driver_id.clone());
            builder.attr(&id, "aliases", value_object(&device.context.aliases));
            builder.attr(&id, "description", device.context.description.clone());
            builder.attr(&id, "notes", value_object(&device.context.notes));
            builder.attr(&id, "facts", value_object(&device.context.facts));
            let rooms = rt
                .project
                .bindings_of(device.id)
                .filter_map(|binding| rt.project.room_of(binding.id))
                .collect::<BTreeSet<_>>();
            if rooms.is_empty() {
                builder.edge("house", Relation::Contains, id.clone());
            } else {
                for room in rooms {
                    builder.edge(room_node(room), Relation::Contains, id.clone());
                }
            }
            for binding in rt.project.bindings_of(device.id) {
                let binding_id = binding_node(binding.id);
                builder.node(binding_id.clone(), "binding");
                builder.attr(&binding_id, "name", binding.name.clone());
                builder.attr(&binding_id, "proxy_type", binding.proxy_type.clone());
                if let Some(state) = rt.state_of(binding.id) {
                    builder.attr(&binding_id, "current_state", value_object(state));
                }
                if let Some(contract) = rt.contract_of(binding.id) {
                    builder.attr(&binding_id, "commands", value_object(&contract.commands));
                    builder.attr(&binding_id, "capabilities", value_object(&contract.caps));
                }
                if let Some(pose) = rt.project.world.placements.get(&binding.id) {
                    builder.attr(&binding_id, "pose", value_object(pose));
                } else if let Some(pose) = rt.project.floorplan.placement.devices.get(&binding.id) {
                    builder.attr(&binding_id, "pose", value_object(pose));
                }
                builder.edge(id.clone(), Relation::Contains, binding_id);
            }
        }

        for scene in &rt.project.scenes {
            let id = format!("scene:{}", scene.id);
            builder.node(id.clone(), "scene");
            builder.attr(&id, "key", scene.key.clone());
            builder.attr(&id, "name", scene.title.clone());
            builder.attr(&id, "steps", value_object(&scene.steps));
            if scene.rooms.is_empty() {
                builder.edge("house", Relation::Contains, id);
            } else {
                for room in &scene.rooms {
                    builder.edge(room_node(*room), Relation::Contains, id.clone());
                }
            }
        }

        // Standing behavior is canonical house state just like a scene. Project it into the
        // same graph so test/evaluation clients and reasoning surfaces do not have to infer a
        // successfully created rule from a transient tool receipt. Rules belong to the house;
        // their serialized trigger/actions retain exact room and binding identities.
        for automation in rt.automations() {
            let id = format!("automation:{}", automation.id);
            builder.node(id.clone(), "automation");
            builder.attr(&id, "name", automation.name.clone());
            builder.attr(&id, "enabled", automation.enabled);
            builder.attr(&id, "created_by", automation.created_by.clone());
            builder.attr(&id, "runs", automation.runs);
            builder.attr(&id, "last_run", value_object(&automation.last_run));
            builder.attr(&id, "trigger", value_object(&automation.triggers));
            builder.attr(&id, "condition", value_object(&automation.conditions));
            builder.attr(&id, "action", value_object(&automation.actions));
            builder.edge("house", Relation::Contains, id);
        }

        // Approved notes only. Pending and rejected prose lives in the review table, not here.
        for note in &rt.project.context_notes {
            if !builder.nodes.contains_key(&note.subject) {
                continue;
            }
            let id = format!("note:{}", note.id);
            builder.node(id.clone(), "note");
            builder.attr(&id, "text", note.text.clone());
            builder.attr(&id, "source", note.source.clone());
            builder.edge(id, Relation::About, note.subject.clone());
        }

        // Only the active value is projected. Evidence remains available through the explicit
        // memory API and is not part of ordinary model context.
        for memory in rt.project.active_memories(person) {
            let target = match &memory.subject {
                MemorySubject::House => "house".into(),
                MemorySubject::Room(id) => room_node(*id),
                MemorySubject::Device(id) => device_node(*id),
                MemorySubject::Scene(id) => format!("scene:{id}"),
                MemorySubject::Person(name) => {
                    let id = format!("person:{}", name.trim().to_lowercase());
                    builder.node(id.clone(), "person");
                    builder.attr(&id, "name", name.clone());
                    id
                }
            };
            if !builder.nodes.contains_key(&target) {
                continue;
            }
            let id = format!("memory:{}", memory.id);
            builder.node(id.clone(), "memory");
            builder.attr(&id, "scope", value_object(&memory.scope));
            builder.attr(&id, "kind", value_object(&memory.kind));
            builder.attr(&id, "key", memory.key.clone());
            builder.attr(&id, "value", memory.value.clone());
            builder.attr(&id, "summary", memory.summary.clone());
            builder.attr(&id, "applies_to", value_object(&memory.applies_to));
            builder.attr(&id, "updated_at", memory.updated_at);
            builder.edge(id, Relation::About, target);
        }

        builder.finish()
    }

    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|node| node.id == id)
    }

    /// Rooms connected to `room` through openings that currently pass sight.
    pub fn visible_rooms(&self, room: RoomId) -> BTreeSet<RoomId> {
        let start = room_node(room);
        if self.node(&start).is_none() {
            return BTreeSet::new();
        }
        let mut seen = BTreeSet::from([start.clone()]);
        let mut queue = VecDeque::from([start]);
        while let Some(current) = queue.pop_front() {
            for edge in self
                .edges
                .iter()
                .filter(|edge| edge.relation == Relation::Connects)
            {
                let next = if edge.from == current {
                    &edge.to
                } else if edge.to == current {
                    &edge.from
                } else {
                    continue;
                };
                let Some(next_node) = self.node(next) else {
                    continue;
                };
                if next_node.kind == "outside" {
                    continue;
                }
                let current_node = self.node(&current).expect("queued nodes exist");
                let connector_open = |node: &Node| {
                    node.kind != "connector"
                        || node.attributes.get("sight_open").and_then(Value::as_bool) == Some(true)
                };
                if connector_open(current_node)
                    && connector_open(next_node)
                    && seen.insert(next.clone())
                {
                    queue.push_back(next.clone());
                }
            }
        }
        seen.into_iter()
            .filter_map(|id| id.strip_prefix("room:")?.parse().ok())
            .collect()
    }

    /// Physical light bindings that can be in the speaker's sightline from this room.
    ///
    /// Without a camera or an observer pose, the honest granularity is room-level: all fixtures
    /// in this room plus fixtures across currently sight-open connectors. The returned live state
    /// lets the model resolve “that light over there” when exactly one visible fixture is on.
    pub fn visible_lights(&self, rt: &Runtime, room: RoomId) -> Vec<VisibleLight> {
        let rooms = self.visible_rooms(room);
        let mut lights = rt
            .project
            .bindings
            .iter()
            .filter(|binding| binding.proxy_type == "light")
            .filter(|binding| !rt.project.is_group_binding(binding.id))
            .filter_map(|binding| {
                let room = rt.project.room_of(binding.id)?;
                rooms.contains(&room).then_some((binding, room))
            })
            .filter_map(|(binding, room)| {
                let room_name = rt.project.room(room)?.title.clone();
                let state = crate::api::ai::state_summary(rt, binding.id);
                let on = rt.state_of(binding.id).and_then(light_is_on);
                Some(VisibleLight {
                    binding: binding.id,
                    name: binding.name.clone(),
                    room,
                    room_name,
                    state,
                    on,
                })
            })
            .collect::<Vec<_>>();
        lights.sort_by(|a, b| {
            b.on.unwrap_or(false)
                .cmp(&a.on.unwrap_or(false))
                .then_with(|| a.room_name.cmp(&b.room_name))
                .then_with(|| a.name.cmp(&b.name))
        });
        lights
    }

    pub fn learned_about(&self, subject: &str) -> Vec<&str> {
        self.edges
            .iter()
            .filter(|edge| edge.relation == Relation::About && edge.to == subject)
            .filter_map(|edge| self.node(&edge.from))
            .filter(|node| node.kind == "note")
            .filter_map(|node| node.attributes.get("text").and_then(Value::as_str))
            .collect()
    }
}

fn light_is_on(state: &crate::driver::Args) -> Option<bool> {
    if let Some(on) = state.get("on").and_then(Value::as_bool) {
        return Some(on);
    }
    if let Some(level) = state
        .get("level")
        .or_else(|| state.get("brightness"))
        .and_then(Value::as_f64)
    {
        return Some(level > 0.0);
    }
    None
}

/// A compact initial-context line for deictic commands. No model tool call is needed.
pub fn room_sightline_digest(rt: &Runtime, room: RoomId) -> Option<String> {
    let graph = ContextGraph::current(rt, None);
    room_sightline_digest_from(rt, &graph, room)
}

pub fn room_sightline_digest_from(
    rt: &Runtime,
    graph: &ContextGraph,
    room: RoomId,
) -> Option<String> {
    let visible_rooms = graph.visible_rooms(room);
    let open_rooms = visible_rooms
        .iter()
        .filter(|id| **id != room)
        .filter_map(|id| rt.project.room(*id).map(|room| room.title.clone()))
        .collect::<Vec<_>>();
    let lights = graph.visible_lights(rt, room);
    if open_rooms.is_empty() && lights.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    if !open_rooms.is_empty() {
        parts.push(format!("sight-open to {}", open_rooms.join(", ")));
    }
    if !lights.is_empty() {
        let list = lights
            .iter()
            .map(|light| {
                format!(
                    "[{}] {} ({}; {})",
                    light.binding, light.name, light.room_name, light.state
                )
            })
            .collect::<Vec<_>>();
        parts.push(format!(
            "potentially visible lights now: {}",
            list.join(", ")
        ));
    }
    Some(format!(
        "Sightline context (derived from the floor plan and current state): {}.",
        parts.join("; ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::floorplan::OpeningKind;
    use driver_sdk::proxy::registry::ProxyRegistry;

    fn open_plan() -> (Runtime, RoomId, RoomId) {
        let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
        let kitchen = rt.project.add_room("kitchen", "Kitchen");
        let dining = rt.project.add_room("dining", "Dining");
        rt.project.floorplan = serde_json::from_value(serde_json::json!({
            "w": 8.0, "h": 4.0, "wall": 0.2,
            "storeys": [{
                "id": "ground", "name": "Ground", "level": 0,
                "rooms": [
                    { "id": "k", "name": "Kitchen", "shape": "rect", "x": 0.0, "y": 0.0, "w": 4.0, "h": 4.0, "cut": { "w": 0.0, "h": 0.0 }, "turn": 0, "roomId": kitchen },
                    { "id": "d", "name": "Dining", "shape": "rect", "x": 4.0, "y": 0.0, "w": 4.0, "h": 4.0, "cut": { "w": 0.0, "h": 0.0 }, "turn": 0, "roomId": dining }
                ],
                "openings": [{ "id": "arch", "kind": "archway", "x": 4.0, "y": 2.0, "width": 2.0, "along": "v" }]
            }],
            "placement": {}
        })).unwrap();
        (rt, kitchen, dining)
    }

    #[test]
    fn open_plan_visibility_is_derived_from_connectors() {
        let (rt, kitchen, dining) = open_plan();
        let graph = ContextGraph::current(&rt, None);
        assert_eq!(
            graph.visible_rooms(kitchen),
            BTreeSet::from([kitchen, dining])
        );
        assert!(graph.edges.iter().all(|edge| matches!(
            edge.relation,
            Relation::Contains | Relation::Connects | Relation::About
        )));
    }

    #[test]
    fn shut_legacy_doors_do_not_create_a_sightline() {
        let (mut rt, kitchen, dining) = open_plan();
        rt.project.floorplan.storeys[0].openings[0].kind = OpeningKind::Door;
        let graph = ContextGraph::current(&rt, None);
        assert_eq!(graph.visible_rooms(kitchen), BTreeSet::from([kitchen]));
        assert!(!graph.visible_rooms(kitchen).contains(&dining));
    }

    #[test]
    fn outdoors_is_an_endpoint_not_a_shortcut_between_windows() {
        let (mut rt, kitchen, dining) = open_plan();
        rt.project.floorplan.storeys[0].openings = serde_json::from_value(serde_json::json!([
            { "id": "k-window", "kind": "window", "x": 0.0, "y": 2.0, "width": 1.0, "along": "v" },
            { "id": "d-window", "kind": "window", "x": 8.0, "y": 2.0, "width": 1.0, "along": "v" }
        ]))
        .unwrap();
        let graph = ContextGraph::current(&rt, None);
        assert_eq!(graph.visible_rooms(kitchen), BTreeSet::from([kitchen]));
        assert!(!graph.visible_rooms(kitchen).contains(&dining));
    }

    #[test]
    fn room_context_includes_an_on_light_across_an_archway() {
        let (mut rt, kitchen, dining) = open_plan();
        crate::demo::load(&mut rt).unwrap();
        let device = rt
            .add_device("juno.virtual.light", "Dining Pendant")
            .unwrap();
        let binding = rt.project.bindings_of(device).next().unwrap().id;
        rt.project.assign(dining, binding);
        rt.set_state(BTreeMap::from([(
            binding,
            BTreeMap::from([("on".into(), json!(true)), ("level".into(), json!(65))]),
        )]));

        let graph = ContextGraph::current(&rt, None);
        let lights = graph.visible_lights(&rt, kitchen);
        assert_eq!(lights.len(), 1);
        assert_eq!(lights[0].binding, binding);
        assert_eq!(lights[0].on, Some(true));
        let digest = room_sightline_digest_from(&rt, &graph, kitchen).unwrap();
        assert!(digest.contains("Dining Pendant"), "{digest}");
        assert!(digest.contains("on 65%"), "{digest}");
    }

    #[test]
    fn graph_projects_active_automations_as_canonical_house_state() {
        use crate::house::automation::{Action, Automation, Trigger};
        let (mut rt, kitchen, _) = open_plan();
        let automation = rt
            .add_automation(Automation {
                id: 0,
                name: "Gentle morning".into(),
                enabled: true,
                triggers: vec![Trigger::Time {
                    at: "07:00".into(),
                    days: vec![],
                }],
                conditions: vec![],
                actions: vec![Action::Room {
                    room: kitchen,
                    command: "all_lights_on".into(),
                    args: Default::default(),
                }],
                created_by: "ai".into(),
                runs: 0,
                last_run: None,
            })
            .unwrap();

        let graph = ContextGraph::current(&rt, None);
        let node = graph
            .nodes
            .iter()
            .find(|node| node.id == format!("automation:{automation}"))
            .expect("automation is projected");
        assert_eq!(node.kind, "automation");
        assert_eq!(node.attributes["name"], "Gentle morning");
        assert_eq!(node.attributes["enabled"], true);
        assert!(graph.edges.iter().any(|edge| {
            edge.from == "house"
                && edge.relation == Relation::Contains
                && edge.to == node.id
        }));
    }

    #[test]
    fn graph_omits_memory_evidence_and_keeps_latest_value() {
        use crate::house::working_memory::{
            MemoryKind, MemoryScope, MemorySource, MemorySubject, MemoryWrite,
        };
        let (mut rt, kitchen, _) = open_plan();
        let write = |value| MemoryWrite {
            id: None,
            scope: MemoryScope::Household,
            person: None,
            subject: MemorySubject::Room(kitchen),
            kind: MemoryKind::Preference,
            key: "lighting.level".into(),
            value: json!(value),
            summary: format!("Use level {value}"),
            applies_to: vec![],
            source: MemorySource::Explicit,
        };
        rt.project.upsert_memory(write(30), None, 1).unwrap();
        rt.project.upsert_memory(write(20), None, 2).unwrap();
        let value = serde_json::to_value(ContextGraph::current(&rt, None)).unwrap();
        let encoded = value.to_string();
        assert!(encoded.contains("Use level 20"));
        assert!(!encoded.contains("Use level 30"));
        assert!(!encoded.contains("evidence"));
    }
}
