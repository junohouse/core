//! The physical world model: floors, barriers, placed devices, and the small amount of
//! deterministic geometry an automation needs to explain its real-world effect.
//!
//! This deliberately is not a CAD system or a lighting renderer.  It records the facts that
//! change automation behaviour — where a sensor can see, where a light reaches, and what a
//! wall, half-wall, opening, or stairwell lets through — in metres and from one source of truth.

use crate::house::project::{BindingId, Project};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const WORLD_VERSION: u32 = 1;
const MIN_SPAN: f64 = 0.1;
const MIN_FLOOR: f64 = 3.0;
const MAX_FLOOR: f64 = 200.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoundaryKind {
    Wall,
    HalfWall,
    /// A named boundary between two semantic spaces in an open plan. It is useful context but
    /// does not obstruct sight, sensing, or light.
    Open,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpeningKind {
    Door,
    Window,
    Archway,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorKind {
    Stairs,
    Void,
    DoubleHeight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CoverageKind {
    /// A ceiling lamp or ordinary device whose direction does not matter.
    #[default]
    Omni,
    /// A spotlight or a pointed sensor. `heading_deg` points into the centre of the cone.
    Cone,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Opening {
    pub id: String,
    pub kind: OpeningKind,
    /// Distance from the boundary's start point, in metres.
    pub at: f64,
    pub width: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Boundary {
    pub id: String,
    pub start: Point,
    pub end: Point,
    pub kind: BoundaryKind,
    /// Metres above the finished floor. Full walls use the floor's `ceiling_height`.
    #[serde(default)]
    pub height: f64,
    #[serde(default)]
    pub openings: Vec<Opening>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Space {
    pub id: String,
    pub name: String,
    /// The operational Juno room this physical area represents, if it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room_id: Option<u32>,
    /// A clockwise, orthogonal polygon. The editor creates rectangles but keeps a polygon so
    /// adjoining open-plan areas remain separately nameable without a fake wall.
    pub points: Vec<Point>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Connector {
    pub id: String,
    pub kind: ConnectorKind,
    pub rect: Rect,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_floor: Option<String>,
}

/// A fixed physical object that matters to how people occupy and move through a space.
///
/// Furnishings do not yet block a light ray — walls are the reliable occluders — but retaining
/// them is essential context for the person reviewing an automation and for an assistant
/// reasoning about a sensor pointed at a sofa, dining table, or stair landing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Furniture {
    pub id: String,
    /// A concise catalogue-style type, for example `sofa`, `dining_table`, or `fridge`.
    pub kind: String,
    /// Centre point, in metres relative to this floor.
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub depth: f64,
    #[serde(default)]
    pub height: f64,
    #[serde(default)]
    pub heading_deg: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Floor {
    pub id: String,
    pub name: String,
    /// Height relative to the ground-floor datum. Ordering is not inferred from a name.
    pub elevation: f64,
    pub width: f64,
    pub depth: f64,
    #[serde(default = "default_ceiling")]
    pub ceiling_height: f64,
    #[serde(default)]
    pub spaces: Vec<Space>,
    #[serde(default)]
    pub boundaries: Vec<Boundary>,
    #[serde(default)]
    pub connectors: Vec<Connector>,
    /// Fixed physical context captured from a plan or entered by an installer.
    #[serde(default)]
    pub furniture: Vec<Furniture>,
}

fn default_ceiling() -> f64 { 2.6 }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Coverage {
    #[serde(default)]
    pub kind: CoverageKind,
    /// Metres from the placed binding. Zero means "not modelled yet".
    #[serde(default)]
    pub range: f64,
    /// Degrees, only meaningful for `cone`.
    #[serde(default = "default_beam")]
    pub beam_deg: f64,
}

fn default_beam() -> f64 { 100.0 }

impl Default for Coverage {
    fn default() -> Self {
        Coverage { kind: CoverageKind::Omni, range: 0.0, beam_deg: default_beam() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DevicePose {
    pub floor_id: String,
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub height: f64,
    #[serde(default)]
    pub heading_deg: f64,
    #[serde(default)]
    pub coverage: Coverage,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorldModel {
    #[serde(default = "world_version")]
    pub version: u32,
    #[serde(default)]
    pub floors: Vec<Floor>,
    /// Keyed by binding id: a lamp and an occupancy sensor on the same device can stand in
    /// different physical places, while a bridge has no reason to appear on a plan at all.
    #[serde(default)]
    pub placements: BTreeMap<BindingId, DevicePose>,
}

fn world_version() -> u32 { WORLD_VERSION }

impl Default for WorldModel {
    fn default() -> Self {
        WorldModel { version: WORLD_VERSION, floors: Vec::new(), placements: BTreeMap::new() }
    }
}

impl WorldModel {
    pub fn is_empty(&self) -> bool { self.floors.is_empty() }

    pub fn floor(&self, id: &str) -> Option<&Floor> {
        self.floors.iter().find(|f| f.id == id)
    }

    pub fn check(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.version != WORLD_VERSION {
            out.push(format!("world model version {} is unsupported", self.version));
        }
        let mut ids = BTreeSet::new();
        for floor in &self.floors {
            let at = format!("floor `{}`", label(&floor.id, &floor.name));
            unique(&mut ids, &format!("floor:{}", floor.id), &at, &mut out);
            finite(&at, "elevation", floor.elevation, &mut out);
            span(&at, "width", floor.width, MIN_FLOOR, MAX_FLOOR, &mut out);
            span(&at, "depth", floor.depth, MIN_FLOOR, MAX_FLOOR, &mut out);
            span(&at, "ceiling height", floor.ceiling_height, 1.8, 8.0, &mut out);

            let mut local = BTreeSet::new();
            for space in &floor.spaces {
                let sat = format!("space `{}` on {at}", label(&space.id, &space.name));
                unique(&mut local, &format!("space:{}", space.id), &sat, &mut out);
                if space.points.len() < 3 {
                    out.push(format!("{sat}: needs at least three points"));
                }
                for point in &space.points {
                    point_in_floor(point, floor, &sat, &mut out);
                }
                if !orthogonal(&space.points) {
                    out.push(format!("{sat}: edges must be horizontal or vertical"));
                }
            }
            for boundary in &floor.boundaries {
                let bat = format!("boundary `{}` on {at}", boundary.id);
                unique(&mut local, &format!("boundary:{}", boundary.id), &bat, &mut out);
                point_in_floor(&boundary.start, floor, &bat, &mut out);
                point_in_floor(&boundary.end, floor, &bat, &mut out);
                let length = segment_length(&boundary.start, &boundary.end);
                if length < MIN_SPAN || !length.is_finite() {
                    out.push(format!("{bat}: must be at least {MIN_SPAN}m long"));
                }
                if !axis(&boundary.start, &boundary.end) {
                    out.push(format!("{bat}: must be horizontal or vertical"));
                }
                if boundary.kind == BoundaryKind::HalfWall {
                    span(&bat, "height", boundary.height, 0.4, floor.ceiling_height, &mut out);
                }
                for opening in &boundary.openings {
                    let oat = format!("opening `{}` on {bat}", opening.id);
                    unique(&mut local, &format!("opening:{}", opening.id), &oat, &mut out);
                    span(&oat, "width", opening.width, MIN_SPAN, length.max(MIN_SPAN), &mut out);
                    span(&oat, "position", opening.at, 0.0, length, &mut out);
                    if opening.at + opening.width > length + 0.0001 {
                        out.push(format!("{oat}: extends past its boundary"));
                    }
                }
            }
            for connector in &floor.connectors {
                let cat = format!("connector `{}` on {at}", connector.id);
                unique(&mut local, &format!("connector:{}", connector.id), &cat, &mut out);
                rect_in_floor(&connector.rect, floor, &cat, &mut out);
                if let Some(target) = &connector.to_floor
                    && target == &floor.id
                {
                    out.push(format!("{cat}: cannot connect a floor to itself"));
                }
            }
            for furniture in &floor.furniture {
                let fat = format!("furniture `{}` on {at}", label(&furniture.id, &furniture.kind));
                unique(&mut local, &format!("furniture:{}", furniture.id), &fat, &mut out);
                point_in_floor(&Point { x: furniture.x, y: furniture.y }, floor, &fat, &mut out);
                span(&fat, "width", furniture.width, MIN_SPAN, 20.0, &mut out);
                span(&fat, "depth", furniture.depth, MIN_SPAN, 20.0, &mut out);
                span(&fat, "height", furniture.height, 0.0, floor.ceiling_height, &mut out);
                span(&fat, "heading", furniture.heading_deg, -3600.0, 3600.0, &mut out);
            }
        }
        for floor in &self.floors {
            for connector in &floor.connectors {
                if let Some(target) = &connector.to_floor
                    && self.floor(target).is_none()
                {
                    out.push(format!("connector `{}` names unknown floor `{target}`", connector.id));
                }
            }
        }
        for (binding, pose) in &self.placements {
            let at = format!("placement of binding {binding}");
            let Some(floor) = self.floor(&pose.floor_id) else {
                out.push(format!("{at}: names unknown floor `{}`", pose.floor_id));
                continue;
            };
            point_in_floor(&Point { x: pose.x, y: pose.y }, floor, &at, &mut out);
            span(&at, "height", pose.height, 0.0, floor.ceiling_height, &mut out);
            span(&at, "heading", pose.heading_deg, -3600.0, 3600.0, &mut out);
            span(&at, "coverage range", pose.coverage.range, 0.0, 80.0, &mut out);
            span(&at, "coverage angle", pose.coverage.beam_deg, 1.0, 360.0, &mut out);
        }
        out
    }

    /// A compact, structured briefing for an LLM or a read-only floorplan. Values are already
    /// resolved to human names, so a caller does not need to join the project again.
    pub fn context(&self, project: &Project) -> Value {
        json!({
            "version": self.version,
            "floors": self.floors.iter().map(|f| json!({
                "id": f.id, "name": f.name, "elevation_m": f.elevation,
                "spaces": f.spaces.iter().map(|s| json!({
                    "id": s.id, "name": s.name, "room": s.room_id.and_then(|id|
                        project.rooms.iter().find(|r| r.id == id).map(|r| r.title.clone())),
                })).collect::<Vec<_>>(),
                "open_boundaries": f.boundaries.iter().filter(|b| b.kind == BoundaryKind::Open)
                    .map(|b| b.id.clone()).collect::<Vec<_>>(),
                "connects_to": f.connectors.iter().filter_map(|c| c.to_floor.clone())
                    .collect::<Vec<_>>(),
                "furniture": f.furniture.iter().map(|item| json!({
                    "id": item.id, "kind": item.kind, "x": item.x, "y": item.y,
                    "width_m": item.width, "depth_m": item.depth,
                    "height_m": item.height, "heading_deg": item.heading_deg,
                })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "placed_devices": self.placements.iter().filter_map(|(id, pose)| project.binding(*id)
                .map(|b| json!({ "binding": id, "name": b.name, "kind": b.proxy_type,
                    "floor": pose.floor_id, "x": pose.x, "y": pose.y,
                    "heading_deg": pose.heading_deg, "coverage": pose.coverage })))
                .collect::<Vec<_>>(),
        })
    }

    /// A deterministic, advisory preview. It never predicts a person or light level: it says
    /// which named spaces the actual placed sensor/light geometry can reach.
    pub fn preview_automation(&self, project: &Project, doc: &Value) -> Value {
        if self.is_empty() {
            return json!({ "ok": true, "observed_spaces": [], "illuminated_spaces": [],
                "findings": [{ "level": "info",
                    "message": "No physical world model has been drawn yet, so spatial impact cannot be assessed." }] });
        }
        let triggers: Vec<u32> = doc.get("trigger").and_then(Value::as_array).into_iter()
            .flatten().filter_map(|v| v.get("binding").and_then(Value::as_u64))
            .map(|id| id as u32).collect();
        let mut targets: BTreeSet<u32> = BTreeSet::new();
        for action in doc.get("action").and_then(Value::as_array).into_iter().flatten() {
            match action.get("kind").and_then(Value::as_str) {
                Some("device") => action.get("binding").and_then(Value::as_u64)
                    .map(|id| { targets.insert(id as u32); }),
                Some("room") => {
                    if let Some(room) = action.get("room").and_then(Value::as_u64) {
                        if let Some(r) = project.rooms.iter().find(|r| r.id == room as u32) {
                            targets.extend(r.bindings.iter().copied());
                        }
                    }
                    None
                }
                _ => None,
            };
        }
        let mut findings = Vec::new();
        let mut observed = BTreeSet::new();
        let mut lit = BTreeSet::new();
        for id in triggers {
            let Some(binding) = project.binding(id) else { continue; };
            if !is_sensor(&binding.proxy_type) { continue; }
            let Some(pose) = self.placements.get(&id) else {
                findings.push(json!({"level":"warning", "binding":id,
                    "message": format!("{} is a trigger but has no world-model placement.", binding.name)}));
                continue;
            };
            let spaces = self.covered_spaces(pose);
            if spaces.is_empty() {
                findings.push(json!({"level":"warning", "binding":id,
                    "message": format!("{} has no configured detection coverage.", binding.name)}));
            }
            observed.extend(spaces);
        }
        for id in targets {
            let Some(binding) = project.binding(id) else { continue; };
            if !is_light(&binding.proxy_type) { continue; }
            let Some(pose) = self.placements.get(&id) else {
                findings.push(json!({"level":"warning", "binding":id,
                    "message": format!("{} is controlled but has no world-model placement.", binding.name)}));
                continue;
            };
            let spaces = self.covered_spaces(pose);
            if spaces.is_empty() {
                findings.push(json!({"level":"warning", "binding":id,
                    "message": format!("{} has no configured light coverage.", binding.name)}));
            }
            lit.extend(spaces);
        }
        let missed: Vec<_> = observed.difference(&lit).cloned().collect();
        if !observed.is_empty() && !lit.is_empty() && !missed.is_empty() {
            findings.push(json!({"level":"warning", "spaces": missed,
                "message":"The controlled lights do not cover every space the triggering sensor observes."}));
        }
        json!({
            "ok": true,
            "observed_spaces": observed.into_iter().collect::<Vec<_>>(),
            "illuminated_spaces": lit.into_iter().collect::<Vec<_>>(),
            "findings": findings,
        })
    }

    fn covered_spaces(&self, pose: &DevicePose) -> BTreeSet<String> {
        let Some(floor) = self.floor(&pose.floor_id) else { return BTreeSet::new(); };
        floor.spaces.iter().filter_map(|space| {
            let target = centroid(&space.points)?;
            if covers(pose, target) && !blocked(floor, Point { x: pose.x, y: pose.y }, target,
                                                   pose.height) {
                Some(space.id.clone())
            } else { None }
        }).collect()
    }
}

/// Decode either a native v1 world model or the wall-segment capture format used by scanner
/// applications. Unlike the retired webui converter, every capture floor, wall, opening,
/// furnishing, and stair footprint survives.
pub fn import_value(value: Value) -> Result<(WorldModel, Vec<String>), String> {
    if value.get("version").is_some() {
        let model: WorldModel = serde_json::from_value(value).map_err(|e| e.to_string())?;
        return Ok((model, Vec::new()));
    }
    let floors = value.get("floors").and_then(Value::as_array)
        .ok_or_else(|| "expected a world model or a capture with floors".to_string())?;
    let mut report = Vec::new();
    let mut out = WorldModel::default();
    for (i, raw) in floors.iter().enumerate() {
        let Some(walls) = raw.get("walls").and_then(Value::as_array) else { continue; };
        let id = raw.get("id").and_then(Value::as_str).unwrap_or("floor").to_string();
        let mut floor = Floor { id: if i == 0 { id } else { format!("{id}-{i}") },
            name: raw.get("name").and_then(Value::as_str).unwrap_or("Floor").to_string(),
            elevation: raw.get("level").and_then(Value::as_f64).unwrap_or(i as f64) * default_ceiling(), width: MIN_FLOOR, depth: MIN_FLOOR,
            ceiling_height: default_ceiling(), spaces: Vec::new(), boundaries: Vec::new(),
            connectors: Vec::new(), furniture: Vec::new() };
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for (wi, wall) in walls.iter().enumerate() {
            let point = |name: &str| -> Option<Point> { Some(Point {
                x: wall.get(name)?.get("x")?.as_f64()?, y: wall.get(name)?.get("y")?.as_f64()? }) };
            let (Some(start), Some(end)) = (point("start"), point("end")) else { continue; };
            min_x = min_x.min(start.x).min(end.x); min_y = min_y.min(start.y).min(end.y);
            max_x = max_x.max(start.x).max(end.x); max_y = max_y.max(start.y).max(end.y);
            floor.boundaries.push(Boundary { id: wall.get("id").and_then(Value::as_str)
                .unwrap_or("wall").to_string() + &format!("-{wi}"), start, end,
                kind: BoundaryKind::Wall, height: 0.0, openings: Vec::new() });
        }
        // A capture's walls are not necessarily its full drawing extent: this plan's stair is
        // outside the living-room shell. Include objects and stairs in the canvas bounds so the
        // imported view preserves the complete captured floor rather than cropping useful
        // context off the edge.
        for item in raw.get("furniture").and_then(Value::as_array).into_iter().flatten() {
            let Some(position) = capture_point(item, "position") else { continue; };
            let (width, depth) = capture_furniture_size(item);
            min_x = min_x.min(position.x - width / 2.0); max_x = max_x.max(position.x + width / 2.0);
            min_y = min_y.min(position.y - depth / 2.0); max_y = max_y.max(position.y + depth / 2.0);
        }
        for stair in raw.get("stairs").and_then(Value::as_array).into_iter().flatten() {
            let Some(position) = capture_point(stair, "position") else { continue; };
            let width = number(stair, "width").unwrap_or(100.0).abs();
            let depth = number(stair, "depth").unwrap_or(200.0).abs();
            min_x = min_x.min(position.x); max_x = max_x.max(position.x + width);
            min_y = min_y.min(position.y); max_y = max_y.max(position.y + depth);
        }
        // Captures may be centred on zero and commonly use centimetres. Translate them into a
        // positive, metre-based canvas before storing, so the validator and every UI see one
        // coordinate system.
        let span = (max_x - min_x).max(max_y - min_y);
        let scale = if span > MAX_FLOOR { 100.0 } else { 1.0 };
        for boundary in &mut floor.boundaries {
            // Scanner exports regularly miss an axis by a few centimetres — a 469 cm wall
            // ending at x=650 rather than x=653 is visibly and physically still a vertical
            // wall. The world model is deliberately orthogonal, so normalise only this tiny
            // capture noise before the general validator sees it. `scale` keeps this at five
            // centimetres for captures expressed in either metres or centimetres.
            let snap = 0.05 * scale;
            if (boundary.start.x - boundary.end.x).abs() <= snap { boundary.end.x = boundary.start.x; }
            if (boundary.start.y - boundary.end.y).abs() <= snap { boundary.end.y = boundary.start.y; }
            boundary.start.x = (boundary.start.x - min_x) / scale + 0.5;
            boundary.start.y = (boundary.start.y - min_y) / scale + 0.5;
            boundary.end.x = (boundary.end.x - min_x) / scale + 0.5;
            boundary.end.y = (boundary.end.y - min_y) / scale + 0.5;
        }
        floor.width = ((max_x - min_x) / scale + 1.0).clamp(MIN_FLOOR, MAX_FLOOR);
        floor.depth = ((max_y - min_y) / scale + 1.0).clamp(MIN_FLOOR, MAX_FLOOR);
        for kind in ["doors", "windows"] {
            for (oi, opening) in raw.get(kind).and_then(Value::as_array).into_iter().flatten().enumerate() {
                let Some(wall_id) = opening.get("wallId").and_then(Value::as_str) else { continue; };
                let Some(boundary) = floor.boundaries.iter_mut().find(|b| b.id.starts_with(wall_id)) else { continue; };
                let len = segment_length(&boundary.start, &boundary.end);
                // Capture applications store `position` at the *centre* of a door/window.
                // World openings store their leading-edge offset because that is what makes
                // `at + width <= boundary length` directly checkable. Treating a centred 311 cm
                // window as an edge offset was the source of the apparent overhangs on imports.
                let width = opening.get("width").and_then(Value::as_f64)
                    .map(|width| width / scale)
                    .unwrap_or(if kind == "doors" { 0.9 } else { 1.2 })
                    .clamp(MIN_SPAN, len.max(MIN_SPAN));
                let centre = opening.get("position").and_then(Value::as_f64)
                    .unwrap_or(0.5).clamp(0.0, 1.0) * len;
                let at = (centre - width / 2.0).clamp(0.0, (len - width).max(0.0));
                boundary.openings.push(Opening { id: opening.get("id").and_then(Value::as_str)
                    .unwrap_or(kind).to_string() + &format!("-{oi}"),
                    kind: if kind == "doors" { OpeningKind::Door } else { OpeningKind::Window },
                    at, width });
            }
        }
        for (fi, item) in raw.get("furniture").and_then(Value::as_array).into_iter().flatten().enumerate() {
            let Some(position) = capture_point(item, "position") else { continue; };
            let (width, depth) = capture_furniture_size(item);
            floor.furniture.push(Furniture {
                id: format!("{}-{fi}", item.get("id").and_then(Value::as_str).unwrap_or("furniture")),
                kind: item.get("catalogId").or_else(|| item.get("kind")).and_then(Value::as_str)
                    .unwrap_or("furniture").to_string(),
                x: (position.x - min_x) / scale + 0.5,
                y: (position.y - min_y) / scale + 0.5,
                width: (width / scale).clamp(MIN_SPAN, 20.0),
                depth: (depth / scale).clamp(MIN_SPAN, 20.0),
                height: (number(item, "height").unwrap_or(0.0) / scale).clamp(0.0, default_ceiling()),
                heading_deg: number(item, "rotation").unwrap_or(0.0),
            });
        }
        for (si, stair) in raw.get("stairs").and_then(Value::as_array).into_iter().flatten().enumerate() {
            let Some(position) = capture_point(stair, "position") else { continue; };
            floor.connectors.push(Connector {
                id: format!("{}-{si}", stair.get("id").and_then(Value::as_str).unwrap_or("stairs")),
                kind: ConnectorKind::Stairs,
                rect: Rect {
                    x: (position.x - min_x) / scale + 0.5,
                    y: (position.y - min_y) / scale + 0.5,
                    w: (number(stair, "width").unwrap_or(100.0).abs() / scale).clamp(0.5, 20.0),
                    h: (number(stair, "depth").unwrap_or(200.0).abs() / scale).clamp(0.5, 20.0),
                },
                to_floor: None,
            });
        }
        if !floor.boundaries.is_empty() { out.floors.push(floor); }
    }
    if out.floors.is_empty() { return Err("the capture has no usable walls".into()); }
    let furniture = out.floors.iter().map(|floor| floor.furniture.len()).sum::<usize>();
    let stairs = out.floors.iter().map(|floor| floor.connectors.len()).sum::<usize>();
    report.push(format!("Imported capture walls, openings, {furniture} furnishings, and {stairs} stair footprints. Add named spaces to complete the world model."));
    Ok((out, report))
}

fn number(value: &Value, key: &str) -> Option<f64> { value.get(key).and_then(Value::as_f64) }

fn capture_point(value: &Value, key: &str) -> Option<Point> {
    Some(Point { x: value.get(key)?.get("x")?.as_f64()?, y: value.get(key)?.get("y")?.as_f64()? })
}

/// Open3D furniture expresses its base dimensions in capture units and can scale each drawing
/// axis independently. A few catalogue items omit their dimensions, so use a conservative
/// real-world footprint rather than dropping them from the plan.
fn capture_furniture_size(value: &Value) -> (f64, f64) {
    let kind = value.get("catalogId").or_else(|| value.get("kind")).and_then(Value::as_str).unwrap_or("");
    let fallback = match kind {
        "bookshelf" => (90.0, 30.0),
        "chair" => (55.0, 55.0),
        "sofa" => (220.0, 100.0),
        "dining_table" => (150.0, 85.0),
        "fridge" => (90.0, 90.0),
        _ => (80.0, 60.0),
    };
    let sx = value.get("scale").and_then(|scale| number(scale, "x")).unwrap_or(1.0).abs();
    let sy = value.get("scale").and_then(|scale| number(scale, "y")).unwrap_or(1.0).abs();
    (number(value, "width").unwrap_or(fallback.0).abs() * sx,
     number(value, "depth").unwrap_or(fallback.1).abs() * sy)
}

fn is_light(kind: &str) -> bool { kind == "light" || kind.contains("light") }
fn is_sensor(kind: &str) -> bool { kind == "sensor" || kind.contains("sensor") || kind.contains("occupancy") }
fn label<'a>(id: &'a str, name: &'a str) -> &'a str { if name.is_empty() { id } else { name } }
fn finite(at: &str, name: &str, value: f64, out: &mut Vec<String>) {
    if !value.is_finite() { out.push(format!("{at}: {name} is not a number")); }
}
fn span(at: &str, name: &str, value: f64, min: f64, max: f64, out: &mut Vec<String>) {
    if !value.is_finite() || value < min || value > max {
        out.push(format!("{at}: {name} is outside {min}–{max}m"));
    }
}
fn unique(seen: &mut BTreeSet<String>, id: &str, at: &str, out: &mut Vec<String>) {
    if !seen.insert(id.into()) { out.push(format!("{at}: duplicate id")); }
}
fn point_in_floor(point: &Point, floor: &Floor, at: &str, out: &mut Vec<String>) {
    if !point.x.is_finite() || !point.y.is_finite() || point.x < 0.0 || point.y < 0.0
        || point.x > floor.width || point.y > floor.depth {
        out.push(format!("{at}: point is outside its floor"));
    }
}
fn rect_in_floor(rect: &Rect, floor: &Floor, at: &str, out: &mut Vec<String>) {
    span(at, "width", rect.w, MIN_SPAN, floor.width, out);
    span(at, "height", rect.h, MIN_SPAN, floor.depth, out);
    point_in_floor(&Point { x: rect.x, y: rect.y }, floor, at, out);
    point_in_floor(&Point { x: rect.x + rect.w, y: rect.y + rect.h }, floor, at, out);
}
fn axis(a: &Point, b: &Point) -> bool { (a.x - b.x).abs() < 0.0001 || (a.y - b.y).abs() < 0.0001 }
fn orthogonal(points: &[Point]) -> bool {
    points.iter().zip(points.iter().cycle().skip(1)).take(points.len()).all(|(a, b)| axis(a, b))
}
fn segment_length(a: &Point, b: &Point) -> f64 { ((a.x-b.x).powi(2) + (a.y-b.y).powi(2)).sqrt() }
fn centroid(points: &[Point]) -> Option<Point> {
    if points.is_empty() { return None; }
    let (x, y) = points.iter().fold((0.0, 0.0), |(x, y), p| (x + p.x, y + p.y));
    Some(Point { x: x / points.len() as f64, y: y / points.len() as f64 })
}
fn covers(pose: &DevicePose, target: Point) -> bool {
    if pose.coverage.range <= 0.0 { return false; }
    let dx = target.x - pose.x; let dy = target.y - pose.y;
    if (dx*dx + dy*dy).sqrt() > pose.coverage.range { return false; }
    if pose.coverage.kind == CoverageKind::Omni { return true; }
    let angle = dy.atan2(dx).to_degrees();
    let delta = ((angle - pose.heading_deg + 540.0) % 360.0 - 180.0).abs();
    delta <= pose.coverage.beam_deg / 2.0
}
fn blocked(floor: &Floor, from: Point, to: Point, ray_height: f64) -> bool {
    floor.boundaries.iter().filter(|b| b.kind != BoundaryKind::Open).any(|b| {
        let wall_height = if b.kind == BoundaryKind::HalfWall { b.height } else { floor.ceiling_height };
        if ray_height > wall_height || !segments_cross(from, to, b.start, b.end) { return false; }
        // An archway is a real opening; doors and windows remain opaque in this static model.
        !b.openings.iter().any(|o| o.kind == OpeningKind::Archway)
    })
}
fn segments_cross(a: Point, b: Point, c: Point, d: Point) -> bool {
    fn orient(a: Point, b: Point, c: Point) -> f64 { (b.x-a.x)*(c.y-a.y) - (b.y-a.y)*(c.x-a.x) }
    let ab_c = orient(a,b,c); let ab_d = orient(a,b,d); let cd_a = orient(c,d,a); let cd_b = orient(c,d,b);
    ab_c * ab_d < -0.00001 && cd_a * cd_b < -0.00001
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_world_is_valid() { assert!(WorldModel::default().check().is_empty()); }

    #[test]
    fn walls_must_stay_orthogonal() {
        let world = WorldModel { floors: vec![Floor { id:"g".into(), name:"Ground".into(), elevation:0., width:10., depth:10., ceiling_height:2.6, spaces:vec![], boundaries:vec![Boundary { id:"w".into(), start:Point{x:0.,y:0.}, end:Point{x:1.,y:1.}, kind:BoundaryKind::Wall,height:0.,openings:vec![]}], connectors:vec![], furniture:vec![] }], ..Default::default() };
        assert!(world.check().iter().any(|p| p.contains("horizontal or vertical")));
    }

    #[test]
    fn cone_does_not_reach_behind_it() {
        let pose = DevicePose { floor_id:"g".into(), x:0., y:0., height:2., heading_deg:0., coverage:Coverage { kind:CoverageKind::Cone, range:5., beam_deg:90. } };
        assert!(covers(&pose, Point{x:3.,y:0.}));
        assert!(!covers(&pose, Point{x:-3.,y:0.}));
    }

    #[test]
    fn centred_capture_openings_and_small_scan_skew_import_cleanly() {
        // The common scanner shape: centimetres, opening centres expressed as fractions, and a
        // vertical wall whose two x values differ by three centimetres. All three are present in
        // SanjeevHouse.json and none should turn a usable capture into a rejected world model.
        let capture = serde_json::json!({
            "floors": [{
                "id": "ground", "name": "Ground Floor",
                "walls": [
                    { "id": "top", "start": {"x": -129.0, "y": -449.0}, "end": {"x": 287.0, "y": -449.0} },
                    { "id": "side", "start": {"x": 653.0, "y": -349.0}, "end": {"x": 650.0, "y": 120.0} }
                ],
                "doors": [{ "id": "door", "wallId": "top", "position": 0.7597, "width": 98.0 }],
                "windows": [{ "id": "wide-window", "wallId": "top", "position": 0.5518, "width": 311.0 }],
                "furniture": [
                    { "id": "sofa", "catalogId": "sofa", "position": { "x": 425.0, "y": -300.0 }, "rotation": 90.0, "width": 227.0, "depth": 109.0, "height": 108.0 },
                    { "id": "shelf", "catalogId": "bookshelf", "position": { "x": 500.0, "y": 250.0 }, "rotation": 180.0 }
                ],
                "stairs": [{ "id": "stairs", "position": { "x": -320.0, "y": -200.0 }, "width": 100.0, "depth": 300.0 }]
            }]
        });
        let (world, _) = import_value(capture).expect("capture imports");
        assert!(world.check().is_empty(), "{:#?}", world.check());
        let top = &world.floors[0].boundaries[0];
        assert!(top.openings.iter().all(|o| o.at >= 0.0 && o.at + o.width <= 4.17));
        let side = &world.floors[0].boundaries[1];
        assert_eq!(side.start.x, side.end.x, "small scan skew is snapped to vertical");
        assert_eq!(world.floors[0].furniture.len(), 2, "captured furniture remains editable context");
        assert_eq!(world.floors[0].connectors.len(), 1, "an external stair footprint is retained");
        assert!(world.floors[0].width > 9.0, "the canvas grows to include the stair, not just walls");
    }
}
