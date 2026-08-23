import type { HouseSnapshot } from "../../api";
import type { AiTestScenario, TestExpectation, TestSetup } from "./model";

export function markBenchmarkDraft(scenario: AiTestScenario): AiTestScenario {
  const wasSaved = scenario.benchmark.status === "saved";
  return {
    ...scenario,
    benchmark: {
      ...scenario.benchmark,
      status: "draft",
      revision: wasSaved ? scenario.benchmark.revision + 1 : scenario.benchmark.revision,
      saved_at: undefined,
      approved_by: undefined,
      approved_at: undefined,
      approved_run_at: undefined,
    },
  };
}

export function approveBenchmark(scenario: AiTestScenario): AiTestScenario {
  if (!scenario.result || scenario.result.error) {
    throw new Error("Run this scenario successfully before approving it");
  }
  const approvedAt = new Date().toISOString();
  return {
    ...scenario,
    benchmark: {
      ...scenario.benchmark,
      status: "saved",
      saved_at: approvedAt,
      approved_by: "human",
      approved_at: approvedAt,
      approved_run_at: scenario.result.ranAt,
    },
  };
}

/** Produce a hypothetical state preview from the reference oracle, never from the candidate AI. */
export function expectedStatePreview(
  snapshot: HouseSnapshot,
  setup: TestSetup[],
  expected: TestExpectation[],
): { before: HouseSnapshot; after: HouseSnapshot } {
  const before = cloneSnapshot(snapshot);
  for (const condition of setup) setRoom(before, condition.room, condition.state, condition.level);
  const after = cloneSnapshot(before);
  for (const condition of expected) {
    if (condition.type === "room_lights") {
      setRoom(after, condition.room, condition.state, condition.level);
    } else if (condition.type === "room_has_light_on") {
      setOneLight(after, condition.room, condition.level ?? 60);
    } else if (condition.type === "room_lights_dimmer") {
      dimRoom(after, condition.room);
    }
  }
  return { before, after };
}

function cloneSnapshot(snapshot: HouseSnapshot): HouseSnapshot {
  return JSON.parse(JSON.stringify(snapshot)) as HouseSnapshot;
}

function lights(snapshot: HouseSnapshot, roomTitle: string) {
  return snapshot.rooms.find((room) => room.title === roomTitle)?.devices
    .filter((device) => device.kind.toLocaleLowerCase().includes("light")) ?? [];
}

function setRoom(
  snapshot: HouseSnapshot,
  roomTitle: string,
  state: "on" | "off",
  level?: number,
) {
  for (const device of lights(snapshot, roomTitle)) setLight(device, state === "on", level ?? 70);
}

function setOneLight(snapshot: HouseSnapshot, roomTitle: string, level: number) {
  const candidates = lights(snapshot, roomTitle);
  const device = candidates.find((candidate) => !candidate.is_group) ?? candidates[0];
  if (device) setLight(device, true, level);
}

function dimRoom(snapshot: HouseSnapshot, roomTitle: string) {
  const candidates = lights(snapshot, roomTitle);
  const active = candidates.filter((device) => device.active);
  if (!active.length) return setOneLight(snapshot, roomTitle, 35);
  for (const device of active) {
    const rawLevel = typeof device.raw?.level === "number" ? device.raw.level : 70;
    setLight(device, true, Math.max(1, Math.round(rawLevel * .55)));
  }
}

function setLight(
  device: HouseSnapshot["rooms"][number]["devices"][number],
  on: boolean,
  level: number,
) {
  const safeLevel = Math.max(0, Math.min(100, level));
  device.active = on;
  device.raw = { ...(device.raw ?? {}), on, level: on ? safeLevel : 0 };
  device.state = on ? `on ${safeLevel}%` : "off";
}
