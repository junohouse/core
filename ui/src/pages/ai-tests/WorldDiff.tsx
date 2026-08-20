import { useEffect, useMemo, useState } from "react";
import { Pause, Play } from "lucide-react";
import type { Binding, HouseSnapshot, Project, WorldModel } from "../../api";
import { poseAppearsOnFloor, poseOnFloor } from "../../lib/world";
import { snapshotChanges } from "./evaluate";
import type { TestExchange } from "./model";

type TimelineFrame = {
  key: string;
  label: string;
  title: string;
  snapshot: HouseSnapshot;
  prompt?: string;
};

export function WorldDiff({ project, world, before, after, exchanges }: {
  project: Project;
  world: WorldModel | null;
  before: HouseSnapshot;
  after: HouseSnapshot;
  exchanges: TestExchange[];
}) {
  const timeline = useMemo<TimelineFrame[]>(() => {
    const frames: TimelineFrame[] = [{ key: "before", label: "Before", title: "Starting world", snapshot: before }];
    exchanges.forEach((exchange, index) => {
      const snapshot = exchange.after ?? (index === exchanges.length - 1 ? after : undefined);
      if (snapshot) frames.push({ key: `turn-${index + 1}`, label: `Turn ${index + 1}`,
        title: `After turn ${index + 1}`, snapshot, prompt: exchange.prompt });
    });
    // Compatibility for a saved single/final-state run from before per-turn snapshots existed.
    if (frames.length === 1 && snapshotChanges(before, after).length > 0) {
      frames.push({ key: "after", label: "After", title: "World after AI", snapshot: after });
    }
    return frames;
  }, [after, before, exchanges]);
  const [frameIndex, setFrameIndex] = useState(0);
  const [playing, setPlaying] = useState(true);
  const [floorId, setFloorId] = useState(world?.floors[0]?.id ?? "");
  const frame = timeline[Math.min(frameIndex, timeline.length - 1)] ?? timeline[0];
  const previous = timeline[Math.max(0, frameIndex - 1)]?.snapshot ?? before;
  const changes = useMemo(() => frameIndex === 0 ? [] : snapshotChanges(previous, frame.snapshot),
    [frame.snapshot, frameIndex, previous]);
  const focusChanges = useMemo(() => frameIndex === 0 && timeline[1]
    ? snapshotChanges(before, timeline[1].snapshot) : changes,
  [before, changes, frameIndex, timeline]);
  const changed = useMemo(() => new Set(changes.map((change) => change.id)), [changes]);
  const snapshot = frame.snapshot;
  const bindings = useMemo(() => project.devices.flatMap((device) => device.bindings), [project.devices]);

  useEffect(() => {
    setFrameIndex(0);
    setPlaying(timeline.length > 1);
  }, [before, after, exchanges, timeline.length]);

  useEffect(() => {
    if (!world?.floors.length) return;
    const focused = floorForChanges(world, bindings, focusChanges.map((change) => change.id));
    if (focused) setFloorId(focused);
    else if (!world.floors.some((floor) => floor.id === floorId)) setFloorId(world.floors[0].id);
    // A manual floor selection remains until the animation advances to another state.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [world, bindings, frameIndex, focusChanges]);

  useEffect(() => {
    if (!playing || timeline.length <= 1) return;
    const timer = window.setTimeout(() => {
      setFrameIndex((current) => {
        if (current < timeline.length - 1) return current + 1;
        setPlaying(false);
        return current;
      });
    }, 1450);
    return () => window.clearTimeout(timer);
  }, [frameIndex, playing, timeline.length]);

  const floor = world?.floors.find((candidate) => candidate.id === floorId) ?? world?.floors[0];
  const devices = new Map(snapshot.rooms.flatMap((room) => room.devices.map((device) => [device.id, device])));
  const roomStates = new Map(snapshot.rooms.map((room) => [room.id,
    room.devices.some((device) => device.kind.includes("light") && device.active)]));
  function selectFrame(index: number) {
    setPlaying(false);
    setFrameIndex(index);
  }

  function togglePlayback() {
    if (playing) return setPlaying(false);
    if (frameIndex >= timeline.length - 1) setFrameIndex(0);
    setPlaying(true);
  }

  return <section className="ai-world card">
    <div className="ai-world-head">
      <div>
        <span className={`ai-world-frame ${frame.key === "before" ? "before" : "after"}`}>{frame.label}</span>
        <span className="ai-world-title"><b>{frame.title}</b>{frame.prompt && <small>{frame.prompt}</small>}</span>
      </div>
      <div className="ai-world-controls">
        {world && world.floors.length > 1 && <select aria-label="Floor" value={floor?.id ?? ""}
          onChange={(event) => setFloorId(event.target.value)}>
          {world.floors.map((candidate) => <option key={candidate.id} value={candidate.id}>{candidate.name}</option>)}
        </select>}
        <div className="ai-world-step-buttons">
          {timeline.map((candidate, index) => <button key={candidate.key}
            className={`act quiet ${frameIndex === index ? "on" : ""}`}
            onClick={() => selectFrame(index)}>{candidate.label}</button>)}
        </div>
        <button className="icon-btn" title={playing ? "Pause animation" : "Play animation"}
          onClick={togglePlayback}>{playing ? <Pause size={15} /> : <Play size={15} />}</button>
      </div>
    </div>

    {floor ? <div className={`ai-world-stage ${frame.key}`}>
      <svg viewBox={`0 0 ${floor.width} ${floor.depth}`} role="img"
        aria-label={`${floor.name}, ${frame.title}`} preserveAspectRatio="xMidYMid meet">
        <rect className="ai-world-ground" width={floor.width} height={floor.depth} />
        {floor.spaces.map((space) => {
          const on = space.room_id != null && roomStates.get(space.room_id) === true;
          const center = space.points.reduce((sum, point) => ({ x: sum.x + point.x, y: sum.y + point.y }), { x: 0, y: 0 });
          const n = Math.max(space.points.length, 1);
          return <g key={space.id} className={`ai-world-space${on ? " on" : ""}`}>
            <polygon points={space.points.map((point) => `${point.x},${point.y}`).join(" ")} />
            <text x={center.x / n} y={center.y / n}>{space.name}</text>
          </g>;
        })}
        {floor.boundaries.map((wall) => <line key={wall.id} className={`ai-world-wall ${wall.kind}`}
          x1={wall.start.x} y1={wall.start.y} x2={wall.end.x} y2={wall.end.y} />)}
        {bindings.flatMap((binding) => {
          const saved = world?.placements[String(binding.id)];
          const pose = saved && world ? poseOnFloor(saved, world.floors, floor.id) : undefined;
          if (!pose) return [];
          // Imported plans may not carry Core room ids. A current room title is still an
          // authoritative link when it exactly names a drawn space; do not repeat that fixture
          // on another storey merely because an old placement marked it as cross-floor.
          const titledFloors = world ? floorsForCurrentRoom(world, binding.room) : [];
          if (titledFloors.length > 0 && !titledFloors.includes(floor.id)) return [];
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
      {frameIndex === 0 ? <span>Starting state</span>
        : changes.length === 0 ? <span>No device changes in this turn</span> : changes.map((change) =>
        <span key={change.id}><b>{change.room} · {change.name}</b>{change.before} → {change.after}</span>)}
    </div>
  </section>;
}

function floorForChanges(world: WorldModel, projectBindings: Binding[], changedBindings: number[]) {
  const score = new Map<string, number>();
  for (const bindingId of changedBindings) {
    const binding = projectBindings.find((candidate) => candidate.id === bindingId);
    const titledFloors = floorsForCurrentRoom(world, binding?.room);
    if (titledFloors.length > 0) {
      for (const floorId of titledFloors) score.set(floorId, (score.get(floorId) ?? 0) + 4);
      continue;
    }
    const pose = world.placements[String(bindingId)];
    if (!pose) continue;
    for (const floor of world.floors) {
      if (poseAppearsOnFloor(pose, floor.id)) {
        // A pendant over an open stairwell may legitimately appear on two storeys. Its authored
        // floor is still the best first view; additional floors remain visible and contribute to
        // the score when several changed fixtures share them.
        const weight = pose.floor_id === floor.id ? 2 : 1;
        score.set(floor.id, (score.get(floor.id) ?? 0) + weight);
      }
    }
  }
  return [...score].sort((left, right) => right[1] - left[1])[0]?.[0];
}

function floorsForCurrentRoom(world: WorldModel, room: string | null | undefined) {
  if (!room?.trim()) return [];
  const title = normalTitle(room);
  return world.floors
    .filter((floor) => floor.spaces.some((space) => normalTitle(space.name) === title))
    .map((floor) => floor.id);
}

function normalTitle(title: string) {
  return title.toLocaleLowerCase().normalize("NFKD").replace(/[^a-z0-9]+/g, "");
}
