import { useCallback, useEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { ChevronLeft, Compass, Download, Eye, EyeOff, GripVertical, MapPin, Mic, Pause, Play, RotateCcw, Save, Trash2, Undo2, Upload, X } from "lucide-react";
import { toast } from "sonner";
import { ContextFields } from "../design/properties/ContextFields";
import { api, type Binding, type DevicePose, type MicrophonePose, type Project, type ReSpeaker, type WorldAnnotation, type WorldBackground,
  type WorldBoundary, type WorldColumn, type WorldConnector, type WorldEntourage, type WorldFloor, type WorldFurniture,
  type AutomationSimulationStep, type SpatialPreview, type WorldGuide, type WorldMeasurement, type WorldModel, type WorldOpening, type WorldPoint,
  type WorldSpace, type WorldTextAnnotation } from "../../api";
import { coveragePolygon, dragCoverage, dragMicrophoneUsbHeading, dragSpaceCorner, effectiveLightPose, floorView, furnitureArtKind,
  furnitureColor, furnitureName, lightColor, lightLevel, originAlignedToConnector, sensorActive,
  spatialDeviceKind, microphoneUsbPoint, MICROPHONE_RANGE_METERS, pointBetweenFloors, poseAppearsOnFloor, poseOnFloor,
  type CoverageHandle } from "../../lib/world";
import { OpenPlanFurniture } from "./OpenPlanFurniture";
import { useDialog } from "../../components/Dialogs";

type Tool = "select" | "space" | "wall" | "open" | "half_wall" | "door" | "window" | "archway" | "stairs" | "furniture" | "column";
type Selection = { kind: "space"; id: string } | { kind: "boundary"; id: string }
  | { kind: "opening"; boundary: string; id: string } | { kind: "binding"; id: number }
  | { kind: "connector"; id: string } | { kind: "furniture"; id: string }
  | { kind: "column"; id: string } | { kind: "guide"; id: string }
  | { kind: "measurement"; id: string } | { kind: "annotation"; id: string }
  | { kind: "text"; id: string } | { kind: "entourage"; id: string }
  | { kind: "microphone"; id: string }
  | { kind: "background" } | null;
type DeviceDrag = { id: number; handle: "move" | CoverageHandle };
type MicrophoneDrag = { id: string; handle: "move" | "usb" };
type SpaceDrag = { id: string; index: number };
type LayerCycle = { x: number; y: number; keys: string[]; index: number };
type WorldDisplayMode = "live" | "edit";

const GRID = 0.25;
const WORLD_BINDING_MIME = "application/x-juno-world-binding";
const WORLD_MICROPHONE_MIME = "application/x-juno-world-microphone";
const COMPASS_POINTS = [
  ["N", 0], ["NE", 45], ["E", 90], ["SE", 135],
  ["S", 180], ["SW", 225], ["W", 270], ["NW", 315],
] as const;
const normalizeBearing = (value: number) => ((value % 360) + 360) % 360;
const compassPoint = (bearing: number) => COMPASS_POINTS[
  Math.round(normalizeBearing(bearing) / 45) % COMPASS_POINTS.length
][0];
const uid = (kind: string) => `${kind}-${Math.random().toString(36).slice(2, 8)}`;
const snap = (n: number) => Math.round(n / GRID) * GRID;
const norm = (a: WorldPoint, b: WorldPoint) => ({ x: Math.min(a.x, b.x), y: Math.min(a.y, b.y),
  w: Math.abs(a.x - b.x), h: Math.abs(a.y - b.y) });
const defaultFloor = (n: number): WorldFloor => ({
  id: uid("floor"), name: n === 1 ? "Ground floor" : `Floor ${n}`, elevation: (n - 1) * 2.8,
  origin: { x: 0, y: 0 }, heading_deg: 0,
  width: 12, depth: 9, ceiling_height: 2.6, spaces: [], boundaries: [], connectors: [], furniture: [],
  columns: [], guides: [], measurements: [], annotations: [], text_annotations: [], entourage: [], groups: [],
});

/** The floor-plan authoring surface. It is intentionally a direct wall/space editor, rather
 * than a tiny CAD clone: an installer can sketch a floor and accurately place the things that
 * decide whether an automation reaches a person. */
export function WorldModelPage({ project, refresh, simulation, onCloseSimulation }: {
  project: Project; refresh: () => Promise<void>; simulation?: SpatialPreview | null;
  onCloseSimulation?: () => void;
}) {
  const dialog = useDialog();
  const [world, setWorld] = useState<WorldModel | null>(null);
  const [floorId, setFloorId] = useState<string | null>(null);
  const [tool, setTool] = useState<Tool>("select");
  const [selection, setSelection] = useState<Selection>(null);
  const [moving, setMoving] = useState<Exclude<Selection, null> | null>(null);
  const [placing, setPlacing] = useState<number | null>(null);
  const [placingMicrophone, setPlacingMicrophone] = useState<string | null>(null);
  const [deviceDrag, setDeviceDrag] = useState<DeviceDrag | null>(null);
  const [microphoneDrag, setMicrophoneDrag] = useState<MicrophoneDrag | null>(null);
  const [respeakers, setRespeakers] = useState<ReSpeaker[]>([]);
  const [microphoneDiscoveryError, setMicrophoneDiscoveryError] = useState<string | null>(null);
  const [deviceDropActive, setDeviceDropActive] = useState(false);
  const [editingSpace, setEditingSpace] = useState<string | null>(null);
  const [spaceDrag, setSpaceDrag] = useState<SpaceDrag | null>(null);
  const [start, setStart] = useState<WorldPoint | null>(null);
  const [preview, setPreview] = useState<WorldPoint | null>(null);
  const [showFurniture, setShowFurniture] = useState(true);
  const [displayMode, setDisplayModeState] = useState<WorldDisplayMode>(() =>
    window.localStorage.getItem("juno.world.display") === "edit" ? "edit" : "live");
  const [simulationStep, setSimulationStep] = useState(0);
  const [simulationPlaying, setSimulationPlaying] = useState(false);
  const [powerBusy, setPowerBusy] = useState<"on" | "off" | null>(null);
  const [undoCount, setUndoCount] = useState(0);
  const file = useRef<HTMLInputElement>(null);
  const worldRef = useRef<WorldModel | null>(null);
  const undoRef = useRef<WorldModel[]>([]);
  const layerCycleRef = useRef<LayerCycle | null>(null);
  const layeredClickRef = useRef(false);
  const didDragRef = useRef(false);

  const simulationSteps = simulation?.simulation?.steps ?? [];
  const activeSimulationStep = simulationSteps[simulationStep];
  const simulatedLevels = useMemo(() => {
    const levels = new Map<number, number>();
    simulationSteps.slice(0, simulationStep + 1).forEach((step) => {
      if (step.phase !== "action" || step.status === "blocked") return;
      const effects = step.effects?.length ? step.effects : [step];
      effects.forEach((effect) => {
        if (effect.binding != null && typeof effect.level_after === "number") {
          levels.set(effect.binding, effect.level_after);
        }
      });
    });
    return levels;
  }, [simulationStep, simulationSteps]);
  const activeSimulationBindings = new Set(activeSimulationStep?.effects?.map((effect) => effect.binding)
    ?? (activeSimulationStep?.binding != null ? [activeSimulationStep.binding] : []));

  const setDisplayMode = (mode: WorldDisplayMode) => {
    setDisplayModeState(mode); window.localStorage.setItem("juno.world.display", mode);
    setTool("select"); setMoving(null); setPlacing(null); setPlacingMicrophone(null);
    setDeviceDrag(null); setMicrophoneDrag(null); setEditingSpace(null);
    setSpaceDrag(null); setStart(null); setPreview(null);
  };

  useEffect(() => {
    if (!simulation?.simulation) return;
    setDisplayModeState("live"); window.localStorage.setItem("juno.world.display", "live");
    setSimulationStep(0); setSimulationPlaying(simulation.simulation.steps.length > 1);
    setSelection(null); setTool("select");
    const firstFloor = simulation.simulation.steps.find((step) => step.floor)?.floor
      ?? simulation.simulation.affected_floors[0];
    if (firstFloor) setFloorId(firstFloor);
  }, [simulation]);

  useEffect(() => {
    if (!simulationPlaying || simulationSteps.length < 2) return;
    const timer = window.setTimeout(() => setSimulationStep((current) => {
      if (current >= simulationSteps.length - 1) { setSimulationPlaying(false); return current; }
      return current + 1;
    }), 1300);
    return () => window.clearTimeout(timer);
  }, [simulationPlaying, simulationStep, simulationSteps.length]);

  useEffect(() => {
    if (activeSimulationStep?.floor && world?.floors.some((candidate) => candidate.id === activeSimulationStep.floor)) {
      setFloorId(activeSimulationStep.floor);
    }
  }, [activeSimulationStep?.floor, world?.floors]);

  const remember = useCallback((current: WorldModel) => {
    undoRef.current = [...undoRef.current.slice(-99), current];
    setUndoCount(undoRef.current.length);
  }, []);
  const replaceWorld = useCallback((next: WorldModel, keepCurrent = false) => {
    if (keepCurrent && worldRef.current) remember(worldRef.current);
    worldRef.current = next;
    setWorld(next);
  }, [remember]);
  const update = useCallback((change: (current: WorldModel) => WorldModel, keepHistory = true) => {
    const current = worldRef.current;
    if (!current) return;
    const next = change(current);
    if (next === current) return;
    if (keepHistory) remember(current);
    worldRef.current = next;
    setWorld(next);
  }, [remember]);

  useEffect(() => {
    let active = true;
    api.world().then((next) => {
      if (!active) return;
      undoRef.current = []; setUndoCount(0);
      const compatible = { ...next, microphones: next.microphones ?? {} };
      replaceWorld(compatible); setFloorId(compatible.floors[0]?.id ?? null);
    }).catch((error) => toast.error(String(error)));
    return () => { active = false; };
  }, [replaceWorld]);

  useEffect(() => {
    let active = true;
    api.voiceHealth().then((health) => {
      if (!active) return;
      setRespeakers(health.respeakers);
      setMicrophoneDiscoveryError(null);
    }).catch((error) => {
      if (!active) return;
      setRespeakers([]);
      setMicrophoneDiscoveryError(String(error));
    });
    return () => { active = false; };
  }, []);

  useEffect(() => {
    if (editingSpace && (selection?.kind !== "space" || selection.id !== editingSpace)) {
      setEditingSpace(null);
      setSpaceDrag(null);
    }
  }, [editingSpace, selection]);

  const floor = world?.floors.find((f) => f.id === floorId) ?? null;
  const planView = floor ? floorView(floor) : null;
  // A group is a command target, not another fixture. Its physical location and light reach are
  // the union of its member lights, so offering the group here would draw the same hardware twice.
  const allBindings = useMemo(() => project.devices
    .filter((device) => !device.is_group)
    .flatMap((device) => device.bindings), [project]);
  const bindings = useMemo(() => allBindings.filter((binding) => isSpatial(binding)), [allBindings]);
  const contactBindings = useMemo(() => allBindings.filter((binding) => isContact(binding)), [allBindings]);
  const changeFloor = (change: (current: WorldFloor) => WorldFloor, keepHistory = true) => update((current) => ({
    ...current, floors: current.floors.map((f) => f.id === floorId ? change(f) : f),
  }), keepHistory);
  const askName = async (label: string, current: string, apply: (name: string) => void) => {
    const name = await dialog.ask({ title: label, initial: current, confirmLabel: "Rename" });
    if (name) apply(name);
  };
  const renameSpace = (id: string, current: string) => askName("Room name", current, (name) =>
    changeFloor((candidate) => ({ ...candidate, spaces: candidate.spaces.map((item) => item.id === id ? { ...item, name } : item) })));
  const renameFurniture = (id: string, current: string) => askName("Object name", current, (kind) =>
    changeFloor((candidate) => ({ ...candidate, furniture: candidate.furniture.map((item) => item.id === id ? { ...item, kind } : item) })));

  const undo = useCallback(() => {
    const previous = undoRef.current.pop();
    if (!previous) return;
    worldRef.current = previous;
    setWorld(previous);
    setUndoCount(undoRef.current.length);
    setFloorId((current) => previous.floors.some((candidate) => candidate.id === current)
      ? current : previous.floors[0]?.id ?? null);
    setSelection(null); setMoving(null); setPlacing(null); setPlacingMicrophone(null);
    setDeviceDrag(null); setMicrophoneDrag(null); setEditingSpace(null);
    setSpaceDrag(null); setStart(null); setPreview(null);
    toast.message("Undone");
  }, []);

  const deleteSelection = useCallback(() => {
    if (!selection) return;
    if (selection.kind === "binding") {
      update((current) => {
        const placements = { ...current.placements };
        delete placements[selection.id];
        return { ...current, placements };
      });
    } else if (selection.kind === "microphone") {
      update((current) => {
        const microphones = { ...current.microphones };
        delete microphones[selection.id];
        return { ...current, microphones };
      });
    } else {
      update((current) => ({ ...current, floors: current.floors.map((candidate) => {
        if (candidate.id !== floorId) return candidate;
        if (selection.kind === "space") return { ...candidate, spaces: candidate.spaces.filter((item) => item.id !== selection.id) };
        if (selection.kind === "boundary") return { ...candidate, boundaries: candidate.boundaries.filter((item) => item.id !== selection.id) };
        if (selection.kind === "opening") return { ...candidate, boundaries: candidate.boundaries.map((boundary) => boundary.id !== selection.boundary ? boundary
          : { ...boundary, openings: boundary.openings.filter((item) => item.id !== selection.id) }) };
        if (selection.kind === "connector") return { ...candidate, connectors: candidate.connectors.filter((item) => item.id !== selection.id) };
        if (selection.kind === "furniture") return { ...candidate, furniture: candidate.furniture.filter((item) => item.id !== selection.id) };
        if (selection.kind === "column") return { ...candidate, columns: candidate.columns.filter((item) => item.id !== selection.id) };
        if (selection.kind === "guide") return { ...candidate, guides: candidate.guides.filter((item) => item.id !== selection.id) };
        if (selection.kind === "measurement") return { ...candidate, measurements: candidate.measurements.filter((item) => item.id !== selection.id) };
        if (selection.kind === "annotation") return { ...candidate, annotations: candidate.annotations.filter((item) => item.id !== selection.id) };
        if (selection.kind === "text") return { ...candidate, text_annotations: candidate.text_annotations.filter((item) => item.id !== selection.id) };
        if (selection.kind === "entourage") return { ...candidate, entourage: candidate.entourage.filter((item) => item.id !== selection.id) };
        return { ...candidate, background: undefined };
      }) }));
    }
    setSelection(null); setMoving(null); setPlacing(null); setPlacingMicrophone(null);
    setDeviceDrag(null); setMicrophoneDrag(null); setEditingSpace(null); setSpaceDrag(null);
    setStart(null); setPreview(null);
    toast.message("Removed from this draft");
  }, [floorId, selection, update]);

  const nudgeSelection = useCallback((target: Exclude<Selection, null>, dx: number, dy: number) => {
    update((current) => {
      if (target.kind === "binding") {
        const pose = current.placements[target.id];
        const primary = pose && current.floors.find((candidate) => candidate.id === pose.floor_id);
        const viewed = current.floors.find((candidate) => candidate.id === floorId);
        const local = pose && viewed && poseOnFloor(pose, current.floors, viewed.id);
        if (!pose || !primary || !viewed || !local) return current;
        const [at] = shiftedWithin([{ x: local.x, y: local.y }], dx, dy, viewed.width, viewed.depth);
        const primaryAt = pointBetweenFloors(at, viewed, primary);
        return { ...current, placements: { ...current.placements, [target.id]: { ...pose, ...primaryAt } } };
      }
      if (target.kind === "microphone") {
        const pose = current.microphones[target.id];
        const viewed = current.floors.find((candidate) => candidate.id === floorId);
        if (!pose || !viewed || pose.floor_id !== viewed.id) return current;
        const [at] = shiftedWithin([{ x: pose.x, y: pose.y }], dx, dy, viewed.width, viewed.depth);
        return { ...current, microphones: {
          ...current.microphones, [target.id]: { ...pose, ...at },
        } };
      }
      return { ...current, floors: current.floors.map((candidate) => {
        if (candidate.id !== floorId) return candidate;
        if (target.kind === "space") return { ...candidate, spaces: candidate.spaces.map((item) => item.id !== target.id
          ? item : { ...item, points: shiftedWithin(item.points, dx, dy, candidate.width, candidate.depth) }) };
        if (target.kind === "boundary") return { ...candidate, boundaries: candidate.boundaries.map((item) => {
          if (item.id !== target.id) return item;
          const moved = shiftedWithin([item.start, item.end, ...(item.curve ? [item.curve] : [])], dx, dy, candidate.width, candidate.depth);
          return { ...item, start: moved[0], end: moved[1], curve: item.curve ? moved[2] : undefined };
        }) };
        if (target.kind === "opening") return { ...candidate, boundaries: candidate.boundaries.map((boundary) => {
          if (boundary.id !== target.boundary) return boundary;
          const span = length(boundary); if (!span) return boundary;
          const along = dx * (boundary.end.x - boundary.start.x) / span + dy * (boundary.end.y - boundary.start.y) / span;
          return { ...boundary, openings: boundary.openings.map((item) => item.id !== target.id ? item
            : { ...item, at: Math.max(0, Math.min(span - item.width, item.at + along)) }) };
        }) };
        if (target.kind === "connector") return { ...candidate, connectors: candidate.connectors.map((item) => item.id !== target.id ? item
          : { ...item, rect: { ...item.rect, x: clamp(item.rect.x + dx, 0, candidate.width - item.rect.w), y: clamp(item.rect.y + dy, 0, candidate.depth - item.rect.h) } }) };
        if (target.kind === "furniture") return { ...candidate, furniture: candidate.furniture.map((item) => item.id !== target.id ? item
          : { ...item, x: clamp(item.x + dx, item.width / 2, candidate.width - item.width / 2), y: clamp(item.y + dy, item.depth / 2, candidate.depth - item.depth / 2) }) };
        if (target.kind === "column") return { ...candidate, columns: candidate.columns.map((item) => item.id !== target.id ? item
          : { ...item, x: clamp(item.x + dx, item.diameter / 2, candidate.width - item.diameter / 2), y: clamp(item.y + dy, item.diameter / 2, candidate.depth - item.diameter / 2) }) };
        if (target.kind === "guide") return { ...candidate, guides: candidate.guides.map((item) => item.id !== target.id ? item : { ...item,
          position: item.orientation === "horizontal" ? clamp(item.position + dy, 0, candidate.depth) : clamp(item.position + dx, 0, candidate.width) }) };
        if (target.kind === "measurement" || target.kind === "annotation") {
          const source = target.kind === "measurement" ? candidate.measurements : candidate.annotations;
          const changed = source.map((item) => {
            if (item.id !== target.id) return item;
            const moved = shiftedWithin([item.start, item.end], dx, dy, candidate.width, candidate.depth);
            return { ...item, start: moved[0], end: moved[1] };
          });
          return target.kind === "measurement" ? { ...candidate, measurements: changed as WorldMeasurement[] }
            : { ...candidate, annotations: changed as WorldAnnotation[] };
        }
        if (target.kind === "text") return { ...candidate, text_annotations: candidate.text_annotations.map((item) => item.id !== target.id ? item
          : { ...item, x: clamp(item.x + dx, 0, candidate.width), y: clamp(item.y + dy, 0, candidate.depth) }) };
        if (target.kind === "entourage") return { ...candidate, entourage: candidate.entourage.map((item) => item.id !== target.id ? item
          : { ...item, x: clamp(item.x + dx, 0, candidate.width), y: clamp(item.y + dy, 0, candidate.depth) }) };
        return { ...candidate, background: candidate.background ? { ...candidate.background,
          position: { x: clamp(candidate.background.position.x + dx, 0, candidate.width), y: clamp(candidate.background.position.y + dy, 0, candidate.depth) } } : undefined };
      }) };
    });
    layerCycleRef.current = null;
  }, [floorId, update]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if ((event.key !== "Backspace" && event.key !== "Delete") || !selection) return;
      const target = event.target as HTMLElement | null;
      if (target?.closest("input, textarea, select, [contenteditable='true']")) return;
      event.preventDefault();
      deleteSelection();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [deleteSelection, selection]);

  useEffect(() => {
    const onUndo = (event: KeyboardEvent) => {
      if (!(event.metaKey || event.ctrlKey) || event.shiftKey || event.key.toLowerCase() !== "z") return;
      const target = event.target as HTMLElement | null;
      if (target?.closest("input, textarea, select, [contenteditable='true']")) return;
      event.preventDefault(); undo();
    };
    window.addEventListener("keydown", onUndo);
    return () => window.removeEventListener("keydown", onUndo);
  }, [undo]);

  useEffect(() => {
    const onEscape = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      setSelection(null); setMoving(null); setPlacing(null); setPlacingMicrophone(null);
      setDeviceDrag(null); setMicrophoneDrag(null);
      setEditingSpace(null); setSpaceDrag(null); setStart(null); setPreview(null);
      setDeviceDropActive(false); setTool("select");
      layerCycleRef.current = null; layeredClickRef.current = false;
    };
    window.addEventListener("keydown", onEscape);
    return () => window.removeEventListener("keydown", onEscape);
  }, []);

  useEffect(() => {
    const onArrow = (event: KeyboardEvent) => {
      if (!selection || !event.key.startsWith("Arrow") || event.metaKey || event.ctrlKey || event.altKey) return;
      const target = event.target as HTMLElement | null;
      if (target?.closest("input, textarea, select, [contenteditable='true']")) return;
      event.preventDefault();
      const step = event.shiftKey ? .05 : GRID;
      const [viewX, viewY] = event.key === "ArrowLeft" ? [-step, 0]
        : event.key === "ArrowRight" ? [step, 0]
        : event.key === "ArrowUp" ? [0, -step] : [0, step];
      const radians = (floor?.heading_deg ?? 0) * Math.PI / 180;
      const cosine = Math.cos(radians); const sine = Math.sin(radians);
      const dx = Math.round((viewX * cosine + viewY * sine) * 1000) / 1000;
      const dy = Math.round((-viewX * sine + viewY * cosine) * 1000) / 1000;
      nudgeSelection(selection, dx, dy);
    };
    window.addEventListener("keydown", onArrow);
    return () => window.removeEventListener("keydown", onArrow);
  }, [floor?.heading_deg, nudgeSelection, selection]);

  async function save() {
    if (!world) return;
    const r = await api.saveWorld(world);
    if (r.error) { toast.error(r.problems?.join(" · ") || r.error); return; }
    if (r.unplaced?.length) toast.message(`${r.unplaced.length} removed device placement${r.unplaced.length === 1 ? "" : "s"}.`);
    if (r.unattached?.length) toast.message(`${r.unattached.length} invalid door contact attachment${r.unattached.length === 1 ? " was" : "s were"} removed.`);
    toast.success("World model saved");
  }

  async function saveDeviceContext(device: number, patch: Record<string, unknown>) {
    const result = await api.updateDeviceContext(device, patch);
    if (result.error) { toast.error(result.error); return; }
    await refresh();
  }

  async function saveRoomContext(room: number, patch: Record<string, unknown>) {
    const result = await api.updateRoom(room, patch);
    if (result.error) { toast.error(result.error); return; }
    await refresh();
  }

  function addFloor() {
    update((current) => {
      const added = defaultFloor(current.floors.length + 1);
      setFloorId(added.id); setSelection(null);
      return { ...current, floors: [...current.floors, added] };
    });
  }

  function point(event: React.PointerEvent<SVGSVGElement> | React.DragEvent<SVGSVGElement>, snapToGrid = true): WorldPoint {
    const width = floor?.width ?? 1; const depth = floor?.depth ?? 1;
    const screen = event.currentTarget.getScreenCTM();
    let viewed: WorldPoint;
    if (screen && typeof DOMPoint !== "undefined") {
      const transformed = new DOMPoint(event.clientX, event.clientY).matrixTransform(screen.inverse());
      viewed = { x: transformed.x, y: transformed.y };
    } else {
      const r = event.currentTarget.getBoundingClientRect();
      viewed = {
        x: ((event.clientX - r.left) / r.width) * (planView?.width ?? width),
        y: ((event.clientY - r.top) / r.height) * (planView?.depth ?? depth),
      };
    }
    const local = planView?.toLocal(viewed) ?? viewed;
    const x = snapToGrid ? snap(local.x) : local.x;
    const y = snapToGrid ? snap(local.y) : local.y;
    return { x: Math.max(0, Math.min(width, x)), y: Math.max(0, Math.min(depth, y)) };
  }

  function begin(event: React.PointerEvent<SVGSVGElement>) {
    if (!floor) return;
    if (displayMode === "live") {
      if (event.button === 0) setSelection(null);
      return;
    }
    if (event.button === 0 && tool === "select" && moving === null && placing === null && placingMicrophone === null) {
      setSelection(null); setEditingSpace(null); setSpaceDrag(null); setDeviceDrag(null); setMicrophoneDrag(null);
      setStart(null); setPreview(null);
      return;
    }
    const at = point(event);
    if (moving) { moveObject(moving, at); return; }
    if (placing !== null) {
      const id = placing;
      place(id, at);
      setDeviceDrag({ id, handle: "range" });
      event.currentTarget.setPointerCapture(event.pointerId);
      return;
    }
    if (placingMicrophone !== null) {
      const id = placingMicrophone;
      placeMicrophone(id, at);
      setMicrophoneDrag({ id, handle: "usb" });
      event.currentTarget.setPointerCapture(event.pointerId);
      return;
    }
    if (["space", "wall", "open", "half_wall", "stairs", "furniture", "column"].includes(tool)) {
      setStart(at); setPreview(at);
    }
  }

  function finish(event: React.PointerEvent<SVGSVGElement>) {
    if (spaceDrag) {
      setSpaceDrag(null);
      if (event.currentTarget.hasPointerCapture(event.pointerId)) event.currentTarget.releasePointerCapture(event.pointerId);
      return;
    }
    if (deviceDrag) {
      setDeviceDrag(null);
      if (event.currentTarget.hasPointerCapture(event.pointerId)) event.currentTarget.releasePointerCapture(event.pointerId);
      return;
    }
    if (microphoneDrag) {
      setMicrophoneDrag(null);
      if (event.currentTarget.hasPointerCapture(event.pointerId)) event.currentTarget.releasePointerCapture(event.pointerId);
      return;
    }
    if (!floor || !start) {
      if (floor && ["door", "window", "archway"].includes(tool)) addOpening(point(event));
      return;
    }
    const end = point(event); const box = norm(start, end);
    if (tool === "space" && box.w >= 1 && box.h >= 1) {
      const space: WorldSpace = { id: uid("space"), name: "New room", points: [
        { x: box.x, y: box.y }, { x: box.x + box.w, y: box.y },
        { x: box.x + box.w, y: box.y + box.h }, { x: box.x, y: box.y + box.h },
      ], color: "", floor_texture: "", category: "" };
      changeFloor((f) => ({ ...f, spaces: [...f.spaces, space] })); setSelection({ kind: "space", id: space.id });
      // Named after it exists rather than before it does. The dialog is asynchronous now, and
      // holding the shape behind it meant a drag that ended in a cancelled prompt drew nothing
      // at all — the rectangle you had just let go of simply vanished.
      renameSpace(space.id, space.name);
    } else if (["wall", "open", "half_wall"].includes(tool)) {
      const horizontal = Math.abs(end.x - start.x) >= Math.abs(end.y - start.y);
      const wall: WorldBoundary = { id: uid("boundary"), start,
        end: horizontal ? { x: end.x, y: start.y } : { x: start.x, y: end.y },
        kind: tool === "wall" ? "wall" : tool === "open" ? "open" : "half_wall",
        height: tool === "half_wall" ? 1.1 : 0, thickness: .15, color: "", texture: "",
        interior_color: "", interior_texture: "", exterior_color: "", exterior_texture: "", openings: [] };
      if (length(wall) >= 0.25) {
        changeFloor((f) => ({ ...f, boundaries: [...f.boundaries, wall] }));
        setSelection({ kind: "boundary", id: wall.id });
      }
    } else if (tool === "stairs" && box.w >= 0.5 && box.h >= 0.5) {
      const target = world?.floors.find((f) => f.id !== floor.id)?.id;
      const connector = { id: uid("stairs"), kind: "stairs" as const, rect: box,
        heading_deg: 0, riser_count: 14, direction: "up", style: "straight",
        ...(target ? { to_floor: target } : {}) };
      changeFloor((f) => ({ ...f, connectors: [...f.connectors, connector] }));
      setSelection({ kind: "connector", id: connector.id });
    } else if (tool === "furniture" && box.w >= 0.25 && box.h >= 0.25) {
      const item: WorldFurniture = { id: uid("furniture"), kind: "Furniture", x: box.x + box.w / 2,
        y: box.y + box.h / 2, width: box.w, depth: box.h, height: 0.8, heading_deg: 0,
        color: "", material: "", locked: false };
      changeFloor((f) => ({ ...f, furniture: [...f.furniture, item] }));
      setSelection({ kind: "furniture", id: item.id });
    } else if (tool === "column" && box.w >= 0.1 && box.h >= 0.1) {
      const item: WorldColumn = { id: uid("column"), x: box.x + box.w / 2, y: box.y + box.h / 2,
        shape: "round", diameter: Math.max(box.w, box.h), height: floor.ceiling_height, heading_deg: 0, color: "" };
      changeFloor((f) => ({ ...f, columns: [...f.columns, item] }));
      setSelection({ kind: "column", id: item.id });
    }
    setStart(null); setPreview(null);
  }

  function addOpening(at: WorldPoint) {
    if (!floor) return;
    const boundary = nearestBoundary(floor, at);
    if (!boundary || boundary.kind === "open") {
      toast.message("Select a full or half wall before adding an opening."); return;
    }
    const kind = tool as "door" | "window" | "archway";
    const width = kind === "door" ? 0.9 : kind === "window" ? 1.2 : 2.4;
    const segment = length(boundary);
    const along = distanceAlong(boundary, at);
    const opening: WorldOpening = { id: uid(kind), kind, width: Math.min(width, segment),
      at: Math.max(0, Math.min(segment - Math.min(width, segment), along - width / 2)), style: "",
      height: kind === "door" ? 2.1 : 1.2, sill_height: kind === "window" ? .9 : 0,
      swing: "left", flip_side: false };
    changeFloor((f) => ({ ...f, boundaries: f.boundaries.map((b) => b.id === boundary.id
      ? { ...b, openings: [...b.openings, opening] } : b) }));
    setSelection({ kind: "boundary", id: boundary.id });
  }

  function place(binding: number, at: WorldPoint) {
    if (!floor) return;
    const b = bindings.find((candidate) => candidate.id === binding);
    const sensor = !!b && isSensor(b);
    update((current) => {
      const previous = current.placements[binding];
      const primary = previous && current.floors.find((candidate) => candidate.id === previous.floor_id);
      const alreadyHere = previous && poseAppearsOnFloor(previous, floor.id);
      const primaryAt = previous && primary && alreadyHere ? pointBetweenFloors(at, floor, primary) : at;
      const pose: DevicePose = previous ? { ...previous,
        floor_id: alreadyHere ? previous.floor_id : floor.id,
        additional_floor_ids: alreadyHere ? previous.additional_floor_ids
          : (previous.additional_floor_ids ?? []).filter((id) => id !== floor.id),
        x: primaryAt.x, y: primaryAt.y } : {
        floor_id: floor.id, x: at.x, y: at.y,
        mount: sensor ? "wall" : "ceiling",
        height: sensor ? Math.min(2.2, floor.ceiling_height) : floor.ceiling_height, heading_deg: 0,
        coverage: { kind: sensor ? "cone" : "omni", range: sensor ? 5 : 4, beam_deg: sensor ? 110 : 100 },
      };
      return { ...current, placements: { ...current.placements, [binding]: pose } };
    });
    setPlacing(null); setSelection({ kind: "binding", id: binding });
  }

  function placeMicrophone(device: string, at: WorldPoint) {
    if (!floor) return;
    update((current) => {
      const previous = current.microphones[device];
      const pose: MicrophonePose = previous
        ? { ...previous, floor_id: floor.id, x: at.x, y: at.y }
        : { floor_id: floor.id, x: at.x, y: at.y, height: .8, usb_heading_deg: 0 };
      return { ...current, microphones: { ...current.microphones, [device]: pose } };
    });
    setPlacingMicrophone(null); setSelection({ kind: "microphone", id: device });
  }

  function dropDevice(event: React.DragEvent<SVGSVGElement>) {
    const raw = event.dataTransfer.getData(WORLD_BINDING_MIME);
    const microphone = event.dataTransfer.getData(WORLD_MICROPHONE_MIME);
    if (!raw && !microphone) return;
    event.preventDefault();
    setDeviceDropActive(false);
    setTool("select"); setMoving(null); setEditingSpace(null); setSpaceDrag(null); setStart(null); setPreview(null);
    if (microphone) {
      if (!respeakers.some((candidate) => candidate.device === microphone) && !world?.microphones[microphone]) return;
      placeMicrophone(microphone, point(event));
      return;
    }
    const binding = Number(raw);
    if (!Number.isInteger(binding) || !bindings.some((candidate) => candidate.id === binding)) return;
    place(binding, point(event));
  }

  /** Every imported object can be repositioned with the same direct-manipulation gesture:
   * select it, press Move, then click its new anchor on the drawing. */
  function moveObject(target: Exclude<Selection, null>, at: WorldPoint) {
    if (!floor) return;
    const shifted = (start: WorldPoint, end: WorldPoint, anchor: WorldPoint) => {
      const dx = at.x - anchor.x; const dy = at.y - anchor.y;
      return { start: { x: start.x + dx, y: start.y + dy }, end: { x: end.x + dx, y: end.y + dy } };
    };
    changeFloor((current) => {
      if (target.kind === "space") {
        const item = current.spaces.find((s) => s.id === target.id); const anchor = item && center(item.points);
        return !item || !anchor ? current : { ...current, spaces: current.spaces.map((s) => s.id !== target.id ? s
          : { ...s, points: s.points.map((p) => ({ x: p.x + at.x - anchor.x, y: p.y + at.y - anchor.y })) }) };
      }
      if (target.kind === "boundary") {
        const item = current.boundaries.find((b) => b.id === target.id); if (!item) return current;
        const anchor = { x: (item.start.x + item.end.x) / 2, y: (item.start.y + item.end.y) / 2 };
        const moved = shifted(item.start, item.end, anchor); const dx = at.x - anchor.x; const dy = at.y - anchor.y;
        return { ...current, boundaries: current.boundaries.map((b) => b.id !== target.id ? b
          : { ...b, ...moved, curve: b.curve ? { x: b.curve.x + dx, y: b.curve.y + dy } : undefined }) };
      }
      if (target.kind === "opening") {
        const boundary = current.boundaries.find((b) => b.id === target.boundary); if (!boundary) return current;
        const along = distanceAlong(boundary, at);
        return { ...current, boundaries: current.boundaries.map((b) => b.id !== target.boundary ? b
          : { ...b, openings: b.openings.map((opening) => opening.id !== target.id ? opening
            : { ...opening, at: Math.max(0, Math.min(length(b) - opening.width, along - opening.width / 2)) }) }) };
      }
      if (target.kind === "connector") return { ...current, connectors: current.connectors.map((item) => item.id !== target.id ? item
        : { ...item, rect: { ...item.rect, x: at.x - item.rect.w / 2, y: at.y - item.rect.h / 2 } }) };
      if (target.kind === "furniture") return { ...current, furniture: current.furniture.map((item) => item.id !== target.id ? item : { ...item, x: at.x, y: at.y }) };
      if (target.kind === "column") return { ...current, columns: current.columns.map((item) => item.id !== target.id ? item : { ...item, x: at.x, y: at.y }) };
      if (target.kind === "guide") return { ...current, guides: current.guides.map((item) => item.id !== target.id ? item
        : { ...item, position: item.orientation === "horizontal" ? at.y : at.x }) };
      if (target.kind === "measurement") {
        const item = current.measurements.find((m) => m.id === target.id); if (!item) return current;
        const moved = shifted(item.start, item.end, midpoint(item.start, item.end));
        return { ...current, measurements: current.measurements.map((m) => m.id === target.id ? { ...m, ...moved } : m) };
      }
      if (target.kind === "annotation") {
        const item = current.annotations.find((a) => a.id === target.id); if (!item) return current;
        const moved = shifted(item.start, item.end, midpoint(item.start, item.end));
        return { ...current, annotations: current.annotations.map((a) => a.id === target.id ? { ...a, ...moved } : a) };
      }
      if (target.kind === "text") return { ...current, text_annotations: current.text_annotations.map((item) => item.id !== target.id ? item : { ...item, x: at.x, y: at.y }) };
      if (target.kind === "entourage") return { ...current, entourage: current.entourage.map((item) => item.id !== target.id ? item : { ...item, x: at.x, y: at.y }) };
      if (target.kind === "background" && current.background) return { ...current, background: { ...current.background, position: at } };
      return current;
    });
    setMoving(null);
  }

  function changePose(id: number, patch: Partial<DevicePose>) {
    update((current) => ({ ...current, placements: {
      ...current.placements, [id]: { ...current.placements[id], ...patch },
    } }));
  }

  function changeMicrophonePose(id: string, patch: Partial<MicrophonePose>) {
    update((current) => ({ ...current, microphones: {
      ...current.microphones, [id]: { ...current.microphones[id], ...patch },
    } }));
  }

  /** A stair link is reciprocal. Keeping both ends together is what makes navigation and AI
   * layout reasoning deterministic when either floor is opened first. */
  function linkConnector(id: string, targetFloor?: string, targetConnector?: string) {
    if (!floor) return;
    const sourceFloor = floor.id;
    update((current) => {
      let floors = current.floors.map((candidate) => ({
        ...candidate,
        connectors: candidate.connectors.map((connector) =>
          connector.to_floor === sourceFloor && connector.to_connector === id
            ? { ...connector, to_floor: undefined, to_connector: undefined }
            : connector),
      }));
      floors = floors.map((candidate) => candidate.id !== sourceFloor ? candidate : {
        ...candidate,
        connectors: candidate.connectors.map((connector) => connector.id !== id ? connector : {
          ...connector, to_floor: targetFloor, to_connector: targetConnector,
        }),
      });
      if (targetFloor && targetConnector) {
        floors = floors.map((candidate) => candidate.id !== targetFloor ? candidate : {
          ...candidate,
          connectors: candidate.connectors.map((connector) => connector.id !== targetConnector ? connector : {
            ...connector, to_floor: sourceFloor, to_connector: id,
          }),
        });
      }
      return { ...current, floors };
    });
  }

  function alignLinkedConnector(id: string) {
    if (!floor) return;
    update((current) => {
      const sourceFloor = current.floors.find((candidate) => candidate.id === floor.id);
      const source = sourceFloor?.connectors.find((candidate) => candidate.id === id);
      const targetFloor = source?.to_floor
        ? current.floors.find((candidate) => candidate.id === source.to_floor) : undefined;
      const target = source?.to_connector
        ? targetFloor?.connectors.find((candidate) => candidate.id === source.to_connector) : undefined;
      if (!sourceFloor || !source || !targetFloor || !target) return current;
      const sourceIsLower = sourceFloor.elevation <= targetFloor.elevation;
      const fixedFloor = sourceIsLower ? sourceFloor : targetFloor;
      const fixedConnector = sourceIsLower ? source : target;
      const movingFloor = sourceIsLower ? targetFloor : sourceFloor;
      const movingConnector = sourceIsLower ? target : source;
      const origin = originAlignedToConnector(fixedFloor, fixedConnector, movingFloor, movingConnector);
      return { ...current, floors: current.floors.map((candidate) => candidate.id === movingFloor.id
        ? { ...candidate, origin } : candidate) };
    });
    toast.success("Connected stair centers aligned");
  }

  function goToLinkedConnector(connector: WorldConnector) {
    if (!connector.to_floor || !connector.to_connector) return;
    setFloorId(connector.to_floor);
    setSelection({ kind: "connector", id: connector.to_connector });
    setMoving(null); setPlacing(null); setPlacingMicrophone(null); setDeviceDrag(null); setMicrophoneDrag(null);
    setEditingSpace(null); setSpaceDrag(null);
  }

  function beginDeviceDrag(event: React.PointerEvent<SVGElement>, id: number, handle: DeviceDrag["handle"]) {
    event.stopPropagation();
    event.currentTarget.ownerSVGElement?.setPointerCapture(event.pointerId);
    setSelection({ kind: "binding", id });
    didDragRef.current = false;
    setDeviceDrag({ id, handle });
    setMoving(null); setPlacing(null); setPlacingMicrophone(null); setMicrophoneDrag(null);
    setEditingSpace(null); setSpaceDrag(null);
    if (worldRef.current) remember(worldRef.current);
  }

  function continueDeviceDrag(at: WorldPoint) {
    if (!deviceDrag) return;
    didDragRef.current = true;
    update((current) => {
      const pose = current.placements[deviceDrag.id];
      const primary = pose && current.floors.find((candidate) => candidate.id === pose.floor_id);
      const viewed = current.floors.find((candidate) => candidate.id === floorId);
      const local = pose && viewed && poseOnFloor(pose, current.floors, viewed.id);
      if (!pose || !primary || !viewed || !local) return current;
      const next = deviceDrag.handle === "move"
        ? { ...pose, ...pointBetweenFloors(at, viewed, primary) }
        : (() => { const changed = dragCoverage(local, at, deviceDrag.handle); return { ...pose,
            coverage: changed.coverage,
            heading_deg: changed.heading_deg + viewed.heading_deg - primary.heading_deg }; })();
      return { ...current, placements: { ...current.placements, [deviceDrag.id]: next } };
    }, false);
  }

  function beginMicrophoneDrag(event: React.PointerEvent<SVGElement>, id: string, handle: MicrophoneDrag["handle"]) {
    event.stopPropagation();
    event.currentTarget.ownerSVGElement?.setPointerCapture(event.pointerId);
    setSelection({ kind: "microphone", id });
    didDragRef.current = false;
    setMicrophoneDrag({ id, handle });
    setMoving(null); setPlacing(null); setPlacingMicrophone(null); setDeviceDrag(null);
    setEditingSpace(null); setSpaceDrag(null);
    if (worldRef.current) remember(worldRef.current);
  }

  function continueMicrophoneDrag(at: WorldPoint) {
    if (!microphoneDrag) return;
    didDragRef.current = true;
    update((current) => {
      const pose = current.microphones[microphoneDrag.id];
      const viewed = current.floors.find((candidate) => candidate.id === floorId);
      if (!pose || !viewed || pose.floor_id !== viewed.id) return current;
      const next = microphoneDrag.handle === "move" ? { ...pose, x: snap(at.x), y: snap(at.y) }
        : dragMicrophoneUsbHeading(pose, at);
      return { ...current, microphones: { ...current.microphones, [microphoneDrag.id]: next } };
    }, false);
  }

  function beginSpaceCornerDrag(event: React.PointerEvent<SVGCircleElement>, id: string, index: number) {
    event.stopPropagation();
    event.currentTarget.ownerSVGElement?.setPointerCapture(event.pointerId);
    setSelection({ kind: "space", id });
    didDragRef.current = false;
    setSpaceDrag({ id, index });
    setMoving(null); setPlacing(null); setPlacingMicrophone(null); setDeviceDrag(null); setMicrophoneDrag(null);
    setStart(null); setPreview(null);
    if (worldRef.current) remember(worldRef.current);
  }

  function continueSpaceCornerDrag(at: WorldPoint) {
    if (!spaceDrag) return;
    didDragRef.current = true;
    changeFloor((current) => ({ ...current, spaces: current.spaces.map((space) => space.id !== spaceDrag.id
      ? space : { ...space, points: dragSpaceCorner(space.points, spaceDrag.index, at, GRID) }) }), false);
  }

  function cycleSelectionAt(event: React.MouseEvent<SVGSVGElement>) {
    if (didDragRef.current) { didDragRef.current = false; return; }
    if (tool !== "select" || moving || placing !== null || placingMicrophone !== null
      || editingSpace || spaceDrag || deviceDrag || microphoneDrag || start) return;
    const seen = new Set<string>();
    const candidates: { key: string; selection: Exclude<Selection, null> }[] = [];
    for (const element of document.elementsFromPoint(event.clientX, event.clientY)) {
      const marked = element.closest<SVGElement>("[data-world-selection]");
      if (!marked || !event.currentTarget.contains(marked)) continue;
      const key = marked.dataset.worldSelection;
      if (!key || seen.has(key)) continue;
      const parsed = parseSelectionToken(key);
      if (!parsed) continue;
      seen.add(key); candidates.push({ key, selection: parsed });
    }
    layeredClickRef.current = candidates.length > 1;
    if (!candidates.length) { layerCycleRef.current = null; return; }
    const keys = candidates.map((candidate) => candidate.key);
    const previous = layerCycleRef.current;
    const sameSpot = !!previous && Math.hypot(event.clientX - previous.x, event.clientY - previous.y) <= 5;
    const sameLayers = !!previous && previous.keys.length === keys.length
      && previous.keys.every((key, index) => key === keys[index]);
    const index = sameSpot && sameLayers ? (previous.index + 1) % candidates.length : 0;
    layerCycleRef.current = { x: event.clientX, y: event.clientY, keys, index };
    setSelection(candidates[index].selection);
    setMoving(null); setPlacing(null); setPlacingMicrophone(null); setDeviceDrag(null); setMicrophoneDrag(null);
    setEditingSpace(null); setSpaceDrag(null);
  }

  async function importFile(input: HTMLInputElement) {
    const selected = input.files?.[0]; input.value = "";
    if (!selected) return;
    try {
      const parsed = JSON.parse(await selected.text());
      const r = await api.importWorld(parsed);
      if (r.error) { toast.error(r.problems?.join(" · ") || r.error); return; }
      const fresh = await api.world(); const compatible = { ...fresh, microphones: fresh.microphones ?? {} };
      replaceWorld(compatible, true); setFloorId(compatible.floors[0]?.id ?? null);
      toast.success(r.report?.join(" ") || "World model imported");
    } catch (error) { toast.error(`${selected.name}: ${String(error)}`); }
  }

  function exportWorld() {
    if (!world) return;
    const blob = new Blob([JSON.stringify(world, null, 2)], { type: "application/json" });
    const a = document.createElement("a"); a.href = URL.createObjectURL(blob); a.download = "juno-world-model.json";
    a.click(); URL.revokeObjectURL(a.href);
  }

  async function clearFloor() {
    if (!floor) return;
    if (!await dialog.confirm({
      title: `Clear ${floor.name}?`,
      description: "Walls, spaces, stairs and placed devices all go.",
      confirmLabel: "Clear", danger: true,
    })) return;
    update((current) => {
      const placements = Object.fromEntries(Object.entries(current.placements).flatMap(([id, pose]) => {
        const additional = (pose.additional_floor_ids ?? []).filter((candidate) => candidate !== floor.id);
        if (pose.floor_id !== floor.id) return [[id, { ...pose, additional_floor_ids: additional }]];
        const [promoted, ...rest] = additional;
        if (!promoted) return [];
        const target = current.floors.find((candidate) => candidate.id === promoted);
        const at = target ? pointBetweenFloors(pose, floor, target) : { x: pose.x, y: pose.y };
        return [[id, { ...pose, ...at, floor_id: promoted, additional_floor_ids: rest,
          heading_deg: target ? pose.heading_deg + floor.heading_deg - target.heading_deg : pose.heading_deg }]];
      }));
      const microphones = Object.fromEntries(Object.entries(current.microphones)
        .filter(([, pose]) => pose.floor_id !== floor.id));
      return { ...current, placements, microphones, floors: current.floors.map((candidate) => candidate.id === floor.id
        ? { ...candidate, spaces: [], boundaries: [], connectors: [], furniture: [], columns: [], guides: [],
            measurements: [], annotations: [], text_annotations: [], entourage: [], background: undefined, groups: [] } : candidate) };
    });
    setSelection(null); setPlacing(null); setPlacingMicrophone(null); setDeviceDrag(null); setMicrophoneDrag(null);
    setEditingSpace(null); setSpaceDrag(null); setStart(null); setPreview(null);
    toast.message(`${floor.name} cleared. Save when ready.`);
  }

  if (!world) return <div className="pane"><p className="empty">Loading world model…</p></div>;
  const selectedSpace = selection?.kind === "space" ? floor?.spaces.find((s) => s.id === selection.id) : undefined;
  const selectedBoundary = selection?.kind === "boundary" ? floor?.boundaries.find((b) => b.id === selection.id) : undefined;
  const selectedOpening = selection?.kind === "opening" ? floor?.boundaries.find((b) => b.id === selection.boundary)?.openings.find((o) => o.id === selection.id) : undefined;
  const selectedPose = selection?.kind === "binding" ? world.placements[selection.id] : undefined;
  const selectedMicrophonePose = selection?.kind === "microphone" ? world.microphones[selection.id] : undefined;
  const selectedReSpeaker = selection?.kind === "microphone"
    ? respeakers.find((candidate) => candidate.device === selection.id) : undefined;
  const selectedConnector = selection?.kind === "connector" ? floor?.connectors.find((c) => c.id === selection.id) : undefined;
  const selectedFurniture = selection?.kind === "furniture" ? floor?.furniture.find((item) => item.id === selection.id) : undefined;
  const selectedColumn = selection?.kind === "column" ? floor?.columns.find((item) => item.id === selection.id) : undefined;
  const selectedGuide = selection?.kind === "guide" ? floor?.guides.find((item) => item.id === selection.id) : undefined;
  const selectedMeasurement = selection?.kind === "measurement" ? floor?.measurements.find((item) => item.id === selection.id) : undefined;
  const selectedAnnotation = selection?.kind === "annotation" ? floor?.annotations.find((item) => item.id === selection.id) : undefined;
  const selectedText = selection?.kind === "text" ? floor?.text_annotations.find((item) => item.id === selection.id) : undefined;
  const selectedEntourage = selection?.kind === "entourage" ? floor?.entourage.find((item) => item.id === selection.id) : undefined;
  const selectedDevice = selection?.kind === "binding" ? project.devices.find((device) =>
    device.bindings.some((binding) => binding.id === selection.id)) : undefined;
  const selectedBinding = selection?.kind === "binding" ? bindings.find((binding) => binding.id === selection.id) : undefined;
  const selectedRoom = selectedSpace?.room_id === undefined ? undefined
    : project.rooms.find((room) => room.id === selectedSpace.room_id);

  const setLightPower = async (binding: Binding, command: "on" | "off") => {
    setPowerBusy(command);
    try {
      const result = await api.call("device_command", {
        device: String(binding.id), command, args: {},
      });
      if (result.error) toast.error(String(result.error));
      else await refresh();
    } catch (error) {
      toast.error(String(error));
    } finally {
      setPowerBusy(null);
    }
  };

  return <div className="world-page">
    <aside className="world-floors">
      <div className="panel-head"><span className="panel-title">Floors</span><span className="grow" />
        <button onClick={addFloor}>+ Floor</button></div>
      {world.floors.map((f) => <button key={f.id} className={f.id === floorId ? "on" : ""}
        onClick={() => { setFloorId(f.id); setSelection(null); setPlacing(null); setPlacingMicrophone(null);
          setDeviceDrag(null); setMicrophoneDrag(null); setEditingSpace(null); setSpaceDrag(null); }}
        onDoubleClick={() => askName("Floor name", f.name, (name) => update((current) => ({ ...current, floors: current.floors.map((candidate) => candidate.id === f.id ? { ...candidate, name } : candidate) })))}>{f.name}<small>{f.elevation.toFixed(1)}m</small></button>)}
      {world.floors.length === 0 && <p className="hint">Add the first floor, then draw walls and named spaces.</p>}
      <div className="world-actions">
        <button className="act" disabled={!undoCount} title="Undo last edit (⌘/Ctrl+Z)" onClick={undo}><Undo2 size={14} /> Undo</button>
        <button className="act" onClick={() => file.current?.click()}><Upload size={14} /> Import</button>
        <button className="act" onClick={exportWorld}><Download size={14} /> Export</button>
        {floor && <button className="act world-clear" onClick={clearFloor}><Trash2 size={14} /> Clear floor</button>}
        <button className="act primary" onClick={save}><Save size={14} /> Save</button>
        <input ref={file} type="file" accept="application/json" hidden onChange={(e) => void importFile(e.currentTarget)} />
      </div>
    </aside>
    <main className="world-canvas-pane">
      {floor ? <>
        <div className="world-toolbar">
          <span className="world-mode segmented" aria-label="World model display">
            <button className={displayMode === "live" ? "on" : ""} onClick={() => setDisplayMode("live")}>Live house</button>
            <button className={displayMode === "edit" ? "on" : ""} onClick={() => setDisplayMode("edit")}>Edit layout</button>
          </span>
          {displayMode === "edit" && (["select", "space", "wall", "open", "half_wall", "door", "window", "archway", "stairs", "furniture", "column"] as Tool[]).map((name) =>
            <button key={name} className={tool === name ? "on" : ""} onClick={() => {
              setTool(name); setStart(null); setEditingSpace(null); setSpaceDrag(null);
            }}>
              {toolName(name)}
            </button>)}
          <button className={showFurniture ? "on" : ""} aria-pressed={showFurniture}
            title={showFurniture ? "Hide furniture" : "Show furniture"} onClick={() => setShowFurniture((shown) => !shown)}>
            {showFurniture ? <Eye size={14} /> : <EyeOff size={14} />} Furniture
          </button>
          {placing !== null && <span className="world-place">Click and drag to place and size {bindings.find((b) => b.id === placing)?.name}</span>}
          {placingMicrophone !== null && <span className="world-place">Click, then drag toward the USB edge to place {placingMicrophone}</span>}
        </div>
        <svg className={`world-canvas display-${displayMode}${deviceDropActive ? " drop-target" : ""}`} viewBox={`0 0 ${planView?.width ?? floor.width} ${planView?.depth ?? floor.depth}`} onPointerDown={begin}
             onPointerMove={(e) => spaceDrag ? continueSpaceCornerDrag(point(e))
               : deviceDrag ? continueDeviceDrag(point(e))
               : microphoneDrag ? continueMicrophoneDrag(point(e, microphoneDrag.handle === "move"))
               : start && setPreview(point(e))}
             onPointerUp={finish} onPointerCancel={() => { setSpaceDrag(null); setDeviceDrag(null); setMicrophoneDrag(null); setStart(null); setPreview(null); }}
             onClickCapture={cycleSelectionAt}
             onDoubleClickCapture={(event) => { if (layeredClickRef.current) { event.preventDefault(); event.stopPropagation(); } }}
             onDragOver={(event) => {
               if (!event.dataTransfer.types.includes(WORLD_BINDING_MIME)
                 && !event.dataTransfer.types.includes(WORLD_MICROPHONE_MIME)) return;
               event.preventDefault(); event.dataTransfer.dropEffect = "move"; setDeviceDropActive(true);
             }}
             onDragLeave={(event) => {
               if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setDeviceDropActive(false);
             }}
             onDrop={dropDevice}>
          <defs><pattern id="world-grid" width="0.25" height="0.25" patternUnits="userSpaceOnUse"><path d="M .25 0 L 0 0 0 .25" fill="none" stroke="#ffffff" strokeOpacity=".08" strokeWidth=".01" /></pattern></defs>
          <g transform={planView?.svgTransform}>
          <rect width={floor.width} height={floor.depth} fill="url(#world-grid)" />
          {floor.background && <BackgroundMark background={floor.background} selected={selection?.kind === "background"}
            onSelect={() => setSelection({ kind: "background" })} />}
          {displayMode === "edit" && floor.guides.map((guide) => <GuideMark key={guide.id} guide={guide} floor={floor} selected={selectedGuide?.id === guide.id}
            onSelect={() => setSelection({ kind: "guide", id: guide.id })} />)}
          {floor.spaces.map((space) => <polygon key={space.id} className={selectedSpace?.id === space.id ? "world-space selected" : "world-space"}
            data-world-selection={selectionToken({ kind: "space", id: space.id })}
            fill={space.color || undefined}
            points={space.points.map((p) => `${p.x},${p.y}`).join(" ")} onPointerDown={(e) => { e.stopPropagation(); setSelection({ kind: "space", id: space.id }); }}
            onDoubleClick={(e) => { e.stopPropagation(); renameSpace(space.id, space.name); }} />)}
          {floor.spaces.map((space) => { const c = center(space.points); const offset = space.label_offset ?? { x: 0, y: 0 }; return c && <text key={`${space.id}-label`} x={c.x + offset.x} y={c.y + offset.y} className="world-label" onDoubleClick={(e) => { e.stopPropagation(); renameSpace(space.id, space.name); }}>{space.name}</text>; })}
          {displayMode === "edit" && floor.measurements.map((item) => <MeasurementMark key={item.id} item={item} selected={selectedMeasurement?.id === item.id}
            onSelect={() => setSelection({ kind: "measurement", id: item.id })} />)}
          {displayMode === "edit" && floor.annotations.map((item) => <AnnotationMark key={item.id} item={item} selected={selectedAnnotation?.id === item.id}
            onSelect={() => setSelection({ kind: "annotation", id: item.id })} onRename={() => askName("Annotation", item.label, (label) => changeFloor((candidate) => ({ ...candidate, annotations: candidate.annotations.map((entry) => entry.id === item.id ? { ...entry, label } : entry) })))} />)}
          {displayMode === "edit" && floor.text_annotations.map((item) => <TextMark key={item.id} item={item} selected={selectedText?.id === item.id}
            onSelect={() => setSelection({ kind: "text", id: item.id })} onRename={() => askName("Text", item.text, (text) => changeFloor((candidate) => ({ ...candidate, text_annotations: candidate.text_annotations.map((entry) => entry.id === item.id ? { ...entry, text } : entry) })))} />)}
          {showFurniture && floor.furniture.map((item) => <FurnitureMark key={item.id} item={item} selected={selectedFurniture?.id === item.id}
            onSelect={() => setSelection({ kind: "furniture", id: item.id })} onRename={() => renameFurniture(item.id, item.kind)} />)}
          {floor.columns.map((item) => <ColumnMark key={item.id} item={item} selected={selectedColumn?.id === item.id}
            onSelect={() => setSelection({ kind: "column", id: item.id })} />)}
          {displayMode === "live" && <LightEnvironmentLayer floor={floor} floors={world.floors} placements={world.placements}
            bindings={allBindings} levelOverrides={simulation?.simulation ? simulatedLevels : undefined} />}
          {displayMode === "live" && activeSimulationStep && <SimulationCoverageLayer step={activeSimulationStep}
            floor={floor} floors={world.floors} placements={world.placements} bindings={allBindings} />}
          {floor.boundaries.map((boundary) => <BoundaryMark key={boundary.id} boundary={boundary} selected={selectedBoundary?.id === boundary.id}
            opening={selectedOpening} bindings={allBindings} onSelect={() => setSelection({ kind: "boundary", id: boundary.id })}
            onSelectOpening={(id) => setSelection({ kind: "opening", boundary: boundary.id, id })} />)}
          {floor.connectors.map((connector) => <ConnectorMark key={connector.id} connector={connector} selected={selectedConnector?.id === connector.id}
            onSelect={() => setSelection({ kind: "connector", id: connector.id })} />)}
          {floor.entourage.map((item) => <EntourageMark key={item.id} item={item} def={world.entourage_defs.find((def) => def.id === item.def_id)} selected={selectedEntourage?.id === item.id}
            onSelect={() => setSelection({ kind: "entourage", id: item.id })} />)}
          {Object.entries(world.placements).flatMap(([raw, pose]) => { const localPose = poseOnFloor(pose, world.floors, floor.id); return localPose ? [<DeviceMark key={raw} id={Number(raw)} pose={localPose} floor={floor}
            binding={allBindings.find((candidate) => candidate.id === Number(raw))} displayMode={displayMode}
            simulatedLevel={simulatedLevels.get(Number(raw))}
            simulationActive={activeSimulationBindings.has(Number(raw))}
            selected={selection?.kind === "binding" && selection.id === Number(raw)}
            onSelect={() => setSelection({ kind: "binding", id: Number(raw) })}
            onDragStart={(event, handle) => beginDeviceDrag(event, Number(raw), handle)} />] : []; })}
          {Object.entries(world.microphones).filter(([, pose]) => pose.floor_id === floor.id)
            .map(([device, pose]) => <MicrophoneMark key={device} device={device} pose={pose} displayMode={displayMode}
              connected={respeakers.some((candidate) => candidate.device === device)}
              selected={selection?.kind === "microphone" && selection.id === device}
              onSelect={() => setSelection({ kind: "microphone", id: device })}
              onDragStart={(event, handle) => beginMicrophoneDrag(event, device, handle)} />)}
          {displayMode === "edit" && selectedSpace && editingSpace === selectedSpace.id && <SpaceCornerHandles space={selectedSpace}
            onDragStart={(event, index) => beginSpaceCornerDrag(event, selectedSpace.id, index)} />}
          {displayMode === "edit" && start && preview && <Preview tool={tool} start={start} end={preview} />}
          </g>
          <CompassRose width={planView?.width ?? floor.width} depth={planView?.depth ?? floor.depth}
            planTopBearing={world.north_bearing_deg ?? 0} />
        </svg>
        <p className="world-hint">{displayMode === "live"
          ? "Live house · warm fixtures are lights · cyan fixtures are sensors · light spread follows current brightness and stops at walls."
          : deviceDropActive ? "Drop here to place the device on this floor."
          : selectedSpace && editingSpace === selectedSpace.id
          ? `Editing ${selectedSpace.name} · drag a blue corner to resize its boundary · changes snap to the 25 cm grid.`
          : "Grid: 25 cm · repeated clicks cycle overlapping objects · arrow keys nudge selection (Shift: 5 cm) · drag a microphone's USB point to set its 0° beam direction."}</p>
      </> : <div className="world-blank"><MapPin size={26} /><h2>Draw the house Juno operates</h2><p>Add a floor to model rooms, barriers, lights and sensors.</p><button className="act primary" onClick={addFloor}>Add first floor</button></div>}
    </main>
    <aside className="world-details">
      <div className="panel-head">{selection && <button className="world-back" title="Back to floor and device placement" onClick={() => {
        setSelection(null); setMoving(null); setPlacing(null); setPlacingMicrophone(null);
        setDeviceDrag(null); setMicrophoneDrag(null); setEditingSpace(null);
        setSpaceDrag(null); setStart(null); setPreview(null);
      }}><ChevronLeft size={14} /> Back</button>}<span className="panel-title">{simulation?.simulation ? "Animation" : selection ? "Properties" : "Floor & devices"}</span>
        {selection && <button className="act world-delete" title="Remove selected item (Backspace)" onClick={deleteSelection}><Trash2 size={14} /> Remove</button>}
      </div>
      {selectedSpace && <SpaceProperties space={selectedSpace} rooms={project.rooms}
        room={selectedRoom} onSaveContext={selectedRoom ? (patch) => saveRoomContext(selectedRoom.id, patch) : undefined}
        editing={editingSpace === selectedSpace.id}
        onMove={() => { setEditingSpace(null); setSpaceDrag(null); setMoving({ kind: "space", id: selectedSpace.id }); }}
        onEdit={() => {
          setEditingSpace((current) => current === selectedSpace.id ? null : selectedSpace.id);
          setSpaceDrag(null); setMoving(null); setPlacing(null); setPlacingMicrophone(null);
          setDeviceDrag(null); setMicrophoneDrag(null); setTool("select");
        }}
        onChange={(patch) => changeFloor((f) => ({ ...f, spaces: f.spaces.map((s) => s.id === selectedSpace.id ? { ...s, ...patch } : s) }))} />}
      {selectedBoundary && <BoundaryProperties boundary={selectedBoundary} onMove={() => setMoving({ kind: "boundary", id: selectedBoundary.id })} onChange={(patch) => changeFloor((f) => ({ ...f, boundaries: f.boundaries.map((b) => b.id === selectedBoundary.id ? { ...b, ...patch } : b) }))} />}
      {selectedOpening && selection?.kind === "opening" && <OpeningProperties opening={selectedOpening} contacts={contactBindings} onMove={() => setMoving(selection)} onChange={(patch) => changeFloor((f) => ({ ...f, boundaries: f.boundaries.map((b) => b.id !== selection.boundary ? b : { ...b, openings: b.openings.map((o) => o.id === selectedOpening.id ? { ...o, ...patch } : o) }) }))} />}
      {selectedConnector && floor && <ConnectorProperties connector={selectedConnector} floor={floor} floors={world.floors}
        onMove={() => setMoving({ kind: "connector", id: selectedConnector.id })}
        onChange={(patch) => changeFloor((f) => ({ ...f, connectors: f.connectors.map((c) => c.id === selectedConnector.id ? { ...c, ...patch } : c) }))}
        onLink={(targetFloor, targetConnector) => linkConnector(selectedConnector.id, targetFloor, targetConnector)}
        onAlign={() => alignLinkedConnector(selectedConnector.id)} onGo={() => goToLinkedConnector(selectedConnector)} />}
      {selectedFurniture && <FurnitureProperties item={selectedFurniture} onMove={() => setMoving({ kind: "furniture", id: selectedFurniture.id })} onChange={(patch) => changeFloor((f) => ({ ...f, furniture: f.furniture.map((candidate) => candidate.id === selectedFurniture.id ? { ...candidate, ...patch } : candidate) }))} />}
      {selectedColumn && <ColumnProperties item={selectedColumn} onMove={() => setMoving({ kind: "column", id: selectedColumn.id })} onChange={(patch) => changeFloor((f) => ({ ...f, columns: f.columns.map((candidate) => candidate.id === selectedColumn.id ? { ...candidate, ...patch } : candidate) }))} />}
      {selectedGuide && <GuideProperties item={selectedGuide} onMove={() => setMoving({ kind: "guide", id: selectedGuide.id })} onChange={(patch) => changeFloor((f) => ({ ...f, guides: f.guides.map((candidate) => candidate.id === selectedGuide.id ? { ...candidate, ...patch } : candidate) }))} />}
      {selectedMeasurement && <MeasurementProperties item={selectedMeasurement} onMove={() => setMoving({ kind: "measurement", id: selectedMeasurement.id })} onChange={(patch) => changeFloor((f) => ({ ...f, measurements: f.measurements.map((candidate) => candidate.id === selectedMeasurement.id ? { ...candidate, ...patch } : candidate) }))} />}
      {selectedAnnotation && <AnnotationProperties item={selectedAnnotation} onMove={() => setMoving({ kind: "annotation", id: selectedAnnotation.id })} onChange={(patch) => changeFloor((f) => ({ ...f, annotations: f.annotations.map((candidate) => candidate.id === selectedAnnotation.id ? { ...candidate, ...patch } : candidate) }))} />}
      {selectedText && <TextProperties item={selectedText} onMove={() => setMoving({ kind: "text", id: selectedText.id })} onChange={(patch) => changeFloor((f) => ({ ...f, text_annotations: f.text_annotations.map((candidate) => candidate.id === selectedText.id ? { ...candidate, ...patch } : candidate) }))} />}
      {selectedEntourage && <EntourageProperties item={selectedEntourage} onMove={() => setMoving({ kind: "entourage", id: selectedEntourage.id })} onChange={(patch) => changeFloor((f) => ({ ...f, entourage: f.entourage.map((candidate) => candidate.id === selectedEntourage.id ? { ...candidate, ...patch } : candidate) }))} />}
      {selection?.kind === "background" && floor?.background && <BackgroundProperties item={floor.background} onMove={() => setMoving({ kind: "background" })} onChange={(patch) => changeFloor((f) => ({ ...f, background: f.background ? { ...f.background, ...patch } : f.background }))} />}
      {selectedPose && selection?.kind === "binding" && (displayMode === "live"
        ? <LiveDevicePanel binding={selectedBinding} pose={selectedPose} powerBusy={powerBusy}
            onPower={(command) => selectedBinding && void setLightPower(selectedBinding, command)} />
        : <PoseProperties binding={selectedBinding} device={selectedDevice}
            floor={floor} floors={world.floors} pose={selectedPose}
            onChange={(patch) => changePose(selection.id, patch)} onMove={() => setPlacing(selection.id)}
            powerBusy={powerBusy} onPower={(command) => selectedBinding && void setLightPower(selectedBinding, command)}
            onSaveContext={selectedDevice ? (patch) => saveDeviceContext(selectedDevice.id, patch) : undefined} />)}
      {selectedMicrophonePose && selection?.kind === "microphone" && <MicrophoneProperties
        device={selection.id} pose={selectedMicrophonePose} floor={floor} respeaker={selectedReSpeaker}
        onChange={(patch) => changeMicrophonePose(selection.id, patch)}
        onMove={() => { setPlacingMicrophone(selection.id); setPlacing(null); setTool("select"); }} />}
      {simulation?.simulation && <AutomationAnimationPane preview={simulation} step={simulationStep}
        playing={simulationPlaying} onStep={setSimulationStep} onPlaying={setSimulationPlaying}
        onClose={() => { setSimulationPlaying(false); onCloseSimulation?.(); }} />}
      {!simulation?.simulation && !selection && floor && displayMode === "live" && <LiveHousePanel bindings={bindings} world={world} floor={floor} />}
      {!selection && floor && displayMode === "edit" && <><HouseOrientation bearing={world.north_bearing_deg ?? 0}
        onChange={(north_bearing_deg) => update((current) => ({ ...current, north_bearing_deg }))} />
        <FloorProperties floor={floor} onChange={(patch) => changeFloor((candidate) => ({ ...candidate, ...patch }))} />
        <MicrophonePalette respeakers={respeakers} discoveryError={microphoneDiscoveryError}
          world={world} floor={floor} onPlace={(device) => {
            setPlacingMicrophone(device); setPlacing(null); setTool("select");
          }} onDragEnd={() => setDeviceDropActive(false)} />
        <DevicePalette bindings={bindings} rooms={project.rooms} world={world} floor={floor}
          onPlace={(id) => { setPlacing(id); setPlacingMicrophone(null); setTool("select"); }} onDragEnd={() => setDeviceDropActive(false)} /></>}
    </aside>
  </div>;
}

