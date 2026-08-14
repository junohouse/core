import type { Binding, DevicePose, MicrophonePose, WorldBoundary, WorldConnector, WorldFloor, WorldPoint } from "../api";

/** One physical device can affect vertically connected floors without becoming two bindings. */
export function poseAppearsOnFloor(pose: DevicePose, floorId: string): boolean {
  return pose.floor_id === floorId || (pose.additional_floor_ids ?? []).includes(floorId);
}

/** Convert a point between floor-local coordinate systems through the shared house frame. */
export function pointBetweenFloors(point: WorldPoint, from: WorldFloor, to: WorldFloor): WorldPoint {
  const fromAngle = from.heading_deg * Math.PI / 180;
  const world = {
    x: from.origin.x + Math.cos(fromAngle) * point.x - Math.sin(fromAngle) * point.y,
    y: from.origin.y + Math.sin(fromAngle) * point.x + Math.cos(fromAngle) * point.y,
  };
  const dx = world.x - to.origin.x; const dy = world.y - to.origin.y;
  const toAngle = to.heading_deg * Math.PI / 180;
  return {
    x: Math.cos(toAngle) * dx + Math.sin(toAngle) * dy,
    y: -Math.sin(toAngle) * dx + Math.cos(toAngle) * dy,
  };
}

/** The same physical pose expressed in the coordinate system of another floor. */
export function poseOnFloor(pose: DevicePose, floors: WorldFloor[], floorId: string): DevicePose | undefined {
  if (!poseAppearsOnFloor(pose, floorId)) return undefined;
  if (pose.floor_id === floorId) return pose;
  const primary = floors.find((floor) => floor.id === pose.floor_id);
  const target = floors.find((floor) => floor.id === floorId);
  if (!primary || !target) return undefined;
  return { ...pose, floor_id: floorId, ...pointBetweenFloors(pose, primary, target),
    heading_deg: pose.heading_deg + primary.heading_deg - target.heading_deg };
}

export type CoverageHandle = "range" | "edge";
/** OpenPlan3D's indoor furniture catalogue. The colours are its catalogue defaults; imported
 * items can still override them with their saved `color` value. */
export const OPENPLAN_FURNITURE = {
  sofa: { name: "Sofa", color: "#a78bfa" }, loveseat: { name: "Loveseat", color: "#8b5cf6" },
  chair: { name: "Armchair", color: "#c084fc" }, coffee_table: { name: "Coffee Table", color: "#92400e" },
  tv_stand: { name: "TV Stand", color: "#475569" }, bookshelf: { name: "Bookshelf", color: "#92400e" },
  side_table: { name: "Side Table", color: "#a16207" }, bed_queen: { name: "Queen Bed", color: "#60a5fa" },
  bed_twin: { name: "Twin Bed", color: "#93c5fd" }, nightstand: { name: "Nightstand", color: "#a16207" },
  dresser: { name: "Dresser", color: "#92400e" }, wardrobe: { name: "Wardrobe", color: "#a16207" },
  stove: { name: "Stove", color: "#f87171" }, fridge: { name: "Fridge", color: "#d1d5db" },
  sink_k: { name: "Sink", color: "#94a3b8" }, counter: { name: "Counter", color: "#78716c" },
  dishwasher: { name: "Dishwasher", color: "#cbd5e1" }, oven: { name: "Oven", color: "#78716c" },
  toilet: { name: "Toilet", color: "#e5e7eb" }, bathtub: { name: "Bathtub", color: "#93c5fd" },
  shower: { name: "Shower", color: "#bae6fd" }, sink_b: { name: "Sink", color: "#cbd5e1" },
  washer_dryer: { name: "Washer/Dryer", color: "#e2e8f0" }, desk: { name: "Desk", color: "#34d399" },
  office_chair: { name: "Office Chair", color: "#6b7280" }, dining_table: { name: "Dining Table", color: "#f59e0b" },
  dining_chair: { name: "Dining Chair", color: "#d97706" }, fireplace: { name: "Fireplace", color: "#92400e" },
  television: { name: "Television", color: "#1e293b" }, storage: { name: "Storage Cabinet", color: "#78716c" },
  table: { name: "Table", color: "#a16207" }, rug: { name: "Rug", color: "#c2956b" },
  round_rug: { name: "Round Rug", color: "#b87d5e" }, runner_rug: { name: "Runner Rug", color: "#a0694e" },
  potted_plant: { name: "Potted Plant", color: "#4ade80" }, floor_plant: { name: "Floor Plant", color: "#22c55e" },
  hanging_plant: { name: "Hanging Plant", color: "#86efac" }, curtain: { name: "Curtain", color: "#e2c9a6" },
  sheer_curtain: { name: "Sheer Curtain", color: "#f5f0e8" }, wall_art: { name: "Wall Art", color: "#f59e0b" },
  mirror: { name: "Mirror", color: "#94a3b8" }, clock: { name: "Clock", color: "#1e293b" },
  ceiling_light: { name: "Ceiling Light", color: "#fef08a" }, chandelier: { name: "Chandelier", color: "#fcd34d" },
  recessed_light: { name: "Recessed Light", color: "#fef9c3" }, floor_lamp: { name: "Floor Lamp", color: "#e5e7eb" },
  table_lamp: { name: "Table Lamp", color: "#fde68a" }, wall_sconce: { name: "Wall Sconce", color: "#fef3c7" },
  pendant_light: { name: "Pendant Light", color: "#fbbf24" }, bench_outdoor: { name: "Park Bench", color: "#78716c" },
} as const;

