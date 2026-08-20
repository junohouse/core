/**
 * A drawing somebody was handed, read into rooms they can look at before any of it is theirs.
 *
 * Three kinds of file arrive here — an ASCII DXF out of a CAD tool, a plan exported from this
 * system, and a room capture from a scanning app — and all three do the same job: produce
 * **candidates**. Nothing in this module writes a plan, and that is not caution for its own sake.
 *
 * ## Why a DXF reader is shaped like this
 *
 * A DXF is polyline soup: layers, blocks, hatches, dimension chains, text and a title block, in
 * millimeters about an arbitrary origin, with two lines per wall and no centerlines. Core's model
 * is a box plus a fractional bite plus a quarter turn. Getting from one to the other is not
 * parsing, it is shape recognition — deciding which closed regions are rooms, which are furniture,
 * and squaring off every wall that is 0.4° out. It will sometimes be wrong, and it will be wrong in
 * a way that produces a plausible-looking plan: a wall recovered slightly off becomes a wrong
 * adjacency, which decides what "here" means for a voice command and which rooms a captured scene
 * covers. There is nothing in the document that would look wrong afterwards.
 *
 * So the recognizer is allowed to be wrong, and is not allowed to be quiet about it. Every count it
 * can report, it reports: how many segments were squared and by how much, how many closed regions
 * fitted no parametric outline, what was left behind. The output is drawn over the drawing and
 * committed by a person pressing a button, never by this module.
 *
 * ## Hand-rolled, not `dxf-parser`
 *
 * Measured before deciding, which is what the plan asked for. The ASCII format is pairs of lines —
 * an integer group code, then its value — and the six entity types worth reading (`LINE`,
 * `LWPOLYLINE`, `POLYLINE`/`VERTEX`, `ARC`, `CIRCLE`, `INSERT`) plus `$INSUNITS` and the layer
 * names come to 173 lines of it, below — counted, against the 250 that was the line for taking a
 * dependency instead. `dxf-parser` is several thousand lines modelling the whole
 * object graph — entity handles, extrusion directions, xdata, object reactors — none of which
 * survives the trip through a bounding box and a quarter turn, and all of which would be the first
 * npm dependency in this app that is not React, Monaco or a Radix primitive. A dependency is worth
 * having when it knows something we do not; this one knows the parts we throw away.
 *
 * ponytail: closed regions only, found by walking the faces of the welded segment graph. Wall
 * centerlines are not recovered from double-line walls. Such a layer encloses each room twice — once
 * inside the outer faces, once inside the inner — and both loops fit, so the outer one is dropped as
 * "a region with another inside it" and counted in the panel, leaving the room the size of its floor
 * rather than the size of its box: a few centimeters per wall, and visible in the preview. Match
 * offset pairs and take their midline the day somebody imports a drawing where that matters and can
 * point at the wall.
 */

import type { Floorplan, PlanItem, PlanOpening, PlanPoint, PlanRoom, PlanShape, Storey } from "../api";
import {
  CUT_MAX, CUT_MIN, DEFAULT_CUT, MAX_PLAN, MIN_ROOM, clampItem, clampOpening, clampRoom, ground,
  polygon, round,
} from "./plan.ts";

/* ------------------------------------------------------------------ what an import produces */

/**
 * One floor's worth of drawing, proposed.
 *
 * Ids are local to the candidate and are replaced when it is accepted — ids have to be unique
 * across the whole document and this module cannot see the document. The counts are the honest
 * half: a recognizer that reports only what it managed is a recognizer nobody can check.
 */
export type Candidate = {
  rooms: PlanRoom[];
  openings: PlanOpening[];
  items: PlanItem[];
  /** What could not be carried across, in words, for the panel to pass on. */
  notes: string[];
  /** Closed regions the size of a room that matched no `rect`/`l`/`u`/`t` outline. Reported, never
   *  approximated into the nearest rectangle — an approximated wall is the failure this whole
   *  design is arranged around. */
  unfitted: number;
  /** How many wall segments were turned to the axis, and the worst of them in degrees. */
  squared: number;
  worst: number;
};

const empty = (): Candidate =>
  ({ rooms: [], openings: [], items: [], notes: [], unfitted: 0, squared: 0, worst: 0 });

/** Everything lands this far off the origin, so a dimension chain has somewhere to hang and the
 *  first wall is grabbable at both ends rather than flush against the edge of the page. */
const MARGIN = 0.5;

/* ------------------------------------------------------------------ the DXF reader */

const BINARY = "that is a binary DXF. Open it in the CAD tool and save as ASCII DXF — in AutoCAD, "
  + "Save As › AutoCAD DXF with ASCII picked; in most others it is a checkbox in the export dialog.";
const DWG = "that is a DWG, which is AutoCAD's own binary format and different for every release. "
  + "Save as ASCII DXF instead.";
/** Past this a browser tab reading a text file pair by pair stops being pleasant. A whole-building
 *  drawing with the furniture, the services and the title block in it is well past it, and the
 *  answer to that file is not a bigger parser. */
const MAX_LINES = 400_000;
const TOO_BIG = "that DXF is bigger than this can read in a tab. Export just the floor-plan layers, "
  + "or export the page as a PNG and trace over it — the scan path below takes anything.";

/** One entity, as the codes it arrived with. Kept flat and dumb: which codes mean what depends on
 *  the entity type, and reading them into a shape here would mean the type switch happening twice. */
type Raw = {
  type: string;
  layer: string;
  xs: number[]; ys: number[];
  x2: number[]; y2: number[];
  flag: number;
  radius: number; a0: number; a1: number;
  name: string; sx: number; sy: number; rot: number;
};

const fresh = (type: string): Raw => ({
  type, layer: "0", xs: [], ys: [], x2: [], y2: [], flag: 0,
  radius: 0, a0: 0, a1: 0, name: "", sx: 1, sy: 1, rot: 0,
});

/** A run of points off one entity, already in the drawing's own units. `closed` is what makes a
 *  region rather than a wall: a closed polyline is a room somebody outlined, an open one is a run
 *  of walls whose loops have to be found. */
export type Piece = { layer: string; points: PlanPoint[]; closed: boolean };

export type Dxf = {
  /** `$INSUNITS`, or null when the file does not say — which is common and is exactly the failure
   *  worth being loud about, because getting it wrong is silent and the plan is simply the wrong
   *  size. */
  units: number | null;
  pieces: Piece[];
  /** Every layer with something drawable on it, most-used first. Picking the wall layer is most of
   *  the recognition, so this list is the main control on the panel. */
  layers: { name: string; count: number }[];
  /** Blocks that could not be expanded — an `INSERT` naming a block the file does not define, which
   *  is what an xref looks like from here. */
  missing: number;
};

/** Codes whose value is a number. Anything else is text and must not go through `Number`, or a
 *  layer called "12" and a layer called "12 " become the same layer by accident. */
const NUMERIC = new Set([10, 20, 11, 21, 40, 41, 42, 50, 51, 70, 90]);

function take(e: Raw, code: number, value: string) {
  if (!NUMERIC.has(code)) {
    if (code === 8) e.layer = value;
    if (code === 2) e.name = value;
    return;
  }
  const n = Number(value);
  if (!Number.isFinite(n)) return;
  switch (code) {
    case 10: e.xs.push(n); break;
    case 20: e.ys.push(n); break;
    case 11: e.x2.push(n); break;
    case 21: e.y2.push(n); break;
    case 70: e.flag = n; break;
    // 40 is a radius on an arc and a start width on a polyline vertex; 50 is an arc's start angle
    // and an insert's rotation. The same number means different things to different entities, which
    // is why the type is tested here rather than the code being read once for everything.
    case 40: if (e.type === "ARC" || e.type === "CIRCLE") e.radius = n; break;
    case 41: if (e.type === "INSERT") e.sx = n; break;
    case 42: if (e.type === "INSERT") e.sy = n; break;
    case 50: if (e.type === "INSERT") e.rot = n; else e.a0 = n; break;
    case 51: e.a1 = n; break;
  }
}

/** Where a block's contents land: its own coordinates, moved off its base point, scaled, turned and
 *  put down at the insertion point. Composed as functions rather than as a matrix because it nests
 *  — a block inside a block — and two lines of composition is less than a matrix type. */
type Place = (p: PlanPoint) => PlanPoint;
const HERE: Place = (p) => p;

/** How deep an `INSERT` chain is followed. Blocks nest legitimately, but a file that references
 *  itself would otherwise hang the tab, and nothing architectural is five blocks deep. */
const NESTING = 4;

const arcPoints = (cx: number, cy: number, r: number, from: number, to: number): PlanPoint[] => {
  let sweep = ((to - from) % 360 + 360) % 360;
  if (sweep < 1e-9) sweep = 360;
  // A sixteenth of a turn per segment. Fine enough that a curved wall reads as curved in the
  // preview, coarse enough that a drawing full of arcs does not become a hundred thousand points —
  // and none of these survives squaring anyway, which is the point the count in the panel makes.
  const n = Math.max(2, Math.ceil(sweep / 15));
  const out: PlanPoint[] = [];
  for (let i = 0; i <= n; i++) {
    const a = ((from + (sweep * i) / n) * Math.PI) / 180;
    out.push({ x: cx + r * Math.cos(a), y: cy + r * Math.sin(a) });
  }
  return out;
};