function MicrophonePalette({ respeakers, discoveryError, world, floor, onPlace, onDragEnd }: {
  respeakers: ReSpeaker[]; discoveryError: string | null; world: WorldModel; floor: WorldFloor | null;
  onPlace: (device: string) => void; onDragEnd: () => void;
}) {
  const devices = [...new Set([...respeakers.map((device) => device.device), ...Object.keys(world.microphones)])]
    .sort((a, b) => a.localeCompare(b));
  const row = (device: string) => {
    const pose = world.microphones[device];
    const connected = respeakers.find((candidate) => candidate.device === device);
    const placedFloor = pose && world.floors.find((candidate) => candidate.id === pose.floor_id);
    return <div key={device} className="world-device world-microphone-row" draggable title="Drag the microphone array onto the floor plan"
      onDragStart={(event) => {
        event.dataTransfer.setData(WORLD_MICROPHONE_MIME, device);
        event.dataTransfer.effectAllowed = "move";
      }} onDragEnd={onDragEnd}>
      <GripVertical className="world-device-grip" size={13} aria-hidden="true" />
      <Mic className="world-microphone-icon" size={14} aria-hidden="true" />
      <span><b>{device}</b><small>{connected ? `${connected.address} · connected` : "saved · offline"}{pose
        ? ` · ${floor && pose.floor_id === floor.id ? "on this floor" : placedFloor?.name ?? "placed"}` : " · unplaced"}</small></span>
      <button className="act" onClick={() => onPlace(device)}>{pose ? "Move" : "Place"}</button>
    </div>;
  };
  return <div className="world-device-list world-microphone-list">
    <p className="world-device-help"><b>Microphone arrays</b><br />Place the center, then point the USB handle along the hardware's 0° beam direction. The plan shows the nominal 5 m pickup radius.</p>
    {devices.map(row)}
    {devices.length === 0 && <p className="hint world-microphone-empty">{discoveryError
      ? "The AI voice service is unavailable. Saved arrays will still appear here."
      : "No ReSpeaker microphone arrays are connected."}</p>}
  </div>;
}