export type FurnitureArtKind = keyof typeof OPENPLAN_FURNITURE;

const clamp = (value: number, minimum: number, maximum: number) =>
  Math.max(minimum, Math.min(maximum, value));

const angle = (from: WorldPoint, to: WorldPoint) =>
  Math.atan2(to.y - from.y, to.x - from.x) * 180 / Math.PI;

const angleDistance = (a: number, b: number) => {
  const difference = ((a - b + 540) % 360) - 180;
  return Math.abs(difference);
};

/** Resolve exact OpenPlan3D catalog ids first, then useful names for hand-added objects. */
export function furnitureArtKind(value: string): FurnitureArtKind | null {
  const id = value.toLocaleLowerCase().trim().replaceAll(/[\s-]+/g, "_");
  if (Object.prototype.hasOwnProperty.call(OPENPLAN_FURNITURE, id)) return id as FurnitureArtKind;
  const name = id.replaceAll("_", " ");
  if (/\b(loveseat)\b/.test(name)) return "loveseat";
  if (/\b(sofa|couch|settee|sectional)\b/.test(name)) return "sofa";
  if (/\b(office chair)\b/.test(name)) return "office_chair";
  if (/\b(dining chair)\b/.test(name)) return "dining_chair";
  if (/\b(chair|armchair|stool|seat)\b/.test(name)) return "chair";
  if (/\b(coffee table)\b/.test(name)) return "coffee_table";
  if (/\b(dining table)\b/.test(name)) return "dining_table";
  if (/\b(desk)\b/.test(name)) return "desk";
  if (/\b(table)\b/.test(name)) return "table";
  if (/\b(oven)\b/.test(name)) return "oven";
  if (/\b(stove|range|cooktop)\b/.test(name)) return "stove";
  if (/\b(washer|washing machine|laundry|dryer|tumble dryer)\b/.test(name)) return "washer_dryer";
  if (/\b(bathtub|bath tub|tub|bath)\b/.test(name)) return "bathtub";
  if (/\b(toilet|commode|wc)\b/.test(name)) return "toilet";
  if (/\b(sink|basin|vanity)\b/.test(name)) return "sink_b";
  if (/\b(twin bed)\b/.test(name)) return "bed_twin";
  if (/\b(bed|mattress)\b/.test(name)) return "bed_queen";
  if (/\b(fridge|refrigerator|freezer)\b/.test(name)) return "fridge";
  if (/\b(bookcase|bookshelf)\b/.test(name)) return "bookshelf";
  if (/\b(nightstand|bedside table)\b/.test(name)) return "nightstand";
  if (/\b(storage|cabinet)\b/.test(name)) return "storage";
  if (/\b(fireplace|hearth)\b/.test(name)) return "fireplace";
  return null;
}