/** Raw entities → runs of points, with blocks expanded in place. */
function pieces(
  raws: Raw[], blocks: Map<string, { base: PlanPoint; raws: Raw[] }>, at: Place, depth: number,
  out: Piece[], miss: { n: number },
) {
  for (let i = 0; i < raws.length; i++) {
    const e = raws[i];
    const put = (points: PlanPoint[], closed: boolean) => {
      if (points.length >= 2) out.push({ layer: e.layer, points: points.map(at), closed });
    };
    const first = { x: e.xs[0] ?? 0, y: e.ys[0] ?? 0 };
    switch (e.type) {
      case "LINE":
        put([first, { x: e.x2[0] ?? 0, y: e.y2[0] ?? 0 }], false);
        break;
      case "LWPOLYLINE":
        put(e.xs.map((x, k) => ({ x, y: e.ys[k] ?? 0 })), (e.flag & 1) === 1);
        break;
      case "POLYLINE": {
        // The old-style polyline keeps its vertices in entities of their own that follow it, up to
        // a SEQEND. They are consumed here rather than skipped in the switch, so a VERTEX that
        // somehow arrives without its polyline is ignored rather than becoming a point run of one.
        const pts: PlanPoint[] = [];
        let j = i + 1;
        while (j < raws.length && raws[j].type === "VERTEX") {
          pts.push({ x: raws[j].xs[0] ?? 0, y: raws[j].ys[0] ?? 0 });
          j++;
        }
        i = j - 1;
        put(pts, (e.flag & 1) === 1);
        break;
      }
      case "ARC":
        put(arcPoints(first.x, first.y, e.radius, e.a0, e.a1), false);
        break;
      case "CIRCLE":
        put(arcPoints(first.x, first.y, e.radius, 0, 360), true);
        break;
      case "INSERT": {
        const block = blocks.get(e.name);
        if (!block || depth >= NESTING) { miss.n++; break; }
        const rad = ((e.rot || 0) * Math.PI) / 180;
        const [c, s] = [Math.cos(rad), Math.sin(rad)];
        const [sx, sy] = [e.sx || 1, e.sy || 1];
        const inner: Place = (p) => {
          const x = (p.x - block.base.x) * sx;
          const y = (p.y - block.base.y) * sy;
          return at({ x: first.x + x * c - y * s, y: first.y + x * s + y * c });
        };
        pieces(block.raws, blocks, inner, depth + 1, out, miss);
        break;
      }
      default:
        break;
    }
  }
}

/**
 * An ASCII DXF, read.
 *
 * Throws with a sentence somebody can act on rather than answering null. Every refusal here is
 * about the file being a different format than the one asked for, and "nothing happened" is the
 * answer that wastes the most of somebody's afternoon.
 */
export function readDxf(text: string): Dxf {
  if (text.startsWith("AutoCAD Binary DXF")) throw new Error(BINARY);
  if (/^AC1\d/.test(text)) throw new Error(DWG);
  const lines = text.replace(/\s+$/, "").split(/\r\n|\r|\n/);
  if (lines.length > MAX_LINES) throw new Error(TOO_BIG);

  let section = "";
  let naming = false;
  let header = "";
  let units: number | null = null;
  const flat: Raw[] = [];
  const blocks = new Map<string, { base: PlanPoint; raws: Raw[] }>();
  let into = flat;
  let cur: Raw | null = null;

  const flush = () => {
    if (!cur) return;
    // A BLOCK is not an entity, it is the header of a list of them — so finishing one opens a
    // block and points everything that follows at it, until the ENDBLK below closes it again.
    if (cur.type === "BLOCK") {
      const opened = { base: { x: cur.xs[0] ?? 0, y: cur.ys[0] ?? 0 }, raws: [] as Raw[] };
      blocks.set(cur.name, opened);
      into = opened.raws;
    } else {
      into.push(cur);
    }
    cur = null;
  };

  for (let i = 0; i + 1 < lines.length; i += 2) {
    const code = Number(lines[i].trim());
    const value = lines[i + 1].trim();
    // A file whose codes are not numbers is not a DXF at all, or is one that has lost its pairing
    // somewhere — and a reader that carries on past that produces a plan out of nothing.
    if (!Number.isFinite(code)) throw new Error("that is not an ASCII DXF — its group codes do not read as numbers.");
    if (code === 0) {
      flush();
      if (value === "EOF") break;
      if (value === "SECTION") { naming = true; continue; }
      if (value === "ENDSEC") { section = ""; into = flat; continue; }
      if (value === "ENDBLK") { into = flat; continue; }
      if (section === "ENTITIES" || section === "BLOCKS") cur = fresh(value);
      continue;
    }
    if (naming && code === 2) { section = value; naming = false; continue; }
    if (section === "HEADER") {
      if (code === 9) header = value;
      else if (header === "$INSUNITS" && code === 70) { units = Number(value); header = ""; }
      continue;
    }
    if (cur) take(cur, code, value);
  }
  flush();

  const out: Piece[] = [];
  const miss = { n: 0 };
  pieces(flat, blocks, HERE, 0, out, miss);
  if (out.length === 0) throw new Error("there is nothing drawable in that DXF — no lines, "
    + "polylines, arcs or circles in its entities section.");

  const counted = new Map<string, number>();
  for (const p of out) counted.set(p.layer, (counted.get(p.layer) ?? 0) + 1);
  const layers = [...counted].map(([name, count]) => ({ name, count }))
    .sort((a, b) => b.count - a.count || a.name.localeCompare(b.name));

  return { units, pieces: out, layers, missing: miss.n };
}

/* ------------------------------------------------------------------ how big a drawing unit is */

/** The `$INSUNITS` values that name a length this app can use. The rest — miles, microns, parsecs,
 *  and the code AutoCAD writes for "unitless" — are not lengths anybody draws a house in. */
const INSUNITS: Record<number, string> = { 1: "in", 2: "ft", 4: "mm", 5: "cm", 6: "m" };

/** Every unit the panel offers, and what one of them is in meters. The list is short on purpose:
 *  these are the five a floor plan is ever drawn in. */
export const UNITS: { id: string; label: string; meters: number }[] = [
  { id: "mm", label: "Millimeters", meters: 0.001 },
  { id: "cm", label: "Centimeters", meters: 0.01 },
  { id: "m", label: "Meters", meters: 1 },
  { id: "in", label: "Inches", meters: 0.0254 },
  { id: "ft", label: "Feet", meters: 0.3048 },
];

/**
 * Which unit the drawing is in, and how sure that is.
 *
 * The single most likely way an import goes wrong, and the only one that is completely silent: a
 * plan read as meters when it was drawn in millimeters is a house 300 m across, and one read the
 * other way is a house you could post. So the file's own answer is used when it gives one, the
 * extents are used when it does not, and either way the panel shows the choice as a control the
 * person can change rather than as a fact.
 */
export function guessUnit(dxf: Dxf): { id: string; why: string } {
  const said = INSUNITS[dxf.units ?? 0];
  if (said) return { id: said, why: "the file says so ($INSUNITS)" };
  // Per axis, and the larger of the two. A single min/max across x and y pooled together measures
  // the distance from the drawing's origin rather than the size of the drawing, and a DXF's origin
  // is as often a survey coordinate as a corner of the building — so an 8 m room drawn in meters at
  // (512340, 187650) read as 324,698 across and was answered "millimeters", which makes it 8 mm,
  // welds every corner into one, and reports the failure as a layer problem.
  let loX = Infinity;
  let hiX = -Infinity;
  let loY = Infinity;
  let hiY = -Infinity;
  for (const p of dxf.pieces) for (const q of p.points) {
    loX = Math.min(loX, q.x);
    hiX = Math.max(hiX, q.x);
    loY = Math.min(loY, q.y);
    hiY = Math.max(hiY, q.y);
  }
  const span = Math.max(hiX - loX, hiY - loY);
  // A house is somewhere between 5 and 30 m across. That is 5,000–30,000 in millimeters and
  // 500–3,000 in centimeters, and the three ranges do not overlap — which is the whole reason a
  // guess off the extents is worth making at all. Feet and inches overlap centimeters and cannot
  // be guessed apart from it, so they are only ever picked by hand.
  const id = span >= 2000 ? "mm" : span >= 200 ? "cm" : "m";
  return { id, why: `the file does not say; ${Math.round(span)} across reads as ${id}` };
}

export const metersPer = (id: string) => UNITS.find((u) => u.id === id)?.meters ?? 1;

/* ------------------------------------------------------------------ squaring, welding, faces */

type Seg = { a: PlanPoint; b: PlanPoint };

/**
 * Every segment on the chosen layers, in meters, turned to the nearest axis where it is close
 * enough and dropped where it is not.
 *
 * Squaring is not tidying. Every shape in core's model is axis-aligned by construction — that is
 * what lets an opening sit on a wall and two rooms share one wall band — so a segment 0.4° out is
 * not a wall this system can hold. Turning it is the only way to import it and the count is the
 * only way anybody finds out it happened, which is why both numbers come back.
 */
