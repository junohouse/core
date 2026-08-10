import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Download, MapPin, Save, Trash2, Upload } from "lucide-react";
import { toast } from "sonner";
import { api, type Binding, type DevicePose, type Project, type WorldBoundary, type WorldFloor,
  type WorldFurniture, type WorldModel, type WorldPoint, type WorldSpace } from "../../api";

type Tool = "select" | "space" | "wall" | "open" | "half_wall" | "door" | "window" | "archway" | "stairs" | "furniture";
type Selection = { kind: "space"; id: string } | { kind: "boundary"; id: string }
  | { kind: "binding"; id: number } | { kind: "connector"; id: string }
  | { kind: "furniture"; id: string } | null;

const GRID = 0.25;
const uid = (kind: string) => `${kind}-${Math.random().toString(36).slice(2, 8)}`;
const snap = (n: number) => Math.round(n / GRID) * GRID;
const norm = (a: WorldPoint, b: WorldPoint) => ({ x: Math.min(a.x, b.x), y: Math.min(a.y, b.y),
  w: Math.abs(a.x - b.x), h: Math.abs(a.y - b.y) });
const defaultFloor = (n: number): WorldFloor => ({
  id: uid("floor"), name: n === 1 ? "Ground floor" : `Floor ${n}`, elevation: (n - 1) * 2.8,
  width: 12, depth: 9, ceiling_height: 2.6, spaces: [], boundaries: [], connectors: [], furniture: [],
});

/** The floor-plan authoring surface. It is intentionally a direct wall/space editor, rather
 * than a tiny CAD clone: an installer can sketch a floor and accurately place the things that
 * decide whether an automation reaches a person. */