function DevicePalette({ bindings, rooms, world, floor, onPlace, onDragEnd }: { bindings: Binding[]; rooms: Project["rooms"]; world: WorldModel; floor: WorldFloor | null; onPlace: (id: number) => void; onDragEnd: () => void }) {
  const roomByBinding = new Map(rooms.flatMap((room) => room.bindings.map((binding) => [binding, room] as const)));
  const unplaced = bindings.filter((binding) => !world.placements[binding.id]);
  const placed = bindings.filter((binding) => !!world.placements[binding.id]);
  const grouped = new Map<string, { title: string; bindings: Binding[] }>();
  for (const binding of unplaced) {
    const room = roomByBinding.get(binding.id) ?? rooms.find((candidate) =>
      candidate.title === binding.room || candidate.key === binding.room);
    const title = room?.title ?? (binding.room?.trim() || "Unassigned");
    const key = room ? `room:${room.id}` : `name:${title.toLocaleLowerCase()}`;
    const group = grouped.get(key) ?? { title, bindings: [] };
    group.bindings.push(binding); grouped.set(key, group);
  }
  const groups = [...grouped.values()].sort((a, b) => {
    if (a.title === "Unassigned") return 1;
    if (b.title === "Unassigned") return -1;
    return a.title.localeCompare(b.title);
  });
  const row = (binding: Binding) => {
    const pose = world.placements[binding.id];
    const placedFloor = pose && world.floors.find((candidate) => candidate.id === pose.floor_id);
    return <div key={binding.id} className="world-device" draggable title="Drag onto the floor plan"
      onDragStart={(event) => {
        event.dataTransfer.setData(WORLD_BINDING_MIME, String(binding.id));
        event.dataTransfer.effectAllowed = "move";
      }} onDragEnd={onDragEnd}>
      <GripVertical className="world-device-grip" size={13} aria-hidden="true" />
      <span><b>{binding.name}</b><small>{binding.kind}{pose
        ? ` · ${floor && poseAppearsOnFloor(pose, floor.id) ? "on this floor" : placedFloor?.name ?? "placed"}` : " · unplaced"}</small></span>
      <button className="act" onClick={() => onPlace(binding.id)}>{pose ? "Move" : "Place"}</button>
    </div>;
  };
  return <div className="world-device-list"><p className="world-device-help">Drag a device onto the plan, or use Place.</p>
    {groups.map((group) => <details className="world-device-group" key={group.title}>
      <summary><span>{group.title}</span><small>{group.bindings.length} unplaced</small></summary>
      {group.bindings.sort((a, b) => a.name.localeCompare(b.name)).map(row)}
    </details>)}
    {placed.length > 0 && <details className="world-device-group placed"><summary><span>Placed devices</span><small>{placed.length}</small></summary>
      {placed.sort((a, b) => a.name.localeCompare(b.name)).map(row)}
    </details>}
    {bindings.length === 0 && <p className="hint">Add lights or sensors to place them on the model.</p>}
    {bindings.length > 0 && unplaced.length === 0 && <p className="hint world-devices-complete">Every light and sensor has been placed.</p>}
  </div>;
}

