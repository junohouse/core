/**
 * Where a device probably is, given what kind of thing it is and where the doors are.
 *
 * A guess, and it writes nothing. `Placement`'s own doc in `core/src/floorplan.rs` says the maps
 * are sparse and that a missing entry is normal, because whatever draws the plan auto-places what
 * nobody has arranged. Backfilling on load would put a coordinate for every binding into a
 * document the controller re-serialises into `config.db` on every button press and that travels in
 * every backup — and it would erase the one distinction the map exists to carry, between "the tool
 * guessed" and "a person decided". Resize a room after a backfill and you have forty stale dots
 * with nobody able to say which of them were ever meant.
 *
 * So this file is read-only arithmetic. The first drag is what makes a position a fact.
 *
 * ## Why guess at all
 *
 * Forty dots in a grid in the middle of the floor is a drawing nobody fixes. Four dots in the
 * wrong place is a drawing somebody fixes in a minute — and a switch drawn beside the door is most
 * of the visible difference between a plan that was imported and one that was drawn.
 *
 * ## The order, and it is the whole behaviour
 *
 * **Arranged beats hinted beats grid.** An entry in `placement.devices` is somebody's decision and
 * is never second-guessed, including about which floor it is on. A hint is this file. The grid is
 * `defaultDevice`, which is `webui/src/layout.ts`'s, so a bulb that falls through to it does not
 * jump between this editor and the resident wall panel.
 *
 * Pure: no DOM, no React, no `api` client. That is what lets `place.check.ts` run it under bare
 * node, which is the only place any of this is tested — there is no other way to assert that a
 * switch landed beside a door.
 */

import type {
  Floorplan, On, OpeningKind, PlanOpening, PlanPoint, PlanRoom, Pose, Project, Room, Storey,
} from "../api";
import { contains, deepest, defaultDevice, polygon, touches } from "./plan.ts";

/* ------------------------------------------------------------------ what comes out */

/** One device with somewhere to draw it. `arranged` is what decides dashed from solid.
 *
 *  A `Pose` and not a point, so an arranged dot carries its mounting height, its heading and what
 *  it reaches straight through to whatever draws it. A guess has none of those: nobody has posed
 *  a device the drawing is still guessing the position of, and inventing a coverage for one would
 *  put a cone on the plan that no document says is there. */
export type Dot = On<Pose> & {
  binding: number;
  name: string;
  /** The proxy kind — `light`, `switch`, `sensor`. What the hint below is chosen by. */
  kind: string;
  /** The core room it belongs to, `null` when it has none. Which room a device is *in* is set in
   *  System Design and is not a fact about the drawing; this is here so that dragging a dot out of
   *  a room can say so rather than silently rewriting the project. */
  room: number | null;
  /** Somebody dragged it. A guess is drawn dashed and is never written to the document. */
  arranged: boolean;
};

/** A device with nowhere to go, and the sentence that says why. */
export type Adrift = {
  binding: number;
  name: string;
  kind: string;
  why: string;
};

/* ------------------------------------------------------------------ the hints */

/**
 * Kinds that live on a wall beside a door.
 *
 * `dimmer` is not a proxy core ships — a dimming module binds as `light` and lands on the grid
 * with the bulbs. It is in the set because a kind string arrives off the wire from a driver's
 * contract and is not this file's to police, and a `Set.has` costs nothing. Same for `media` and
 * `speaker` below, where what core actually ships is `media_player`, `receiver` and `av_zone`.
 */
const BESIDE_A_DOOR = new Set(["switch", "keypad", "dimmer"]);

/** Kinds that stand against a wall rather than in the middle of the floor. */
const AGAINST_A_WALL = new Set(["tv", "media_player", "media", "speaker", "receiver", "av_zone"]);

/** How far into the room something mounted on a wall stands. Enough to read as inside the wall
 *  band rather than on top of it at any plausible wall thickness. */
const OFF_WALL = 0.15;

/** How far in from a corner a sensor sits, along the diagonal. A dot exactly on the corner reads
 *  as a vertex handle, and half of it is drawn outside the room. */
const OFF_CORNER = 0.35;

/** The gap between a door's edge and the first switch, and between successive switches along the
 *  same wall. Two switches by one door step apart instead of stacking. */