export function WorldModelPage({ project }: { project: Project }) {
  const [world, setWorld] = useState<WorldModel | null>(null);
  const [floorId, setFloorId] = useState<string | null>(null);
  const [tool, setTool] = useState<Tool>("select");
  const [selection, setSelection] = useState<Selection>(null);
  const [placing, setPlacing] = useState<number | null>(null);
  const [start, setStart] = useState<WorldPoint | null>(null);
  const [preview, setPreview] = useState<WorldPoint | null>(null);
  const file = useRef<HTMLInputElement>(null);

  useEffect(() => {
    let active = true;
    api.world().then((next) => {
      if (!active) return;
      setWorld(next); setFloorId(next.floors[0]?.id ?? null);
    }).catch((error) => toast.error(String(error)));
    return () => { active = false; };
  }, []);

  const floor = world?.floors.find((f) => f.id === floorId) ?? null;
  const bindings = useMemo(() => project.devices.flatMap((d) => d.bindings)
    .filter((b) => isSpatial(b)), [project]);
  const update = (change: (current: WorldModel) => WorldModel) => setWorld((current) =>
    current ? change(current) : current);
  const changeFloor = (change: (current: WorldFloor) => WorldFloor) => update((current) => ({
    ...current, floors: current.floors.map((f) => f.id === floorId ? change(f) : f),
  }));

  const deleteSelection = useCallback(() => {
    if (!selection) return;
    if (selection.kind === "binding") {
      update((current) => {
        const placements = { ...current.placements };
        delete placements[selection.id];
        return { ...current, placements };
      });
    } else {
      update((current) => ({ ...current, floors: current.floors.map((candidate) => {
        if (candidate.id !== floorId) return candidate;
        if (selection.kind === "space") return { ...candidate, spaces: candidate.spaces.filter((item) => item.id !== selection.id) };
        if (selection.kind === "boundary") return { ...candidate, boundaries: candidate.boundaries.filter((item) => item.id !== selection.id) };
        if (selection.kind === "connector") return { ...candidate, connectors: candidate.connectors.filter((item) => item.id !== selection.id) };
        return { ...candidate, furniture: candidate.furniture.filter((item) => item.id !== selection.id) };
      }) }));
    }
    setSelection(null); setPlacing(null); setStart(null); setPreview(null);
    toast.message("Removed from this draft");
  }, [floorId, selection]);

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

  async function save() {
    if (!world) return;
    const r = await api.saveWorld(world);
    if (r.error) { toast.error(r.problems?.join(" · ") || r.error); return; }
    if (r.unplaced?.length) toast.message(`${r.unplaced.length} removed device placement${r.unplaced.length === 1 ? "" : "s"}.`);
    toast.success("World model saved");
  }

  function addFloor() {
    update((current) => {
      const added = defaultFloor(current.floors.length + 1);
      setFloorId(added.id); setSelection(null);
      return { ...current, floors: [...current.floors, added] };
    });
  }

  function point(event: React.PointerEvent<SVGSVGElement>): WorldPoint {
    const r = event.currentTarget.getBoundingClientRect();
    return { x: snap(((event.clientX - r.left) / r.width) * (floor?.width ?? 1)),
      y: snap(((event.clientY - r.top) / r.height) * (floor?.depth ?? 1)) };
  }

  function begin(event: React.PointerEvent<SVGSVGElement>) {
    if (!floor) return;
    const at = point(event);
    if (placing !== null) { place(placing, at); return; }
    if (["space", "wall", "open", "half_wall", "stairs", "furniture"].includes(tool)) {
      setStart(at); setPreview(at);
    }
  }

  function finish(event: React.PointerEvent<SVGSVGElement>) {
    if (!floor || !start) {
      if (floor && ["door", "window", "archway"].includes(tool)) addOpening(point(event));
      return;
    }
    const end = point(event); const box = norm(start, end);
    if (tool === "space" && box.w >= 1 && box.h >= 1) {
      const space: WorldSpace = { id: uid("space"), name: "New space", points: [
        { x: box.x, y: box.y }, { x: box.x + box.w, y: box.y },
        { x: box.x + box.w, y: box.y + box.h }, { x: box.x, y: box.y + box.h },
      ] };
      changeFloor((f) => ({ ...f, spaces: [...f.spaces, space] })); setSelection({ kind: "space", id: space.id });
    } else if (["wall", "open", "half_wall"].includes(tool)) {
      const horizontal = Math.abs(end.x - start.x) >= Math.abs(end.y - start.y);
      const wall: WorldBoundary = { id: uid("boundary"), start,
        end: horizontal ? { x: end.x, y: start.y } : { x: start.x, y: end.y },
        kind: tool === "wall" ? "wall" : tool === "open" ? "open" : "half_wall",
        height: tool === "half_wall" ? 1.1 : 0, openings: [] };
      if (length(wall) >= 0.25) {
        changeFloor((f) => ({ ...f, boundaries: [...f.boundaries, wall] }));
        setSelection({ kind: "boundary", id: wall.id });
      }
    } else if (tool === "stairs" && box.w >= 0.5 && box.h >= 0.5) {
      const target = world?.floors.find((f) => f.id !== floor.id)?.id;
      const connector = { id: uid("stairs"), kind: "stairs" as const, rect: box,
        ...(target ? { to_floor: target } : {}) };
      changeFloor((f) => ({ ...f, connectors: [...f.connectors, connector] }));
      setSelection({ kind: "connector", id: connector.id });
    } else if (tool === "furniture" && box.w >= 0.25 && box.h >= 0.25) {
      const item: WorldFurniture = { id: uid("furniture"), kind: "Furniture", x: box.x + box.w / 2,
        y: box.y + box.h / 2, width: box.w, depth: box.h, height: 0.8, heading_deg: 0 };
      changeFloor((f) => ({ ...f, furniture: [...f.furniture, item] }));
      setSelection({ kind: "furniture", id: item.id });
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
    const opening = { id: uid(kind), kind, width: Math.min(width, segment),
      at: Math.max(0, Math.min(segment - Math.min(width, segment), along - width / 2)) };
    changeFloor((f) => ({ ...f, boundaries: f.boundaries.map((b) => b.id === boundary.id
      ? { ...b, openings: [...b.openings, opening] } : b) }));
    setSelection({ kind: "boundary", id: boundary.id });
  }

  function place(binding: number, at: WorldPoint) {
    if (!floor) return;
    const b = bindings.find((candidate) => candidate.id === binding);
    const sensor = !!b && isSensor(b);
    const pose: DevicePose = { floor_id: floor.id, x: at.x, y: at.y,
      height: sensor ? 2.2 : 2.4, heading_deg: 0,
      coverage: { kind: sensor ? "cone" : "omni", range: sensor ? 5 : 4, beam_deg: sensor ? 110 : 100 } };
    update((current) => ({ ...current, placements: { ...current.placements, [binding]: pose } }));
    setPlacing(null); setSelection({ kind: "binding", id: binding });
  }

  function changePose(id: number, patch: Partial<DevicePose>) {
    update((current) => ({ ...current, placements: {
      ...current.placements, [id]: { ...current.placements[id], ...patch },
    } }));
  }

  async function importFile(input: HTMLInputElement) {
    const selected = input.files?.[0]; input.value = "";
    if (!selected) return;
    try {
      const parsed = JSON.parse(await selected.text());
      const r = await api.importWorld(parsed);
      if (r.error) { toast.error(r.problems?.join(" · ") || r.error); return; }
      const fresh = await api.world(); setWorld(fresh); setFloorId(fresh.floors[0]?.id ?? null);
      toast.success(r.report?.join(" ") || "World model imported");
    } catch (error) { toast.error(`${selected.name}: ${String(error)}`); }
  }

  function exportWorld() {
    if (!world) return;
    const blob = new Blob([JSON.stringify(world, null, 2)], { type: "application/json" });
    const a = document.createElement("a"); a.href = URL.createObjectURL(blob); a.download = "juno-world-model.json";
    a.click(); URL.revokeObjectURL(a.href);
  }

  function clearFloor() {
    if (!floor) return;
    if (!window.confirm(`Clear walls, spaces, stairs, and placed devices from ${floor.name}?`)) return;
    update((current) => {
      const placements = Object.fromEntries(Object.entries(current.placements)
        .filter(([, pose]) => pose.floor_id !== floor.id));
      return { ...current, placements, floors: current.floors.map((candidate) => candidate.id === floor.id
        ? { ...candidate, spaces: [], boundaries: [], connectors: [], furniture: [] } : candidate) };
    });
    setSelection(null); setPlacing(null); setStart(null); setPreview(null);
    toast.message(`${floor.name} cleared. Save when ready.`);
  }

  if (!world) return <div className="pane"><p className="empty">Loading world model…</p></div>;
  const selectedSpace = selection?.kind === "space" ? floor?.spaces.find((s) => s.id === selection.id) : undefined;
  const selectedBoundary = selection?.kind === "boundary" ? floor?.boundaries.find((b) => b.id === selection.id) : undefined;
  const selectedPose = selection?.kind === "binding" ? world.placements[selection.id] : undefined;
  const selectedConnector = selection?.kind === "connector" ? floor?.connectors.find((c) => c.id === selection.id) : undefined;
  const selectedFurniture = selection?.kind === "furniture" ? floor?.furniture.find((item) => item.id === selection.id) : undefined;

  return <div className="world-page">
    <aside className="world-floors">
      <div className="panel-head"><span className="panel-title">Floors</span><span className="grow" />
        <button onClick={addFloor}>+ Floor</button></div>
      {world.floors.map((f) => <button key={f.id} className={f.id === floorId ? "on" : ""}
        onClick={() => { setFloorId(f.id); setSelection(null); setPlacing(null); }}>{f.name}<small>{f.elevation.toFixed(1)}m</small></button>)}
      {world.floors.length === 0 && <p className="hint">Add the first floor, then draw walls and named spaces.</p>}
      <div className="world-actions">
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
          {(["select", "space", "wall", "open", "half_wall", "door", "window", "archway", "stairs", "furniture"] as Tool[]).map((name) =>
            <button key={name} className={tool === name ? "on" : ""} onClick={() => { setTool(name); setStart(null); }}>
              {toolName(name)}
            </button>)}
          {placing !== null && <span className="world-place">Click the plan to place {bindings.find((b) => b.id === placing)?.name}</span>}
        </div>
        <svg className="world-canvas" viewBox={`0 0 ${floor.width} ${floor.depth}`} onPointerDown={begin}
             onPointerMove={(e) => start && setPreview(point(e))} onPointerUp={finish}>
          <defs><pattern id="world-grid" width="0.25" height="0.25" patternUnits="userSpaceOnUse"><path d="M .25 0 L 0 0 0 .25" fill="none" stroke="#ffffff" strokeOpacity=".08" strokeWidth=".01" /></pattern></defs>
          <rect width={floor.width} height={floor.depth} fill="url(#world-grid)" />
          {floor.spaces.map((space) => <polygon key={space.id} className={selectedSpace?.id === space.id ? "world-space selected" : "world-space"}
            points={space.points.map((p) => `${p.x},${p.y}`).join(" ")} onPointerDown={(e) => { e.stopPropagation(); setSelection({ kind: "space", id: space.id }); }} />)}
          {floor.spaces.map((space) => { const c = centre(space.points); return c && <text key={`${space.id}-label`} x={c.x} y={c.y} className="world-label">{space.name}</text>; })}
          {floor.furniture.map((item) => <FurnitureMark key={item.id} item={item} selected={selectedFurniture?.id === item.id}
            onSelect={() => setSelection({ kind: "furniture", id: item.id })} />)}
          {floor.boundaries.map((boundary) => <g key={boundary.id} onPointerDown={(e) => { e.stopPropagation(); setSelection({ kind: "boundary", id: boundary.id }); }}>
            <line className={`world-boundary ${boundary.kind} ${selectedBoundary?.id === boundary.id ? "selected" : ""}`} x1={boundary.start.x} y1={boundary.start.y} x2={boundary.end.x} y2={boundary.end.y} />
            {boundary.openings.map((opening) => <OpeningMark key={opening.id} boundary={boundary} at={opening.at} width={opening.width} kind={opening.kind} />)}
          </g>)}
          {floor.connectors.map((connector) => <rect key={connector.id} className={selectedConnector?.id === connector.id ? "world-connector selected" : "world-connector"}
            {...connector.rect} onPointerDown={(e) => { e.stopPropagation(); setSelection({ kind: "connector", id: connector.id }); }} />)}
          {Object.entries(world.placements).filter(([, pose]) => pose.floor_id === floor.id).map(([raw, pose]) => <DeviceMark key={raw} id={Number(raw)} pose={pose}
            selected={selection?.kind === "binding" && selection.id === Number(raw)} onSelect={() => setSelection({ kind: "binding", id: Number(raw) })} />)}
          {start && preview && <Preview tool={tool} start={start} end={preview} />}
        </svg>
        <p className="world-hint">Grid: 25 cm · draw walls and named spaces first · use an Open boundary to separate an open-plan area without blocking coverage.</p>
      </> : <div className="world-blank"><MapPin size={26} /><h2>Draw the house Juno operates</h2><p>Add a floor to model rooms, barriers, lights and sensors.</p><button className="act primary" onClick={addFloor}>Add first floor</button></div>}
    </main>
    <aside className="world-details">
      <div className="panel-head"><span className="panel-title">{selection ? "Properties" : "Place devices"}</span>
        {selection && <button className="act world-delete" title="Remove selected item (Backspace)" onClick={deleteSelection}><Trash2 size={14} /> Remove</button>}
      </div>
      {selectedSpace && <SpaceProperties space={selectedSpace} rooms={project.rooms} onChange={(patch) => changeFloor((f) => ({ ...f, spaces: f.spaces.map((s) => s.id === selectedSpace.id ? { ...s, ...patch } : s) }))} />}
      {selectedBoundary && <BoundaryProperties boundary={selectedBoundary} onChange={(patch) => changeFloor((f) => ({ ...f, boundaries: f.boundaries.map((b) => b.id === selectedBoundary.id ? { ...b, ...patch } : b) }))} />}
      {selectedConnector && <ConnectorProperties connector={selectedConnector} floors={world.floors} onChange={(patch) => changeFloor((f) => ({ ...f, connectors: f.connectors.map((c) => c.id === selectedConnector.id ? { ...c, ...patch } : c) }))} />}
      {selectedFurniture && <FurnitureProperties item={selectedFurniture} onChange={(patch) => changeFloor((f) => ({ ...f, furniture: f.furniture.map((candidate) => candidate.id === selectedFurniture.id ? { ...candidate, ...patch } : candidate) }))} />}
      {selectedPose && selection?.kind === "binding" && <PoseProperties binding={bindings.find((b) => b.id === selection.id)} pose={selectedPose} onChange={(patch) => changePose(selection.id, patch)} onMove={() => setPlacing(selection.id)} />}
      {!selection && <DevicePalette bindings={bindings} world={world} floor={floor} onPlace={(id) => { setPlacing(id); setTool("select"); }} />}
    </aside>
  </div>;
}

