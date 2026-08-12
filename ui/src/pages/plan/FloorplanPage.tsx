/**
 * The Floorplan tab: the document, the gestures, the undo stack and the save.
 *
 * `Canvas.tsx` owns pixels, `draw.tsx` owns ink, `Inspector.tsx` owns the fields and `Tools.tsx`
 * owns the strip. Everything that changes the drawing happens here, because everything that
 * changes the drawing has to go through the same three things — the clamps, one undo snapshot per
 * committed gesture, and the debounced save — and three places doing that is three places to get
 * it wrong.
 *
 * ## Fetched once, never polled
 *
 * `App.tsx` re-renders every two seconds with a fresh `Project`, which is right for a house whose
 * lights other people are switching. A plan is not that: it changes only while somebody has this
 * page open, and a re-fetch landing mid-drag overwrites the wall they are holding. So the drawing
 * is read once on mount and re-read only after a save, and the poll upstairs never touches it.
 *
 * ## Nobody presses Save on a drawing they have just tidied
 *
 * The house's own pattern — `ConnectionsGraph.onNodeDragStop` saves each drag as it happens. But
 * every non-GET rewrites the whole project document to `config.db` and pumps the outbox, so a
 * `PUT` per `pointermove` would be sixty full project saves a second. Hence the 800 ms debounce
 * and the `unsaved · saving · saved` word in the strip, which is the whole of the affordance a
 * Save button was providing.
 *
 * ## Nothing here is reachable only by dragging
 *
 * A drafting surface is the hardest thing in this app to operate without a pointer and the
 * likeliest to have that quietly cut. Two complete paths exist and both are kept working: the
 * always-mounted numeric field with the letter keys, and the Inspector. Everything drawn is
 * focusable with a real label, arrows nudge a snap step and Shift-arrow ten, `[`/`]` rotate a
 * quarter, and the live region at the bottom says what is selected and how big it is.
 */

import {
  Suspense, lazy, useCallback, useEffect, useMemo, useReducer, useRef, useState,
} from "react";
import { toast } from "sonner";
import {
  api, type Binding, type Floorplan, type OpeningKind, type PlanItem, type PlanItemKind,
  type PlanOpening, type PlanPoint, type PlanRoom, type Pose, type Project, type Room,
  type Storey,
} from "../../api";
import { Segmented } from "../../components/fields";
// The DXF reader and the panel that drives it, split out. Every CAD file this will ever be handed
// is read by code most sessions never load — the same bargain `RuleEditor` strikes with Monaco.
const Import = lazy(() => import("./Import").then((m) => ({ default: m.Import })));
import type { Candidate } from "../../lib/import";
import { dots as guess, type Adrift, type Dot } from "../../lib/place";
import {
  DEFAULT_CUT, MAX_PLAN, MIN_ITEM, MIN_ROOM, calibrate, clamp, clampItem, clampOpening, clampPlan,
  clampPose, clampRoom, contains, fitUnderlay, lowest, openSpace, polygon,
} from "../../lib/plan";
import { planDrop, type PlanDrop } from "../../lib/plandrop";
import {
  heldPreview, holdPreview, lit, type Composed, type Lit, type Step,
} from "../../lib/scene";
import { snap, wallHit, type SnapWorld } from "../../lib/snap";
import {
  length as showLength, lengthUnit, loadUnit, saveUnit, step as unitStep, type Unit,
} from "../../lib/units";
import { cx } from "../../lib/ui";
import {
  Canvas, boxOf, fit, type Box, type Draft, type LightLayer, type Mods, type Spot, type Target,
} from "./Canvas";
import type { Fixture, Layer, Sel, Tool } from "./draw";
import { ITEMS, Inspector } from "./Inspector";
import { Lighting, type Space } from "./Lighting";
import { TOOLS, Tools, mb, type UnderlayPanel } from "./Tools";

/** How long after the last edit the drawing goes to the controller. Long enough that a run of
 *  nudges is one save, short enough that closing the tab straight after a drag does not lose it. */
const SETTLE_MS = 800;

/** Whole-document snapshots, capped.
 *
 *  ponytail: the plan is a few kilobytes, and a command log — one undoable object per kind of
 *  gesture, each carrying its own inverse — would be more code than the editing it undoes, with
 *  every new gesture having to remember to write one. Fifty snapshots at a few kB each is well
 *  under a megabyte. Move to a command log if the document ever carries an image, or if fifty
 *  steps stops being enough to get back out of a mistake. */
const UNDO_CAP = 50;

/** After this many rooms are traced, say once that the scan is still in the project.
 *
 *  A count and not a timer, because it is the *stage of the work* that makes the reminder land:
 *  ten rooms in and the tracing is essentially done, where a reminder after ten minutes arrives in
 *  the middle of it. An 8 MB drafting aid riding in every export forever because nobody remembered
 *  is the failure this is designed against. */
const TRACED_ENOUGH = 10;

/** Two edits closer together than this share one undo step. Typing a room name is one change to
 *  the person typing it, not eleven, and a fifty-deep stack full of single characters cannot
 *  reach the thing they actually want back. */
const COALESCE_MS = 600;

/** What each kind of opening is by default, in metres. Doors and windows are the sizes they are
 *  in a house; an archway and a half wall are wider, because width is most of what makes them
 *  read as one thing rather than the other. */
const OPENING_WIDTH: Record<OpeningKind, number> = {
  door: 0.9, window: 1.2, archway: 1.2, halfwall: 1.6,
};

/** The tools that put something in a wall, by the kind they put there. Anything not in here is
 *  dragged out corner to corner. */
const OPENING_TOOLS: Partial<Record<Tool, OpeningKind>> = {
  door: "door", window: "window", archway: "archway", halfwall: "halfwall",
};

/** How big a thing is when it is placed at a *point* rather than dragged out corner to corner, in
 *  metres, centred on that point. One table for the letter keys and for a drop, so pressing R and
 *  dragging Room off the strip cannot start producing different rooms. Anything absent from here
 *  is not placeable by a point at all — `select`, and the openings, which are placed by the wall
 *  they land on and have no box. */
const DEFAULT_SIZE: Partial<Record<Tool, { w: number; h: number }>> = {
  // A two-seater sofa, which is the commonest thing anybody draws and a size everything else is
  // one drag away from.
  room: { w: 3, h: 3 }, stairs: { w: 1, h: 3 }, void: { w: 1, h: 1 }, furniture: { w: 1.6, h: 0.9 },
};

/** The tool a dropped payload names, if it names one at all. `lib/plandrop.ts` carries the tool as
 *  a plain string — it may not import a type out of a page — so the strip's own table is what
 *  decides, which is the same table that draws the buttons and binds the letters. A payload naming
 *  anything else places nothing rather than being trusted. */
const toolOf = (what: PlanDrop): Tool | undefined =>
  what.kind === "tool" ? TOOLS.find((t) => t.id === what.tool)?.id : undefined;

/** Said in one place because two paths refuse for it: a press with an opening tool up, and a drop.
 *  An opening is never guessed onto a wall it is merely near — `wallHit` says yes or the gesture
 *  is refused, because an opening off a wall is one core reads as joining nothing. */
const WALL_ONLY = "An opening has to sit on a wall. Drop it on the edge of a room.";

/** What a gesture is part-way through. `held` alongside it is the document as it was when the
 *  pointer went down, and that is what one undo step goes back to. */
type Gesture =
  | { at: "make"; tool: Tool; from: Spot; to: Spot }
  | { at: "open"; opening: OpeningKind; on: { x: number; y: number } | null }
  | { at: "move"; sel: Sel; grab: Spot; origin: Spot }
  | { at: "size"; sel: Sel; anchor: Spot };

type Status = "loading" | "saved" | "unsaved" | "saving" | "refused" | "conflict";

/* --------------------------------------------------------------- document surgery, in one place */

const withRoom = (id: string, f: (r: PlanRoom) => PlanRoom) => (s: Storey): Storey =>
  ({ ...s, rooms: s.rooms.map((r) => (r.id === id ? f(r) : r)) });
const withOpening = (id: string, f: (o: PlanOpening) => PlanOpening) => (s: Storey): Storey =>
  ({ ...s, openings: s.openings.map((o) => (o.id === id ? f(o) : o)) });
const withItem = (id: string, f: (i: PlanItem) => PlanItem) => (s: Storey): Storey =>
  ({ ...s, items: s.items.map((i) => (i.id === id ? f(i) : i)) });

