/**
 * The plan's geometry, and every bound core will refuse a drawing for.
 *
 * Pure: no DOM, no React, no `api`. That is what lets `plan.check.ts` run the whole thing under
 * bare node, and what makes it possible to prove the arithmetic before a pixel depends on it.
 *
 * ## There are two copies of this arithmetic, on purpose
 *
 * `outline`, `quarter`, `polygon`, `flight`, `path`, `area`, `label`, `contains`, `deepest`,
 * `round` and `clamp` are `webui/src/floorplan.ts`'s, verbatim. That file is the original and
 * stays the original; the resident wall panel draws the same house from the same document, and
 * if the two ever disagree the configurator and the panel are drawing different buildings.
 *
 * ponytail: second copy of `webui/src/floorplan.ts`'s geometry. `git rev-parse --show-toplevel`
 * in each gives two different roots and there is no repository above them, so sharing this means
 * publishing a package, giving it a version, and accepting a window in which the two consumers
 * are skewed — for about 120 lines of arithmetic that has not changed since it was written. What
 * stands in for the shared module is that both repositories' check files pin the same L and the
 * same turn-1 bounding box. Publish the package when a third consumer appears.
 *
 * Verbatim is not a figure of speech. `quarter` uses `h` for turn 1 and `w` for turn 3, and
 * `polygon` generates the outline in a box with `w` and `h` swapped, because `PlanRoom.w`/`h`
 * are the box *after* rotation. A resize handle written as though they were the box before
 * rotation makes a quarter-turned room jump the first time somebody drags its corner.
 *
 * ## A shape is parameters, not points
 *
 * An L is a box plus the size of the bite out of it, and the polygon is derived when something
 * draws it. No gesture may ever compute an outline and store it: resize changes `w`/`h`, rotate
 * steps `turn` by a quarter, an L's bite drags as a fraction. Storing the polygon instead lets
 * the corners drift out of square the first time somebody drags one, which is the one thing a
 * floorplan must not do.
 */

import type {
  Floorplan, On, PlanItem, PlanOpening, PlanPoint, PlanRect, PlanRoom, PlanShape, Pose, Storey,
  Underlay,
} from "../api";

/* ------------------------------------------------------------------ what core will refuse */

/**
 * The bounds `Floorplan::check` enforces, mirrored here so a gesture can be stopped at the edge
 * of what is drawable rather than at the moment somebody presses save.
 *
 * They are core's, read off `core/src/floorplan.rs`, and they are duplicated for the same reason
 * that file gives for having them at all: the editor is no longer the only writer, so core
 * checks the document it is handed. The editor checks the gesture. A refusal from core therefore
 * means these two have drifted, and that is worth putting on screen rather than in a toast.
 */
export const MIN_PLAN = 3;
export const MAX_PLAN = 60;
export const WALL_MIN = 0.05;
export const WALL_MAX = 0.6;
/** Smaller than this is not a room anyone walks into; it is a drag that got away. */
export const MIN_ROOM = 1;
export const MIN_ITEM = 0.4;
export const CUT_MIN = 0.1;
export const CUT_MAX = 0.9;
export const STEPS_MIN = 2;
export const STEPS_MAX = 40;
/** A half wall you can see over but not walk through. Below this it is a kerb; above, a wall. */
export const HALF_WALL_MIN = 0.4;
export const HALF_WALL_MAX = 1.6;
/** Where an L's landing may sit along the run. Outside this it is not a turn. */
export const LANDING_MIN = 0.2;
export const LANDING_MAX = 0.8;
/** Core's floor on an opening's width. Narrower than a cat flap, but it is what `check` says. */
export const OPENING_MIN = 0.1;
/** How high a ceiling may be said to be. A mounting height is bounded against the floor's own
 *  ceiling where it has one, and against `CEILING_MAX` where nobody has measured — which is what
 *  makes zero a usable "not said" rather than a room no device fits in. */
export const CEILING_MIN = 1.8;
export const CEILING_MAX = 8;
/** How wide a cone may be. One degree is a laser and 360 is a circle drawn the long way round;
 *  core refuses either end. */
export const BEAM_MIN = 1;
export const BEAM_MAX = 360;
/** What a device that has just been given a coverage reaches, before anybody measures it: about
 *  a room across. A range of zero would draw nothing, which reads as the toggle being broken. */
export const COVERAGE_RANGE = 4;
export const COVERAGE_BEAM = 100;
/** Taller than a house. Not a drawing limit — a trust boundary, and the reason the floor
 *  selector can never grow without end. */
export const MAX_STOREYS = 8;
/** How small a scan may be scaled. Not `MIN_ROOM`: a photograph of one doorway is a fair thing to
 *  trace over. What this refuses is a mis-typed calibration that collapses the picture to a speck,
 *  which leaves nothing on screen to drag back. */
export const UNDERLAY_MIN = 0.1;
/** How faint a scan may be drawn and still be a picture rather than a bug report. */
export const UNDERLAY_FADE_MIN = 0.05;
/** What a scan is drawn at when it lands, before anybody has had an opinion. Faint enough that the
 *  walls traced over it read as the drawing and the photograph reads as the tracing paper. */
export const UNDERLAY_FADE = 0.35;

export const DEFAULT_PLAN = { w: 10.4, h: 7.3 };
export const DEFAULT_WALL = 0.2;

/**
 * The bite every room is drawn with, including the ones that have no bite.
 *
 * `check()` validates `cut.w` and `cut.h` into 0.1–0.9 for **every** room, a rectangle included,
 * and a rectangle ignores its cut entirely — so a new rectangle emitted with `{w: 0, h: 0}` is
 * refused, and it takes the whole document with it because a plan is accepted or refused whole.
 * Every fixture core ships sends 0.4 or 0.5 for exactly this reason. So: every rectangle emits
 * this, and turning one into an L is then a change of `shape` alone rather than a shape with a
 * bite nobody chose.
 */
export const DEFAULT_CUT = { w: 0.4, h: 0.4 };

/* ------------------------------------------------------------------ the shape itself */

/**
 * The outline of a room, in its own box, before rotation.
 *
 * Every edge is axis-aligned by construction. That is what lets openings sit on walls, walls
 * read as walls where two rooms meet, and dimension chains be drawn without any trigonometry.
 */
function outline(shape: PlanShape, w: number, h: number, cut: { w: number; h: number }): PlanPoint[] {
  // Never let the bite eat the whole box: a U with no legs is a rectangle that lies about
  // what it is.
  const cw = clamp(cut.w, CUT_MIN, CUT_MAX) * w;
  const ch = clamp(cut.h, CUT_MIN, CUT_MAX) * h;
  const left = (w - cw) / 2;
  const right = (w + cw) / 2;

  switch (shape) {
    case "l":
      // A bite out of the top-right corner.
      return [
        { x: 0, y: 0 },
        { x: w - cw, y: 0 },
        { x: w - cw, y: ch },
        { x: w, y: ch },
        { x: w, y: h },
        { x: 0, y: h },
      ];
    case "u":
      // A slot down from the top edge, between two legs.
      return [
        { x: 0, y: 0 },
        { x: left, y: 0 },
        { x: left, y: ch },
        { x: right, y: ch },
        { x: right, y: 0 },
        { x: w, y: 0 },
        { x: w, y: h },
        { x: 0, y: h },
      ];
    case "t":
      // A bar across the top with a stem hanging off it.
      return [
        { x: 0, y: 0 },
        { x: w, y: 0 },
        { x: w, y: ch },
        { x: right, y: ch },
        { x: right, y: h },
        { x: left, y: h },
        { x: left, y: ch },
        { x: 0, y: ch },
      ];
    default:
      return [
        { x: 0, y: 0 },
        { x: w, y: 0 },
        { x: w, y: h },
        { x: 0, y: h },
      ];
  }
}

