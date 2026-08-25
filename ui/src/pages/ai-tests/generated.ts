import { api, type Project } from "../../api";
import type { AiTestScenario, TestExpectation, TestSetup } from "./model";
import { uid } from "./model";

export function normalizeExpected(
  value: Record<string, unknown>[] | undefined,
  fallbackRoom: string,
): TestExpectation[] {
  if (!Array.isArray(value) || !value.length) throw new Error("AI returned no expected conditions");
  return value.map((row) => {
    const type = String(row.type ?? "");
    const id = uid("expected");
    if (type === "room_lights") return { id, type, room: String(row.room || fallbackRoom),
      state: row.state === "off" ? "off" : "on",
      ...(typeof row.level === "number" ? { level: Math.max(0, Math.min(100, row.level)) } : {}),
      ...(typeof row.tolerance === "number" ? { tolerance: Math.max(0, Math.min(20, row.tolerance)) } : {}) };
    if (type === "room_has_light_on") return { id, type, room: String(row.room || fallbackRoom),
      ...(typeof row.level === "number" ? { level: Math.max(0, Math.min(100, row.level)) } : {}),
      ...(typeof row.tolerance === "number" ? { tolerance: Math.max(0, Math.min(20, row.tolerance)) } : {}) };
    if (type === "room_lights_dimmer") return { id, type, room: String(row.room || fallbackRoom) };
    if (type === "scheduled_room_lights") return { id, type, room: String(row.room || fallbackRoom),
      state: row.state === "on" ? "on" : "off",
      ...(typeof row.min_seconds === "number" ? { min_seconds: Math.max(1, Math.min(86400, row.min_seconds)) } : {}),
      ...(typeof row.max_seconds === "number" ? { max_seconds: Math.max(1, Math.min(86400, row.max_seconds)) } : {}) };
    if (type === "room_unchanged" || type === "room_context") {
      return { id, type, room: String(row.room || fallbackRoom) } as TestExpectation;
    }
    if (type === "reply_contains" || type === "reply_excludes") {
      return { id, type, text: String(row.text ?? "") };
    }
    if (type === "tool_called" || type === "tool_not_called") {
      return { id, type, tool: String(row.tool ?? ""),
        ...(type === "tool_called" && typeof row.min_calls === "number"
          ? { min_calls: Math.max(1, Math.min(20, Math.round(row.min_calls))) } : {}),
        ...(typeof row.arguments_contain === "string" && row.arguments_contain.trim()
          ? { arguments_contain: row.arguments_contain.trim() } : {}) };
    }
    if (type === "memory_count") return { id, type, delta: Number(row.delta ?? 0) };
    if (type === "memory_absent") return { id, type, contains: String(row.contains ?? "") };
    if (type === "memory") {
      const scope = row.scope === "person" ? "person" : "household";
      const subjectKind = String(row.subject_kind ?? "") as Extract<TestExpectation, { type: "memory" }>["subject_kind"];
      if (!["house", "room", "device", "scene", "person"].includes(subjectKind)) {
        throw new Error(`AI returned an unsupported memory subject: ${subjectKind || "empty"}`);
      }
      return { id, type, scope, subject_kind: subjectKind, subject: String(row.subject ?? ""),
        contains: stringList(row.contains),
        ...(Array.isArray(row.excludes) ? { excludes: stringList(row.excludes) } : {}),
        ...(typeof row.person === "string" && row.person.trim() ? { person: row.person.trim() } : {}),
        ...(typeof row.projected === "boolean" ? { projected: row.projected } : {}) };
    }
    if (type === "graph_node") return { id, type, kind: String(row.kind ?? ""),
      subject: String(row.subject ?? ""), field: String(row.field ?? ""), contains: String(row.contains ?? "") };
    if (type === "automation") return { id, type,
      ...(typeof row.name_contains === "string" && row.name_contains.trim()
        ? { name_contains: row.name_contains.trim() } : {}),
      ...(typeof row.trigger_device === "string" && row.trigger_device.trim()
        ? { trigger_device: row.trigger_device.trim() } : {}),
      ...(typeof row.trigger_time === "string" && row.trigger_time.trim()
        ? { trigger_time: row.trigger_time.trim() } : {}),
      ...(typeof row.trigger_key === "string" && row.trigger_key.trim()
        ? { trigger_key: row.trigger_key.trim() } : {}),
      ...(Object.prototype.hasOwnProperty.call(row, "trigger_becomes")
        ? { trigger_becomes: row.trigger_becomes } : {}),
      ...(typeof row.trigger_for_seconds === "number"
        ? { trigger_for_seconds: Math.max(1, Math.min(86400, Math.round(row.trigger_for_seconds))) } : {}),
      ...(Array.isArray(row.condition_time_range) && row.condition_time_range.length === 2
        ? { condition_time_range: [String(row.condition_time_range[0]), String(row.condition_time_range[1])] as [string, string] } : {}),
      action_target: stringOrList(row.action_target), action_command: stringOrList(row.action_command),
      ...(typeof row.action_args_contains === "string" && row.action_args_contains.trim()
        ? { action_args_contains: row.action_args_contains.trim() } : {}),
      ...(typeof row.action_level_min === "number" ? { action_level_min: row.action_level_min } : {}),
      ...(typeof row.action_level_max === "number" ? { action_level_max: row.action_level_max } : {}) };
    if (type === "no_changes" || type === "asks" || type === "graph_schema" || type === "graph_relations") {
      return { id, type } as TestExpectation;
    }
    throw new Error(`AI returned an unsupported condition: ${type || "empty"}`);
  });
}

