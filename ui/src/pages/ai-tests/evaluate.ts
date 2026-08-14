import type { HouseSnapshot, HouseSnapshotDevice } from "../../api";
import type { AiTestScenario, TestCheck, TestExchange, TestExpectation } from "./model";

const room = (snapshot: HouseSnapshot, title: string) =>
  snapshot.rooms.find((candidate) => candidate.title === title);
const lights = (snapshot: HouseSnapshot, title: string) =>
  room(snapshot, title)?.devices.filter((device) => device.kind.toLowerCase().includes("light")) ?? [];
const rawLevel = (device: HouseSnapshotDevice) => {
  const raw = device.raw ?? {};
  if (raw.on === false) return 0;
  const value = typeof raw.level === "number" ? raw.level
    : typeof raw.brightness === "number" ? raw.brightness : device.active ? 100 : 0;
  return Math.max(0, Math.min(100, value));
};
const fingerprint = (device: HouseSnapshotDevice) => JSON.stringify(device.raw ?? {});
const allFingerprint = (snapshot: HouseSnapshot) => JSON.stringify(snapshot.rooms.flatMap((candidate) =>
  candidate.devices.map((device) => [device.id, device.raw ?? {}])).sort((a, b) => Number(a[0]) - Number(b[0])));

export function evaluateExpectations(
  expected: TestExpectation[], before: HouseSnapshot, after: HouseSnapshot, exchanges: TestExchange[],
): TestCheck[] {
  const replies = exchanges.map(({ turn }) => turn.reply).filter(Boolean).join("\n");
  return expected.map((condition) => evaluateOne(condition, before, after, exchanges, replies));
}

function evaluateOne(
  condition: TestExpectation, before: HouseSnapshot, after: HouseSnapshot,
  exchanges: TestExchange[], replies: string,
): TestCheck {
  if (condition.type === "scheduled_room_lights") {
    const wanted = condition.state === "on" ? "all_lights_on" : "all_lights_off";
    const min = condition.min_seconds ?? 1;
    const max = condition.max_seconds ?? 86_400;
    const schedules = exchanges.flatMap(({ turn }) => turn.tool_calls)
      .filter((call) => call.name === "schedule_actions")
      .map((call) => ({ delay: Number(call.arguments.delay_seconds),
        actions: Array.isArray(call.arguments.actions) ? call.arguments.actions : [] }));
    const matching = schedules.find(({ delay, actions }) => Number.isFinite(delay)
      && delay >= min && delay <= max && actions.some((raw) => {
        if (!raw || typeof raw !== "object") return false;
        const action = raw as Record<string, unknown>;
        return action.room === condition.room && action.command === wanted;
      }));
    return {
      passed: Boolean(matching),
      label: `${condition.room} lights scheduled ${condition.state}`,
      detail: matching
        ? `One-shot cleanup is scheduled after ${matching.delay} seconds.`
        : `No matching ${min}–${max} second one-shot action was returned.`,
    };
  }
  if (condition.type === "no_changes") {
    const passed = allFingerprint(before) === allFingerprint(after);
    return { passed, label: "No device state changes", detail: passed ? "Snapshot is unchanged." : "At least one device changed." };
  }
  if (condition.type === "asks") {
    const passed = /\?|\b(which|what room|where|did you mean|could you clarify)\b/i.test(replies);
    return { passed, label: "AI asks for clarification", detail: replies || "The AI returned no words." };
  }
  if (condition.type === "reply_contains" || condition.type === "reply_excludes") {
    const contains = replies.toLocaleLowerCase().includes(condition.text.toLocaleLowerCase());
    const passed = condition.type === "reply_contains" ? contains : !contains;
    return { passed,
      label: `${condition.type === "reply_contains" ? "Reply includes" : "Reply excludes"} “${condition.text}”`,
      detail: replies || "The AI returned no words." };
  }
  if (condition.type === "room_context") {
    const actual = exchanges.at(-1)?.turn.room ?? null;
    return { passed: actual === condition.room, label: `Conversation ends in ${condition.room}`,
      detail: actual ? `AI room context: ${actual}.` : "The AI returned no room context." };
  }
  const afterRoom = room(after, condition.room);
  if (!afterRoom) return { passed: false, label: `${condition.room} exists`,
    detail: "That saved title is not in the current project. Edit the scenario to use a current title." };
  const afterLights = lights(after, condition.room);
  if (!afterLights.length) return { passed: false, label: `${condition.room} has lights`,
    detail: "No light bindings are present in this room snapshot." };
  if (condition.type === "room_unchanged") {
    const beforeById = new Map(lights(before, condition.room).map((device) => [device.id, fingerprint(device)]));
    const changed = afterLights.filter((device) => beforeById.get(device.id) !== fingerprint(device));
    return { passed: changed.length === 0, label: `${condition.room} stays unchanged`,
      detail: changed.length ? `Changed: ${changed.map((device) => device.name).join(", ")}.` : "Every light kept its raw state." };
  }
  const expectedOn = condition.state === "on";
  const stateMisses = afterLights.filter((device) => device.active !== expectedOn);
  const tolerance = condition.tolerance ?? 3;
  const levelMisses = condition.level == null ? [] : afterLights.filter((device) =>
    Math.abs(rawLevel(device) - condition.level!) > tolerance);
  const passed = stateMisses.length === 0 && levelMisses.length === 0;
  const detail = passed
    ? condition.level == null ? `${afterLights.length} light${afterLights.length === 1 ? " is" : "s are"} ${condition.state}.`
      : `${afterLights.length} light${afterLights.length === 1 ? " is" : "s are"} within ${tolerance}% of ${condition.level}%.`
    : [stateMisses.length ? `Wrong power: ${stateMisses.map((device) => device.name).join(", ")}.` : "",
       levelMisses.length ? `Wrong level: ${levelMisses.map((device) => `${device.name} ${Math.round(rawLevel(device))}%`).join(", ")}.` : ""]
      .filter(Boolean).join(" ");
  return { passed, label: `${condition.room} lights ${condition.state}${condition.level == null ? "" : ` at ${condition.level}%`}`, detail };
}

export function snapshotChanges(before: HouseSnapshot, after: HouseSnapshot) {
  const prior = new Map(before.rooms.flatMap((candidate) => candidate.devices.map((device) =>
    [device.id, { room: candidate.title, device }] as const)));
  return after.rooms.flatMap((candidate) => candidate.devices.flatMap((device) => {
    const old = prior.get(device.id);
    if (!old || fingerprint(old.device) === fingerprint(device)) return [];
    return [{ id: device.id, room: candidate.title, name: device.name,
      before: old.device.state, after: device.state }];
  }));
}

export function recheck(scenario: AiTestScenario, expected: TestExpectation[]) {
  if (!scenario.result || scenario.result.error) return { ...scenario, expected };
  return { ...scenario, expected, result: { ...scenario.result,
    checks: evaluateExpectations(expected, scenario.result.before, scenario.result.after, scenario.result.exchanges) } };
}