function DevicePalette({ bindings, world, floor, onPlace }: { bindings: Binding[]; world: WorldModel; floor: WorldFloor | null; onPlace: (id: number) => void }) {
  return <div className="world-device-list">{bindings.map((binding) => {
    const pose = world.placements[binding.id];
    return <div key={binding.id} className="world-device"><span><b>{binding.name}</b><small>{binding.kind}{pose ? ` · ${pose.floor_id === floor?.id ? "on this floor" : "placed"}` : " · unplaced"}</small></span><button className="act" onClick={() => onPlace(binding.id)}>{pose ? "Move" : "Place"}</button></div>;
  })}{bindings.length === 0 && <p className="hint">Add lights or sensors to place them on the model.</p>}</div>;
}

function SpaceProperties({ space, rooms, onChange }: { space: WorldSpace; rooms: Project["rooms"]; onChange: (patch: Partial<WorldSpace>) => void }) {
  return <div className="world-form"><label>Name<input value={space.name} onChange={(e) => onChange({ name: e.target.value })} /></label><label>Juno room<select value={space.room_id ?? ""} onChange={(e) => onChange({ room_id: e.target.value ? Number(e.target.value) : undefined })}><option value="">Not linked</option>{rooms.map((room) => <option key={room.id} value={room.id}>{room.title}</option>)}</select></label><p className="hint">A space can stay unlinked for halls, landings and physical areas with no devices.</p></div>;
}
function BoundaryProperties({ boundary, onChange }: { boundary: WorldBoundary; onChange: (patch: Partial<WorldBoundary>) => void }) {
  return <div className="world-form"><label>Boundary<select value={boundary.kind} onChange={(e) => onChange({ kind: e.target.value as WorldBoundary["kind"] })}><option value="wall">Wall</option><option value="half_wall">Half wall</option><option value="open">Open boundary</option></select></label>{boundary.kind === "half_wall" && <label>Height (m)<input type="number" min="0.4" max="2.6" step="0.1" value={boundary.height} onChange={(e) => onChange({ height: Number(e.target.value) })} /></label>}<p className="hint">Full walls block coverage. Open boundaries do not; half walls block rays below their height.</p></div>;
}
function ConnectorProperties({ connector, floors, onChange }: { connector: WorldFloor["connectors"][number]; floors: WorldFloor[]; onChange: (patch: Partial<WorldFloor["connectors"][number]>) => void }) {
  return <div className="world-form"><label>Type<select value={connector.kind} onChange={(e) => onChange({ kind: e.target.value as typeof connector.kind })}><option value="stairs">Stairs</option><option value="void">Void</option><option value="double_height">Double height</option></select></label><label>Connects to<select value={connector.to_floor ?? ""} onChange={(e) => onChange({ to_floor: e.target.value || undefined })}><option value="">Not linked yet</option>{floors.map((f) => <option key={f.id} value={f.id}>{f.name}</option>)}</select></label></div>;
}
function FurnitureProperties({ item, onChange }: { item: WorldFurniture; onChange: (patch: Partial<WorldFurniture>) => void }) {
  return <div className="world-form"><h3>Furniture</h3><label>Type / name<input value={item.kind} onChange={(e) => onChange({ kind: e.target.value })} /></label><label>Width (m)<input type="number" min="0.1" max="20" step="0.05" value={item.width} onChange={(e) => onChange({ width: Number(e.target.value) })} /></label><label>Depth (m)<input type="number" min="0.1" max="20" step="0.05" value={item.depth} onChange={(e) => onChange({ depth: Number(e.target.value) })} /></label><label>Height (m)<input type="number" min="0" max="8" step="0.05" value={item.height} onChange={(e) => onChange({ height: Number(e.target.value) })} /></label><label>Heading (degrees)<input type="number" min="-360" max="360" step="5" value={item.heading_deg} onChange={(e) => onChange({ heading_deg: Number(e.target.value) })} /></label><p className="hint">Furniture is retained as physical context for reviews and house questions. It does not yet behave like a structural wall.</p></div>;
}
function PoseProperties({ binding, pose, onChange, onMove }: { binding?: Binding; pose: DevicePose; onChange: (patch: Partial<DevicePose>) => void; onMove: () => void }) {
  const coverage = pose.coverage;
  return <div className="world-form"><h3>{binding?.name ?? "Placed device"}</h3><button className="act" onClick={onMove}>Move on plan</button><label>Height (m)<input type="number" min="0" max="8" step="0.1" value={pose.height} onChange={(e) => onChange({ height: Number(e.target.value) })} /></label><label>Coverage<select value={coverage.kind} onChange={(e) => onChange({ coverage: { ...coverage, kind: e.target.value as "omni" | "cone" } })}><option value="omni">All directions</option><option value="cone">Pointed cone</option></select></label><label>Reach (m)<input type="number" min="0" max="80" step="0.25" value={coverage.range} onChange={(e) => onChange({ coverage: { ...coverage, range: Number(e.target.value) } })} /></label>{coverage.kind === "cone" && <><label>Heading (degrees)<input type="number" min="-360" max="360" step="5" value={pose.heading_deg} onChange={(e) => onChange({ heading_deg: Number(e.target.value) })} /></label><label>Beam angle<input type="number" min="1" max="360" step="5" value={coverage.beam_deg} onChange={(e) => onChange({ coverage: { ...coverage, beam_deg: Number(e.target.value) } })} /></label></>}<p className="hint">The blue area is what Core uses for spatial questions and automation previews.</p></div>;
}