/** One quarter turn clockwise inside a box of `w` × `h`, which becomes `h` × `w`. */
function quarter(p: PlanPoint, turns: number, w: number, h: number): PlanPoint {
  switch (((turns % 4) + 4) % 4) {
    case 1:
      return { x: h - p.y, y: p.x };
    case 2:
      return { x: w - p.x, y: h - p.y };
    case 3:
      return { x: p.y, y: w - p.x };
    default:
      return p;
  }
}

/**
 * A room's outline on the plan.
 *
 * `w`/`h` are the box *after* rotation — what you see and what a dimension chain measures —
 * so a quarter-turned room is generated in a box with those swapped and turned into place.
 */
export function polygon(room: PlanRoom): PlanPoint[] {
  const turns = ((room.turn % 4) + 4) % 4;
  const odd = turns % 2 === 1;
  const [lw, lh] = odd ? [room.h, room.w] : [room.w, room.h];
  return outline(room.shape, lw, lh, room.cut)
    .map((p) => quarter(p, turns, lw, lh))
    .map((p) => ({ x: room.x + p.x, y: room.y + p.y }));
}

/**
 * A flight of stairs: the treads, and the arrow that says which way it goes.
 *
 * Built in a box running bottom to top, then turned — the same trick the room shapes use, so
 * a flight and an L rotate by the same arithmetic rather than by two that have to agree.
 *
 * The arrow always points the way you *travel*, and stops short of the top tread so the head
 * does not sit on a line. Which end it starts from is `going`: a plan draws the arrow from
 * the floor you are on towards where the flight takes you. It comes back as a polyline rather
 * than a pair, because an L's arrow turns with the flight and one segment drawn corner to
 * corner would cross the landing diagonally.
 */
export function flight(item: PlanItem): { treads: [PlanPoint, PlanPoint][]; arrow: PlanPoint[] } {
  const turns = ((item.turn % 4) + 4) % 4;
  const odd = turns % 2 === 1;
  const [lw, lh] = odd ? [item.h, item.w] : [item.w, item.h];
  const steps = clamp(Math.round(item.steps), STEPS_MIN, STEPS_MAX);

  const put = (p: PlanPoint) => {
    const t = quarter(p, turns, lw, lh);
    return { x: item.x + t.x, y: item.y + t.y };
  };

  const treads: [PlanPoint, PlanPoint][] = [];

  if (item.stair !== "l") {
    // Treads across the run. The two ends of the box are its outline, not treads, so the
    // interior lines are the ones drawn.
    for (let i = 1; i < steps; i++) {
      const y = (lh * i) / steps;
      treads.push([put({ x: 0, y }), put({ x: lw, y })]);
    }
    // Up runs towards the top of the box; down runs away from it.
    const [tail, head] = item.going === "up" ? [lh * 0.94, lh * 0.1] : [lh * 0.06, lh * 0.9];
    return { treads, arrow: [put({ x: lw / 2, y: tail }), put({ x: lw / 2, y: head })] };
  }

  // A quarter turn: a run up one side of the well, a landing in the corner, a run out along
  // the top. The landing line is measured from the **foot** of the flight rather than from
  // whichever end you happen to be walking from, so the same stairwell drawn `up` downstairs
  // and `down` upstairs puts its landing in the same corner of the page. Core's field says
  // "how far along the run" and does not say from which end; a drawing that contradicts
  // itself between two floors is the worse of the two readings.
  const f = clamp(item.landing || 0.5, LANDING_MIN, LANDING_MAX);
  const line = lh * (1 - f);
  // The ribbon's width, and with it the landing square. Capped so the second run always has
  // somewhere to go: an L drawn in a long thin box is not a stairwell, but it still has to
  // stay inside the box somebody drew.
  const wide = Math.min(line, lw * 0.6);
  // Handedness is read facing the way you walk, which is core's wording — so a `down` flight
  // turns the opposite way on the page from an `up` flight of the same hand.
  //
  // The one place this file is not literally webui's. There the field is always present and the
  // test reads `handed === 'right'`; here core leaves it out when it is right, so the same test
  // would hand every default flight the wrong way round. Same behaviour, written for a field
  // that can be absent.
  const rightward = (item.going === "up") === (item.handed !== "left");
  const near = rightward ? 0 : lw - wide;
  const turn = rightward ? wide : lw - wide;
  const far = rightward ? lw : 0;

  const runA = lh - line;
  const runB = Math.abs(far - turn);
  const nA = clamp(Math.round((steps * runA) / (runA + runB)), 1, steps - 1);
  const nB = steps - nA;

  // The first run, foot upwards. The last of these lands on the landing's near edge, which is
  // a line a plan draws.
  for (let i = 1; i <= nA; i++) {
    const y = lh - (runA * i) / nA;
    treads.push([put({ x: near, y }), put({ x: near + wide, y })]);
  }
  // The second run, across. The first of these is the landing's far edge, for the same reason.
  for (let j = 0; j < nB; j++) {
    const x = turn + ((far - turn) * j) / nB;
    treads.push([put({ x, y: 0 }), put({ x, y: line })]);
  }

  const mid = line / 2;
  const arrow = [
    put({ x: near + wide / 2, y: lh * 0.97 }),
    put({ x: near + wide / 2, y: mid }),
    put({ x: far - (far - turn) * 0.08, y: mid }),
  ];
  return { treads, arrow: item.going === "up" ? arrow : arrow.reverse() };
}

export const path = (points: PlanPoint[]) =>
  points.map((p, i) => `${i === 0 ? "M" : "L"} ${round(p.x)} ${round(p.y)}`).join(" ") + " Z";

/**
 * The area a posed device reaches, as one path, in plan metres.
 *
 * `null` for a device nobody has given a coverage to and for a range of zero — both mean "not
 * modelled", and drawing a nought-metre disc would put a dot of ink over the fixture and say
 * something the document does not.
 *
 * One path for both kinds rather than a circle for one and an arc for the other: the caller then
 * draws the same element whatever it is holding, and the two cannot come to be styled
 * differently. Degrees clockwise from the x axis, which is what core stores and what
 * `Math.atan2` already answers in — no negation anywhere, so the cone on screen points where
 * `Floorplan::covers` says it does.
 *
 * The large-arc flag is the whole of what is easy to get wrong here: an SVG arc is ambiguous
 * about which way round the rim it goes, and a 270° cone drawn with the short flag comes out as
 * the 90° wedge behind the device.
 */
export function reach(at: Pose): string | null {
  const c = at.coverage;
  if (!c || !(c.range > 0)) return null;
  const rim = (deg: number) => ({
    x: round(at.x + Math.cos((deg * Math.PI) / 180) * c.range),
    y: round(at.y + Math.sin((deg * Math.PI) / 180) * c.range),
  });
  const r = round(c.range);
  if (c.kind !== "cone") {
    // A circle, as two half-arcs. `A` cannot close a full turn in one go — start and end would
    // be the same point and the renderer draws nothing at all.
    const [w, e] = [rim(180), rim(0)];
    return `M ${w.x} ${w.y} A ${r} ${r} 0 1 1 ${e.x} ${e.y} A ${r} ${r} 0 1 1 ${w.x} ${w.y} Z`;
  }
  const beam = clamp(c.beam_deg || COVERAGE_BEAM, BEAM_MIN, BEAM_MAX);
  const heading = at.heading_deg ?? 0;
  // A full-circle cone has the same start and end point, so it takes the two-arc form for the
  // same reason the omni case does — otherwise a beam widened to 360° vanishes.
  if (beam >= BEAM_MAX) return reach({ ...at, coverage: { ...c, kind: "omni" } });
  const [a, b] = [rim(heading - beam / 2), rim(heading + beam / 2)];
  return `M ${round(at.x)} ${round(at.y)} L ${a.x} ${a.y} `
    + `A ${r} ${r} 0 ${beam > 180 ? 1 : 0} 1 ${b.x} ${b.y} Z`;
}