export function furnitureColor(value: string, override = ""): string {
  const kind = furnitureArtKind(value);
  return override || (kind ? OPENPLAN_FURNITURE[kind].color : "#78716c");
}

export function furnitureName(value: string): string {
  const id = value.toLocaleLowerCase().trim().replaceAll(/[\s-]+/g, "_");
  return Object.prototype.hasOwnProperty.call(OPENPLAN_FURNITURE, id)
    ? OPENPLAN_FURNITURE[id as FurnitureArtKind].name
    : value.replaceAll("_", " ").replace(/\b\w/g, (letter) => letter.toUpperCase());
}

/** Move one visible room corner while keeping a room somebody drew as a rectangle rectangular.
 *
 * Imported spaces may be arbitrary polygons, so those move one vertex. The room tool, however,
 * creates an axis-aligned rectangle; dragging its corner is a resize gesture, which also moves
 * the matching coordinates of the two adjacent corners and leaves the opposite corner fixed.
 * Crossing the opposite corner is clamped to one grid cell rather than turning the room inside
 * out. Invalid arbitrary polygons keep their last valid outline.
 */
export function dragSpaceCorner(
  points: WorldPoint[],
  index: number,
  point: WorldPoint,
  minimum = .25,
): WorldPoint[] {
  if (index < 0 || index >= points.length || points.length < 3) return points;
  if (axisAlignedRectangle(points)) {
    const opposite = points[(index + 2) % 4];
    const original = points[index];
    const at = {
      x: original.x < opposite.x
        ? Math.min(point.x, opposite.x - minimum)
        : Math.max(point.x, opposite.x + minimum),
      y: original.y < opposite.y
        ? Math.min(point.y, opposite.y - minimum)
        : Math.max(point.y, opposite.y + minimum),
    };
    return points.map((candidate, candidateIndex) => {
      if (candidateIndex === index) return at;
      if (candidateIndex === (index + 2) % 4) return candidate;
      return {
        x: nearly(candidate.x, original.x) ? at.x : candidate.x,
        y: nearly(candidate.y, original.y) ? at.y : candidate.y,
      };
    });
  }

  const candidate = points.map((current, candidateIndex) =>
    candidateIndex === index ? point : current);
  return validPolygon(candidate, minimum / 2) ? candidate : points;
}

const nearly = (a: number, b: number) => Math.abs(a - b) < .000001;

const axisAlignedRectangle = (points: WorldPoint[]) => points.length === 4
  && points.every((point, index) => {
    const next = points[(index + 1) % 4];
    return nearly(point.x, next.x) !== nearly(point.y, next.y);
  });

function validPolygon(points: WorldPoint[], minimumEdge: number): boolean {
  const area = Math.abs(points.reduce((sum, point, index) => {
    const next = points[(index + 1) % points.length];
    return sum + point.x * next.y - next.x * point.y;
  }, 0)) / 2;
  if (area < minimumEdge * minimumEdge) return false;
  for (let index = 0; index < points.length; index += 1) {
    const next = (index + 1) % points.length;
    if (Math.hypot(points[index].x - points[next].x, points[index].y - points[next].y) < minimumEdge) {
      return false;
    }
    for (let other = index + 1; other < points.length; other += 1) {
      const otherNext = (other + 1) % points.length;
      if (other === index || other === next || otherNext === index) continue;
      if (properlyIntersects(points[index], points[next], points[other], points[otherNext])) {
        return false;
      }
    }
  }
  return true;
}

