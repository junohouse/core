/**
 * The left panel: what you are drawing with, how big the page is, and which floor you are on.
 *
 * Reuses `.panel`, `.panel-head` and `.panel-body` from `design.css` verbatim rather than growing
 * a second set that drifts a pixel at a time from the one the rest of the app uses.
 *
 * The storey strip lives here rather than over the canvas because it is a property of the
 * building, like the canvas size and the wall thickness beside it — and because a floor selector
 * floating over a drawing board is one more thing that covers the drawing.
 */

import { ChevronDown, ChevronUp, Pencil, Plus, Redo, Trash2, Undo } from "lucide-react";
import { toast } from "sonner";
import type { Floorplan, PlanPoint, Storey, Underlay } from "../../api";
import { useDialog } from "../../components/Dialogs";
import { Segmented } from "../../components/fields";
import type { Adrift } from "../../lib/place";
import {
  CEILING_MAX, MAX_PLAN, MAX_STOREYS, MIN_PLAN, UNDERLAY_FADE_MIN, WALL_MAX, WALL_MIN, clampPlan,
  ground, lowest, turnUnderlay,
} from "../../lib/plan";
import { PLAN_MIME, planDrag, type PlanDrop } from "../../lib/plandrop";
import { fromMeters, inputUnit, toMeters, type Unit } from "../../lib/units";
import { cx } from "../../lib/ui";
import type { Layer, Tool } from "./draw";
import { Field } from "./Inspector";

/** Every tool, with the letter that reaches it from the canvas. The letters are also what the
 *  page's keyboard placement uses, so a tool and its shortcut cannot drift apart. */
export const TOOLS: { id: Tool; label: string; key: string }[] = [
  { id: "select", label: "Select", key: "v" },
  { id: "room", label: "Room", key: "r" },
  { id: "door", label: "Door", key: "d" },
  { id: "window", label: "Window", key: "w" },
  { id: "archway", label: "Archway", key: "a" },
  { id: "halfwall", label: "Half wall", key: "h" },
  { id: "stairs", label: "Stairs", key: "s" },
  { id: "void", label: "Void", key: "o" },
  { id: "furniture", label: "Furniture", key: "f" },
];

/** The grid steps worth offering. `0` is a grid with no step, which `lib/snap.ts` reads as "every
 *  point is on it" — turning the grid off rather than turning snapping off. */
const GRIDS = [0, 0.05, 0.1, 0.25, 0.5, 1];

/**
 * Everything about the scan being traced over, in one prop.
 *
 * One object rather than eight more parameters on a component that already takes thirty. The page
 * owns all of it — the bytes are a `POST`, the rectangle is a plan edit, and the two have to be
 * kept apart because uploading and then abandoning the tab must leave the drawing untouched.
 */
export type UnderlayPanel = {
  /** Where it sits on the canvas, when there is one. Absent is the ordinary case. */
  at?: Underlay;
  /** Whether the *controller* is holding a picture, which is not the same question as `at`. The
   *  bytes and the rectangle are two writes and an Undo reverses only the second, so `held` without
   *  `at` is an orphan: invisible on the board, in every export, and removable only from here. */
  held: boolean;
  /** How big the file is, when the controller said. Only ever used in a sentence. */
  bytes: number | null;
  put: (file: File) => void;
  /** Move, rotate or fade it. An ordinary plan edit: undoable, clamped, autosaved. */
  set: (u: Underlay) => void;
  remove: () => void;
  /** The points picked so far, or `null` when the scale is not being set. */
  calib: PlanPoint[] | null;
  calibrate: (on: boolean) => void;
  /** Type a point rather than clicking it — see the hint beside the fields. */
  setPoint: (i: 0 | 1, p: PlanPoint) => void;
};

/** A file size somebody can act on. The whole point of showing it is the nudge, and "8.3 MB" is
 *  what makes that nudge land where "8700448 bytes" does not — while two decimals below a
 *  megabyte keeps a small scan from reading as "0.0 MB", which says the opposite of the truth.
 *
 *  Exported because the toolbar's nudge says the same number, and two roundings of one figure on
 *  one screen is a discrepancy somebody has to stop and resolve. */