function squared(dxf: Dxf, layers: Set<string>, scale: number, tolDeg: number) {
  const segs: Seg[] = [];
  let turned = 0;
  let worst = 0;
  let skew = 0;
  /** The furthest any one end was moved to put a wall on the axis. It is what the corners then have
   *  to be allowed to meet across — see `regions`. */
  let moved = 0;
  for (const piece of dxf.pieces) {
    if (!layers.has(piece.layer)) continue;
    const pts = piece.points.map((p) => ({ x: p.x * scale, y: p.y * scale }));
    const last = piece.closed ? pts.length : pts.length - 1;
    for (let i = 0; i < last; i++) {
      const a = pts[i];
      const b = pts[(i + 1) % pts.length];
      const dx = b.x - a.x;
      const dy = b.y - a.y;
      if (Math.hypot(dx, dy) < 1e-6) continue;
      const ang = (Math.atan2(dy, dx) * 180) / Math.PI;
      const off = ang - 90 * Math.round(ang / 90);
      if (Math.abs(off) > tolDeg) { skew++; continue; }
      if (Math.abs(off) > 1e-9) {
        turned++;
        worst = Math.max(worst, Math.abs(off));
      }
      // Halfway, so squaring a wall moves both of its ends by the same small amount rather than
      // pinning one end and swinging the other through twice the error.
      const flat = Math.abs(Math.round(ang / 90)) % 2 === 0;
      moved = Math.max(moved, Math.abs(flat ? dy : dx) / 2);
      segs.push(flat
        ? { a: { x: a.x, y: (a.y + b.y) / 2 }, b: { x: b.x, y: (a.y + b.y) / 2 } }
        : { a: { x: (a.x + b.x) / 2, y: a.y }, b: { x: (a.x + b.x) / 2, y: b.y } });
    }
  }
  return { segs, turned, worst, skew, moved };
}

/** How far apart two ends of two walls may be and still be the same corner, at the least. A drawing
 *  where the lines do not quite meet is the ordinary case, not the broken one. */
const WELD = 0.02;

/** And the most, whatever squaring did. Five centimeters is `FIT` below, the drawing's own snap
 *  step, and it is the width of nothing anybody builds. */
const WELD_MAX = 0.05;

/**
 * How far apart corners may be for this drawing, given how far squaring just moved them.
 *
 * Not a constant, and this is the subtle part of the whole recognizer. Turning a wall that was 1.5°
 * off over three meters onto the axis moves each of its ends four centimeters, so a corner that met
 * exactly in the file no longer does — and welding at a fixed two centimeters would leave every
 * loop that squaring had just fixed hanging open, reporting nothing recovered from a drawing that
 * squared perfectly. Allowing the displacement that was applied closes those corners.
 *
 * Capped, and the cap is not a tidy-up. `moved` is the worst *single* segment in the whole drawing,
 * so one unrelated twenty-meter wall 1.9° off square sets a thirty-three-centimeter tolerance for
 * every corner on the layer — and a review found exactly that: two rooms separated by a 0.3 m party
 * wall came back sharing a wall, one of them 4.3 m wide instead of 4.0, with nothing on the panel
 * saying anything had happened. An invented adjacency is what `neighbours()` reports and what a
 * voice command means by "here", and it is the failure this whole module is arranged around; a loop
 * left hanging open is merely a room that is not found, and the counts say so. So the direction to
 * fail in is under-welding, and a long wall squared by more than five centimeters per end is a
 * drawing to fix in CAD or trace over as a picture.
 *
 * ponytail: one tolerance for the whole drawing, clamped. Weld per corner, from the displacement
 * actually applied to the two segments meeting there, the day somebody has a drawing whose loops
 * only close above five centimeters and can point at the corner.
 */
const weldFor = (moved: number) => Math.min(WELD_MAX, Math.max(WELD, moved * 1.05));

/**
 * Segments → a graph with shared corners, and then the closed regions of that graph.
 *
 * The faces are walked the way any planar subdivision is: arriving at a corner along one wall, take
 * the next wall clockwise. Every interior region comes out once, and the outside of the drawing
 * comes out once with the opposite winding, which is how it is told apart and dropped.
 *
 * Two walls that cross rather than stop at each other are split where they cross, whether or not
 * either of them has an end there. That is the overshooting partition, which is how a partition is
 * routinely drawn — five centimeters past the wall it meets, so the CAD tool's own trim has
 * something to bite on — and without the split neither end welds to anything, the shell is never
 * divided, and two rooms come back as one open space with `unfitted` at zero and nothing said. Only
 * the crossing point is added; the T-junction pass below does the rest, because a crossing corner is
 * a corner two walls now share.
 *
 * ponytail: welding is an O(n²) scan over the corners found so far and the T-junction split is
 * O(segments × corners). At plan sizes — hundreds of each — that is microseconds, and the
 * alternative is a spatial index for a loop that runs once per import. Put a grid under `join` the
 * day somebody imports a drawing with tens of thousands of segments in it, which is a drawing they
 * should be exporting less of instead.
 */
function regions(segs: Seg[], weld: number): PlanPoint[][] {
  const nodes: PlanPoint[] = [];
  const join = (p: PlanPoint): number => {
    for (let i = 0; i < nodes.length; i++) {
      if (Math.abs(nodes[i].x - p.x) <= weld && Math.abs(nodes[i].y - p.y) <= weld) return i;
    }
    nodes.push(p);
    return nodes.length - 1;
  };

  const around = new Map<number, number[]>();
  const link = (u: number, v: number) => {
    const at = around.get(u);
    if (!at) around.set(u, [v]);
    else if (!at.includes(v)) at.push(v);
  };
  const ends = segs.map((s) => [join(s.a), join(s.b)] as const);
  // Where two walls cross. Every segment is axis-aligned by the time it gets here — `squared` puts
  // it on an axis or drops it — so a crossing is one comparison per pair rather than a general
  // intersection, and adding the point as a corner is the whole fix: the pass below already splits
  // any segment that a corner sits on. After `ends`, so a crossing landing on an existing corner
  // welds onto it instead of standing a second one beside it.
  const level = segs.filter((s) => s.a.y === s.b.y);
  const upright = segs.filter((s) => s.a.x === s.b.x);
  for (const h of level) {
    const [x0, x1] = h.a.x < h.b.x ? [h.a.x, h.b.x] : [h.b.x, h.a.x];
    for (const v of upright) {
      const [y0, y1] = v.a.y < v.b.y ? [v.a.y, v.b.y] : [v.b.y, v.a.y];
      if (v.a.x > x0 && v.a.x < x1 && h.a.y > y0 && h.a.y < y1) join({ x: v.a.x, y: h.a.y });
    }
  }
  // A wall that another wall runs into halfway along is two walls, and until it is split there is
  // no corner there for a face walk to turn at. This is the ordinary interior partition — every
  // room off a corridor is one — so without it a whole floor comes back as one big region and the
  // rooms in it are never found. Split after welding rather than before, so the T lands on the
  // corner the two walls actually share rather than near it.
  for (const [u, v] of ends) {
    if (u === v) continue;
    const a = nodes[u];
    const b = nodes[v];
    const dx = b.x - a.x;
    const dy = b.y - a.y;
    const len2 = dx * dx + dy * dy;
    const along = [{ i: u, t: 0 }, { i: v, t: 1 }];
    for (let i = 0; i < nodes.length; i++) {
      if (i === u || i === v) continue;
      const p = nodes[i];
      const t = ((p.x - a.x) * dx + (p.y - a.y) * dy) / len2;
      if (t <= 0 || t >= 1) continue;
      if (Math.hypot(p.x - (a.x + dx * t), p.y - (a.y + dy * t)) > weld) continue;
      along.push({ i, t });
    }
    along.sort((m, n) => m.t - n.t);
    for (let k = 0; k + 1 < along.length; k++) {
      if (along[k].i === along[k + 1].i) continue;
      link(along[k].i, along[k + 1].i);
      link(along[k + 1].i, along[k].i);
    }
  }
  // Each corner's walls in order of the direction they leave it, so "the next one clockwise" is one
  // step along this list. Screen coordinates run y downwards, so a growing angle turns clockwise.
  for (const [u, at] of around) {
    at.sort((a, b) =>
      Math.atan2(nodes[a].y - nodes[u].y, nodes[a].x - nodes[u].x)
      - Math.atan2(nodes[b].y - nodes[u].y, nodes[b].x - nodes[u].x));
  }

  const walked = new Set<string>();
  const out: PlanPoint[][] = [];
  for (const [start, at] of around) {
    for (const first of at) {
      if (walked.has(`${start}>${first}`)) continue;
      const ring: number[] = [];
      let u = start;
      let v = first;
      // A guard, not a limit: a graph that has lost its symmetry somewhere would otherwise walk
      // for ever, and no honest face has more corners than the graph has half-edges.
      for (let n = 0; n <= segs.length * 2 + 4; n++) {
        walked.add(`${u}>${v}`);
        ring.push(u);
        const ns = around.get(v) ?? [];
        const k = ns.indexOf(u);
        const w = ns[(k + 1) % ns.length];
        u = v;
        v = w;
        if (u === start && v === first) break;
      }
      // Interior faces come out wound one way and the outside of the whole drawing the other, so
      // the sign of the enclosed area is what tells them apart — no need to know which face is
      // which in advance, or to find the biggest one and hope. Which sign is the inside depends on
      // taking the next wall clockwise above *and* on the page's y running downwards; both are
      // pinned by the two-rooms-sharing-a-wall assertion in `check`, where getting it backwards
      // returns the outline of the pair instead of the pair.
      const pts = ring.map((i) => nodes[i]);
      let twice = 0;
      for (let i = 0; i < pts.length; i++) {
        const a = pts[i];
        const b = pts[(i + 1) % pts.length];
        twice += a.x * b.y - b.x * a.y;
      }
      if (twice < -1e-9 && pts.length >= 4) out.push(pts);
    }
  }
  return out;
}