const NumberInput = ({ value, onChange, step = .05 }: { value: number; onChange: (value: number) => void; step?: number }) =>
  <input type="number" step={step} value={value} onChange={(e) => onChange(Number(e.target.value))} />;

function HouseOrientation({ bearing, onChange }: { bearing: number; onChange: (bearing: number) => void }) {
  const normalized = normalizeBearing(bearing);
  const exact = COMPASS_POINTS.find(([, value]) => Math.abs(value - normalized) < .001)?.[0] ?? "custom";
  return <div className="world-form world-orientation-form"><h3><Compass size={15} /> House orientation</h3>
    <label>Top of plan faces<select value={exact} onChange={(event) => {
      const point = COMPASS_POINTS.find(([name]) => name === event.target.value);
      if (point) onChange(point[1]);
    }}>{COMPASS_POINTS.map(([name, value]) => <option key={name} value={name}>{name} · {value}°</option>)}
      {exact === "custom" && <option value="custom">Custom · {normalized.toFixed(1)}°</option>}
    </select></label>
    <label>Bearing clockwise from north<NumberInput value={Number(normalized.toFixed(2))} step={1}
      onChange={(value) => Number.isFinite(value) && onChange(normalizeBearing(value))} /></label>
    <p className="world-orientation-reading"><span className="world-key north" />Plan top: <strong>{compassPoint(normalized)}</strong> · {normalized.toFixed(1)}°</p>
    <p className="hint">Sets true compass direction for the whole house. It does not move walls or disturb the alignment between floors.</p>
  </div>;
}