const BESIDE = 0.15;
const APART = 0.3;

/** Two dots closer together than this read as one dot. Not a physical rule — a legibility one, and
 *  the reason a second sensor takes the second-furthest corner rather than the same one. */
const CLEAR = 0.4;

/** Where along a wall a run of AV kit goes: the screen in the middle, the speakers out to the
 *  ends. Past five the index wraps rather than falling through to the grid: a sixth is offered the
 *  first one's point, finds it taken, and is stepped aside onto another wall by `CLEAR`. Said out
 *  loud because the comment used to promise a grid fallback that is not in the code, and the
 *  maintainer who goes looking for it while wondering why a sixth speaker is on the wrong wall
 *  will not find it. */
const SPREAD = [0.5, 0.2, 0.8, 0.35, 0.65];

/* ------------------------------------------------------------------ wall arithmetic */

type Wall = { a: PlanPoint; b: PlanPoint; len: number };

/** The room's own outline, not its bounding box.
 *
 *  An L's inner faces are walls somebody can hang a switch on, and the box frame runs straight
 *  through the bite. This is the one place in the editor that may read the outline rather than the
 *  frame: `lib/snap.ts` must use the frame because `PlanRoom::touches` does and an opening off it
 *  joins nothing, but nothing downstream reads a device's dot for adjacency. */
const edges = (poly: PlanPoint[]): Wall[] =>
  poly
    .map((a, i) => {
      const b = poly[(i + 1) % poly.length];
      return { a, b, len: Math.hypot(b.x - a.x, b.y - a.y) };
    })
    .filter((w) => w.len > 1e-9);

const alongWall = (w: Wall, t: number): PlanPoint =>
  ({ x: w.a.x + (w.b.x - w.a.x) * t, y: w.a.y + (w.b.y - w.a.y) * t });

/** How far along a wall a point projects, as a fraction, clamped to the wall's own ends. */
const paramOf = (w: Wall, p: PlanPoint): number => {
  const t = ((p.x - w.a.x) * (w.b.x - w.a.x) + (p.y - w.a.y) * (w.b.y - w.a.y)) / (w.len * w.len);
  return Math.min(1, Math.max(0, t));
};

const gapTo = (w: Wall, p: PlanPoint): number => {
  const q = alongWall(w, paramOf(w, p));
  return Math.hypot(q.x - p.x, q.y - p.y);
};

/**
 * A point on a wall, moved `by` metres to whichever side of it is the room.
 *
 * Tried both ways and tested with `contains` rather than worked out from the winding order: the
 * outlines in `plan.ts` are not all wound the same way, and a quarter turn reverses whichever way
 * they were. Getting the sign wrong puts every switch in the house on the neighbour's side of the
 * wall, which looks deliberate.
 */
function inward(w: Wall, p: PlanPoint, poly: PlanPoint[], by: number): PlanPoint | null {
  const nx = -(w.b.y - w.a.y) / w.len;
  const ny = (w.b.x - w.a.x) / w.len;
  for (const side of [1, -1]) {
    const q = { x: p.x + nx * by * side, y: p.y + ny * by * side };
    if (contains(poly, q)) return q;
  }
  return null;
}

const towards = (from: PlanPoint, to: PlanPoint, by: number): PlanPoint => {
  const d = Math.hypot(to.x - from.x, to.y - from.y) || 1;
  return { x: from.x + ((to.x - from.x) / d) * by, y: from.y + ((to.y - from.y) / d) * by };
};

const real = (p: PlanPoint | null): p is PlanPoint => p !== null;

/**
 * Where a device of this kind probably stands, best guess first.
 *
 * A list rather than a point, because the caller is the only thing that knows what is already
 * standing where: every candidate is tested with `contains` so nothing lands in an L's bite or a
 * U's slot, and a candidate too close to a dot already placed is passed over for the next one.
 *
 * `i` and `n` are the binding's index among the same kind in the same room. That is what makes two
 * switches by one door step apart, and it is order-dependent on the order `/project` lists devices
 * in — the same property `webui/src/layout.ts` already has, and one that stops mattering the
 * moment anybody drags.
 *
 * `openings` are the ones touching this room, tested by the caller with core's own `touches`.
 */
