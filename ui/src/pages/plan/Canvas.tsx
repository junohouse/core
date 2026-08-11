/**
 * The drawing board: one `<svg>` whose `viewBox` is metres, and the only file on this page that
 * knows a pixel exists.
 *
 * That boundary is the point. Everything under the `viewBox` — `draw.tsx`, `lib/plan.ts`,
 * `lib/snap.ts`, the document itself — is in metres, and nothing below here has to be told how
 * wide the panel ended up. What crosses the line goes through `getScreenCTM()`: the browser's own
 * screen-to-user transform, which is exact under any `preserveAspectRatio` and a great deal less
 * code than working the letterboxing out by hand.
 *
 * ## Zoom and pan are not optional
 *
 * `MAX_PLAN` is 60 m. A fixed `viewBox="0 0 w h"` in the middle column of a three-panel layout
 * puts a 5 cm snap step below one device pixel on a 60 m canvas, which makes snapping — the whole
 * difference between this and a diagram editor — invisible and untrustworthy at exactly the size
 * where it matters most.
 *
 * ## Hit-testing is the DOM's
 *
 * Every drawn object is a `<g>` carrying `data-kind`/`data-id`, and a press reads
 * `closest("[data-kind]")`. That is most of why this is SVG and not a canvas: there is no
 * hand-written point-in-shape pass to keep in step with the drawing, focus and `aria-label` come
 * free, and a keyboard reaches every object without a parallel model of what is where.
 */

import {
  useEffect, useRef, type DragEvent as ReactDragEvent,
  type PointerEvent as ReactPointerEvent, type ReactNode, type WheelEvent,
} from "react";
import type { Floorplan, PlanItem, PlanOpening, PlanRoom, Storey, Underlay } from "../../api";
import type { Dot } from "../../lib/place";
import { clamp, path, polygon } from "../../lib/plan";
import { PLAN_MIME } from "../../lib/plandrop";
import type { Lit } from "../../lib/scene";
import type { Unit } from "../../lib/units";
import { activate, cx } from "../../lib/ui";
import {
  Chain, CoverageMark, DeviceMark, Extents, FixtureMark, ItemMark, OpeningMark, PlanDefs,
  RoomLabel, RoomShape, RoomWash, type Fixture, type Layer, type Sel, type Tool,
} from "./draw";

export type Spot = { x: number; y: number };
export type Box = { x: number; y: number; w: number; h: number };

/** What a press landed on. A resize handle is a target like any other so that one `closest()`
 *  answers both questions — otherwise a press has to be tested against the handles first and the
 *  shapes second, and the two orders disagree at the corner where it matters. */
export type Target = Sel | { kind: "handle"; corner: number } | null;

/** What a gesture is drawing but has not committed. A box for anything dragged out corner to
 *  corner; a spot for an opening, which is a press on a wall and has to refuse in place when
 *  there is no wall under it. */
export type Draft =
  | ({ kind: "box" } & Box)
  | { kind: "spot"; x: number; y: number; ok: boolean };

/** Modifier state, read once at the source. Shift forces the axis lock in `lib/snap.ts`; alt is
 *  what suspends snapping for the one wall that genuinely is 7 cm off its neighbour. */
export type Mods = { shift: boolean; alt: boolean };

/**
 * Everything the lighting layer adds to the same drawing. Worked out by the page, which is the
 * only thing that holds both the composition and the live project; this file draws it.
 */
export type LightLayer = {
  /** The lights on this floor, already coloured. Only `kind === "light"`, and groups already
   *  dropped by `lib/place.ts` — drawing a group as well as its members shows three cans four
   *  times, and telling both in one scene sends the same bulb two levels. */
  fixtures: Fixture[];
  /** What each drawn shape's lights add up to, by shape id. Absent means nothing lit in it. */
  wash: Record<string, Lit>;
  /** The shapes a capture would cover, by shape id: the room somebody picked plus everything an
   *  archway joins it to. Highlighted *before* the button is pressed, because widening is what
   *  core does silently and this is the one screen that can show it. */
  space: Set<string>;
};