/** Shoelace. Absolute, because point order differs between shapes and nobody cares. */
export function area(points: PlanPoint[]): number {
  let sum = 0;
  for (let i = 0; i < points.length; i++) {
    const a = points[i];
    const b = points[(i + 1) % points.length];
    sum += a.x * b.y - b.x * a.y;
  }
  return Math.abs(sum) / 2;
}

/**
 * Where to write a room's name and area.
 *
 * The centre of the box, unless the box's centre is in the bite — which it is for a U, and
 * can be for an L or a T. Then sit in the band that is always solid: the far edge from the
 * cut. A centroid would be worse, not better: for a U it lands in the slot.
 */
export function label(room: PlanRoom): PlanPoint {
  const centre = { x: room.x + room.w / 2, y: room.y + room.h / 2 };
  if (room.shape === "rect") return centre;
  return contains(polygon(room), centre) ? centre : deepest(polygon(room));
}

/** Ray casting. Only ever asked about a point in the middle of a room, so the usual
 *  vertex-on-the-ray pedantry does not arise. */
export function contains(points: PlanPoint[], p: PlanPoint): boolean {
  let inside = false;
  for (let i = 0, j = points.length - 1; i < points.length; j = i++) {
    const a = points[i];
    const b = points[j];
    if (a.y > p.y !== b.y > p.y && p.x < ((b.x - a.x) * (p.y - a.y)) / (b.y - a.y) + a.x) {
      inside = !inside;
    }
  }
  return inside;
}

/** The middle of the widest horizontal band of the shape — somewhere the label fits. */
export function deepest(points: PlanPoint[]): PlanPoint {
  const ys = [...new Set(points.map((p) => p.y))].sort((a, b) => a - b);
  let best = { x: points[0].x, y: points[0].y, span: -1 };
  for (let i = 0; i < ys.length - 1; i++) {
    const y = (ys[i] + ys[i + 1]) / 2;
    // Where this horizontal line crosses the outline, left to right.
    const xs: number[] = [];
    for (let k = 0, j = points.length - 1; k < points.length; j = k++) {
      const a = points[k];
      const b = points[j];
      if (a.y > y !== b.y > y) xs.push(((b.x - a.x) * (y - a.y)) / (b.y - a.y) + a.x);
    }
    xs.sort((m, n) => m - n);
    for (let k = 0; k + 1 < xs.length; k += 2) {
      const span = xs[k + 1] - xs[k];
      if (span > best.span) best = { x: (xs[k] + xs[k + 1]) / 2, y, span };
    }
  }
  return { x: best.x, y: best.y };
}

export const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));

/** Four decimals is a tenth of a millimetre. Past that it is float noise in the SVG. */
export const round = (v: number) => Math.round(v * 1e4) / 1e4;

/* ------------------------------------------------------------------ what a room's box means */

/**
 * Does this room's boundary run through the given point? Core's `PlanRoom::touches`, ported.
 *
 * The bounding-box frame, never the outline — which is core's rule and not a simplification of
 * it. An opening is a join because the same point lands on both rooms it separates, and this is
 * the only test that decides whether it does. Anything the editor draws an archway on and this
 * says no to is an archway that joins nothing.
 */
export function touches(room: PlanRect, x: number, y: number, wall: number): boolean {
  const slack = Math.max(wall, 0.05);
  const [l, r] = [room.x - slack, room.x + room.w + slack];
  const [t, b] = [room.y - slack, room.y + room.h + slack];
  if (x < l || x > r || y < t || y > b) return false;
  // On the frame of the box, not somewhere out in the middle of the floor.
  const nearV = Math.abs(x - room.x) <= slack || Math.abs(x - (room.x + room.w)) <= slack;
  const nearH = Math.abs(y - room.y) <= slack || Math.abs(y - (room.y + room.h)) <= slack;
  return nearV || nearH;
}

/** The kinds sight and sound pass through when nobody is touching them, which is core's
 *  `OpeningKind::is_open`. A door is shut unless somebody opened it and a window between two rooms
 *  is glass in a wall; these two are permanently open, and that is the fact an open plan turns on. */
const OPEN = new Set(["archway", "halfwall"]);

/**
 * The shapes that are one space with this one, transitively. Core's `Floorplan::open_spaces`,
 * asked from one room's end instead of listing every space at once.
 *
 * Here because the plan is the one screen that can *show* what capturing a scene does. Naming a
 * single room silently widens to the whole open space — `Runtime::capture_scene` calls
 * `open_space_of` on a one-room list — so a kitchen open to a living room comes back as a scene
 * covering both, and until now the only way to find that out was to save one and read it back.
 * Answering the same question here is what lets the button say so before it is pressed.
 *
 * Per storey, because an archway cannot join floor 0 to floor 1 and core's union-find is per floor
 * too. Shape ids, in plan order; the caller maps them to core rooms through `roomId`, which is the
 * same `filter_map` `open_space_of` does and drops an unlinked shape just as silently.
 *
 * O(openings × rooms) per pass and it re-passes until nothing grows, which is fine at plan sizes:
 * `MAX_PLAN` is 60 m, so this is tens crossed with tens. Union-find, which is what core uses,
 * would be more code than the thing it speeds up.
 */
export function openSpace(storey: Storey, wall: number, id: string): string[] {
  const joined = new Set([id]);
  for (let grew = true; grew; ) {
    grew = false;
    for (const o of storey.openings) {
      if (!OPEN.has(o.kind)) continue;
      const on = storey.rooms.filter((r) => touches(r, o.x, o.y, wall));
      if (on.length < 2 || !on.some((r) => joined.has(r.id))) continue;
      for (const r of on) if (!joined.has(r.id)) { joined.add(r.id); grew = true; }
    }
  }
  return storey.rooms.filter((r) => joined.has(r.id)).map((r) => r.id);
}

/* ------------------------------------------------------------------ which floor */

/**
 * The floor every building has, and most houses here only have.
 *
 * A function rather than a constant so nothing can hand the same arrays to two plans, and
 * matching core's `Storey::default` field for field, because this is also what a document
 * written before storeys existed turns out to have been all along.
 */
export const ground = (): Storey => ({
  id: "0", name: "Ground", level: 0, rooms: [], openings: [], items: [],
});

/**
 * The floor at the bottom of the stack.
 *
 * By `level` and not by position in the array: a basement added to a drawn house sorts under the
 * ground floor wherever core happens to list it. This is the answer to "which floor does the
 * editor open on" and to "which floor does an arrangement belong to when nobody said".
 */
export function lowest(storeys: Storey[]): Storey {
  let low = storeys[0] ?? ground();
  for (const s of storeys) if (s.level < low.level) low = s;
  return low;
}

/**
 * The rectangle a core room occupies, and the floor it is on.
 *
 * Where somebody arranged it, else the box of the shape drawn for it, else nothing at all.
 * `null` rather than a guess: a room nobody has drawn or placed has no position, and inventing
 * one puts a bulb in a wall and makes it look deliberate.
 */
