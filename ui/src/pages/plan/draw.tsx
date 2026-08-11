/**
 * The drawn house, as SVG, in plan metres.
 *
 * Everything here is a pure function of a document and a unit: no state, no pointer handling,
 * no knowledge of what is selected beyond an `accent` flag. `Canvas.tsx` wraps these in the
 * focusable, `data-`tagged groups that make them clickable — the split is deliberate, because a
 * shape that also knows how it is grabbed is a shape that cannot be drawn twice on one page
 * (once live, once as a ghost) without dragging its gestures along.
 *
 * The originals are `webui/src/Shell.tsx`, and they are the same drawing on purpose: the
 * resident wall panel and this editor render the same document, and a designer whose output does
 * not match the thing it designs is worse than no designer. Two differences, both forced. The
 * plural wrappers (`Shell`, `Openings`, `Items`) are gone, because this page needs one room at a
 * time to wrap it; and webui's `--color-*` are Tailwind theme variables that do not exist in this
 * app, so the four colours are `--plan-*` tokens declared in `styles/plan.css`.
 *
 * Walls are the polygon's own stroke, centred on the outline. That is what gives the band an
 * architectural plan has, and it is why two rooms sharing an edge share one wall instead of
 * drawing two of them a hair apart. There is no wall object anywhere in this system, and an
 * opening is the floor colour painted back over that stroke at `wall * 1.08`.
 */

import type { PlanItem, PlanOpening, PlanRoom, Pose } from "../../api";
import { area, flight, label, path, polygon, reach, round } from "../../lib/plan";
import type { Lit } from "../../lib/scene";
import { area as showArea, length as showLength, type Unit } from "../../lib/units";
import { cx } from "../../lib/ui";

/**
 * The page's shared vocabulary, here because `draw.tsx` is the one module every other file on
 * this page already imports. Anywhere else and two of them would import each other.
 */
export type Tool =
  | "select" | "room" | "door" | "window" | "archway" | "halfwall" | "stairs" | "void"
  | "furniture";

/**
 * Which layer of the same drawing is showing.
 *
 * A layer rather than a second page, and that is the whole design of the lighting mode: the walls
 * dim, the fixtures light up, and everything underneath — the storey, the selection, the undo
 * stack, the save — is the one document it always was. A separate Lighting page would have needed
 * its own copy of the canvas, the floor selector and the read-before-save guard, and would then
 * have shown a plan drawn a minute ago.
 */
export type Layer = "draw" | "light";

/** What the inspector is describing. Ids are unique per kind across the whole document — core's
 *  `check` refuses otherwise — so a selection never has to say which floor it is on.
 *
 *  A device's id is its **binding** id written out, because that is what `Placement.devices` is
 *  keyed by and what every command names. A number would be a second kind of id for one of the
 *  four members of this union, and every `data-id` attribute is a string anyway. */
export type Sel = { kind: "room" | "opening" | "item" | "device"; id: string };

/* ------------------------------------------------------------------ rooms */

export function RoomShape({ room, wall }: { room: PlanRoom; wall: number }) {
  return (
    <path d={path(polygon(room))} fill="var(--plan-floor)" stroke="var(--plan-wall)"
          strokeWidth={wall} strokeLinejoin="miter" />
  );
}

/**
 * The name and the floor area, in the middle of the room.
 *
 * The area comes off the outline rather than the box, so an L reports the floor it actually has
 * — which is the whole reason for drawing an L.
 */
export function RoomLabel({ room, unit, accent }: {
  room: PlanRoom; unit: Unit; accent?: boolean;
}) {
  const at = label(room);
  return (
    <g pointerEvents="none" textAnchor="middle">
      <text x={round(at.x)} y={round(at.y)} fill={accent ? "var(--accent)" : "var(--plan-ink)"}
            fontSize={0.32} letterSpacing={0.02}>
        {room.name}
      </text>
      <text x={round(at.x)} y={round(at.y)} dy={0.42} fill="var(--plan-muted)" fontSize={0.26}>
        {showArea(area(polygon(room)), unit)}
      </text>
    </g>
  );
}

/* ------------------------------------------------------------------ what is in a wall */

/**
 * A door, a window, an archway, or a half wall.
 *
 * A door is the architect's quarter circle — a gap with the swing drawn in, so you can see which
 * way it opens. A window is the double line. An archway is the gap and nothing else, and a half
 * wall is the gap with a low band left in it. All four paint the gap first: that is what makes
 * any of them an opening rather than a symbol stuck on top of a wall.
 */
