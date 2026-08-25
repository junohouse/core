import type { ContextGraph, ContextGraphNode, HouseSnapshot, HouseSnapshotDevice,
  WorkingMemory } from "../../api";
import type { AiTestScenario, TestCheck, TestExchange, TestExpectation } from "./model";

type KnowledgeState = {
  beforeMemories?: WorkingMemory[];
  afterMemories?: WorkingMemory[];
  beforeGraph?: ContextGraph;
  afterGraph?: ContextGraph;
};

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
  knowledge: KnowledgeState = {},
): TestCheck[] {
  const replies = exchanges.map(({ turn }) => turn.reply).filter(Boolean).join("\n");
  return expected.map((condition) =>
    evaluateOne(condition, before, after, exchanges, replies, knowledge));
}

function evaluateOne(
  condition: TestExpectation, before: HouseSnapshot, after: HouseSnapshot,
  exchanges: TestExchange[], replies: string, knowledge: KnowledgeState,
): TestCheck {
  const calls = exchanges.flatMap(({ turn }) => turn.tool_calls);
  if (condition.type === "tool_called" || condition.type === "tool_not_called") {
    const matching = calls.filter((call) => call.name === condition.tool
      && (!condition.arguments_contain || JSON.stringify(call.arguments).toLocaleLowerCase()
        .includes(condition.arguments_contain.toLocaleLowerCase())));
    const required = condition.type === "tool_called" ? condition.min_calls ?? 1 : 0;
    const passed = condition.type === "tool_called" ? matching.length >= required : matching.length === 0;
    return { passed,
      label: `${condition.tool} ${condition.type === "tool_called" ? `is called${required > 1 ? ` at least ${required} times` : ""}` : "is not called"}${condition.arguments_contain ? ` with “${condition.arguments_contain}”` : ""}`,
      detail: calls.length ? `${matching.length} matching call${matching.length === 1 ? "" : "s"}. Called: ${calls.map((call) => call.name).join(", ")}.` : "No Core tools were called." };
  }
  if (condition.type === "graph_schema") {
    const schema = knowledge.afterGraph?.schema;
    return { passed: schema === "juno.context_graph.v1", label: "Current context-graph schema",
      detail: schema ? `Core returned ${schema}.` : "No context graph was captured." };
  }
  if (condition.type === "graph_relations") {
    const relations = [...new Set((knowledge.afterGraph?.edges ?? []).map((edge) => edge.relation))];
    const invalid = relations.filter((relation) => !["CONTAINS", "CONNECTS", "ABOUT"].includes(relation));
    const passed = relations.includes("CONTAINS") && invalid.length === 0;
    return { passed, label: "Only canonical graph relations",
      detail: relations.length ? `Relations: ${relations.join(", ")}.` : "No graph edges were captured." };
  }
  if (condition.type === "graph_node") {
    const wanted = condition.subject.trim().toLocaleLowerCase();
    const candidates = (knowledge.afterGraph?.nodes ?? []).filter((node) => {
      if (node.kind !== condition.kind) return false;
      if (!wanted || condition.kind === "house") return true;
      const attributes = node.attributes ?? {};
      const names = [node.id, attributes.name, attributes.title, attributes.key,
        ...(Array.isArray(attributes.aliases) ? attributes.aliases : [])];
      return names.some((name) => String(name ?? "").toLocaleLowerCase() === wanted);
    });
    const node = candidates.find((candidate) => jsonText(candidate.attributes?.[condition.field])
      .includes(condition.contains.toLocaleLowerCase()));
    const value = node?.attributes?.[condition.field];
    const passed = Boolean(node);
    return { passed, label: `${condition.kind} ${condition.subject} · ${condition.field}`,
      detail: node ? `${condition.field}: ${JSON.stringify(value ?? null)}.`
        : `No matching ${condition.kind} node contains “${condition.contains}” in ${condition.field}.` };
  }
  if (condition.type === "automation") {
    const candidates = (knowledge.afterGraph?.nodes ?? [])
      .filter((node) => node.kind === "automation")
      .filter((node) => !condition.name_contains
        || jsonText(node.attributes?.name).includes(condition.name_contains.toLocaleLowerCase()));
    const matching = candidates.find((node) => automationMatches(
      knowledge.afterGraph, node.attributes ?? {}, condition));
    return {
      passed: Boolean(matching),
      label: automationLabel(condition),
      detail: matching
        ? `Saved ${matching.attributes?.name ?? matching.id}: ${JSON.stringify({
          trigger: matching.attributes?.trigger,
          condition: matching.attributes?.condition,
          action: matching.attributes?.action,
        })}.`
        : `No saved automation has the required trigger, conditions, and action. Captured: ${JSON.stringify(
          candidates.map((node) => node.attributes ?? {}))}.`,
    };
  }
  if (condition.type === "memory_count") {
    const beforeCount = knowledge.beforeMemories?.length;
    const afterCount = knowledge.afterMemories?.length;
    const delta = beforeCount == null || afterCount == null ? null : afterCount - beforeCount;
    return { passed: delta === condition.delta,
      label: `Memory count ${condition.delta < 0 ? "" : "+"}${condition.delta}`,
      detail: delta == null ? "No memory snapshots were captured."
        : `${beforeCount} before, ${afterCount} after (${delta < 0 ? "" : "+"}${delta}).` };
  }
  if (condition.type === "memory_absent") {
    const found = (knowledge.afterMemories ?? []).filter((memory) =>
      memorySemanticText(memory).includes(condition.contains.toLocaleLowerCase()));
    return { passed: found.length === 0, label: `No active memory containing “${condition.contains}”`,
      detail: found.length ? `Found memory ${found.map((memory) => memory.id).join(", ")}.` : "No matching record or projection remains." };
  }
  if (condition.type === "memory") {
    const target = graphNode(knowledge.afterGraph, condition.subject_kind, condition.subject);
    const candidates = (knowledge.afterMemories ?? []).filter((memory) =>
      memory.scope === condition.scope
      && memorySubjectNode(memory) === target?.id
      && (!condition.person || memory.person?.toLocaleLowerCase() === condition.person.toLocaleLowerCase()));
    const record = candidates.find((memory) => {
      // Prior values remain in audit evidence by design. An active-value oracle checks the
      // structured record projected into the graph, not record metadata or conversation history.
      // Otherwise a retired value such as "30" can match digits inside updated_at.
      const text = memorySemanticText(memory);
      return condition.contains.every((part) => text.includes(part.toLocaleLowerCase()))
        && !(condition.excludes ?? []).some((part) => text.includes(part.toLocaleLowerCase()));
    });
    const projected = Boolean(record && target && knowledge.afterGraph?.edges.some((edge) =>
      edge.from === `memory:${record.id}` && edge.relation === "ABOUT" && edge.to === target.id));
    const needsProjection = condition.projected !== false;
    const passed = Boolean(record) && (!needsProjection || projected);
    return { passed,
      label: `${condition.scope} memory ABOUT ${condition.subject}`,
      detail: !target ? "The canonical subject was not found in the context graph."
        : !record ? `No matching structured record targets ${target.id}.`
        : needsProjection && !projected ? `Memory ${record.id} exists but has no ABOUT edge to ${target.id}.`
        : `Memory ${record.id} is projected ABOUT ${target.id}.` };
  }
  if (condition.type === "scheduled_room_lights") {
    const wanted = condition.state === "on" ? "all_lights_on" : "all_lights_off";
    const min = condition.min_seconds ?? 1;
    const max = condition.max_seconds ?? 86_400;
    const schedules = calls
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
    const passed = /\?|\b(which|who|whose|what room|where|did you mean|do you mean|could you clarify|need to know)\b/i.test(replies);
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
  if (condition.type === "room_has_light_on") {
    const tolerance = condition.tolerance ?? 3;
    const active = afterLights.filter((device) => device.active);
    const atLevel = condition.level == null ? active : active.filter((device) =>
      Math.abs(rawLevel(device) - condition.level!) <= tolerance);
    const passed = atLevel.length > 0;
    return {
      passed,
      label: `${condition.room} has useful light${condition.level == null ? "" : ` near ${condition.level}%`}`,
      detail: passed
        ? `${atLevel.map((device) => device.name).join(", ")} ${atLevel.length === 1 ? "is" : "are"} on${condition.level == null ? "" : ` within ${tolerance}% of ${condition.level}%`}.`
        : condition.level == null ? "No light in the room is on."
        : `No active light is within ${tolerance}% of ${condition.level}%.`,
    };
  }
  if (condition.type === "room_lights_dimmer") {
    // For a follow-up such as “a little dimmer,” compare with the preceding turn. For a
    // one-turn request, compare with the scenario's starting world.
    const baseline = exchanges.length > 1 ? exchanges.at(-2)?.after ?? before : before;
    const baselineLevels = new Map(lights(baseline, condition.room).map((device) =>
      [device.id, rawLevel(device)]));
    const reduced = afterLights.filter((device) => {
      const prior = baselineLevels.get(device.id);
      return prior != null && rawLevel(device) < prior;
    });
    const stillLit = afterLights.some((device) => device.active);
    const passed = reduced.length > 0 && stillLit;
    return {
      passed,
      label: `${condition.room} becomes softer without going dark`,
      detail: passed ? `Dimmed: ${reduced.map((device) => device.name).join(", ")}.`
        : !reduced.length ? "No light became dimmer." : "The room went completely dark.",
    };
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
    checks: evaluateExpectations(expected, scenario.result.before, scenario.result.after,
      scenario.result.exchanges, scenario.result) } };
}