function OpeningMark({ boundary, at, width, kind }: { boundary: WorldBoundary; at: number; width: number; kind: string }) {
  const len = length(boundary); const dx = (boundary.end.x - boundary.start.x) / len; const dy = (boundary.end.y - boundary.start.y) / len;
  return <line className={`world-opening ${kind}`} x1={boundary.start.x + dx * at} y1={boundary.start.y + dy * at} x2={boundary.start.x + dx * (at + width)} y2={boundary.start.y + dy * (at + width)} />;
}
function DeviceMark({ id, pose, selected, onSelect }: { id: number; pose: DevicePose; selected: boolean; onSelect: () => void }) {
  const r = pose.coverage.range; const cone = pose.coverage.kind === "cone"; const start = (pose.heading_deg - pose.coverage.beam_deg / 2) * Math.PI / 180; const end = (pose.heading_deg + pose.coverage.beam_deg / 2) * Math.PI / 180;
  const arc = cone ? `M ${pose.x} ${pose.y} L ${pose.x + Math.cos(start) * r} ${pose.y + Math.sin(start) * r} A ${r} ${r} 0 ${pose.coverage.beam_deg > 180 ? 1 : 0} 1 ${pose.x + Math.cos(end) * r} ${pose.y + Math.sin(end) * r} Z` : "";
  return <g onPointerDown={(e) => { e.stopPropagation(); onSelect(); }}><>{r > 0 && (cone ? <path d={arc} className="world-coverage" /> : <circle cx={pose.x} cy={pose.y} r={r} className="world-coverage" />)}</><circle cx={pose.x} cy={pose.y} r=".18" className={selected ? "world-device-dot selected" : "world-device-dot"} /><text x={pose.x + .25} y={pose.y - .2} className="world-device-label">#{id}</text></g>;
}
function FurnitureMark({ item, selected, onSelect }: { item: WorldFurniture; selected: boolean; onSelect: () => void }) {
  return <g className={selected ? "world-furniture selected" : "world-furniture"}
    transform={`translate(${item.x} ${item.y}) rotate(${item.heading_deg})`}
    onPointerDown={(e) => { e.stopPropagation(); onSelect(); }}>
    <rect x={-item.width / 2} y={-item.depth / 2} width={item.width} height={item.depth} rx={Math.min(.12, item.width / 8, item.depth / 8)} />
    <path className="world-furniture-heading" d={`M 0 ${-item.depth / 2 + .08} L .12 ${-item.depth / 2 + .25} L -.12 ${-item.depth / 2 + .25} Z`} />
    <text transform={`rotate(${-item.heading_deg})`} x="0" y=".1">{pretty(item.kind)}</text>
  </g>;
}
function Preview({ tool, start, end }: { tool: Tool; start: WorldPoint; end: WorldPoint }) {
  const box = norm(start, end); if (tool === "space" || tool === "stairs" || tool === "furniture") return <rect className="world-preview" {...box} />;
  const horizontal = Math.abs(end.x-start.x) >= Math.abs(end.y-start.y); return <line className="world-preview" x1={start.x} y1={start.y} x2={horizontal ? end.x : start.x} y2={horizontal ? start.y : end.y} />;
}
const toolName = (tool: Tool) => ({ select:"Select", space:"Space", wall:"Wall", open:"Open", half_wall:"Half wall", door:"Door", window:"Window", archway:"Archway", stairs:"Stairs", furniture:"Furniture" })[tool];
const pretty = (value: string) => value.replaceAll("_", " ").replace(/\b\w/g, (letter) => letter.toUpperCase());
const isSensor = (binding: Binding) => binding.kind.includes("sensor") || binding.kind.includes("occupancy");
const isSpatial = (binding: Binding) => binding.kind.includes("light") || isSensor(binding);
const length = (b: WorldBoundary) => Math.hypot(b.end.x-b.start.x, b.end.y-b.start.y);
const centre = (points: WorldPoint[]) => {
  if (!points.length) return undefined;
  const sum = points.reduce((a, p) => ({ x: a.x + p.x, y: a.y + p.y }), { x: 0, y: 0 });
  return { x: sum.x / points.length, y: sum.y / points.length };
};
function nearestBoundary(floor: WorldFloor, point: WorldPoint) { return floor.boundaries.map((boundary) => ({ boundary, distance: segmentDistance(boundary, point) })).filter((item) => item.distance < .35).sort((a,b) => a.distance-b.distance)[0]?.boundary; }
function segmentDistance(boundary: WorldBoundary, point: WorldPoint) { const dx=boundary.end.x-boundary.start.x, dy=boundary.end.y-boundary.start.y; const t=Math.max(0,Math.min(1,((point.x-boundary.start.x)*dx+(point.y-boundary.start.y)*dy)/(dx*dx+dy*dy))); return Math.hypot(point.x-(boundary.start.x+t*dx),point.y-(boundary.start.y+t*dy)); }
function distanceAlong(boundary: WorldBoundary, point: WorldPoint) { const dx=boundary.end.x-boundary.start.x, dy=boundary.end.y-boundary.start.y; const l=length(boundary); return Math.max(0,Math.min(l,((point.x-boundary.start.x)*dx+(point.y-boundary.start.y)*dy)/l)); }
