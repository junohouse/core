/**
 * The right panel: every parameter of whatever is selected, as a real form field.
 *
 * This is not a convenience beside the canvas — it is the second complete editing surface, and it
 * is why nothing on this page is reachable only by dragging. Every value a gesture can produce
 * can be typed here, and every value typed here goes through the same clamps a gesture does, so a
 * `PUT` can never be refused for something somebody typed either.
 *
 * Lengths are shown in **centimeters** (or feet), never meters. That is what a dimension chain on
 * an architectural drawing carries — `347`, not `3.47 m` — and it keeps every number on the plan
 * an integer. The document underneath stays meters; see `lib/units.ts`.
 *
 * A shape is parameters, not points, and this panel is the plainest statement of that: rotating
 * is four buttons that step `turn`, and an L's bite is two percentages. Nothing here can produce
 * an outline.
 */

import { useState } from "react";
import { Trash2 } from "lucide-react";
import type {
  Floorplan, OpeningKind, PlanItem, PlanItemKind, PlanOpening, PlanRoom, PlanShape, Pose, Project,
  Storey,
} from "../../api";
import type { Dot } from "../../lib/place";
import {
  BEAM_MAX, BEAM_MIN, CEILING_MAX, COVERAGE_BEAM, COVERAGE_RANGE, CUT_MAX, CUT_MIN, HALF_WALL_MAX,
  LANDING_MAX, LANDING_MIN, MAX_PLAN, MIN_ITEM, MIN_ROOM, OPENING_MIN, STEPS_MAX, STEPS_MIN, area,
  clampItem, clampOpening, clampRoom, polygon,
} from "../../lib/plan";
import { area as showArea, fromMeters, inputUnit, toMeters, type Unit } from "../../lib/units";
import { cx } from "../../lib/ui";
import type { Sel } from "./draw";

/**
 * One number, typed rather than dragged.
 *
 * Held as text while it is being typed and committed only once it is in range, with the clamp
 * landing on blur. A field that clamped on every keystroke would make its own minimum untypeable:
 * a width whose floor is 100 cm turns the `3` of `350` into `100` before the `5` arrives, and the
 * rest of the number lands on the end of it.
 *
 * Exported because `Tools.tsx` types the canvas size into the same kind of box and has the same
 * problem — its floor is 300 cm. Two files in one page folder rather than a third file for a
 * component neither page outside this one has any use for.
 */
export function Field({ label, value, lo, hi, step = 1, suffix, disabled, wrap, onChange }: {
  label: string;
  value: number;
  lo: number;
  hi: number;
  step?: number;
  suffix?: string;
  /** Grayed rather than gone. A control that vanishes when a dropdown changes reads as a bug, and
   *  the sill is only meaningful on a half wall. */
  disabled?: boolean;
  /** An angle, where `lo`–`hi` is a circle rather than a pair of ends to stop at. 400° is 40°,
   *  and clamping it is how a sensor typed past the top of the circle came out pointing due
   *  east: 400 stopped at 360, and 360° is 0°. The only field that is one is a heading. */
  wrap?: boolean;
  onChange: (v: number) => void;
}) {
  const [text, setText] = useState<string | null>(null);
  const fitTo = (v: number) =>
    wrap ? (((v - lo) % (hi - lo)) + (hi - lo)) % (hi - lo) + lo : Math.min(hi, Math.max(lo, v));
  return (
    <label className={cx("pl-num", disabled && "off")}>
      <span>{label}</span>
      <input type="number" step={step} disabled={disabled}
             value={text ?? String(Math.round(value * 100) / 100)}
             aria-label={suffix ? `${label}, ${suffix}` : label}
             onChange={(e) => {
               setText(e.target.value);
               const n = Number(e.target.value);
               if (!Number.isFinite(n)) return;
               // Out of range while typing is a half-typed number, not an answer — except on a
               // circle, where there is no out of range to wait for.
               if (wrap) onChange(fitTo(n));
               else if (n >= lo && n <= hi) onChange(n);
             }}
             onBlur={(e) => {
               const n = Number(e.target.value);
               if (Number.isFinite(n)) onChange(fitTo(n));
               setText(null);
             }} />
      {suffix && <span className="sub">{suffix}</span>}
    </label>
  );
}