export function hint(
  kind: string,
  room: PlanRoom,
  openings: PlanOpening[],
  wall: number,
  i: number,
  n: number,
): PlanPoint[] {
  const poly = polygon(room);
  const box = { x: room.x, y: room.y, w: room.w, h: room.h };
  const mid = { x: box.x + box.w / 2, y: box.y + box.h / 2 };
  const walls = edges(poly);
  // Core's own slack, so a wall carries the openings core would say it carries.
  const slack = Math.max(wall, 0.05);

  const carries = (w: Wall, kinds?: readonly OpeningKind[]) =>
    openings.some((o) => (!kinds || kinds.includes(o.kind)) && gapTo(w, o) <= slack);

  /** Longest wall first, but every wall carrying one of `kinds` demoted behind every wall that
   *  does not. Never filtered away: a room whose every wall has a window still needs a thermostat
   *  somewhere, and an empty list would drop it into the middle of the floor instead. */
  const clearest = (kinds?: readonly OpeningKind[]) => {
    const byLength = [...walls].sort((a, b) => b.len - a.len);
    return [
      ...byLength.filter((w) => !carries(w, kinds)),
      ...byLength.filter((w) => carries(w, kinds)),
    ];
  };

  /** The midpoints of those walls, rotated by `i` so the second thermostat in a room is on a
   *  different wall from the first rather than on top of it. */
  const midpoints = (order: Wall[]) =>
    [...order.slice(i % Math.max(order.length, 1)), ...order.slice(0, i % Math.max(order.length, 1))]
      .map((w) => inward(w, alongWall(w, 0.5), poly, OFF_WALL))
      .filter(real);

  /**
   * The last resorts, in order: this device's own cell in the grid, then everybody else's, then
   * the deepest point of the outline.
   *
   * The grid is walked from this device's own cell so that a light whose cell falls in an L's bite
   * steps sideways into a free one instead of stacking — and so that when a room is too crowded
   * for the clearance rule to be satisfiable at all, each light still falls back to a cell of its
   * own and twelve lights are twelve dots rather than one.
   */
  const slots = Math.max(n, 1);
  const rest = [
    ...Array.from({ length: slots }, (_, k) => defaultDevice(box, (i + k) % slots, slots)),
    deepest(poly),
  ];

  if (BESIDE_A_DOOR.has(kind)) {
    // Nearest to the middle of the room: "the nearest door" has to be nearest to something, and
    // the room is the only thing a switch that has not been placed yet is near.
    const doors = [...openings.filter((o) => o.kind === "door")]
      .sort((a, b) => Math.hypot(a.x - mid.x, a.y - mid.y) - Math.hypot(b.x - mid.x, b.y - mid.y));
    const beside: PlanPoint[] = [];
    for (const door of doors) {
      const w = walls.find((x) => gapTo(x, door) <= slack);
      if (!w) continue;
      const t0 = paramOf(w, door);
      const step = (door.width / 2 + BESIDE + i * APART) / w.len;
      // Both sides of the door offered, nearer jamb first is not knowable — but a candidate that
      // runs off the end of the wall is dropped, which is what puts a switch on the inside of a
      // door in the corner of a room rather than in the wall next door.
      for (const side of [1, -1]) {
        const t = t0 + side * step;
        if (t < 0 || t > 1) continue;
        const p = inward(w, alongWall(w, t), poly, OFF_WALL);
        if (p) beside.push(p);
      }
    }
    // No doors drawn yet: the middle of the longest wall carrying nothing. Not the middle of the
    // floor — a switch in the middle of the floor is a dot nobody believes.
    return [...beside, ...midpoints(clearest()), ...rest];
  }

  if (kind === "sensor") {
    // A PIR goes in the corner you can see the whole room from, which is the one you do not walk
    // straight past. An archway counts as a door here: it is a way in.
    const doors = openings.filter((o) => o.kind === "door" || o.kind === "archway");
    const corners = poly
      .map((v) => ({
        v,
        far: doors.length ? Math.min(...doors.map((d) => Math.hypot(d.x - v.x, d.y - v.y))) : 0,
      }))
      .sort((a, b) => b.far - a.far)
      .map((c) => towards(c.v, mid, OFF_CORNER));
    return [...corners.slice(i), ...corners.slice(0, i), ...rest];
  }

  // A thermostat reads the room, so it must not read the window. Mid-span, chest height, on a wall
  // with nothing in it — which is where every thermostat in every house is.
  if (kind === "thermostat") return [...midpoints(clearest(["window"])), ...rest];

  if (AGAINST_A_WALL.has(kind)) {
    const t = SPREAD[i % SPREAD.length];
    return [
      ...clearest().map((w) => inward(w, alongWall(w, t), poly, OFF_WALL)).filter(real),
      ...rest,
    ];
  }

  // Lights, and anything this file has never heard of. `defaultDevice` is `webui/src/layout.ts`'s
  // grid — the same inset, the same cell arithmetic — so a bulb falls into the same shape of grid
  // in the configurator as it does on the wall panel.
  //
  // Not the same *cell*, and that is a real difference rather than an oversight: webui indexes a
  // room's **devices**, this indexes its bindings of one kind, so a room holding a two-binding
  // television counts four things there and two lights here. Making them agree would mean either
  // indexing devices here — which loses `i` per kind and puts two switches on top of each other,
  // the thing this file exists to avoid — or changing webui's key, which would move every bulb on
  // every wall panel in every house that has never been arranged. The moment anybody drags, the
  // stored point wins in both and the question stops being asked.
  return rest;
}