/* ------------------------------------------------------------------ fitting the model */

/** How far a corner may be from where the model would put it. The drawing's own snap step: closer
 *  than this and no wall anybody builds is different. */
const FIT = 0.05;

const SHAPES: PlanShape[] = ["rect", "l", "u", "t"];

/** Drop the corners that are not corners — a point repeated, or one sitting in the middle of a
 *  straight run, both of which a face walk produces and neither of which the model has a name for. */
function corners(ring: PlanPoint[], tol: number): PlanPoint[] {
  const out: PlanPoint[] = [];
  for (const p of ring) {
    const last = out[out.length - 1];
    if (!last || Math.hypot(last.x - p.x, last.y - p.y) > tol) out.push(p);
  }
  while (out.length > 2
         && Math.hypot(out[0].x - out[out.length - 1].x, out[0].y - out[out.length - 1].y) <= tol) {
    out.pop();
  }
  const kept: PlanPoint[] = [];
  for (let i = 0; i < out.length; i++) {
    const a = out[(i - 1 + out.length) % out.length];
    const b = out[i];
    const c = out[(i + 1) % out.length];
    const cross = (b.x - a.x) * (c.y - b.y) - (b.y - a.y) * (c.x - b.x);
    if (Math.abs(cross) > 1e-9) kept.push(b);
  }
  return kept;
}

/** The same ring, whichever corner it starts at and whichever way round it goes. A face walk has no
 *  reason to start where `polygon` starts. */
function same(a: PlanPoint[], b: PlanPoint[], tol: number): boolean {
  if (a.length !== b.length) return false;
  for (const way of [b, [...b].reverse()]) {
    for (let off = 0; off < way.length; off++) {
      let all = true;
      for (let i = 0; i < a.length && all; i++) {
        const q = way[(i + off) % way.length];
        all = Math.abs(a[i].x - q.x) <= tol && Math.abs(a[i].y - q.y) <= tol;
      }
      if (all) return true;
    }
  }
  return false;
}

/**
 * One closed region → a room in core's own parameters, or nothing at all.
 *
 * Every candidate is **generated and compared** rather than derived: for each shape, each quarter
 * turn and each bite the region's own coordinates could imply, `polygon()` draws what the model
 * would draw and the two outlines are checked corner for corner. That is more arithmetic than
 * sixteen inverse formulas would be and it is worth it — it is drawn by the same function the
 * canvas draws with, so a fit that says yes cannot disagree with what appears on screen. Sixteen
 * formulas would each be a place for the bite to come out mirrored on one quarter turn, which is
 * exactly the kind of thing that survives a code review and fails on a drawing.
 *
 * `null` is a region this model has no shape for — a five-sided room, an off-center U, a wall
 * thickness. The caller counts them and says so. Nothing is rounded into the nearest rectangle.
 */
export function fitRoom(ring: PlanPoint[], tol = FIT): Omit<PlanRoom, "id" | "name"> | null {
  const pts = corners(ring, tol);
  if (pts.length < 4 || pts.length > 8) return null;
  const xs = [...new Set(pts.map((p) => round(p.x)))].sort((m, n) => m - n);
  const ys = [...new Set(pts.map((p) => round(p.y)))].sort((m, n) => m - n);
  const x = xs[0];
  const y = ys[0];
  const w = xs[xs.length - 1] - x;
  const h = ys[ys.length - 1] - y;
  if (w < MIN_ROOM || h < MIN_ROOM || w > MAX_PLAN || h > MAX_PLAN) return null;

  const box = { x, y, w, h };
  if (pts.length === 4) {
    const rect = { ...box, shape: "rect" as const, cut: { ...DEFAULT_CUT }, turn: 0 };
    return same(pts, polygon({ id: "", name: "", ...rect }), tol) ? rect : null;
  }

  // Every bite the region's own steps could be. A fraction of the box either way round, because on
  // an odd quarter turn the bite's width runs along what is now the height — `polygon` generates in
  // the box before rotation, which is the asymmetry `lib/plan.ts` warns about at length.
  const fractions = new Set<number>();
  for (const [line, span] of [[xs, w], [ys, h]] as const) {
    for (let i = 0; i < line.length; i++) {
      for (let j = i + 1; j < line.length; j++) {
        const f = (line[j] - line[i]) / span;
        if (f >= CUT_MIN && f <= CUT_MAX) fractions.add(round(f));
      }
    }
  }
  const bites = [...fractions];

  for (const shape of SHAPES) {
    if (shape === "rect") continue;
    for (let turn = 0; turn < 4; turn++) {
      for (const cw of bites) {
        for (const ch of bites) {
          const room = { ...box, shape, cut: { w: cw, h: ch }, turn };
          if (same(pts, polygon({ id: "", name: "", ...room }), tol)) return room;
        }
      }
    }
  }
  return null;
}

/* ------------------------------------------------------------------ the DXF pipeline */

/** Which layers a wall is likely to be on, before anybody says. Getting this right saves the one
 *  interaction that matters; getting it wrong costs a tick box, and the preview shows which it was. */
const WALLISH = /wall|mur|wand|muro|parete|vegg|stena|a-wall|_wall/i;

export const wallLayers = (dxf: Dxf): string[] => {
  const named = dxf.layers.filter((l) => WALLISH.test(l.name)).map((l) => l.name);
  // Everything, when nothing is named like a wall. A preview of the whole drawing is a mess
  // somebody narrows in one click; a preview of nothing looks like the import failed.
  return named.length ? named : dxf.layers.map((l) => l.name);
};

/**
 * A DXF, the layers somebody ticked and the unit they chose → rooms to look at.
 *
 * Openings are not attempted, and that is a decision rather than an omission. A door in a DXF is an
 * `INSERT` of a block whose name is whatever the practice calls its doors — `DR-36`, `A$C8f1b2`,
 * `Porte_90` — and guessing from a gap in a wall produces confident nonsense on every drawing where
 * the guess is wrong. Doors and windows are four keystrokes each on a drawing that is already
 * traced; a wrong one is an adjacency nobody finds.
 */