/**
 * What a piece of furniture is called, held as text while it is being typed.
 *
 * `Field`'s problem in words rather than numbers: `clampItem` fills a blank name in with
 * "Furniture", because core refuses an unnamed box and takes the whole document with it — so
 * clearing the field to type a new name would put "Furniture" back under the cursor between the
 * clear and the first letter. Only a name that is not blank is committed; blurring on a blank one
 * puts the last real name back, which is what "furniture has to be called something" means here.
 */
function Named({ value, onChange }: { value: string; onChange: (v: string) => void }) {
  const [text, setText] = useState<string | null>(null);
  return (
    <label className="pl-num wide">
      <span>Name</span>
      <input value={text ?? value} aria-label="What this is"
             placeholder="Sofa, dining table, fridge"
             onChange={(e) => {
               setText(e.target.value);
               if (e.target.value.trim()) onChange(e.target.value);
             }}
             onBlur={() => setText(null)} />
    </label>
  );
}

const SHAPES: { id: PlanShape; label: string }[] = [
  { id: "rect", label: "Rectangle" },
  { id: "l", label: "L" },
  { id: "u", label: "U" },
  { id: "t", label: "T" },
];

/** What each kind of item is called on screen. One table, so the panel title and the removal
 *  toast cannot come to disagree about what a box is. */
export const ITEMS: Record<PlanItemKind, string> = {
  stairs: "Stairs", void: "Void", furniture: "Furniture",
};

const KINDS: { id: OpeningKind; label: string }[] = [
  { id: "door", label: "Door" },
  { id: "window", label: "Window" },
  { id: "archway", label: "Archway" },
  { id: "halfwall", label: "Half wall" },
];