function FloorProperties({ floor, onChange }: { floor: WorldFloor; onChange: (patch: Partial<WorldFloor>) => void }) {
  return <div className="world-form world-floor-form"><h3>Floor alignment</h3>
    <label>Name<input value={floor.name} onChange={(e) => onChange({ name: e.target.value })} /></label>
    <label>Elevation (m)<NumberInput value={floor.elevation} onChange={(elevation) => onChange({ elevation })} /></label>
    <label>Rotation relative to ground (degrees)<NumberInput value={floor.heading_deg} step={90} onChange={(heading_deg) => onChange({ heading_deg })} /></label>
    <label>House offset X (m)<NumberInput value={floor.origin?.x ?? 0} onChange={(x) => onChange({ origin: { ...(floor.origin ?? { x: 0, y: 0 }), x } })} /></label>
    <label>House offset Y (m)<NumberInput value={floor.origin?.y ?? 0} onChange={(y) => onChange({ origin: { ...(floor.origin ?? { x: 0, y: 0 }), y } })} /></label>
    <p className="hint">Rotation and offsets align independently scanned floors without rewriting their walls. Pair the stair landings, then use “Align stair centers”.</p>
  </div>;
}

function CompassRose({ width, depth, planTopBearing }: { width: number; depth: number; planTopBearing: number }) {
  const bearing = normalizeBearing(planTopBearing);
  const size = Math.max(.42, Math.min(.78, Math.min(width, depth) * .072));
  const cx = width - size * 1.15;
  const cy = size * 1.15;
  const radius = size * .72;
  const radians = bearing * Math.PI / 180;
  const labelX = cx - Math.sin(radians) * radius;
  const labelY = cy - Math.cos(radians) * radius;
  return <g className="world-compass" role="img"
    aria-label={`North; top of plan faces ${compassPoint(bearing)}, ${bearing.toFixed(1)} degrees`}>
    <title>North · plan top faces {compassPoint(bearing)} ({bearing.toFixed(1)}°)</title>
    <circle className="world-compass-ring" cx={cx} cy={cy} r={size * .62} />
    <path className="world-compass-axis" d={`M ${cx-size*.42} ${cy} H ${cx+size*.42} M ${cx} ${cy-size*.42} V ${cy+size*.42}`} />
    <g transform={`rotate(${-bearing} ${cx} ${cy})`}>
      <path className="world-compass-north" d={`M ${cx} ${cy-size*.55} L ${cx-size*.14} ${cy+size*.18} L ${cx} ${cy+size*.08} L ${cx+size*.14} ${cy+size*.18} Z`} />
      <path className="world-compass-south" d={`M ${cx} ${cy+size*.52} L ${cx-size*.09} ${cy+size*.14} L ${cx+size*.09} ${cy+size*.14} Z`} />
    </g>
    <text className="world-compass-n" x={labelX} y={labelY} dy=".04em">N</text>
    <text className="world-compass-bearing" x={cx} y={cy + size * .84}>{compassPoint(bearing)} · {bearing.toFixed(0)}° top</text>
  </g>;
}