export function recognize(
  dxf: Dxf, layers: Set<string>, unit: string, tolDeg: number,
): Candidate {
  const out = empty();
  const scale = metersPer(unit);
  const { segs, turned, worst, skew, moved } = squared(dxf, layers, scale, tolDeg);
  const weld = weldFor(moved);
  out.squared = turned;
  out.worst = worst;
  if (!segs.length) {
    out.notes.push("nothing on the picked layers, once the segments that are not square were left "
      + "out. Try another layer, or raise the tolerance.");
    return out;
  }

  let small = 0;
  const found: Omit<PlanRoom, "id" | "name">[] = [];
  for (const ring of regions(segs, weld)) {
    const fitted = fitRoom(ring, Math.max(FIT, weld));
    if (fitted) { found.push(fitted); continue; }
    // A sliver is a wall's own thickness caught between its two lines, or a hatch. Counting those
    // as rooms this could not recognize would bury the ones that matter under forty of them.
    const xs = ring.map((p) => p.x);
    const ys = ring.map((p) => p.y);
    const w = Math.max(...xs) - Math.min(...xs);
    const h = Math.max(...ys) - Math.min(...ys);
    if (w < MIN_ROOM || h < MIN_ROOM) small++;
    else out.unfitted++;
  }

  // A wall layer drawn the way an architect draws one — two lines per wall — encloses each room
  // twice: once inside the outer faces and once inside the inner ones, as two separate loops with
  // no corner between them. Both fit, so both would be offered, and accepting writes every room in
  // the house twice with one copy sitting inside the other. `neighbours()` and `open_spaces()` then
  // run over a floor with twice the rooms it has.
  //
  // The inner loop is kept because it is the room's floor, which is what this model's box means.
  // The outer one is the wall centerlines pushed out by half a wall on every side, and is nobody's
  // room. A cupboard genuinely drawn inside a room is lost to the same rule — reported, not silent,
  // and two rooms one inside the other is not a thing core can hold anyway.
  const enclosing = (a: typeof found[number], b: typeof found[number]) =>
    b.x >= a.x - FIT && b.y >= a.y - FIT
    && b.x + b.w <= a.x + a.w + FIT && b.y + b.h <= a.y + a.h + FIT
    && (b.w < a.w - FIT || b.h < a.h - FIT);
  const nested = found.filter((r) => found.some((o) => o !== r && enclosing(r, o)));
  const kept = found.filter((r) => !nested.includes(r));

  if (!kept.length && !out.unfitted) {
    out.notes.push("no closed region on those layers, at the unit picked above. A wall layer where "
      + "the lines stop short of each other leaves nothing enclosed — try including the layer the "
      + "room outlines are on, and check the units: a plan read at a hundred times its size has "
      + "every corner welded into one.");
  }
  // Everything lands together, at the margin, keeping the drawing's own arrangement. A DXF's origin
  // is wherever the person who drew it left it, and is as often a survey coordinate as a corner of
  // the building — which is why the minimum is the drawing's own and not zero. Seeding it with zero
  // moved a drawing at negative coordinates and left every other one exactly where it was drawn, so
  // a plan set out on a site origin arrived with every room past `MAX_PLAN` and `clampRoom` pinned
  // the lot into the same corner: two rooms side by side became two rooms on top of each other,
  // which is a false adjacency and is accepted in silence.
  const lo = kept.length
    ? { x: Math.min(...kept.map((r) => r.x)), y: Math.min(...kept.map((r) => r.y)) }
    : { x: 0, y: 0 };
  out.rooms = kept.map((r, i) => clampRoom({
    ...r, id: `c${i + 1}`, name: `Room ${i + 1}`,
    x: r.x - lo.x + MARGIN, y: r.y - lo.y + MARGIN,
  }));

  if (nested.length) {
    out.notes.push(nested.length === 1
      ? "1 region had another inside it and was dropped — that is what a double-line wall layer "
        + "looks like, and what is kept is the floor inside the walls. Pick the centerline layer "
        + "instead if the file has one."
      : `${nested.length} regions had others inside them and were dropped — that is what a `
        + "double-line wall layer looks like, and what is kept is the floor inside the walls. Pick "
        + "the centerline layer instead if the file has one.");
  }

  if (skew) {
    out.notes.push(`${skew} segment${skew === 1 ? " was" : "s were"} more than ${tolDeg}° off square `
      + "and left out — a curve, a splay, or a drawing that is not square to its own axes.");
  }
  // Squaring widened the tolerance for the whole drawing, which is how a room can come back a few
  // centimeters bigger than it was drawn. Said out loud, because it is the one number in here that
  // silently changes a room's size and it is set by the worst wall on the layer rather than by
  // anything near the room it affects.
  if (weld > WELD) {
    out.notes.push(`corners up to ${Math.round(weld * 100)} cm apart were treated as the same `
      + "corner, because squaring moved wall ends by that much. Lower the tolerance above to close "
      + "it up.");
  }
  if (small) {
    out.notes.push(`${small} closed region${small === 1 ? "" : "s"} smaller than a room `
      + "(wall thicknesses, hatching) ignored.");
  }
  if (dxf.missing) {
    out.notes.push(`${dxf.missing} block${dxf.missing === 1 ? "" : "s"} could not be expanded — an `
      + "external reference, which is a separate file this never sees.");
  }
  out.notes.push("Doors and windows are not read. Block names for them differ per practice and a "
    + "guess makes confident nonsense; draw them over the walls once these are accepted.");
  return out;
}

/* ------------------------------------------------------------------ a plan from the controller */

/**
 * A plan file, in either of the two shapes one arrives in.
 *
 * Benjamin Chauhan's, `webui@493016c`, carried across with its reasoning. His words: a plan arrives
 * either bare or wrapped as `{ floorplan: … }` beside the placement, both are legitimate, and
 * reading only the bare one meant a plan taken straight off the controller imported as a design
 * with no rooms in it — which, on an empty canvas, looks exactly like the button doing nothing at
 * all. His `normalize` is `clampPlan` here and the shapes have gained storeys since, so what is his
 * is the unwrap and the refusal to commit an empty read; the rest is this document's.
 */
export function readPlan(input: unknown, floor?: number): Candidate {
  const outer = (input ?? {}) as Record<string, unknown>;
  const inner = (outer.floorplan && typeof outer.floorplan === "object"
    ? outer.floorplan : outer) as Partial<Floorplan> & Partial<Storey>;
  const out = empty();

  // A plan drawn before storeys existed keeps its rooms at the top level, and core's own wire
  // format folds those into a ground floor on the way in. A file exported from that build has to
  // read here too — this is the one importer that will be handed one.
  const storeys: Storey[] = Array.isArray(inner.storeys) && inner.storeys.length
    ? inner.storeys
    : [{ ...ground(), rooms: inner.rooms ?? [], openings: inner.openings ?? [],
         items: inner.items ?? [] }];

  const pick = storeys.find((s) => s.level === floor)
    ?? [...storeys].sort((a, b) => a.level - b.level)[0];
  // The link to a core room is dropped, and this is the one thing the reader takes out of the file
  // rather than carrying across. A candidate is geometry: ids belong to the page because this module
  // cannot see the document, and `roomId` is an id like any other. Kept, it links every imported
  // shape to whichever room happens to hold that small integer here — the *same* room an existing
  // shape already claims when the file came off this controller, and an unrelated one when it came
  // off somebody else's. `Floorplan::shape_of` takes the first match, so which shape the house means
  // by "the Kitchen" then depends on plan order. Linking is one `<select>` in the Inspector.
  out.rooms = (pick.rooms ?? []).map((r) => clampRoom({ ...r, roomId: undefined }));
  out.openings = (pick.openings ?? []).map(clampOpening);
  out.items = (pick.items ?? []).map(clampItem);
  if (storeys.length > 1) {
    out.notes.push(`${storeys.length} floors in that file; this is "${pick.name}". Import it once `
      + "per floor, picking the floor here each time.");
  }
  return out;
}

/* ------------------------------------------------------------------ a room capture */

interface Vec { x: number; y: number }
interface CaptureWall { id?: string; start?: Vec; end?: Vec; thickness?: number }
/** Where along the wall, 0–1, and how wide. */
interface CaptureOpening { id?: string; wallId?: string; position?: number; width?: number }
interface CaptureStair { id?: string; position?: Vec; width?: number; depth?: number; steps?: number }
interface CaptureFloor {
  id?: string; name?: string; walls?: CaptureWall[]; doors?: CaptureOpening[];
  windows?: CaptureOpening[]; stairs?: CaptureStair[]; furniture?: unknown[];
}
interface Capture { floors?: CaptureFloor[]; activeFloorId?: string; name?: string }

/** Does this look like a wall-segment capture rather than a plan? Benjamin's test, unchanged. */
export function isCapture(input: unknown): boolean {
  const c = (input ?? {}) as Capture;
  return Array.isArray(c.floors) && c.floors.length > 0 && Array.isArray((c.floors[0] ?? {}).walls);
}

const num = (v: unknown, fallback: number) =>
  typeof v === "number" && Number.isFinite(v) ? v : fallback;

/**
 * Centimeters or meters?
 *
 * Benjamin's, unchanged, and it is the same argument `guessUnit` above makes for a DXF: captures
 * are usually in centimeters and this is in meters, and nothing in the file says which. The room
 * decides. A span of 320 is a 3.2 m bedroom in centimeters or a 320 m hall in meters, and only one
 * of those is a room; `MAX_PLAN` is 60 m, so anything past it was never meters to begin with.
 */
const scaleOf = (span: number): number => (span > MAX_PLAN ? 100 : 1);

/**
 * A room capture — a plan drawn as walls rather than as rooms.
 *
 * Benjamin Chauhan's, `webui@58d7e58`, ported rather than rewritten, with his reasoning kept. His
 * words: scanning apps and floor-plan tools export the same shape, a list of wall segments with a
 * start and an end and openings pinned to a wall by a fraction along it, where a room here *is* a
 * box whose walls are its edges — so the two need translating rather than parsing. It is lossy and
 * the losses are named at the point they happen rather than left for somebody to notice.
 *
 * Checked against the same real capture his check used: the app that produced it reports 9.3 m²,
 * one door and two windows, and so does this.
 */