export function OpeningMark({ o, wall }: { o: PlanOpening; wall: number }) {
  const half = o.width / 2;
  const a = o.along === "h" ? { x: o.x - half, y: o.y } : { x: o.x, y: o.y - half };
  const b = o.along === "h" ? { x: o.x + half, y: o.y } : { x: o.x, y: o.y + half };

  // A shade proud of the wall, so antialiasing leaves no grey hairline in the hole.
  const gap = (
    <line x1={round(a.x)} y1={round(a.y)} x2={round(b.x)} y2={round(b.y)}
          stroke="var(--plan-floor)" strokeWidth={wall * 1.08} strokeLinecap="butt" />
  );

  if (o.kind === "window") {
    return (
      <>
        {gap}
        <line x1={round(a.x)} y1={round(a.y)} x2={round(b.x)} y2={round(b.y)}
              stroke="#7dd3fc" strokeWidth={Math.max(wall * 0.3, 0.04)} opacity={0.9} />
      </>
    );
  }

  // An archway is the wall stopping. No leaf, no swing, nothing in the hole — a cased opening
  // drawn as a closed door says the two rooms are separate, which is the opposite of what
  // somebody drew and the opposite of what core reads off it.
  if (o.kind === "archway") return gap;

  // A half wall is solid but low: a band down the middle of the gap, thin enough not to read as
  // wall and present enough not to read as a hole. The sill height it carries is deliberately not
  // drawn — a plan is a section at door height and has no way to say "waist high" that would not
  // be a lie about the other three kinds.
  if (o.kind === "halfwall") {
    return (
      <>
        {gap}
        <line x1={round(a.x)} y1={round(a.y)} x2={round(b.x)} y2={round(b.y)}
              stroke="var(--plan-wall)" strokeWidth={wall * 0.4} strokeLinecap="butt" />
      </>
    );
  }

  // The swing: a quarter turn from one jamb, hinged at the other.
  const sweep = o.along === "h"
    ? `M ${round(a.x)} ${round(a.y)} v ${round(-o.width)} A ${round(o.width)} ${round(o.width)} 0 0 1 ${round(b.x)} ${round(b.y)}`
    : `M ${round(a.x)} ${round(a.y)} h ${round(o.width)} A ${round(o.width)} ${round(o.width)} 0 0 1 ${round(b.x)} ${round(b.y)}`;
  return (
    <>
      {gap}
      <path d={sweep} fill="none" stroke="var(--plan-wall)" strokeWidth={0.03} opacity={0.8} />
    </>
  );
}

/* ------------------------------------------------------------------ stairs & voids */

/** The hatch a void is filled with. One `<defs>` for the page — a pattern re-declared per item
 *  is the same paint defined forty times, and SVG resolves the id to whichever came last. */
export function PlanDefs() {
  return (
    <defs>
      {/* A plan hatches anything you are not standing on. */}
      <pattern id="pl-void" width="0.34" height="0.34" patternUnits="userSpaceOnUse"
               patternTransform="rotate(45)">
        <line x1="0" y1="0" x2="0" y2="0.34" stroke="var(--plan-wall)" strokeWidth="0.05" />
      </pattern>
    </defs>
  );
}

/**
 * The things standing on a floor rather than being one: a flight of stairs, or the hole it comes
 * up through. Drawn over the rooms, because that is what they are.
 */