function properlyIntersects(a: WorldPoint, b: WorldPoint, c: WorldPoint, d: WorldPoint): boolean {
  const side = (p: WorldPoint, q: WorldPoint, r: WorldPoint) =>
    (q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x);
  const abC = side(a, b, c); const abD = side(a, b, d);
  const cdA = side(c, d, a); const cdB = side(c, d, b);
  return abC * abD < -.0000001 && cdA * cdB < -.0000001;
}

/** Turn a drag on the coverage boundary into the exact pose Core persists.
 *
 * The centre handle points a cone and sets its reach. Either edge handle changes both the
 * cone's reach and its symmetric beam width. Omni-directional devices only have reach.
 */
export function dragCoverage(pose: DevicePose, point: WorldPoint, handle: CoverageHandle): DevicePose {
  const origin = { x: pose.x, y: pose.y };
  const distance = clamp(Math.hypot(point.x - pose.x, point.y - pose.y), 0, 80);
  const heading = angle(origin, point);
  if (pose.coverage.kind === "omni") {
    return { ...pose, coverage: { ...pose.coverage, range: distance } };
  }
  if (handle === "range") {
    return {
      ...pose,
      heading_deg: distance > 0.001 ? heading : pose.heading_deg,
      coverage: { ...pose.coverage, range: distance },
    };
  }
  return {
    ...pose,
    coverage: {
      ...pose.coverage,
      range: distance,
      beam_deg: clamp(angleDistance(heading, pose.heading_deg) * 2, 1, 360),
    },
  };
}

const radians = (degrees: number) => degrees * Math.PI / 180;

export type SpatialDeviceKind = "light" | "sensor" | "other";

export function spatialDeviceKind(binding?: Pick<Binding, "kind">): SpatialDeviceKind {
  const kind = binding?.kind.toLocaleLowerCase() ?? "";
  if (kind.includes("light")) return "light";
  if (kind.includes("sensor") || kind.includes("occupancy") || kind.includes("motion")
    || kind.includes("contact")) return "sensor";
  return "other";
}

/** The actual visible output of a light. Some bridges expose both `level` and `brightness`,
 * with a stale zero in one of them, so an on light uses the strongest positive reading. */
export function lightLevel(binding?: Pick<Binding, "values">): number {
  if (!binding || binding.values.on === false) return 0;
  const candidates = [binding.values.level, binding.values.brightness]
    .filter((value): value is number => typeof value === "number" && Number.isFinite(value));
  const positive = candidates.filter((value) => value > 0);
  if (positive.length) return clamp(Math.max(...positive), 0, 100);
  return binding.values.on === true ? 100 : 0;
}

/** At a fixed useful-light threshold, inverse-square falloff means useful radius scales with
 * sqrt(output). A 25% lamp therefore illuminates about half the configured full-bright radius. */
export function effectiveLightPose(pose: DevicePose, level: number): DevicePose {
  return { ...pose, coverage: { ...pose.coverage,
    range: pose.coverage.range * Math.sqrt(clamp(level, 0, 100) / 100) } };
}

export function sensorActive(binding?: Pick<Binding, "values">): boolean {
  if (!binding) return false;
  return ["detected", "occupancy", "motion", "presence", "open"].some((key) => binding.values[key] === true);
}

/** A warm/cool fixture colour derived from its real report. Hue wins when available; otherwise
 * colour temperature moves between warm tungsten and cool daylight. */
export function lightColor(binding?: Pick<Binding, "values">): string {
  const hue = binding?.values.hue;
  const saturation = binding?.values.sat;
  if (typeof hue === "number" && typeof saturation === "number" && saturation > .04) {
    const degrees = Math.round((hue <= 1 ? hue * 360 : hue) % 360);
    const percent = Math.round(clamp(saturation <= 1 ? saturation * 100 : saturation, 0, 100));
    return `hsl(${degrees} ${percent}% 67%)`;
  }
  const kelvin = binding?.values.kelvin;
  if (typeof kelvin !== "number") return "#ffd77a";
  const cool = clamp((kelvin - 2200) / (6500 - 2200), 0, 1);
  const mix = (warm: number, daylight: number) => Math.round(warm + (daylight - warm) * cool);
  return `rgb(${mix(255, 218)} ${mix(178, 232)} ${mix(92, 255)})`;
}