function jsonText(value: unknown) {
  return JSON.stringify(value ?? "").toLocaleLowerCase();
}

function memorySemanticText(memory: WorkingMemory) {
  return jsonText({
    scope: memory.scope,
    person: memory.person,
    subject: memory.subject,
    kind: memory.kind,
    key: memory.key,
    value: memory.value,
    summary: memory.summary,
    applies_to: memory.applies_to,
    source: memory.source,
  });
}

function graphNode(graph: ContextGraph | undefined, kind: string, subject: string): ContextGraphNode | undefined {
  const wanted = subject.trim().toLocaleLowerCase();
  return graph?.nodes.find((node) => {
    if (node.kind !== kind) return false;
    if (!wanted || kind === "house") return true;
    const attributes = node.attributes ?? {};
    const names = [node.id, attributes.name, attributes.title, attributes.key,
      ...(Array.isArray(attributes.aliases) ? attributes.aliases : [])];
    return names.some((name) => String(name ?? "").toLocaleLowerCase() === wanted);
  });
}

function automationMatches(
  graph: ContextGraph | undefined, attributes: Record<string, unknown>,
  expected: Extract<TestExpectation, { type: "automation" }>,
) {
  const triggers = Array.isArray(attributes.trigger) ? attributes.trigger : [];
  const conditions = Array.isArray(attributes.condition) ? attributes.condition : [];
  const actions = Array.isArray(attributes.action) ? attributes.action : [];
  const triggerMatches = triggers.some((raw) => {
    if (!raw || typeof raw !== "object") return false;
    const trigger = raw as Record<string, unknown>;
    if (expected.trigger_device
      && !sameGraphTarget(graph, "binding", trigger.binding, expected.trigger_device)) return false;
    if (expected.trigger_time && trigger.at !== expected.trigger_time) return false;
    if (expected.trigger_key && trigger.key !== expected.trigger_key) return false;
    if (expected.trigger_becomes !== undefined
      && JSON.stringify(trigger.to) !== JSON.stringify(expected.trigger_becomes)) return false;
    return expected.trigger_for_seconds == null
      || Number(trigger.for_seconds) === expected.trigger_for_seconds;
  });
  if (!triggerMatches) return false;
  if (expected.condition_time_range) {
    const [after, before] = expected.condition_time_range;
    if (!conditions.some((raw) => {
      if (!raw || typeof raw !== "object") return false;
      const condition = raw as Record<string, unknown>;
      return condition.after === after && condition.before === before;
    })) return false;
  }
  return actions.some((raw) => {
    if (!raw || typeof raw !== "object") return false;
    const action = raw as Record<string, unknown>;
    if (!stringOptions(expected.action_command).includes(String(action.command ?? ""))) return false;
    const kind = action.kind === "room" ? "room" : "binding";
    const id = kind === "room" ? action.room : action.binding;
    if (!sameGraphTarget(graph, kind, id, expected.action_target)) return false;
    if (expected.action_args_contains
      && !jsonText(action.args).includes(expected.action_args_contains.toLocaleLowerCase())) return false;
    const args = action.args && typeof action.args === "object"
      ? action.args as Record<string, unknown> : {};
    const level = Number(args.level);
    if (expected.action_level_min != null
      && (!Number.isFinite(level) || level < expected.action_level_min)) return false;
    return expected.action_level_max == null
      || (Number.isFinite(level) && level <= expected.action_level_max);
  });
}

function sameGraphTarget(
  graph: ContextGraph | undefined, kind: "binding" | "room", rawId: unknown,
  expectedName: string | string[],
) {
  const node = graph?.nodes.find((candidate) => candidate.id === `${kind}:${rawId}`);
  const names = [node?.attributes?.name, node?.attributes?.title, node?.attributes?.key];
  const wanted = stringOptions(expectedName).map((name) => name.trim().toLocaleLowerCase());
  return names.some((name) => wanted.includes(String(name ?? "").trim().toLocaleLowerCase()));
}

function automationLabel(condition: Extract<TestExpectation, { type: "automation" }>) {
  const trigger = condition.trigger_device ?? condition.trigger_time ?? "trigger";
  return `${trigger} → ${stringOptions(condition.action_target).join(" / ")} ${stringOptions(condition.action_command).join(" / ")}`;
}

function stringOptions(value: string | string[]) {
  return Array.isArray(value) ? value : [value];
}

function memorySubjectNode(memory: WorkingMemory) {
  if (memory.subject.kind === "house") return "house";
  if (memory.subject.kind === "person") return `person:${memory.subject.id.trim().toLocaleLowerCase()}`;
  return `${memory.subject.kind}:${memory.subject.id}`;
}