export function ItemMark({ item, wall }: { item: PlanItem; wall: number }) {
  const line = Math.max(wall * 0.22, 0.025);
  const box = { x: round(item.x), y: round(item.y), width: round(item.w), height: round(item.h) };

  // A sofa, a table, a fridge: the space it takes up, with its name in it and a nick on the side
  // it faces. No symbol per catalogue kind — the document carries a box, a quarter turn and a
  // name, and a drawn three-seater would be claiming to know a shape nothing recorded. The name
  // is the whole point of furniture being here: "which lights are near the sofa" is answerable
  // because a box on the plan says Sofa.
  //
  // The box is not rotated, exactly as a stairwell's is not: `w`/`h` are the rectangle **after**
  // the turn, the convention every shape in this document uses, so turning the rect as well would
  // apply the quarter twice. What the turn moves is the facing nick.
  if (item.kind === "furniture") {
    const c = { x: item.x + item.w / 2, y: item.y + item.h / 2 };
    const [dx, dy] = [[0, -1], [1, 0], [0, 1], [-1, 0]][item.turn % 4];
    const half = (Math.abs(dx) * item.w + Math.abs(dy) * item.h) / 2;
    const deep = Math.min(0.18, half * 0.5);
    const wide = Math.min(0.14, (Math.abs(dy) * item.w + Math.abs(dx) * item.h) / 4);
    const to = (out: number, side: number) =>
      `${round(c.x + dx * out - dy * side)} ${round(c.y + dy * out + dx * side)}`;
    return (
      <>
        <rect {...box} rx={Math.min(0.12, item.w / 8, item.h / 8)} className="pl-furniture" />
        <path className="pl-furniture-face" pointerEvents="none"
              d={`M ${to(half - 0.04, 0)} L ${to(half - 0.04 - deep, wide)} `
                + `L ${to(half - 0.04 - deep, -wide)} Z`} />
        <text x={round(c.x)} y={round(c.y)} dy={0.07} className="pl-furniture-name"
              textAnchor="middle" fontSize={0.2} pointerEvents="none">
          {item.name}
        </text>
      </>
    );
  }

  if (item.kind === "void") {
    return (
      <>
        {/* Paint the floor out first: a hatch over a floor still reads as floor. */}
        <rect {...box} fill="#0d1016" />
        <rect {...box} fill="url(#pl-void)" opacity={0.55} />
        <rect {...box} fill="none" stroke="var(--plan-wall)" strokeWidth={line}
              strokeDasharray="0.2 0.14" />
      </>
    );
  }

  const { treads, arrow } = flight(item);
  const tail = arrow[0];
  const head = arrow[arrow.length - 1];
  // The head is drawn from the *last leg's* direction, so it turns with the flight. Taking it
  // from tail to head would aim an L's arrowhead diagonally across the landing and into a wall.
  const dx = head.x - arrow[arrow.length - 2].x;
  const dy = head.y - arrow[arrow.length - 2].y;
  const len = Math.hypot(dx, dy) || 1;
  const [ux, uy] = [dx / len, dy / len];
  const wing = 0.16;

  return (
    <>
      <rect {...box} fill="var(--plan-floor)" stroke="var(--plan-wall)" strokeWidth={line} />
      {treads.map(([a, b], i) => (
        <line key={i} x1={round(a.x)} y1={round(a.y)} x2={round(b.x)} y2={round(b.y)}
              stroke="var(--plan-wall)" strokeWidth={line * 0.7} />
      ))}
      <path d={arrow.map((p, i) => `${i === 0 ? "M" : "L"} ${round(p.x)} ${round(p.y)}`).join(" ")}
            fill="none" stroke="var(--plan-ink)" strokeWidth={line * 0.8} strokeLinejoin="round"
            opacity={0.85} />
      <path
        d={`M ${round(head.x)} ${round(head.y)} L ${round(head.x - ux * wing + uy * wing * 0.7)} ${round(head.y - uy * wing - ux * wing * 0.7)} M ${round(head.x)} ${round(head.y)} L ${round(head.x - ux * wing - uy * wing * 0.7)} ${round(head.y - uy * wing + ux * wing * 0.7)}`}
        fill="none" stroke="var(--plan-ink)" strokeWidth={line * 0.8} opacity={0.85} />
      {/* Which way it goes, beside the tail — the one thing a flight must say. */}
      <text x={round(tail.x)} y={round(tail.y)} dy={0.3} textAnchor="middle"
            fill="var(--plan-muted)" fontSize={0.26} pointerEvents="none">
        {item.going === "up" ? "UP" : "DN"}
      </text>
    </>
  );
}

/* ------------------------------------------------------------------ devices */

/**
 * One device, as a dot with its name under it.
 *
 * Dashed and faded until somebody has dragged it, and that is the whole of the affordance: a
 * guessed position and a decided one have to be told apart at a glance, or the drawing stops
 * saying which of the forty dots anybody ever looked at. `lib/place.ts` explains why nothing
 * writes the guess down.
 *
 * A bare dot, deliberately. There is no fixture type, no mounting height and no beam angle
 * anywhere in the document, so a pendant and a downlight have nothing to draw differently with —
 * and a symbol that implies otherwise is a drawing that lies. `Placement.fixtures` is the named
 * upgrade path when there is a calculation that consumes one.
 */
export function DeviceMark({ at, name, ghost }: {
  at: { x: number; y: number }; name: string; ghost: boolean;
}) {
  return (
    <>
      <circle className={cx("pl-dot", ghost && "ghost")} cx={round(at.x)} cy={round(at.y)}
              r={0.16} />
      <text className="pl-dot-name" x={round(at.x)} y={round(at.y)} dy={0.42} textAnchor="middle"
            fontSize={0.19} opacity={ghost ? 0.65 : 1} pointerEvents="none">
        {name}
      </text>
    </>
  );
}