/**
 * The scan being traced over, drawn under everything.
 *
 * `w`/`h` are the box **after** rotation, the same convention `PlanRoom` uses and for the same
 * reason: the handles, the extents and anything measuring the picture all want the rectangle it
 * actually occupies on the page, not the one it would occupy if nobody had turned it. So the
 * `<image>` is laid out in the box before rotation — swapped on an odd quarter — and turned about
 * the box's own centre, which leaves it exactly inside the box the document describes.
 *
 * `preserveAspectRatio="none"` is safe *because* nothing ever changes the aspect of the box against
 * the aspect of the picture: it arrives at the picture's own ratio from `fitUnderlay`, `calibrate`
 * scales both axes by one number and caps the factor rather than the sides, and `turnUnderlay`
 * transposes `w`/`h` with the turn so that the layout box below stays the picture's own shape. Were
 * any of those ever not true, this would silently stretch the drawing somebody is tracing — which is
 * exactly what a turn did before `turnUnderlay` existed, by the square of the aspect ratio.
 */
function UnderlayImage({ href, at }: { href: string; at: Underlay }) {
  const cx_ = at.x + at.w / 2;
  const cy_ = at.y + at.h / 2;
  const odd = (at.turn ?? 0) % 2 === 1;
  const [w, h] = odd ? [at.h, at.w] : [at.w, at.h];
  return (
    <image className="pl-underlay" href={href}
           x={cx_ - w / 2} y={cy_ - h / 2} width={w} height={h}
           transform={`rotate(${(at.turn ?? 0) * 90} ${cx_} ${cy_})`}
           preserveAspectRatio="none" opacity={at.fade || 0.35}
           // Never a press target. The whole job of this picture is to be traced over, and a
           // full-page rectangle above the page and below the rooms would otherwise swallow every
           // press that was meant to clear the selection.
           pointerEvents="none" />
  );
}

/** How far, in **pixels**, a snap reaches. Turned into metres against the live zoom before it
 *  reaches `snap()` — a fixed metre radius is a whole room at 3 m across and invisible at 60. */
const SNAP_PX = 14;

/** The zoom range, as a multiple of "the whole canvas fits". Below a quarter the plan is a stamp;
 *  above sixteen a 5 cm step is a centimetre of screen and there is nothing left to see. */
const ZOOM_MIN = 0.25;
const ZOOM_MAX = 16;

/**
 * A focusable, hit-testable wrapper around one drawn object.
 *
 * At module scope rather than inside `Canvas`, which is not a style preference: a component
 * declared during render is a new type on every render, so React unmounts and remounts every
 * object in the drawing on every pointermove — and focus, which is the whole keyboard story here,
 * would be dropped sixty times a second.
 *
 * `role="button"` with a real label rather than a `<title>`: a drafting surface a screen reader
 * cannot enumerate is one it cannot use, and this is the page in the app most likely to have that
 * quietly cut.
 */
function Pick({ kind, id, on, label, onSelect, children }: {
  kind: Sel["kind"];
  id: string;
  on: boolean;
  label: string;
  onSelect: (sel: Sel) => void;
  children: ReactNode;
}) {
  return (
    <g role="button" tabIndex={0} data-kind={kind} data-id={id}
       className={cx("pl-pick", on && "sel")} aria-label={label}
       // Enter and Space, because Tab alone is not enough here. An SVG `<g>` with a `tabindex` is
       // focusable and `document.activeElement` moves to it, but the focus event does not always
       // arrive — so selection cannot hang off focus alone or the keyboard path silently stops
       // working on whichever browser skips it. `onFocus` stays as the nicety it is: where it
       // does fire, tabbing through the plan reads out each object as you pass it.
       onKeyDown={(e) => activate(e, () => onSelect({ kind, id }))}
       onFocus={() => onSelect({ kind, id })}>
      {children}
    </g>
  );
}