export function roomBox(plan: Floorplan, room: number): On<PlanRect> | null {
  const placed = plan.placement.rooms[room];
  if (placed) return placed;
  for (const s of plan.storeys) {
    const drawn = s.rooms.find((r) => r.roomId === room);
    if (drawn) return { storey: s.id, x: drawn.x, y: drawn.y, w: drawn.w, h: drawn.h };
  }
  return null;
}

/* ------------------------------------------------------------------ auto-placement */

/** Off the walls, and clear of the room name that sits along the top. In metres. */
const INSET = { side: 0.3, top: 0.55 };

/**
 * Devices nobody has arranged yet: a grid inside their own room, inset off the walls.
 *
 * `webui/src/layout.ts`, with one addition — the box is floored at `MIN_ROOM` before anything
 * divides by it. `box.w - 0.6` goes negative on a box narrower than the inset and the cell width
 * comes out negative with it, which walks the dots backwards out through the left wall. Core now
 * refuses an arrangement smaller than `MIN_ROOM`, so this only fires on a box the editor built
 * mid-drag; that is exactly when somebody is watching.
 */
export function defaultDevice(box: PlanRect, index: number, count: number): PlanPoint {
  const w = Math.max(box.w, MIN_ROOM);
  const h = Math.max(box.h, MIN_ROOM);
  const cols = Math.max(1, Math.ceil(Math.sqrt(count)));
  const rows = Math.ceil(count / cols);
  const cellW = (w - INSET.side * 2) / cols;
  const cellH = (h - INSET.top - INSET.side) / rows;
  return {
    x: box.x + INSET.side + cellW * ((index % cols) + 0.5),
    y: box.y + INSET.top + cellH * (Math.floor(index / cols) + 0.5),
  };
}

/* ------------------------------------------------------------------ clamped as you drag */

/**
 * Clamp, but a `NaN` lands on the low end rather than staying a `NaN`.
 *
 * Every one of these values can be reached by a division somewhere in a gesture, and core's
 * `finite()` refuses the whole document for one of them. `Math.min(hi, Math.max(lo, NaN))` is
 * `NaN`, so the plain clamp is not enough on its own.
 */
const fit = (v: number, lo: number, hi: number) => (Number.isFinite(v) ? clamp(v, lo, hi) : lo);

const quarterOf = (turn: number) =>
  Number.isFinite(turn) ? (((Math.round(turn) % 4) + 4) % 4) : 0;

/** Zero is not a cut anybody chose, and core refuses it. A missing or nonsensical one becomes
 *  the default rather than being clamped up to 0.1, which would be a shape nobody drew. */
const cutOf = (v: number | undefined, fallback: number) =>
  typeof v === "number" && Number.isFinite(v) && v > 0 ? clamp(v, CUT_MIN, CUT_MAX) : fallback;

/**
 * Everything below is applied on **every edit**, never only on save.
 *
 * The point is not tidiness. `PUT /floorplan` is refused whole, and nothing journals a plan
 * edit, so a document core will not take is a drawing with nowhere to go — the only copy is the
 * one on screen. Clamping the gesture as it happens means a save can never be refused for
 * anything a pointer caused, and a refusal that does arrive means these bounds and core's have
 * drifted, which is a bug rather than a user error.
 *
 * ## Where the page ends is not one of the bounds
 *
 * These are core's and nothing tighter, and core has no rule that a room lies inside `w`×`h`:
 * `check` asks for a finite `x`, a finite `y`, and a width and height between `MIN_ROOM` and
 * `MAX_PLAN`. Keeping a room on the page from here cost geometry both ways round. Capping `w`
 * against `plan.w - x` — which this used to do — meant an ordinary drag to the right silently
 * rewrote the width, and dragging the room home again did not widen it back; a move must never
 * change a size. Capping `x` against `plan.w - w` instead would mean that typing a smaller page
 * shunts every room inwards while the openings drawn on their walls stay where they are, and an
 * opening a hair off its wall is an adjacency core stops reading with nothing anywhere reporting
 * it. So position and size are clamped independently, both against `MAX_PLAN`. Stopping a gesture
 * at the edge of the page, if that is ever wanted, is the gesture's business.
 */
export function clampRoom(room: PlanRoom): PlanRoom {
  return {
    ...room,
    x: fit(room.x, 0, MAX_PLAN),
    y: fit(room.y, 0, MAX_PLAN),
    w: fit(room.w, MIN_ROOM, MAX_PLAN),
    h: fit(room.h, MIN_ROOM, MAX_PLAN),
    turn: quarterOf(room.turn),
    cut: { w: cutOf(room.cut?.w, DEFAULT_CUT.w), h: cutOf(room.cut?.h, DEFAULT_CUT.h) },
  };
}

export function clampOpening(opening: PlanOpening): PlanOpening {
  return {
    ...opening,
    x: fit(opening.x, 0, MAX_PLAN),
    y: fit(opening.y, 0, MAX_PLAN),
    width: fit(opening.width, OPENING_MIN, MAX_PLAN),
    along: opening.along === "v" ? "v" : "h",
    // Only a half wall may carry one, and core refuses the document over it — so changing a half
    // wall to a door has to drop the sill with it rather than leave it lying in the object.
    // Zero is a real answer meaning "the drawing's default", which is why it is not floored at
    // `HALF_WALL_MIN`: clamping a missing sill up to 0.4 invents a kerb nobody drew.
    height:
      opening.kind === "halfwall" && opening.height
        ? fit(opening.height, HALF_WALL_MIN, HALF_WALL_MAX)
        : 0,
  };
}

export function clampItem(item: PlanItem): PlanItem {
  return {
    ...item,
    // Core refuses furniture with no name — "a box in the corner called nothing answers no
    // question" — and refuses the whole document with it. A default rather than a validation
    // message, because the name is the only thing a person has to supply and the field is right
    // there: an unnamed sofa is one somebody has not got to yet, not a mistake to block a save on.
    name: item.kind === "furniture" ? (item.name?.trim() || "Furniture") : item.name,
    x: fit(item.x, 0, MAX_PLAN),
    y: fit(item.y, 0, MAX_PLAN),
    w: fit(item.w, MIN_ITEM, MAX_PLAN),
    h: fit(item.h, MIN_ITEM, MAX_PLAN),
    turn: quarterOf(item.turn),
    steps: Number.isFinite(item.steps) ? clamp(Math.round(item.steps), STEPS_MIN, STEPS_MAX) : 13,
    going: item.going === "down" ? "down" : "up",
    // A void with a stair shape is refused by name — "only stairs have a shape" — so turning a
    // flight into a hole in the floor has to forget the turn it used to make.
    stair: item.kind === "stairs" && item.stair === "l" ? "l" : "straight",
    handed: item.handed === "left" ? "left" : "right",
    landing: item.landing ? fit(item.landing, LANDING_MIN, LANDING_MAX) : 0,
  };
}

/**
 * Where a device stands, drawable.
 *
 * Written out field by field like everything else here, and that is the trap this function
 * exists to close: `clampPlan` used to rebuild each entry as `{storey, x, y}`, which was the
 * whole of an entry when a placement was a point. It is not any more, and rebuilding one now
 * would drop the mounting height, the heading and the coverage of every device the world-model
 * fold brought across — on load, before anybody had touched the drawing, with nothing on screen
 * that changed.
 *
 * `ceiling` is the floor's own where it has measured one, and undefined where it has not. Core
 * bounds a mounting height against the same two, so lowering a ceiling under a device that is
 * already up there brings it down with it rather than leaving a document core refuses.
 */