/**
 * What one device sees, or lights, from where it stands.
 *
 * Under the dots and never a press target: it is up to sixty square metres of ink over the middle
 * of the drawing, and a room you cannot click because a sensor can see it is worse than no
 * coverage drawn at all.
 *
 * The one thing on this page that draws a fact nobody can see in the house. That is the whole
 * argument for it: a sensor in the corner of a through-room does not reach the far end, a lamp in
 * the hall does not light the landing, and until this was drawn the only way to find out was to
 * read the automation preview and take its word. `Floorplan::covered_rooms` decides from the same
 * two numbers, so what is shaded here is what core will say is covered — minus the walls, which
 * core subtracts off the openings and this deliberately does not: a wedge clipped at every shut
 * door is a picture of the algorithm, and what somebody setting a range needs is the range.
 */
export function CoverageMark({ at, sel }: { at: Pose; sel: boolean }) {
  const d = reach(at);
  if (!d) return null;
  return <path className={cx("pl-reach", sel && "sel")} d={d} pointerEvents="none" />;
}

/* ------------------------------------------------------------------ the lighting layer */

/** A light where it stands, and what it is showing there. `Lit` is composed-first: what the
 *  fixture has been told for the scene being written, falling back to what it is reporting. */
export type Fixture = Lit & { binding: number; name: string; x: number; y: number };

/**
 * One light, coloured by what it is doing.
 *
 * The same bare dot the draw layer uses, lit. There is still no fixture type, no mounting height
 * and no beam angle anywhere in the document — a pendant and a downlight have nothing to draw
 * differently with, and a downlight symbol buys nothing at all until there is a lux calculation
 * behind it to consume the aim and the throw. `Placement.fixtures` is the named upgrade path.
 *
 * ponytail: a dot with a halo. Add `Placement.fixtures` — a type, a mounting height and an aim per
 * binding, `#[serde(default, skip_serializing_if)]` beside `devices` so every plan drawn before it
 * round-trips byte for byte — the day something computes lux from it. Not before: a symbol that
 * implies a beam nothing has calculated is a drawing that lies.
 *
 * Three states, and they are three because "off" and "nothing reported" are different answers. A
 * lit fixture is filled and haloed; one that is off is a hollow ring; one that has never said
 * anything is a dashed ring, the same grammar the draw layer already uses for a guessed position.
 */
export function FixtureMark({ at, sel }: { at: Fixture; sel: boolean }) {
  const level = at.level;
  const lit = (level ?? 0) > 0;
  return (
    <>
      {/* The halo is what makes the drawing read as a lit room rather than as a chart of dots, and
          it is the only thing on this page blurred in screen pixels rather than in metres — which
          is right: a glow is a property of the picture, not of the house, so it should not grow
          when somebody zooms in on one lamp. */}
      {lit && (
        <circle className="pl-glow" cx={round(at.x)} cy={round(at.y)} r={0.8} fill={at.hex}
                opacity={0.12 + (level! / 100) * 0.45} />
      )}
      {/* Something to press. The ring is 34 cm across and hollow when the fixture is off, so on a
          whole-house view its only hit area is a stroke a few pixels wide — and a fixture nobody
          can click is a fixture nobody can put in a scene. */}
      <circle cx={round(at.x)} cy={round(at.y)} r={0.34} fill="transparent" />
      <circle className={cx("pl-fixture", sel && "sel", !lit && (level === null ? "mute" : "out"))}
              cx={round(at.x)} cy={round(at.y)} r={0.17}
              fill={lit ? at.hex : "none"} stroke={at.hex}
              fillOpacity={lit ? 0.3 + (level! / 100) * 0.7 : 0} />
      <text className="pl-fixture-name" x={round(at.x)} y={round(at.y)} dy={0.44}
            textAnchor="middle" fontSize={0.19} pointerEvents="none">
        {at.name}{level === null ? "" : ` ${Math.round(level)}%`}
      </text>
    </>
  );
}

/**
 * The room filled with what its lights add up to.
 *
 * This is the whole reason lighting is designed on a plan and not in a list: the wash tracks the
 * **composed** level, so the drawing shows the scene before anything in the house has moved. There
 * is no dry run anywhere in core — every command goes out to the hardware — so a picture is the
 * only preview there can be that does not switch somebody's lights on.
 *
 * Screen-blended rather than laid over the floor at an opacity, so two washes of different colours
 * meeting in an open plan brighten each other the way light does instead of the later one hiding
 * the earlier.
 */
