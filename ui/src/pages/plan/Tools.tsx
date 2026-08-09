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
import type { Floorplan, Storey } from "../../api";
import { useDialog } from "../../components/Dialogs";
import { Segmented } from "../../components/fields";
import type { Adrift } from "../../lib/place";
import {
  MAX_PLAN, MAX_STOREYS, MIN_PLAN, WALL_MAX, WALL_MIN, clampPlan, ground,
} from "../../lib/plan";
import { fromMetres, inputUnit, toMetres, type Unit } from "../../lib/units";
import { cx } from "../../lib/ui";
import type { Tool } from "./draw";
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
];

/** The grid steps worth offering. `0` is a grid with no step, which `lib/snap.ts` reads as "every
 *  point is on it" — turning the grid off rather than turning snapping off. */
const GRIDS = [0, 0.05, 0.1, 0.25, 0.5, 1];

export function Tools({
  plan, storey, setStorey, edit, tool, setTool, unit, setUnit, grid, setGrid, adrift, putOnFloor,
  dim, axis, setAxis, live, onDim, onCancel, undo, redo, canUndo, canRedo,
}: {
  plan: Floorplan;
  storey: string;
  setStorey: (id: string) => void;
  /** Devices the drawing has nowhere to put, and why. Never guessed at — see `lib/place.ts`. */
  adrift: Adrift[];
  putOnFloor: (binding: number) => void;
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
  /** What the numeric field is currently driving, in metres, and what to call it. */
  dim: { label: string; metres: number };
  axis: number;
  setAxis: (a: number) => void;
  /** A gesture is in flight, which is the only state in which Tab may cycle the axis. */
  live: boolean;
  onDim: (metres: number) => void;
  onCancel: () => void;
  undo: () => void;
  redo: () => void;
  canUndo: boolean;
  canRedo: boolean;
}) {
  const dialog = useDialog();
  // Top floor first, the way a building is drawn in section. Sorted rather than stored in order,
  // because `level` is the stack and array position is only what core happened to serialise.
  const stack = [...plan.storeys].sort((a, b) => b.level - a.level);

  const putStoreys = (storeys: Storey[]) => edit(clampPlan({ ...plan, storeys }));

  const addStorey = () => {
    if (plan.storeys.length >= MAX_STOREYS) {
      toast.error(`A house has at most ${MAX_STOREYS} floors.`);
      return;
    }
    // The next level up, and an id nothing has ever used. Core never reuses a storey id: an
    // arrangement pointing at a floor that was deleted and remade under the same id would put a
    // room on a floor nobody put it on, and nothing about the document would look wrong.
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
    const on = [
      s.rooms.length && `${s.rooms.length} room${s.rooms.length > 1 ? "s" : ""}`,
      s.openings.length && `${s.openings.length} opening${s.openings.length > 1 ? "s" : ""}`,
      s.items.length && `${s.items.length} item${s.items.length > 1 ? "s" : ""}`,
    ].filter(Boolean).join(", ");
    const ok = await dialog.confirm({
      title: `Remove ${s.name}?`,
      // Named, not counted vaguely: deleting a floor takes everything drawn on it, and the only
      // way back is the undo stack in this tab.
      description: on ? `${on} drawn on it will go with it.` : "Nothing is drawn on it.",
      danger: true,
      confirmLabel: "Remove floor",
    });
    if (!ok) return;
    const left = plan.storeys.filter((x) => x.id !== s.id);
    putStoreys(left);
    // `clampPlan` re-homes anything arranged on the floor that just went; this only has to move
    // the person looking at it.
    if (storey === s.id) setStorey(left[0].id);
  };

  /** A canvas number, typed in centimetres or feet and stored in metres. The canvas belongs to
   *  the building, not to a floor: a first floor drawn to a different wall thickness than the
   *  ground floor is a mistake somebody made rather than a fact about the house. */
  const page = (key: "w" | "h" | "wall", lo: number, hi: number) => (
    <Field label={key === "wall" ? "Wall" : key === "w" ? "Width" : "Height"}
           value={fromMetres(plan[key], unit)}
           lo={fromMetres(lo, unit)} hi={fromMetres(hi, unit)}
           step={unit === "metric" ? 5 : 0.5} suffix={inputUnit(unit)}
           onChange={(v) => edit(clampPlan({ ...plan, [key]: toMetres(v, unit) }))} />
  );

  return (
    <div className="panel pl-tools">
      <div className="panel-head">
        <span className="panel-title">Draw</span>
        <span className="spread" />
        <button className="icon-btn" onClick={undo} disabled={!canUndo} title="Undo (⌘Z)"
                aria-label="Undo"><Undo size={15} /></button>
        <button className="icon-btn" onClick={redo} disabled={!canRedo} title="Redo (⇧⌘Z)"
                aria-label="Redo"><Redo size={15} /></button>
      </div>

      <div className="panel-body">
        <div className="pl-strip" role="group" aria-label="Drawing tool">
          {TOOLS.map((t) => (
            <button key={t.id} className={cx("pl-tool", tool === t.id && "on")}
                    aria-pressed={tool === t.id} title={`${t.label} (${t.key.toUpperCase()})`}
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
            <input type="number" className="pl-dim" key={`${dim.label}:${dim.metres}`}
                   defaultValue={fromMetres(dim.metres, unit)}
                   step={unit === "metric" ? 5 : 0.5}
                   aria-label={`${dim.label}, ${inputUnit(unit)}. Enter to apply.`}
                   onKeyDown={(e) => {
                     if (e.key === "Enter") {
                       e.preventDefault();
                       const m = toMetres(Number((e.target as HTMLInputElement).value), unit);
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
            {live ? "Enter sets it · Tab switches side · Escape cancels"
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
                <li key={d.binding}>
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
              Draw the room and link it under <em>Is</em> and these place themselves. Putting one
              here pins it to this floor by hand instead.
            </p>
          </div>
        )}
      </div>
    </div>
  );
}