export function fromCapture(input: unknown): Candidate | null {
  const capture = (input ?? {}) as Capture;
  const floors = Array.isArray(capture.floors) ? capture.floors : [];
  const floor = floors.find((f) => f.id && f.id === capture.activeFloorId) ?? floors[0];
  if (!floor) return null;

  const walls = (Array.isArray(floor.walls) ? floor.walls : []).filter(
    (w): w is CaptureWall & { start: Vec; end: Vec } =>
      !!w && typeof w.start === "object" && typeof w.end === "object");
  if (walls.length === 0) return null;

  const xs = walls.flatMap((w) => [num(w.start.x, 0), num(w.end.x, 0)]);
  const ys = walls.flatMap((w) => [num(w.start.y, 0), num(w.end.y, 0)]);
  const minX = Math.min(...xs);
  const minY = Math.min(...ys);
  const scale = scaleOf(Math.max(Math.max(...xs) - minX, Math.max(...ys) - minY));

  const px = (v: number) => (v - minX) / scale + MARGIN;
  const py = (v: number) => (v - minY) / scale + MARGIN;
  const len = (v: number) => v / scale;
  const roomW = len(Math.max(...xs) - minX);
  const roomH = len(Math.max(...ys) - minY);

  const out = empty();

  // A room here is an axis-aligned box, so the capture becomes the rectangle its walls enclose. For
  // the common capture — four walls round one room — that is exact. For anything else it is the
  // bounding box, which is a real approximation and worth saying out loud.
  const rectangular = walls.length === 4 && walls.every(
    (w) => num(w.start.x, 0) === num(w.end.x, 0) || num(w.start.y, 0) === num(w.end.y, 0));
  if (!rectangular) {
    out.notes.push(`the outline was squared off — ${walls.length} walls became one rectangular room`);
    out.unfitted++;
  }

  out.rooms = [clampRoom({
    id: "c1",
    name: floor.name || capture.name || "Captured room",
    shape: "rect", x: MARGIN, y: MARGIN, w: roomW, h: roomH,
    cut: { ...DEFAULT_CUT }, turn: 0,
  })];

  const place = (o: CaptureOpening, kind: "door" | "window", i: number) => {
    const wall = walls.find((w) => w.id === o.wallId);
    if (!wall) return;
    const t = Math.min(1, Math.max(0, num(o.position, 0.5)));
    const sx = num(wall.start.x, 0);
    const sy = num(wall.start.y, 0);
    const ex = num(wall.end.x, 0);
    const ey = num(wall.end.y, 0);
    out.openings.push(clampOpening({
      id: o.id || `${kind}${i}`,
      kind,
      x: px(sx + (ex - sx) * t),
      y: py(sy + (ey - sy) * t),
      width: len(num(o.width, kind === "door" ? 90 : 120)),
      // A wall whose ends share a y runs horizontally, and so does the opening in it.
      along: Math.abs(ey - sy) < Math.abs(ex - sx) ? "h" : "v",
      height: 0,
    }));
  };
  (floor.doors ?? []).forEach((d, i) => place(d, "door", i));
  (floor.windows ?? []).forEach((w, i) => place(w, "window", i));

  out.items = (floor.stairs ?? []).map((s, i) => clampItem({
    id: s.id || `stairs${i}`,
    kind: "stairs",
    x: px(num(s.position?.x, 0)),
    y: py(num(s.position?.y, 0)),
    w: len(num(s.width, 100)),
    h: len(num(s.depth, 300)),
    turn: 0,
    steps: Math.round(num(s.steps, 13)),
    going: "up",
    stair: "straight",
    handed: "right",
    landing: 0,
  }));

  const furniture = Array.isArray(floor.furniture) ? floor.furniture.length : 0;
  if (furniture > 0) {
    out.notes.push(`${furniture} piece${furniture === 1 ? "" : "s"} of furniture — a plan here draws `
      + "rooms and devices, not contents");
  }
  // The wall thickness the capture carries is the building's, and the page size with it. Both are
  // properties of the whole document rather than of one floor, so they are offered rather than
  // written: see `wall` on the candidate's reader in `pages/plan/Import.tsx`.
  return out;
}

/* ------------------------------------------------------------------ the one door in */

export type Source =
  | { kind: "dxf"; dxf: Dxf }
  | { kind: "plan"; candidate: Candidate }
  | { kind: "capture"; candidate: Candidate };

/**
 * A file's name and its text → whichever of the three this is.
 *
 * Throws with a sentence rather than answering null, for the reason Benjamin gave about the plan
 * importer: a file that reads as nothing and is committed anyway replaces the drawing with a blank
 * one, and a file that reads as nothing and says nothing is indistinguishable from the button not
 * working. Both are worse than a refusal somebody can act on.
 */
export function read(name: string, text: string): Source {
  if (/\.dxf$/i.test(name) || /^\s*0\r?\nSECTION/.test(text) || text.startsWith("AutoCAD Binary")) {
    return { kind: "dxf", dxf: readDxf(text) };
  }
  if (/\.dwg$/i.test(name)) throw new Error(DWG);
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    throw new Error(`${name} is neither an ASCII DXF nor JSON.`);
  }
  if (isCapture(parsed)) {
    const candidate = fromCapture(parsed);
    // A capture with nothing drawable in it is a refusal, not an empty plan that overwrites the
    // canvas. Benjamin's, and it is the same rule as the empty-plan check below.
    if (!candidate) throw new Error(`${name} is a room capture with no walls in it.`);
    return { kind: "capture", candidate };
  }
  const candidate = readPlan(parsed);
  if (!candidate.rooms.length && !candidate.openings.length && !candidate.items.length) {
    throw new Error(`${name} has no rooms, openings or stairs in it — nothing was imported.`);
  }
  return { kind: "plan", candidate };
}

/* ------------------------------------------------------------------ the check */

/**
 * Run by `npm run check`. In the module rather than in `import.check.ts` because `tsconfig.json`
 * excludes `src/lib/*.check.ts` from the build, so assertions written in the runner are never
 * type-checked and a check that stopped compiling would pass in silence.
 */