function stringList(value: unknown): string[] {
  if (!Array.isArray(value)) return [];
  return value.map((item) => String(item).trim()).filter(Boolean);
}

function stringOrList(value: unknown): string | string[] {
  return Array.isArray(value) ? stringList(value) : String(value ?? "");
}

/** Validate the auditor's complete replacement while preserving browser-owned identity fields. */
export function normalizeAuditedScenario(
  value: Record<string, unknown> | undefined,
  current: AiTestScenario,
  project: Project,
): AiTestScenario {
  if (!value) throw new Error("The auditor returned no scenario");
  const title = String(value.title ?? "").trim();
  const why = String(value.why ?? "").trim();
  const room = String(value.room ?? "").trim();
  const prompts = Array.isArray(value.prompts)
    ? value.prompts.map((prompt) => String(prompt).trim()).filter(Boolean) : [];
  const complexity = Number(value.complexity);
  const roomTitles = new Set(project.rooms.map((candidate) => candidate.title));
  if (!title) throw new Error("The auditor returned no title");
  if (!why) throw new Error("The auditor returned no purpose");
  if (!roomTitles.has(room)) throw new Error(`The auditor returned an unknown microphone room: ${room || "empty"}`);
  if (!prompts.length) throw new Error("The auditor returned no user prompts");
  if (!Number.isInteger(complexity) || complexity < 1 || complexity > 5) {
    throw new Error("The auditor returned an invalid complexity");
  }
  const setupRows = Array.isArray(value.setup) ? value.setup : [];
  const setup: TestSetup[] = setupRows.map((entry) => {
    if (!entry || typeof entry !== "object") throw new Error("The auditor returned invalid setup data");
    const row = entry as Record<string, unknown>;
    const setupRoom = String(row.room ?? "").trim();
    if (!roomTitles.has(setupRoom)) throw new Error(`The auditor returned an unknown setup room: ${setupRoom || "empty"}`);
    const state = row.state === "on" ? "on" : row.state === "off" ? "off" : null;
    if (!state) throw new Error("The auditor returned an invalid setup light state");
    return { id: uid("setup"), room: setupRoom, state,
      ...(state === "on" && typeof row.level === "number"
        ? { level: Math.max(0, Math.min(100, row.level)) } : {}) };
  });
  const freshSessionTurns = Array.isArray(value.freshSessionTurns)
    ? [...new Set(value.freshSessionTurns.filter((turn): turn is number =>
      typeof turn === "number" && Number.isInteger(turn) && turn >= 0 && turn < prompts.length))].sort((a, b) => a - b)
    : [];
  const person = typeof value.person === "string" && value.person.trim() ? value.person.trim() : undefined;
  const expectedResult = typeof value.expected_result === "string" && value.expected_result.trim()
    ? value.expected_result.trim() : current.benchmark.expected_result;
  return {
    ...current,
    title: title.slice(0, 200),
    why: why.slice(0, 1_000),
    complexity: complexity as AiTestScenario["complexity"],
    room,
    prompts,
    setup,
    expected: normalizeExpected(value.expected as Record<string, unknown>[] | undefined, room),
    person,
    benchmark: { ...current.benchmark, expected_result: expectedResult },
    freshSessionTurns: freshSessionTurns.length ? freshSessionTurns : undefined,
    result: undefined,
  };
}

/** Turn a captured transcript into a benchmark draft; explicit saving remains a separate step. */
export async function generatedScenario(
  project: Project,
  prompts: string[],
  room: string,
  origin: string,
  person = "AI Test Resident",
): Promise<AiTestScenario> {
  const cleanPrompts = prompts.map((prompt) => prompt.trim()).filter(Boolean);
  if (!cleanPrompts.length) throw new Error("The conversation has no user prompts to import");
  const available = {
    rooms: project.rooms.map((candidate) => candidate.title),
    devices: project.devices.flatMap((device) => device.bindings.map((binding) => ({
      name: binding.name, room: binding.room, kind: binding.kind,
    }))),
  };
  const authoringPrompt = cleanPrompts.length === 1 ? cleanPrompts[0]
    : cleanPrompts.map((prompt, index) => `Turn ${index + 1}: ${prompt}`).join("\n");
  const generated = await api.generateAiTestScenario(authoringPrompt, room, available);
  if (!generated.title?.trim() || !generated.purpose?.trim()) {
    throw new Error("AI returned an incomplete situation");
  }
  const complexity = Math.max(1, Math.min(5, Math.round(generated.complexity ?? 3))) as AiTestScenario["complexity"];
  const setup: TestSetup[] = (generated.setup ?? []).map((item) => ({
    id: uid("setup"), room: item.room || room, state: item.state === "on" ? "on" : "off",
    ...(item.state === "on" && typeof item.level === "number" ? { level: item.level } : {}),
  }));
  return {
    id: uid("scenario"),
    title: generated.title.trim(),
    complexity,
    room,
    prompts: cleanPrompts,
    why: `${generated.purpose.trim()} Imported from ${origin}.`,
    custom: true,
    person: person || undefined,
    benchmark: {
      status: "draft", revision: 1,
      expected_result: generated.purpose.trim(), setup_mode: "auditor",
      materialized_at: new Date().toISOString(),
    },
    setup,
    expected: normalizeExpected(generated.expected, room),
  };
}