/** The visible footprint of a light/sensor after walls are applied.
 *
 * Rays deliberately use the same static rules as Core's automation preview: full walls block,
 * open boundaries do not, a sufficiently low half-wall blocks, and only the actual span of an
 * archway is transparent. Doors/windows remain opaque until the world model has live opening
 * state. The configured range is retained; this only clips what can physically reach a point.
 */
export function coveragePolygon(pose: DevicePose, floor: WorldFloor): WorldPoint[] {
  const range = Math.max(0, pose.coverage.range);
  if (!range) return [];
  const cone = pose.coverage.kind === "cone" && pose.coverage.beam_deg < 359.999;
  const sweep = cone ? clamp(pose.coverage.beam_deg, 1, 360) : 360;
  const start = cone ? pose.heading_deg - sweep / 2 : 0;
  const segments = Math.max(cone ? 12 : 72, Math.ceil(sweep / 3));
  const count = cone ? segments + 1 : segments;
  const edge = Array.from({ length: count }, (_, index) => {
    const degrees = start + sweep * index / segments;
    const angle = radians(degrees);
    const target = {
      x: pose.x + Math.cos(angle) * range,
      y: pose.y + Math.sin(angle) * range,
    };
    const fraction = floor.boundaries.reduce((nearest, boundary) => {
      const hit = blockingIntersection(pose, target, floor, boundary);
      return hit === undefined ? nearest : Math.min(nearest, hit);
    }, 1);
    return {
      x: pose.x + (target.x - pose.x) * fraction,
      y: pose.y + (target.y - pose.y) * fraction,
    };
  });
  return cone ? [{ x: pose.x, y: pose.y }, ...edge] : edge;
}

function blockingIntersection(
  pose: DevicePose,
  target: WorldPoint,
  floor: WorldFloor,
  boundary: WorldBoundary,
): number | undefined {
  if (boundary.kind === "open") return undefined;
  const wallHeight = boundary.kind === "half_wall" ? boundary.height : floor.ceiling_height;
  if (pose.height > wallHeight) return undefined;
  const hit = segmentIntersection(
    { x: pose.x, y: pose.y }, target, boundary.start, boundary.end,
  );
  if (!hit) return undefined;
  const wallLength = Math.hypot(
    boundary.end.x - boundary.start.x,
    boundary.end.y - boundary.start.y,
  );
  const along = hit.boundary * wallLength;
  const throughArchway = boundary.openings.some((opening) => opening.kind === "archway"
    && along >= opening.at && along <= opening.at + opening.width);
  return throughArchway ? undefined : hit.ray;
}

function segmentIntersection(a: WorldPoint, b: WorldPoint, c: WorldPoint, d: WorldPoint) {
  const rx = b.x - a.x; const ry = b.y - a.y;
  const sx = d.x - c.x; const sy = d.y - c.y;
  const denominator = rx * sy - ry * sx;
  if (Math.abs(denominator) < 0.0000001) return undefined;
  const ox = c.x - a.x; const oy = c.y - a.y;
  const ray = (ox * sy - oy * sx) / denominator;
  const boundary = (ox * ry - oy * rx) / denominator;
  if (ray <= 0.000001 || ray >= 0.999999 || boundary <= 0.000001 || boundary >= 0.999999) {
    return undefined;
  }
  return { ray, boundary };
}

export function localToHouse(floor: WorldFloor, point: WorldPoint): WorldPoint {
  const angle = radians(floor.heading_deg || 0);
  return {
    x: (floor.origin?.x || 0) + point.x * Math.cos(angle) - point.y * Math.sin(angle),
    y: (floor.origin?.y || 0) + point.x * Math.sin(angle) + point.y * Math.cos(angle),
  };
}