export const mb = (bytes: number) => `${(bytes / (1024 * 1024)).toFixed(bytes > 1024 * 1024 ? 1 : 2)} MB`;

export function Tools({
  plan, storey, setStorey, edit, layer, tool, setTool, unit, setUnit, grid, setGrid, adrift,
  putOnFloor, startDrag, dim, axis, setAxis, live, onDim, onCancel, undo, redo, canUndo, canRedo,
  underlay, importFile,
}: {
  plan: Floorplan;
  underlay: UnderlayPanel;
  /** A drawing to read: a DXF, a plan exported from here, or a room capture. The page decides which
   *  it is and takes over the right-hand panel; all this end does is hand over the file. */
  importFile: (f: File) => void;
  storey: string;
  setStorey: (id: string) => void;
  /** On the lighting layer the drawing half of this panel is put away rather than left inert. A
   *  tool strip that places nothing is a strip somebody presses twice and then distrusts, and the
   *  page size is not a thing anybody adjusts while setting the lights. The floors and the devices
   *  with nowhere to go stay: both are as useful under a wash as over one. */
  layer: Layer;
  /** Devices the drawing has nowhere to put, and why. Never guessed at — see `lib/place.ts`. */
  adrift: Adrift[];
  putOnFloor: (binding: number) => void;
  /** What has just been picked up, so the board can draw a ghost of it. Told rather than read off
   *  the drop event: `dataTransfer.getData` is empty for the whole of a `dragover` by design, and
   *  the ghost has to be drawn during exactly that window. */
  startDrag: (what: PlanDrop) => void;
  /** One whole-document commit. The storey buttons below are ordinary edits — undoable, clamped
   *  and autosaved like a wall somebody dragged, because deleting a floor by mistake is the most
   *  expensive thing on this page and the undo stack is the only thing that gets it back. */
  edit: (next: Floorplan) => void;
  tool: Tool;
  setTool: (t: Tool) => void;
  unit: Unit;
  setUnit: (u: Unit) => void;
  grid: number;
  setGrid: (g: number) => void;
  /** What the numeric field is currently driving, in meters, and what to call it. */
  dim: { label: string; meters: number };
  axis: number;
  setAxis: (a: number) => void;
  /** A gesture is in flight, which is the only state in which Tab may cycle the axis. */
  live: boolean;
  onDim: (meters: number) => void;
  onCancel: () => void;
  undo: () => void;
  redo: () => void;
  canUndo: boolean;
  canRedo: boolean;
}) {
  const dialog = useDialog();
  // Top floor first, the way a building is drawn in section. Sorted rather than stored in order,
  // because `level` is the stack and array position is only what core happened to serialize.
  const stack = [...plan.storeys].sort((a, b) => b.level - a.level);
  /** The floor on show. The same fallback the page uses, so the ceiling field below is never
   *  editing a floor nobody is looking at. */
  const here = plan.storeys.find((s) => s.id === storey) ?? lowest(plan.storeys);

  const putStoreys = (storeys: Storey[]) => edit(clampPlan({ ...plan, storeys }));

  const addStorey = () => {
    if (plan.storeys.length >= MAX_STOREYS) {
      toast.error(`A house has at most ${MAX_STOREYS} floors.`);
      return;
    }
    // The next level up, and an id no floor currently has — which is not the same as one nothing
    // has ever used, whatever `Storey`'s doc in floorplan.rs says: remove "First" and add a floor
    // and it is "1" again. That is safe only because `clampPlan` re-homes every arrangement whose
    // storey has gone on the very next write, so by the time an id can be minted a second time
    // there is nothing left pointing at the first one for the new floor to inherit.
    //
    // ponytail: the honest fix is a counter over ids ever seen, which is a field this document
    // does not have and core would have to carry. Mint `s${Date.now().toString(36)}` instead the
    // moment anything holds a storey id across a delete — a second tab open on the same plan, or
    // an undo stack that outlives the page.
    const level = Math.max(...plan.storeys.map((s) => s.level)) + 1;
    const id = String(Math.max(0, ...plan.storeys.map((s) => Number(s.id) || 0)) + 1);
    const name = level === 1 ? "First" : `Floor ${level}`;
    putStoreys([...plan.storeys, { ...ground(), id, name, level }]);
    setStorey(id);
  };

  const rename = async (s: Storey) => {
    const name = await dialog.ask({ title: "Rename floor", initial: s.name });
    if (!name) return;
    putStoreys(plan.storeys.map((x) => (x.id === s.id ? { ...x, name } : x)));
  };

  /** Swap two floors' levels. Reordering by position in the array would say nothing — `level` is
   *  what stacks them, what a `Going::Up` flight will eventually be matched against, and what
   *  core refuses two of the same. */
  const shift = (s: Storey, by: number) => {
    const stacked = [...plan.storeys].sort((a, b) => a.level - b.level);
    const i = stacked.findIndex((x) => x.id === s.id);
    const swap = stacked[i + by];
    if (!swap) return;
    putStoreys(plan.storeys.map((x) =>
      x.id === s.id ? { ...x, level: swap.level } : x.id === swap.id ? { ...x, level: s.level } : x));
  };

  const remove = async (s: Storey) => {
    // An editor with no canvas has nowhere to draw the first wall, and core refuses the document
    // for it too — "a building with no storeys has nowhere to draw".
    if (plan.storeys.length === 1) {
      toast.error("A building needs a floor. Add another before removing this one.");
      return;
    }
    const left = plan.storeys.filter((x) => x.id !== s.id);
    const on = [
      s.rooms.length && `${s.rooms.length} room${s.rooms.length > 1 ? "s" : ""}`,
      s.openings.length && `${s.openings.length} opening${s.openings.length > 1 ? "s" : ""}`,
      s.items.length && `${s.items.length} item${s.items.length > 1 ? "s" : ""}`,
    ].filter(Boolean).join(", ");
    // Arrangements are counted apart from the drawing because they do something else entirely.
    // `clampPlan` re-homes an entry whose storey has gone rather than dropping it, so a bedside
    // lamp placed by hand upstairs comes back as a hand-placed dot standing at bedroom coordinates
    // in whatever room is under it on the bottom floor. It survives a reload, redrawing the
    // bedroom does not bring it back, and nothing about the document looks wrong — the only way
    // out is to find that dot and press Delete on it. Saying so beforehand is most of the fix.
    const kept = Object.values(plan.placement.devices).filter((d) => d.storey === s.id).length;
    const ok = await dialog.confirm({
      title: `Remove ${s.name}?`,
      // Named, not counted vaguely: deleting a floor takes everything drawn on it, and the only
      // way back is the undo stack in this tab.
      description: [
        on ? `${on} drawn on it will go with it.` : "Nothing is drawn on it.",
        kept && `${kept} device${kept === 1 ? "" : "s"} placed on it by hand will move to `
          + `${lowest(left).name}, keeping the same position.`,
      ].filter(Boolean).join(" "),
      danger: true,
      confirmLabel: "Remove floor",
    });
    if (!ok) return;
    putStoreys(left);
    // `clampPlan` re-homes anything arranged on the floor that just went; this only has to move
    // the person looking at it.
    if (storey === s.id) setStorey(left[0].id);
  };

  /** A canvas number, typed in centimeters or feet and stored in meters. The canvas belongs to
   *  the building, not to a floor: a first floor drawn to a different wall thickness than the
   *  ground floor is a mistake somebody made rather than a fact about the house. */
  const page = (key: "w" | "h" | "wall", lo: number, hi: number) => (
    <Field label={key === "wall" ? "Wall" : key === "w" ? "Width" : "Height"}
           value={fromMeters(plan[key], unit)}
           lo={fromMeters(lo, unit)} hi={fromMeters(hi, unit)}
           step={unit === "metric" ? 5 : 0.5} suffix={inputUnit(unit)}
           onChange={(v) => edit(clampPlan({ ...plan, [key]: toMeters(v, unit) }))} />
  );

  return (
    <div className="panel pl-tools">
      <div className="panel-head">
        <span className="panel-title">{layer === "draw" ? "Draw" : "Floors"}</span>
        <span className="spread" />
        <button className="icon-btn" onClick={undo} disabled={!canUndo} title="Undo (⌘Z)"
                aria-label="Undo"><Undo size={15} /></button>
        <button className="icon-btn" onClick={redo} disabled={!canRedo} title="Redo (⇧⌘Z)"
                aria-label="Redo"><Redo size={15} /></button>
      </div>

      <div className="panel-body">
        {layer === "draw" && <>
        {/* Drag a tool onto the board and it is placed where you let go; click one and the next
            press on the board places it. Both, in that order of preference, because that is the
            rule `pages/design/connections/Palette.tsx` already writes down for the same gesture:
            dragging says *where*, clicking says *what*, and clicking is the only one of the two a
            keyboard can do. The letter in the corner of each button is the third path and reaches
            the same placement with no pointer in the room at all. */}
        <div className="pl-strip" role="group" aria-label="Drawing tool">
          {TOOLS.map((t) => (
            <button key={t.id} className={cx("pl-tool", tool === t.id && "on")}
                    aria-pressed={tool === t.id} title={`${t.label} (${t.key.toUpperCase()})`}
                    // Select places nothing, so there is nothing to carry out of it.
                    draggable={t.id !== "select"}
                    // Deliberately not `setTool` as well: a drag is one thing placed, and leaving
                    // the strip switched to Door afterwards would turn the next press anywhere on
                    // the drawing into a second door nobody asked for.
                    onDragStart={(e) => {
                      const what: PlanDrop = { kind: "tool", tool: t.id };
                      e.dataTransfer.setData(PLAN_MIME, planDrag(what));
                      e.dataTransfer.effectAllowed = "copy";
                      startDrag(what);
                    }}
                    onClick={() => setTool(t.id)}>
              {t.label}
              <kbd>{t.key.toUpperCase()}</kbd>
            </button>
          ))}
        </div>

        {/* Type a number at any point in a gesture and it becomes the dimension, the way every
            drafting program has worked since it was a command line. Always mounted rather than
            summoned on keypress: a field that appears cannot be tabbed to, and this is also the
            whole keyboard drawing path — Tab here, type 340, Enter, and the wall is placed
            without a pointer ever touching the canvas. */}
        <div className="pl-section">
          <div className="group">Dimension</div>
          <label className="pl-num">
            <span>{dim.label}</span>
            <input type="number" className="pl-dim" key={`${dim.label}:${dim.meters}`}
                   defaultValue={fromMeters(dim.meters, unit)}
                   step={unit === "metric" ? 5 : 0.5}
                   aria-label={`${dim.label}, ${inputUnit(unit)}. Enter to apply.`}
                   onKeyDown={(e) => {
                     if (e.key === "Enter") {
                       e.preventDefault();
                       const m = toMeters(Number((e.target as HTMLInputElement).value), unit);
                       if (Number.isFinite(m)) onDim(m);
                     }
                     if (e.key === "Escape") { e.preventDefault(); onCancel(); }
                     // Tab cycles which dimension this drives, but only while something is being
                     // drawn. Swallowing Tab whenever the field has focus would trap a keyboard
                     // in it; while a rubber band is on screen there is nowhere else to go and
                     // Escape is the way out, which is the bargain every drafting tool makes.
                     if (e.key === "Tab" && live && !e.shiftKey) {
                       e.preventDefault();
                       setAxis(axis + 1);
                     }
                   }} />
            <span className="sub">{inputUnit(unit)}</span>
          </label>
          <p className="pl-hint">
            {/* The calibration arm first: while a scale is being set this field does nothing else,
                and promising a new room is a promise pressing Enter does not keep. */}
            {underlay.calib?.length === 2
              ? "Enter scales the scan so the two marked points are this far apart"
              : underlay.calib
                ? "Click the two points on the scan first, or type them below"
                : live ? "Enter sets it · Tab switches side · Escape cancels"
                  : "Enter applies it to the selection, or draws a new room"}
          </p>
        </div>

        <div className="pl-section">
          <div className="group">Page</div>
          {page("w", MIN_PLAN, MAX_PLAN)}
          {page("h", MIN_PLAN, MAX_PLAN)}
          {page("wall", WALL_MIN, WALL_MAX)}
          <label className="pl-num">
            <span>Grid</span>
            <select value={grid} onChange={(e) => setGrid(Number(e.target.value))}
                    aria-label="Grid step">
              {GRIDS.map((g) => (
                <option key={g} value={g}>{g === 0 ? "off" : `${g * 100} cm`}</option>
              ))}
            </select>
          </label>
          <Segmented value={unit} onChange={setUnit} label="Units"
                     options={[{ id: "metric", label: "Metric" },
                               { id: "imperial", label: "Imperial" }]} />
        </div>

        {/* The other half of the answer to "import from CAD", and the one that is only safe because
            of what it does not do: it reads the file into rooms drawn over the drawing and commits
            none of them until somebody has looked. A DXF is polyline soup and recovering rooms from
            it is shape recognition, whose mistakes look plausible — a wall recovered half a degree
            off is a wrong adjacency, which is what "here" means to a voice command and which rooms
            a captured scene covers. The preview is what turns that from a silent wrong answer into
            a visible one. */}
        <div className="pl-section">
          <div className="group">Import a drawing</div>
          <label className="pl-file">
            <span>Choose a DXF or a plan…</span>
            <input type="file" accept=".dxf,.json,application/json"
                   onChange={(e) => {
                     const f = e.target.files?.[0];
                     // Cleared, so picking the same file again after a cancel is a second change
                     // event rather than nothing happening.
                     e.target.value = "";
                     if (f) importFile(f);
                   }} />
          </label>
          <p className="pl-hint">
            An ASCII DXF, a plan exported from here, or a room capture. Nothing is added until you
            have seen it on the board and pressed the button. Binary DXF and DWG cannot be
            read — save as ASCII DXF.
          </p>
        </div>

        {/* Import from CAD, answered honestly. Every CAD and BIM tool exports a page as a picture;
            dropping that on the board and tracing the walls over it with the snapping that is
            already here takes twenty minutes and is right, where recovering rectangles from the
            polylines takes a second and is plausibly wrong — and a plausibly wrong wall is a
            plausibly wrong adjacency, which is what "here" means for a voice command. */}
        <div className="pl-section">
          <div className="group">Trace over a scan</div>
          {!underlay.at && (<>
            {/* A real file input, not a styled div: it is the keyboard path onto this feature and
                it is one line, where a button plus a hidden input plus a click forward is six and
                loses the focus ring. */}
            <label className="pl-file">
              <span>Choose a PNG or JPEG…</span>
              <input type="file" accept="image/png,image/jpeg"
                     onChange={(e) => {
                       const f = e.target.files?.[0];
                       // Cleared so that picking the same file twice in a row after a Remove is a
                       // second change event rather than nothing happening.
                       e.target.value = "";
                       if (f) underlay.put(f);
                     }} />
            </label>
            <p className="pl-hint">
              Or drop one on the drawing. Export the page from SketchUp, AutoCAD, Revit or an
              estate agent&rsquo;s brochure, set its scale, then trace the walls over it.
            </p>
            {/* A picture the controller is still holding that nothing on the plan points at — an
                Undo after a drop, or a save the conflict guard refused. Nothing draws it, so the
                only sign it exists is this line and the size of every export from here on. */}
            {underlay.held && (<>
              <p className="pl-hint">
                A scan is still in the project{underlay.bytes != null && <> at {mb(underlay.bytes)}</>},
                with nothing on the plan pointing at it. It is not drawn, and it rides in every
                export.
              </p>
              <button className="act danger" onClick={underlay.remove}>
                <Trash2 size={13} /> Remove the scan
              </button>
            </>)}
          </>)}

          {underlay.at && (<>
            <p className="pl-hint">
              <strong>{underlay.at.w.toFixed(1)} × {underlay.at.h.toFixed(1)} m</strong> on the page
              {underlay.bytes != null && <> · {mb(underlay.bytes)} in the project</>}
            </p>

            <label className="pl-num">
              <span>Fade</span>
              <input type="range" min={UNDERLAY_FADE_MIN} max={1} step={0.05}
                     value={underlay.at.fade || 0.35}
                     aria-label="How faint the scan is drawn"
                     onChange={(e) =>
                       underlay.set({ ...underlay.at!, fade: Number(e.target.value) })} />
              <span className="sub">{Math.round((underlay.at.fade || 0.35) * 100)}%</span>
            </label>

            {/* Four buttons and not a slider. A photograph of a paper plan is sideways or it is
                not; it is almost never three degrees off, and a picture at three degrees is one to
                straighten before importing rather than a rotation for this document to carry.

                `turnUnderlay` and not `{...at, turn}`: `w`/`h` are the box on the page, so an odd
                quarter transposes them, and a turn that writes only `turn` stretches the scan by
                the square of its aspect with nothing able to take it back out. */}
            <div className="pl-turns" role="group" aria-label="Rotate the scan">
              {[0, 1, 2, 3].map((t) => (
                <button key={t} className={cx("act", (underlay.at!.turn ?? 0) === t && "primary")}
                        aria-pressed={(underlay.at!.turn ?? 0) === t}
                        aria-label={`Turn the scan ${t * 90} degrees`}
                        onClick={() => underlay.set(turnUnderlay(underlay.at!, t))}>{t * 90}°</button>
              ))}
            </div>

            {!underlay.calib && (
              <button className="act" onClick={() => underlay.calibrate(true)}>Set scale</button>
            )}

            {underlay.calib && (<>
              <p className="pl-hint">
                Click two points on the scan whose real distance you know — a door width, a
                dimension already printed on it — then type that distance into
                <em> Dimension</em> above and press Enter. The first point stays put and everything
                scales about it.
              </p>
              {/* The same two points as numbers, which is the whole keyboard path: Tab to these,
                  type the coordinates off the drawing, Tab to Dimension, type the distance, Enter.
                  A calibration reachable only by clicking is one a keyboard cannot do at all, and
                  they double as the readout of what was clicked — which is what makes a stray
                  click fixable rather than a reason to start again. */}
              {([0, 1] as const).map((i) => (
                <div className="pl-pair" key={i}>
                  <Field label={`Point ${i + 1} X`} value={underlay.calib?.[i]?.x ?? 0}
                         lo={-MAX_PLAN} hi={MAX_PLAN} step={0.1} suffix="m"
                         onChange={(v) =>
                           underlay.setPoint(i, { x: v, y: underlay.calib?.[i]?.y ?? 0 })} />
                  <Field label="Y" value={underlay.calib?.[i]?.y ?? 0}
                         lo={-MAX_PLAN} hi={MAX_PLAN} step={0.1} suffix="m"
                         onChange={(v) =>
                           underlay.setPoint(i, { x: underlay.calib?.[i]?.x ?? 0, y: v })} />
                </div>
              ))}
              <button className="act" onClick={() => underlay.calibrate(false)}>Done</button>
            </>)}

            {/* An 8 MB drafting aid riding in every export forever because nobody remembered is
                the failure this whole section is designed against. The button is here as well as
                in the nudge over the board, because the nudge is dismissible and this is not. */}
            <button className="act danger" onClick={underlay.remove}>
              <Trash2 size={13} /> Remove the scan
            </button>
          </>)}
        </div>
        </>}

        <div className="pl-section">
          <div className="group">
            Floors
            <button className="icon-btn" onClick={addStorey} title="Add a floor"
                    aria-label="Add a floor"><Plus size={15} /></button>
          </div>
          {/* Still here when there is one floor, and quiet rather than hidden. Hiding the strip
              on a single-storey house hides the only way to make it a two-storey one. */}
          <ul className="pl-floors">
            {stack.map((s) => (
              <li key={s.id} className={cx("pl-floor", s.id === storey && "on")}>
                <button className="pl-floor-pick" onClick={() => setStorey(s.id)}
                        aria-current={s.id === storey}>
                  <span className="pl-floor-name">{s.name}</span>
                  <span className="sub">
                    {s.rooms.length ? `${s.rooms.length} room${s.rooms.length === 1 ? "" : "s"}` : "empty"}
                    {" · level "}{s.level}
                    {/* Read out, never typed. Nothing on this page reads an elevation and core
                        refuses a house whose elevations do not climb with its levels, so a field
                        for it would be a way to make a drawing unsaveable in exchange for a
                        number nobody uses. It is here because a world model that was folded in
                        brought real measurements with it and they should not be invisible. */}
                    {s.elevation != null && ` · ${s.elevation.toFixed(1)} m up`}
                  </span>
                </button>
                <button className="icon-btn" onClick={() => shift(s, 1)} title="Move up a level"
                        aria-label={`Move ${s.name} up a level`}><ChevronUp size={14} /></button>
                <button className="icon-btn" onClick={() => shift(s, -1)} title="Move down a level"
                        aria-label={`Move ${s.name} down a level`}><ChevronDown size={14} /></button>
                <button className="icon-btn" onClick={() => void rename(s)} title="Rename"
                        aria-label={`Rename ${s.name}`}><Pencil size={14} /></button>
                <button className="icon-btn" onClick={() => void remove(s)} title="Remove"
                        aria-label={`Remove ${s.name}`}><Trash2 size={14} /></button>
              </li>
            ))}
          </ul>

          {/* Floor to ceiling, for the floor on show. The only per-floor measurement the drawing
              actually reads: a device's mounting height is bounded against it, and a plan that
              has not said gets the tallest a ceiling may be — so this is the difference between
              "2.4 m up" meaning under the ceiling and meaning nothing at all. Zero is a real
              answer and is what almost every house says. */}
          <Field label="Ceiling" value={fromMeters(here.ceiling_height ?? 0, unit)}
                 lo={0} hi={fromMeters(CEILING_MAX, unit)} suffix={inputUnit(unit)}
                 step={unit === "metric" ? 5 : 0.5}
                 onChange={(v) => putStoreys(plan.storeys.map((s) =>
                   (s.id === here.id ? { ...s, ceiling_height: toMeters(v, unit) } : s)))} />
          <p className="pl-hint">
            {here.ceiling_height
              ? `Devices on ${here.name} may be mounted up to this high.`
              : "Not measured. Until it is, a device may be put anywhere up to "
                + `${CEILING_MAX} m up.`}
          </p>
        </div>

        {/* Devices with nowhere to go, and the reason each one has nowhere.
            Guessing a position for a device whose room nobody has drawn puts a bulb in a wall and
            makes it look deliberate, so the honest answer is a list and a button. Drawing the room
            and linking it in the Inspector empties this by itself, which is what the hint says. */}
        {adrift.length > 0 && (
          <div className="pl-section">
            <div className="group">Not on the plan yet</div>
            <ul className="pl-adrift">
              {adrift.map((d) => (
                // Dragged onto the board it lands where you let go, which is the whole point of
                // this list. The button beside it is the same placement in the middle of the view
                // and it is not a convenience: a list a pointer is the only way out of is a list a
                // keyboard cannot reach, and this is the only route onto the plan for a device
                // whose room nobody has drawn.
                <li key={d.binding} draggable
                    onDragStart={(e) => {
                      const what: PlanDrop = { kind: "device", binding: d.binding };
                      e.dataTransfer.setData(PLAN_MIME, planDrag(what));
                      e.dataTransfer.effectAllowed = "copy";
                      startDrag(what);
                    }}>
                  <span className="pl-adrift-name">{d.name}</span>
                  <span className="sub">{d.why}</span>
                  <button className="act" onClick={() => putOnFloor(d.binding)}
                          aria-label={`Put ${d.name} on this floor`}>
                    Put it here
                  </button>
                </li>
              ))}
            </ul>
            <p className="pl-hint">
              Draw the room and link it under <em>Is</em> and these place themselves. Drag one onto
              the drawing, or press the button to put it in the middle of the view — either pins it
              to this floor by hand instead.
            </p>
          </div>
        )}
      </div>
    </div>
  );
}