export function clampPose(at: Pose, ceiling?: number): Pose {
  const out: Pose = { x: fit(at.x, 0, MAX_PLAN), y: fit(at.y, 0, MAX_PLAN) };
  // Zero is "nobody has said", and it is also the value core leaves out — so an unset height,
  // heading or coverage is left off the object entirely rather than written as a nought, and a
  // plan drawn before any of this existed goes back over the wire the shape it arrived in.
  if (at.height) out.height = fit(at.height, 0, ceiling || CEILING_MAX);
  // An aim wraps; it does not stop at the top of the circle. Clamping put 400° at 360° and the
  // `% 360` then put it at 0, so a sensor aimed north-east swung round to due east on load,
  // before anybody had touched the drawing. Core still refuses anything outside 0..360, so it
  // has to come into range — round the circle, not up against the end of it.
  const turn = (((at.heading_deg ?? 0) % 360) + 360) % 360;
  if (Number.isFinite(turn) && turn) out.heading_deg = turn;
  if (at.coverage) {
    out.coverage = {
      kind: at.coverage.kind === "cone" ? "cone" : "omni",
      range: fit(at.coverage.range, 0, MAX_PLAN),
      beam_deg: fit(at.coverage.beam_deg || COVERAGE_BEAM, BEAM_MIN, BEAM_MAX),
    };
  }
  return out;
}

/**
 * One floor, drawable.
 *
 * `level` is rounded because core's field is an `i32`: a fractional one does not fail `check`,
 * it fails to deserialise, and the answer is "that is not a floorplan" with nothing said about
 * which floor. An empty id would be worse than wrong — an arrangement written before storeys
 * existed says "" for its floor, so a storey with an empty id silently adopts every one of them.
 */
export function clampStorey(storey: Storey): Storey {
  return {
    ...storey,
    id: storey.id || ground().id,
    level: Number.isFinite(storey.level) ? Math.round(storey.level) : 0,
    // Zero is a real answer here and means "nobody has measured it", so it is not floored at
    // `CEILING_MIN` — clamping an unstated ceiling up to 1.8 would invent a measurement, and the
    // measurement is what every mounting height in the house is then bounded against.
    ceiling_height: storey.ceiling_height
      ? fit(storey.ceiling_height, CEILING_MIN, CEILING_MAX)
      : undefined,
    // Kept as `undefined` rather than zero when unset: core distinguishes the two, and zero is
    // the one elevation a ground floor really has. `check` refuses elevations that do not climb
    // with the levels, which the floor strip's own reordering is what would break — see `shift`.
    elevation: typeof storey.elevation === "number" && Number.isFinite(storey.elevation)
      ? clamp(storey.elevation, -MAX_PLAN, MAX_PLAN)
      : undefined,
    rooms: (storey.rooms ?? []).map(clampRoom),
    openings: (storey.openings ?? []).map(clampOpening),
    items: (storey.items ?? []).map(clampItem),
  };
}

/**
 * The whole document, drawable.
 *
 * The two things here that are not clamps are both repairs to an arrangement's storey, and both
 * exist because core refuses the whole plan by name over either — which would wedge the editor
 * with a document it cannot save and no gesture on the page that fixes it, since nothing here
 * writes `placement` by hand.
 *
 * The first is a storey that has been deleted: the entry moves to the bottom floor, because a
 * room in the wrong place is visible and draggable and a refused save is neither.
 *
 * The second is an arrangement that names a floor its own shape is not drawn on. Core's `check`
 * reads the rectangle from the arrangement and the floor's name from the shape, so a document
 * where the two disagree describes a first-floor room as being on the ground in one sentence with
 * neither half flagged — and it refuses the document rather than pick. Linking a shape on a new
 * floor to a room that was arranged on the old one is four clicks in the Inspector, so this is
 * reachable rather than theoretical. The shape wins, matching `Floorplan::drawn`: it is the
 * drawing, and the arrangement is a rectangle inside it.
 */
export function clampPlan(plan: Floorplan): Floorplan {
  const w = fit(plan.w, MIN_PLAN, MAX_PLAN);
  const h = fit(plan.h, MIN_PLAN, MAX_PLAN);
  const storeys = (plan.storeys?.length ? plan.storeys : [ground()]).map(clampStorey);
  const floor = lowest(storeys).id;
  const on = <T>(entry: On<T>): string =>
    storeys.some((s) => s.id === entry.storey) ? entry.storey : floor;

  // First shape claiming a room wins, in the order the storeys are listed — `Floorplan::drawn`
  // takes the first match too, and a second shape claiming the same room is silently ignored
  // rather than refused, so agreeing with it is what keeps the two halves telling one story.
  const drawnOn = new Map<number, string>();
  for (const s of storeys) {
    for (const r of s.rooms) if (r.roomId != null && !drawnOn.has(r.roomId)) drawnOn.set(r.roomId, s.id);
  }

  const rooms: Floorplan["placement"]["rooms"] = {};
  for (const [id, at] of Object.entries(plan.placement?.rooms ?? {})) {
    rooms[Number(id)] = {
      storey: drawnOn.get(Number(id)) ?? on(at),
      x: fit(at.x, 0, MAX_PLAN),
      y: fit(at.y, 0, MAX_PLAN),
      w: fit(at.w, MIN_ROOM, MAX_PLAN),
      h: fit(at.h, MIN_ROOM, MAX_PLAN),
    };
  }
  const devices: Floorplan["placement"]["devices"] = {};
  for (const [id, at] of Object.entries(plan.placement?.devices ?? {})) {
    const storey = on(at);
    devices[Number(id)] = {
      ...clampPose(at, storeys.find((s) => s.id === storey)?.ceiling_height),
      storey,
    };
  }

  const out: Floorplan = {
    w, h, wall: fit(plan.wall, WALL_MIN, WALL_MAX), storeys, placement: { rooms, devices },
  };
  // Assigned rather than spread in, so that a plan with nothing to trace over goes back over the
  // wire without an `underlay` key at all. Core leaves the key out entirely — that is what makes
  // every plan drawn before this existed serialise byte for byte — and a `"underlay": undefined`
  // survives `JSON.stringify`'s dropping of it, but `"underlay": null` would not, and the
  // read-before-save guard compares two documents as strings.
  if (plan.underlay) out.underlay = clampUnderlay(plan.underlay);
  return out;
}

/**
 * The scan, drawable.
 *
 * `UNDERLAY_MIN` and not `MIN_ROOM`: a photograph of one doorway is a legitimate thing to trace
 * over, and core says the same. What both refuse is a calibration that collapses the picture to
 * nothing, because there is then nothing left on screen to take hold of and drag back — the one
 * mistake on this page that a pointer cannot undo.
 *
 * The fade floor is the same shape of argument: a picture at 2% is one somebody will assume failed
 * to load. Zero is left alone, because zero means "whatever the drawing uses".
 */
export function clampUnderlay(u: Underlay): Underlay {
  const out: Underlay = {
    x: fit(u.x, -MAX_PLAN, MAX_PLAN),
    y: fit(u.y, -MAX_PLAN, MAX_PLAN),
    w: fit(u.w, UNDERLAY_MIN, MAX_PLAN),
    h: fit(u.h, UNDERLAY_MIN, MAX_PLAN),
  };
  // Both tails are left out when they are at their default, so a picture nobody rotated or faded
  // round-trips byte for byte the way core writes it.
  const turn = Number.isFinite(u.turn) ? (((Math.round(u.turn ?? 0) % 4) + 4) % 4) : 0;
  if (turn) out.turn = turn;
  if (u.fade) out.fade = fit(u.fade, UNDERLAY_FADE_MIN, 1);
  return out;
}

