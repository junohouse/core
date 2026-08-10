/**
 * Where the pointer really meant, and which wall an opening belongs to.
 *
 * This is most of the difference between a drafting tool and a diagram editor. Nobody can place
 * a wall end exactly on another wall's end with a mouse, and a drawing where they are 2 cm apart
 * is a drawing where two rooms do not share a wall — which core reads as no adjacency, which
 * reads to the model as a house whose kitchen is next to nothing.
 *
 * ## The order is the whole behaviour
 *
 * Candidates are offered in one fixed priority order and **the first one within `near` wins**:
 * a box corner, an edge midpoint, the perpendicular foot from where the gesture started, the
 * extension of an edge's own line, the axis lock, and only then the grid. Nearest-overall would
 * be easier to write and wrong in the one case that matters: with a 5 cm grid every corner has a
 * grid slot within 2.5 cm of it, so nearest-overall means the grid always wins and every wall
 * lands a centimetre or two short of its neighbour.
 *
 * `near` is a radius **in metres**, worked out by the caller from a pixel radius and the current
 * zoom. That is the one place pixels touch geometry and they have to: a fixed metre radius is a
 * whole room at 3 m across and invisible at 60, and a tool that only snaps at one zoom is a tool
 * nobody trusts at either end.
 *
 * ponytail: inference only, no constraint solver. SketchUp's precision is inference plus a typed
 * dimension, and AutoCAD's parametric constraints are almost never used for plan work — so the
 * numeric-entry field does the other half of this job, for a fraction of the code. Add
 * constraints when somebody can name the wall snapping failed on.
 */

import type { Along, Storey } from "../api";
import { clamp, round, touches } from "./plan.ts";

export type Spot = { x: number; y: number };

/** Anything a gesture can snap to the frame of: a room's box, an item's box, the canvas. */
export type SnapBox = { id: string; x: number; y: number; w: number; h: number };

export type SnapWorld = {
  boxes: SnapBox[];
  /** The grid step in metres. Zero is a grid with no step — every point is on it — which is what
   *  turning the grid off means rather than a reason to hand back nothing. */
  grid: number;
  /** Shift. Forces the axis lock however far off the axis the pointer has wandered, which is why
   *  it is a flag rather than a wider angle: a forced lock is a statement, not a guess. */
  lock?: boolean;
};

export type SnapKind = "end" | "mid" | "perp" | "ext" | "axis" | "grid";

/** Where the gesture actually lands, and why — the `kind` is what the canvas draws the inference
 *  badge from, and a snap nobody can see the reason for reads as the tool moving your hand. */
export type Hit = Spot & { kind: SnapKind; of?: string };

/** Within three degrees of the axis is a line somebody meant to draw straight. Wider starts
 *  refusing to let them draw a genuinely angled one; narrower is unreachable by hand. */
const AXIS = Math.sin((3 * Math.PI) / 180);

type Edge = { of: string; a: Spot; b: Spot };

const corners = (b: SnapBox): Spot[] => [
  { x: b.x, y: b.y },
  { x: b.x + b.w, y: b.y },
  { x: b.x + b.w, y: b.y + b.h },
  { x: b.x, y: b.y + b.h },
];

const edgesOf = (b: SnapBox): Edge[] => {
  const c = corners(b);
  return c.map((p, i) => ({ of: b.id, a: p, b: c[(i + 1) % 4] }));
};

/**
 * Where a point projects onto an edge's infinite line, and how far along it that is.
 *
 * Written as a general projection rather than four axis-aligned special cases because it is
 * shorter that way, not because anything here is ever off-axis. `t` outside 0–1 is the ray past
 * the end of the wall, which is the whole of the extension inference.
 */
function foot(e: Edge, p: Spot): Spot & { t: number } {
  const dx = e.b.x - e.a.x;
  const dy = e.b.y - e.a.y;
  const len = dx * dx + dy * dy;
  const t = len === 0 ? 0 : ((p.x - e.a.x) * dx + (p.y - e.a.y) * dy) / len;
  return { t, x: e.a.x + dx * t, y: e.a.y + dy * t };
}

const away = (a: Spot, b: Spot) => Math.hypot(a.x - b.x, a.y - b.y);

/** The closest candidate of one tier, or nothing if the tier has nothing in reach. */
function best(candidates: Hit[], at: Spot, near: number): Hit | null {
  let found: Hit | null = null;
  let far = near;
  for (const c of candidates) {
    const d = away(c, at);
    if (d <= far) {
      found = c;
      far = d;
    }
  }
  return found;
}