export function FloorplanPage({ project }: { project: Project }) {
  const [plan, setPlan] = useState<Floorplan | null>(null);
  const [storeyId, setStorey] = useState<string | null>(null);
  const [sel, setSel] = useState<Sel | null>(null);
  const [tool, setTool] = useState<Tool>("select");
  const [unit, setUnitState] = useState<Unit>(loadUnit);
  const [grid, setGrid] = useState(0.05);
  const [view, setView] = useState<Box>({ x: 0, y: 0, w: 12, h: 9 });
  const [gesture, showGesture] = useState<Gesture | null>(null);
  /**
   * What is being dragged out of the tool strip or the adrift list, and where over the board it
   * currently is. Either one missing means there is no ghost to draw — `carry` alone is a drag
   * that has not reached the board yet — and neither outlives the `dragend` below.
   *
   * `carry` is set by the strip as the drag starts rather than read back out of the drop event,
   * and that is forced: `dataTransfer.getData` answers `""` for the whole of a `dragover`, by
   * design, so that a page cannot read what is being dragged across it until it is let go. The
   * ghost has to be drawn during exactly that window. The payload still goes into the
   * `dataTransfer` as well and the drop still reads it from there, which is what makes a drag out
   * of anywhere else in the app fall through instead of placing whatever was last picked up here.
   */
  const [carry, setCarry] = useState<PlanDrop | null>(null);
  const [over, setOver] = useState<{ at: Spot; mods: Mods } | null>(null);
  const [axis, setAxis] = useState(0);
  const [status, setStatus] = useState<Status>("loading");
  const [problems, setProblems] = useState<string[]>([]);
  const [fatal, setFatal] = useState<string | null>(null);

  /* ---------------------------------------------------------------- the scan being traced */

  /**
   * Whether the controller is holding a picture, how big it is, and a token that changes when it is
   * replaced.
   *
   * The `<image>` is loaded by the browser from `/floorplan/underlay`, which is one URL for every
   * picture there will ever be — so dropping a second scan over a first leaves the board showing
   * the first one out of the HTTP cache. `no-cache` on the response makes the browser *revalidate*
   * rather than never store, and an `<image href>` whose string did not change is not re-fetched
   * at all. The counter in the query string is what forces it.
   *
   * `held` is what the panel is keyed on, and it is a different question from `plan.underlay`. A
   * drop is two writes — the bytes to a row of `config.db`, the rectangle to the plan — and every
   * way of reversing only the second leaves the first behind: Undo, which walks the document stack
   * and knows nothing about the store; a debounced save refused by the read-before-save guard; a
   * tab closed between the two. Keyed on the rectangle, the Remove button vanishes at exactly the
   * moment there is something to remove, and an 8 MB drafting aid rides in every export forever
   * with nothing in the configurator able to issue the DELETE — which is the failure this whole
   * section is written against.
   */
  const [scan, setScan] =
    useState<{ held: boolean; bytes: number | null; n: number }>({ held: false, bytes: null, n: 0 });
  /** The two points of a calibration, or `null` when the scale is not being set. An empty array is
   *  armed and waiting for the first click, which is a different state from not calibrating and
   *  decides whether a press on the board draws or measures. */
  const [calib, setCalib] = useState<PlanPoint[] | null>(null);
  /** Said once. A reminder that comes back every tenth room is one people learn to ignore, which
   *  costs the one time it mattered. */
  const [nudged, setNudged] = useState(false);

  /* ---------------------------------------------------------------- a drawing being imported */

  /**
   * The file being read, and what it currently proposes.
   *
   * Two pieces of state and not one, because they change for different reasons: the file is picked
   * once, and the candidate changes every time somebody ticks a layer or corrects the units. The
   * candidate is drawn over the drawing and is not in the document — it becomes rooms only when
   * `acceptImport` runs, which is the whole safety property of a reader that recovers walls by
   * shape recognition. See `pages/plan/Import.tsx`.
   */
  const [importing, setImporting] = useState<File | null>(null);
  const [proposed, setProposed] = useState<Candidate | null>(null);

  /**
   * The lighting layer's whole session, held here rather than in `Lighting.tsx`.
   *
   * The canvas needs the composition — the wash on a room *is* the composed level, which is the
   * only reason this is a plan and not a list — so it has to live above both panels. Once it does,
   * the name belongs beside it: the panel unmounts every time somebody flicks back to the draw
   * layer to move a wall.
   *
   * The undo-the-preview snapshot does not stop there. This page unmounts too, on an ordinary
   * click on the System Design tab, and a snapshot lost there is a house left showing a preview
   * with no button anywhere that puts it back — so it lives in `lib/scene.ts` and this is a
   * mirror of it. Finding one on mount also decides the layer: coming back to a lit house on the
   * draw layer would hide the only **Put it back** there is.
   */
  const [layer, setLayer] = useState<Layer>(() => (heldPreview() ? "light" : "draw"));
  /**
   * Whether every posed device's reach is shaded, or only the selected one's.
   *
   * A toggle beside the layers rather than a third one of them, and that is the difference
   * between it being useful and being a mode: which rooms a sensor sees is a thing you ask
   * *while* moving it and *while* setting a scene, so it has to be able to be on at the same time
   * as either. Off to begin with — most houses have no coverage drawn at all, and sixty square
   * metres of wash over a plan nobody has posed is a page that looks broken.
   */
  const [coverage, setCoverage] = useState(false);
  const [composed, setComposed] = useState<Composed>({});
  const [sceneName, setSceneName] = useState("");
  const [sceneId, setSceneId] = useState<number | null>(null);
  const [preview, showPreview] = useState<Step[] | null>(heldPreview);
  const setPreview = useCallback((back: Step[] | null) => {
    holdPreview(back);
    showPreview(back);
  }, []);

  /* ---------------------------------------------------------------- the live document */

  // Handlers built on one render must still write against the document as it is now, not the one
  // they closed over — the discipline `ConnectionsGraph` uses for its edits. The keydown listener
  // below is registered once at mount and would otherwise undo into a plan from two minutes ago.
  const planRef = useRef<Floorplan | null>(null);
  planRef.current = plan;
  /** What the controller is holding, as far as this tab knows. Never rendered: it exists only so
   *  that a save can tell "I changed this" from "somebody else did". */
  const stored = useRef<Floorplan | null>(null);
  /** What it turned out to be holding when a save was refused for being out of date. Kept so that
   *  the refusal has a way out other than throwing the session away — see the banner. */
  const theirs = useRef<Floorplan | null>(null);
  const past = useRef<Floorplan[]>([]);
  const future = useRef<Floorplan[]>([]);
  const pushedAt = useRef(0);
  const held = useRef<Floorplan | null>(null);
  /**
   * The gesture in flight, in a ref as well as in state.
   *
   * State alone loses whole drags. React batches every handler that runs in one task, so a
   * pointerdown followed by moves and an up before the browser yields — a trackpad flick, a
   * replayed event stream, an automated test — leaves `onMove` and `onUp` reading the `null` from
   * before the press and the drag silently does nothing. The state copy exists only so the rubber
   * band renders; every handler reads the ref.
   */
  const grip = useRef<Gesture | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const near = useRef(0.15);
  /** The debounce fires a function that does not exist yet when the timer is set. Through a ref
   *  rather than through the closure so the timer always runs today's save. */
  const saveRef = useRef<() => void>(() => {});
  const [, rerender] = useReducer((n: number) => n + 1, 0);

  const storey = useMemo(
    () => (plan ? plan.storeys.find((s) => s.id === storeyId) ?? lowest(plan.storeys) : null),
    [plan, storeyId],
  );

  /**
   * Every device in the house, with somewhere to draw it — or a reason there is nowhere.
   *
   * Derived on every render and never stored. A `placement.devices` entry is a person's decision;
   * everything here that is not one of those is a guess, and writing a guess into the document
   * would put a coordinate for every binding into a file the controller re-serialises on every
   * button press and cannot afterwards tell from a coordinate somebody chose. `lib/place.ts` makes
   * the argument at length.
   */
  const { placed, adrift } = useMemo(
    (): { placed: Dot[]; adrift: Adrift[] } =>
      (plan ? guess(plan, project) : { placed: [], adrift: [] }),
    [plan, project],
  );
  /**
   * The dots by their `Sel` id, for the handlers — which read refs rather than state, because a
   * whole drag's worth of moves can share one render.
   *
   * **The floor being shown, not the building.** A device is the one kind of selection that does
   * not resolve through the storey: a room, an item and an opening all go through `boxOf`, which
   * answers `null` for a shape that is not on this floor, so a gesture aimed at a selection left
   * behind on another floor quietly no-ops. A dot found in a building-wide map does not — and
   * `moveDot` stamps the *visible* floor on whatever it writes, so one arrow press after clicking
   * a different floor takes a bedroom light upstairs, puts it in the kitchen below at the
   * bedroom's coordinates, and saves that. No toast, no drag, nothing on screen that moved.
   *
   * Filtered here rather than only by clearing `sel`, because this same map is what the Inspector's
   * X and Y fields, Delete and the spoken description all read: one filter closes all four, and
   * the next gesture added to this page gets the guard without having to know about it.
   */
  const dotRef = useRef(new Map<string, Dot>());
  dotRef.current = new Map(
    placed.filter((d) => d.storey === storey?.id).map((d) => [String(d.binding), d]),
  );

  /* ---------------------------------------------------------------- the lighting layer */

  /** Which core room a binding is in, off `Room.bindings` rather than off `Binding.room` — the ids
   *  are the join and the title is prose two rooms are allowed to share. The same reading
   *  `lib/place.ts` does, for the same reason. */
  const roomsByBinding = useMemo(() => {
    const at = new Map<number, Room>();
    for (const room of project.rooms) for (const id of room.bindings) at.set(id, room);
    return at;
  }, [project]);
  const roomOf = useCallback((binding: number) => roomsByBinding.get(binding), [roomsByBinding]);

  /**
   * What a capture would cover, from the selected fixture's room outward.
   *
   * Naming one room to `/scene/capture` silently widens to the whole open space — `capture_scene`
   * calls `open_space_of` on a one-room list — so a kitchen open to a living room comes back as a
   * scene covering both. That is right, and until now it was invisible: the only way to find out
   * was to save one and read the scene back. The plan is the one screen that already knows which
   * rooms the archways join, so the button names them and the canvas highlights them.
   */
  const space = useMemo((): (Space & { shapes: Set<string> }) | null => {
    if (layer !== "light" || !plan || !storey || sel?.kind !== "device") return null;
    const room = roomsByBinding.get(Number(sel.id));
    const shape = room && storey.rooms.find((r) => r.roomId === room.id);
    if (!room || !shape) return null;
    const ids = openSpace(storey, plan.wall, shape.id);
    const also = ids
      .filter((id) => id !== shape.id)
      .map((id) => storey.rooms.find((r) => r.id === id)?.roomId)
      .map((rid) => project.rooms.find((r) => r.id === rid))
      .filter((r): r is Room => r != null);
    return { room, also, shapes: new Set(ids) };
  }, [layer, plan, storey, sel, roomsByBinding, project]);

  /**
   * Every light on this floor, coloured by what it has been told or — where nobody has told it
   * anything — by what it is reporting, and what each room adds up to.
   *
   * Off `placed`, so the two layers agree about where a fixture is down to the last centimetre and
   * groups are already dropped: a group binding is an ordinary `light` binding on a group device,
   * and drawing both shows three cans four times while telling both in one scene sends the same
   * bulb two levels.
   */
  const light = useMemo((): LightLayer | null => {
    if (layer !== "light" || !storey) return null;
    const bindings = new Map<number, Binding>();
    for (const d of project.devices) for (const b of d.bindings) bindings.set(b.id, b);

    const fixtures: Fixture[] = [];
    for (const d of placed) {
      if (d.storey !== storey.id || d.kind !== "light") continue;
      const b = bindings.get(d.binding);
      if (b) fixtures.push({ binding: d.binding, name: d.name, x: d.x, y: d.y,
                             ...lit(b, composed[d.binding]) });
    }

    // One wash per drawn shape, over the lights that are *in that core room* rather than over the
    // ones standing inside its outline: a dot dragged a foot past a wall is still the kitchen's
    // bulb, because which room a device belongs to is System Design's to say and not the drawing's.
    // Mean level, and the colour of the brightest — an average of two hexes is a colour neither
    // lamp is showing.
    const wash: Record<string, Lit> = {};
    for (const shape of storey.rooms) {
      if (shape.roomId == null) continue;
      const known = fixtures.filter(
        (f) => roomsByBinding.get(f.binding)?.id === shape.roomId && f.level !== null,
      );
      if (!known.length) continue;
      wash[shape.id] = {
        level: known.reduce((n, f) => n + (f.level ?? 0), 0) / known.length,
        hex: known.reduce((a, b) => ((b.level ?? 0) > (a.level ?? 0) ? b : a)).hex,
      };
    }

    return { fixtures, wash, space: space?.shapes ?? new Set<string>() };
  }, [layer, storey, placed, project, composed, roomsByBinding, space]);

  const setGesture = useCallback((g: Gesture | null) => {
    grip.current = g;
    showGesture(g);
  }, []);

  /**
   * The floor as it is right now, for the handlers rather than for the render.
   *
   * `storey` above is a `useMemo` off state, which is one render behind inside a run of handlers
   * that share a task — three arrow presses before React yields, a drag's worth of moves. Every
   * one of them would then measure from the same stale floor and the last write would win, which
   * is a nudge that silently only moves once. Rendering keeps the memo; anything that computes
   * from the drawing reads this.
   */
  const floor = useRef<string | null>(null);
  floor.current = storeyId;
  const now = useCallback((): Storey | null => {
    const doc = planRef.current;
    if (!doc) return null;
    return doc.storeys.find((s) => s.id === floor.current) ?? lowest(doc.storeys);
  }, []);

  /* ---------------------------------------------------------------- saving */

  const schedule = useCallback(() => {
    setStatus((s) => (s === "conflict" ? s : "unsaved"));
    if (timer.current) clearTimeout(timer.current);
    timer.current = setTimeout(() => saveRef.current(), SETTLE_MS);
  }, []);

  /**
   * Read before writing, and refuse rather than overwrite.
   *
   * `PUT /floorplan` is last-write-wins with no guard of its own, and nothing journals a plan
   * edit — `take_journal` yields nothing for a PUT — so the only other copy of somebody else's
   * drawing is an `/export` they may never have taken. A `GET` first is eight lines, and it turns
   * silently deleting their walls into a sentence somebody can act on.
   */
  const save = useCallback(async () => {
    const doc = planRef.current;
    if (!doc || !stored.current) return;
    setStatus("saving");
    try {
      const server = await api.floorplan();
      if (JSON.stringify(server) !== JSON.stringify(stored.current)) {
        theirs.current = server;
        setStatus("conflict");
        return;
      }
      const answer = await api.saveFloorplan(doc);
      if (answer.error || answer.problems?.length) {
        // Kept on screen, not toasted. Every bound core checks is mirrored in `lib/plan.ts` and
        // applied to every gesture, so a refusal means those two have drifted — a bug in this app
        // rather than a mistake somebody made, and one that will happen again in a minute. The
        // local edits stay: core stored nothing, so what is on screen is the only copy.
        setProblems(answer.problems?.length ? answer.problems
          : [answer.error ?? "the plan was refused"]);
        setStatus("refused");
        return;
      }
      setProblems([]);
      if (answer.unlinked?.length) {
        toast(`${answer.unlinked.length} shape(s) pointed at a room that no longer exists, and are now unlinked.`);
      }
      // Re-read rather than assume core stored what was sent: the PUT unlinks orphan shapes and
      // prunes `placement.rooms` on the way in, so the document it now holds is not the one this
      // tab posted — and the next read-before-save guard would call that somebody else's edit.
      stored.current = await api.floorplan();
      if (planRef.current === doc) setStatus("saved");
      else schedule();
    } catch (e) {
      setStatus("unsaved");
      toast.error(String(e));
    }
  }, [schedule]);
  saveRef.current = () => { void save(); };

  /**
   * Take the controller's copy as what this tab started from, and write over it.
   *
   * The guard above has to be able to fire without a second person drawing anywhere. Core edits
   * the plan on its own account — `forget_room` when a room is deleted in System Design, over MCP
   * or by the model, `forget_binding` when a device goes — and each of those unlinks a shape and
   * drops a `placement` entry without any `PUT` happening. The read-before-save then sees a
   * document it does not recognise and refuses, `schedule` deliberately never clears the latch,
   * and from that moment the tab can be drawn on for an hour with nothing reaching the controller
   * and Reload the only offered way out, which throws all of it away.
   *
   * Re-basing rather than merging, and only when somebody presses the button: the two documents
   * cannot be merged — a floorplan is replaced whole — but posting this one is what the guard was
   * protecting against and no more. The `PUT` unlinks unknown room ids and re-prunes `placement`
   * on the way in, so core's own housekeeping survives being overwritten; what does not is
   * anything a *person* drew elsewhere in the meantime, which is why this is a press and Reload
   * is still beside it.
   */
  const keepMine = useCallback(() => {
    if (!theirs.current) return;
    stored.current = theirs.current;
    theirs.current = null;
    void save();
  }, [save]);

  /* ---------------------------------------------------------------- editing */

  const pushUndo = useCallback((before: Floorplan) => {
    const now = Date.now();
    // Coalesced by time, and the *older* snapshot is the one kept — so one undo goes back to
    // before the whole burst rather than into the middle of a word.
    if (now - pushedAt.current > COALESCE_MS) {
      past.current = [...past.current, before].slice(-UNDO_CAP);
    }
    pushedAt.current = now;
    future.current = [];
    rerender();
  }, []);

  const write = useCallback((next: Floorplan, frame: boolean) => {
    const before = planRef.current;
    // A frame of a drag takes no snapshot: `settle()` pushes the one that covers the whole
    // gesture, because sixty snapshots a second is a stack holding a third of a second of history.
    if (!frame && before) pushUndo(before);
    const clamped = clampPlan(next);
    planRef.current = clamped;
    setPlan(clamped);
    schedule();
  }, [pushUndo, schedule]);

  /** A change worth one undo step: a field, a keystroke, a floor added. Clamped on the way in, so
   *  a save can never be refused for anything this page produced. */
  const edit = useCallback((next: Floorplan) => write(next, false), [write]);

  /** One floor, rewritten. Everything that edits a single storey goes through this, so "which
   *  floor am I on" is answered in one place. */
  const patch = useCallback((mut: (s: Storey) => Storey, frame = false) => {
    const doc = planRef.current;
    const on = now();
    if (!doc || !on) return;
    write({ ...doc, storeys: doc.storeys.map((s) => (s.id === on.id ? mut(s) : s)) }, frame);
  }, [now, write]);

  const begin = () => { held.current = planRef.current; };
  const settle = () => {
    if (held.current && held.current !== planRef.current) pushUndo(held.current);
    held.current = null;
  };

  const step = useCallback((from: "past" | "future") => {
    const take = from === "past" ? past.current : future.current;
    const keep = from === "past" ? future.current : past.current;
    const next = take.pop();
    const now = planRef.current;
    if (!next || !now) return;
    keep.push(now);
    planRef.current = next;
    setPlan(next);
    // A fresh coalescing window: the edit after an undo is its own step, not part of whatever
    // burst was running when the undo happened.
    pushedAt.current = 0;
    schedule();
    rerender();
  }, [schedule]);
  const undo = useCallback(() => step("past"), [step]);
  const redo = useCallback(() => step("future"), [step]);

  /* ---------------------------------------------------------------- first read */

  useEffect(() => {
    let gone = false;
    void (async () => {
      try {
        const doc = await api.floorplan();
        if (gone) return;
        stored.current = doc;
        // Clamped on arrival too. Core's own `check` has passed, so this changes nothing in
        // practice — but it is what guarantees `storeys` is non-empty, and an editor opening onto
        // a building with no floors has no canvas to draw the first wall on.
        const clamped = clampPlan(doc);
        planRef.current = clamped;
        setPlan(clamped);
        const bottom = lowest(clamped.storeys);
        setStorey(bottom.id);
        setView(fit(clamped, bottom));
        setStatus("saved");
        // Whether there is a scan at all, and how big it is. A `HEAD`, so opening the page does not
        // download a photograph twice — the `<image>` is about to fetch it anyway — and the number
        // is only ever used in a sentence, so a controller that does not send a length costs
        // nothing. Asked whether or not the plan points at one, which is the point: a picture no
        // document mentions is invisible otherwise, and this is the only screen that can throw it
        // away.
        const found = await api.underlayHeld().catch(() => ({ held: false, bytes: null }));
        if (!gone) setScan({ ...found, n: 0 });
      } catch (e) {
        if (!gone) setFatal(String(e));
      }
    })();
    return () => { gone = true; };
  }, []);

  /**
   * A pending save is **flushed** on the way out, never cancelled.
   *
   * `App.tsx` renders the three views with a ternary, so leaving this tab unmounts the page and
   * runs this. Cancelling the timer here threw away every edit made in the last 800 ms — draw a
   * room, click System Design, and the room is gone: core never received it, nothing journals a
   * plan edit so there is no other copy, and the undo stack died with the component. The strap
   * had already said `unsaved`, which is the affordance this page offers instead of a Save button,
   * and it was telling the truth right up until the moment the edit was discarded.
   *
   * `save()` reads `planRef`/`stored`, both refs and both still populated during cleanup, and its
   * `setStatus` calls on a component that is going away are no-ops — so the `PUT` completes on its
   * own after the tab has changed, which is exactly what the debounce was always promising.
   */
  useEffect(() => () => {
    if (!timer.current) return;
    clearTimeout(timer.current);
    saveRef.current();
  }, []);

  /**
   * A change of floor drops the selection.
   *
   * `dotRef` above is what stops an off-floor selection from being *moved*; this is what stops it
   * from being *announced*. Without it the live region reads out a device that is not on the
   * drawing any more — with the new floor's name attached to it, which is a sentence that is
   * simply false — and Delete on a room selected upstairs toasts "Room removed." having removed
   * nothing.
   */
  useEffect(() => { setSel(null); }, [storeyId]);

  /**
   * Switching layers drops the selection and puts the pointer back to Select.
   *
   * A room selected on the draw layer is not a fixture, so carrying it across would leave the
   * lighting panel describing something it has no controls for; and a tool left up — Door, say —
   * would turn the first press on a lit drawing into an opening nobody wanted, with the tool strip
   * that would have explained it hidden on this layer.
   */
  useEffect(() => { setSel(null); setTool("select"); }, [layer]);

  /* ---------------------------------------------------------------- geometry */

  /**
   * Everything a gesture may snap to — except the thing it is holding.
   *
   * `holding` is not a refinement. A drag snaps the object's own origin corner, and the object is
   * still standing at that corner while the pointer moves: leave it in the candidate set and the
   * `end` tier matches it first, every time, for as long as the drag is shorter than the snap
   * radius. The room springs back under the hand, moves in whole radius-sized jumps, and no nudge
   * smaller than one is possible at all. A resize is the same story from the other corner.
   */
  const world = useCallback((mods: Mods, holding?: string): SnapWorld => {
    const on = now();
    return {
      boxes: [
        ...(on?.rooms ?? []).map((r) => ({ id: r.id, x: r.x, y: r.y, w: r.w, h: r.h })),
        ...(on?.items ?? []).map((i) => ({ id: i.id, x: i.x, y: i.y, w: i.w, h: i.h })),
      ].filter((b) => b.id !== holding),
      grid,
      lock: mods.shift,
    };
  }, [now, grid]);

  /** Where the pointer really meant. Alt is the escape hatch: one gesture placed exactly where
   *  the hand put it, for the wall that genuinely is 7 cm off its neighbour. */
  const put = useCallback((at: Spot, mods: Mods, anchor?: Spot, holding?: string): Spot =>
    mods.alt ? at : snap(at, world(mods, holding), near.current, anchor), [world]);

  /** Ids are unique per kind across the whole **document**, not per floor: core's `check` refuses
   *  otherwise, and `Placement` and `PlanRoom.room_id` are building-wide keys. So a new room on
   *  the first floor may not take an id the ground floor has. */
  const freshId = useCallback((prefix: "r" | "o" | "i"): string => {
    const taken = new Set<string>();
    for (const s of planRef.current?.storeys ?? []) {
      for (const x of prefix === "r" ? s.rooms : prefix === "o" ? s.openings : s.items) {
        taken.add(x.id);
      }
    }
    let n = 1;
    while (taken.has(`${prefix}${n}`)) n++;
    return `${prefix}${n}`;
  }, []);

  /**
   * The nearest point on any room's bounding-box **frame**, for placing an opening without a
   * pointer.
   *
   * Box edges only, never the outline — the trap `lib/snap.ts` documents at length. An opening on
   * the inside face of an L's bite draws as a perfect archway and joins nothing, because core's
   * `touches` tests the frame, and the two rooms it looked like it opened between quietly stop
   * being one space with nothing anywhere reporting an error.
   */
  const nearestWall = useCallback((at: Spot) => {
    const doc = planRef.current;
    const on = now();
    if (!doc || !on) return null;
    let best: { d: number; x: number; y: number } | null = null;
    for (const r of on.rooms) {
      const xs = clamp(at.x, r.x, r.x + r.w);
      const ys = clamp(at.y, r.y, r.y + r.h);
      for (const p of [{ x: xs, y: r.y }, { x: xs, y: r.y + r.h },
                       { x: r.x, y: ys }, { x: r.x + r.w, y: ys }]) {
        const d = Math.hypot(p.x - at.x, p.y - at.y);
        if (!best || d < best.d) best = { d, ...p };
      }
    }
    // Back through `wallHit`, so what an opening claims to join is what core will say it joins
    // rather than a second opinion worked out here.
    return best ? wallHit(on, doc.wall, best.x, best.y) : null;
  }, [now]);

  /* ---------------------------------------------------------------- making things */

  const addOpening = useCallback((kind: OpeningKind, at: Spot) => {
    const doc = planRef.current;
    const on = now();
    if (!doc || !on) return;
    const hit = wallHit(on, doc.wall, at.x, at.y);
    if (!hit) {
      toast.error(WALL_ONLY);
      return;
    }
    const id = freshId("o");
    const next: PlanOpening = {
      id, kind, x: hit.x, y: hit.y, width: OPENING_WIDTH[kind],
      // Never guessed and never typed: which way an opening runs is which way the wall it landed
      // on runs, and a door lying across its own wall is a hole in the floor.
      along: hit.along,
      height: 0,
    };
    patch((s) => ({ ...s, openings: [...s.openings, clampOpening(next)] }));
    setSel({ kind: "opening", id });
  }, [now, freshId, patch]);

  const addRoom = useCallback((box: Box) => {
    const id = freshId("r");
    const room: PlanRoom = {
      id, name: `Room ${id.slice(1)}`, shape: "rect", x: box.x, y: box.y, w: box.w, h: box.h,
      // Every rectangle carries the default bite. Core validates `cut` on every room, a plain
      // rect included, and refuses the whole document over a zero — and a bite of 0.1 clamped up
      // from nothing is a shape nobody chose that appears the moment they switch to an L.
      cut: { ...DEFAULT_CUT }, turn: 0,
    };
    patch((s) => ({ ...s, rooms: [...s.rooms, clampRoom(room)] }));
    setSel({ kind: "room", id });
  }, [freshId, patch]);

  const addItem = useCallback((kind: PlanItemKind, box: Box) => {
    const id = freshId("i");
    const item: PlanItem = {
      id, kind, x: box.x, y: box.y, w: box.w, h: box.h,
      // Furniture arrives called Furniture rather than nameless: core refuses an unnamed box and
      // takes the whole document with it, and a placeholder in the Inspector's Name field is a
      // thing to type over rather than a save that fails five minutes later.
      ...(kind === "furniture" ? { name: "Furniture" } : {}),
      turn: 0, steps: 13, going: "up", stair: "straight", handed: "right", landing: 0,
    };
    patch((s) => ({ ...s, items: [...s.items, clampItem(item)] }));
    setSel({ kind: "item", id });
  }, [freshId, patch]);

  /* ---------------------------------------------------------------- the scan you trace over */

  /**
   * A picture dropped or chosen: keep the bytes, then put the rectangle on the plan.
   *
   * Two writes, deliberately in that order and deliberately not one. The bytes go to a row of their
   * own in `config.db` — core re-serialises the whole project after every request that changes
   * anything, so a two-megabyte photograph in the plan document would put a two-megabyte write on
   * the path of pressing a light switch — and the rectangle is an ordinary plan edit that rides the
   * debounced `PUT` with everything else. If the upload is refused, nothing touches the drawing.
   *
   * The aspect ratio is read here rather than guessed, and `createImageBitmap` rather than an
   * `<img>` and a load event: it is the platform's own decoder, it needs no element in the
   * document, and it rejects on a file that is not really an image — which is a second opinion in
   * front of core's sniff, given for free and in the browser where the person is.
   */
  const dropImage = useCallback(async (file: File) => {
    const doc = planRef.current;
    if (!doc) return;
    let aspect = 1;
    try {
      const bitmap = await createImageBitmap(file);
      aspect = bitmap.width / bitmap.height;
      bitmap.close();
    } catch {
      toast.error(`${file.name} could not be read as a picture. A PNG or a JPEG.`);
      return;
    }
    // Caught, the way `removeUnderlay` below already catches. `upload` throws on any status that is
    // not 200 — the 413 from the global `MAX_BODY`, a controller that has gone away — and the route's
    // own eight-megabyte refusal is the only failure that arrives as `{error}` at 200. Uncaught, the
    // rest were an unhandled rejection: the file was dropped and absolutely nothing happened, on
    // screen or in the toast strip.
    const answer: { ok?: boolean; bytes?: number; error?: string } =
      await api.putUnderlay(file).catch((e: unknown) => ({ error: String(e) }));
    if (!answer.ok) {
      toast.error(answer.error ?? "the controller would not keep that scan");
      return;
    }
    setScan((s) => ({ held: true, bytes: answer.bytes ?? null, n: s.n + 1 }));
    // Landed on the page rather than where the cursor let go: a scan is a sheet laid over the whole
    // board, and the next thing anybody does is set its scale, which moves it anyway.
    edit({ ...planRef.current!, underlay: fitUnderlay(planRef.current!, aspect) });
    setCalib([]);
    toast("Scan added. Click two points you know the real distance between, then type it.");
  }, [edit]);

  const setUnderlay = useCallback((u: Floorplan["underlay"]) => {
    const doc = planRef.current;
    if (!doc) return;
    edit({ ...doc, underlay: u });
  }, [edit]);

  /**
   * Throw the scan away: the bytes and the rectangle both.
   *
   * The bytes first. A plan whose `underlay` points at nothing draws a broken image; a stored
   * picture no plan points at is invisible and merely wasteful — so if only one of the two writes
   * lands, that is the direction to fail in.
   */
  const removeUnderlay = useCallback(async () => {
    setCalib(null);
    const answer = await api.removeUnderlay().catch((e: unknown) => ({ error: String(e) }));
    if ("error" in answer && answer.error) { toast.error(answer.error); return; }
    setScan({ held: false, bytes: null, n: 0 });
    const doc = planRef.current;
    // The rectangle may already be gone — an Undo takes it and leaves the bytes — and this is then
    // the only half there was to remove. Not a reason to skip the toast: something was thrown away.
    if (!doc?.underlay) {
      toast("Scan removed. It is out of the project and out of every export from here on.");
      return;
    }
    const { underlay: _gone, ...rest } = doc;
    edit(rest);
    // No Undo on this one, unlike every other destructive gesture on this page. The undo stack
    // holds documents, and the document only ever held the rectangle — the picture itself is a row
    // in `config.db` that this has already deleted. An Undo here would put the rectangle back
    // pointing at nothing and draw a broken image, which is worse than the removal it was offering
    // to reverse. Dropping the scan again is a drop away; the walls traced from it are untouched.
    toast("Scan removed. It is out of the project and out of every export from here on.");
  }, [edit]);

  /** One end of the span being measured, clicked on the board or typed in the panel. Two points is
   *  the whole of it, so a third click replaces the second rather than growing a polyline. */
  const setPoint = useCallback((i: 0 | 1, p: PlanPoint) => {
    setCalib((was) => {
      const next = [...(was ?? [])];
      next[i] = p;
      // A gap would make `calib[1]` real and `calib[0]` undefined, which the span cannot use and
      // the marks would draw at the origin. Typing point 2 first fills point 1 with the origin,
      // which is visible and draggable rather than silently broken.
      if (!next[0]) next[0] = { x: 0, y: 0 };
      return next;
    });
  }, []);

  /* ---------------------------------------------------------------- importing a drawing */

  /**
   * A file let go on the board or picked in the panel: a scan to trace over, or a drawing to read.
   *
   * One door for both, because from the hand's point of view they are the same gesture and the
   * difference is what is in the file. The scan path is the fallback for everything the reader
   * cannot do, so the two belong within a sentence of each other on screen as well.
   */
  const takeFile = useCallback((file: File) => {
    if (/^image\/(png|jpeg)$/.test(file.type)) { void dropImage(file); return; }
    if (/\.(dxf|dwg|json)$/i.test(file.name)) {
      // A preview drawn over a lit room is unreadable, and the panel that would explain it is where
      // the lighting controls are. Moving rather than refusing: nothing about an import is a
      // lighting decision, and there is no reason to make somebody find the toggle first.
      setLayer("draw");
      setImporting(file);
      return;
    }
    toast.error(`${file.name} is not something this can read. A DXF or an exported plan to import, `
      + "or a PNG or JPEG to trace over.");
  }, [dropImage]);

  /**
   * Candidates become rooms. The only place an import touches the document.
   *
   * One `edit`, so the whole import is one undo step and one debounced save — reading it back out
   * is a single Ctrl-Z, which is what makes accepting a recognition somebody is unsure about a safe
   * thing to try. Ids are minted here rather than by the reader, because they have to be unique
   * across the **whole document** — core refuses the plan otherwise — and `lib/import.ts` has never
   * seen the plan.
   *
   * The page grows if the drawing is bigger than it, and never shrinks. A house that lands with its
   * far wall off the edge of the page still saves and still draws, but every dimension chain and
   * the extents then measure something that is not on the paper.
   */
  const acceptImport = useCallback((c: Candidate) => {
    const doc = planRef.current;
    const on = now();
    if (!doc || !on) return;
    const taken = { r: new Set<string>(), o: new Set<string>(), i: new Set<string>() };
    for (const s of doc.storeys) {
      for (const x of s.rooms) taken.r.add(x.id);
      for (const x of s.openings) taken.o.add(x.id);
      for (const x of s.items) taken.i.add(x.id);
    }
    const mint = (prefix: "r" | "o" | "i") => {
      const seen = taken[prefix];
      let n = 1;
      while (seen.has(`${prefix}${n}`)) n++;
      seen.add(`${prefix}${n}`);
      return `${prefix}${n}`;
    };
    const rooms = c.rooms.map((r) => clampRoom({ ...r, id: mint("r") }));
    const openings = c.openings.map((o) => clampOpening({ ...o, id: mint("o") }));
    const items = c.items.map((i) => clampItem({ ...i, id: mint("i") }));
    const far = (n: number, of: { x: number; y: number; w: number; h: number }[], axis: "x" | "y") =>
      Math.max(n, ...of.map((b) => b[axis] + (axis === "x" ? b.w : b.h)));

    edit({
      ...doc,
      w: Math.min(MAX_PLAN, far(doc.w, [...rooms, ...items], "x") + 0.5),
      h: Math.min(MAX_PLAN, far(doc.h, [...rooms, ...items], "y") + 0.5),
      storeys: doc.storeys.map((s) => (s.id === on.id
        ? { ...s, rooms: [...s.rooms, ...rooms], openings: [...s.openings, ...openings],
            items: [...s.items, ...items] }
        : s)),
    });
    setImporting(null);
    setProposed(null);
    if (rooms[0]) setSel({ kind: "room", id: rooms[0].id });
    toast(`${rooms.length} room${rooms.length === 1 ? "" : "s"} added to ${on.name}. They are `
      + "ordinary rooms now — drag them, retype them, and link them under Is.",
      { action: { label: "Undo", onClick: () => undo() } });
  }, [now, edit, undo]);

  /* ---------------------------------------------------------------- devices */

  /**
   * A device dot, posed. The first and only writer of `placement.devices` in the system.
   *
   * The entry lands on **the floor being shown**, which is the whole of what a gesture on this
   * canvas can mean: the dot was put down here, on this drawing, and the drawing is one floor.
   * Inheriting the storey from wherever the guess came from would mean dragging a ghost that had
   * been guessed onto the ground floor and having it save itself upstairs.
   *
   * Clamped against **this floor's** ceiling and not the building's, because that is what core
   * bounds a mounting height against — so a device dragged downstairs into a room with a lower
   * ceiling comes down with it rather than becoming a document core refuses.
   */
  const poseDot = useCallback((binding: number, at: Pose, frame: boolean) => {
    const doc = planRef.current;
    const on = now();
    if (!doc || !on) return;
    write({
      ...doc,
      placement: {
        ...doc.placement,
        devices: {
          ...doc.placement.devices,
          [binding]: { ...clampPose(at, on.ceiling_height), storey: on.id },
        },
      },
    }, frame);
  }, [now, write]);

  /** Dragged or nudged: the position moves and the rest of the pose goes with it. Read off the
   *  document rather than off the dot, because a drag's last frame may not have rendered — and
   *  because a guess has no pose to carry, which is the same thing said the other way round. */
  const moveDot = useCallback((binding: number, to: Spot, frame: boolean) => {
    const held = planRef.current?.placement.devices[binding];
    poseDot(binding, { ...held, x: to.x, y: to.y }, frame);
  }, [poseDot]);

  /**
   * Put a device with nowhere to go on this floor, selected.
   *
   * The only way onto the plan for a device whose room nobody has drawn, and it has two ends on
   * purpose. Dropped, `at` is where the cursor let go. Pressed — the button on every row of the
   * adrift list — it is the middle of the view, because a list you can only drag out of is a list
   * a keyboard cannot reach at all. Once the dot is on the floor it drags and nudges like every
   * other, so this is the whole of the difference between the two.
   */
  const putOnFloor = useCallback((binding: number, at?: Spot) => {
    moveDot(binding, at ?? { x: view.x + view.w / 2, y: view.y + view.h / 2 }, false);
    setSel({ kind: "device", id: String(binding) });
  }, [moveDot, view]);

  /** Forget where somebody put a device, so it goes back to being a guess. The only way back from
   *  a drag other than undo, and the reason Delete on a dot is not a destructive gesture. */
  const forgetDot = useCallback((binding: number) => {
    const doc = planRef.current;
    if (!doc || !doc.placement.devices[binding]) return;
    const devices = { ...doc.placement.devices };
    delete devices[binding];
    write({ ...doc, placement: { ...doc.placement, devices } }, false);
  }, [write]);

  /**
   * Say what a drag did and did not do, when a dot lands outside the room it belongs to.
   *
   * It does not move the device between rooms, and it must not: a plan is a drawing, and which
   * room a device is in is a fact about the project that System Design owns. Rewriting it from a
   * drag would mean a nudge that overshot a wall silently re-homed a light — and the scenes, the
   * open-space widening and every "turn the kitchen off" would follow it.
   */
  const strayed = useCallback((dot: Dot, to: Spot) => {
    const doc = planRef.current;
    const on = now();
    if (!doc || !on || dot.room == null) return;
    const shape = on.rooms.find((r) => r.roomId === dot.room);
    if (!shape || contains(polygon(shape), to)) return;
    toast(`${dot.name} is drawn outside ${shape.name} now. Which room it belongs to is set in `
      + `System Design — this moved the drawing, not the house.`);
  }, [now]);

  const removeSel = useCallback(() => {
    const gone = sel;
    if (!gone) return;
    if (gone.kind === "device") {
      // Not a delete. Nothing on this page may remove a device from the house — that is System
      // Design's, and a Delete key that unpaired a bulb because somebody meant to tidy the drawing
      // would be the worst gesture in the app. All this forgets is where it was put.
      const dot = dotRef.current.get(gone.id);
      if (!dot?.arranged) {
        toast(`${dot?.name ?? "That device"} is already where the drawing guessed. `
          + "Drag it to say where it really is.");
        return;
      }
      forgetDot(Number(gone.id));
      toast(`${dot.name} is back to where the plan guesses it is.`,
        { action: { label: "Undo", onClick: () => undo() } });
      return;
    }
    // Asked before it is taken away, and off the live document rather than the render's copy: a
    // Delete that arrives during a run of keystrokes reads a floor one render behind.
    const what = gone.kind === "room" ? "Room" : gone.kind === "opening" ? "Opening"
      : ITEMS[now()?.items.find((i) => i.id === gone.id)?.kind ?? "void"];
    patch((s) => ({
      ...s,
      rooms: gone.kind === "room" ? s.rooms.filter((r) => r.id !== gone.id) : s.rooms,
      openings: gone.kind === "opening" ? s.openings.filter((o) => o.id !== gone.id) : s.openings,
      items: gone.kind === "item" ? s.items.filter((i) => i.id !== gone.id) : s.items,
    }));
    setSel(null);
    // The affordance a delete needs. The shortcut is not discoverable and the undo stack is
    // invisible, so the one destructive gesture on this page says out loud how to take it back.
    toast(`${what} removed.`, { action: { label: "Undo", onClick: () => undo() } });
  }, [sel, patch, undo, forgetDot, now]);

  /**
   * Move or resize whatever is selected, in **parameters**.
   *
   * `f` is handed the object's current box and answers with what changes about it. There is no
   * path anywhere on this page by which a gesture computes an outline and stores it: an L keeps
   * its bite as a fraction and comes out the right shape at the new size, where a stored polygon
   * would come out of square the first time somebody dragged a corner.
   */
  const shape = useCallback((on: Sel, frame: boolean, f: (box: Box) => Partial<Box>) => {
    if (on.kind === "room") {
      patch(withRoom(on.id, (r) => clampRoom({ ...r, ...f(r) })), frame);
    } else if (on.kind === "item") {
      patch(withItem(on.id, (i) => clampItem({ ...i, ...f(i) })), frame);
    }
  }, [patch]);

  /** An opening moves by asking which wall it is over now, not by adding a delta. Nudged round a
   *  corner it lands on the next wall; dragged into open floor it stays where it was, because an
   *  opening off a wall is an opening core reads as joining nothing. */
  const slide = useCallback((id: string, to: Spot, frame: boolean) => {
    const doc = planRef.current;
    const on = now();
    if (!doc || !on) return;
    const hit = wallHit(on, doc.wall, to.x, to.y);
    if (!hit) return;
    patch(withOpening(id, (o) =>
      clampOpening({ ...o, x: hit.x, y: hit.y, along: hit.along })), frame);
  }, [now, patch]);

  /* ---------------------------------------------------------------- gestures */

  const boxOfDraft = (g: Gesture): Box => {
    if (g.at !== "make") return { x: 0, y: 0, w: 0, h: 0 };
    return {
      x: Math.min(g.from.x, g.to.x), y: Math.min(g.from.y, g.to.y),
      w: Math.abs(g.to.x - g.from.x), h: Math.abs(g.to.y - g.from.y),
    };
  };

  const finish = useCallback((tool_: Tool, box: Box) => {
    if (tool_ === "room") addRoom(box);
    else if (tool_ === "stairs" || tool_ === "void" || tool_ === "furniture") addItem(tool_, box);
  }, [addRoom, addItem]);

  const onDown = useCallback((at: Spot, target: Target, mods: Mods) => {
    const doc = planRef.current;
    const here = now();
    if (!doc || !here) return;
    // Setting a scan's scale is a measurement, not a gesture, so it comes first and swallows the
    // press. Raw, never snapped: the points are features of a photograph — the ends of a printed
    // dimension, the jambs of a door — and a 5 cm grid step would quantise the very span the
    // typed distance is about to be divided by.
    if (calib) {
      setPoint(calib.length >= 2 ? 1 : (calib.length as 0 | 1), at);
      return;
    }
    // The lighting layer picks fixtures; it does not draw. Everything below this line writes the
    // document and saves it — a press inside a room starts a move, the corner handles resize —
    // while the tool strip, the handles, the extents and the Inspector are all hidden, so the
    // edit happens with nothing on screen that could explain it and no panel to undo it from.
    // `Lighting.tsx` says in its first paragraph that nothing there touches the drawing; this is
    // what makes that true of the canvas underneath it as well.
    if (layer === "light") { if (target?.kind !== "handle") setSel(target); return; }
    const opening = OPENING_TOOLS[tool];
    if (opening) {
      setGesture({ at: "open", opening, on: wallHit(here, doc.wall, at.x, at.y) });
      return;
    }
    if (tool !== "select") {
      const p = put(at, mods);
      setGesture({ at: "make", tool, from: p, to: p });
      return;
    }
    if (target?.kind === "handle") {
      const box = sel && boxOf(here, sel);
      if (!sel || !box) return;
      // The corner diagonally opposite the one being dragged stays where it is. That is what
      // makes a resize a resize rather than a move with a size change stapled to it.
      const opposite = [
        { x: box.x + box.w, y: box.y + box.h }, { x: box.x, y: box.y + box.h },
        { x: box.x, y: box.y }, { x: box.x + box.w, y: box.y },
      ][target.corner];
      begin();
      setGesture({ at: "size", sel, anchor: opposite });
      return;
    }
    if (target) {
      // A dot is not in the storey — it is in `placement.devices`, or nowhere yet because it is
      // still a guess. Either way its own position is what the drag measures from, so that
      // grabbing the edge of a dot does not snap its centre to the pointer.
      const from = target.kind === "device" ? dotRef.current.get(target.id) : boxOf(here, target);
      setSel(target);
      begin();
      setGesture({ at: "move", sel: target, grab: at, origin: from ? { x: from.x, y: from.y } : at });
      return;
    }
    setSel(null);
  }, [now, tool, sel, put, setGesture, layer, calib, setPoint]);

  const onMove = useCallback((at: Spot, mods: Mods) => {
    const doc = planRef.current;
    const here = now();
    const g = grip.current;
    if (!doc || !here || !g) return;

    if (g.at === "make") { setGesture({ ...g, to: put(at, mods, g.from) }); return; }
    if (g.at === "open") {
      setGesture({ ...g, on: wallHit(here, doc.wall, at.x, at.y) });
      return;
    }
    if (g.at === "size") {
      const p = put(at, mods, g.anchor, g.sel.id);
      shape(g.sel, true, () => ({
        x: Math.min(p.x, g.anchor.x), y: Math.min(p.y, g.anchor.y),
        w: Math.abs(p.x - g.anchor.x), h: Math.abs(p.y - g.anchor.y),
      }));
      return;
    }
    if (g.sel.kind === "opening") { slide(g.sel.id, at, true); return; }
    // Snap the object's own origin corner rather than the pointer, so two rooms dragged together
    // meet on their corners instead of wherever the hand happened to grab them — and hand `world`
    // the id being dragged, or that corner's first candidate is the corner it is standing on.
    const p = put(
      { x: g.origin.x + (at.x - g.grab.x), y: g.origin.y + (at.y - g.grab.y) },
      mods, undefined, g.sel.id,
    );
    if (g.sel.kind === "device") { moveDot(Number(g.sel.id), p, true); return; }
    shape(g.sel, true, () => ({ x: p.x, y: p.y }));
  }, [now, put, shape, slide, moveDot, setGesture]);

  const onUp = useCallback(() => {
    const g = grip.current;
    setGesture(null);
    if (!g) return;
    if (g.at === "open") {
      if (g.on) addOpening(g.opening, g.on);
      else toast.error("An opening has to sit on a wall. Drop it on the edge of a room.");
      return;
    }
    if (g.at === "make") {
      const box = boxOfDraft(g);
      // A click with a tool up is a click, not a room the size of a pinhead. Clamping it up to
      // the minimum instead would leave a 1 m box in the corner of the drawing every single time
      // somebody put the tool down without drawing.
      const floor = (g.tool === "room" ? MIN_ROOM : MIN_ITEM) / 2;
      if (box.w < floor && box.h < floor) return;
      finish(g.tool, box);
      return;
    }
    settle();
    if (g.at === "move" && g.sel.kind === "device") {
      // Where the drag actually left it, off `planRef` rather than off the dot: `dotRef` is built
      // during render and the last frame of a drag may not have rendered yet, so the dot still
      // says where the gesture started.
      const dot = dotRef.current.get(g.sel.id);
      const at = planRef.current?.placement.devices[Number(g.sel.id)];
      if (dot && at) strayed(dot, at);
    }
    // `settle` and `boxOfDraft` are re-made every render and read nothing that outlives a frame.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [addOpening, finish, strayed, setGesture]);

  /* ---------------------------------------------------------------- the numeric field */

  const selRoom = sel?.kind === "room" ? storey?.rooms.find((r) => r.id === sel.id) : undefined;
  const selItem = sel?.kind === "item" ? storey?.items.find((i) => i.id === sel.id) : undefined;
  const selOpening = sel?.kind === "opening"
    ? storey?.openings.find((o) => o.id === sel.id) : undefined;
  const across = axis % 2 === 0;

  /** The span being calibrated, once both ends are down. `null` at every other moment, which is
   *  what the always-mounted field and the Enter key below both branch on. */
  const span = calib?.length === 2
    ? Math.hypot(calib[1].x - calib[0].x, calib[1].y - calib[0].y) : null;

  const dim = (() => {
    // Above the selection, because a calibration is what the field is for while it is running —
    // and the number in it is what the two clicked points currently measure, so typing over it is
    // literally correcting the drawing's idea of the distance.
    if (span != null) return { label: "Real distance", metres: span };
    if (gesture?.at === "make") {
      const b = boxOfDraft(gesture);
      return { label: across ? "Width" : "Height", metres: across ? b.w : b.h };
    }
    if (selRoom) return { label: across ? "Width" : "Height", metres: across ? selRoom.w : selRoom.h };
    if (selItem) return { label: across ? "Width" : "Height", metres: across ? selItem.w : selItem.h };
    if (selOpening) return { label: "Opening width", metres: selOpening.width };
    return { label: "New room", metres: 3 };
  })();

  /** A typed length lands wherever the drawing is: on the rubber band if one is up, on the
   *  selection if there is one, and otherwise on a new room in the middle of the view. That last
   *  arm is what makes this field a drawing path on its own rather than a shortcut for one. */
  const onDim = useCallback((metres: number) => {
    const g = grip.current;
    // The scan's scale, and nothing else while it is being set. One `edit`, so the whole
    // calibration is one undo step and one debounced save.
    if (calib?.length === 2) {
      const doc = planRef.current;
      const scaled = doc?.underlay && calibrate(doc.underlay, calib[0], calib[1], metres);
      if (!doc || !scaled) {
        toast.error("Pick two points that are not the same point, and a distance above zero.");
        return;
      }
      edit({ ...doc, underlay: scaled });
      setCalib(null);
      // `calibrate` caps the factor rather than the sides, so a scale that would take the picture
      // off a 60 m page comes back at the page's own limit with its shape intact. Said out loud:
      // the span typed is then not the span on screen, and the usual cause is the units — 20 m
      // typed for a span that is 2. Silence here is a scan that is quietly the wrong size.
      if (scaled.w >= MAX_PLAN || scaled.h >= MAX_PLAN) {
        toast.warning(`Scan scaled as far as a ${MAX_PLAN} m page allows, keeping its shape — the `
          + "distance you typed would put it past the edge. Check the units and try again.");
        return;
      }
      // `length` answers with the bare number, because everywhere else it is used the unit is the
      // dimension chain's and is implied by the drawing. In a sentence it has to be said.
      toast(`Scan scaled so that span is ${showLength(metres, unit)} ${lengthUnit(unit)}. `
        + "Trace away.");
      return;
    }
    if (g?.at === "make") {
      // Away from the point the drag started, keeping whichever direction it was already going.
      const sign = (d: number) => Math.sign(d) || 1;
      const to = across
        ? { x: g.from.x + sign(g.to.x - g.from.x) * metres, y: g.to.y }
        : { x: g.to.x, y: g.from.y + sign(g.to.y - g.from.y) * metres };
      setGesture(null);
      finish(g.tool, boxOfDraft({ ...g, to }));
      return;
    }
    if (sel && sel.kind !== "opening") {
      shape(sel, false, () => (across ? { w: metres } : { h: metres }));
      return;
    }
    if (selOpening) {
      patch(withOpening(selOpening.id, (o) => clampOpening({ ...o, width: metres })));
      return;
    }
    addRoom({ x: view.x + view.w / 2 - metres / 2, y: view.y + view.h / 2 - metres / 2,
              w: metres, h: metres });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [across, sel, selOpening, shape, patch, addRoom, finish, view, setGesture, calib, edit, unit]);

  /* ---------------------------------------------------------------- the keyboard */

  const say = useCallback((m: number) =>
    (unit === "metric" ? `${m.toFixed(1)} metres` : showLength(m, unit)), [unit]);

  const describe = useCallback((s: Sel): string => {
    const on = storey;
    if (!on) return "";
    if (s.kind === "device") {
      const d = dotRef.current.get(s.id);
      if (!d) return "";
      // On the lighting layer the sentence is about the light rather than about the drawing: how
      // bright it is, and whether this scene has anything to say about it. A screen reader gets
      // nothing at all from a wash and a halo, so the label is the whole of that information.
      const f = light?.fixtures.find((x) => String(x.binding) === s.id);
      if (f) {
        return `${f.name}, ${roomOf(f.binding)?.title ?? on.name}, `
          + (f.level === null ? "not reporting" : `${Math.round(f.level)} percent`)
          + (composed[f.binding] ? ", set in this scene" : "");
      }
      // The sentence ends on whether it is a guess, because that is the one thing a screen reader
      // cannot get from the dashes.
      return `${d.name}, ${d.kind}, ${on.name}`
        + (d.arranged ? ", placed by hand" : ", placed automatically");
    }
    if (s.kind === "room") {
      const r = on.rooms.find((x) => x.id === s.id);
      return r ? `${r.name || "Room"}, ${say(r.w)} by ${say(r.h)}, ${on.name}` : "";
    }
    if (s.kind === "item") {
      const i = on.items.find((x) => x.id === s.id);
      if (!i) return "";
      const what = i.kind === "stairs" ? `Stairs going ${i.going}`
        : i.kind === "furniture" ? (i.name || ITEMS.furniture) : ITEMS.void;
      return `${what}, ${say(i.w)} by ${say(i.h)}, ${on.name}`;
    }
    const o = on.openings.find((x) => x.id === s.id);
    return o ? `${o.kind}, ${say(o.width)} wide, ${on.name}` : "";
  }, [storey, say, light, composed, roomOf]);

  const nudge = useCallback((dx: number, dy: number, big: boolean) => {
    const on = now();
    if (!sel || !on) return;
    const by = unitStep(unit) * (big ? 10 : 1);
    // A dot is not in the storey; it is a guess or a `placement` entry. Nudging one is the whole
    // keyboard path onto the plan for a device, and the first arrow press is also what turns a
    // guess into a decision — which is the same thing the first drag does.
    const from = sel.kind === "device" ? dotRef.current.get(sel.id) : boxOf(on, sel);
    if (!from) return;
    const to = { x: from.x + dx * by, y: from.y + dy * by };
    if (sel.kind === "device") moveDot(Number(sel.id), to, false);
    else if (sel.kind === "opening") slide(sel.id, to, false);
    else shape(sel, false, () => to);
  }, [sel, now, unit, slide, shape, moveDot]);

  const rotate = useCallback((by: number) => {
    if (!sel) return;
    // A quarter, never an angle. The box stays square to the page, so a dimension chain along it
    // still measures something.
    if (sel.kind === "room") patch(withRoom(sel.id, (r) => clampRoom({ ...r, turn: r.turn + by })));
    if (sel.kind === "item") patch(withItem(sel.id, (i) => clampItem({ ...i, turn: i.turn + by })));
  }, [sel, patch]);

  /**
   * A tool and a point in metres → that thing on the drawing. **The one gate.**
   *
   * A letter key, a drop out of the tool strip and — through `finish` below, which is the same
   * three calls handed a box somebody dragged instead of a default one — a rubber band all end
   * here. Adding the drop was what made this worth extracting: a second copy of "a room is 3 × 3
   * centred on the point, an opening asks the wall" is a second place for the two to disagree
   * about what dropping a Door does, and the drop is the one people will use.
   *
   * `at` is already decided — snapped by the caller, or the wall point an opening landed on. There
   * is nothing left to infer here, which is what lets the ghost drawn during a drag be computed
   * from the same `landing()` the drop uses and be a promise rather than a guess.
   */
  const placeAt = useCallback((want: Tool, at: Spot) => {
    const opening = OPENING_TOOLS[want];
    // Back through `addOpening` rather than writing the opening here: it re-asks `wallHit` and so
    // refuses in the one voice, whether the point came from a press, a letter or a drop.
    if (opening) { addOpening(opening, at); return; }
    const size = DEFAULT_SIZE[want];
    if (!size) return;
    const box = { x: at.x - size.w / 2, y: at.y - size.h / 2, w: size.w, h: size.h };
    finish(want, box);
  }, [addOpening, finish]);

  /** A letter puts one of that kind in the middle of the view, selected and ready to be typed at.
   *  The same letters the tool strip shows, off the same table, so the two cannot drift. */
  const place = useCallback((want: Tool) => {
    setTool(want);
    const centre = { x: view.x + view.w / 2, y: view.y + view.h / 2 };
    // The middle of the view is almost never on a wall, so an opening is offered the nearest one
    // on the floor instead — the forgiveness a keyboard needs and a cursor does not, and the whole
    // of what this path does differently. Nothing is snapped: a letter key has no pointer that
    // could have meant somewhere near here, so there is nothing for the snap to infer from.
    const at = OPENING_TOOLS[want] ? nearestWall(centre) : centre;
    if (!at) {
      toast.error("Nothing on this floor to put an opening in yet. Draw a room first.");
      return;
    }
    placeAt(want, at);
  }, [view, nearestWall, placeAt]);

  /* ---------------------------------------------------------------- dragging things on */

  /**
   * Where a drop would land, in metres, or `null` when it would be refused.
   *
   * Asked twice for the same drag: by the ghost on every `dragover`, and by the drop itself. That
   * is the whole reason it is a function — a preview that works out its own idea of where the
   * thing goes is a preview that is eventually a few centimetres wrong, and then it is worse than
   * no preview at all, because the only thing a ghost is for is making the drop predictable.
   */
  const landing = useCallback((what: PlanDrop, at: Spot, mods: Mods): Spot | null => {
    const t = toolOf(what);
    if (t && OPENING_TOOLS[t]) {
      const doc = planRef.current;
      const on = now();
      // Raw, never snapped, exactly as a press with a door tool up is. Which wall an opening is on
      // is the only thing that decides where it goes, and a grid step of half a metre would carry
      // the point clean off the wall it was dropped on — refusing a drop that was on one.
      return doc && on ? wallHit(on, doc.wall, at.x, at.y) : null;
    }
    return put(at, mods);
  }, [now, put]);

  const dropped = useCallback((at: Spot, mods: Mods, payload: string) => {
    setOver(null);
    setCarry(null);
    // Anything not ours falls through untouched: a row out of the device tree, a driver id out of
    // the catalogue, a file. `lib/plandrop.ts` is the one thing that decides, and it says no by
    // default rather than reading whatever it was handed.
    const what = planDrop(payload);
    if (!what) return;
    const to = landing(what, at, mods);
    if (!to) { toast.error(WALL_ONLY); return; }
    if (what.kind === "device") { putOnFloor(what.binding, to); return; }
    const t = toolOf(what);
    if (t) placeAt(t, to);
  }, [landing, putOnFloor, placeAt]);

  /**
   * Cleaning up after a drag, however it ended.
   *
   * On `window` because `dragend` fires on the *source* — the button back in the strip — and is
   * the only event that fires for every way a drag can finish: dropped on the board, dropped on
   * the panel beside it, cancelled with Escape, let go over another window. Without it a drag
   * abandoned anywhere but over the canvas leaves a ghost standing on the drawing that nothing
   * will ever clear. One listener rather than a handler per draggable, because it bubbles.
   */
  useEffect(() => {
    const end = () => { setCarry(null); setOver(null); };
    window.addEventListener("dragend", end);
    return () => window.removeEventListener("dragend", end);
  }, []);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const meta = e.metaKey || e.ctrlKey;
      if (meta && e.key.toLowerCase() === "s") {
        e.preventDefault();
        if (timer.current) clearTimeout(timer.current);
        void save();
        return;
      }
      if (meta && e.key.toLowerCase() === "z") {
        e.preventDefault();
        if (e.shiftKey) redo(); else undo();
        return;
      }
      // Everything below is a bare key, and a bare key belongs to whatever is being typed into.
      const el = e.target as HTMLElement | null;
      if (el && /^(input|select|textarea)$/i.test(el.tagName)) return;
      if (meta || e.altKey) return;

      if (e.key === "Escape") {
        setGesture(null);
        // A half-set scale is the one thing Escape has to reach that is not a gesture: the board
        // is in a mode with a crosshair on it and no rubber band, so without this the only way out
        // is to find the Done button.
        setCalib(null);
        if (held.current) {
          // A cancelled gesture puts the document back where the pointer went down. It still
          // schedules: the frames already written are on screen and in `planRef`, so leaving the
          // rollback unsaved would keep the abandoned drag on the controller.
          planRef.current = held.current;
          setPlan(held.current);
          held.current = null;
          schedule();
        }
        setSel(null);
        return;
      }
      if (e.key === "0") {
        const on = now();
        if (planRef.current && on) setView(fit(planRef.current, on));
        return;
      }
      // Nothing below this line on the lighting layer. Every one of them edits the drawing and
      // saves it — Delete forgets a fixture's placement or removes a room outright, an arrow
      // promotes a guessed dot into a pinned one, `[` turns a room a quarter — and none of them
      // has an affordance there: the tool strip is hidden, the handles and the dimension chain
      // are suppressed, and the panel that would explain the edit has been replaced by the
      // lighting one, whose first paragraph says nothing here writes `PUT /floorplan`. The tool
      // letters were the only part of this that was guarded, and they were the part that showed.
      // ⌘S, ⌘Z, Escape and `0` stay live above: saving, undoing and framing are not drawing.
      if (layer === "light") return;
      if (e.key === "Delete" || e.key === "Backspace") { e.preventDefault(); removeSel(); return; }
      if (e.key === "[") { rotate(-1); return; }
      if (e.key === "]") { rotate(1); return; }
      if (e.key.startsWith("Arrow")) {
        e.preventDefault();
        const [dx, dy] = e.key === "ArrowLeft" ? [-1, 0] : e.key === "ArrowRight" ? [1, 0]
          : e.key === "ArrowUp" ? [0, -1] : [0, 1];
        nudge(dx, dy, e.shiftKey);
        return;
      }
      const t = TOOLS.find((x) => x.key === e.key.toLowerCase());
      if (!t) return;
      if (t.id === "select") setTool("select"); else place(t.id);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [save, undo, redo, removeSel, rotate, nudge, place, now, schedule, setGesture, layer]);

  /* ---------------------------------------------------------------- rendering */

  const setUnit = (u: Unit) => { setUnitState(u); saveUnit(u); };

  if (fatal) {
    return (
      <div className="pane">
        <h1>The drawing could not be read</h1>
        <p className="lede">{fatal}</p>
      </div>
    );
  }
  if (!plan || !storey) return <div className="pane"><p className="empty">Loading the plan…</p></div>;

  /**
   * The ghost under a drag: what the drop would make, drawn where it would make it.
   *
   * The rubber band and the opening spot over again rather than a third kind of preview, because a
   * dropped room *is* a box and a dropped opening *is* a point on a wall. Refusal comes with it for
   * free: `.pl-spot.bad` is already the red circle that means "not on a wall", so a door dragged
   * over open floor says no while there is still time to move, instead of toasting after the fact.
   */
  const ghost = ((): Draft | null => {
    if (!carry || !over) return null;
    const to = landing(carry, over.at, over.mods);
    if (!to) return { kind: "spot", x: over.at.x, y: over.at.y, ok: false };
    const t = toolOf(carry);
    const size = t && DEFAULT_SIZE[t];
    return size
      ? { kind: "box", x: to.x - size.w / 2, y: to.y - size.h / 2, ...size }
      : { kind: "spot", x: to.x, y: to.y, ok: true };
  })();

  const underlayPanel: UnderlayPanel = {
    at: plan.underlay,
    held: scan.held,
    bytes: scan.bytes,
    put: (f) => void dropImage(f),
    set: setUnderlay,
    remove: () => void removeUnderlay(),
    calib,
    calibrate: (on) => setCalib(on ? [] : null),
    setPoint,
  };

  /** Every room in the building, not on this floor. The nudge is about what is in the *project*,
   *  and a scan traced across two storeys is done when the house is done rather than when the
   *  ground floor is. */
  const traced = plan.storeys.reduce((n, s) => n + s.rooms.length, 0);

  const draft: Draft | null =
    gesture?.at === "make" ? { kind: "box", ...boxOfDraft(gesture) }
      : gesture?.at === "open"
        ? { kind: "spot", x: gesture.on?.x ?? view.x + view.w / 2,
            y: gesture.on?.y ?? view.y + view.h / 2, ok: !!gesture.on }
        : ghost;

  const word: Record<Status, string> = {
    loading: "loading", saved: "saved", unsaved: "unsaved", saving: "saving…",
    refused: "refused", conflict: "out of date",
  };

  return (
    <div className="pl">
      <Tools plan={plan} storey={storey.id} setStorey={setStorey} edit={edit} layer={layer}
             underlay={underlayPanel} importFile={takeFile}
             tool={tool} setTool={setTool} unit={unit} setUnit={setUnit}
             grid={grid} setGrid={setGrid} adrift={adrift} putOnFloor={putOnFloor}
             startDrag={setCarry}
             dim={dim} axis={axis} setAxis={setAxis} live={!!gesture} onDim={onDim}
             onCancel={() => setGesture(null)}
             undo={undo} redo={redo}
             canUndo={past.current.length > 0} canRedo={future.current.length > 0} />

      <div className="pl-board">
        <div className="pl-strap">
          <span className="pl-floorname">{storey.name}</span>
          <span className={cx("pl-status", status)}>{word[status]}</span>
          {/* A layer of the same drawing, not a second page. The walls dim, the fixtures light up,
              and the storey, the selection, the undo stack and the save carry straight across. */}
          <Segmented value={layer} onChange={setLayer} label="Layer"
                     options={[{ id: "draw", label: "Draw" }, { id: "light", label: "Lighting" }]} />
          {/* A real checkbox rather than a third segment: coverage is not a mode you are in
              instead of drawing or lighting, it is a thing shown over whichever of the two you
              are doing. A `<label>` around the input is the whole of the keyboard story — Tab
              reaches it and Space flips it, with no handler to write. */}
          <label className="pl-toggle">
            <input type="checkbox" checked={coverage}
                   onChange={(e) => setCoverage(e.target.checked)} />
            Coverage
          </label>
          <span className="spread" />
          <span className="sub">
            {layer === "light"
              ? `${light?.fixtures.length ?? 0} lights · nothing here moves the house until you `
                + "press Try it"
              : `${storey.rooms.length} rooms · ${storey.openings.length} openings · `
                + `${storey.items.length} items · wheel zooms, space drags, 0 fits`}
          </span>
        </div>

        {status === "conflict" && (
          <div className="pl-refusal">
            <strong>The controller is holding a plan this tab has not seen.</strong>
            <p>
              A floorplan is replaced whole, so this has to be one or the other. Somebody may have
              redrawn it — or a room or a device was removed elsewhere in the app, which edits the
              plan without anybody drawing. Nothing here has been saved since, and it will not be
              until you pick.
            </p>
            <button className="act primary" onClick={keepMine}>Keep what is on this screen</button>
            <button className="act" onClick={() => window.location.reload()}>
              Reload theirs, discarding this
            </button>
          </div>
        )}
        {problems.length > 0 && (
          <div className="pl-refusal">
            <strong>The controller refused this drawing.</strong>
            <p>
              Nothing was stored, so what is on screen is the only copy. Every one of these is a
              bound this editor should have applied as you drew — it is a bug here, not a mistake
              you made.
            </p>
            <ul>{problems.map((p) => <li key={p}>{p}</li>)}</ul>
          </div>
        )}

        {/* Said once, and only when the tracing is essentially done. An 8 MB drafting aid riding
            in every export forever because nobody remembered is what this whole feature has to be
            designed against, and the moment to say so is when the walls are drawn — not while
            somebody is still using it. */}
        {plan.underlay && !nudged && traced >= TRACED_ENOUGH && (
          <div className="pl-refusal">
            <strong>{traced} rooms traced. Still carrying the scan?</strong>
            <p>
              It is in the project and in every export from here on
              {scan.bytes != null && <>, at {mb(scan.bytes)}</>}. The walls do not need it any more.
            </p>
            <button className="act primary" onClick={() => { setNudged(true); void removeUnderlay(); }}>
              Remove the scan
            </button>
            <button className="act" onClick={() => setNudged(true)}>Keep it for now</button>
          </div>
        )}

        <Canvas plan={plan} storey={storey} sel={sel} tool={tool} unit={unit}
                layer={layer} light={light} coverage={coverage}
                dots={placed.filter((d) => d.storey === storey.id)}
                view={view} setView={setView} draft={draft} grid={grid}
                // The counter is what makes a second scan appear: one URL serves every picture
                // there will ever be, and an `href` whose string did not change is not re-fetched.
                underlay={plan.underlay
                  ? { href: `${api.underlayUrl}?v=${scan.n}`, at: plan.underlay } : null}
                calib={calib} proposed={proposed}
                setNear={(m) => { near.current = m; }}
                onDown={onDown} onMove={onMove} onUp={onUp}
                onDragTo={(at, mods) => setOver({ at, mods })}
                onDragOut={() => setOver(null)} onDropAt={dropped}
                onDropFile={takeFile}
                onSelect={setSel} describe={describe} />

        {/* Without this a screen reader gets nothing at all out of a drawing board: the shapes are
            focusable, but moving one with the arrow keys is silent, and so is every change the
            Inspector makes to whatever is selected. */}
        <p className="sr-only" aria-live="polite">{sel ? describe(sel) : "Nothing selected"}</p>
      </div>

      {/* An import takes the right-hand panel while it runs, over both the Inspector and the
          lighting controls. It is a task with a beginning and an end and a decision at the end of
          it, and the thing it needs the panel for — the layer list — is the whole of the
          recognition. Cancelling or accepting gives the panel straight back. */}
      {importing
        ? (
          <Suspense fallback={<div className="panel pl-inspector">
            <div className="panel-head"><span className="panel-title">Import</span></div>
            <div className="panel-body"><p className="empty">Opening the reader…</p></div>
          </div>}>
            <Import file={importing} storey={storey} onPreview={setProposed}
                    onAccept={acceptImport}
                    onClose={() => { setImporting(null); setProposed(null); }} />
          </Suspense>
        )
        : layer === "light"
        ? (
          <Lighting project={project} fixtures={light?.fixtures ?? []} roomOf={roomOf}
                    sel={sel?.kind === "device" ? Number(sel.id) : null}
                    setSel={(b) => setSel({ kind: "device", id: String(b) })}
                    composed={composed} setComposed={setComposed}
                    name={sceneName} setName={setSceneName}
                    sceneId={sceneId} setSceneId={setSceneId}
                    space={space} preview={preview} setPreview={setPreview} />
        )
        : (
          <Inspector plan={plan} storey={storey} sel={sel} project={project} unit={unit}
                     dot={sel?.kind === "device" ? dotRef.current.get(sel.id) : undefined}
                     poseDot={poseDot} patch={patch} remove={removeSel} />
        )}
    </div>
  );
}