/**
 * The scan, given a quarter turn — and the box turned with it.
 *
 * `w`/`h` are the rectangle the picture occupies **on the page**, after rotation, the same
 * convention `PlanRoom` uses. So a quarter turn transposes them, and writing `turn` on its own does
 * not: the drawing board lays the `<image>` out in the box before rotation, which is the transpose
 * of this one, and with `preserveAspectRatio="none"` a picture whose box did not transpose is
 * stretched by the square of its own aspect ratio. A 3:2 scan turned once came out 2.25 times too
 * wide along one axis, and calibration is a single isotropic factor, so nothing afterwards can undo
 * it — every wall traced along one axis is wrong and nothing on the page says so.
 *
 * About the box's own centre, so a turn reads as the picture spinning where it lies rather than
 * jumping to another part of the page.
 */
export function turnUnderlay(u: Underlay, turn: number): Underlay {
  const to = (((Math.round(turn) % 4) + 4) % 4);
  const swap = to % 2 !== (((u.turn ?? 0) % 2) + 2) % 2;
  const [w, h] = swap ? [u.h, u.w] : [u.w, u.h];
  const cx = u.x + u.w / 2;
  const cy = u.y + u.h / 2;
  return clampUnderlay({ ...u, turn: to, x: cx - w / 2, y: cy - h / 2, w, h });
}

/**
 * Where a scan lands when it is dropped: the biggest rectangle of its own shape that fits the page.
 *
 * The aspect ratio is kept, and that is the whole reason this is not two lines inline. Calibration
 * scales the picture by one number about one point, so an underlay that arrives stretched can never
 * be un-stretched — the walls along one axis would come out right and the walls along the other
 * would stay wrong, by a factor nothing on the page reveals. Landing it at the page's own aspect
 * would do exactly that to every photograph that is not the shape of the canvas.
 */
export function fitUnderlay(plan: Floorplan, aspect: number): Underlay {
  const wide = Number.isFinite(aspect) && aspect > 0 ? aspect : 1;
  const w = Math.min(plan.w, plan.h * wide);
  const h = w / wide;
  return {
    x: (plan.w - w) / 2, y: (plan.h - h) / 2,
    w: fit(w, UNDERLAY_MIN, MAX_PLAN), h: fit(h, UNDERLAY_MIN, MAX_PLAN),
    fade: UNDERLAY_FADE,
  };
}

/**
 * Two points on the picture whose real distance you know → the picture at its real size.
 *
 * Scaled about `a`, so the point somebody clicked first does not move. That matters more than it
 * sounds: the natural thing to click first is a corner already lined up with a wall, and scaling
 * about the centre would slide it away and make the second half of the job a drag as well as a
 * calibration.
 *
 * Isotropic, one factor for both axes, which is what keeps `fitUnderlay`'s aspect ratio true for
 * the life of the picture. `turn` is untouched: rotating about the box's own centre and scaling
 * about a point commute, so a sideways photograph calibrates exactly like an upright one.
 *
 * Answers `null` rather than throwing for the two degenerate cases — the same point clicked twice,
 * and a distance of zero — because both are things a person does with a pointer and neither is an
 * error worth a dialog.
 *
 * The factor is capped, not the sides, and that distinction is the whole of it. `clampUnderlay`
 * bounds `w` and `h` at `MAX_PLAN` independently, so a scale that takes the picture past the page
 * squashes it to a square: a 3:1 scan calibrated by somebody who typed 20 m where they meant 2 came
 * back 60 × 60, aspect 1.000, and said "Trace away". Scaling is one number for both axes precisely
 * so that the aspect can never move, and no second calibration can put it back — the only way out
 * is Remove and drop it again. Capping `k` keeps the shape and lets the caller say the scale was
 * capped, which is a sentence somebody can act on; `clampUnderlay`'s per-axis fit stays as the
 * last-resort guard for a hand-written document.
 */
export function calibrate(
  u: Underlay, a: PlanPoint, b: PlanPoint, metres: number,
): Underlay | null {
  const span = Math.hypot(b.x - a.x, b.y - a.y);
  if (!(span > 1e-6) || !Number.isFinite(metres) || metres <= 0) return null;
  const k = Math.min(metres / span, MAX_PLAN / u.w, MAX_PLAN / u.h);
  return clampUnderlay({
    ...u,
    x: a.x + (u.x - a.x) * k,
    y: a.y + (u.y - a.y) * k,
    w: u.w * k,
    h: u.h * k,
  });
}

/* ------------------------------------------------------------------ the check */

/**
 * Run by `npm run check`. Lives in the module rather than in `plan.check.ts` because
 * `tsconfig.json` excludes `src/lib/*.check.ts` from the build — assertions written in the runner
 * are never seen by `tsc`, so a check that no longer compiles would pass silently.
 */