export function Inspector({ plan, storey, sel, project, unit, dot, poseDot, patch, remove }: {
  plan: Floorplan;
  storey: Storey;
  sel: Sel | null;
  project: Project;
  unit: Unit;
  /** The selected device, when the selection is one. It is not in the storey — a dot is a
   *  `placement.devices` entry, or a guess that is not in the document at all. */
  dot?: Dot;
  /** Typing an X, a height or a beam angle is a decision like a drag is, and writes the same
   *  entry. Whole, not patched: a guess is not in the document at all, so the first field
   *  anybody touches has to write the position it was guessed at along with the number typed. */
  poseDot: (binding: number, at: Pose, frame: boolean) => void;
  /** One floor, rewritten. Undo, clamping and the save debounce all hang off the page's `edit`;
   *  this panel only has to say what the floor becomes. */
  patch: (mut: (s: Storey) => Storey) => void;
  remove: () => void;
}) {
  const u = unit;
  const cm = inputUnit(u);
  /** A length bound, in whatever unit the fields are showing. */
  const at = (meters: number) => fromMeters(meters, u);

  /** The floor's own ceiling, or the tallest one may be where nobody has measured. Core bounds a
   *  mounting height the same two ways. */
  const ceiling = storey.ceiling_height || CEILING_MAX;
  /** One field of the pose, over the whole of the rest of it. `dot` is the merged answer —
   *  arranged or guessed — so this writes a guessed position down the first time anybody types a
   *  height, which is the same promotion a drag performs. */
  const pose = (over: Partial<Pose>) => {
    if (!dot) return;
    const { x, y, height, heading_deg, coverage } = dot;
    poseDot(dot.binding, { x, y, height, heading_deg, coverage, ...over }, false);
  };

  const room = sel?.kind === "room" ? storey.rooms.find((r) => r.id === sel.id) : undefined;
  const opening = sel?.kind === "opening" ? storey.openings.find((o) => o.id === sel.id) : undefined;
  const item = sel?.kind === "item" ? storey.items.find((i) => i.id === sel.id) : undefined;

  const putRoom = (next: PlanRoom) =>
    patch((s) => ({ ...s, rooms: s.rooms.map((r) => (r.id === next.id ? clampRoom(next) : r)) }));
  const putOpening = (next: PlanOpening) =>
    patch((s) => ({
      ...s, openings: s.openings.map((o) => (o.id === next.id ? clampOpening(next) : o)),
    }));
  const putItem = (next: PlanItem) =>
    patch((s) => ({ ...s, items: s.items.map((i) => (i.id === next.id ? clampItem(next) : i)) }));

  /** Which core rooms are already spoken for. `Floorplan::drawn` takes the first shape claiming a
   *  room, so a second one is not refused — it is silently ignored, which is worse than a
   *  disabled option. */
  const claimed = new Map<number, string>();
  for (const s of plan.storeys) {
    for (const r of s.rooms) if (r.roomId != null && !claimed.has(r.roomId)) claimed.set(r.roomId, r.id);
  }

  return (
    <div className="panel pl-inspector">
      <div className="panel-head">
        <span className="panel-title">
          {room ? "Room" : opening ? KINDS.find((k) => k.id === opening.kind)?.label
                : item ? ITEMS[item.kind]
                  : dot ? "Device" : "Nothing selected"}
        </span>
        <span className="spread" />
        {sel && (
          <button className="icon-btn" onClick={remove}
                  title={dot ? "Back to the guessed position (Delete)" : "Remove (Delete)"}
                  aria-label={dot ? "Forget where this device was put" : "Remove the selection"}>
            <Trash2 size={15} />
          </button>
        )}
      </div>

      <div className="panel-body pl-form">
        {!sel && (
          <p className="empty">
            Pick something on the plan, or press R for a room. Every value here can also be typed
            without a pointer.
          </p>
        )}

        {/* A dot has two numbers and no parameters, so this arm is short — but it is here for the
            same reason the rest of the panel is: nothing on this page may be reachable only by
            dragging, and a device is the one thing on the plan with no shape to tab to a handle
            of. Typing an X here writes exactly what a drag writes. */}
        {dot && (
          <>
            <p className="sub">{dot.name} — {dot.kind}</p>
            <Field label="X" value={at(dot.x)} lo={0} hi={at(MAX_PLAN)} suffix={cm}
                   step={u === "metric" ? 5 : 0.5}
                   onChange={(v) => pose({ x: toMeters(v, u) })} />
            <Field label="Y" value={at(dot.y)} lo={0} hi={at(MAX_PLAN)} suffix={cm}
                   step={u === "metric" ? 5 : 0.5}
                   onChange={(v) => pose({ y: toMeters(v, u) })} />

            {/* How high it is mounted, against this floor's own ceiling where somebody has
                measured one — and against the tallest a ceiling may be where nobody has. Core
                bounds it the same two ways and refuses the document otherwise, which is why the
                Ceiling field sits in the floor panel next door: the number that makes this one
                mean anything has to be visible, or "why will it not let me type 2.6" has no
                answer on screen. */}
            <div className="group">Where it points</div>
            <Field label="Height" value={at(dot.height ?? 0)} lo={0} hi={at(ceiling)} suffix={cm}
                   step={u === "metric" ? 5 : 0.5}
                   onChange={(v) => pose({ height: toMeters(v, u) })} />
            <Field label="Heading" value={Math.round(dot.heading_deg ?? 0)} lo={0} hi={360} step={5}
                   suffix="°" disabled={dot.coverage?.kind !== "cone"} wrap
                   onChange={(v) => pose({ heading_deg: v })} />
            <p className="pl-hint">
              Zero points right across the page and it turns clockwise, the way the drawing is
              read. Only a cone is aimed.
            </p>

            {/* Coverage is absent until somebody says otherwise, and that is a different answer
                from a reach of nothing: an unmodelled sensor is one to ask about, and a sensor
                that reaches nothing is one to move. So this is a three-way and not a checkbox
                beside a range. */}
            <div className="group">What it reaches</div>
            <label className="pl-num">
              <span>Coverage</span>
              <select value={dot.coverage?.kind ?? ""} aria-label="What this device covers"
                      onChange={(e) => pose({
                        coverage: e.target.value === ""
                          ? undefined
                          : { kind: e.target.value === "cone" ? "cone" : "omni",
                              range: dot.coverage?.range || COVERAGE_RANGE,
                              beam_deg: dot.coverage?.beam_deg || COVERAGE_BEAM },
                      })}>
                <option value="">not modelled</option>
                <option value="omni">All round</option>
                <option value="cone">Pointed</option>
              </select>
            </label>
            {dot.coverage && (
              <>
                <Field label="Reach" value={at(dot.coverage.range)} lo={0} hi={at(MAX_PLAN)}
                       suffix={cm} step={u === "metric" ? 10 : 1}
                       onChange={(v) => pose({
                         coverage: { ...dot.coverage!, range: toMeters(v, u) },
                       })} />
                <Field label="Beam" value={Math.round(dot.coverage.beam_deg)} lo={BEAM_MIN}
                       hi={BEAM_MAX} step={5} suffix="°"
                       disabled={dot.coverage.kind !== "cone"}
                       onChange={(v) => pose({ coverage: { ...dot.coverage!, beam_deg: v } })} />
                <p className="pl-hint">
                  What the automation preview reads to say which rooms a sensor observes and which
                  a light covers. It is a reach, not a lux calculation — core stops it at a shut
                  door and lets it through an archway, off the openings you have drawn.
                </p>
              </>
            )}
            <p className="pl-hint">
              {dot.arranged
                ? "Put here by hand. Delete puts it back to where the plan guesses it is."
                : "Guessed from what kind of thing it is and where the doors are, and not written "
                  + "down. Drag it or type a number and it becomes a fact."}
            </p>
            <p className="pl-hint">
              Which room it belongs to is set in System Design — moving the dot moves the drawing,
              not the house.
            </p>
          </>
        )}

        {room && (
          <>
            <label className="pl-num wide">
              <span>Name</span>
              <input value={room.name} aria-label="Room name"
                     onChange={(e) => putRoom({ ...room, name: e.target.value })} />
            </label>

            <div className="group">Box</div>
            <Field label="X" value={at(room.x)} lo={0} hi={at(MAX_PLAN)} suffix={cm}
                   step={u === "metric" ? 5 : 0.5}
                   onChange={(v) => putRoom({ ...room, x: toMeters(v, u) })} />
            <Field label="Y" value={at(room.y)} lo={0} hi={at(MAX_PLAN)} suffix={cm}
                   step={u === "metric" ? 5 : 0.5}
                   onChange={(v) => putRoom({ ...room, y: toMeters(v, u) })} />
            <Field label="Width" value={at(room.w)} lo={at(MIN_ROOM)} hi={at(MAX_PLAN)} suffix={cm}
                   step={u === "metric" ? 5 : 0.5}
                   onChange={(v) => putRoom({ ...room, w: toMeters(v, u) })} />
            <Field label="Height" value={at(room.h)} lo={at(MIN_ROOM)} hi={at(MAX_PLAN)} suffix={cm}
                   step={u === "metric" ? 5 : 0.5}
                   onChange={(v) => putRoom({ ...room, h: toMeters(v, u) })} />

            <div className="group">Shape</div>
            <label className="pl-num">
              <span>Outline</span>
              <select value={room.shape} aria-label="Room shape"
                      onChange={(e) => putRoom({ ...room, shape: e.target.value as PlanShape })}>
                {SHAPES.map((s) => <option key={s.id} value={s.id}>{s.label}</option>)}
              </select>
            </label>
            {/* The bite, as a fraction of the box rather than a length, so resizing a room keeps
                its proportions instead of turning an L into a rectangle with a nick in it. A
                rectangle carries one too: core validates the cut on every room, a plain rect
                included, and refuses the whole document over a zero. */}
            <Field label="Cut across" value={Math.round(room.cut.w * 100)}
                   lo={CUT_MIN * 100} hi={CUT_MAX * 100} suffix="%"
                   onChange={(v) => putRoom({ ...room, cut: { ...room.cut, w: v / 100 } })} />
            <Field label="Cut down" value={Math.round(room.cut.h * 100)}
                   lo={CUT_MIN * 100} hi={CUT_MAX * 100} suffix="%"
                   onChange={(v) => putRoom({ ...room, cut: { ...room.cut, h: v / 100 } })} />

            <div className="group">Rotation</div>
            <div className="pl-turns" role="group" aria-label="Quarter turns clockwise">
              {[0, 1, 2, 3].map((t) => (
                <button key={t} className={cx("act", room.turn === t && "primary")}
                        aria-pressed={room.turn === t} aria-label={`${t * 90} degrees`}
                        onClick={() => putRoom({ ...room, turn: t })}>{t * 90}°</button>
              ))}
            </div>

            <div className="group">Is</div>
            <label className="pl-num wide">
              <span>Room</span>
              <select value={room.roomId ?? ""} aria-label="The core room this shape is"
                      onChange={(e) => putRoom({
                        ...room,
                        roomId: e.target.value === "" ? undefined : Number(e.target.value),
                      })}>
                <option value="">not linked</option>
                {project.rooms.map((r) => (
                  <option key={r.id} value={r.id}
                          disabled={claimed.has(r.id) && claimed.get(r.id) !== room.id}>
                    {r.title}{claimed.has(r.id) && claimed.get(r.id) !== room.id ? " — drawn already" : ""}
                  </option>
                ))}
              </select>
            </label>
            <p className="pl-hint">
              Drawing a room called Kitchen does not create one. This link is what makes the live
              plan, the scenes and the model use the shape.
            </p>
            <p className="sub">{showArea(area(polygon(room)), unit)} of floor</p>
          </>
        )}

        {opening && (
          <>
            <label className="pl-num">
              <span>Kind</span>
              <select value={opening.kind} aria-label="Opening kind"
                      onChange={(e) => putOpening({ ...opening, kind: e.target.value as OpeningKind })}>
                {KINDS.map((k) => <option key={k.id} value={k.id}>{k.label}</option>)}
              </select>
            </label>
            <Field label="Width" value={at(opening.width)} lo={at(OPENING_MIN)} hi={at(MAX_PLAN)}
                   suffix={cm} step={u === "metric" ? 5 : 0.5}
                   onChange={(v) => putOpening({ ...opening, width: toMeters(v, u) })} />
            {/* Only a half wall may have one, and core refuses the document by name for a height
                on anything else — so the field is disabled rather than hidden.

                Through `Field` like everything else, and that is the whole point of `Field`: this
                was a bare `<input>` clamping to 0.4–1.6 m on every keystroke, which made a 110 cm
                pony wall — the commonest one there is — impossible to type. The `1` became 40, the
                second `1` became 160, and the `0` did nothing. `Field` holds the text while it is
                being typed instead.

                The floor here is zero rather than `HALF_WALL_MIN`, unlike every other field on
                this panel, because zero is a real answer: core reads it as "whatever the drawing
                uses by default", and clamping an empty sill up to 0.4 on the way past invents a
                kerb nobody drew. `clampOpening` is the floor for everything above zero. */}
            <Field label="Sill" value={at(opening.height ?? 0)} lo={0} hi={at(HALF_WALL_MAX)}
                   suffix={cm} step={u === "metric" ? 5 : 0.5}
                   disabled={opening.kind !== "halfwall"}
                   onChange={(v) => putOpening({ ...opening, height: toMeters(v, u) })} />
            <p className="pl-hint">
              Runs {opening.along === "h" ? "left to right" : "top to bottom"}, and which wall it
              is on is the wall it was dropped on — never typed. Drag it, or nudge it with the
              arrow keys, to move it along.
            </p>
          </>
        )}

        {item && (
          <>
            <label className="pl-num">
              <span>Kind</span>
              <select value={item.kind} aria-label="Item kind"
                      onChange={(e) => putItem({ ...item, kind: e.target.value as PlanItemKind })}>
                <option value="stairs">Stairs</option>
                <option value="void">Void</option>
                <option value="furniture">Furniture</option>
              </select>
            </label>
            {/* Only furniture, because only furniture needs it: a stairwell is a stairwell and a
                hole in the floor is a hole in the floor. Core refuses an unnamed one outright, so
                `clampItem` fills in "Furniture" rather than letting a save be rejected over a
                field somebody has not reached yet — this is where they reach it. */}
            {item.kind === "furniture" && (
              <Named key={item.id} value={item.name ?? ""}
                     onChange={(name) => putItem({ ...item, name })} />
            )}
            <Field label="X" value={at(item.x)} lo={0} hi={at(MAX_PLAN)} suffix={cm}
                   step={u === "metric" ? 5 : 0.5}
                   onChange={(v) => putItem({ ...item, x: toMeters(v, u) })} />
            <Field label="Y" value={at(item.y)} lo={0} hi={at(MAX_PLAN)} suffix={cm}
                   step={u === "metric" ? 5 : 0.5}
                   onChange={(v) => putItem({ ...item, y: toMeters(v, u) })} />
            <Field label="Width" value={at(item.w)} lo={at(MIN_ITEM)} hi={at(MAX_PLAN)} suffix={cm}
                   step={u === "metric" ? 5 : 0.5}
                   onChange={(v) => putItem({ ...item, w: toMeters(v, u) })} />
            <Field label="Height" value={at(item.h)} lo={at(MIN_ITEM)} hi={at(MAX_PLAN)} suffix={cm}
                   step={u === "metric" ? 5 : 0.5}
                   onChange={(v) => putItem({ ...item, h: toMeters(v, u) })} />

            <div className="group">Rotation</div>
            <div className="pl-turns" role="group" aria-label="Quarter turns clockwise">
              {[0, 1, 2, 3].map((t) => (
                <button key={t} className={cx("act", item.turn === t && "primary")}
                        aria-pressed={item.turn === t} aria-label={`${t * 90} degrees`}
                        onClick={() => putItem({ ...item, turn: t })}>{t * 90}°</button>
              ))}
            </div>

            {item.kind === "stairs" && (
              <>
                <div className="group">Flight</div>
                <Field label="Treads" value={item.steps} lo={STEPS_MIN} hi={STEPS_MAX}
                       onChange={(v) => putItem({ ...item, steps: Math.round(v) })} />
                <label className="pl-num">
                  <span>Goes</span>
                  <select value={item.going} aria-label="Which way the flight goes"
                          onChange={(e) => putItem({
                            ...item, going: e.target.value === "down" ? "down" : "up",
                          })}>
                    <option value="up">Up</option>
                    <option value="down">Down</option>
                  </select>
                </label>
                <label className="pl-num">
                  <span>Shape</span>
                  <select value={item.stair ?? "straight"} aria-label="Flight shape"
                          onChange={(e) => putItem({
                            ...item, stair: e.target.value === "l" ? "l" : "straight",
                          })}>
                    <option value="straight">Straight</option>
                    <option value="l">Quarter turn</option>
                  </select>
                </label>
                {item.stair === "l" && (
                  <>
                    <label className="pl-num">
                      <span>Turns</span>
                      <select value={item.handed ?? "right"} aria-label="Which way it turns"
                              onChange={(e) => putItem({
                                ...item, handed: e.target.value === "left" ? "left" : "right",
                              })}>
                        <option value="right">Right</option>
                        <option value="left">Left</option>
                      </select>
                    </label>
                    <Field label="Landing" value={Math.round((item.landing || 0.5) * 100)}
                           lo={LANDING_MIN * 100} hi={LANDING_MAX * 100} suffix="%"
                           onChange={(v) => putItem({ ...item, landing: v / 100 })} />
                  </>
                )}
              </>
            )}
          </>
        )}
      </div>
    </div>
  );
}