/**
 * One device's guess: the best candidate inside the room that nothing is already standing on.
 *
 * Falls back to the best candidate that is merely inside the room, and then to the last candidate
 * of all — `deepest`, which is inside the outline by construction. Crowding a room past the point
 * where the clearance rule can be met has to end in a dot somewhere rather than in no dot: a
 * device that silently is not drawn is a device nobody knows to place.
 */
export function place(
  kind: string,
  room: PlanRoom,
  openings: PlanOpening[],
  wall: number,
  i: number,
  n: number,
  taken: PlanPoint[],
): PlanPoint {
  const poly = polygon(room);
  const tries = hint(kind, room, openings, wall, i, n);
  const inside = tries.filter((p) => contains(poly, p));
  return (
    inside.find((p) => taken.every((q) => Math.hypot(p.x - q.x, p.y - q.y) >= CLEAR))
    ?? inside[0]
    ?? tries[tries.length - 1]
  );
}

/* ------------------------------------------------------------------ the whole house */

/**
 * Every binding in the house, with somewhere to draw it or a reason there is nowhere.
 *
 * Three rules that are not arithmetic:
 *
 * **A binding with no room, or whose room nobody has drawn, is not placed at all.** Guessing a
 * position for a device whose room has no shape puts a bulb in a wall and makes it look
 * deliberate. It goes to `adrift` and is put on the plan by hand.
 *
 * **Groups are skipped.** A group binding is an ordinary `light` binding on a group device (see
 * `core/src/group.rs`), so drawing both the group and its members shows three cans four times. The
 * members are the things in the room; the group is a way of addressing them.
 *
 * **A bridge is skipped too** — it lives in a cupboard and serves the whole house, which is the
 * argument `lib/project.ts` already makes for keeping it out of a room.
 */