function SpaceProperties({ space, rooms, room, editing, onChange, onMove, onEdit, onSaveContext }: { space: WorldSpace; rooms: Project["rooms"]; room?: Project["rooms"][number]; editing: boolean; onChange: (patch: Partial<WorldSpace>) => void; onMove: () => void; onEdit: () => void; onSaveContext?: (patch: Record<string, unknown>) => Promise<void> | void }) {
  return <><div className="world-form"><div className="world-space-actions"><button className="act" onClick={onMove}>Move on plan</button><button className={`act${editing ? " primary" : ""}`} aria-pressed={editing} onClick={onEdit}>{editing ? "Finish editing boundaries" : "Edit room boundaries"}</button></div><label>Name<input value={space.name} onChange={(e) => onChange({ name: e.target.value })} /></label><label>Category<input value={space.category} onChange={(e) => onChange({ category: e.target.value })} /></label><label>Fill color<input value={space.color} onChange={(e) => onChange({ color: e.target.value })} /></label><label>Floor texture<input value={space.floor_texture} onChange={(e) => onChange({ floor_texture: e.target.value })} /></label><label>Juno room<select value={space.room_id ?? ""} onChange={(e) => onChange({ room_id: e.target.value ? Number(e.target.value) : undefined })}><option value="">Not linked</option>{rooms.map((candidate) => <option key={candidate.id} value={candidate.id}>{candidate.title}</option>)}</select></label><p className="hint">{editing ? "Drag a blue corner on the plan. Rectangular rooms stay rectangular; imported shapes keep their original outline." : "Move shifts the complete room outline. A space can stay unlinked for halls, landings and physical areas."}</p></div>{room && onSaveContext && <><div className="section">Room description & aliases</div><ContextFields aliases={room.aliases} description={room.description} onSave={onSaveContext} /></>}</>;
}
function BoundaryProperties({ boundary, onChange, onMove }: { boundary: WorldBoundary; onChange: (patch: Partial<WorldBoundary>) => void; onMove: () => void }) {
  const point = (name: "start" | "end", axis: "x" | "y", value: number) => onChange({ [name]: { ...boundary[name], [axis]: value } });
  return <div className="world-form"><button className="act" onClick={onMove}>Move on plan</button><label>Boundary<select value={boundary.kind} onChange={(e) => onChange({ kind: e.target.value as WorldBoundary["kind"] })}><option value="wall">Wall</option><option value="half_wall">Half wall</option><option value="open">Open boundary</option></select></label><label>Start X (m)<NumberInput value={boundary.start.x} onChange={(v) => point("start", "x", v)} /></label><label>Start Y (m)<NumberInput value={boundary.start.y} onChange={(v) => point("start", "y", v)} /></label><label>End X (m)<NumberInput value={boundary.end.x} onChange={(v) => point("end", "x", v)} /></label><label>End Y (m)<NumberInput value={boundary.end.y} onChange={(v) => point("end", "y", v)} /></label><label>Thickness (m)<NumberInput value={boundary.thickness} onChange={(v) => onChange({ thickness: v })} /></label><label>Height (m)<NumberInput value={boundary.height} onChange={(v) => onChange({ height: v })} /></label><label>Color<input value={boundary.color} onChange={(e) => onChange({ color: e.target.value })} /></label><label>Texture<input value={boundary.texture} onChange={(e) => onChange({ texture: e.target.value })} /></label><p className="hint">Full walls block coverage. Open boundaries do not; half walls block rays below their height.</p></div>;
}
function OpeningProperties({ opening, contacts, onChange, onMove }: { opening: WorldOpening; contacts: Binding[]; onChange: (patch: Partial<WorldOpening>) => void; onMove: () => void }) {
  const contact = contacts.find((binding) => binding.id === opening.contact_binding);
  return <div className="world-form"><button className="act" onClick={onMove}>Move along wall</button><label>Kind<select value={opening.kind} onChange={(e) => onChange({ kind: e.target.value as WorldOpening["kind"] })}><option value="door">Door</option><option value="window">Window</option><option value="archway">Archway</option></select></label><label>Style<input value={opening.style} onChange={(e) => onChange({ style: e.target.value })} /></label><label>Width (m)<NumberInput value={opening.width} onChange={(v) => onChange({ width: v })} /></label><label>Height (m)<NumberInput value={opening.height} onChange={(v) => onChange({ height: v })} /></label><label>Sill height (m)<NumberInput value={opening.sill_height} onChange={(v) => onChange({ sill_height: v })} /></label>{opening.kind === "door" && <><label>Swing<select value={opening.swing || "left"} onChange={(e) => onChange({ swing: e.target.value })}><option value="left">Left hinge</option><option value="right">Right hinge</option></select></label><label><input type="checkbox" checked={opening.flip_side} onChange={(e) => onChange({ flip_side: e.target.checked })} /> Swing to other side</label><label>Contact sensor<select value={opening.contact_binding ?? ""} onChange={(e) => onChange({ contact_binding: e.target.value ? Number(e.target.value) : undefined })}><option value="">Not attached</option>{contacts.map((binding) => <option key={binding.id} value={binding.id}>{binding.name}{binding.room ? ` · ${binding.room}` : ""}</option>)}</select></label>{contact && <p className="hint">Reporting: {contact.state || "No state yet"}</p>}{contacts.length === 0 && <p className="hint">Add a contact-input device to attach one to this door.</p>}</>}</div>;
}
function ConnectorProperties({ connector, floor, floors, onChange, onMove, onLink, onAlign, onGo }: {
  connector: WorldConnector; floor: WorldFloor; floors: WorldFloor[];
  onChange: (patch: Partial<WorldConnector>) => void; onMove: () => void;
  onLink: (floor?: string, connector?: string) => void; onAlign: () => void; onGo: () => void;
}) {
  const rect = (name: keyof WorldConnector["rect"], value: number) => onChange({ rect: { ...connector.rect, [name]: value } });
  const targetFloor = floors.find((candidate) => candidate.id === connector.to_floor);
  return <div className="world-form"><h3>{connector.kind === "stairs" ? "Stairs" : pretty(connector.kind)}</h3>
    <button className="act" onClick={onMove}>Move on plan</button>
    <label>Type<select value={connector.kind} onChange={(e) => onChange({ kind: e.target.value as WorldConnector["kind"] })}><option value="stairs">Stairs</option><option value="void">Void</option><option value="double_height">Double height</option></select></label><label>X (m)<NumberInput value={connector.rect.x} onChange={(v) => rect("x", v)} /></label><label>Y (m)<NumberInput value={connector.rect.y} onChange={(v) => rect("y", v)} /></label><label>Width (m)<NumberInput value={connector.rect.w} onChange={(v) => rect("w", v)} /></label><label>Depth (m)<NumberInput value={connector.rect.h} onChange={(v) => rect("h", v)} /></label><label>Heading (degrees)<NumberInput value={connector.heading_deg} step={5} onChange={(v) => onChange({ heading_deg: v })} /></label><label>Stair style<input value={connector.style} onChange={(e) => onChange({ style: e.target.value })} /></label><label>Direction<input value={connector.direction} onChange={(e) => onChange({ direction: e.target.value })} /></label>
    <label>Connects to floor<select value={connector.to_floor ?? ""} onChange={(e) => onLink(e.target.value || undefined, undefined)}><option value="">Not linked yet</option>{floors.filter((candidate) => candidate.id !== floor.id).map((candidate) => <option key={candidate.id} value={candidate.id}>{candidate.name}</option>)}</select></label>
    {targetFloor && <label>Matching stair / landing<select value={connector.to_connector ?? ""} onChange={(e) => onLink(targetFloor.id, e.target.value || undefined)}><option value="">Choose landing</option>{targetFloor.connectors.map((candidate) => <option key={candidate.id} value={candidate.id}>{candidate.kind === "stairs" ? "Stairs" : pretty(candidate.kind)} · {candidate.style || candidate.id}</option>)}</select></label>}
    {connector.to_connector && <div className="world-link-actions"><button className="act" onClick={onAlign}>Align stair centers</button><button className="act" onClick={onGo}>Go to landing</button></div>}
    <p className="hint">A matching landing makes the link reciprocal. Floor rotation and alignment stay editable independently.</p>
  </div>;
}
function FurnitureProperties({ item, onChange, onMove }: { item: WorldFurniture; onChange: (patch: Partial<WorldFurniture>) => void; onMove: () => void }) {
  return <div className="world-form"><h3>Furniture</h3><button className="act" onClick={onMove}>Move on plan</button><label>Type / name<input value={item.kind} onChange={(e) => onChange({ kind: e.target.value })} /></label><label>X (m)<NumberInput value={item.x} onChange={(v) => onChange({ x: v })} /></label><label>Y (m)<NumberInput value={item.y} onChange={(v) => onChange({ y: v })} /></label><label>Width (m)<NumberInput value={item.width} onChange={(v) => onChange({ width: v })} /></label><label>Depth (m)<NumberInput value={item.depth} onChange={(v) => onChange({ depth: v })} /></label><label>Height (m)<NumberInput value={item.height} onChange={(v) => onChange({ height: v })} /></label><label>Heading (degrees)<NumberInput value={item.heading_deg} step={5} onChange={(v) => onChange({ heading_deg: v })} /></label><label>Color<input value={item.color} onChange={(e) => onChange({ color: e.target.value })} /></label><label>Material<input value={item.material} onChange={(e) => onChange({ material: e.target.value })} /></label><label><input type="checkbox" checked={item.locked} onChange={(e) => onChange({ locked: e.target.checked })} /> Locked</label></div>;
}
function ColumnProperties({ item, onChange, onMove }: { item: WorldColumn; onChange: (patch: Partial<WorldColumn>) => void; onMove: () => void }) {
  return <div className="world-form"><h3>Column</h3><button className="act" onClick={onMove}>Move on plan</button><label>Shape<select value={item.shape} onChange={(e) => onChange({ shape: e.target.value })}><option value="round">Round</option><option value="square">Square</option></select></label><label>X (m)<NumberInput value={item.x} onChange={(v) => onChange({ x: v })} /></label><label>Y (m)<NumberInput value={item.y} onChange={(v) => onChange({ y: v })} /></label><label>Diameter (m)<NumberInput value={item.diameter} onChange={(v) => onChange({ diameter: v })} /></label><label>Height (m)<NumberInput value={item.height} onChange={(v) => onChange({ height: v })} /></label><label>Color<input value={item.color} onChange={(e) => onChange({ color: e.target.value })} /></label></div>;
}
function GuideProperties({ item, onChange, onMove }: { item: WorldGuide; onChange: (patch: Partial<WorldGuide>) => void; onMove: () => void }) {
  return <div className="world-form"><button className="act" onClick={onMove}>Move guide</button><label>Orientation<select value={item.orientation} onChange={(e) => onChange({ orientation: e.target.value })}><option value="horizontal">Horizontal</option><option value="vertical">Vertical</option></select></label><label>Position (m)<NumberInput value={item.position} onChange={(v) => onChange({ position: v })} /></label></div>;
}
function MeasurementProperties({ item, onChange, onMove }: { item: WorldMeasurement; onChange: (patch: Partial<WorldMeasurement>) => void; onMove: () => void }) {
  const point = (name: "start" | "end", axis: "x" | "y", value: number) => onChange({ [name]: { ...item[name], [axis]: value } });
  return <div className="world-form"><button className="act" onClick={onMove}>Move on plan</button><label>Start X (m)<NumberInput value={item.start.x} onChange={(v) => point("start", "x", v)} /></label><label>Start Y (m)<NumberInput value={item.start.y} onChange={(v) => point("start", "y", v)} /></label><label>End X (m)<NumberInput value={item.end.x} onChange={(v) => point("end", "x", v)} /></label><label>End Y (m)<NumberInput value={item.end.y} onChange={(v) => point("end", "y", v)} /></label></div>;
}
function AnnotationProperties({ item, onChange, onMove }: { item: WorldAnnotation; onChange: (patch: Partial<WorldAnnotation>) => void; onMove: () => void }) {
  const point = (name: "start" | "end", axis: "x" | "y", value: number) => onChange({ [name]: { ...item[name], [axis]: value } });
  return <div className="world-form"><button className="act" onClick={onMove}>Move on plan</button><label>Label<input value={item.label} onChange={(e) => onChange({ label: e.target.value })} /></label><label>Offset (m)<NumberInput value={item.offset} onChange={(v) => onChange({ offset: v })} /></label><label>Start X (m)<NumberInput value={item.start.x} onChange={(v) => point("start", "x", v)} /></label><label>Start Y (m)<NumberInput value={item.start.y} onChange={(v) => point("start", "y", v)} /></label><label>End X (m)<NumberInput value={item.end.x} onChange={(v) => point("end", "x", v)} /></label><label>End Y (m)<NumberInput value={item.end.y} onChange={(v) => point("end", "y", v)} /></label></div>;
}
function TextProperties({ item, onChange, onMove }: { item: WorldTextAnnotation; onChange: (patch: Partial<WorldTextAnnotation>) => void; onMove: () => void }) {
  return <div className="world-form"><button className="act" onClick={onMove}>Move on plan</button><label>Text<input value={item.text} onChange={(e) => onChange({ text: e.target.value })} /></label><label>X (m)<NumberInput value={item.x} onChange={(v) => onChange({ x: v })} /></label><label>Y (m)<NumberInput value={item.y} onChange={(v) => onChange({ y: v })} /></label><label>Size<NumberInput value={item.font_size} onChange={(v) => onChange({ font_size: v })} /></label><label>Heading (degrees)<NumberInput value={item.heading_deg} step={5} onChange={(v) => onChange({ heading_deg: v })} /></label><label>Color<input value={item.color} onChange={(e) => onChange({ color: e.target.value })} /></label></div>;
}
function EntourageProperties({ item, onChange, onMove }: { item: WorldEntourage; onChange: (patch: Partial<WorldEntourage>) => void; onMove: () => void }) {
  return <div className="world-form"><button className="act" onClick={onMove}>Move on plan</button><label>Symbol id<input value={item.def_id} onChange={(e) => onChange({ def_id: e.target.value })} /></label><label>X (m)<NumberInput value={item.x} onChange={(v) => onChange({ x: v })} /></label><label>Y (m)<NumberInput value={item.y} onChange={(v) => onChange({ y: v })} /></label><label>Width (m)<NumberInput value={item.width} onChange={(v) => onChange({ width: v })} /></label><label>Heading (degrees)<NumberInput value={item.heading_deg} step={5} onChange={(v) => onChange({ heading_deg: v })} /></label><label>Opacity<NumberInput value={item.opacity} step={.1} onChange={(v) => onChange({ opacity: v })} /></label><label><input type="checkbox" checked={item.locked} onChange={(e) => onChange({ locked: e.target.checked })} /> Locked</label></div>;
}
function BackgroundProperties({ item, onChange, onMove }: { item: WorldBackground; onChange: (patch: Partial<WorldBackground>) => void; onMove: () => void }) {
  const point = (axis: "x" | "y", value: number) => onChange({ position: { ...item.position, [axis]: value } });
  return <div className="world-form"><button className="act" onClick={onMove}>Move on plan</button><label>X (m)<NumberInput value={item.position.x} onChange={(v) => point("x", v)} /></label><label>Y (m)<NumberInput value={item.position.y} onChange={(v) => point("y", v)} /></label><label>Scale<NumberInput value={item.scale} step={.1} onChange={(v) => onChange({ scale: v })} /></label><label>Opacity<NumberInput value={item.opacity} step={.1} onChange={(v) => onChange({ opacity: v })} /></label><label>Heading (degrees)<NumberInput value={item.heading_deg} step={5} onChange={(v) => onChange({ heading_deg: v })} /></label><label><input type="checkbox" checked={item.locked} onChange={(e) => onChange({ locked: e.target.checked })} /> Locked</label><p className="hint">The image stays embedded in the portable world model.</p></div>;
}
function MicrophoneProperties({ device, pose, floor, respeaker, onChange, onMove }: {
  device: string; pose: MicrophonePose; floor: WorldFloor | null; respeaker?: ReSpeaker;
  onChange: (patch: Partial<MicrophonePose>) => void; onMove: () => void;
}) {
  const houseHeading = normalizeBearing(pose.usb_heading_deg + (floor?.heading_deg ?? 0));
  return <div className="world-form world-microphone-form"><h3><Mic size={15} /> {device}</h3>
    <p className={`world-microphone-status${respeaker ? " connected" : ""}`}>
      <span className="world-key microphone" />{respeaker ? `${respeaker.address} · ${respeaker.mode}` : "Saved placement · microphone offline"}
    </p>
    <button className="act" onClick={onMove}>Move on plan</button>
    <label>X (m)<NumberInput value={pose.x} onChange={(x) => onChange({ x })} /></label>
    <label>Y (m)<NumberInput value={pose.y} onChange={(y) => onChange({ y })} /></label>
    <label>Height above floor (m)<NumberInput value={pose.height} onChange={(height) => onChange({ height })} /></label>
    <label>USB / beam 0° heading<NumberInput value={pose.usb_heading_deg} step={1}
      onChange={(usb_heading_deg) => onChange({ usb_heading_deg: normalizeBearing(usb_heading_deg) })} /></label>
    <p className="world-orientation-reading"><Compass size={13} /><span>USB points <strong>{houseHeading.toFixed(0)}°</strong> in the house frame</span></p>
    <p className="hint"><strong>Nominal pickup radius: {MICROPHONE_RANGE_METERS} m.</strong> Drag the offset USB point on the plan until its line points from the array center toward the physical USB/notched edge. Every reported voice angle is measured clockwise from that 0° line.</p>
  </div>;
}
function PoseProperties({ binding, device, floor, floors, pose, onChange, onMove, powerBusy, onPower, onSaveContext }: {
  binding?: Binding; device?: Project["devices"][number]; floor: WorldFloor | null;
  floors: WorldFloor[]; pose: DevicePose; onChange: (patch: Partial<DevicePose>) => void;
  onMove: () => void; powerBusy: "on" | "off" | null; onPower: (command: "on" | "off") => void;
  onSaveContext?: (patch: Record<string, unknown>) => Promise<void> | void;
}) {
  const coverage = pose.coverage;
  const additional = pose.additional_floor_ids ?? [];
  const setMount = (mount: DevicePose["mount"]) => {
    const ceiling = floor?.ceiling_height ?? 2.6;
    const height = mount === "ceiling" ? ceiling : mount === "wall" ? Math.min(2.2, ceiling)
      : mount === "floor_lamp" ? Math.min(1.5, ceiling) : mount === "tabletop" ? Math.min(.8, ceiling) : pose.height;
    onChange({ mount, height });
  };
  const toggleFloor = (id: string, enabled: boolean) => onChange({
    additional_floor_ids: enabled ? [...new Set([...additional, id])] : additional.filter((candidate) => candidate !== id),
  });
  return <><div className="world-form"><h3>{binding?.name ?? "Placed device"}</h3>
    {spatialDeviceKind(binding) === "light" && <LightPowerControls binding={binding} busy={powerBusy} onPower={onPower} />}
    <button className="act" onClick={onMove}>Move on plan</button>
    {floors.length > 1 && <fieldset className="world-floor-membership"><legend>Visible / affects floors</legend>
      {floors.map((candidate) => <label key={candidate.id}><input type="checkbox"
        checked={candidate.id === pose.floor_id || additional.includes(candidate.id)}
        disabled={candidate.id === pose.floor_id}
        onChange={(e) => toggleFloor(candidate.id, e.target.checked)} /> {candidate.name}
        {candidate.id === pose.floor_id && <small>primary</small>}</label>)}
      <p className="hint">Use another floor for a fixture over an open stairwell or double-height space. It remains one device and uses the same aligned X/Y position on each floor.</p>
    </fieldset>}
    <label>Mounted<select value={pose.mount ?? "unspecified"} onChange={(e) => setMount(e.target.value as DevicePose["mount"])}><option value="unspecified">Not specified</option><option value="ceiling">Ceiling</option><option value="wall">Wall</option><option value="floor_lamp">Floor / lamp</option><option value="tabletop">Table / surface</option><option value="freestanding">Freestanding</option></select></label>
    <label>Height (m)<input type="number" min="0" max={floor?.ceiling_height ?? 8} step="0.1" value={pose.height} onChange={(e) => onChange({ height: Number(e.target.value) })} /></label>
    <label>Coverage<select value={coverage.kind} onChange={(e) => onChange({ coverage: { ...coverage, kind: e.target.value as "omni" | "cone" } })}><option value="omni">All directions</option><option value="cone">Pointed cone</option></select></label>
    <label>Reach (m)<input type="number" min="0" max="80" step="0.25" value={coverage.range} onChange={(e) => onChange({ coverage: { ...coverage, range: Number(e.target.value) } })} /></label>
    {coverage.kind === "cone" && <><label>Heading (degrees)<input type="number" min="-360" max="360" step="5" value={pose.heading_deg} onChange={(e) => onChange({ heading_deg: Number(e.target.value) })} /></label><label>Beam angle<input type="number" min="1" max="360" step="5" value={coverage.beam_deg} onChange={(e) => onChange({ coverage: { ...coverage, beam_deg: Number(e.target.value) } })} /></label></>}
    <p className="hint">Drag the dot to move it. The blue center handle aims and sets reach; cone edge handles set beam width.</p>
  </div>{device && onSaveContext && <><div className="section">Description & aliases</div><ContextFields aliases={device.aliases} description={device.description} onSave={onSaveContext} /></>}</>;
}

