import { useEffect, useMemo, useState } from "react";
import { Pause, Play } from "lucide-react";
import type { HouseSnapshot, Project, WorldModel } from "../../api";
import { snapshotChanges } from "./evaluate";

export function WorldDiff({ project, world, before, after }: {
  project: Project;
  world: WorldModel | null;
  before: HouseSnapshot;
  after: HouseSnapshot;
}) {
  const [frame, setFrame] = useState<"before" | "after">("before");
  const [playing, setPlaying] = useState(true);
  const [floorId, setFloorId] = useState(world?.floors[0]?.id ?? "");
  const changes = useMemo(() => snapshotChanges(before, after), [before, after]);
  const changed = useMemo(() => new Set(changes.map((change) => change.id)), [changes]);
  const snapshot = frame === "before" ? before : after;

  useEffect(() => {
    if (!world?.floors.some((floor) => floor.id === floorId)) setFloorId(world?.floors[0]?.id ?? "");
  }, [floorId, world]);
  useEffect(() => {
    if (!playing) return;
    const timer = window.setInterval(() => setFrame((current) => current === "before" ? "after" : "before"), 1350);
    return () => window.clearInterval(timer);
  }, [playing]);

  const floor = world?.floors.find((candidate) => candidate.id === floorId) ?? world?.floors[0];
  const devices = new Map(snapshot.rooms.flatMap((room) => room.devices.map((device) => [device.id, device])));
  const roomStates = new Map(snapshot.rooms.map((room) => [room.id,
    room.devices.some((device) => device.kind.includes("light") && device.active)]));
  const bindings = project.devices.flatMap((device) => device.bindings);

  return <section className="ai-world card">
    <div className="ai-world-head">
      <div>
        <span className={`ai-world-frame ${frame}`}>{frame}</span>
        <b>{frame === "before" ? "Starting world" : "World after AI"}</b>
      </div>
      <div className="ai-world-controls">
        {world && world.floors.length > 1 && <select aria-label="Floor" value={floor?.id ?? ""}
          onChange={(event) => setFloorId(event.target.value)}>
          {world.floors.map((candidate) => <option key={candidate.id} value={candidate.id}>{candidate.name}</option>)}
        </select>}
        <button className={`act quiet ${frame === "before" ? "on" : ""}`} onClick={() => { setPlaying(false); setFrame("before"); }}>Before</button>
        <button className={`act quiet ${frame === "after" ? "on" : ""}`} onClick={() => { setPlaying(false); setFrame("after"); }}>After</button>
        <button className="icon-btn" title={playing ? "Pause animation" : "Play animation"}
          onClick={() => setPlaying((current) => !current)}>{playing ? <Pause size={15} /> : <Play size={15} />}</button>
      </div>
    </div>

    {floor ? <div className={`ai-world-stage ${frame}`}>
      <svg viewBox={`0 0 ${floor.width} ${floor.depth}`} role="img"
        aria-label={`${floor.name}, ${frame} the AI response`} preserveAspectRatio="xMidYMid meet">
        <rect className="ai-world-ground" width={floor.width} height={floor.depth} />
        {floor.spaces.map((space) => {
          const on = space.room_id != null && roomStates.get(space.room_id) === true;
          const centre = space.points.reduce((sum, point) => ({ x: sum.x + point.x, y: sum.y + point.y }), { x: 0, y: 0 });
          const n = Math.max(space.points.length, 1);
          return <g key={space.id} className={`ai-world-space${on ? " on" : ""}`}>
            <polygon points={space.points.map((point) => `${point.x},${point.y}`).join(" ")} />
            <text x={centre.x / n} y={centre.y / n}>{space.name}</text>
          </g>;
        })}
        {floor.boundaries.map((wall) => <line key={wall.id} className={`ai-world-wall ${wall.kind}`}
          x1={wall.start.x} y1={wall.start.y} x2={wall.end.x} y2={wall.end.y} />)}
        {bindings.flatMap((binding) => {
          const pose = world?.placements[String(binding.id)];
          if (!pose || (pose.floor_id !== floor.id && !pose.additional_floor_ids?.includes(floor.id))) return [];
          const device = devices.get(binding.id);
          if (!device || (!binding.kind.includes("light") && !binding.kind.includes("sensor"))) return [];
          const isLight = binding.kind.includes("light");
          return <g key={binding.id} transform={`translate(${pose.x} ${pose.y})`}
            className={`ai-world-device ${isLight ? "light" : "sensor"}${device.active ? " on" : ""}${changed.has(binding.id) ? " changed" : ""}`}>
            {isLight && device.active && <circle className="glow" r={Math.max(.25, Math.min(1.2, pose.coverage.range * .2))} />}
            <circle className="mark" r=".13" />
            {changed.has(binding.id) && <circle className="pulse" r=".23" />}
          </g>;
        })}
      </svg>
      <span className="ai-world-floor">{floor.name}</span>
    </div> : <div className="ai-world-empty">Draw and place devices in World Model to see the floor-plan animation.</div>}

    <div className="ai-world-changes">
      {changes.length === 0 ? <span>No device changes</span> : changes.map((change) =>
        <span key={change.id}><b>{change.room} · {change.name}</b>{change.before} → {change.after}</span>)}
    </div>
  </section>;
}