export function dots(plan: Floorplan, project: Project): { placed: Dot[]; adrift: Adrift[] } {
  /** Which shape is a core room, and on which floor. First shape claiming a room wins, in storey
   *  order — `Floorplan::drawn` takes the first match too, and agreeing with it is what keeps the
   *  editor and the controller telling one story about where the kitchen is. */
  const shapes = new Map<number, { storey: Storey; shape: PlanRoom }>();
  for (const storey of plan.storeys) {
    for (const shape of storey.rooms) {
      if (shape.roomId != null && !shapes.has(shape.roomId)) shapes.set(shape.roomId, { storey, shape });
    }
  }

  /** Binding to core room, off `Room.bindings` rather than off `Binding.room` — the ids are the
   *  join, and the title is prose that two rooms are allowed to share. */
  const home = new Map<number, Room>();
  for (const room of project.rooms) for (const id of room.bindings) home.set(id, room);

  /** The openings touching each drawn shape, by core's own `touches`, worked out once. */
  const around = new Map<number, PlanOpening[]>();
  for (const [id, { storey, shape }] of shapes) {
    around.set(id, storey.openings.filter((o) => touches(shape, o.x, o.y, plan.wall)));
  }

  const queue = project.devices
    .filter((d) => !d.is_group)
    .flatMap((d) => d.bindings)
    .filter((b) => b.kind !== "bridge");

  /** `i` and `n` are per kind per room, so the two switches in the kitchen step apart from each
   *  other and not from the extractor fan. Counted over every binding including the arranged ones:
   *  dragging one light must not shuffle the rest of the grid out from under them. */
  const key = (b: { id: number; kind: string }) => `${home.get(b.id)?.id ?? "-"}:${b.kind}`;
  const counts = new Map<string, number>();
  for (const b of queue) counts.set(key(b), (counts.get(key(b)) ?? 0) + 1);

  const seen = new Map<string, number>();
  /**
   * What is already standing in each room, so a hint can step aside from it.
   *
   * Every arranged dot goes in before the first guess is made, and the separate pass is the whole
   * point. The queue is in device order with no sort, so filling this as bindings are met means a
   * guess only steps aside from the arranged dots whose bindings happen to come *earlier* — the
   * clearance rule then holds for one half of every pair and not the other. A television's screen
   * and its player are two bindings on one device: drag the player onto the AV wall and the screen
   * was guessed onto the identical point, one circle drawn under another, and the one underneath
   * cannot be grabbed with a pointer at all. `CLEAR` exists to stop exactly that and never saw the
   * point it had to step around.
   */
  const taken = new Map<number, PlanPoint[]>();
  for (const b of queue) {
    const at = plan.placement.devices[b.id];
    const room = home.get(b.id);
    if (at && room) taken.set(room.id, [...(taken.get(room.id) ?? []), at]);
  }
  const placed: Dot[] = [];
  const adrift: Adrift[] = [];

  for (const b of queue) {
    const i = seen.get(key(b)) ?? 0;
    seen.set(key(b), i + 1);
    const room = home.get(b.id) ?? null;
    const common = { binding: b.id, name: b.name, kind: b.kind };

    const arranged = plan.placement.devices[b.id];
    if (arranged) {
      // Kept whole, storey included. This is the one thing in the file that is not a guess, and
      // second-guessing it — re-homing it onto the floor its room is drawn on, say — would undo a
      // deliberate drag every time somebody moved a shape.
      placed.push({ ...common, ...arranged, room: room?.id ?? null, arranged: true });
      continue;
    }
    if (!room) {
      adrift.push({ ...common, why: "no room yet — set one in System Design" });
      continue;
    }
    const drawn = shapes.get(room.id);
    if (!drawn) {
      adrift.push({ ...common, why: `${room.title} is not drawn on any floor yet` });
      continue;
    }
    const at = place(
      b.kind, drawn.shape, around.get(room.id) ?? [], plan.wall,
      i, counts.get(key(b)) ?? 1, taken.get(room.id) ?? [],
    );
    taken.set(room.id, [...(taken.get(room.id) ?? []), at]);
    placed.push({ ...common, storey: drawn.storey.id, x: at.x, y: at.y, room: room.id, arranged: false });
  }

  return { placed, adrift };
}

/* ------------------------------------------------------------------ the check */

/**
 * Run by `npm run check`. In the module rather than in `place.check.ts` because `tsconfig.json`
 * excludes `src/lib/*.check.ts` from the build, so assertions written in the runner are never seen
 * by `tsc` and one that stopped compiling would pass in silence.
 */