export function snap(at: Spot, world: SnapWorld, near: number, anchor?: Spot): Hit {
  const edges = world.boxes.flatMap(edgesOf);

  const ends = world.boxes.flatMap((b) =>
    corners(b).map((p): Hit => ({ ...p, kind: "end", of: b.id })),
  );
  const end = best(ends, at, near);
  if (end) return end;

  const mids = edges.map((e): Hit => ({
    x: (e.a.x + e.b.x) / 2, y: (e.a.y + e.b.y) / 2, kind: "mid", of: e.of,
  }));
  const mid = best(mids, at, near);
  if (mid) return mid;

  if (anchor) {
    // The point on a wall you would reach by leaving the anchor at a right angle. Only when the
    // foot lands on the wall itself: a perpendicular that meets the line past the end of the
    // wall is perpendicular to nothing anybody drew.
    const perps: Hit[] = [];
    for (const e of edges) {
      const f = foot(e, anchor);
      if (f.t >= 0 && f.t <= 1) perps.push({ x: f.x, y: f.y, kind: "perp", of: e.of });
    }
    const perp = best(perps, at, near);
    if (perp) return perp;
  }

  // The wall's own line, carried on past its end — how a room is lined up with the one two rooms
  // over without drawing a guide.
  const exts: Hit[] = [];
  for (const e of edges) {
    const f = foot(e, at);
    if (f.t < 0 || f.t > 1) exts.push({ x: f.x, y: f.y, kind: "ext", of: e.of });
  }
  const ext = best(exts, at, near);
  if (ext) return ext;

  if (anchor) {
    const dx = at.x - anchor.x;
    const dy = at.y - anchor.y;
    const run = Math.hypot(dx, dy);
    const horizontal = Math.abs(dy) <= Math.abs(dx);
    const off = horizontal ? Math.abs(dy) : Math.abs(dx);
    // Judged by angle rather than by `near`, deliberately. A 5 m wall drawn 2° out is 17 cm off
    // the axis at its far end — well past any sane snap radius — and it is exactly the wall
    // somebody meant to draw straight.
    if (world.lock || (run > 0 && off / run <= AXIS)) {
      return horizontal
        ? { x: at.x, y: anchor.y, kind: "axis" }
        : { x: anchor.x, y: at.y, kind: "axis" };
    }
  }

  // Last, and unconditional: something has to come back, and the grid is the floor under every
  // other inference rather than a competitor to them.
  if (world.grid > 0) {
    return {
      x: round(Math.round(at.x / world.grid) * world.grid),
      y: round(Math.round(at.y / world.grid) * world.grid),
      kind: "grid",
    };
  }
  return { ...at, kind: "grid" };
}

/**
 * The wall an opening belongs on: the nearest room **bounding-box** edge within `wall`.
 *
 * ## Box edges only, never the outline. This is the subtlest trap in the drawing board.
 *
 * `PlanRoom::touches` — the only test core has for whether an opening joins two rooms — is run
 * against the frame of the bounding box, not against the derived outline. Its own comment says
 * why: a cut corner is where a room is *missing*, and a doorway in a missing corner is a drawing
 * mistake rather than a door.
 *
 * So an opening snapped to the inside face of an L's bite would draw perfectly — a proper
 * archway, on a line the eye reads as a wall — and join nothing at all. `touches` says no,
 * `Storey::joins` yields no pair, `open_spaces` never unions the two rooms, `open_space_of`
 * stops widening, and a scene captured in a kitchen open to a dining room quietly keeps half the
 * space. Nothing anywhere errors. Somebody finds out weeks later when the lights in one half of
 * a room do not come on.
 *
 * The rooms the hit lands on are reported by running the ported `touches` at the snapped point,
 * rather than by remembering which box the edge came from — so the answer here is the answer
 * core will give, and cannot drift from it.
 */
export function wallHit(
  storey: Storey,
  wall: number,
  x: number,
  y: number,
): { x: number; y: number; along: Along; rooms: string[] } | null {
  // Core's own slack, so anything this accepts `touches` accepts too. A tighter tolerance here
  // would be safe; a looser one would place openings core reads as joining nothing.
  const slack = Math.max(wall, 0.05);
  let found: { d: number; x: number; y: number; along: Along } | null = null;

  for (const room of storey.rooms) {
    const spansX = x >= room.x - slack && x <= room.x + room.w + slack;
    const spansY = y >= room.y - slack && y <= room.y + room.h + slack;
    if (spansX) {
      for (const edge of [room.y, room.y + room.h]) {
        const d = Math.abs(y - edge);
        if (d <= slack && (!found || d < found.d)) {
          found = { d, x: clamp(x, room.x, room.x + room.w), y: edge, along: "h" };
        }
      }
    }
    if (spansY) {
      for (const edge of [room.x, room.x + room.w]) {
        const d = Math.abs(x - edge);
        if (d <= slack && (!found || d < found.d)) {
          found = { d, x: edge, y: clamp(y, room.y, room.y + room.h), along: "v" };
        }
      }
    }
  }
  if (!found) return null;

  const at = { x: round(found.x), y: round(found.y) };
  return {
    ...at,
    along: found.along,
    rooms: storey.rooms.filter((r) => touches(r, at.x, at.y, wall)).map((r) => r.id),
  };
}