function BoundaryMark({ boundary, selected, opening, bindings, onSelect, onSelectOpening }: { boundary: WorldBoundary; selected: boolean; opening?: WorldOpening; bindings: Binding[]; onSelect: () => void; onSelectOpening: (id: string) => void }) {
  const d = boundary.curve ? `M ${boundary.start.x} ${boundary.start.y} Q ${boundary.curve.x} ${boundary.curve.y} ${boundary.end.x} ${boundary.end.y}` : undefined;
  return <g data-world-selection={selectionToken({ kind: "boundary", id: boundary.id })}
    onPointerDown={(e) => { e.stopPropagation(); onSelect(); }}>
    {d ? <path d={d} className={`world-boundary ${boundary.kind} ${selected ? "selected" : ""}`} strokeWidth={boundary.thickness} stroke={boundary.color || undefined} />
      : <line className={`world-boundary ${boundary.kind} ${selected ? "selected" : ""}`} strokeWidth={boundary.thickness} stroke={boundary.color || undefined} x1={boundary.start.x} y1={boundary.start.y} x2={boundary.end.x} y2={boundary.end.y} />}
    {boundary.openings.map((item) => <OpeningMark key={item.id} boundary={boundary} opening={item}
      contact={bindings.find((binding) => binding.id === item.contact_binding)}
      selected={opening?.id === item.id} onSelect={() => onSelectOpening(item.id)} />)}
  </g>;
}
function OpeningMark({ boundary, opening, contact, selected, onSelect }: { boundary: WorldBoundary; opening: WorldOpening; contact?: Binding; selected: boolean; onSelect: () => void }) {
  const len = length(boundary); const dx = (boundary.end.x - boundary.start.x) / len; const dy = (boundary.end.y - boundary.start.y) / len;
  const a = { x: boundary.start.x + dx * opening.at, y: boundary.start.y + dy * opening.at };
  const b = { x: boundary.start.x + dx * (opening.at + opening.width), y: boundary.start.y + dy * (opening.at + opening.width) };
  const select = (event: React.PointerEvent<SVGGElement>) => { event.stopPropagation(); onSelect(); };
  const gap = <line className={`world-opening ${opening.kind} ${selected ? "selected" : ""}`} x1={a.x} y1={a.y} x2={b.x} y2={b.y} />;
  const selectionData = selectionToken({ kind: "opening", boundary: boundary.id, id: opening.id });
  if (opening.kind !== "door") return <g data-world-selection={selectionData} onPointerDown={select}>{gap}{opening.kind === "archway" && selected && <>
    <circle className="world-opening-jamb" cx={a.x} cy={a.y} r=".075" />
    <circle className="world-opening-jamb" cx={b.x} cy={b.y} r=".075" />
  </>}</g>;
  const rightHinge = opening.swing.toLocaleLowerCase().includes("right");
  const hinge = rightHinge ? b : a;
  const closed = rightHinge ? a : b;
  const side = opening.flip_side ? -1 : 1;
  const opened = { x: hinge.x - dy * opening.width * side, y: hinge.y + dx * opening.width * side };
  const startVector = { x: opened.x - hinge.x, y: opened.y - hinge.y };
  const endVector = { x: closed.x - hinge.x, y: closed.y - hinge.y };
  const sweep = startVector.x * endVector.y - startVector.y * endVector.x > 0 ? 1 : 0;
  const contactState = contactClosed(contact);
  return <g className="world-door" data-world-selection={selectionData} onPointerDown={select}>{gap}
    <line className="world-door-leaf" x1={hinge.x} y1={hinge.y} x2={opened.x} y2={opened.y} />
    <path className="world-door-swing" d={`M ${opened.x} ${opened.y} A ${opening.width} ${opening.width} 0 0 ${sweep} ${closed.x} ${closed.y}`} />
    {contact && <g><title>{contact.name}: {contact.state || "no state yet"}</title><circle
      className={`world-door-contact ${contactState === true ? "closed" : contactState === false ? "open" : "unknown"}`}
      cx={hinge.x - dy * .13 * side} cy={hinge.y + dx * .13 * side} r=".09" /></g>}
  </g>;
}
function ConnectorMark({ connector, selected, onSelect }: { connector: WorldConnector; selected: boolean; onSelect: () => void }) {
  const { x, y, w, h } = connector.rect; const cx = x + w / 2; const cy = y + h / 2;
  const steps = Math.max(3, Math.min(12, connector.riser_count || 10));
  const isLShaped = connector.kind === "stairs" && connector.style.toLowerCase() === "l-shaped";
  const runsVertically = h >= w;
  const treads = Array.from({ length: steps - 1 }, (_, index) => {
    const fraction = (index + 1) / steps;
    return runsVertically
      ? <line key={index} className="world-stair-tread" x1={x} y1={y + h * fraction} x2={x + w} y2={y + h * fraction} />
      : <line key={index} className="world-stair-tread" x1={x + w * fraction} y1={y} x2={x + w * fraction} y2={y + h} />;
  });
  const arrow = runsVertically
    ? `M ${cx} ${y + h * .22} V ${y + h * .78} M ${cx} ${y + h * .78} l ${-w * .2} ${-h * .12} M ${cx} ${y + h * .78} l ${w * .2} ${-h * .12}`
    : `M ${x + w * .22} ${cy} H ${x + w * .78} M ${x + w * .78} ${cy} l ${-w * .12} ${-h * .2} M ${x + w * .78} ${cy} l ${-w * .12} ${h * .2}`;
  const linked = connector.to_floor ? " · linked" : "";
  const label = connector.kind === "stairs" ? `${connector.style || "straight"} stairs · ${connector.direction || "up"}${linked}` : `${connector.kind}${linked}`;
  const select = (event: React.PointerEvent<SVGGElement>) => { event.stopPropagation(); onSelect(); };
  const bodyClass = selected ? "world-connector selected" : "world-connector";
  const lFirstSteps = Math.max(2, Math.floor(steps / 2));
  const lSecondSteps = Math.max(2, steps - lFirstSteps);
  const lTreads = <>
    {Array.from({ length: lFirstSteps - 1 }, (_, index) => {
      const at = cy + (h / 2) * (index + 1) / lFirstSteps;
      return <line key={`first-${index}`} className="world-stair-tread" x1={cx - w / 2} y1={at} x2={cx + w / 2} y2={at} />;
    })}
    {Array.from({ length: lSecondSteps - 1 }, (_, index) => {
      const at = cx + w / 2 + (h / 2) * (index + 1) / lSecondSteps;
      return <line key={`second-${index}`} className="world-stair-tread" x1={at} y1={cy - w / 2} x2={at} y2={cy + w / 2} />;
    })}
  </>;
  return <g className="world-connector-group" data-world-selection={selectionToken({ kind: "connector", id: connector.id })}
    transform={`rotate(${connector.heading_deg} ${cx} ${cy})`}
    tabIndex={0} role="button" aria-label={label} onPointerDown={select}
    onKeyDown={(event) => { if (event.key === "Enter" || event.key === " ") { event.preventDefault(); onSelect(); } }}>
    {isLShaped ? <>
      <rect className="world-connector-hit" x={cx - w / 2 - .16} y={cy - w / 2 - .16} width={w + .32} height={h / 2 + w / 2 + .32} />
      <rect className="world-connector-hit" x={cx + w / 2 - .16} y={cy - w / 2 - .16} width={h / 2 + .32} height={w + .32} />
      <rect className={bodyClass} x={cx - w / 2} y={cy} width={w} height={h / 2} />
      <rect className={bodyClass} x={cx - w / 2} y={cy - w / 2} width={w} height={w / 2} />
      <rect className={bodyClass} x={cx + w / 2} y={cy - w / 2} width={h / 2} height={w} />
      <g className="world-stairs">{lTreads}</g>
      <path className="world-stair-arrow" d={`M ${cx} ${cy + h * .35} V ${cy + h * .2} M ${cx} ${cy + h * .2} l ${-w * .1} ${w * .15} M ${cx} ${cy + h * .2} l ${w * .1} ${w * .15}`} />
    </> : <>
      <rect className="world-connector-hit" x={x - .16} y={y - .16} width={w + .32} height={h + .32} />
      <rect className={bodyClass} {...connector.rect} />
      {connector.kind === "stairs" && <><g className="world-stairs">{treads}</g><path className="world-stair-arrow" d={arrow} /></>}
    </>}
    <text x={cx} y={cy} className="world-object-label">{label}</text>
  </g>;
}
function ColumnMark({ item, selected, onSelect }: { item: WorldColumn; selected: boolean; onSelect: () => void }) {
  const r = item.diameter / 2; return <g className={selected ? "world-column selected" : "world-column"}
    data-world-selection={selectionToken({ kind: "column", id: item.id })} onPointerDown={(e) => { e.stopPropagation(); onSelect(); }}>
    {item.shape === "square" ? <rect x={item.x - r} y={item.y - r} width={item.diameter} height={item.diameter} fill={item.color || undefined} /> : <circle cx={item.x} cy={item.y} r={r} fill={item.color || undefined} />}
  </g>;
}
function GuideMark({ guide, floor, selected, onSelect }: { guide: WorldGuide; floor: WorldFloor; selected: boolean; onSelect: () => void }) {
  const selectionData = selectionToken({ kind: "guide", id: guide.id });
  return guide.orientation === "horizontal" ? <line data-world-selection={selectionData} className={selected ? "world-guide selected" : "world-guide"} x1="0" y1={guide.position} x2={floor.width} y2={guide.position} onPointerDown={(e) => { e.stopPropagation(); onSelect(); }} />
    : <line data-world-selection={selectionData} className={selected ? "world-guide selected" : "world-guide"} x1={guide.position} y1="0" x2={guide.position} y2={floor.depth} onPointerDown={(e) => { e.stopPropagation(); onSelect(); }} />;
}
function MeasurementMark({ item, selected, onSelect }: { item: WorldMeasurement; selected: boolean; onSelect: () => void }) {
  return <line data-world-selection={selectionToken({ kind: "measurement", id: item.id })} className={selected ? "world-measurement selected" : "world-measurement"} x1={item.start.x} y1={item.start.y} x2={item.end.x} y2={item.end.y} onPointerDown={(e) => { e.stopPropagation(); onSelect(); }} />;
}
function AnnotationMark({ item, selected, onSelect, onRename }: { item: WorldAnnotation; selected: boolean; onSelect: () => void; onRename: () => void }) {
  const middle = midpoint(item.start, item.end); return <g data-world-selection={selectionToken({ kind: "annotation", id: item.id })} onPointerDown={(e) => { e.stopPropagation(); onSelect(); }} onDoubleClick={(e) => { e.stopPropagation(); onRename(); }}><line className={selected ? "world-annotation selected" : "world-annotation"} x1={item.start.x} y1={item.start.y} x2={item.end.x} y2={item.end.y} /><text x={middle.x} y={middle.y - item.offset} className="world-object-label">{item.label}</text></g>;
}
function TextMark({ item, selected, onSelect, onRename }: { item: WorldTextAnnotation; selected: boolean; onSelect: () => void; onRename: () => void }) {
  return <text data-world-selection={selectionToken({ kind: "text", id: item.id })} className={selected ? "world-text selected" : "world-text"} transform={`rotate(${item.heading_deg} ${item.x} ${item.y})`} x={item.x} y={item.y} fill={item.color || undefined} fontSize={`${Math.max(.12, item.font_size / 100)}px`} onPointerDown={(e) => { e.stopPropagation(); onSelect(); }} onDoubleClick={(e) => { e.stopPropagation(); onRename(); }}>{item.text}</text>;
}
function EntourageMark({ item, def, selected, onSelect }: { item: WorldEntourage; def?: WorldModel["entourage_defs"][number]; selected: boolean; onSelect: () => void }) {
  const height = item.width * (def?.aspect || 1); return <g data-world-selection={selectionToken({ kind: "entourage", id: item.id })} className={selected ? "world-entourage selected" : "world-entourage"} transform={`translate(${item.x} ${item.y}) rotate(${item.heading_deg})`} opacity={item.opacity} onPointerDown={(e) => { e.stopPropagation(); onSelect(); }}>
    {def ? <image href={def.data_url} x={-item.width / 2} y={-height / 2} width={item.width} height={height} /> : <rect x={-item.width / 2} y={-height / 2} width={item.width} height={height} />}
    {!def && <text x="0" y=".08" className="world-object-label">{item.def_id || "symbol"}</text>}
  </g>;
}
function BackgroundMark({ background, selected, onSelect }: { background: WorldBackground; selected: boolean; onSelect: () => void }) {
  const size = 5 * background.scale; return <image data-world-selection={selectionToken({ kind: "background" })} className={selected ? "world-background selected" : "world-background"} href={background.data_url} x={background.position.x - size / 2} y={background.position.y - size / 2} width={size} height={size} opacity={background.opacity} transform={`rotate(${background.heading_deg} ${background.position.x} ${background.position.y})`} onPointerDown={(e) => { e.stopPropagation(); onSelect(); }} />;
}
function SpaceCornerHandles({ space, onDragStart }: { space: WorldSpace; onDragStart: (event: React.PointerEvent<SVGCircleElement>, index: number) => void }) {
  return <g className="world-space-handles">{space.points.map((point, index) => <circle key={index}
    className="world-space-handle" cx={point.x} cy={point.y} r=".16"
    onPointerDown={(event) => onDragStart(event, index)} />)}</g>;
}
function LightEnvironmentLayer({ floor, floors, placements, bindings, levelOverrides }: {
  floor: WorldFloor; floors: WorldFloor[]; placements: WorldModel["placements"]; bindings: Binding[];
  levelOverrides?: Map<number, number>;
}) {
  return <g className="world-light-environment">{Object.entries(placements).map(([raw, pose]) => {
    const localPose = poseOnFloor(pose, floors, floor.id); if (!localPose) return null;
    const binding = bindings.find((candidate) => candidate.id === Number(raw));
    if (spatialDeviceKind(binding) !== "light") return null;
    const level = levelOverrides?.get(Number(raw)) ?? lightLevel(binding); if (level <= 0) return null;
    const footprint = coveragePolygon(effectiveLightPose(localPose, level), floor);
    if (!footprint.length) return null;
    const d = `${footprint.map((point, index) => `${index ? "L" : "M"} ${point.x} ${point.y}`).join(" ")} Z`;
    return <path key={raw} className="world-light-spread" d={d} fill={lightColor(binding)}
      style={{ "--light-level": level / 100 } as CSSProperties} />;
  })}</g>;
}

function SimulationCoverageLayer({ step, floor, floors, placements, bindings }: {
  step: AutomationSimulationStep; floor: WorldFloor; floors: WorldFloor[];
  placements: WorldModel["placements"]; bindings: Binding[];
}) {
  if (step.binding == null || !(step.floors ?? (step.floor ? [step.floor] : [])).includes(floor.id)) return null;
  const sourcePose = placements[step.binding]; const pose = sourcePose && poseOnFloor(sourcePose, floors, floor.id);
  const binding = bindings.find((candidate) => candidate.id === step.binding);
  if (!pose || !binding) return null;
  const sensor = step.phase === "trigger" && spatialDeviceKind(binding) === "sensor";
  if (!sensor) return null;
  const footprint = coveragePolygon(pose, floor);
  if (!footprint.length) return null;
  return <path className="world-simulation-footprint sensor" d={`${footprint.map((point, index) => `${index ? "L" : "M"} ${point.x} ${point.y}`).join(" ")} Z`} />;
}

function MicrophoneMark({ device, pose, displayMode, connected, selected, onSelect, onDragStart }: {
  device: string; pose: MicrophonePose; displayMode: WorldDisplayMode; connected: boolean; selected: boolean;
  onSelect: () => void;
  onDragStart: (event: React.PointerEvent<SVGElement>, handle: MicrophoneDrag["handle"]) => void;
}) {
  const usb = microphoneUsbPoint(pose);
  const down = (event: React.PointerEvent<SVGElement>) => {
    if (displayMode === "edit") onDragStart(event, "move");
    else { event.stopPropagation(); onSelect(); }
  };
  return <g data-world-selection={selectionToken({ kind: "microphone", id: device })}
    className={`world-microphone-mark${selected ? " selected" : ""}${connected ? " connected" : " offline"}`}>
    <circle className="world-microphone-range" cx={pose.x} cy={pose.y} r={MICROPHONE_RANGE_METERS} />
    <line className="world-microphone-usb-axis" x1={pose.x} y1={pose.y} x2={usb.x} y2={usb.y} />
    <circle className="world-microphone-body" cx={pose.x} cy={pose.y} r=".27" onPointerDown={down} />
    <circle className="world-microphone-core" cx={pose.x} cy={pose.y} r=".08" onPointerDown={down} />
    <path className="world-microphone-slots" d={`M ${pose.x - .15} ${pose.y} A .15 .15 0 0 1 ${pose.x + .15} ${pose.y} M ${pose.x - .11} ${pose.y + .11} A .155 .155 0 0 0 ${pose.x + .11} ${pose.y + .11}`} />
    {displayMode === "edit" && <circle className="world-microphone-usb-handle" cx={usb.x} cy={usb.y} r=".15"
      onPointerDown={(event) => onDragStart(event, "usb")} />}
    <text className="world-microphone-usb-label" x={usb.x} y={usb.y - .21}>USB · 0°</text>
    <text className="world-device-label" x={pose.x + .34} y={pose.y - .3}>{device}</text>
    <text className="world-microphone-range-label" x={pose.x + .34} y={pose.y - .08}>{MICROPHONE_RANGE_METERS} m range</text>
  </g>;
}