export function check(): string {
  const ok = (c: boolean, why: string) => {
    if (!c) throw new Error(why);
  };
  const box: PlanRoom = {
    id: "r1", name: "Kitchen", shape: "rect", x: 1, y: 1, w: 5, h: 4,
    cut: { w: 0.5, h: 0.5 }, turn: 0, roomId: 2,
  };
  const wall = 0.2;
  /** A door in the middle of the bottom wall of that room. */
  const door: PlanOpening = { id: "o1", kind: "door", x: 3.5, y: 5, width: 0.9, along: "h" };
  /** How far a point is from the door itself — the leaf, not its centre. A switch sits beside the
   *  architrave, so measuring to the middle of a 90 cm door would call 15 cm "60". */
  const fromDoor = (p: PlanPoint) => {
    const t = Math.min(1, Math.max(0, (p.x - (door.x - 0.45)) / 0.9));
    return Math.hypot(door.x - 0.45 + t * 0.9 - p.x, door.y - p.y);
  };

  const poly = polygon(box);

  // The switch, and it is the assertion the whole file exists for. A dot in the middle of the
  // floor is what every plan that was imported rather than drawn looks like.
  const s0 = place("switch", box, [door], wall, 0, 2, []);
  ok(contains(poly, s0), `a switch landed outside the room: ${JSON.stringify(s0)}`);
  ok(fromDoor(s0) < 0.5, `a switch landed ${fromDoor(s0).toFixed(2)} m from its door`);
  const s1 = place("switch", box, [door], wall, 1, 2, [s0]);
  ok(contains(poly, s1), "the second switch landed outside the room");
  ok(Math.hypot(s1.x - s0.x, s1.y - s0.y) >= CLEAR, "two switches by one door stacked");

  // A room nobody has drawn a door on yet. Still a point, still inside — the wall it picks is
  // arbitrary, and a dot on a wall is a dot somebody moves rather than one they have to invent.
  const blind = place("switch", box, [], wall, 0, 1, []);
  ok(contains(poly, blind), "a switch in a room with no doors landed outside it");

  // Twelve lights, which is what a kitchen's downlights look like on the wire.
  const many = 12;
  const lamps: PlanPoint[] = [];
  for (let i = 0; i < many; i++) lamps.push(place("light", box, [door], wall, i, many, lamps));
  ok(lamps.every((p) => contains(poly, p)), "a light landed outside the room");
  ok(new Set(lamps.map((p) => `${p.x.toFixed(3)},${p.y.toFixed(3)}`)).size === many,
     "twelve lights did not land in twelve places");

  // The bite of an L, which is the shape the reported bug was about: the box's own grid runs
  // straight through it, so a candidate has to be tested against the outline and not the box.
  const ell: PlanRoom = { ...box, shape: "l", cut: { w: 0.5, h: 0.5 } };
  const bitten = polygon(ell);
  for (const kind of ["light", "switch", "sensor", "thermostat", "tv"]) {
    for (let i = 0; i < 6; i++) {
      const p = place(kind, ell, [door], wall, i, 6, []);
      ok(contains(bitten, p), `a ${kind} landed in the bite of an L at ${JSON.stringify(p)}`);
    }
  }

  // A sensor takes the corner furthest from the way in, and the second one takes the next.
  const eyes = [0, 1].reduce<PlanPoint[]>((seen, i) =>
    [...seen, place("sensor", box, [door], wall, i, 2, seen)], []);
  ok(eyes[0].y < box.y + box.h / 2, "a sensor sat by the door it is meant to watch");
  ok(Math.hypot(eyes[1].x - eyes[0].x, eyes[1].y - eyes[0].y) >= CLEAR, "two sensors stacked");

  // A thermostat is on the wall with no window in it.
  const glazed: PlanOpening = { id: "o2", kind: "window", x: 3.5, y: 1, width: 1.2, along: "h" };
  const stat = place("thermostat", box, [door, glazed], wall, 0, 1, []);
  ok(contains(poly, stat), "a thermostat landed outside the room");
  ok(Math.abs(stat.y - glazed.y) > OFF_WALL + 0.01, "a thermostat went on the window");

  /* ---------------------------------------------------------------- the whole house */

  const bind = (id: number, kind: string, name: string) => ({
    id, kind, name, state: "", values: {}, commands: [], states: [], events: [], room: null,
  });
  const device = (id: number, name: string, bindings: ReturnType<typeof bind>[], group = false) => ({
    id, name, driver_id: "demo", dummy: false, simulated: false, simulated_from: null,
    aliases: [], description: "", notes: [], facts: {},
    properties: {}, inherited: {}, missing: [],
    parent: null, children: [], group: null, members: [], is_group: group, bindings,
  });
  const project: Project = {
    house: { name: "Home", description: "", address: "", timezone: "UTC", timezone_configured: false,
      position: null, local_time: "00:00", sunrise: null, sunset: null, testing_mode: false,
      counts: { rooms: 2, devices: 4, automations: 0, scenes: 0, memories: 0 } },
    testing_mode: false, memory_count: 0,
    rooms: [
      { id: 2, key: "kitchen", title: "Kitchen", floor: "", aliases: [], description: "",
        labels: [], notes: [], learned: [], facts: {}, bindings: [10, 11] },
      { id: 9, key: "loft", title: "Loft", floor: "", aliases: [], description: "",
        labels: [], notes: [], learned: [], facts: {}, bindings: [12] },
    ],
    scenes: [], drivers: [], automations: [], discoverable: [], proxies: [], dev: false,
    devices: [
      device(1, "Downlights", [bind(10, "light", "Downlights")], true),
      device(2, "Fan switch", [bind(11, "switch", "Fan")]),
      device(3, "Loft light", [bind(12, "light", "Loft light")]),
      device(4, "Nowhere", [bind(13, "light", "Unassigned")]),
    ],
  };
  const plan: Floorplan = {
    w: 10.4, h: 7.3, wall,
    storeys: [{ id: "0", name: "Ground", level: 0, rooms: [box], openings: [door], items: [] }],
    placement: { rooms: {}, devices: {} },
  };

  const first = dots(plan, project);
  ok(first.placed.length === 1 && first.placed[0].binding === 11,
     `only the fan switch is drawable here, got ${JSON.stringify(first.placed.map((d) => d.binding))}`);
  ok(first.placed[0].storey === "0", "a dot landed on a floor its room is not drawn on");
  ok(!first.placed[0].arranged, "a guess claimed somebody had arranged it");
  // The group. Drawing it as well as its members shows the same three cans twice.
  ok(!first.adrift.some((a) => a.binding === 10) && !first.placed.some((d) => d.binding === 10),
     "a group binding was drawn on the plan");
  // A room with no shape, and a binding with no room. Neither is guessed at.
  ok(first.adrift.some((a) => a.binding === 12 && a.why.includes("Loft")),
     "a binding whose room has no shape was placed anyway");
  ok(first.adrift.some((a) => a.binding === 13), "a binding with no room was placed anyway");

  // And the precedence: arranged beats hinted, storey included.
  const dragged: Floorplan = {
    ...plan,
    storeys: [...plan.storeys, { id: "1", name: "First", level: 1, rooms: [], openings: [], items: [] }],
    placement: { rooms: {}, devices: { 11: { storey: "1", x: 2, y: 2 } } },
  };
  const after = dots(dragged, project).placed.find((d) => d.binding === 11);
  ok(after?.arranged === true && after.storey === "1" && after.x === 2,
     `an arranged dot was overruled by a guess: ${JSON.stringify(after)}`);

  // And the clearance rule against an arranged dot that comes *later* in the queue, which is the
  // half of it that used to be missing. A television's screen and its player are two bindings on
  // one device and both `tv`, so both are offered the same wall in the same order: drag the
  // player onto it and the screen has to step aside from a point it has not met yet.
  const av: Project = {
    ...project,
    rooms: [{ ...project.rooms[0], bindings: [10, 11, 14, 15] }, project.rooms[1]],
    devices: [...project.devices,
              device(5, "Television", [bind(14, "tv", "Screen"), bind(15, "tv", "Player")])],
  };
  /** The screen's own first choice: the middle of the longest wall with no door in it, stood off
   *  the wall. Arranging the *player* there is what puts the two on the same point. */
  const wall_ = { storey: "0", x: 3.5, y: 1 + OFF_WALL };
  const drawn = dots({ ...plan, placement: { rooms: {}, devices: { 15: wall_ } } }, av).placed;
  ok(drawn.some((d) => d.binding === 14), "the screen was not drawn at all");
  const screen = drawn.find((d) => d.binding === 14) ?? { x: -99, y: -99 };
  ok(Math.hypot(screen.x - wall_.x, screen.y - wall_.y) >= CLEAR,
     `a guess landed on an arranged dot further down the queue: ${JSON.stringify(screen)}`);

  return "place ok";
}