/** Seeed's nominal far-field pickup radius for the installed ReSpeaker array. */
export const MICROPHONE_RANGE_METRES = 5;

/** The visible USB reference handle for a microphone array. Voice beam 0° points here. */
export function microphoneUsbPoint(pose: MicrophonePose, length = .8): WorldPoint {
  const angle = radians(pose.usb_heading_deg);
  return { x: pose.x + Math.cos(angle) * length, y: pose.y + Math.sin(angle) * length };
}

/** Rotate a microphone by dragging its USB reference handle around the fixed array centre. */
export function dragMicrophoneUsbHeading(pose: MicrophonePose, point: WorldPoint): MicrophonePose {
  if (Math.hypot(point.x - pose.x, point.y - pose.y) < .01) return pose;
  const heading = Math.atan2(point.y - pose.y, point.x - pose.x) * 180 / Math.PI;
  return { ...pose, usb_heading_deg: (heading + 360) % 360 };
}

export interface FloorView {
  width: number;
  depth: number;
  svgTransform: string;
  toView: (point: WorldPoint) => WorldPoint;
  toLocal: (point: WorldPoint) => WorldPoint;
}

/** Rotate a floor into a positive SVG viewport while keeping its persisted geometry local.
 *
 * Floor rotation describes how an imported level is oriented relative to the house. Keeping
 * walls in their source coordinate system avoids lossy rewrites, so the editor applies this
 * reversible view transform to both drawing and pointer input.
 */
export function floorView(floor: WorldFloor): FloorView {
  const angle = radians(floor.heading_deg || 0);
  const tidy = (value: number) => Math.abs(value) < 0.0000000001 ? 0 : value;
  const cosine = tidy(Math.cos(angle));
  const sine = tidy(Math.sin(angle));
  const rotate = (point: WorldPoint): WorldPoint => ({
    x: point.x * cosine - point.y * sine,
    y: point.x * sine + point.y * cosine,
  });
  const corners = [
    { x: 0, y: 0 }, { x: floor.width, y: 0 },
    { x: floor.width, y: floor.depth }, { x: 0, y: floor.depth },
  ].map(rotate);
  const minX = Math.min(...corners.map((point) => point.x));
  const minY = Math.min(...corners.map((point) => point.y));
  const maxX = Math.max(...corners.map((point) => point.x));
  const maxY = Math.max(...corners.map((point) => point.y));
  const toView = (point: WorldPoint): WorldPoint => {
    const rotated = rotate(point);
    return { x: rotated.x - minX, y: rotated.y - minY };
  };
  const toLocal = (point: WorldPoint): WorldPoint => {
    const x = point.x + minX;
    const y = point.y + minY;
    return { x: x * cosine + y * sine, y: -x * sine + y * cosine };
  };
  return {
    width: maxX - minX,
    depth: maxY - minY,
    svgTransform: `matrix(${cosine} ${sine} ${-sine} ${cosine} ${-minX} ${-minY})`,
    toView,
    toLocal,
  };
}

const centreOf = (connector: WorldConnector): WorldPoint => ({
  x: connector.rect.x + connector.rect.w / 2,
  y: connector.rect.y + connector.rect.h / 2,
});

/** Move a target floor in house coordinates so two explicitly paired stair footprints share a
 * centre. Its chosen quarter-turn is preserved, so rotation can be corrected before or after
 * linking without rewriting any imported wall coordinates. */
export function originAlignedToConnector(
  sourceFloor: WorldFloor,
  source: WorldConnector,
  targetFloor: WorldFloor,
  target: WorldConnector,
): WorldPoint {
  const sourceHouse = localToHouse(sourceFloor, centreOf(source));
  const targetWithoutOrigin = localToHouse({ ...targetFloor, origin: { x: 0, y: 0 } }, centreOf(target));
  return {
    x: sourceHouse.x - targetWithoutOrigin.x,
    y: sourceHouse.y - targetWithoutOrigin.y,
  };
}