export function Canvas({
  plan, storey, dots, sel, tool, unit, view, setView, draft, setNear, grid, layer, light, coverage,
  underlay, calib, proposed,
  onDown, onMove, onUp, onDragTo, onDragOut, onDropAt, onDropFile, onSelect, describe,
}: {
  plan: Floorplan;
  storey: Storey;
  layer: Layer;
  /** The scan to trace over, and where the controller serves its bytes from. Null when there is
   *  none, which is nearly always. */
  underlay: { href: string; at: Underlay } | null;
  /** The points picked so far while setting the scan's scale — none, one, or two. Non-null is what
   *  makes this the calibration cursor rather than the drawing one. */
  calib: Spot[] | null;
  /** What an import currently proposes, drawn over the drawing and in nothing that has been saved.
   *  Not a `Draft`: a draft is one thing a gesture is part-way through, and this is a whole floor
   *  somebody is deciding about — so it is drawn with the real ink, which is the only way to judge
   *  whether the recognition got it right. */
  proposed: { rooms: PlanRoom[]; openings: PlanOpening[]; items: PlanItem[] } | null;
  /** Null on the draw layer. Non-null is what makes this the lighting drawing. */
  light: LightLayer | null;
  /** Show every posed device's reach, not only the selected one's. A toggle rather than a third
   *  layer: which rooms a sensor sees is a question you ask *while* moving it or *while* setting
   *  a scene, so it has to be able to be on at the same time as either. */
  coverage: boolean;
  /** The devices standing on **this** floor, already filtered by the page. A dot on another
   *  storey is not drawn faintly or greyed — it is not drawn, because a plan is one floor and a
   *  bulb from upstairs hanging over the kitchen is a drawing that says something false. */
  dots: Dot[];
  sel: Sel | null;
  tool: Tool;
  unit: Unit;
  view: Box;
  setView: (v: Box) => void;
  draft: Draft | null;
  /** The snap radius in **metres** at the current zoom, handed up on every press so the page's
   *  snapping is in the same units it draws in. A callback rather than a number because it
   *  changes with every wheel notch and only the transform knows by how much. */
  setNear: (metres: number) => void;
  grid: number;
  onDown: (at: Spot, target: Target, mods: Mods) => void;
  onMove: (at: Spot, mods: Mods) => void;
  onUp: (at: Spot, mods: Mods) => void;
  /** A drag out of the tool strip or the device list, hovering, in metres. The page turns it into
   *  a ghost; this file's whole part in it is the same screen-to-metres transform a press gets. */
  onDragTo: (at: Spot, mods: Mods) => void;
  /** The cursor has left the board. Whatever ghost is up has to go with it. */
  onDragOut: () => void;
  /** Let go over the board. The payload is handed over unread: what a drag means is
   *  `lib/plandrop.ts`'s to say, and this file knows about pixels. */
  onDropAt: (at: Spot, mods: Mods, payload: string) => void;
  /** A file dragged in off the desktop — a scan to trace over, or a drawing to import. Separate
   *  from `onDropAt` because it is not one of this app's own drags at all: there is no `PLAN_MIME`
   *  payload to read, only a file, and where it lands has nothing to do with the pointer. Which of
   *  the two it is is the page's to decide, along with what to say about a file that is neither —
   *  this file knows about pixels. */
  onDropFile: (file: File) => void;
  onSelect: (sel: Sel | null) => void;
  /** The sentence a screen reader hears for an object. Built by the page, which is the only thing
   *  that knows the unit and the storey's name. */
  describe: (sel: Sel) => string;
}) {
  const svg = useRef<SVGSVGElement>(null);
  const panning = useRef<Spot | null>(null);
  const dragging = useRef(false);

  /**
   * Space as a pan modifier, in a ref rather than in state.
   *
   * State would re-render the whole drawing twice per press for something no pixel depends on
   * until a drag starts. The `blur` reset is not tidiness: alt-tabbing with the key down means
   * the `keyup` is delivered to another window, and the board comes back stuck in pan mode.
   */
  const space = useRef(false);
  useEffect(() => {
    const dn = (e: KeyboardEvent) => { if (e.code === "Space") space.current = true; };
    const up_ = (e: KeyboardEvent) => { if (e.code === "Space") space.current = false; };
    const off = () => { space.current = false; };
    window.addEventListener("keydown", dn);
    window.addEventListener("keyup", up_);
    window.addEventListener("blur", off);
    return () => {
      window.removeEventListener("keydown", dn);
      window.removeEventListener("keyup", up_);
      window.removeEventListener("blur", off);
    };
  }, []);

  /** Screen to metres, through the browser's own transform. Doing this by hand means
   *  reimplementing `preserveAspectRatio`'s letterboxing, and being a few pixels out on a
   *  drafting surface is being wrong. */
  const metres = (e: { clientX: number; clientY: number }): Spot => {
    const ctm = svg.current?.getScreenCTM();
    if (!ctm) return { x: 0, y: 0 };
    const p = new DOMPoint(e.clientX, e.clientY).matrixTransform(ctm.inverse());
    return { x: p.x, y: p.y };
  };

  /** Metres per pixel, off the same transform: `a` is the horizontal scale of the screen CTM. */
  const perPixel = () => {
    const a = svg.current?.getScreenCTM()?.a;
    return a ? 1 / a : view.w / 800;
  };

  const targetOf = (e: ReactPointerEvent): Target => {
    const el = (e.target as Element).closest("[data-kind]");
    const kind = el?.getAttribute("data-kind");
    if (kind === "handle") return { kind, corner: Number(el?.getAttribute("data-corner")) };
    if (kind === "room" || kind === "opening" || kind === "item" || kind === "device") {
      return { kind, id: el?.getAttribute("data-id") ?? "" };
    }
    return null;
  };

  const down = (e: ReactPointerEvent<SVGSVGElement>) => {
    // Middle button pans, always, whatever tool is up. It is the one gesture a drafting tool may
    // not make you choose a mode for.
    if (e.button === 1) {
      e.preventDefault();
      panning.current = metres(e);
      e.currentTarget.setPointerCapture(e.pointerId);
      return;
    }
    if (e.button !== 0) return;
    // Space held turns any drag into a pan, which is the other half of the same convention.
    if (space.current) {
      panning.current = metres(e);
      e.currentTarget.setPointerCapture(e.pointerId);
      return;
    }
    e.currentTarget.setPointerCapture(e.pointerId);
    setNear(SNAP_PX * perPixel());
    dragging.current = true;
    onDown(metres(e), targetOf(e), { shift: e.shiftKey, alt: e.altKey });
  };

  const move = (e: ReactPointerEvent<SVGSVGElement>) => {
    if (panning.current) {
      // Read the pointer's world position *before* the view moves, then shift the view by the
      // difference. Panning by a pixel delta divided by the scale drifts, because the scale it
      // divides by is the one from the frame it is compensating for.
      const at = metres(e);
      setView({ ...view, x: view.x - (at.x - panning.current.x), y: view.y - (at.y - panning.current.y) });
      return;
    }
    if (!dragging.current) return;
    setNear(SNAP_PX * perPixel());
    onMove(metres(e), { shift: e.shiftKey, alt: e.altKey });
  };

  const up = (e: ReactPointerEvent<SVGSVGElement>) => {
    if (panning.current) {
      panning.current = null;
      return;
    }
    if (!dragging.current) return;
    dragging.current = false;
    onUp(metres(e), { shift: e.shiftKey, alt: e.altKey });
  };

  /**
   * Zoom about the cursor, not about the middle.
   *
   * Scaling the `viewBox` about the world point under the pointer keeps that point under the
   * pointer even with `meet` letterboxing: the visible region and the `viewBox` share a centre
   * and scale together, so the same transform applies to both.
   */
  const wheel = (e: WheelEvent<SVGSVGElement>) => {
    const at = metres(e);
    const w = clamp(view.w * Math.exp(e.deltaY * 0.0015), plan.w / ZOOM_MAX, plan.w / ZOOM_MIN);
    const scale = w / view.w;
    setView({
      x: at.x + (view.x - at.x) * scale,
      y: at.y + (view.y - at.y) * scale,
      w,
      h: view.h * scale,
    });
  };

  /**
   * A drag hovering over the board.
   *
   * `preventDefault` is not a nicety: the default action for a `dragover` is "refuse", so without
   * it the cursor shows a no-entry sign and `drop` is never dispatched at all — the drag simply
   * does nothing and there is no error anywhere to explain why. `dropEffect` is the other half of
   * saying yes, and it is what makes the cursor say *copy* rather than *move*, which is what a
   * drop out of a palette actually does: the strip keeps its buttons.
   */
  const over = (e: ReactDragEvent<SVGSVGElement>) => {
    // A file dragged in off the desktop, which is how a scan arrives. Claimed here rather than by
    // `PackageDropZone`, which listens on the window for `.junodrv` packages: its own handler
    // ignores anything that is not one, so a PNG would otherwise reach the browser's default and
    // navigate the whole app away to the image.
    //
    // `types` and not `items`: during a `dragover` the browser refuses to say what a file is
    // called or how big it is — that is only readable on the drop — so "a file is coming" is the
    // most that can be known while there is still time to say yes.
    if (e.dataTransfer.types.includes("Files")) {
      e.preventDefault();
      e.dataTransfer.dropEffect = "copy";
      return;
    }
    // Only ours. A `.junodrv` dragged in off the desktop belongs to `PackageDropZone`, which
    // listens on the window, and a `preventDefault` here is this board claiming it.
    if (!e.dataTransfer.types.includes(PLAN_MIME)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "copy";
    setNear(SNAP_PX * perPixel());
    onDragTo(metres(e), { shift: e.shiftKey, alt: e.altKey });
  };

  // Only the devices this layer is actually drawing. The lighting layer replaces the dots with
  // the fixtures, so a sensor's wedge there would be a cone coming out of nothing with no dot
  // under it to select and no panel that says anything about it.
  const reaching = light ? dots.filter((d) => light.fixtures.some((f) => f.binding === d.binding))
    : dots;
  const handle = view.w * 0.012;
  // Nothing is resized, dimensioned or dragged out corner to corner on the lighting layer: the
  // tool strip is not up, and handles on a room somebody is lighting are handles they can only
  // press by accident.
  const drawing = layer === "draw";
  const selBox = drawing && sel && sel.kind !== "opening" ? boxOf(storey, sel) : null;
  const selRoom = drawing && sel?.kind === "room"
    ? storey.rooms.find((r) => r.id === sel.id) : undefined;

  return (
    <svg ref={svg}
         className={cx("pl-canvas", `tool-${tool}`, `layer-${layer}`, calib && "calibrating")}
         viewBox={`${view.x} ${view.y} ${view.w} ${view.h}`}
         onPointerDown={down} onPointerMove={move} onPointerUp={up} onPointerCancel={up}
         onWheel={wheel}
         onDragOver={over}
         // `dragleave` fires crossing from the page onto a room drawn on it, and again onto the
         // next one — testing where the cursor went is what stops the ghost blinking off between
         // every two shapes it passes over. `contains(null)` is false, so genuinely leaving the
         // board still clears it.
         onDragLeave={(e) => {
           if (!e.currentTarget.contains(e.relatedTarget as Node | null)) onDragOut();
         }}
         onDrop={(e) => {
           // A file wins over a payload, because a drag carrying a file carries no `PLAN_MIME` at
           // all.
           const file = e.dataTransfer.files[0];
           // Except the one file this page cannot read. `PackageDropZone` listens on the window so
           // that a `.junodrv` installs from anywhere at all, and it steps aside for anything
           // already claimed — so claiming this one would leave a package dropped on the largest
           // surface on the tab answered by a red "not something this can read" and nothing else.
           // Left unclaimed here, its handler sees the drop and opens the inspect-then-install
           // dialog. The `dragover` above still claims it, because during a `dragover` the browser
           // will not say what a file is called and refusing to claim would mean no `drop` fires at
           // all — the cost is that the "Drop to install" overlay does not appear over the board.
           if (file && /\.junodrv$/i.test(file.name)) return;
           e.preventDefault();
           if (file) { onDropFile(file); return; }
           onDropAt(metres(e), { shift: e.shiftKey, alt: e.altKey },
                    e.dataTransfer.getData(PLAN_MIME));
         }}
         // Native scrolling and the browser's own pan/zoom would fight every gesture here, and a
         // context menu on a middle-drag ends the pan halfway through it.
         style={{ touchAction: "none" }}
         onContextMenu={(e) => e.preventDefault()}
         role="application"
         aria-label={`${storey.name}, floor plan drawing board`}>
      <PlanDefs />
      {grid > 0 && (
        <defs>
          <pattern id="pl-grid" width={grid} height={grid} patternUnits="userSpaceOnUse">
            <path d={`M ${grid} 0 L 0 0 0 ${grid}`} fill="none" stroke="var(--plan-grid)"
                  strokeWidth={view.w / 2000} />
          </pattern>
        </defs>
      )}

      {/* The page being drawn on, and the press target that clears the selection — but only when
          the press was on the page itself. Without that test every press on a room bubbles here
          and unselects it, which is how the resident plan's selection highlight came to have
          never once appeared. */}
      <rect className="pl-page" x={0} y={0} width={plan.w} height={plan.h}
            onPointerDown={(e) => { if (e.target === e.currentTarget) onSelect(null); }} />
      {/* Over the page and under the grid, so the grid stays legible across a dark photograph and
          the picture still reads as tracing paper laid on the board rather than as the board. */}
      {underlay && <UnderlayImage href={underlay.href} at={underlay.at} />}
      {grid > 0 && (
        <rect x={0} y={0} width={plan.w} height={plan.h} fill="url(#pl-grid)" pointerEvents="none" />
      )}

      {storey.rooms.map((room) => (
        <Pick key={room.id} kind="room" id={room.id} onSelect={onSelect}
              on={sel?.kind === "room" && sel.id === room.id}
              label={describe({ kind: "room", id: room.id })}>
          <RoomShape room={room} wall={plan.wall} />
        </Pick>
      ))}
      {storey.openings.map((o) => (
        <Pick key={o.id} kind="opening" id={o.id} onSelect={onSelect}
              on={sel?.kind === "opening" && sel.id === o.id}
              label={describe({ kind: "opening", id: o.id })}>
          <OpeningMark o={o} wall={plan.wall} />
        </Pick>
      ))}
      {storey.items.map((item) => (
        <Pick key={item.id} kind="item" id={item.id} onSelect={onSelect}
              on={sel?.kind === "item" && sel.id === item.id}
              label={describe({ kind: "item", id: item.id })}>
          <ItemMark item={item} wall={plan.wall} />
        </Pick>
      ))}
      {/* The light itself, over the floor and under everything that is drawn on it. A wash painted
          over the room names and the door swings would read as fog rather than as light. */}
      {light && storey.rooms.map((room) => {
        const at = light.wash[room.id];
        return at ? <RoomWash key={room.id} room={room} at={at} /> : null;
      })}
      {light && storey.rooms.filter((r) => light.space.has(r.id)).map((room) => (
        <path key={room.id} className="pl-space" d={path(polygon(room))} pointerEvents="none" />
      ))}

      {storey.rooms.map((room) => (
        <RoomLabel key={room.id} room={room} unit={unit}
                   accent={sel?.kind === "room" && sel.id === room.id} />
      ))}

      {/* What the posed devices reach, under the dots and over the floor. Two things put a wedge
          on screen and they answer different questions: the toggle shows the whole floor's
          coverage, which is how you find the corner nothing watches, and the selection is always
          shown whether the toggle is up or not — otherwise typing a range into the Inspector with
          the layer off changes a number and nothing else, which reads as a field that does not
          work. */}
      {reaching.filter((d) => coverage || (sel?.kind === "device" && sel.id === String(d.binding)))
           .map((d) => (
             <CoverageMark key={d.binding} at={d}
                           sel={sel?.kind === "device" && sel.id === String(d.binding)} />
           ))}

      {/* Over the rooms and their labels: a device stands *in* a room, and a dot under the floor
          is a dot nobody can grab.

          On the lighting layer the lights replace the dots rather than joining them. A sensor and
          a television drawn beside the fixtures are two more circles to miss when clicking one,
          and this layer has nothing to say about either — that is what the draw layer is for. */}
      {light
        ? light.fixtures.map((f) => (
          <Pick key={f.binding} kind="device" id={String(f.binding)} onSelect={onSelect}
                on={sel?.kind === "device" && sel.id === String(f.binding)}
                label={describe({ kind: "device", id: String(f.binding) })}>
            <FixtureMark at={f} sel={sel?.kind === "device" && sel.id === String(f.binding)} />
          </Pick>
        ))
        : dots.map((d) => (
          <Pick key={d.binding} kind="device" id={String(d.binding)} onSelect={onSelect}
                on={sel?.kind === "device" && sel.id === String(d.binding)}
                label={describe({ kind: "device", id: String(d.binding) })}>
            <DeviceMark at={d} name={d.name} ghost={!d.arranged} />
          </Pick>
        ))}

      {drawing && <Extents rooms={storey.rooms} wall={plan.wall} unit={unit} />}
      {selRoom && <Chain room={selRoom} unit={unit} gap={Math.max(plan.wall * 3, 0.5)} />}

      {/* The corners of whatever is selected, sized off the view so they stay the same size on
          screen at any zoom. A handle that shrinks with the drawing is one nobody can grab on a
          60 m plan, which is the size that needed the zoom in the first place. */}
      {selBox && corners(selBox).map((c, i) => (
        <rect key={i} className="pl-handle" data-kind="handle" data-corner={i}
              x={c.x - handle / 2} y={c.y - handle / 2} width={handle} height={handle} />
      ))}

      {/* What an import proposes, over the drawing and above the handles: drawn with the same ink
          the real rooms use, tinted and dashed, and with its labels — the area in the middle of a
          room is the one number that gives away a units guess gone wrong, which is the likeliest
          way an import is silently useless. Never a press target: none of it exists yet. */}
      {proposed && (
        <g className="pl-proposed" pointerEvents="none">
          {proposed.rooms.map((room) => (
            <g key={room.id}>
              <RoomShape room={room} wall={plan.wall} />
              <path className="pl-proposed-edge" d={path(polygon(room))} />
            </g>
          ))}
          {proposed.openings.map((o) => <OpeningMark key={o.id} o={o} wall={plan.wall} />)}
          {proposed.items.map((i) => <ItemMark key={i.id} item={i} wall={plan.wall} />)}
          {proposed.rooms.map((room) => <RoomLabel key={room.id} room={room} unit={unit} />)}
        </g>
      )}

      {draft?.kind === "box" && (
        <rect className="pl-draft" x={draft.x} y={draft.y} width={draft.w} height={draft.h}
              strokeWidth={view.w / 400} strokeDasharray={`${view.w / 90} ${view.w / 160}`} />
      )}
      {draft?.kind === "spot" && (
        <circle className={cx("pl-spot", !draft.ok && "bad")} cx={draft.x} cy={draft.y}
                r={view.w / 110} strokeWidth={view.w / 500} />
      )}

      {/* The span being calibrated, over everything: it is the only thing on screen while it is up,
          and a mark hidden under a room somebody already traced is a click they cannot see landing.
          Sized off the view like the handles, so it stays grabbable at any zoom. */}
      {calib?.map((p, i) => (
        <g key={i} className="pl-calib" pointerEvents="none">
          <circle cx={p.x} cy={p.y} r={view.w / 130} strokeWidth={view.w / 500} />
          <line x1={p.x - view.w / 60} y1={p.y} x2={p.x + view.w / 60} y2={p.y}
                strokeWidth={view.w / 700} />
          <line x1={p.x} y1={p.y - view.w / 60} x2={p.x} y2={p.y + view.w / 60}
                strokeWidth={view.w / 700} />
        </g>
      ))}
      {calib?.length === 2 && (
        <line className="pl-calib-span" x1={calib[0].x} y1={calib[0].y}
              x2={calib[1].x} y2={calib[1].y} strokeWidth={view.w / 500} pointerEvents="none" />
      )}
    </svg>
  );
}

/**
 * The box of whatever is selected, `null` if it is not on this floor.
 *
 * An opening is a point on a wall and has no box, so it comes back zero-sized rather than absent:
 * the move gesture still wants somewhere to measure the grab from. Anything that wants only a
 * resizable box — the handles below — tests the kind first, which it has to do anyway to know
 * whether to draw them.
 *
 * Exported and used by `FloorplanPage` too. It had its own copy of this, and the two disagreed
 * about openings, which is a bug waiting for whichever of them gets moved first.
 */
export function boxOf(storey: Storey, sel: Sel): Box | null {
  // A device is not in the storey at all — it is in `placement.devices`, keyed by binding, and it
  // has no box to resize. The page looks that one up for itself; answering `null` here is what
  // keeps the resize handles off a dot.
  if (sel.kind === "device") return null;
  const from = sel.kind === "room" ? storey.rooms.find((r) => r.id === sel.id)
    : sel.kind === "item" ? storey.items.find((i) => i.id === sel.id)
      : storey.openings.find((o) => o.id === sel.id);
  if (!from) return null;
  return { x: from.x, y: from.y, w: "w" in from ? from.w : 0, h: "h" in from ? from.h : 0 };
}

/** The four corners of a box, clockwise from the top left. `w`/`h` are the box *after* rotation,
 *  so a quarter-turned L's handles are already where they look like they are. */
const corners = (b: Box): Spot[] => [
  { x: b.x, y: b.y },
  { x: b.x + b.w, y: b.y },
  { x: b.x + b.w, y: b.y + b.h },
  { x: b.x, y: b.y + b.h },
];

function bounds(points: Spot[]): Box {
  const xs = points.map((p) => p.x);
  const ys = points.map((p) => p.y);
  const x = Math.min(...xs);
  const y = Math.min(...ys);
  return { x, y, w: Math.max(...xs) - x, h: Math.max(...ys) - y };
}

/**
 * The view that shows everything on this floor, with a margin.
 *
 * The drawn rooms rather than the canvas when there are any: a house drawn in one corner of a
 * 60 m page opens as a postage stamp otherwise, and the first thing anybody does is scroll around
 * looking for their own drawing.
 */
export function fit(plan: Floorplan, storey: Storey): Box {
  const points = storey.rooms.flatMap(polygon)
    .concat(storey.items.flatMap((i) => [{ x: i.x, y: i.y }, { x: i.x + i.w, y: i.y + i.h }]));
  const box = points.length ? bounds(points) : { x: 0, y: 0, w: plan.w, h: plan.h };
  const pad = Math.max(box.w, box.h) * 0.08 + 0.5;
  return { x: box.x - pad, y: box.y - pad, w: box.w + pad * 2, h: box.h + pad * 2 };
}