export function check(): string {
  const ok = (c: boolean, why: string) => {
    if (!c) throw new Error(why);
  };
  const close = (a: number, b: number, eps = 1e-6) => Math.abs(a - b) < eps;

  /* ---------------------------------------------------------- a small DXF, read */

  /** Four lines round a 4 × 3 m room in millimeters, plus a wall 1.5° off square and a door block
   *  inserted a meter in. Written by hand so that every number below is one somebody can check. */
  const dxf = [
    "0", "SECTION", "2", "HEADER", "9", "$INSUNITS", "70", "4", "0", "ENDSEC",
    "0", "SECTION", "2", "BLOCKS",
    "0", "BLOCK", "2", "DR-36", "10", "0", "20", "0",
    "0", "LINE", "8", "DOORS", "10", "0", "20", "0", "11", "900", "21", "0",
    "0", "ENDBLK",
    "0", "ENDSEC",
    "0", "SECTION", "2", "ENTITIES",
    "0", "LINE", "8", "WALLS", "10", "0", "20", "0", "11", "4000", "21", "0",
    "0", "LINE", "8", "WALLS", "10", "4000", "20", "0", "11", "4000", "21", "3000",
    "0", "LINE", "8", "WALLS", "10", "4000", "20", "3000", "11", "0", "21", "3000",
    // Back down the left-hand side, 1.5° out — the wall that has to be squared and counted.
    "0", "LINE", "8", "WALLS", "10", "0", "20", "3000", "11", "79", "21", "0",
    "0", "LINE", "8", "FURNITURE", "10", "500", "20", "500", "11", "1500", "21", "500",
    "0", "INSERT", "8", "DOORS", "2", "DR-36", "10", "1000", "20", "0",
    "0", "ENDSEC", "0", "EOF",
  ].join("\n");

  const read1 = readDxf(dxf);
  ok(read1.units === 4, `$INSUNITS was read as ${read1.units}, not 4 (millimeters)`);
  // Five lines on two layers, plus the one inside the inserted block, which is the whole point of
  // expanding blocks at all rather than counting them.
  ok(read1.pieces.length === 6, `read ${read1.pieces.length} pieces, not 6`);
  ok(read1.layers.length === 3, `found ${read1.layers.length} layers, not 3`);
  ok(read1.layers[0].name === "WALLS" && read1.layers[0].count === 4,
     `the busiest layer is ${JSON.stringify(read1.layers[0])}`);
  ok(read1.missing === 0, "a block that is in the file went missing");
  // The block's line lands at its insertion point, not at the block's own origin.
  const door = read1.pieces.find((p) => p.layer === "DOORS")!;
  ok(close(door.points[0].x, 1000) && close(door.points[1].x, 1900),
     `an inserted block landed at ${JSON.stringify(door.points)}`);
  ok(wallLayers(read1).join() === "WALLS", `guessed the wall layer as ${wallLayers(read1)}`);
  ok(guessUnit(read1).id === "mm", "a file that says millimeters was read as something else");
  // And the guess when it does not say: 4,000 across is millimeters, 400 is centimeters.
  ok(guessUnit({ ...read1, units: null }).id === "mm", "4,000 units across did not read as mm");
  ok(guessUnit({ ...read1, units: null,
                 pieces: [{ layer: "W", closed: false,
                            points: [{ x: 0, y: 0 }, { x: 400, y: 300 }] }] }).id === "cm",
     "400 units across did not read as cm");

  /* ---------------------------------------------------------- units, squaring, fitting */

  const walls = new Set(["WALLS"]);
  const got = recognize(read1, walls, "mm", 2);
  ok(got.rooms.length === 1, `recovered ${got.rooms.length} rooms from four walls, not 1`);
  const room = got.rooms[0];
  // Millimeters, read as millimeters: 4 × 3 m. Read as meters it would be 4 km and core would
  // refuse the document; read as centimeters it is a wardrobe.
  ok(close(room.w, 4, 1e-3) && close(room.h, 3, 1e-3), `a 4 × 3 m room came out ${room.w} × ${room.h}`);
  ok(room.shape === "rect", `four square walls fitted as ${room.shape}`);
  ok(close(room.x, MARGIN, 1e-3) && close(room.y, MARGIN, 1e-3), "the room did not land at the margin");
  // The 1.5° wall: squared, counted, and the worst deviation reported to the person importing.
  ok(got.squared === 1, `${got.squared} segments were squared, not 1`);
  ok(got.worst > 1.4 && got.worst < 1.6, `the worst squaring was reported as ${got.worst}°`);
  ok(got.notes.some((n) => /Doors and windows are not read/.test(n)),
     "the panel is not told that openings are skipped");

  // The same drawing at a tolerance that will not take it: the wall is dropped rather than bent,
  // the loop no longer closes, and the answer is nothing recovered — not a room with three walls.
  const strict = recognize(read1, walls, "mm", 0.5);
  ok(strict.rooms.length === 0 && strict.squared === 0,
     "a wall past the tolerance was squared anyway");
  ok(strict.notes.some((n) => /off square/.test(n)), "a dropped wall was not reported");

  // Units, wrong on purpose: the same file read as meters is a building 4 km across, and every
  // region is then past what core will hold rather than quietly clamped down to fit.
  const huge = recognize(read1, walls, "m", 2);
  ok(huge.rooms.length === 0 && huge.unfitted === 1,
     "a drawing read at a thousand times its size produced rooms anyway");

  /* ---------------------------------------------------------- the parametric fit */

  // A 6 × 4 L with a 3 × 2 bite out of the top right, which is `cut: {w: .5, h: .5}` — generated by
  // `polygon` itself, so this asserts the fit is the exact inverse of the drawing.
  const el = { id: "x", name: "", shape: "l" as const, x: 0, y: 0, w: 6, h: 4,
               cut: { w: 0.5, h: 0.5 }, turn: 0 };
  const fitted = fitRoom(polygon(el));
  ok(fitted != null, "an L drawn by the model itself did not fit the model");
  ok(fitted!.shape === "l" && close(fitted!.cut.w, 0.5) && close(fitted!.cut.h, 0.5),
     `an L came back as ${JSON.stringify(fitted)}`);
  // And on a quarter turn, which is where the w/h swap in `quarter` bites.
  const turned = fitRoom(polygon({ ...el, turn: 1 }));
  ok(turned != null && turned.shape === "l" && turned.turn === 1,
     `a quarter-turned L came back as ${JSON.stringify(turned)}`);
  ok(fitRoom(polygon({ ...el, shape: "u" }))?.shape === "u", "a U did not fit as a U");
  ok(fitRoom(polygon({ ...el, shape: "t" }))?.shape === "t", "a T did not fit as a T");

  // The shape this model has no name for: a five-cornered room. Reported, never rounded into the
  // rectangle it nearly is — a wall invented by an importer is a wall nobody knows is invented.
  const five = [
    { x: 0, y: 0 }, { x: 6, y: 0 }, { x: 6, y: 4 }, { x: 3, y: 4 }, { x: 2, y: 2.5 }, { x: 0, y: 2.5 },
  ];
  ok(fitRoom(five) === null, "a room the model cannot draw was approximated instead of refused");
  // An off-center U is the common version of the same thing: the model's slot is always centerd.
  const offCenter = [
    { x: 0, y: 0 }, { x: 1, y: 0 }, { x: 1, y: 2 }, { x: 2, y: 2 }, { x: 2, y: 0 },
    { x: 6, y: 0 }, { x: 6, y: 4 }, { x: 0, y: 4 },
  ];
  ok(fitRoom(offCenter) === null, "an off-center slot was fitted as a centerd one");

  // Two rooms sharing a wall: the face walk has to find both interiors and neither the outside of
  // the pair nor the two of them together. This is the case a chain walk over degree-2 corners
  // cannot do at all, and it is what an architectural drawing is made of.
  const pair = [
    "0", "SECTION", "2", "ENTITIES",
    ...[[0, 0, 4, 0], [4, 0, 8, 0], [8, 0, 8, 3], [8, 3, 4, 3], [4, 3, 0, 3], [0, 3, 0, 0],
        [4, 0, 4, 3]].flatMap(([x1, y1, x2, y2]) =>
      ["0", "LINE", "8", "W", "10", `${x1}`, "20", `${y1}`, "11", `${x2}`, "21", `${y2}`]),
    "0", "ENDSEC", "0", "EOF",
  ].join("\n");
  const two = recognize(readDxf(pair), new Set(["W"]), "m", 2);
  ok(two.rooms.length === 2, `two rooms sharing a wall came back as ${two.rooms.length}`);
  ok(two.rooms.every((r) => close(r.w, 4, 1e-6) && close(r.h, 3, 1e-6)),
     `the shared-wall rooms came out ${two.rooms.map((r) => `${r.w}×${r.h}`).join(" ")}`);
  ok(two.unfitted === 0, "the outside of the drawing was counted as a room");

  // Three rooms behind one 8 × 6 outline, made by two partitions that run into the walls halfway
  // along them rather than at a corner. Every interior partition in a real house does that, and
  // without splitting the wall it runs into there is no corner to turn at — the whole floor comes
  // back as one region and none of the rooms is found.
  const flat = [
    "0", "SECTION", "2", "ENTITIES",
    ...[[0, 0, 8, 0], [8, 0, 8, 6], [8, 6, 0, 6], [0, 6, 0, 0], [5, 0, 5, 6], [5, 3, 8, 3]]
      .flatMap(([x1, y1, x2, y2]) =>
        ["0", "LINE", "8", "W", "10", `${x1}`, "20", `${y1}`, "11", `${x2}`, "21", `${y2}`]),
    "0", "ENDSEC", "0", "EOF",
  ].join("\n");
  const three = recognize(readDxf(flat), new Set(["W"]), "m", 2);
  ok(three.rooms.length === 3, `three rooms behind one outline came back as ${three.rooms.length}`);
  ok(close(three.rooms.reduce((n, r) => n + r.w * r.h, 0), 48, 1e-6),
     "the three rooms do not add up to the 48 m² they are drawn in");

  /* ---------------------------------------------------------- what one bad wall may not do */

  /** A drawing on one layer, in meters, from a list of segments. Every fixture below is one wall at
   *  a time so that the number each assertion turns on is visible in the file. */
  const drawn = (segs: number[][]) => readDxf([
    "0", "SECTION", "2", "ENTITIES",
    ...segs.flatMap(([x1, y1, x2, y2]) =>
      ["0", "LINE", "8", "W", "10", `${x1}`, "20", `${y1}`, "11", `${x2}`, "21", `${y2}`]),
    "0", "ENDSEC", "0", "EOF",
  ].join("\n"));
  const only = new Set(["W"]);

  // Two 4 × 3 rooms with a 0.3 m party wall between them: two outlines, not one shared wall.
  const apart = [
    [0, 0, 4, 0], [4, 0, 4, 3], [4, 3, 0, 3], [0, 3, 0, 0],
    [4.3, 0, 8.3, 0], [8.3, 0, 8.3, 3], [8.3, 3, 4.3, 3], [4.3, 3, 4.3, 0],
  ];
  const rooms2 = (c: Candidate) => c.rooms.map((r) => `${r.w.toFixed(3)}×${r.h.toFixed(3)}`).join(" ");
  const separate = recognize(drawn(apart), only, "m", 2);
  ok(separate.rooms.length === 2 && separate.rooms.every((r) => close(r.w, 4, 1e-6)),
     `two rooms with a party wall came back as ${rooms2(separate)}`);
  // And now with one unrelated twenty-meter wall 1.9° off square somewhere else on the layer.
  // Squaring moves its ends by 33 cm, and letting that set the weld for the whole drawing welded
  // the second room's left wall onto the first room's right one: 4.3 m wide, sharing a wall it does
  // not share, reported as a clean fit. An invented adjacency is what this module exists to avoid.
  const tilted = recognize(
    drawn([...apart, [0, 10, 20, 10 + 20 * Math.tan((1.9 * Math.PI) / 180)]]), only, "m", 2);
  ok(tilted.rooms.length === 2 && tilted.rooms.every((r) => close(r.w, 4, 1e-6)),
     `one tilted wall elsewhere resized the rooms to ${rooms2(tilted)}`);
  ok(tilted.squared === 1, `${tilted.squared} segments were squared, not 1`);

  // A partition drawn 5 cm past the walls it meets, which is how a partition is routinely drawn.
  // Neither of its ends welds to anything, so without splitting where the lines cross the shell is
  // never divided and two rooms come back as one open 48 m² space with nothing said.
  const shell = [[0, 0, 8, 0], [8, 0, 8, 6], [8, 6, 0, 6], [0, 6, 0, 0]];
  const over = recognize(drawn([...shell, [4, -0.05, 4, 6.05]]), only, "m", 2);
  ok(over.rooms.length === 2, `an overshooting partition gave ${over.rooms.length} rooms`);
  ok(over.rooms.every((r) => close(r.w, 4, 1e-6) && close(r.h, 6, 1e-6)),
     `the two halves came out ${rooms2(over)}`);

  // A double-line wall layer — what a real architectural drawing is. Each room is enclosed twice,
  // and offering both writes every room in the house twice, one copy inside the other.
  const twoLine = recognize(
    drawn([...shell, [0.1, 0.1, 7.9, 0.1], [7.9, 0.1, 7.9, 5.9], [7.9, 5.9, 0.1, 5.9],
           [0.1, 5.9, 0.1, 0.1]]), only, "m", 2);
  ok(twoLine.rooms.length === 1, `a double-line wall gave ${twoLine.rooms.length} rooms`);
  ok(close(twoLine.rooms[0].w, 7.8, 1e-6) && close(twoLine.rooms[0].h, 5.8, 1e-6),
     `the kept region is ${rooms2(twoLine)}, not the floor inside the walls`);
  ok(twoLine.notes.some((n) => /double-line/.test(n)), "a nested region was dropped in silence");

  // A drawing set out on a site origin, which is as ordinary as one at zero. Seeding the minimum
  // with zero left it where it was drawn, `clampRoom` pinned every room to `MAX_PLAN`, and two rooms
  // side by side arrived stacked exactly on top of each other — a false adjacency, silently.
  const away = recognize(drawn(apart.map((s) => [s[0] + 520, s[1] + 180, s[2] + 520, s[3] + 180])),
                         only, "m", 2);
  ok(away.rooms.length === 2 && close(away.rooms[0].x, MARGIN, 1e-6),
     `a drawing at a site origin landed at ${JSON.stringify(away.rooms.map((r) => r.x))}`);
  ok(!close(away.rooms[0].x, away.rooms[1].x, 1e-6), "two rooms side by side came back coincident");

  // The units guess measures the drawing, not its distance from the origin. Pooling x and y into one
  // min/max answered "millimeters" for an 8 m room drawn in meters about a survey coordinate, which
  // makes it 8 mm and reports the failure as a layer problem.
  const metric = drawn(shell);
  ok(guessUnit({ ...metric, units: null }).id === "m", "an 8 m shell at the origin did not read as m");
  const survey = drawn(shell.map((s) => [s[0] + 512340, s[1] + 187650, s[2] + 512340, s[3] + 187650]));
  ok(guessUnit({ ...survey, units: null }).id === "m",
     `the same shell on a survey origin read as ${guessUnit({ ...survey, units: null }).why}`);

  /* ---------------------------------------------------------- a plan file, either shape */

  const bare = {
    w: 12, h: 4, wall: 0.1,
    rooms: [
      { id: "k", name: "Kitchen", shape: "rect", x: 0, y: 0, w: 4, h: 4, cut: { w: 0.5, h: 0.5 }, turn: 0 },
      { id: "d", name: "Dining", shape: "rect", x: 4, y: 0, w: 4, h: 4, cut: { w: 0.5, h: 0.5 }, turn: 0 },
    ],
    openings: [
      { id: "a1", kind: "archway", x: 4, y: 2, width: 2.4, along: "v" },
      { id: "h1", kind: "halfwall", x: 8, y: 2, width: 2, along: "v", height: 1.1 },
    ],
    items: [
      { id: "s1", kind: "stairs", x: 10, y: 0.2, w: 1, h: 3, turn: 0, steps: 13, going: "up",
        stair: "l", handed: "left", landing: 0.45 },
    ],
  };
  const fromDesigner = readPlan(bare);
  ok(fromDesigner.rooms.length === 2, "a bare plan did not read");
  // Core's shape, wrapped. This is the one that silently imported as blank — Benjamin's bug.
  const fromCore = readPlan({ floorplan: bare, placement: { rooms: {}, devices: {} } });
  ok(fromCore.rooms.length === 2, "a plan straight off the controller imported as nothing");
  ok(fromCore.openings.length === 2 && fromCore.items.length === 1, "the wrapped plan lost half of itself");
  // The kinds survive. Flattening an archway to a doorway rewrites which rooms are one space, which
  // is what a captured scene covers and what "here" means to a voice command.
  ok(fromCore.openings[0].kind === "archway" && fromCore.openings[1].kind === "halfwall",
     "an opening kind was flattened on the way in");
  ok(fromCore.openings[1].height === 1.1, "a half wall lost its sill");
  ok(fromCore.items[0].stair === "l" && fromCore.items[0].handed === "left",
     "a turning flight came in straight");
  // The link to a core room does not come across. Kept, it points the imported shape at whichever
  // room holds that integer here — the same room the existing shape already claims when the file
  // came off this controller, and an unrelated one when it came off somebody else's.
  ok(readPlan({ ...bare, rooms: bare.rooms.map((r) => ({ ...r, roomId: 2 })) })
       .rooms.every((r) => r.roomId === undefined),
     "an imported shape arrived already linked to a room nobody picked");
  // And the storeyed shape, which is what a plan exported today looks like.
  const upstairs = readPlan({
    w: 10, h: 8, wall: 0.2, placement: { rooms: {}, devices: {} },
    storeys: [
      { ...ground(), rooms: bare.rooms.slice(0, 1) },
      { ...ground(), id: "1", name: "First", level: 1, rooms: bare.rooms },
    ],
  }, 1);
  ok(upstairs.rooms.length === 2, "the named floor of a two-storey file was not the one read");
  ok(upstairs.notes.some((n) => /2 floors/.test(n)), "a multi-storey file did not say so");
  // Nothing recognizable is nothing, and the reader above turns that into a refusal rather than
  // committing a blank drawing over somebody's house.
  ok(readPlan({ hello: "world" }).rooms.length === 0, "a file that is not a plan read as one");

  /* ---------------------------------------------------------- Benjamin's capture fixture */

  /** His fixture, unchanged: one scanned bedroom, walls in centimeters about a centerd origin,
   *  a door and two windows pinned to walls by a fraction along them. The app that produced it
   *  reports 9.3 m², one door and two windows. */
  const capture = {
    id: "0l2d2dcc",
    name: "Room Capture H8A5BDR2",
    activeFloorId: "lb5smyhr",
    floors: [{
      id: "lb5smyhr",
      name: "Ground Floor",
      level: 0,
      walls: [
        { id: "34dc7mj1", start: { x: 160, y: 52 }, end: { x: -160, y: 52 }, thickness: 15 },
        { id: "scwqjiv7", start: { x: 160, y: -240 }, end: { x: 160, y: 52 }, thickness: 15 },
        { id: "cxywodp4", start: { x: -160, y: 52 }, end: { x: -160, y: -240 }, thickness: 15 },
        { id: "bkl1sn9p", start: { x: -160, y: -240 }, end: { x: 160, y: -240 }, thickness: 15 },
      ],
      rooms: [],
      doors: [{ id: "8rt8q31e", wallId: "bkl1sn9p", position: 0.1947, width: 90 }],
      windows: [
        { id: "3v04hjj7", wallId: "scwqjiv7", position: 0.5212, width: 146 },
        { id: "c02jm991", wallId: "cxywodp4", position: 0.191, width: 84 },
      ],
      furniture: [{ catalogId: "storage" }, { catalogId: "bed_queen" }],
      stairs: [],
    }],
  };
  ok(isCapture(capture), "a room capture was not recognized as one");
  // A plan is not a capture, or every import would go through the wrong door.
  ok(!isCapture({ w: 10, h: 8, wall: 0.1, storeys: [], placement: { rooms: {}, devices: {} } }),
     "a plan was mistaken for a capture");

  const scanned = fromCapture(capture)!;
  ok(scanned != null, "the capture did not convert");
  const bedroom = scanned.rooms[0];
  ok(close(Math.round(bedroom.w * 100) / 100, 3.2) && close(Math.round(bedroom.h * 100) / 100, 2.92),
     `a 320 × 292 cm bedroom came out ${bedroom.w} × ${bedroom.h} m`);
  ok(close(Math.round(bedroom.w * bedroom.h * 10) / 10, 9.3),
     "the room is not the size the capturing app says it is");
  const doors = scanned.openings.filter((o) => o.kind === "door");
  const windows = scanned.openings.filter((o) => o.kind === "window");
  ok(doors.length === 1 && windows.length === 2, "the door and windows did not all come across");
  ok(doors[0].along === "h", "the door left its own wall");
  ok(close(Math.round(doors[0].width * 100) / 100, 0.9), "a 90 cm door is not 90 cm");
  ok(windows.every((w) => w.along === "v"), "both windows are in the side walls");
  const onEdge = (v: number, lo: number, hi: number) =>
    Math.abs(v - lo) < 0.01 || Math.abs(v - hi) < 0.01;
  ok(onEdge(doors[0].y, bedroom.y, bedroom.y + bedroom.h), "the door is adrift in the middle of the floor");
  ok(windows.every((w) => onEdge(w.x, bedroom.x, bedroom.x + bedroom.w)), "a window left its wall");
  ok(scanned.notes.some((n) => /furniture/.test(n)), "the furniture went missing quietly");
  ok(!scanned.notes.some((n) => /squared off/.test(n)), "four square walls were reported as squared off");
  // A capture with nothing drawable in it is null, not an empty plan that overwrites the canvas.
  ok(fromCapture({ floors: [{ id: "f", walls: [] }] }) === null, "an empty capture converted");
  ok(fromCapture({}) === null, "a capture with no floors converted");

  /* ---------------------------------------------------------- the door in */

  ok(read("plan.dxf", dxf).kind === "dxf", "a DXF did not read as one");
  ok(read("house.json", JSON.stringify(bare)).kind === "plan", "a plan file did not read as one");
  ok(read("scan.json", JSON.stringify(capture)).kind === "capture", "a capture did not read as one");
  let refused = "";
  try { read("plan.dxf", "AutoCAD Binary DXF\r\n junk"); } catch (e) { refused = String(e); }
  ok(/save as ASCII DXF/i.test(refused), `a binary DXF was refused with: ${refused}`);
  try { read("house.dwg", "AC1032  "); } catch (e) { refused = String(e); }
  ok(/ASCII DXF/.test(refused), `a DWG was refused with: ${refused}`);
  try { read("notes.json", "{\"hello\":1}"); } catch (e) { refused = String(e); }
  ok(/no rooms/.test(refused), `an empty plan was refused with: ${refused}`);

  return "import ok";
}