export function check(): string {
  const ok = (c: boolean, why: string) => {
    if (!c) throw new Error(why);
  };
  const close = (a: number, b: number) => Math.abs(a - b) < 1e-9;
  const box: PlanRoom = {
    id: "r1", name: "Kitchen", shape: "l", x: 1, y: 2, w: 4, h: 3,
    cut: { w: 0.5, h: 0.5 }, turn: 0,
  };

  const l = polygon(box);
  ok(l.length === 6, `an L is six corners, not ${l.length}`);
  ok(close(area(l), 9), `a 4×3 L bitten in half is 9 m², not ${area(l)}`);
  ok(polygon({ ...box, shape: "rect" }).length === 4, "a rectangle grew a corner");
  ok(close(area(polygon({ ...box, shape: "rect" })), 12), "a 4×3 rectangle is 12 m²");
  ok(polygon({ ...box, shape: "u" }).length === 8, "a U is eight corners");

  // The asymmetry in `quarter`: turn 1 reads `h` and turn 3 reads `w`. Get it wrong and the area
  // survives while the outline walks off the box, which is the failure that looks like a room
  // jumping when somebody drags a resize handle rather than like a broken rotation.
  const turned = polygon({ ...box, turn: 1 });
  ok(close(area(turned), 9), "a quarter turn changed how big the room is");
  ok(
    turned.every(
      (p) =>
        p.x >= box.x - 1e-9 && p.x <= box.x + box.w + 1e-9 &&
        p.y >= box.y - 1e-9 && p.y <= box.y + box.h + 1e-9,
    ),
    "a quarter-turned room left the box its own w/h describe",
  );
  ok(close(area(polygon({ ...box, turn: 3 })), 9), "three quarters changed how big the room is");

  // The label sits somewhere solid. A U's box centre is in the slot, so this is the case that
  // proves `contains` and `deepest` are both doing something.
  const u = { ...box, shape: "u" as const };
  ok(contains(polygon(u), label(u)), "a U's label landed in its own slot");
  ok(contains(polygon(box), label(box)), "an L's label landed in the bite");

  ok(round(1.23456789) === 1.2346, "round is four decimals, a tenth of a millimetre");
  ok(round(0.05 * 3) === 0.15, "float noise survived rounding");

  // Four devices in the smallest room core will accept. The dots used to be laid out by
  // dividing the box by the inset, which throws them through the wall on a box this size.
  const small = { x: 0, y: 0, w: 1, h: 1 };
  const dots = [0, 1, 2, 3].map((i) => defaultDevice(small, i, 4));
  ok(
    dots.every((d) => d.x > small.x && d.x < small.x + small.w && d.y > small.y && d.y < small.y + small.h),
    `a device landed outside a 1 m room: ${JSON.stringify(dots)}`,
  );
  ok(new Set(dots.map((d) => `${d.x},${d.y}`)).size === 4, "two devices on the same spot");
  // And the box the clamp is there for: narrower than the inset it subtracts, so the cell width
  // comes out negative and the row is laid out right to left, through the wall it started at.
  const pinched = [0, 1].map((i) => defaultDevice({ x: 0, y: 0, w: 0.4, h: 0.4 }, i, 4));
  ok(pinched[1].x > pinched[0].x, "a pinched room laid its devices out backwards");

  // Every bound core states, against a room built to break all of them at once. This is the
  // assertion that stands for "a PUT can never be refused for anything a gesture caused".
  const wild = clampRoom(
    { id: "r2", name: "", shape: "rect", x: -40, y: 1e9, w: 900, h: NaN, cut: { w: 0, h: 0 }, turn: 7 },
  );
  ok(Number.isFinite(wild.x) && Number.isFinite(wild.y), "core refuses a coordinate that is not a number");
  ok(wild.w >= MIN_ROOM && wild.w <= MAX_PLAN, `width ${wild.w} is outside what core accepts`);
  ok(wild.h >= MIN_ROOM && wild.h <= MAX_PLAN, `height ${wild.h} is outside what core accepts`);
  ok(wild.cut.w >= CUT_MIN && wild.cut.h >= CUT_MIN, "core validates a rectangle's cut too");
  ok(wild.turn <= 3, "there are four quarters");
  // A rectangle emits the default rather than a clamped zero: 0.1 is a bite nobody chose, and it
  // becomes visible the moment somebody switches the shape to an L.
  ok(
    wild.cut.w === DEFAULT_CUT.w && wild.cut.h === DEFAULT_CUT.h,
    "a rectangle did not emit DEFAULT_CUT",
  );

  const hole = clampItem(
    { id: "i1", kind: "void", x: 1, y: 1, w: 1, h: 1, turn: 0, steps: 13, going: "up",
      stair: "l", landing: 0.9 },
  );
  ok(hole.stair === "straight", "core refuses a shape on anything that is not stairs");
  ok((hole.landing ?? 0) <= LANDING_MAX, "a landing outside 0.2–0.8 is not a turn");

  const door = clampOpening(
    { id: "o1", kind: "door", x: 1, y: 1, width: 0.9, along: "h", height: 1.1 },
  );
  ok(door.height === 0, "core refuses a height on anything but a half wall");

  // A move is a move. This clamp used to hold a room inside the page by shrinking it, so dragging
  // one to the right edge of a 10.4 m canvas took 2.6 m off its width and dragging it back did not
  // give them back — the size a person set, destroyed by the commonest gesture on the page, with
  // one Ctrl-Z to notice it in.
  const moved = clampRoom({ ...box, shape: "rect", x: 9, y: 6 });
  ok(moved.w === box.w && moved.h === box.h, `a move resized a room to ${moved.w}×${moved.h}`);
  ok(moved.x === 9 && moved.y === 6, "a move did not move the room");

  // Deleting a floor somebody had arranged a room on used to make the document unsaveable, with
  // no gesture left that could fix it.
  const orphaned = clampPlan({
    w: 10.4, h: 7.3, wall: 0.2,
    storeys: [{ ...ground(), id: "1", name: "First", level: 1 }],
    placement: { rooms: { 3: { storey: "gone", x: 1, y: 1, w: 4, h: 3 } }, devices: {} },
  });
  ok(orphaned.placement.rooms[3].storey === "1", "an arrangement kept a storey nobody drew");
  ok(clampPlan({ ...orphaned, storeys: [] }).storeys.length === 1, "a building needs a floor");

  // And the other half of the same wedge: an arrangement left on the ground floor after its shape
  // was drawn upstairs. Core names it — "arranged on storey `0` but its shape is drawn on `1`" —
  // and refuses the whole document every time, for as long as the tab stays open.
  const moved3 = clampPlan({
    w: 10.4, h: 7.3, wall: 0.2,
    storeys: [
      { ...ground() },
      { ...ground(), id: "1", name: "First", level: 1, rooms: [{ ...box, roomId: 3 }] },
    ],
    placement: { rooms: { 3: { storey: "0", x: 1, y: 1, w: 4, h: 3 } }, devices: {} },
  });
  ok(
    moved3.placement.rooms[3].storey === "1",
    `an arrangement stayed on ${moved3.placement.rooms[3].storey} while its shape moved to 1`,
  );

  // The open plan, which is what the capture button on the lighting layer has to name before it
  // is pressed. Three rooms in a row: an archway between the first two, a door between the first
  // and the third. Core widens across the archway and not across the door, and getting that
  // backwards means a button that promises to keep half of what somebody is looking at.
  const terrace: Storey = {
    ...ground(),
    rooms: [
      { ...box, id: "r1", shape: "rect", x: 1, y: 1, w: 4, h: 3 },
      { ...box, id: "r2", shape: "rect", x: 5, y: 1, w: 4, h: 3 },
      { ...box, id: "r3", shape: "rect", x: 1, y: 4, w: 4, h: 2 },
    ],
    openings: [
      { id: "o1", kind: "archway", x: 5, y: 2.5, width: 1.6, along: "v" },
      { id: "o2", kind: "door", x: 3, y: 4, width: 0.9, along: "h" },
    ],
  };
  ok(JSON.stringify(openSpace(terrace, 0.2, "r1")) === JSON.stringify(["r1", "r2"]),
     `an archway did not make one space: ${JSON.stringify(openSpace(terrace, 0.2, "r1"))}`);
  ok(!openSpace(terrace, 0.2, "r1").includes("r3"), "a door widened a capture across it");
  ok(JSON.stringify(openSpace(terrace, 0.2, "r3")) === JSON.stringify(["r3"]),
     "a room with only a door to its neighbour was widened");
  // Transitive, which is the half a single pass would get wrong: r3 reaches r2 only through r1.
  const run: Storey = {
    ...terrace,
    openings: [terrace.openings[0], { id: "o2", kind: "halfwall", x: 3, y: 4, width: 1.6, along: "h" }],
  };
  ok(JSON.stringify(openSpace(run, 0.2, "r3")) === JSON.stringify(["r1", "r2", "r3"]),
     `a half wall two rooms away did not join the space: ${JSON.stringify(openSpace(run, 0.2, "r3"))}`);

  /* --------------------------------------------------------------- the scan you trace over */

  const page: Floorplan = {
    w: 10, h: 8, wall: 0.2, storeys: [ground()], placement: { rooms: {}, devices: {} },
  };

  // A wide photograph on a page that is not as wide keeps its own shape. Landing it at the page's
  // aspect would stretch it, and one scale factor can never un-stretch it afterwards.
  const wide = fitUnderlay(page, 2);
  ok(close(wide.w / wide.h, 2), `a 2:1 scan landed at ${wide.w / wide.h}:1`);
  ok(wide.w <= 10 + 1e-9 && wide.h <= 8 + 1e-9, "a scan landed off the page");
  ok(close(wide.x + wide.w / 2, 5) && close(wide.y + wide.h / 2, 4), "a scan landed off centre");
  ok(close(fitUnderlay(page, 0.25).h, 8), "a tall scan did not fill the page's height");

  // Two points 2 m apart on the drawing that are really 4 m apart: everything doubles about the
  // first point, and the first point does not move.
  const a = { x: 2, y: 2 };
  const scaled = calibrate({ x: 1, y: 1, w: 4, h: 3, fade: 0.35 }, a, { x: 4, y: 2 }, 4);
  ok(scaled != null, "a calibration over a 2 m span was refused");
  ok(close(scaled!.w, 8) && close(scaled!.h, 6), `a 2× calibration gave ${scaled!.w}×${scaled!.h}`);
  ok(close(scaled!.x, 0) && close(scaled!.y, 0), "the anchor point moved during a calibration");
  ok(close(scaled!.w / scaled!.h, 4 / 3), "a calibration changed the aspect ratio");
  ok(scaled!.fade === 0.35, "a calibration lost the fade");
  // The two things a pointer does that are not calibrations: one click counted twice, and a typo.
  ok(calibrate(scaled!, a, a, 4) === null, "the same point twice was taken as a span");
  ok(calibrate(scaled!, a, { x: 4, y: 2 }, 0) === null, "a real distance of zero was accepted");
  // And the typo that is a real number: 20 m typed where 2 m was meant, on a 3:1 scan. The factor
  // is capped, not the sides — clamping w and h separately squashes it to a square, which is the
  // one distortion nothing on this page can undo.
  const far = calibrate(fitUnderlay(page, 3), { x: 1, y: 1 }, { x: 1.4, y: 1 }, 20)!;
  ok(close(far.w / far.h, 3), `a calibration past the page changed the aspect to ${far.w / far.h}`);
  ok(far.w <= MAX_PLAN + 1e-9 && far.h <= MAX_PLAN + 1e-9, "a capped calibration still left the page");

  // A quarter turn transposes the box, because `w`/`h` are the rectangle on the page and the drawing
  // board lays the picture out in the transpose of it. Writing `turn` alone stretches the scan by
  // the square of its aspect, and no later calibration can take that out.
  const upright = fitUnderlay(page, 1.5);
  const sideways = turnUnderlay(upright, 1);
  ok(close(sideways.w / sideways.h, upright.h / upright.w),
     `a quarter turn gave ${sideways.w}×${sideways.h} from ${upright.w}×${upright.h}`);
  ok(close(sideways.x + sideways.w / 2, upright.x + upright.w / 2)
     && close(sideways.y + sideways.h / 2, upright.y + upright.h / 2),
     "a turn moved the scan off its own centre");
  ok(close(turnUnderlay(sideways, 3).w, sideways.w), "an odd turn to another odd turn transposed");
  ok(close(turnUnderlay(sideways, 0).w, upright.w), "turning back did not restore the box");

  // `clampPlan` rebuilds the document field by field, so the scan has to be carried deliberately —
  // and left out entirely when there is none, or every byte-equality test on both sides fails.
  ok(!("underlay" in clampPlan(page)), "a plan with nothing to trace over grew an underlay key");
  const traced = clampPlan({ ...page, underlay: { x: 0, y: 0, w: 9, h: 6, turn: 5, fade: 0.01 } });
  ok(traced.underlay?.turn === 1, `turn 5 clamped to ${traced.underlay?.turn}, not 1`);
  ok(traced.underlay?.fade === UNDERLAY_FADE_MIN, "a scan was left invisible");
  ok(clampUnderlay({ x: 0, y: 0, w: 0, h: 0 }).w === UNDERLAY_MIN, "a scan collapsed to nothing");
  ok(!("turn" in clampUnderlay({ x: 0, y: 0, w: 9, h: 6 })), "an unrotated scan grew a turn key");

  /* --------------------------------------------------------------- what a device reaches */

  const at = { x: 5, y: 5 };
  ok(reach(at) === null, "a device nobody has posed drew a coverage");
  ok(reach({ ...at, coverage: { kind: "omni", range: 0, beam_deg: 100 } }) === null,
     "a range of nothing drew a disc of ink over the fixture");
  // Two arcs, not one: `A` cannot close a full turn, so a one-arc circle renders as nothing.
  const disc = reach({ ...at, coverage: { kind: "omni", range: 3, beam_deg: 100 } })!;
  ok((disc.match(/A /g) ?? []).length === 2, `an omni coverage drew ${disc}`);
  ok(disc.startsWith("M 2 5 "), `an omni coverage started at ${disc.slice(0, 10)}`);

  // A 90° cone pointed east: from the fixture, out to −45°, round the rim to +45°. Screen y grows
  // downward, so −45° is up and to the right — which is the same sense `Floorplan::covers`
  // measures in, and getting it backwards points every sensor in the house at the wall behind it.
  const east = reach({ ...at, heading_deg: 0, coverage: { kind: "cone", range: 4, beam_deg: 90 } })!;
  const rim = round(5 + Math.cos(Math.PI / 4) * 4);
  ok(east.startsWith("M 5 5 L "), `a cone did not start at the fixture: ${east}`);
  ok(east.includes(`L ${rim} ${round(10 - rim)} `) && east.endsWith(`${rim} ${rim} Z`),
     `a 90° cone pointed east came out as ${east}`);
  ok(east.includes("0 0 1"), "a 90° cone took the long way round the rim");
  ok(reach({ ...at, coverage: { kind: "cone", range: 4, beam_deg: 270 } })!.includes("0 1 1"),
     "a 270° cone drew the 90° wedge behind the device");
  ok((reach({ ...at, coverage: { kind: "cone", range: 4, beam_deg: 360 } })!.match(/A /g) ?? [])
     .length === 2, "a cone widened to a full circle vanished");

  /* --------------------------------------------------------------- and what the clamps keep */

  const posed = { storey: "0", x: 2, y: 2, height: 2.2, heading_deg: 400,
                  coverage: { kind: "cone" as const, range: 400, beam_deg: 0 } };
  const kept = clampPlan({ ...page, placement: { rooms: {}, devices: { 7: posed } } })
    .placement.devices[7];
  // The regression this is really here for: a placement is not a point any more, and rebuilding
  // one as `{storey, x, y}` silently deletes the pose the world-model fold brought across.
  ok(kept.height === 2.2, `a mounting height did not survive a clamp: ${JSON.stringify(kept)}`);
  ok(kept.heading_deg === 40, `400° should be 40°, got ${kept.heading_deg}`);
  ok(kept.coverage?.range === MAX_PLAN && kept.coverage.beam_deg === COVERAGE_BEAM,
     `a nonsense coverage was not brought into range: ${JSON.stringify(kept.coverage)}`);
  const bare = clampPlan({ ...page, placement: { rooms: {}, devices: { 7: { storey: "0", ...at } } } })
    .placement.devices[7];
  ok(!("height" in bare) && !("coverage" in bare), "an unposed dot grew keys core leaves out");

  // A ceiling is what a mounting height means anything against, so it comes down with it.
  const low = clampPlan({
    ...page,
    storeys: [{ ...ground(), ceiling_height: 2 }],
    placement: { rooms: {}, devices: { 7: posed } },
  });
  ok(low.placement.devices[7].height === 2, "a device stayed above the ceiling it is mounted on");
  ok(clampStorey({ ...ground(), ceiling_height: 99 }).ceiling_height === CEILING_MAX,
     "a ceiling out of range was not brought back");
  ok(clampStorey(ground()).ceiling_height === undefined, "an unmeasured floor grew a ceiling");

  // Furniture is the one item core refuses for having no name.
  const sofa: PlanItem = { id: "i1", kind: "furniture", x: 1, y: 1, w: 2, h: 0.9, turn: 0,
                           steps: 0, going: "up" };
  ok(clampItem(sofa).name === "Furniture", "an unnamed sofa would have been refused whole");
  ok(clampItem({ ...sofa, name: "Sofa" }).name === "Sofa", "a named sofa was renamed");

  return "plan ok";
}