/**
 * Run by `npm run check`. In the module rather than in `snap.check.ts` because `tsconfig.json`
 * excludes `src/lib/*.check.ts` from the build, so assertions written in the runner are never
 * type-checked and one that stopped compiling would pass in silence.
 */
export function check(): string {
  const ok = (c: boolean, why: string) => {
    if (!c) throw new Error(why);
  };
  const near = 0.2;
  const room: SnapBox = { id: "r1", x: 2, y: 0, w: 4, h: 3 };
  const world = (over: Partial<SnapWorld> = {}): SnapWorld => ({
    boxes: [room], grid: 0.05, ...over,
  });

  // The order, and the reason there is one. The grid slot here is exactly under the pointer and
  // the corner is 12 cm away, and the corner still wins — because a wall that lands on the grid
  // instead of on its neighbour's corner is a wall that joins nothing.
  const corner = snap({ x: 2.12, y: 0 }, world({ grid: 0.01 }), near);
  ok(corner.kind === "end", `a grid slot beat a corner: ${corner.kind}`);
  ok(corner.x === 2 && corner.y === 0, `snapped to ${corner.x},${corner.y} rather than the corner`);
  ok(corner.of === "r1", "a hit did not say what it landed on");

  const midpoint = snap({ x: 4.05, y: 0.05 }, world(), near);
  ok(midpoint.kind === "mid" && midpoint.x === 4, `the top edge's midpoint lost: ${midpoint.kind}`);

  // A right angle out of the anchor onto the left wall. The anchor is off the wall's midpoint on
  // purpose, or the `mid` tier would answer first and prove nothing.
  const perp = snap({ x: 2.05, y: 1.1 }, world(), near, { x: 0, y: 1 });
  ok(perp.kind === "perp", `the perpendicular foot lost to ${perp.kind}`);
  ok(perp.x === 2 && Math.abs(perp.y - 1) < 1e-9, `the foot is at ${perp.x},${perp.y}`);

  // Past the end of the top edge: on its line, off its length.
  const ext = snap({ x: 7, y: 0.05 }, world(), near);
  ok(ext.kind === "ext" && ext.x === 7 && ext.y === 0, `an extension came back as ${ext.kind}`);

  // Axis lock is judged by angle, not by distance: 1.1° over five metres is 10 cm off, which no
  // snap radius would have caught.
  const axis = snap({ x: 5, y: 0.1 }, { boxes: [], grid: 0.05 }, near, { x: 0, y: 0 });
  ok(axis.kind === "axis" && axis.y === 0, `a 1° line was not straightened: ${axis.kind}`);
  const angled = snap({ x: 5, y: 1 }, { boxes: [], grid: 0.05 }, near, { x: 0, y: 0 });
  ok(angled.kind === "grid", `an 11° line was straightened anyway: ${angled.kind}`);
  const forced = snap({ x: 5, y: 1 }, { boxes: [], grid: 0.05, lock: true }, near, { x: 0, y: 0 });
  ok(forced.kind === "axis" && forced.y === 0, "shift did not force the lock");

  // Nothing in reach: the grid, and the grid rounded rather than left with float noise on it.
  const loose = snap({ x: 20.02, y: 9.99 }, world(), near);
  ok(loose.kind === "grid" && loose.x === 20 && loose.y === 10, `the grid gave ${loose.x},${loose.y}`);

  const wall = 0.2;
  const l = {
    id: "kitchen", name: "Kitchen", shape: "l" as const, x: 0, y: 0, w: 4, h: 3,
    cut: { w: 0.5, h: 0.5 }, turn: 0,
  };
  const storey: Storey = { id: "0", name: "Ground", level: 0, rooms: [l], openings: [], items: [] };

  const top = wallHit(storey, wall, 1.5, 0.05);
  ok(top?.along === "h", `a top edge runs horizontally, not ${top?.along}`);
  ok(top?.y === 0 && top?.x === 1.5, `the hit landed at ${top?.x},${top?.y}`);
  ok(top?.rooms.join() === "kitchen", "the hit did not name the room core would name");

  const side = wallHit(storey, wall, 0.05, 1.5);
  ok(side?.along === "v", `a left edge runs vertically, not ${side?.along}`);

  ok(wallHit(storey, wall, 2, 1.5) === null, "open floor is not a wall");

  // The trap. Both of these are on the L's outline — the inside faces of the bite — and neither
  // is on the bounding-box frame, so core's `touches` would say they join nothing. An archway
  // drawn here looks perfect and silently stops an open plan being one space.
  ok(wallHit(storey, wall, 2, 0.7) === null, "an opening snapped to the inside of an L's bite");
  ok(wallHit(storey, wall, 3, 1.5) === null, "an opening snapped to the underside of an L's bite");
  // And the box edge behind that same bite is still a wall, because core says it is.
  ok(wallHit(storey, wall, 3, 0.02)?.along === "h", "the box's own top edge stopped being a wall");

  return "snap ok";
}
