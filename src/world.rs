//! The physical world model: floors, barriers, placed devices, and the deterministic geometry
//! an automation needs to explain its real-world effect.
//!
//! This deliberately is not a CAD system. It records the facts that change automation behavior
//! — where a sensor can see, where a light reaches, and what a wall, opening, or stairwell lets
//! through — in meters and from one source of truth.

use crate::driver::Args;
use crate::house::project::{BindingId, Project};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const WORLD_VERSION: u32 = 1;
const MIN_SPAN: f64 = 0.1;
const MIN_FLOOR: f64 = 3.0;
const MAX_FLOOR: f64 = 200.0;
const MIN_CEILING: f64 = 1.8;
const MAX_CEILING: f64 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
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
    /// A spotlight or a pointed sensor. `heading_deg` points into the center of the cone.
    Cone,
}

/// How a light or sensor is physically installed.  Coverage geometry describes what the
/// device reaches; mounting describes why its height and orientation make sense to a person
/// (and gives the assistant enough context to distinguish a ceiling light from a floor lamp).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MountKind {
    #[default]
    Unspecified,
    Ceiling,
    Wall,
    FloorLamp,
    Tabletop,
    Freestanding,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Opening {
    pub id: String,
    pub kind: OpeningKind,
    /// Distance from the boundary's start point, in meters.
    pub at: f64,
    pub width: f64,
    /// The source editor's opening family — `sliding`, `casement`, `pocket`, and so on.
    /// It is presentation data, but keeping it makes an imported drawing editable instead of
    /// turning every door back into the same generic gap.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub style: String,
    #[serde(default)]
    pub height: f64,
    #[serde(default)]
    pub sill_height: f64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub swing: String,
    #[serde(default)]
    pub flip_side: bool,
    /// A contact input physically installed on this door. Optional and backward-compatible:
    /// old drawings simply have no attachment.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contact_binding: Option<BindingId>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Boundary {
    pub id: String,
    pub start: Point,
    pub end: Point,
    pub kind: BoundaryKind,
    /// Meters above the finished floor. Full walls use the floor's `ceiling_height`.
    #[serde(default)]
    pub height: f64,
    /// Thickness is not relevant to ray casting, but is a real part of a drawn plan and is
    /// retained so a floor brought in from an editor can be adjusted without redrawing it.
    #[serde(default = "default_wall_thickness")]
    pub thickness: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curve: Option<Point>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub color: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub texture: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub interior_color: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub interior_texture: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub exterior_color: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub exterior_texture: String,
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
    /// A clockwise polygon. The basic editor makes rectangular spaces, while imported plans
    /// may legitimately contain angled walls or a more detailed outline.
    pub points: Vec<Point>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub color: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub floor_texture: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub category: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_offset: Option<Point>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Connector {
    pub id: String,
    pub kind: ConnectorKind,
    pub rect: Rect,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_floor: Option<String>,
    /// The matching landing/stair footprint on `to_floor`.  A floor alone says where the
    /// staircase goes, but not which of several stairwells is the same physical opening.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_connector: Option<String>,
    #[serde(default)]
    pub heading_deg: f64,
    #[serde(default)]
    pub riser_count: u32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub direction: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub style: String,
}

/// A fixed physical object that matters to how people occupy and move through a space.
///
/// Furnishings do not yet block a light ray — walls are the reliable occluders — but retaining
/// them is essential context for the person reviewing an automation and for an assistant
/// reasoning about a sensor pointed at a sofa, dining table, or stair landing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Furniture {
    pub id: String,
    /// A concise catalog-style type, for example `sofa`, `dining_table`, or `fridge`.
    pub kind: String,
    /// Center point, in meters relative to this floor.
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub depth: f64,
    #[serde(default)]
    pub height: f64,
    #[serde(default)]
    pub heading_deg: f64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub color: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub material: String,
    #[serde(default)]
    pub locked: bool,
}