function DeviceMark({ id, pose, floor, binding, displayMode, simulatedLevel, simulationActive, selected, onSelect, onDragStart }: {
  id: number; pose: DevicePose; floor: WorldFloor; binding?: Binding; displayMode: WorldDisplayMode;
  simulatedLevel?: number; simulationActive?: boolean;
  selected: boolean; onSelect: () => void;
  onDragStart: (event: React.PointerEvent<SVGElement>, handle: DeviceDrag["handle"]) => void;
}) {
  const r = pose.coverage.range; const cone = pose.coverage.kind === "cone"; const start = (pose.heading_deg - pose.coverage.beam_deg / 2) * Math.PI / 180; const end = (pose.heading_deg + pose.coverage.beam_deg / 2) * Math.PI / 180;
  const footprint = coveragePolygon(pose, floor);
  const clipped = footprint.length ? `${footprint.map((point, index) => `${index ? "L" : "M"} ${point.x} ${point.y}`).join(" ")} Z` : "";
  const heading = (cone ? pose.heading_deg : 0) * Math.PI / 180;
  const reach = { x: pose.x + Math.cos(heading) * r, y: pose.y + Math.sin(heading) * r };
  const kind = spatialDeviceKind(binding);
  const active = kind === "sensor" && (sensorActive(binding) || simulationActive === true);
  const level = kind === "light" ? simulatedLevel ?? lightLevel(binding) : 0;
  const down = (event: React.PointerEvent<SVGElement>) => {
    if (displayMode === "edit") onDragStart(event, "move");
    else { event.stopPropagation(); onSelect(); }
  };
  return <g data-world-selection={selectionToken({ kind: "binding", id })}
    className={`world-device-mark ${kind}${selected ? " selected" : ""}${active ? " active" : ""}${simulationActive ? " simulating" : ""}`}>
    {displayMode === "edit" && selected && r > 0 && clipped && <path d={clipped} className={`world-coverage ${kind}`} />}
    {displayMode === "edit" && selected && r > 0 && <>
      <line className="world-coverage-axis" x1={pose.x} y1={pose.y} x2={reach.x} y2={reach.y} />
      <circle className="world-coverage-handle range" cx={reach.x} cy={reach.y} r=".14" onPointerDown={(event) => onDragStart(event, "range")} />
      {cone && <>
        <circle className="world-coverage-handle edge" cx={pose.x + Math.cos(start) * r} cy={pose.y + Math.sin(start) * r} r=".12" onPointerDown={(event) => onDragStart(event, "edge")} />
        <circle className="world-coverage-handle edge" cx={pose.x + Math.cos(end) * r} cy={pose.y + Math.sin(end) * r} r=".12" onPointerDown={(event) => onDragStart(event, "edge")} />
      </>}
    </>}
    {kind === "light" ? <LightFixture pose={pose} color={lightColor(binding)} level={level} onPointerDown={down} />
      : kind === "sensor" ? <SensorFixture pose={pose} active={active} onPointerDown={down} />
      : <circle cx={pose.x} cy={pose.y} r=".18" className="world-device-dot other" onPointerDown={down} />}
    <title>{binding ? `${binding.name} · ${binding.state}` : `Device #${id}`}</title>
    <text x={pose.x + .25} y={pose.y - .2} className="world-device-label">{binding?.name ?? `#${id}`}</text>
  </g>;
}

function LightFixture({ pose, color, level, onPointerDown }: {
  pose: DevicePose; color: string; level: number; onPointerDown: (event: React.PointerEvent<SVGElement>) => void;
}) {
  const transform = `translate(${pose.x} ${pose.y}) rotate(${pose.heading_deg})`;
  const style = { "--fixture-color": color, "--fixture-level": level / 100 } as CSSProperties;
  if (pose.mount === "wall") return <g className={`world-light-fixture${level > 0 ? " on" : " off"}`} transform={transform} style={style} onPointerDown={onPointerDown}>
    <path className="fixture-body" d="M -.15 .09 L -.15 -.09 Q 0 -.25 .15 -.09 L .15 .09 Z" />
    <path className="fixture-ray" d="M -.18 .13 L -.28 .25 M 0 .14 L 0 .31 M .18 .13 L .28 .25" />
  </g>;
  if (pose.mount === "floor_lamp" || pose.mount === "tabletop" || pose.mount === "freestanding") return <g
    className={`world-light-fixture lamp${level > 0 ? " on" : " off"}`} transform={transform} style={style} onPointerDown={onPointerDown}>
    <path className="fixture-body" d="M -.16 -.04 L .16 -.04 L .1 .12 L -.1 .12 Z" />
    <line className="fixture-stand" x1="0" y1=".12" x2="0" y2=".27" /><line className="fixture-stand" x1="-.1" y1=".28" x2=".1" y2=".28" />
  </g>;
  return <g className={`world-light-fixture ceiling${level > 0 ? " on" : " off"}`} transform={transform} style={style} onPointerDown={onPointerDown}>
    <circle className="fixture-body" r=".16" /><path className="fixture-mark" d="M -.08 -.08 L .08 .08 M .08 -.08 L -.08 .08" />
    <circle className="fixture-halo" r=".23" />
  </g>;
}

function SensorFixture({ pose, active, onPointerDown }: {
  pose: DevicePose; active: boolean; onPointerDown: (event: React.PointerEvent<SVGElement>) => void;
}) {
  return <g className={`world-sensor-fixture${active ? " active" : ""}`}
    transform={`translate(${pose.x} ${pose.y}) rotate(${pose.heading_deg})`} onPointerDown={onPointerDown}>
    {active && <><circle className="sensor-pulse one" r=".24" /><circle className="sensor-pulse two" r=".24" /></>}
    <rect className="sensor-body" x="-.14" y="-.14" width=".28" height=".28" rx=".07" />
    <circle className="sensor-lens" cy="-.025" r=".052" />
    <path className="sensor-wave" d="M -.075 .075 Q 0 .14 .075 .075" />
  </g>;
}

function LiveHousePanel({ bindings, world, floor }: { bindings: Binding[]; world: WorldModel; floor: WorldFloor }) {
  const onFloor = Object.entries(world.placements).filter(([, pose]) => poseAppearsOnFloor(pose, floor.id))
    .map(([id]) => bindings.find((binding) => binding.id === Number(id))).filter((binding): binding is Binding => !!binding);
  const lights = onFloor.filter((binding) => spatialDeviceKind(binding) === "light");
  const sensors = onFloor.filter((binding) => spatialDeviceKind(binding) === "sensor");
  return <div className="world-live-panel">
    <h3>Live house</h3>
    <p className="world-live-summary"><span className="world-key light" />{lights.filter((binding) => lightLevel(binding) > 0).length} of {lights.length} lights on</p>
    <p className="world-live-summary"><span className="world-key sensor" />{sensors.filter(sensorActive).length} of {sensors.length} sensors active</p>
    <p className="hint">Light spread is current output, not maximum reach. Select a fixture for its reported state.</p>
    <div className="world-live-list">{onFloor.map((binding) => <div key={binding.id} className={spatialDeviceKind(binding)}>
      <span className={`world-key ${spatialDeviceKind(binding)}`} /><b>{binding.name}</b><small>{binding.state}</small>
    </div>)}</div>
  </div>;
}

function LightPowerControls({ binding, busy, onPower }: {
  binding?: Binding; busy: "on" | "off" | null; onPower: (command: "on" | "off") => void;
}) {
  const commands = new Set(binding?.commands.map((command) => command.name) ?? []);
  return <div className="world-power-controls" aria-label="Light power">
    <button className="act primary" disabled={!commands.has("on") || busy !== null} onClick={() => onPower("on")}>{busy === "on" ? "Turning on…" : "On"}</button>
    <button className="act" disabled={!commands.has("off") || busy !== null} onClick={() => onPower("off")}>{busy === "off" ? "Turning off…" : "Off"}</button>
  </div>;
}

function LiveDevicePanel({ binding, pose, powerBusy, onPower }: {
  binding?: Binding; pose: DevicePose; powerBusy: "on" | "off" | null; onPower: (command: "on" | "off") => void;
}) {
  const kind = spatialDeviceKind(binding);
  return <div className="world-live-panel">
    <h3>{binding?.name ?? "Placed device"}</h3>
    <p className="world-live-summary"><span className={`world-key ${kind}`} />{binding?.state ?? "No state reported"}</p>
    {kind === "light" && <LightPowerControls binding={binding} busy={powerBusy} onPower={onPower} />}
    {kind === "light" && <p className="hint">{Math.round(lightLevel(binding))}% output · {effectiveLightPose(pose, lightLevel(binding)).coverage.range.toFixed(1)}m current reach · {pose.coverage.range.toFixed(1)}m at full brightness</p>}
    {kind === "sensor" && <p className="hint">{sensorActive(binding) ? "Active now" : "Clear now"} · {pose.coverage.range.toFixed(1)}m configured detection reach</p>}
    <dl className="world-live-values">{Object.entries(binding?.values ?? {}).map(([key, value]) => <div key={key}><dt>{pretty(key)}</dt><dd>{String(value)}</dd></div>)}</dl>
  </div>;
}

function AutomationAnimationPane({ preview, step, playing, onStep, onPlaying, onClose }: {
  preview: SpatialPreview; step: number; playing: boolean; onStep: (step: number) => void;
  onPlaying: (playing: boolean) => void; onClose: () => void;
}) {
  const simulation = preview.simulation!;
  const current = simulation.steps[step];
  return <div className="world-animation-panel">
    <div className="world-animation-head"><div><span>Automation animation</span><b>{simulation.name}</b></div>
      <button className="act" title="Close animation" onClick={onClose}><X size={14} /></button></div>
    <div className="world-animation-controls">
      <button className="act" title="Restart" onClick={() => { onStep(0); onPlaying(true); }}><RotateCcw size={13} /></button>
      <button className="act primary" disabled={simulation.steps.length < 2} onClick={() => {
        if (!playing && step >= simulation.steps.length - 1) onStep(0);
        onPlaying(!playing);
      }}>{playing ? <Pause size={13} /> : <Play size={13} />}{playing ? "Pause" : "Play"}</button>
      <span>{simulation.steps.length ? `${step + 1} / ${simulation.steps.length}` : "No spatial steps"}</span>
    </div>
    {current && <div className={`world-animation-now ${current.phase} ${current.status}`}>
      <span>{current.phase}</span><strong>{current.summary}</strong>
      {!!current.effects?.length && <small>{current.effects.length} member light{current.effects.length === 1 ? "" : "s"} · {current.effects.map((effect) => effect.name).filter(Boolean).join(", ")}</small>}
      {typeof current.level_after === "number" && <small>{Math.round(current.level_before ?? 0)}% → {Math.round(current.level_after)}% · {current.effective_range_m?.toFixed(1) ?? "0.0"}m reach</small>}
      {!!current.reaches?.length && <small>Reaches {current.reaches.join(", ")}</small>}
      {current.status === "blocked" && <small>Not run: current conditions block this step.</small>}
    </div>}
    <ol className="world-animation-steps">{simulation.steps.map((item, index) => <li key={`${item.order}-${index}`}>
      <button className={`${index === step ? "on" : ""} ${item.phase} ${item.status}`} onClick={() => { onStep(index); onPlaying(false); }}>
        <i>{index + 1}</i><span><b>{item.phase}</b><small>{item.summary}</small></span>
      </button>
    </li>)}</ol>
    {preview.findings.length > 0 && <div className="world-animation-findings">{preview.findings.map((finding, index) =>
      <p key={index} className={finding.level}>{finding.message}</p>)}</div>}
    <p className="world-animation-note">No device commands are sent. The animation uses Core’s live condition result and projected world state.</p>
  </div>;
}
function FurnitureMark({ item, selected, onSelect, onRename }: { item: WorldFurniture; selected: boolean; onSelect: () => void; onRename: () => void }) {
  const art = furnitureArtKind(item.kind);
  const color = furnitureColor(item.kind, item.color);
  const labelY = item.depth / 2 + .22;
  const style = { "--openplan-color": color, "--openplan-stroke": selected ? "#3b82f6" : color } as CSSProperties;
  return <g className={selected ? "world-furniture selected" : "world-furniture"}
    data-world-selection={selectionToken({ kind: "furniture", id: item.id })}
    transform={`translate(${item.x} ${item.y}) rotate(${item.heading_deg})`}
    style={style}
    onPointerDown={(e) => { e.stopPropagation(); onSelect(); }} onDoubleClick={(e) => { e.stopPropagation(); onRename(); }}>
    <rect className="world-furniture-hit" x={-item.width / 2} y={-item.depth / 2} width={item.width} height={item.depth} />
    {art ? <OpenPlanFurniture kind={art} width={item.width} depth={item.depth} />
      : <rect className="world-furniture-fallback" x={-item.width / 2} y={-item.depth / 2} width={item.width} height={item.depth} rx={Math.min(.12, item.width / 8, item.depth / 8)} />}
    <text className="world-furniture-label art" transform={`rotate(${-item.heading_deg} 0 ${labelY})`}
      x="0" y={labelY}>{furnitureName(item.kind)}</text>
  </g>;
}
function Preview({ tool, start, end }: { tool: Tool; start: WorldPoint; end: WorldPoint }) {
  const box = norm(start, end); if (tool === "space" || tool === "stairs" || tool === "furniture" || tool === "column") return <rect className="world-preview" {...box} />;
  const horizontal = Math.abs(end.x-start.x) >= Math.abs(end.y-start.y); return <line className="world-preview" x1={start.x} y1={start.y} x2={horizontal ? end.x : start.x} y2={horizontal ? start.y : end.y} />;
}
const toolName = (tool: Tool) => ({ select:"Select", space:"Room", wall:"Wall", open:"Open", half_wall:"Half wall", door:"Door", window:"Window", archway:"Archway", stairs:"Stairs", furniture:"Furniture", column:"Column" })[tool];
const pretty = (value: string) => value.replaceAll("_", " ").replace(/\b\w/g, (letter) => letter.toUpperCase());
const isSensor = (binding: Binding) => binding.kind.includes("sensor") || binding.kind.includes("occupancy");
const isContact = (binding: Binding) => binding.kind === "contact"
  || binding.states.some((state) => state.key === "closed" || state.key === "open");
const contactClosed = (binding?: Binding) => {
  if (typeof binding?.values.closed === "boolean") return binding.values.closed;
  if (typeof binding?.values.open === "boolean") return !binding.values.open;
  return undefined;
};
const isSpatial = (binding: Binding) => binding.kind.includes("light") || isSensor(binding);
const length = (b: WorldBoundary) => Math.hypot(b.end.x-b.start.x, b.end.y-b.start.y);
const center = (points: WorldPoint[]) => {
  if (!points.length) return undefined;
  const sum = points.reduce((a, p) => ({ x: a.x + p.x, y: a.y + p.y }), { x: 0, y: 0 });
  return { x: sum.x / points.length, y: sum.y / points.length };
};
const midpoint = (a: WorldPoint, b: WorldPoint) => ({ x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 });
const clamp = (value: number, minimum: number, maximum: number) => maximum < minimum
  ? minimum : Math.max(minimum, Math.min(maximum, value));
function shiftedWithin(points: WorldPoint[], dx: number, dy: number, width: number, depth: number): WorldPoint[] {
  if (!points.length) return points;
  const minX = Math.min(...points.map((point) => point.x)); const maxX = Math.max(...points.map((point) => point.x));
  const minY = Math.min(...points.map((point) => point.y)); const maxY = Math.max(...points.map((point) => point.y));
  const shiftX = clamp(dx, -minX, width - maxX); const shiftY = clamp(dy, -minY, depth - maxY);
  return points.map((point) => ({ x: point.x + shiftX, y: point.y + shiftY }));
}
const selectionToken = (selection: Exclude<Selection, null>) => JSON.stringify(selection);
function parseSelectionToken(value: string): Exclude<Selection, null> | null {
  try {
    const parsed = JSON.parse(value) as Record<string, unknown>;
    const kind = parsed.kind;
    if (kind === "background") return { kind: "background" };
    if (kind === "binding") return typeof parsed.id === "number" ? { kind, id: parsed.id } : null;
    if (kind === "opening") return typeof parsed.boundary === "string" && typeof parsed.id === "string"
      ? { kind, boundary: parsed.boundary, id: parsed.id } : null;
    const kinds = ["space", "boundary", "connector", "furniture", "column", "guide",
      "measurement", "annotation", "text", "entourage", "microphone"] as const;
    return typeof parsed.id === "string" && kinds.some((candidate) => candidate === kind)
      ? { kind: kind as typeof kinds[number], id: parsed.id } : null;
  } catch { return null; }
}
function nearestBoundary(floor: WorldFloor, point: WorldPoint) { return floor.boundaries.map((boundary) => ({ boundary, distance: segmentDistance(boundary, point) })).filter((item) => item.distance < .35).sort((a,b) => a.distance-b.distance)[0]?.boundary; }
function segmentDistance(boundary: WorldBoundary, point: WorldPoint) { const dx=boundary.end.x-boundary.start.x, dy=boundary.end.y-boundary.start.y; const t=Math.max(0,Math.min(1,((point.x-boundary.start.x)*dx+(point.y-boundary.start.y)*dy)/(dx*dx+dy*dy))); return Math.hypot(point.x-(boundary.start.x+t*dx),point.y-(boundary.start.y+t*dy)); }
function distanceAlong(boundary: WorldBoundary, point: WorldPoint) { const dx=boundary.end.x-boundary.start.x, dy=boundary.end.y-boundary.start.y; const l=length(boundary); return Math.max(0,Math.min(l,((point.x-boundary.start.x)*dx+(point.y-boundary.start.y)*dy)/l)); }