export function RoomWash({ room, at }: { room: PlanRoom; at: Lit }) {
  const level = at.level ?? 0;
  if (level <= 0) return null;
  return (
    <path className="pl-wash" d={path(polygon(room))} fill={at.hex}
          opacity={0.05 + (level / 100) * 0.28} pointerEvents="none" />
  );
}

/* ------------------------------------------------------------------ dimensions */

const TICK = 0.12;
const RULE = "#4ade80";

const rounded = (o: Record<string, number>) =>
  Object.fromEntries(Object.entries(o).map(([k, v]) => [k, round(v)]));

/**
 * One measured span, drawn the way a plan draws it: a tick at each end, a run between them, and
 * the number sitting on the run.
 *
 * `side` is the coordinate of the run itself — the height of a horizontal chain, or the left
 * edge of a vertical one.
 */
export function Dimension({ from, to, side, unit, along }: {
  from: number; to: number; side: number; unit: Unit;
  /** `h` measures left to right at height `side`; `v` measures top to bottom at `side`. */
  along: "h" | "v";
}) {
  const span = Math.abs(to - from);
  // Sub-centimetre spans are rounding, not walls, and their labels only collide with the real
  // ones.
  if (span < 0.01) return null;
  const mid = (from + to) / 2;

  return (
    <g stroke={RULE} strokeWidth={0.02} fill="none">
      <line {...rounded(along === "h"
        ? { x1: from, y1: side, x2: to, y2: side }
        : { x1: side, y1: from, x2: side, y2: to })} />
      {[from, to].map((at) => (
        <line key={at} {...rounded(along === "h"
          ? { x1: at, y1: side - TICK / 2, x2: at, y2: side + TICK / 2 }
          : { x1: side - TICK / 2, y1: at, x2: side + TICK / 2, y2: at })} />
      ))}
      <text x={round(along === "h" ? mid : side)} y={round(along === "h" ? side : mid)} dy={-0.08}
            transform={along === "v" ? `rotate(-90 ${round(side)} ${round(mid)})` : undefined}
            textAnchor="middle" stroke="none" fill={RULE} fontSize={0.26}>
        {showLength(span, unit)}
      </text>
    </g>
  );
}

/**
 * The chain along one room's box: the segments its outline actually steps at, and — when there is
 * more than one — the whole span under them.
 *
 * That second row is what makes a chain a chain rather than a caption. It is also why the shapes
 * are parametric: the steps are known, not measured off a drawing.
 */
export function Chain({ room, unit, gap }: { room: PlanRoom; unit: Unit; gap: number }) {
  const points = polygon(room);
  const xs = [...new Set(points.map((p) => round(p.x)))].sort((a, b) => a - b);
  const ys = [...new Set(points.map((p) => round(p.y)))].sort((a, b) => a - b);

  return (
    <g pointerEvents="none">
      {xs.slice(0, -1).map((x, i) => (
        <Dimension key={`x${x}`} from={x} to={xs[i + 1]} side={room.y - gap} unit={unit} along="h" />
      ))}
      {xs.length > 2 && (
        <Dimension from={room.x} to={room.x + room.w} side={room.y - gap * 2.2} unit={unit}
                   along="h" />
      )}
      {ys.slice(0, -1).map((y, i) => (
        <Dimension key={`y${y}`} from={y} to={ys[i + 1]} side={room.x - gap} unit={unit} along="v" />
      ))}
      {ys.length > 2 && (
        <Dimension from={room.y} to={room.y + room.h} side={room.x - gap * 2.2} unit={unit}
                   along="v" />
      )}
    </g>
  );
}

/** The extents of the floor on show, so the plan always says how big it is. One storey's rooms
 *  rather than the whole document's: a building is not as wide as its widest floor everywhere,
 *  and a dimension line spanning two floors measures nothing. */
export function Extents({ rooms, wall, unit }: { rooms: PlanRoom[]; wall: number; unit: Unit }) {
  if (rooms.length === 0) return null;
  const points = rooms.flatMap(polygon);
  const x0 = Math.min(...points.map((p) => p.x));
  const x1 = Math.max(...points.map((p) => p.x));
  const y0 = Math.min(...points.map((p) => p.y));
  const y1 = Math.max(...points.map((p) => p.y));
  const gap = Math.max(wall * 3, 0.5);

  return (
    <g pointerEvents="none" opacity={0.8}>
      <Dimension from={x0} to={x1} side={y1 + gap} unit={unit} along="h" />
      <Dimension from={y0} to={y1} side={x1 + gap} unit={unit} along="v" />
    </g>
  );
}