/// A structural column from a drawing. It is deliberately separate from furniture: a column is
/// not a wall for reach calculations, but it is fixed context and must survive a plan import.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Column {
    pub id: String,
    pub x: f64,
    pub y: f64,
    pub shape: String,
    pub diameter: f64,
    pub height: f64,
    #[serde(default)]
    pub heading_deg: f64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub color: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Guide {
    pub id: String,
    /// `horizontal` or `vertical`.
    pub orientation: String,
    pub position: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Measurement {
    pub id: String,
    pub start: Point,
    pub end: Point,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Annotation {
    pub id: String,
    pub start: Point,
    pub end: Point,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(default)]
    pub offset: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextAnnotation {
    pub id: String,
    pub x: f64,
    pub y: f64,
    pub text: String,
    #[serde(default)]
    pub font_size: f64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub color: String,
    #[serde(default)]
    pub heading_deg: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entourage {
    pub id: String,
    pub def_id: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    #[serde(default)]
    pub heading_deg: f64,
    #[serde(default = "one")]
    pub opacity: f64,
    #[serde(default)]
    pub locked: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EntourageDef {
    pub id: String,
    pub name: String,
    pub data_url: String,
    #[serde(default = "one")]
    pub aspect: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BackgroundImage {
    pub data_url: String,
    pub position: Point,
    #[serde(default = "one")]
    pub scale: f64,
    #[serde(default = "one")]
    pub opacity: f64,
    #[serde(default)]
    pub heading_deg: f64,
    #[serde(default)]
    pub locked: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ElementGroup {
    pub id: String,
    #[serde(default)]
    pub element_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Floor {
    pub id: String,
    pub name: String,
    /// Height relative to the ground-floor datum. Ordering is not inferred from a name.
    pub elevation: f64,
    /// Placement of this floor's local drawing in the shared house coordinate system.  Scans
    /// are commonly made with the phone facing a different direction on each storey, so this
    /// transform is deliberately separate from the editable local geometry.
    #[serde(default)]
    pub origin: Point,
    #[serde(default)]
    pub heading_deg: f64,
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
    #[serde(default)]
    pub columns: Vec<Column>,
    #[serde(default)]
    pub guides: Vec<Guide>,
    #[serde(default)]
    pub measurements: Vec<Measurement>,
    #[serde(default)]
    pub annotations: Vec<Annotation>,
    #[serde(default)]
    pub text_annotations: Vec<TextAnnotation>,
    #[serde(default)]
    pub entourage: Vec<Entourage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<BackgroundImage>,
    #[serde(default)]
    pub groups: Vec<ElementGroup>,
}

fn default_ceiling() -> f64 {
    2.6
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Coverage {
    #[serde(default)]
    pub kind: CoverageKind,
    /// Meters from the placed binding. Zero means "not modelled yet".
    #[serde(default)]
    pub range: f64,
    /// Degrees, only meaningful for `cone`.
    #[serde(default = "default_beam")]
    pub beam_deg: f64,
}

fn default_beam() -> f64 {
    100.0
}

impl Default for Coverage {
    fn default() -> Self {
        Coverage {
            kind: CoverageKind::Omni,
            range: 0.0,
            beam_deg: default_beam(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DevicePose {
    pub floor_id: String,
    /// Other floor slices reached by the same physical fixture, such as a light over an open
    /// stairwell. The primary pose is transformed through each floor's origin and rotation, so
    /// one vertical fixture keeps one position and binding while each floor clips its reach.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub additional_floor_ids: Vec<String>,
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub mount: MountKind,
    #[serde(default)]
    pub height: f64,
    #[serde(default)]
    pub heading_deg: f64,
    #[serde(default)]
    pub coverage: Coverage,
}

/// Fixed pose of a microphone array whose hardware beam angles are measured from its USB edge.
/// It is separate from binding placements because a ReSpeaker belongs to the voice service, not a
/// Core device driver, but it still needs to live in the same portable physical model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MicrophonePose {
    pub floor_id: String,
    pub x: f64,
    pub y: f64,
    #[serde(default)]
    pub height: f64,
    /// Local floor-plan heading from array center toward the USB/notched edge. XVF beam 0° points
    /// along this line, then measured angles increase clockwise in SVG/plan coordinates.
    #[serde(default)]
    pub usb_heading_deg: f64,
}

impl DevicePose {
    fn appears_on_floor(&self, floor_id: &str) -> bool {
        self.floor_id == floor_id || self.additional_floor_ids.iter().any(|id| id == floor_id)
    }

    fn floor_ids(&self) -> impl Iterator<Item = &String> {
        std::iter::once(&self.floor_id).chain(self.additional_floor_ids.iter())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorldModel {
    #[serde(default = "world_version")]
    pub version: u32,
    /// Geographic bearing of the top edge of the plan, clockwise from true north. This belongs
    /// to the house rather than a floor: floor headings align independently scanned storeys
    /// inside the same house frame, while this value tells that frame which way it faces.
    #[serde(default)]
    pub north_bearing_deg: f64,
    #[serde(default)]
    pub floors: Vec<Floor>,
    /// Keyed by binding id: a lamp and an occupancy sensor on the same device can stand in
    /// different physical places, while a bridge has no reason to appear on a plan at all.
    #[serde(default)]
    pub placements: BTreeMap<BindingId, DevicePose>,
    /// ReSpeaker id to its fixed array center and USB zero-degree reference.
    #[serde(default)]
    pub microphones: BTreeMap<String, MicrophonePose>,
    /// User supplied symbols that floor-plan editors keep at project scope. They are kept with
    /// the world document so an entourage item still has its picture after moving controllers.
    #[serde(default)]
    pub entourage_defs: Vec<EntourageDef>,
}

fn world_version() -> u32 {
    WORLD_VERSION
}

impl Default for WorldModel {
    fn default() -> Self {
        WorldModel {
            version: WORLD_VERSION,
            north_bearing_deg: 0.0,
            floors: Vec::new(),
            placements: BTreeMap::new(),
            microphones: BTreeMap::new(),
            entourage_defs: Vec::new(),
        }
    }
}

fn default_wall_thickness() -> f64 {
    0.15
}
fn one() -> f64 {
    1.0
}

impl WorldModel {
    pub fn is_empty(&self) -> bool {
        self.floors.is_empty()
    }

    pub fn floor(&self, id: &str) -> Option<&Floor> {
        self.floors.iter().find(|f| f.id == id)
    }

    /// Express a physical device's primary pose in another floor's local coordinate frame.
    fn pose_on_floor(&self, pose: &DevicePose, floor_id: &str) -> Option<DevicePose> {
        if !pose.appears_on_floor(floor_id) {
            return None;
        }
        if pose.floor_id == floor_id {
            return Some(pose.clone());
        }
        let primary = self.floor(&pose.floor_id)?;
        let target = self.floor(floor_id)?;
        let point = point_between_floors(
            Point {
                x: pose.x,
                y: pose.y,
            },
            primary,
            target,
        );
        let mut local = pose.clone();
        local.floor_id = floor_id.to_string();
        local.additional_floor_ids.clear();
        local.x = point.x;
        local.y = point.y;
        local.heading_deg += primary.heading_deg - target.heading_deg;
        Some(local)
    }

    pub fn check(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.version != WORLD_VERSION {
            out.push(format!(
                "world model version {} is unsupported",
                self.version
            ));
        }
        finite(
            "house orientation",
            "plan-top bearing",
            self.north_bearing_deg,
            &mut out,
        );
        if self.north_bearing_deg.is_finite() && !(0.0..360.0).contains(&self.north_bearing_deg) {
            out.push("house orientation: plan-top bearing is outside 0–359.999°".into());
        }
        let mut ids = BTreeSet::new();
        for floor in &self.floors {
            let at = format!("floor `{}`", label(&floor.id, &floor.name));
            unique(&mut ids, &format!("floor:{}", floor.id), &at, &mut out);
            finite(&at, "elevation", floor.elevation, &mut out);
            finite(&at, "origin x", floor.origin.x, &mut out);
            finite(&at, "origin y", floor.origin.y, &mut out);
            span(
                &at,
                "plan rotation",
                floor.heading_deg,
                -3600.0,
                3600.0,
                &mut out,
            );
            span(&at, "width", floor.width, MIN_FLOOR, MAX_FLOOR, &mut out);
            span(&at, "depth", floor.depth, MIN_FLOOR, MAX_FLOOR, &mut out);
            span(
                &at,
                "ceiling height",
                floor.ceiling_height,
                MIN_CEILING,
                MAX_CEILING,
                &mut out,
            );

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
                if polygon_area(&space.points).abs() < 0.001 {
                    out.push(format!("{sat}: has no usable area"));
                }
            }
            for boundary in &floor.boundaries {
                let bat = format!("boundary `{}` on {at}", boundary.id);
                unique(
                    &mut local,
                    &format!("boundary:{}", boundary.id),
                    &bat,
                    &mut out,
                );
                point_in_floor(&boundary.start, floor, &bat, &mut out);
                point_in_floor(&boundary.end, floor, &bat, &mut out);
                let length = segment_length(&boundary.start, &boundary.end);
                if length < MIN_SPAN || !length.is_finite() {
                    out.push(format!("{bat}: must be at least {MIN_SPAN}m long"));
                }
                span(&bat, "thickness", boundary.thickness, 0.01, 1.0, &mut out);
                if let Some(curve) = &boundary.curve {
                    point_in_floor(curve, floor, &bat, &mut out);
                }
                if boundary.kind == BoundaryKind::HalfWall {
                    span(
                        &bat,
                        "height",
                        boundary.height,
                        0.4,
                        floor.ceiling_height,
                        &mut out,
                    );
                }
                for opening in &boundary.openings {
                    let oat = format!("opening `{}` on {bat}", opening.id);
                    unique(
                        &mut local,
                        &format!("opening:{}", opening.id),
                        &oat,
                        &mut out,
                    );
                    span(
                        &oat,
                        "width",
                        opening.width,
                        MIN_SPAN,
                        length.max(MIN_SPAN),
                        &mut out,
                    );
                    span(&oat, "position", opening.at, 0.0, length, &mut out);
                    if opening.at + opening.width > length + 0.0001 {
                        out.push(format!("{oat}: extends past its boundary"));
                    }
                    if opening.height != 0.0 {
                        span(
                            &oat,
                            "height",
                            opening.height,
                            0.1,
                            floor.ceiling_height,
                            &mut out,
                        );
                    }
                    if opening.sill_height != 0.0 {
                        span(
                            &oat,
                            "sill height",
                            opening.sill_height,
                            0.0,
                            floor.ceiling_height,
                            &mut out,
                        );
                    }
                }
            }
            for connector in &floor.connectors {
                let cat = format!("connector `{}` on {at}", connector.id);
                unique(
                    &mut local,
                    &format!("connector:{}", connector.id),
                    &cat,
                    &mut out,
                );
                rect_in_floor(&connector.rect, floor, &cat, &mut out);
                if let Some(target) = &connector.to_floor
                    && target == &floor.id
                {
                    out.push(format!("{cat}: cannot connect a floor to itself"));
                }
            }
            for furniture in &floor.furniture {
                let fat = format!(
                    "furniture `{}` on {at}",
                    label(&furniture.id, &furniture.kind)
                );
                unique(
                    &mut local,
                    &format!("furniture:{}", furniture.id),
                    &fat,
                    &mut out,
                );
                point_in_floor(
                    &Point {
                        x: furniture.x,
                        y: furniture.y,
                    },
                    floor,
                    &fat,
                    &mut out,
                );
                span(&fat, "width", furniture.width, MIN_SPAN, 20.0, &mut out);
                span(&fat, "depth", furniture.depth, MIN_SPAN, 20.0, &mut out);
                span(
                    &fat,
                    "height",
                    furniture.height,
                    0.0,
                    floor.ceiling_height,
                    &mut out,
                );
                span(
                    &fat,
                    "heading",
                    furniture.heading_deg,
                    -3600.0,
                    3600.0,
                    &mut out,
                );
            }
            for column in &floor.columns {
                let cat = format!("column `{}` on {at}", column.id);
                unique(&mut local, &format!("column:{}", column.id), &cat, &mut out);
                point_in_floor(
                    &Point {
                        x: column.x,
                        y: column.y,
                    },
                    floor,
                    &cat,
                    &mut out,
                );
                span(&cat, "diameter", column.diameter, MIN_SPAN, 10.0, &mut out);
                span(
                    &cat,
                    "height",
                    column.height,
                    0.0,
                    floor.ceiling_height,
                    &mut out,
                );
            }
            for guide in &floor.guides {
                let gat = format!("guide `{}` on {at}", guide.id);
                unique(&mut local, &format!("guide:{}", guide.id), &gat, &mut out);
                let span_on = if guide.orientation == "horizontal" {
                    floor.depth
                } else {
                    floor.width
                };
                span(&gat, "position", guide.position, 0.0, span_on, &mut out);
            }
            for measurement in &floor.measurements {
                let mat = format!("measurement `{}` on {at}", measurement.id);
                unique(
                    &mut local,
                    &format!("measurement:{}", measurement.id),
                    &mat,
                    &mut out,
                );
                point_in_floor(&measurement.start, floor, &mat, &mut out);
                point_in_floor(&measurement.end, floor, &mat, &mut out);
            }
            for annotation in &floor.annotations {
                let aat = format!("annotation `{}` on {at}", annotation.id);
                unique(
                    &mut local,
                    &format!("annotation:{}", annotation.id),
                    &aat,
                    &mut out,
                );
                point_in_floor(&annotation.start, floor, &aat, &mut out);
                point_in_floor(&annotation.end, floor, &aat, &mut out);
            }
            for text in &floor.text_annotations {
                let tat = format!("text `{}` on {at}", text.id);
                unique(&mut local, &format!("text:{}", text.id), &tat, &mut out);
                point_in_floor(
                    &Point {
                        x: text.x,
                        y: text.y,
                    },
                    floor,
                    &tat,
                    &mut out,
                );
            }
            for item in &floor.entourage {
                let eat = format!("entourage `{}` on {at}", item.id);
                unique(
                    &mut local,
                    &format!("entourage:{}", item.id),
                    &eat,
                    &mut out,
                );
                point_in_floor(
                    &Point {
                        x: item.x,
                        y: item.y,
                    },
                    floor,
                    &eat,
                    &mut out,
                );
                span(&eat, "width", item.width, MIN_SPAN, 20.0, &mut out);
            }
            if let Some(background) = &floor.background {
                point_in_floor(
                    &background.position,
                    floor,
                    &format!("background on {at}"),
                    &mut out,
                );
                span(
                    &format!("background on {at}"),
                    "scale",
                    background.scale,
                    0.01,
                    1000.0,
                    &mut out,
                );
                span(
                    &format!("background on {at}"),
                    "opacity",
                    background.opacity,
                    0.0,
                    1.0,
                    &mut out,
                );
            }
        }
        for floor in &self.floors {
            for connector in &floor.connectors {
                if let Some(target) = &connector.to_floor
                    && self.floor(target).is_none()
                {
                    out.push(format!(
                        "connector `{}` names unknown floor `{target}`",
                        connector.id
                    ));
                }
                if let Some(target_connector) = &connector.to_connector {
                    let Some(target_floor) =
                        connector.to_floor.as_deref().and_then(|id| self.floor(id))
                    else {
                        out.push(format!(
                            "connector `{}` names landing `{target_connector}` without a target floor",
                            connector.id
                        ));
                        continue;
                    };
                    if !target_floor
                        .connectors
                        .iter()
                        .any(|candidate| candidate.id == *target_connector)
                    {
                        out.push(format!(
                            "connector `{}` names unknown landing `{target_connector}` on floor `{}`",
                            connector.id, target_floor.id
                        ));
                    }
                }
            }
        }
        for (binding, pose) in &self.placements {
            let at = format!("placement of binding {binding}");
            let Some(floor) = self.floor(&pose.floor_id) else {
                out.push(format!("{at}: names unknown floor `{}`", pose.floor_id));
                continue;
            };
            point_in_floor(
                &Point {
                    x: pose.x,
                    y: pose.y,
                },
                floor,
                &at,
                &mut out,
            );
            span(
                &at,
                "height",
                pose.height,
                0.0,
                floor.ceiling_height,
                &mut out,
            );
            span(&at, "heading", pose.heading_deg, -3600.0, 3600.0, &mut out);
            span(
                &at,
                "coverage range",
                pose.coverage.range,
                0.0,
                80.0,
                &mut out,
            );
            span(
                &at,
                "coverage angle",
                pose.coverage.beam_deg,
                1.0,
                360.0,
                &mut out,
            );
            let mut seen = BTreeSet::from([pose.floor_id.as_str()]);
            for extra_id in &pose.additional_floor_ids {
                if !seen.insert(extra_id.as_str()) {
                    out.push(format!("{at}: repeats floor `{extra_id}`"));
                    continue;
                }
                let Some(extra_floor) = self.floor(extra_id) else {
                    out.push(format!("{at}: names unknown additional floor `{extra_id}`"));
                    continue;
                };
                let Some(extra_pose) = self.pose_on_floor(pose, extra_id) else {
                    continue;
                };
                point_in_floor(
                    &Point {
                        x: extra_pose.x,
                        y: extra_pose.y,
                    },
                    extra_floor,
                    &format!("{at} on `{extra_id}`"),
                    &mut out,
                );
                span(
                    &format!("{at} on `{extra_id}`"),
                    "height",
                    pose.height,
                    0.0,
                    extra_floor.ceiling_height,
                    &mut out,
                );
            }
        }
        for (device, pose) in &self.microphones {
            let at = format!("microphone `{device}`");
            if device.trim().is_empty() {
                out.push("microphone id cannot be empty".into());
            }
            let Some(floor) = self.floor(&pose.floor_id) else {
                out.push(format!("{at}: names unknown floor `{}`", pose.floor_id));
                continue;
            };
            point_in_floor(
                &Point {
                    x: pose.x,
                    y: pose.y,
                },
                floor,
                &at,
                &mut out,
            );
            span(
                &at,
                "height",
                pose.height,
                0.0,
                floor.ceiling_height,
                &mut out,
            );
            span(
                &at,
                "USB reference heading",
                pose.usb_heading_deg,
                -3600.0,
                3600.0,
                &mut out,
            );
        }
        out
    }

    /// A compact, structured briefing for an LLM or a read-only floorplan. Values are already
    /// resolved to human names, so a caller does not need to join the project again.
    pub fn context(&self, project: &Project) -> Value {
        self.context_with_state(project, &BTreeMap::new())
    }

    /// A hierarchical spatial scene graph for the assistant. Geometry stays numeric and
    /// deterministic; names, containment, affordances and live state are already joined so a
    /// model never has to infer them from a screenshot or correlate several API responses.
    pub fn context_with_state(
        &self,
        project: &Project,
        states: &BTreeMap<BindingId, Args>,
    ) -> Value {
        json!({
            "schema": "juno.spatial_scene_graph.v1",
            "version": self.version,
            "house_orientation": {
                "plan_top_bearing_deg": self.north_bearing_deg,
                "plan_top_compass": compass_direction(self.north_bearing_deg),
                "positive_x_bearing_deg": normalized_bearing(self.north_bearing_deg + 90.0),
                "positive_x_compass": compass_direction(self.north_bearing_deg + 90.0),
                "positive_y_bearing_deg": normalized_bearing(self.north_bearing_deg + 180.0),
                "positive_y_compass": compass_direction(self.north_bearing_deg + 180.0),
                "note": "Bearings are clockwise from true north; plan +y points toward the bottom of the drawing."
            },
            "floors": self.floors.iter().map(|f| json!({
                "id": f.id, "name": f.name, "elevation_m": f.elevation,
                "origin_m": f.origin, "plan_rotation_deg": f.heading_deg,
                "spaces": f.spaces.iter().map(|s| json!({
                    "id": s.id, "name": s.name, "room": s.room_id.and_then(|id|
                        project.rooms.iter().find(|r| r.id == id).map(|r| r.title.clone())),
                    "polygon_m": s.points,
                    "contains_furniture": f.furniture.iter().filter(|item|
                        point_in_polygon(Point { x: item.x, y: item.y }, &s.points))
                        .map(|item| item.id.clone()).collect::<Vec<_>>(),
                    "contains_devices": self.placements.iter().filter(|(binding, pose)|
                        !project.is_group_binding(**binding)
                        && self.pose_on_floor(pose, &f.id)
                            .is_some_and(|local| point_in_polygon(Point { x: local.x, y: local.y }, &s.points)))
                        .map(|(id, _)| *id).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
                "open_boundaries": f.boundaries.iter().filter(|b| b.kind == BoundaryKind::Open)
                    .map(|b| b.id.clone()).collect::<Vec<_>>(),
                "boundaries": f.boundaries.iter().map(|b| json!({
                    "id": b.id, "kind": b.kind, "start_m": b.start, "end_m": b.end,
                    "height_m": if b.kind == BoundaryKind::HalfWall { b.height } else { f.ceiling_height },
                    "opening_ids": b.openings.iter().map(|opening| opening.id.clone()).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
                "openings": f.boundaries.iter().flat_map(|boundary| boundary.openings.iter()
                    .map(|opening| json!({
                        "id": opening.id, "boundary_id": boundary.id, "kind": opening.kind,
                        "width_m": opening.width, "style": opening.style,
                        "contact_binding": opening.contact_binding,
                        "contact": opening.contact_binding.and_then(|id| project.binding(id))
                            .map(|binding| binding.name.clone()),
                    }))).collect::<Vec<_>>(),
                "connects_to": f.connectors.iter().filter_map(|c| c.to_floor.clone())
                    .collect::<Vec<_>>(),
                // A scanned OpenPlan3D stair normally has a footprint but no explicit target
                // floor. `connects_to` alone therefore erased every imported stair from the
                // assistant's briefing even though the editor drew it correctly. Keep the full
                // connector here; an absent `to_floor` now means "target unknown", not "there is
                // no stair".
                "connectors": f.connectors.iter().map(|c| json!({
                    "id": c.id, "kind": c.kind,
                    "x": c.rect.x, "y": c.rect.y,
                    "width_m": c.rect.w, "depth_m": c.rect.h,
                    "to_floor": c.to_floor.as_ref().and_then(|id| self.floor(id))
                        .map(|floor| floor.name.clone()),
                    "to_floor_id": c.to_floor.clone(),
                    "to_connector_id": c.to_connector.clone(),
                    "heading_deg": c.heading_deg, "riser_count": c.riser_count,
                    "direction": c.direction, "style": c.style,
                })).collect::<Vec<_>>(),
                "furniture": f.furniture.iter().map(|item| json!({
                    "id": item.id, "kind": item.kind, "x": item.x, "y": item.y,
                    "width_m": item.width, "depth_m": item.depth,
                    "height_m": item.height, "heading_deg": item.heading_deg,
                    "space": space_at(f, Point { x: item.x, y: item.y }).map(|space| space.name.clone()),
                })).collect::<Vec<_>>(),
                "columns": f.columns.iter().map(|item| json!({
                    "id": item.id, "shape": item.shape, "x": item.x, "y": item.y,
                    "diameter_m": item.diameter, "height_m": item.height,
                })).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
            "placed_devices": self.placements.iter()
                .filter(|(id, _)| !project.is_group_binding(**id))
                .filter_map(|(id, pose)| project.binding(*id)
                .map(|b| {
                    let floor = self.floor(&pose.floor_id);
                    let level = light_level(states.get(id));
                    let current_pose = scaled_light_pose(pose, level);
                    json!({ "binding": id, "name": b.name, "kind": b.proxy_type,
                    "floor": pose.floor_id,
                    "floors": pose.floor_ids().cloned().collect::<Vec<_>>(),
                    "floor_appearances": pose.floor_ids().filter_map(|id| {
                        let floor = self.floor(id)?;
                        let local = self.pose_on_floor(pose, id)?;
                        Some(json!({ "floor": floor.id, "floor_name": floor.name,
                            "x": local.x, "y": local.y, "heading_deg": local.heading_deg,
                            "space": space_at(floor, Point { x: local.x, y: local.y })
                                .map(|space| space.name.clone()),
                        }))
                    }).collect::<Vec<_>>(),
                    "x": pose.x, "y": pose.y,
                    "space": floor.and_then(|f| space_at(f, Point { x: pose.x, y: pose.y }))
                        .map(|space| space.name.clone()),
                    "mount": pose.mount, "height_m": pose.height,
                    "heading_deg": pose.heading_deg, "coverage": pose.coverage,
                    "live_state": states.get(id),
                    "light_level_percent": is_light(&b.proxy_type).then_some(level),
                    "current_effective_range_m": is_light(&b.proxy_type)
                        .then_some(current_pose.coverage.range),
                    "currently_reaches": if is_light(&b.proxy_type) {
                        self.covered_spaces(&current_pose).into_iter().collect::<Vec<_>>()
                    } else { Vec::new() },
                    "configured_reaches": self.covered_spaces(pose).into_iter().collect::<Vec<_>>(),
                })}))
                .collect::<Vec<_>>(),
            "microphones": self.microphones.iter().filter_map(|(device, pose)| {
                let floor = self.floor(&pose.floor_id)?;
                let house_heading = normalized_bearing(pose.usb_heading_deg + floor.heading_deg);
                Some(json!({
                    "device": device,
                    "floor": pose.floor_id,
                    "floor_name": floor.name,
                    "x": pose.x,
                    "y": pose.y,
                    "height_m": pose.height,
                    "space": space_at(floor, Point { x: pose.x, y: pose.y })
                        .map(|space| space.name.clone()),
                    "usb_heading_deg": pose.usb_heading_deg,
                    "house_usb_heading_deg": house_heading,
                    "usb_bearing_deg": normalized_bearing(self.north_bearing_deg + 90.0 + house_heading),
                    "angle_reference": "XVF voice beam 0 degrees points from the array center toward the USB/notched edge",
                }))
            }).collect::<Vec<_>>(),
        })
    }

    /// A deterministic, no-change simulation of one automation against current state and the
    /// physical model. The trace is deliberately the same payload the editor, world animation,
    /// and assistant read: there is no UI-only guess about what a rule would do.
    pub fn preview_automation(
        &self,
        project: &Project,
        states: &BTreeMap<BindingId, Args>,
        doc: &Value,
        conditions_hold: Option<bool>,
    ) -> Value {
        if self.is_empty() {
            return json!({ "ok": true, "observed_spaces": [], "illuminated_spaces": [],
                "simulation": { "name": doc.get("name"), "condition_status": conditions_hold,
                    "steps": [], "affected_floors": [] },
                "findings": [{ "level": "info",
                    "message": "No physical world model has been drawn yet, so spatial impact cannot be assessed." }] });
        }
        let trigger_values: Vec<&Value> = doc
            .get("trigger")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .collect();
        let mut findings = Vec::new();
        let mut finding_messages = BTreeSet::new();
        let mut observed = BTreeSet::new();
        let mut lit = BTreeSet::new();
        let mut trace = Vec::new();
        let mut affected_floors = BTreeSet::new();
        let mut order = 0usize;
        for trigger in trigger_values {
            let Some(id) = trigger
                .get("binding")
                .and_then(Value::as_u64)
                .map(|id| id as u32)
            else {
                trace.push(json!({ "order": order, "phase": "trigger", "binding": null,
                    "summary": trigger_summary(trigger, None), "status": "hypothetical" }));
                order += 1;
                continue;
            };
            let Some(binding) = project.binding(id) else {
                continue;
            };
            let pose = self.placements.get(&id);
            let spaces = pose
                .filter(|_| is_sensor(&binding.proxy_type))
                .map(|pose| self.covered_spaces(pose))
                .unwrap_or_default();
            if is_sensor(&binding.proxy_type) {
                if pose.is_none() {
                    add_finding(
                        &mut findings,
                        &mut finding_messages,
                        "warning",
                        Some(id),
                        format!(
                            "{} is a trigger but has no world-model placement.",
                            binding_path(project, id)
                        ),
                    );
                } else if spaces.is_empty() {
                    add_finding(
                        &mut findings,
                        &mut finding_messages,
                        "warning",
                        Some(id),
                        format!(
                            "{} has no configured detection coverage.",
                            binding_path(project, id)
                        ),
                    );
                }
                observed.extend(spaces.iter().cloned());
            }
            let location = pose.and_then(|pose| self.pose_location(pose));
            if let Some(pose) = pose {
                affected_floors.extend(pose.floor_ids().cloned());
            }
            trace.push(json!({
                "order": order, "phase": "trigger", "binding": id, "name": binding.name,
                "kind": binding.proxy_type, "floor": location.as_ref().map(|at| &at.0),
                "floors": pose.map(|pose| pose.floor_ids().cloned().collect::<Vec<_>>()).unwrap_or_default(),
                "space": location.as_ref().and_then(|at| at.1.as_ref()),
                "room": binding_room_name(project, id), "target_kind": "device",
                "state": states.get(&id), "reaches": self.space_names(pose, &spaces),
                "summary": trigger_summary(trigger, Some(&binding_path(project, id))),
                "status": "hypothetical",
            }));
            order += 1;
        }

        if doc
            .get("condition")
            .and_then(Value::as_array)
            .is_some_and(|conditions| !conditions.is_empty())
        {
            trace.push(json!({ "order": order, "phase": "condition",
                "status": conditions_hold.map(|holds| if holds { "passed" } else { "blocked" })
                    .unwrap_or("unknown"),
                "summary": conditions_hold.map(|holds| if holds {
                    "Current house state passes every condition"
                } else { "Current house state blocks the automation" })
                    .unwrap_or("Conditions will be evaluated when the trigger occurs") }));
            order += 1;
        }

        let mut projected: BTreeMap<BindingId, f64> = project
            .bindings
            .iter()
            .filter(|binding| is_light(&binding.proxy_type))
            .map(|binding| (binding.id, light_level(states.get(&binding.id))))
            .collect();
        let action_status = if conditions_hold == Some(false) {
            "blocked"
        } else {
            "would_run"
        };
        for action in doc
            .get("action")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let command = action
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let args = action.get("args").cloned().unwrap_or_else(|| json!({}));
            let group_target = action
                .get("kind")
                .and_then(Value::as_str)
                .filter(|kind| *kind == "device")
                .and_then(|_| action.get("binding"))
                .and_then(Value::as_u64)
                .map(|binding| binding as BindingId)
                .filter(|binding| group_member_bindings(project, *binding).is_some());
            let effects = action_effects(project, action);
            if effects.is_empty() && group_target.is_none() {
                trace.push(json!({ "order": order, "phase": "action", "binding": null,
                    "command": command, "args": args.clone(), "summary": action_summary(project, action, None),
                    "status": action_status }));
                order += 1;
            }
            let mut member_effects = Vec::new();
            let mut group_floors = BTreeSet::new();
            let mut group_reaches = BTreeSet::new();
            for (id, effective_command, effective_args) in effects {
                let Some(binding) = project.binding(id) else {
                    continue;
                };
                let pose = self.placements.get(&id);
                let before = projected.get(&id).copied();
                let after = before
                    .map(|level| projected_light_level(&effective_command, &effective_args, level));
                if let Some(after) = after {
                    projected.insert(id, after);
                }
                let effective_pose = pose
                    .zip(after)
                    .map(|(pose, level)| scaled_light_pose(pose, level));
                let spaces = effective_pose
                    .as_ref()
                    .map(|pose| self.covered_spaces(pose))
                    .unwrap_or_default();
                if is_light(&binding.proxy_type) {
                    if pose.is_none() {
                        add_finding(
                            &mut findings,
                            &mut finding_messages,
                            "warning",
                            Some(id),
                            format!(
                                "{} is controlled but has no world-model placement.",
                                binding_path(project, id)
                            ),
                        );
                    } else if after.is_some_and(|level| level > 0.0) && spaces.is_empty() {
                        let level = after.unwrap_or_default();
                        let effective_range = effective_pose
                            .as_ref()
                            .map(|pose| pose.coverage.range)
                            .unwrap_or_default();
                        let message = if pose.is_some_and(|pose| pose.coverage.range <= 0.0) {
                            format!(
                                "{} has no configured light coverage.",
                                binding_path(project, id)
                            )
                        } else {
                            format!(
                                "{} at {:.0}% has {:.1} m modeled reach but does not reach a named room.",
                                binding_path(project, id),
                                level,
                                effective_range
                            )
                        };
                        add_finding(
                            &mut findings,
                            &mut finding_messages,
                            "warning",
                            Some(id),
                            message,
                        );
                    }
                    if after.is_some_and(|level| level > 0.0) {
                        lit.extend(spaces.iter().cloned());
                    }
                }
                let location = pose.and_then(|pose| self.pose_location(pose));
                if let Some(pose) = pose {
                    affected_floors.extend(pose.floor_ids().cloned());
                    group_floors.extend(pose.floor_ids().cloned());
                }
                let reaches = self.space_names(effective_pose.as_ref(), &spaces);
                group_reaches.extend(reaches.iter().cloned());
                let effect = json!({
                    "order": order, "phase": "action", "binding": id, "name": binding.name,
                    "kind": binding.proxy_type, "floor": location.as_ref().map(|at| &at.0),
                    "floors": pose.map(|pose| pose.floor_ids().cloned().collect::<Vec<_>>()).unwrap_or_default(),
                    "space": location.as_ref().and_then(|at| at.1.as_ref()), "room": binding_room_name(project, id),
                    "target_kind": "device",
                    "command": effective_command, "args": effective_args, "before": states.get(&id),
                    "level_before": before, "level_after": after,
                    "effective_range_m": effective_pose.as_ref().map(|pose| pose.coverage.range),
                    "reaches": reaches,
                    "summary": format!("{}: {}", binding_path(project, id), effective_command.replace('_', " ")),
                    "status": action_status,
                });
                if group_target.is_some() {
                    member_effects.push(effect);
                } else {
                    trace.push(effect);
                    order += 1;
                }
            }
            if let Some(group_id) = group_target
                && let Some(group) = project.binding(group_id)
            {
                let floors = group_floors.into_iter().collect::<Vec<_>>();
                let first_floor = floors.first().cloned();
                trace.push(json!({
                    "order": order, "phase": "action", "binding": group_id, "name": group.name,
                    "kind": group.proxy_type, "target_kind": "group",
                    "room": binding_room_name(project, group_id), "floor": first_floor, "floors": floors,
                    "command": command, "args": args, "effects": member_effects,
                    "reaches": group_reaches.into_iter().collect::<Vec<_>>(),
                    "summary": action_summary(project, action, Some(&binding_path(project, group_id))),
                    "status": action_status,
                }));
                order += 1;
            }
        }
        let missed: Vec<_> = observed.difference(&lit).cloned().collect();
        if !observed.is_empty() && !lit.is_empty() && !missed.is_empty() {
            let message =
                "The controlled lights do not cover every space the triggering sensor observes.";
            if finding_messages.insert(message.into()) {
                findings.push(json!({ "level": "warning", "spaces": missed, "message": message }));
            }
        }
        json!({
            "ok": true,
            "observed_spaces": observed.into_iter().collect::<Vec<_>>(),
            "illuminated_spaces": lit.into_iter().collect::<Vec<_>>(),
            "findings": findings,
            "simulation": {
                "name": doc.get("name").and_then(Value::as_str).unwrap_or("Automation preview"),
                "condition_status": conditions_hold,
                "steps": trace,
                "affected_floors": affected_floors.into_iter().collect::<Vec<_>>(),
            },
        })
    }

    fn pose_location(&self, pose: &DevicePose) -> Option<(String, Option<String>)> {
        let floor = self.floor(&pose.floor_id)?;
        Some((
            floor.id.clone(),
            space_at(
                floor,
                Point {
                    x: pose.x,
                    y: pose.y,
                },
            )
            .map(|space| space.name.clone()),
        ))
    }

    fn space_names(&self, pose: Option<&DevicePose>, ids: &BTreeSet<String>) -> Vec<String> {
        if pose.is_none() {
            return Vec::new();
        }
        ids.iter()
            .map(|id| {
                self.floors
                    .iter()
                    .flat_map(|floor| floor.spaces.iter())
                    .find(|space| space.id == *id)
                    .map(|space| space.name.clone())
                    .unwrap_or_else(|| id.clone())
            })
            .collect()
    }

    fn covered_spaces(&self, pose: &DevicePose) -> BTreeSet<String> {
        let mut covered = BTreeSet::new();
        for floor in pose.floor_ids().filter_map(|id| self.floor(id)) {
            let Some(local) = self.pose_on_floor(pose, &floor.id) else {
                continue;
            };
            // A non-zero lamp or sensor placed inside a named space necessarily reaches some of
            // that space. Requiring it to reach only the polygon centroid made a 15% hallway
            // light visibly illuminate the hall while Core claimed it covered nothing.
            if local.coverage.range > 0.0
                && let Some(space) = space_at(
                    floor,
                    Point {
                        x: local.x,
                        y: local.y,
                    },
                )
            {
                covered.insert(space.id.clone());
            }
            for space in &floor.spaces {
                if reaches_space(floor, &local, space) {
                    covered.insert(space.id.clone());
                }
            }
        }
        covered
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
    let floors = value
        .get("floors")
        .and_then(Value::as_array)
        .ok_or_else(|| "expected a world model or a capture with floors".to_string())?;
    let mut report = Vec::new();
    let mut out = WorldModel::default();
    out.north_bearing_deg = ["northBearingDeg", "north_bearing_deg", "northBearing"]
        .into_iter()
        .find_map(|key| number(&value, key))
        .filter(|bearing| bearing.is_finite())
        .map(normalized_bearing)
        .unwrap_or_default();
    out.entourage_defs = value
        .get("customEntourage")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            Some(EntourageDef {
                id: item.get("id")?.as_str()?.to_string(),
                name: item
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("Symbol")
                    .to_string(),
                data_url: item.get("dataUrl")?.as_str()?.to_string(),
                aspect: number(item, "aspect").unwrap_or(1.0),
            })
        })
        .collect();
    for (i, raw) in floors.iter().enumerate() {
        let Some(walls) = raw.get("walls").and_then(Value::as_array) else {
            continue;
        };
        let id = raw
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("floor")
            .to_string();
        let mut floor = Floor {
            id: if i == 0 { id } else { format!("{id}-{i}") },
            name: raw
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Floor")
                .to_string(),
            elevation: raw.get("level").and_then(Value::as_f64).unwrap_or(i as f64)
                * default_ceiling(),
            origin: Point::default(),
            heading_deg: number(raw, "rotation").unwrap_or(0.0),
            width: MIN_FLOOR,
            depth: MIN_FLOOR,
            ceiling_height: default_ceiling(),
            spaces: Vec::new(),
            boundaries: Vec::new(),
            connectors: Vec::new(),
            furniture: Vec::new(),
            columns: Vec::new(),
            guides: Vec::new(),
            measurements: Vec::new(),
            annotations: Vec::new(),
            text_annotations: Vec::new(),
            entourage: Vec::new(),
            background: None,
            groups: Vec::new(),
        };
        let mut min_x = f64::INFINITY;
        let mut min_y = f64::INFINITY;
        let mut max_x = f64::NEG_INFINITY;
        let mut max_y = f64::NEG_INFINITY;
        for (wi, wall) in walls.iter().enumerate() {
            let point = |name: &str| -> Option<Point> {
                Some(Point {
                    x: wall.get(name)?.get("x")?.as_f64()?,
                    y: wall.get(name)?.get("y")?.as_f64()?,
                })
            };
            let (Some(start), Some(end)) = (point("start"), point("end")) else {
                continue;
            };
            min_x = min_x.min(start.x).min(end.x);
            min_y = min_y.min(start.y).min(end.y);
            max_x = max_x.max(start.x).max(end.x);
            max_y = max_y.max(start.y).max(end.y);
            floor.boundaries.push(Boundary {
                id: source_id(wall, "wall", wi),
                start,
                end,
                kind: BoundaryKind::Wall,
                height: number(wall, "height").unwrap_or(0.0),
                thickness: number(wall, "thickness").unwrap_or(15.0),
                curve: capture_point(wall, "curvePoint"),
                color: text(wall, "color"),
                texture: text(wall, "texture"),
                interior_color: text(wall, "interiorColor"),
                interior_texture: text(wall, "interiorTexture"),
                exterior_color: text(wall, "exteriorColor"),
                exterior_texture: text(wall, "exteriorTexture"),
                openings: Vec::new(),
            });
        }
        // A capture's walls are not necessarily its full drawing extent: this plan's stair is
        // outside the living-room shell. Include objects and stairs in the canvas bounds so the
        // imported view preserves the complete captured floor rather than cropping useful
        // context off the edge.
        for item in raw
            .get("furniture")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(position) = capture_point(item, "position") else {
                continue;
            };
            let (width, depth) = capture_furniture_size(item);
            min_x = min_x.min(position.x - width / 2.0);
            max_x = max_x.max(position.x + width / 2.0);
            min_y = min_y.min(position.y - depth / 2.0);
            max_y = max_y.max(position.y + depth / 2.0);
        }
        for column in raw
            .get("columns")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(position) = capture_point(column, "position") else {
                continue;
            };
            let radius = number(column, "diameter").unwrap_or(30.0).abs() / 2.0;
            min_x = min_x.min(position.x - radius);
            max_x = max_x.max(position.x + radius);
            min_y = min_y.min(position.y - radius);
            max_y = max_y.max(position.y + radius);
        }
        for stair in raw
            .get("stairs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(position) = capture_point(stair, "position") else {
                continue;
            };
            let width = number(stair, "width").unwrap_or(100.0).abs();
            let depth = number(stair, "depth").unwrap_or(200.0).abs();
            // OpenPlan positions stairs by their center, then draws each stair type in local
            // coordinates. L stairs turn right after the landing and therefore extend beyond
            // their nominal width. Include that real, rotated footprint in the import bounds.
            let style = text(stair, "stairType").to_lowercase();
            let (left, right, top, bottom) = if style == "l-shaped" {
                (
                    -width / 2.0,
                    width / 2.0 + depth / 2.0,
                    -width / 2.0,
                    depth / 2.0,
                )
            } else {
                (-width / 2.0, width / 2.0, -depth / 2.0, depth / 2.0)
            };
            let angle = number(stair, "rotation").unwrap_or(0.0).to_radians();
            for (x, y) in [(left, top), (right, top), (right, bottom), (left, bottom)] {
                let rotated_x = position.x + x * angle.cos() - y * angle.sin();
                let rotated_y = position.y + x * angle.sin() + y * angle.cos();
                min_x = min_x.min(rotated_x);
                max_x = max_x.max(rotated_x);
                min_y = min_y.min(rotated_y);
                max_y = max_y.max(rotated_y);
            }
            // `Connector::rect` keeps OpenPlan's nominal width/depth before its own rotation.
            // Retain enough local canvas padding for that editable bounding box as well.
            min_x = min_x.min(position.x - width / 2.0);
            max_x = max_x.max(position.x + width / 2.0);
            min_y = min_y.min(position.y - depth / 2.0);
            max_y = max_y.max(position.y + depth / 2.0);
        }
        for item in raw
            .get("entourage")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(position) = capture_point(item, "position") else {
                continue;
            };
            let width = number(item, "width").unwrap_or(80.0).abs();
            min_x = min_x.min(position.x - width / 2.0);
            max_x = max_x.max(position.x + width / 2.0);
            min_y = min_y.min(position.y - width / 2.0);
            max_y = max_y.max(position.y + width / 2.0);
        }
        for kind in ["measurements", "annotations"] {
            for item in raw
                .get(kind)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                for (x, y) in [
                    (number(item, "x1"), number(item, "y1")),
                    (number(item, "x2"), number(item, "y2")),
                ] {
                    if let (Some(x), Some(y)) = (x, y) {
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                    }
                }
            }
        }
        for item in raw
            .get("textAnnotations")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(position) = capture_xy(item) {
                min_x = min_x.min(position.x);
                max_x = max_x.max(position.x);
                min_y = min_y.min(position.y);
                max_y = max_y.max(position.y);
            }
        }
        if let Some(position) = raw
            .get("backgroundImage")
            .and_then(|item| capture_point(item, "position"))
        {
            min_x = min_x.min(position.x);
            max_x = max_x.max(position.x);
            min_y = min_y.min(position.y);
            max_y = max_y.max(position.y);
        }
        // Captures may be centerd on zero and commonly use centimeters. Translate them into a
        // positive, meter-based canvas before storing, so the validator and every UI see one
        // coordinate system.
        let span = (max_x - min_x).max(max_y - min_y);
        let scale = if span > MAX_FLOOR { 100.0 } else { 1.0 };
        // OpenPlan captures carry the real wall heights but no floor-level ceiling field. Using
        // Juno's 2.6 m default anyway rejects a perfectly valid 2.71 m opening on a captured
        // 3.26 m wall. Prefer an explicit floor value when one exists; otherwise the tallest
        // usable wall is the only honest ceiling that preserves every captured opening. The
        // normal world-model bounds still apply, so a corrupt source height is ignored rather
        // than widening validation.
        let explicit_ceiling = ["ceilingHeight", "ceiling_height"]
            .into_iter()
            .find_map(|key| number(raw, key))
            .map(|height| height / scale);
        let wall_ceiling = walls
            .iter()
            .filter_map(|wall| number(wall, "height"))
            .map(|height| height / scale)
            .filter(|height| height.is_finite() && (MIN_CEILING..=MAX_CEILING).contains(height))
            .reduce(f64::max);
        if let Some(height) = explicit_ceiling
            .filter(|height| height.is_finite() && (MIN_CEILING..=MAX_CEILING).contains(height))
            .or(wall_ceiling)
        {
            floor.ceiling_height = height;
        }
        for boundary in &mut floor.boundaries {
            // Preserve the source coordinates exactly. A scanner's three-centimeter skew can
            // be a genuine angled wall, and an imported drawing must not silently redraw it.
            boundary.start.x = (boundary.start.x - min_x) / scale + 0.5;
            boundary.start.y = (boundary.start.y - min_y) / scale + 0.5;
            boundary.end.x = (boundary.end.x - min_x) / scale + 0.5;
            boundary.end.y = (boundary.end.y - min_y) / scale + 0.5;
            boundary.thickness = (boundary.thickness / scale).clamp(0.01, 1.0);
            boundary.height = (boundary.height / scale).clamp(0.0, floor.ceiling_height);
            if let Some(curve) = &mut boundary.curve {
                curve.x = (curve.x - min_x) / scale + 0.5;
                curve.y = (curve.y - min_y) / scale + 0.5;
            }
        }
        floor.width = ((max_x - min_x) / scale + 1.0).clamp(MIN_FLOOR, MAX_FLOOR);
        floor.depth = ((max_y - min_y) / scale + 1.0).clamp(MIN_FLOOR, MAX_FLOOR);
        for kind in ["doors", "windows"] {
            for (oi, opening) in raw
                .get(kind)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .enumerate()
            {
                let Some(wall_id) = opening.get("wallId").and_then(Value::as_str) else {
                    continue;
                };
                let Some(boundary) = floor
                    .boundaries
                    .iter_mut()
                    .find(|b| b.id.starts_with(wall_id))
                else {
                    continue;
                };
                let len = segment_length(&boundary.start, &boundary.end);
                // Capture applications store `position` at the *center* of a door/window.
                // World openings store their leading-edge offset because that is what makes
                // `at + width <= boundary length` directly checkable. Treating a centerd 311 cm
                // window as an edge offset was the source of the apparent overhangs on imports.
                let width = opening
                    .get("width")
                    .and_then(Value::as_f64)
                    .map(|width| width / scale)
                    .unwrap_or(if kind == "doors" { 0.9 } else { 1.2 })
                    .clamp(MIN_SPAN, len.max(MIN_SPAN));
                let center = opening
                    .get("position")
                    .and_then(Value::as_f64)
                    .unwrap_or(0.5)
                    .clamp(0.0, 1.0)
                    * len;
                let at = (center - width / 2.0).clamp(0.0, (len - width).max(0.0));
                boundary.openings.push(Opening {
                    id: source_id(opening, kind, oi),
                    kind: if kind == "doors" {
                        OpeningKind::Door
                    } else {
                        OpeningKind::Window
                    },
                    at,
                    width,
                    style: text(opening, "type"),
                    height: number(opening, "height").unwrap_or(0.0) / scale,
                    sill_height: number(opening, "sillHeight").unwrap_or(0.0) / scale,
                    swing: text(opening, "swingDirection"),
                    flip_side: opening
                        .get("flipSide")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                    contact_binding: None,
                });
            }
        }
        // A room in OpenPlan3D names the walls around it. Rebuilding the loop gives Juno a
        // real semantic space rather than leaving a perfectly named scanned room as geometry
        // only. A malformed loop remains visible as walls, and is reported rather than guessed.
        for room in raw
            .get("rooms")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let ids: Vec<String> = room
                .get("walls")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
            let Some(points) = polygon_from_walls(&floor.boundaries, &ids) else {
                if !ids.is_empty() {
                    report.push(format!(
                        "{}: could not close room `{}`; kept its walls without a named space",
                        floor.name,
                        room.get("name").and_then(Value::as_str).unwrap_or("room")
                    ));
                }
                continue;
            };
            let label_offset = capture_point(room, "labelOffset").map(|point| Point {
                x: point.x / scale,
                y: point.y / scale,
            });
            floor.spaces.push(Space {
                id: source_id(room, "room", floor.spaces.len()),
                name: room
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("Room")
                    .to_string(),
                room_id: None,
                points,
                color: text(room, "color"),
                floor_texture: text(room, "floorTexture"),
                category: text(room, "roomType"),
                label_offset,
            });
        }
        for (fi, item) in raw
            .get("furniture")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let Some(position) = capture_point(item, "position") else {
                continue;
            };
            let (width, depth) = capture_furniture_size(item);
            floor.furniture.push(Furniture {
                id: source_id(item, "furniture", fi),
                kind: item
                    .get("catalogId")
                    .or_else(|| item.get("kind"))
                    .and_then(Value::as_str)
                    .unwrap_or("furniture")
                    .to_string(),
                x: (position.x - min_x) / scale + 0.5,
                y: (position.y - min_y) / scale + 0.5,
                width: (width / scale).clamp(MIN_SPAN, 20.0),
                depth: (depth / scale).clamp(MIN_SPAN, 20.0),
                height: (number(item, "height").unwrap_or(0.0) / scale)
                    .clamp(0.0, floor.ceiling_height),
                heading_deg: number(item, "rotation").unwrap_or(0.0),
                color: text(item, "color"),
                material: text(item, "material"),
                locked: item.get("locked").and_then(Value::as_bool).unwrap_or(false),
            });
        }
        for (ci, column) in raw
            .get("columns")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let Some(position) = capture_point(column, "position") else {
                continue;
            };
            floor.columns.push(Column {
                id: source_id(column, "column", ci),
                x: (position.x - min_x) / scale + 0.5,
                y: (position.y - min_y) / scale + 0.5,
                shape: text(column, "shape"),
                diameter: (number(column, "diameter").unwrap_or(30.0).abs() / scale)
                    .clamp(MIN_SPAN, 10.0),
                height: (number(column, "height").unwrap_or(0.0).abs() / scale)
                    .clamp(0.0, floor.ceiling_height),
                heading_deg: number(column, "rotation").unwrap_or(0.0),
                color: text(column, "color"),
            });
        }
        for (si, stair) in raw
            .get("stairs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let Some(position) = capture_point(stair, "position") else {
                continue;
            };
            floor.connectors.push(Connector {
                id: source_id(stair, "stairs", si),
                kind: ConnectorKind::Stairs,
                rect: Rect {
                    w: (number(stair, "width").unwrap_or(100.0).abs() / scale).clamp(0.5, 20.0),
                    h: (number(stair, "depth").unwrap_or(200.0).abs() / scale).clamp(0.5, 20.0),
                    x: (position.x - min_x - number(stair, "width").unwrap_or(100.0).abs() / 2.0)
                        / scale
                        + 0.5,
                    y: (position.y - min_y - number(stair, "depth").unwrap_or(200.0).abs() / 2.0)
                        / scale
                        + 0.5,
                },
                to_floor: None,
                to_connector: None,
                heading_deg: number(stair, "rotation").unwrap_or(0.0),
                riser_count: number(stair, "riserCount").unwrap_or(0.0).max(0.0) as u32,
                direction: text(stair, "direction"),
                style: text(stair, "stairType"),
            });
        }
        floor.guides = raw
            .get("guides")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(gi, guide)| {
                let orientation = text(guide, "orientation");
                let raw_position = number(guide, "position").unwrap_or(0.0);
                Guide {
                    id: source_id(guide, "guide", gi),
                    position: if orientation == "horizontal" {
                        (raw_position - min_y) / scale + 0.5
                    } else {
                        (raw_position - min_x) / scale + 0.5
                    },
                    orientation,
                }
            })
            .collect();
        floor.measurements = raw
            .get("measurements")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(mi, item)| {
                capture_line(item, min_x, min_y, scale).map(|(start, end)| Measurement {
                    id: source_id(item, "measurement", mi),
                    start,
                    end,
                })
            })
            .collect();
        floor.annotations = raw
            .get("annotations")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(ai, item)| {
                capture_line(item, min_x, min_y, scale).map(|(start, end)| Annotation {
                    id: source_id(item, "annotation", ai),
                    start,
                    end,
                    label: text(item, "label"),
                    offset: number(item, "offset").unwrap_or(0.0) / scale,
                })
            })
            .collect();
        floor.text_annotations = raw
            .get("textAnnotations")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(ti, item)| {
                capture_xy(item).map(|position| TextAnnotation {
                    id: source_id(item, "text", ti),
                    x: (position.x - min_x) / scale + 0.5,
                    y: (position.y - min_y) / scale + 0.5,
                    text: text(item, "text"),
                    font_size: number(item, "fontSize").unwrap_or(12.0),
                    color: text(item, "color"),
                    heading_deg: number(item, "rotation").unwrap_or(0.0),
                })
            })
            .collect();
        floor.entourage = raw
            .get("entourage")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(ei, item)| {
                capture_point(item, "position").map(|position| Entourage {
                    id: source_id(item, "entourage", ei),
                    def_id: text(item, "defId"),
                    x: (position.x - min_x) / scale + 0.5,
                    y: (position.y - min_y) / scale + 0.5,
                    width: (number(item, "width").unwrap_or(80.0).abs() / scale)
                        .clamp(MIN_SPAN, 20.0),
                    heading_deg: number(item, "rotation").unwrap_or(0.0),
                    opacity: number(item, "opacity").unwrap_or(1.0),
                    locked: item.get("locked").and_then(Value::as_bool).unwrap_or(false),
                })
            })
            .collect();
        floor.background = raw.get("backgroundImage").and_then(|item| {
            capture_point(item, "position").map(|position| BackgroundImage {
                data_url: text(item, "dataUrl"),
                position: Point {
                    x: (position.x - min_x) / scale + 0.5,
                    y: (position.y - min_y) / scale + 0.5,
                },
                scale: number(item, "scale").unwrap_or(1.0),
                opacity: number(item, "opacity").unwrap_or(1.0),
                heading_deg: number(item, "rotation").unwrap_or(0.0),
                locked: item.get("locked").and_then(Value::as_bool).unwrap_or(false),
            })
        });
        floor.groups = raw
            .get("groups")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(gi, item)| ElementGroup {
                id: source_id(item, "group", gi),
                element_ids: item
                    .get("elementIds")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect(),
            })
            .collect();
        if !floor.boundaries.is_empty() {
            out.floors.push(floor);
        }
    }
    if out.floors.is_empty() {
        return Err("the capture has no usable walls".into());
    }
    // OpenPlan3D stair objects are floor-local and do not name their other landing.  When two
    // adjacent imported floors each have exactly one substantial staircase, the pairing is
    // unambiguous; small two-step runs remain ordinary local steps.  Anything less certain is
    // left for the editor instead of silently joining the wrong stairwells.
    for lower_index in 0..out.floors.len().saturating_sub(1) {
        let (lower_half, upper_half) = out.floors.split_at_mut(lower_index + 1);
        let lower = &mut lower_half[lower_index];
        let upper = &mut upper_half[0];
        let lower_stairs: Vec<usize> = lower
            .connectors
            .iter()
            .enumerate()
            .filter(|(_, connector)| {
                connector.kind == ConnectorKind::Stairs && connector.riser_count > 2
            })
            .map(|(index, _)| index)
            .collect();
        let upper_stairs: Vec<usize> = upper
            .connectors
            .iter()
            .enumerate()
            .filter(|(_, connector)| {
                connector.kind == ConnectorKind::Stairs && connector.riser_count > 2
            })
            .map(|(index, _)| index)
            .collect();
        if let ([lower_stair], [upper_stair]) = (lower_stairs.as_slice(), upper_stairs.as_slice()) {
            let lower_id = lower.connectors[*lower_stair].id.clone();
            let upper_id = upper.connectors[*upper_stair].id.clone();
            lower.connectors[*lower_stair].to_floor = Some(upper.id.clone());
            lower.connectors[*lower_stair].to_connector = Some(upper_id.clone());
            upper.connectors[*upper_stair].to_floor = Some(lower.id.clone());
            upper.connectors[*upper_stair].to_connector = Some(lower_id.clone());
            let lower_rect = lower.connectors[*lower_stair].rect;
            let upper_rect = upper.connectors[*upper_stair].rect;
            let rotate = |point: Point, degrees: f64| {
                let angle = degrees.to_radians();
                Point {
                    x: point.x * angle.cos() - point.y * angle.sin(),
                    y: point.x * angle.sin() + point.y * angle.cos(),
                }
            };
            let lower_center = rotate(
                Point {
                    x: lower_rect.x + lower_rect.w / 2.0,
                    y: lower_rect.y + lower_rect.h / 2.0,
                },
                lower.heading_deg,
            );
            let upper_center = rotate(
                Point {
                    x: upper_rect.x + upper_rect.w / 2.0,
                    y: upper_rect.y + upper_rect.h / 2.0,
                },
                upper.heading_deg,
            );
            upper.origin = Point {
                x: lower.origin.x + lower_center.x - upper_center.x,
                y: lower.origin.y + lower_center.y - upper_center.y,
            };
            report.push(format!(
                "Linked and aligned {} stair `{lower_id}` to {} stair `{upper_id}`.",
                lower.name, upper.name
            ));
        }
    }
    let furniture = out
        .floors
        .iter()
        .map(|floor| floor.furniture.len())
        .sum::<usize>();
    let stairs = out
        .floors
        .iter()
        .map(|floor| floor.connectors.len())
        .sum::<usize>();
    let spaces = out
        .floors
        .iter()
        .map(|floor| floor.spaces.len())
        .sum::<usize>();
    let columns = out
        .floors
        .iter()
        .map(|floor| floor.columns.len())
        .sum::<usize>();
    report.push(format!("Imported {spaces} named spaces, walls and openings, {furniture} furnishings, {columns} columns, and {stairs} stair footprints."));
    Ok((out, report))
}

fn number(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(Value::as_f64)
}
fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// OpenPlan3D ids are also the handles its element groups use. Keep them verbatim whenever the
/// source supplied one; the counter is only for an incomplete hand-written capture.
fn source_id(value: &Value, fallback: &str, index: usize) -> String {
    value
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| format!("{fallback}-{index}"))
}

fn capture_point(value: &Value, key: &str) -> Option<Point> {
    Some(Point {
        x: value.get(key)?.get("x")?.as_f64()?,
        y: value.get(key)?.get("y")?.as_f64()?,
    })
}

fn capture_xy(value: &Value) -> Option<Point> {
    Some(Point {
        x: number(value, "x")?,
        y: number(value, "y")?,
    })
}

fn capture_line(value: &Value, min_x: f64, min_y: f64, scale: f64) -> Option<(Point, Point)> {
    Some((
        Point {
            x: (number(value, "x1")? - min_x) / scale + 0.5,
            y: (number(value, "y1")? - min_y) / scale + 0.5,
        },
        Point {
            x: (number(value, "x2")? - min_x) / scale + 0.5,
            y: (number(value, "y2")? - min_y) / scale + 0.5,
        },
    ))
}

/// OpenPlan3D stores a room as the ids of the wall segments around it. Reconstruct the loop
/// without relying on source ordering: both the hand editor and RoomPlan import can emit the
/// same walls in different orders.
fn polygon_from_walls(boundaries: &[Boundary], ids: &[String]) -> Option<Vec<Point>> {
    if ids.len() < 3 {
        return None;
    }
    let mut remaining: Vec<&Boundary> = ids
        .iter()
        .filter_map(|id| {
            boundaries
                .iter()
                .find(|boundary| boundary.id == *id || boundary.id.starts_with(&format!("{id}-")))
        })
        .collect();
    if remaining.len() != ids.len() {
        return None;
    }
    let first = remaining.remove(0);
    let mut points = vec![first.start, first.end];
    while !remaining.is_empty() {
        let end = *points.last()?;
        let next = remaining.iter().enumerate().find_map(|(index, boundary)| {
            if same_point(&boundary.start, &end) {
                Some((index, boundary.end))
            } else if same_point(&boundary.end, &end) {
                Some((index, boundary.start))
            } else {
                None
            }
        })?;
        remaining.remove(next.0);
        points.push(next.1);
    }
    if !same_point(points.last()?, &points[0]) {
        return None;
    }
    points.pop();
    (points.len() >= 3).then_some(points)
}

fn same_point(a: &Point, b: &Point) -> bool {
    // Scanned drawings commonly put the two ends of an otherwise continuous wall a few
    // decimeters apart. This comparison is used only while closing one room's explicit wall
    // list, so a 30 cm tolerance reconnects that capture noise without joining unrelated
    // walls from elsewhere on the plan.
    (a.x - b.x).abs() < 0.30 && (a.y - b.y).abs() < 0.30
}

/// Open3D furniture expresses its base dimensions in capture units and can scale each drawing
/// axis independently. A few catalog items omit their dimensions, so use a conservative
/// real-world footprint rather than dropping them from the plan.
fn capture_furniture_size(value: &Value) -> (f64, f64) {
    let kind = value
        .get("catalogId")
        .or_else(|| value.get("kind"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let fallback = match kind {
        "bookshelf" => (90.0, 30.0),
        "chair" => (55.0, 55.0),
        "sofa" => (220.0, 100.0),
        "dining_table" => (150.0, 85.0),
        "fridge" => (90.0, 90.0),
        _ => (80.0, 60.0),
    };
    let sx = value
        .get("scale")
        .and_then(|scale| number(scale, "x"))
        .unwrap_or(1.0)
        .abs();
    let sy = value
        .get("scale")
        .and_then(|scale| number(scale, "y"))
        .unwrap_or(1.0)
        .abs();
    (
        number(value, "width").unwrap_or(fallback.0).abs() * sx,
        number(value, "depth").unwrap_or(fallback.1).abs() * sy,
    )
}

fn action_effects(project: &Project, action: &Value) -> Vec<(BindingId, String, Value)> {
    let original_command = action
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let original_args = action.get("args").cloned().unwrap_or_else(|| json!({}));
    match action.get("kind").and_then(Value::as_str) {
        Some("device") => action
            .get("binding")
            .and_then(Value::as_u64)
            .map(|id| binding_effects(project, id as u32, original_command, &original_args))
            .unwrap_or_default(),
        Some("room") => {
            let Some(room) = action.get("room").and_then(Value::as_u64) else {
                return Vec::new();
            };
            if original_command == "activate_scene" {
                let name = action
                    .get("args")
                    .and_then(|args| args.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                return project
                    .scenes
                    .iter()
                    .find(|scene| {
                        scene.title.eq_ignore_ascii_case(name)
                            || scene.key.eq_ignore_ascii_case(name)
                    })
                    .map(|scene| {
                        scene
                            .steps
                            .iter()
                            .flat_map(|step| {
                                let args =
                                    serde_json::to_value(&step.args).unwrap_or_else(|_| json!({}));
                                binding_effects(project, step.binding, &step.command, &args)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
            }
            if !matches!(
                original_command,
                "all_lights_on" | "all_lights_off" | "dim_up" | "dim_down"
            ) {
                return Vec::new();
            }
            let mut effects: Vec<_> = project
                .rooms
                .iter()
                .find(|candidate| candidate.id == room as u32)
                .map(|room| {
                    room.bindings
                        .iter()
                        .copied()
                        .filter(|id| {
                            project
                                .binding(*id)
                                .is_some_and(|binding| is_light(&binding.proxy_type))
                        })
                        .flat_map(|id| {
                            binding_effects(project, id, original_command, &original_args)
                        })
                        .collect()
                })
                .unwrap_or_default();
            // A room can contain both a group and its members. Runtime reaches each physical
            // light once; the preview must not double-apply a relative dim command.
            let mut seen = BTreeSet::new();
            effects.retain(|(binding, _, _)| seen.insert(*binding));
            effects
        }
        _ => Vec::new(),
    }
}

fn binding_effects(
    project: &Project,
    binding: BindingId,
    command: &str,
    args: &Value,
) -> Vec<(BindingId, String, Value)> {
    group_member_bindings(project, binding)
        .unwrap_or_else(|| vec![binding])
        .into_iter()
        .map(|member| (member, command.to_string(), args.clone()))
        .collect()
}

/// The physical bindings represented by a logical group binding. `None` means an ordinary
/// device; `Some([])` is a real group with no members and must not fall back to pretending the
/// group itself is a fixture.
fn group_member_bindings(project: &Project, group_binding: BindingId) -> Option<Vec<BindingId>> {
    let binding = project.binding(group_binding)?;
    let group = project.device(binding.device)?;
    if !project.is_group_binding(group_binding) {
        return None;
    }
    Some(
        project
            .devices
            .iter()
            .filter(|device| device.group == Some(group.id))
            .flat_map(|device| project.bindings_of(device.id))
            .filter(|member| member.proxy_type == binding.proxy_type)
            .map(|member| member.id)
            .collect(),
    )
}

fn projected_light_level(command: &str, args: &Value, before: f64) -> f64 {
    let number = |name: &str| args.get(name).and_then(Value::as_f64);
    match command {
        "off" | "all_lights_off" => 0.0,
        "on" => {
            if before > 0.0 {
                before
            } else {
                100.0
            }
        }
        "all_lights_on" => number("level").unwrap_or(100.0).clamp(0.0, 100.0),
        "set_level" => number("level").unwrap_or(before).clamp(0.0, 100.0),
        "dim_up" => (before + number("step").unwrap_or(20.0)).clamp(1.0, 100.0),
        "dim_down" => (before - number("step").unwrap_or(20.0)).clamp(1.0, 100.0),
        "toggle" => {
            if before > 0.0 {
                0.0
            } else {
                100.0
            }
        }
        _ => before,
    }
}

fn trigger_summary(trigger: &Value, name: Option<&str>) -> String {
    let source = name.unwrap_or("Schedule");
    match trigger
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "state" => format!(
            "{source} reports {} = {}",
            trigger
                .get("key")
                .and_then(Value::as_str)
                .unwrap_or("state"),
            trigger
                .get("to")
                .map(Value::to_string)
                .unwrap_or_else(|| "a new value".into())
        ),
        "state_for" => format!(
            "{source} holds {} for {} seconds",
            trigger
                .get("key")
                .and_then(Value::as_str)
                .unwrap_or("state"),
            trigger
                .get("for_seconds")
                .and_then(Value::as_u64)
                .unwrap_or(0)
        ),
        "event" => format!(
            "{source} emits {}",
            trigger
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("an event")
        ),
        "time" => format!(
            "Clock reaches {}",
            trigger
                .get("at")
                .and_then(Value::as_str)
                .unwrap_or("the scheduled time")
        ),
        "sun" => format!(
            "{} occurs",
            trigger
                .get("event")
                .and_then(Value::as_str)
                .unwrap_or("solar event")
        ),
        _ => format!("{source} triggers the automation"),
    }
}

fn action_summary(project: &Project, action: &Value, target: Option<&str>) -> String {
    let command = action
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or("act")
        .replace('_', " ");
    if let Some(target) = target {
        return format!("{target}: {command}");
    }
    let room = action
        .get("room")
        .and_then(Value::as_u64)
        .and_then(|id| project.rooms.iter().find(|room| room.id == id as u32))
        .map(|room| room.title.as_str());
    format!("{}: {command}", room.unwrap_or("House"))
}

fn binding_room_name(project: &Project, binding: BindingId) -> Option<&str> {
    project
        .room_of(binding)
        .and_then(|room| project.room(room))
        .map(|room| room.title.as_str())
}

fn binding_path(project: &Project, binding: BindingId) -> String {
    let id = binding;
    let Some(binding) = project.binding(id) else {
        return format!("Binding {binding}");
    };
    match binding_room_name(project, id) {
        Some(room) if !room.eq_ignore_ascii_case(&binding.name) => {
            format!("{room} › {}", binding.name)
        }
        _ => binding.name.clone(),
    }
}

fn add_finding(
    findings: &mut Vec<Value>,
    seen: &mut BTreeSet<String>,
    level: &str,
    binding: Option<BindingId>,
    message: String,
) {
    if seen.insert(message.clone()) {
        findings.push(json!({ "level": level, "binding": binding, "message": message }));
    }
}

fn is_light(kind: &str) -> bool {
    kind == "light" || kind.contains("light")
}
fn is_sensor(kind: &str) -> bool {
    kind == "sensor"
        || kind.contains("sensor")
        || kind.contains("occupancy")
        || kind.contains("motion")
        || kind.contains("contact")
}
fn light_level(state: Option<&Args>) -> f64 {
    let Some(state) = state else {
        return 0.0;
    };
    if state.get("on").and_then(Value::as_bool) == Some(false) {
        return 0.0;
    }
    let level = ["level", "brightness"]
        .into_iter()
        .filter_map(|key| state.get(key).and_then(Value::as_f64))
        .filter(|value| *value > 0.0)
        .fold(0.0, f64::max)
        .clamp(0.0, 100.0);
    if level > 0.0 {
        level
    } else if state.get("on").and_then(Value::as_bool) == Some(true) {
        100.0
    } else {
        0.0
    }
}
fn scaled_light_pose(pose: &DevicePose, level: f64) -> DevicePose {
    let mut scaled = pose.clone();
    // Illuminance follows inverse-square falloff. At the same useful-light threshold, radius
    // therefore scales with the square root of output rather than linearly with the dimmer.
    scaled.coverage.range *= (level.clamp(0.0, 100.0) / 100.0).sqrt();
    scaled
}
fn point_in_polygon(point: Point, polygon: &[Point]) -> bool {
    if polygon.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut previous = polygon.len() - 1;
    for current in 0..polygon.len() {
        let a = polygon[current];
        let b = polygon[previous];
        let crosses = (a.y > point.y) != (b.y > point.y)
            && point.x < (b.x - a.x) * (point.y - a.y) / (b.y - a.y) + a.x;
        if crosses {
            inside = !inside;
        }
        previous = current;
    }
    inside
}
fn space_at(floor: &Floor, point: Point) -> Option<&Space> {
    floor
        .spaces
        .iter()
        .find(|space| point_in_polygon(point, &space.points))
}
fn label<'a>(id: &'a str, name: &'a str) -> &'a str {
    if name.is_empty() { id } else { name }
}
fn normalized_bearing(value: f64) -> f64 {
    value.rem_euclid(360.0)
}
fn compass_direction(bearing: f64) -> &'static str {
    const POINTS: [&str; 8] = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
    let index = ((normalized_bearing(bearing) + 22.5) / 45.0).floor() as usize % POINTS.len();
    POINTS[index]
}
fn finite(at: &str, name: &str, value: f64, out: &mut Vec<String>) {
    if !value.is_finite() {
        out.push(format!("{at}: {name} is not a number"));
    }
}
fn span(at: &str, name: &str, value: f64, min: f64, max: f64, out: &mut Vec<String>) {
    if !value.is_finite() || value < min || value > max {
        out.push(format!("{at}: {name} is outside {min}–{max}m"));
    }
}
fn unique(seen: &mut BTreeSet<String>, id: &str, at: &str, out: &mut Vec<String>) {
    if !seen.insert(id.into()) {
        out.push(format!("{at}: duplicate id"));
    }
}
fn point_in_floor(point: &Point, floor: &Floor, at: &str, out: &mut Vec<String>) {
    if !point.x.is_finite()
        || !point.y.is_finite()
        || point.x < 0.0
        || point.y < 0.0
        || point.x > floor.width
        || point.y > floor.depth
    {
        out.push(format!("{at}: point is outside its floor"));
    }
}
fn rect_in_floor(rect: &Rect, floor: &Floor, at: &str, out: &mut Vec<String>) {
    span(at, "width", rect.w, MIN_SPAN, floor.width, out);
    span(at, "height", rect.h, MIN_SPAN, floor.depth, out);
    point_in_floor(
        &Point {
            x: rect.x,
            y: rect.y,
        },
        floor,
        at,
        out,
    );
    point_in_floor(
        &Point {
            x: rect.x + rect.w,
            y: rect.y + rect.h,
        },
        floor,
        at,
        out,
    );
}
fn polygon_area(points: &[Point]) -> f64 {
    points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .take(points.len())
        .map(|(a, b)| a.x * b.y - b.x * a.y)
        .sum::<f64>()
        / 2.0
}
fn segment_length(a: &Point, b: &Point) -> f64 {
    ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt()
}
fn centroid(points: &[Point]) -> Option<Point> {
    if points.is_empty() {
        return None;
    }
    let (x, y) = points
        .iter()
        .fold((0.0, 0.0), |(x, y), p| (x + p.x, y + p.y));
    Some(Point {
        x: x / points.len() as f64,
        y: y / points.len() as f64,
    })
}
fn covers(pose: &DevicePose, target: Point) -> bool {
    if pose.coverage.range <= 0.0 {
        return false;
    }
    let dx = target.x - pose.x;
    let dy = target.y - pose.y;
    if (dx * dx + dy * dy).sqrt() > pose.coverage.range {
        return false;
    }
    if pose.coverage.kind == CoverageKind::Omni {
        return true;
    }
    let angle = dy.atan2(dx).to_degrees();
    let delta = ((angle - pose.heading_deg + 540.0) % 360.0 - 180.0).abs();
    delta <= pose.coverage.beam_deg / 2.0
}

/// Whether a coverage footprint reaches any useful part of a named polygon. The centroid is a
/// useful representative point for whole-room coverage, but not the definition of intersection:
/// a wall fixture on the edge of a large foyer can visibly light that foyer without reaching its
/// center at a low dimmer level.
fn reaches_space(floor: &Floor, pose: &DevicePose, space: &Space) -> bool {
    let Some(middle) = centroid(&space.points) else {
        return false;
    };
    let source = Point {
        x: pose.x,
        y: pose.y,
    };
    let mut candidates = vec![middle];
    for (a, b) in space
        .points
        .iter()
        .zip(space.points.iter().cycle().skip(1))
        .take(space.points.len())
    {
        let dx = b.x - a.x;
        let dy = b.y - a.y;
        let length_sq = dx * dx + dy * dy;
        if length_sq <= f64::EPSILON {
            continue;
        }
        let along = (((source.x - a.x) * dx + (source.y - a.y) * dy) / length_sq).clamp(0.0, 1.0);
        let edge = Point {
            x: a.x + along * dx,
            y: a.y + along * dy,
        };
        // Move a hair inside the room. Testing the boundary itself cannot distinguish touching
        // the room from entering it, and imported wall lights commonly sit exactly on that line.
        candidates.push(Point {
            x: edge.x * 0.99 + middle.x * 0.01,
            y: edge.y * 0.99 + middle.y * 0.01,
        });
    }
    candidates
        .into_iter()
        .any(|target| covers(pose, target) && !blocked(floor, source, target, pose.height))
}
fn point_between_floors(point: Point, from: &Floor, to: &Floor) -> Point {
    let from_angle = from.heading_deg.to_radians();
    let world = Point {
        x: from.origin.x + from_angle.cos() * point.x - from_angle.sin() * point.y,
        y: from.origin.y + from_angle.sin() * point.x + from_angle.cos() * point.y,
    };
    let dx = world.x - to.origin.x;
    let dy = world.y - to.origin.y;
    let to_angle = to.heading_deg.to_radians();
    Point {
        x: to_angle.cos() * dx + to_angle.sin() * dy,
        y: -to_angle.sin() * dx + to_angle.cos() * dy,
    }
}

fn blocked(floor: &Floor, from: Point, to: Point, ray_height: f64) -> bool {
    floor
        .boundaries
        .iter()
        .filter(|b| b.kind != BoundaryKind::Open)
        .any(|b| {
            let wall_height = if b.kind == BoundaryKind::HalfWall {
                b.height
            } else {
                floor.ceiling_height
            };
            let Some((_, along)) = segment_intersection(from, to, b.start, b.end) else {
                return false;
            };
            if ray_height > wall_height {
                return false;
            }
            // An archway is a real opening only over its own span. Doors and windows remain
            // opaque in this static model because their live open/closed state is not geometry.
            let meters = along * segment_length(&b.start, &b.end);
            !b.openings.iter().any(|opening| {
                opening.kind == OpeningKind::Archway
                    && meters >= opening.at
                    && meters <= opening.at + opening.width
            })
        })
}
/// Fractions along `a..b` and `c..d` where two finite segments cross. Endpoints are excluded:
/// a lamp mounted directly on a wall must still be able to illuminate the side it faces.
fn segment_intersection(a: Point, b: Point, c: Point, d: Point) -> Option<(f64, f64)> {
    let r = Point {
        x: b.x - a.x,
        y: b.y - a.y,
    };
    let s = Point {
        x: d.x - c.x,
        y: d.y - c.y,
    };
    let cross = |left: Point, right: Point| left.x * right.y - left.y * right.x;
    let denominator = cross(r, s);
    if denominator.abs() < 0.0000001 {
        return None;
    }
    let offset = Point {
        x: c.x - a.x,
        y: c.y - a.y,
    };
    let along_ab = cross(offset, s) / denominator;
    let along_cd = cross(offset, r) / denominator;
    (along_ab > 0.000001 && along_ab < 0.999999 && along_cd > 0.000001 && along_cd < 0.999999)
        .then_some((along_ab, along_cd))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_world_is_valid() {
        assert!(WorldModel::default().check().is_empty());
    }

    #[test]
    fn house_orientation_is_backward_compatible_and_explicit_in_ai_context() {
        let old: WorldModel = serde_json::from_value(json!({ "version": 1 })).unwrap();
        assert_eq!(old.north_bearing_deg, 0.0, "old plans default to north-up");

        let world = WorldModel {
            north_bearing_deg: 90.0,
            ..Default::default()
        };
        assert!(world.check().is_empty(), "{:?}", world.check());
        let context = world.context(&Project::default());
        assert_eq!(context["house_orientation"]["plan_top_compass"], "E");
        assert_eq!(context["house_orientation"]["positive_x_compass"], "S");
        assert_eq!(context["house_orientation"]["positive_y_compass"], "W");
        assert_eq!(
            serde_json::to_value(world).unwrap()["north_bearing_deg"],
            90.0
        );
    }

    #[test]
    fn door_contact_attachment_is_optional_and_round_trips() {
        let old: Opening = serde_json::from_value(json!({
            "id": "front", "kind": "door", "at": 1.0, "width": 0.9,
            "height": 2.1, "sill_height": 0.0, "flip_side": false,
        }))
        .unwrap();
        assert_eq!(old.contact_binding, None);

        let attached: Opening = serde_json::from_value(json!({
            "id": "front", "kind": "door", "at": 1.0, "width": 0.9,
            "height": 2.1, "sill_height": 0.0, "flip_side": false,
            "contact_binding": 42,
        }))
        .unwrap();
        assert_eq!(attached.contact_binding, Some(42));
        assert_eq!(
            serde_json::to_value(attached).unwrap()["contact_binding"],
            42
        );
    }

    #[test]
    fn angled_walls_from_an_external_editor_are_valid() {
        let world = WorldModel {
            floors: vec![Floor {
                id: "g".into(),
                name: "Ground".into(),
                elevation: 0.,
                origin: Point::default(),
                heading_deg: 0.,
                width: 10.,
                depth: 10.,
                ceiling_height: 2.6,
                spaces: vec![],
                boundaries: vec![Boundary {
                    id: "w".into(),
                    start: Point { x: 0., y: 0. },
                    end: Point { x: 1., y: 1. },
                    kind: BoundaryKind::Wall,
                    height: 0.,
                    thickness: 0.15,
                    curve: None,
                    color: String::new(),
                    texture: String::new(),
                    interior_color: String::new(),
                    interior_texture: String::new(),
                    exterior_color: String::new(),
                    exterior_texture: String::new(),
                    openings: vec![],
                }],
                connectors: vec![],
                furniture: vec![],
                columns: vec![],
                guides: vec![],
                measurements: vec![],
                annotations: vec![],
                text_annotations: vec![],
                entourage: vec![],
                background: None,
                groups: vec![],
            }],
            ..Default::default()
        };
        assert!(world.check().is_empty(), "{:?}", world.check());
    }

    #[test]
    fn cone_does_not_reach_behind_it() {
        let pose = DevicePose {
            floor_id: "g".into(),
            additional_floor_ids: Vec::new(),
            x: 0.,
            y: 0.,
            mount: MountKind::Wall,
            height: 2.,
            heading_deg: 0.,
            coverage: Coverage {
                kind: CoverageKind::Cone,
                range: 5.,
                beam_deg: 90.,
            },
        };
        assert!(covers(&pose, Point { x: 3., y: 0. }));
        assert!(!covers(&pose, Point { x: -3., y: 0. }));
    }

    #[test]
    fn simulation_projects_dimmers_and_inverse_square_light_reach() {
        assert_eq!(projected_light_level("dim_down", &json!({}), 70.0), 50.0);
        assert_eq!(projected_light_level("dim_up", &json!({}), 95.0), 100.0);
        assert_eq!(
            projected_light_level("set_level", &json!({ "level": 25 }), 80.0),
            25.0
        );
        let pose = DevicePose {
            floor_id: "g".into(),
            additional_floor_ids: Vec::new(),
            x: 2.0,
            y: 2.0,
            mount: MountKind::Ceiling,
            height: 2.4,
            heading_deg: 0.0,
            coverage: Coverage {
                kind: CoverageKind::Omni,
                range: 6.0,
                beam_deg: 360.0,
            },
        };
        assert!((scaled_light_pose(&pose, 25.0).coverage.range - 3.0).abs() < 0.0001);
    }

    #[test]
    fn a_light_group_uses_member_placements_and_stays_one_named_action() {
        use crate::driver::manifest::Manifest;

        let mut project = Project::default();
        let group_manifest = Manifest::parse(crate::group::MANIFEST).unwrap();
        let light_manifest = Manifest::parse(
            r#"
[driver]
id = "test.preview_light"
name = "Preview light"
version = "1.0.0"
runtime = "native"

[[proxy]]
id = 1
type = "light"
capabilities = { dimmer = true }
"#,
        )
        .unwrap();
        let group_device = project.install(&group_manifest, Some("Stairwell"));
        let group_binding = project.binding_of(group_device, 1).unwrap();
        let mut members = Vec::new();
        for name in ["Foyer 1", "Foyer 2", "Foyer 3"] {
            let device = project.install(&light_manifest, Some(name));
            project
                .devices
                .iter_mut()
                .find(|candidate| candidate.id == device)
                .unwrap()
                .group = Some(group_device);
            members.push(project.binding_of(device, 1).unwrap());
        }
        let room = project.add_room("foyer", "Foyer");
        project.assign(room, group_binding);
        for member in &members {
            project.assign(room, *member);
        }

        let floor: Floor = serde_json::from_value(json!({
            "id": "ground", "name": "Ground", "elevation": 0.0,
            "width": 5.0, "depth": 5.0,
            "spaces": [{
                "id": "foyer-space", "name": "Foyer", "room_id": room,
                "points": [{"x":0.0,"y":0.0},{"x":5.0,"y":0.0},
                    {"x":5.0,"y":5.0},{"x":0.0,"y":5.0}]
            }]
        }))
        .unwrap();
        let mut world = WorldModel {
            floors: vec![floor],
            ..Default::default()
        };
        let positions = [
            Point { x: 0.5, y: 0.5 },
            Point { x: 5.0, y: 1.0 },
            Point { x: 5.0, y: 4.0 },
        ];
        for (member, position) in members.iter().zip(positions) {
            world.placements.insert(
                *member,
                DevicePose {
                    floor_id: "ground".into(),
                    additional_floor_ids: Vec::new(),
                    x: position.x,
                    y: position.y,
                    mount: MountKind::Ceiling,
                    height: 2.4,
                    heading_deg: 0.0,
                    // At 15% this cannot reach the room centroid, but it still illuminates the
                    // named room it physically sits inside.
                    coverage: Coverage {
                        kind: CoverageKind::Omni,
                        range: 1.0,
                        beam_deg: 360.0,
                    },
                },
            );
        }
        let states = members
            .iter()
            .map(|member| (*member, Args::new()))
            .collect();
        let preview = world.preview_automation(
            &project,
            &states,
            &json!({
                "name": "Path lights", "trigger": [{"kind":"time","at":"22:30"}],
                "condition": [],
                "action": [{"kind":"device","binding":group_binding,
                    "command":"set_level","args":{"level":15}}]
            }),
            None,
        );

        assert_eq!(preview["findings"], json!([]), "{preview}");
        assert_eq!(preview["illuminated_spaces"], json!(["foyer-space"]));
        let action = &preview["simulation"]["steps"][1];
        assert_eq!(action["binding"], group_binding);
        assert_eq!(action["target_kind"], "group");
        assert_eq!(action["room"], "Foyer");
        assert_eq!(action["summary"], "Foyer › Stairwell: set level");
        assert_eq!(action["effects"].as_array().unwrap().len(), 3);
        assert!(world.placements.get(&group_binding).is_none());

        // Even a stale/imported group pose must not turn into a second fixture in the AI's
        // physical briefing. The three members above are the complete physical representation.
        world
            .placements
            .insert(group_binding, world.placements[&members[0]].clone());
        let context = world.context_with_state(&project, &states);
        assert!(
            context["placed_devices"]
                .as_array()
                .unwrap()
                .iter()
                .all(|placed| placed["binding"] != group_binding),
            "logical groups are never physical AI context: {context}"
        );
    }

    #[test]
    fn one_device_pose_is_aligned_across_rotated_floors() {
        let floor = |id: &str, origin: Point, heading_deg: f64| -> Floor {
            serde_json::from_value(json!({
                "id": id, "name": id, "elevation": 0.0, "origin": origin,
                "heading_deg": heading_deg, "width": 12.0, "depth": 12.0,
            }))
            .unwrap()
        };
        let world = WorldModel {
            floors: vec![
                floor("ground", Point::default(), 0.0),
                floor("upper", Point { x: 8.5, y: 1.66 }, 90.0),
            ],
            ..Default::default()
        };
        let pose = DevicePose {
            floor_id: "upper".into(),
            additional_floor_ids: vec!["ground".into()],
            x: 1.75,
            y: 2.5,
            mount: MountKind::Wall,
            height: 2.2,
            heading_deg: 0.0,
            coverage: Coverage::default(),
        };
        let ground = world.pose_on_floor(&pose, "ground").unwrap();
        assert!((ground.x - 6.0).abs() < 0.0001);
        assert!((ground.y - 3.41).abs() < 0.0001);
        assert!((ground.heading_deg - 90.0).abs() < 0.0001);
    }

    #[test]
    fn scene_graph_containment_uses_room_polygons() {
        let room = vec![
            Point { x: 1.0, y: 1.0 },
            Point { x: 4.0, y: 1.0 },
            Point { x: 4.0, y: 3.0 },
            Point { x: 1.0, y: 3.0 },
        ];
        assert!(point_in_polygon(Point { x: 2.0, y: 2.0 }, &room));
        assert!(!point_in_polygon(Point { x: 5.0, y: 2.0 }, &room));
    }

    #[test]
    fn a_wall_clips_a_ray_except_through_its_archway() {
        let floor = Floor {
            id: "g".into(),
            name: "Ground".into(),
            elevation: 0.,
            origin: Point::default(),
            heading_deg: 0.,
            width: 10.,
            depth: 10.,
            ceiling_height: 2.6,
            spaces: vec![],
            boundaries: vec![Boundary {
                id: "divider".into(),
                start: Point { x: 5., y: 0. },
                end: Point { x: 5., y: 10. },
                kind: BoundaryKind::Wall,
                height: 2.6,
                thickness: 0.15,
                curve: None,
                color: String::new(),
                texture: String::new(),
                interior_color: String::new(),
                interior_texture: String::new(),
                exterior_color: String::new(),
                exterior_texture: String::new(),
                openings: vec![Opening {
                    id: "arch".into(),
                    kind: OpeningKind::Archway,
                    at: 4.,
                    width: 2.,
                    style: String::new(),
                    height: 2.2,
                    sill_height: 0.,
                    swing: String::new(),
                    flip_side: false,
                    contact_binding: None,
                }],
            }],
            connectors: vec![],
            furniture: vec![],
            columns: vec![],
            guides: vec![],
            measurements: vec![],
            annotations: vec![],
            text_annotations: vec![],
            entourage: vec![],
            background: None,
            groups: vec![],
        };
        assert!(blocked(
            &floor,
            Point { x: 2., y: 2. },
            Point { x: 8., y: 2. },
            2.4
        ));
        assert!(!blocked(
            &floor,
            Point { x: 2., y: 5. },
            Point { x: 8., y: 5. },
            2.4
        ));
    }

    #[test]
    fn centerd_capture_openings_and_small_scan_skew_import_cleanly() {
        // The common scanner shape: centimeters, opening centers expressed as fractions, and a
        // wall whose two x values differ by three centimeters. All three are present in
        // scanner exports and none should turn a usable capture into a rejected world model.
        let capture = serde_json::json!({
            "floors": [{
                "id": "ground", "name": "Ground Floor",
                "walls": [
                    { "id": "top", "start": {"x": -129.0, "y": -449.0}, "end": {"x": 287.0, "y": -449.0}, "height": 326.0 },
                    { "id": "side", "start": {"x": 653.0, "y": -349.0}, "end": {"x": 650.0, "y": 120.0}, "height": 280.0 }
                ],
                "doors": [{ "id": "door", "wallId": "top", "position": 0.7597, "width": 98.0, "height": 271.0 }],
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
        assert!((world.floors[0].ceiling_height - 3.26).abs() < 0.0001);
        let top = &world.floors[0].boundaries[0];
        assert!(
            (top.openings
                .iter()
                .find(|opening| opening.id == "door")
                .unwrap()
                .height
                - 2.71)
                .abs()
                < 0.0001,
            "a captured opening taller than Juno's default remains valid under its captured wall"
        );
        assert!(
            top.openings
                .iter()
                .all(|o| o.at >= 0.0 && o.at + o.width <= 4.17)
        );
        let side = &world.floors[0].boundaries[1];
        assert!(
            (side.start.x - side.end.x).abs() > 0.02,
            "source wall geometry is preserved"
        );
        assert_eq!(
            world.floors[0].furniture.len(),
            2,
            "captured furniture remains editable context"
        );
        assert_eq!(
            world.floors[0].connectors.len(),
            1,
            "an external stair footprint is retained"
        );
        assert!(
            world.floors[0].width > 9.0,
            "the canvas grows to include the stair, not just walls"
        );
    }

    #[test]
    fn openplan3d_import_keeps_every_editable_object_class() {
        let capture = serde_json::json!({
            "customEntourage": [{ "id": "tree", "name": "Tree", "dataUrl": "data:image/png;base64,AA==", "aspect": 1.4 }],
            "floors": [{
                "id": "ground", "name": "Ground", "level": 0,
                "walls": [
                    { "id": "north", "start": { "x": 0.0, "y": 0.0 }, "end": { "x": 500.0, "y": 0.0 }, "thickness": 20.0, "height": 260.0, "color": "#111" },
                    { "id": "east", "start": { "x": 500.0, "y": 0.0 }, "end": { "x": 500.0, "y": 400.0 }, "thickness": 20.0, "height": 260.0 },
                    { "id": "south", "start": { "x": 500.0, "y": 400.0 }, "end": { "x": 0.0, "y": 400.0 }, "thickness": 20.0, "height": 260.0 },
                    { "id": "west", "start": { "x": 0.0, "y": 400.0 }, "end": { "x": 0.0, "y": 0.0 }, "thickness": 20.0, "height": 260.0, "curvePoint": { "x": -10.0, "y": 200.0 } }
                ],
                "rooms": [{ "id": "living", "name": "Living room", "walls": ["north", "east", "south", "west"], "floorTexture": "oak", "color": "#aabbcc", "roomType": "indoor", "labelOffset": { "x": 10.0, "y": 20.0 } }],
                "doors": [{ "id": "door", "wallId": "north", "position": 0.5, "width": 90.0, "height": 210.0, "type": "sliding", "swingDirection": "right", "flipSide": true }],
                "windows": [{ "id": "window", "wallId": "east", "position": 0.5, "width": 120.0, "height": 110.0, "sillHeight": 90.0, "type": "casement" }],
                "furniture": [{ "id": "sofa", "catalogId": "sofa", "position": { "x": 250.0, "y": 200.0 }, "rotation": 90.0, "scale": { "x": 1.0, "y": 1.0 }, "width": 200.0, "depth": 90.0, "height": 80.0, "color": "#fff", "material": "linen", "locked": true }],
                "stairs": [{ "id": "stairs", "position": { "x": 30.0, "y": 40.0 }, "rotation": 90.0, "width": 100.0, "depth": 250.0, "riserCount": 14, "direction": "up", "stairType": "l-shaped" }],
                "columns": [{ "id": "column", "position": { "x": 450.0, "y": 350.0 }, "shape": "round", "diameter": 30.0, "height": 260.0, "rotation": 0.0, "color": "#888" }],
                "guides": [{ "id": "guide", "orientation": "horizontal", "position": 100.0 }],
                "measurements": [{ "id": "measure", "x1": 0.0, "y1": 20.0, "x2": 500.0, "y2": 20.0 }],
                "annotations": [{ "id": "note", "x1": 0.0, "y1": 40.0, "x2": 500.0, "y2": 40.0, "label": "5 m", "offset": 20.0 }],
                "textAnnotations": [{ "id": "text", "x": 250.0, "y": 100.0, "text": "North", "fontSize": 18.0, "color": "#fff", "rotation": 0.0 }],
                "entourage": [{ "id": "tree-1", "defId": "tree", "position": { "x": 450.0, "y": 50.0 }, "width": 50.0, "rotation": 30.0, "opacity": 0.8, "locked": true }],
                "backgroundImage": { "dataUrl": "data:image/png;base64,AA==", "position": { "x": 250.0, "y": 200.0 }, "scale": 1.0, "opacity": 0.4, "rotation": 0.0, "locked": true },
                "groups": [{ "id": "group", "elementIds": ["sofa", "column"] }]
            }]
        });
        let (world, _) = import_value(capture).expect("OpenPlan3D imports");
        assert!(world.check().is_empty(), "{:?}", world.check());
        let floor = &world.floors[0];
        assert_eq!(floor.spaces[0].name, "Living room");
        assert_eq!(floor.spaces[0].floor_texture, "oak");
        assert_eq!(floor.boundaries[0].thickness, 0.2);
        assert!(floor.boundaries.iter().any(|wall| wall.curve.is_some()));
        assert_eq!(floor.boundaries[0].openings[0].style, "sliding");
        assert_eq!(
            floor.furniture[0].id, "sofa",
            "group references stay usable"
        );
        assert_eq!(floor.furniture[0].material, "linen");
        assert_eq!(floor.connectors[0].style, "l-shaped");
        let context = world.context(&Project::default());
        let stair = &context["floors"][0]["connectors"][0];
        assert_eq!(stair["kind"], "stairs");
        assert_eq!(stair["style"], "l-shaped");
        assert_eq!(stair["riser_count"], 14);
        assert!(
            stair["to_floor"].is_null(),
            "an unknown target stays honest"
        );
        assert_eq!(floor.columns.len(), 1);
        assert_eq!(floor.guides.len(), 1);
        assert_eq!(floor.measurements.len(), 1);
        assert_eq!(floor.annotations.len(), 1);
        assert_eq!(floor.text_annotations.len(), 1);
        assert_eq!(floor.entourage.len(), 1);
        assert!(floor.background.is_some());
        assert_eq!(floor.groups[0].element_ids.len(), 2);
        assert_eq!(floor.groups[0].element_ids[0], floor.furniture[0].id);
        assert_eq!(world.entourage_defs[0].name, "Tree");
    }

    #[test]
    fn adjacent_imported_floors_pair_their_only_full_staircases() {
        let floor = |id: &str, level: u32, stairs: Value| {
            json!({
                "id": id,
                "name": id,
                "level": level,
                "walls": [
                    { "id": format!("{id}-north"), "start": {"x": 0.0, "y": 0.0}, "end": {"x": 500.0, "y": 0.0} },
                    { "id": format!("{id}-east"), "start": {"x": 500.0, "y": 0.0}, "end": {"x": 500.0, "y": 500.0} }
                ],
                "stairs": stairs,
            })
        };
        let (world, report) = import_value(json!({ "floors": [
            floor("ground", 0, json!([
                { "id":"main-up", "position":{"x":100.0,"y":100.0}, "width":100.0, "depth":250.0, "riserCount":14 },
                { "id":"porch-step", "position":{"x":350.0,"y":100.0}, "width":100.0, "depth":50.0, "riserCount":2 }
            ])),
            floor("upper", 1, json!([
                { "id":"main-down", "position":{"x":100.0,"y":100.0}, "width":100.0, "depth":250.0, "riserCount":14 }
            ]))
        ]})).expect("capture imports");
        let lower = &world.floors[0].connectors[0];
        let upper = &world.floors[1].connectors[0];
        assert_eq!(lower.to_floor.as_deref(), Some(world.floors[1].id.as_str()));
        assert_eq!(lower.to_connector.as_deref(), Some(upper.id.as_str()));
        assert_eq!(upper.to_floor.as_deref(), Some(world.floors[0].id.as_str()));
        assert_eq!(upper.to_connector.as_deref(), Some(lower.id.as_str()));
        assert!(report.iter().any(|line| line.starts_with("Linked ")));
        assert!(world.check().is_empty(), "{:?}", world.check());
    }
}
