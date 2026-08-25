import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import type { ContextGraph, HouseSnapshot, Project, WorkingMemory } from "../../api/types.ts";
import { evaluateExpectations } from "./evaluate.ts";
import { seedScenarios } from "./scenarios.ts";
import { appendAiTestScenario, consumeImportedSelection, mergeSharedAiTestSuite, restoreAiTestSuite } from "./storage.ts";
import { memoryApplicabilityLabel, memorySubjectLabel, readableMemoryValue } from "./memory-view.ts";
import { approveBenchmark, expectedStatePreview, markBenchmarkDraft } from "./benchmark.ts";
import { routeStages, timingParts } from "./trace.ts";

const pageSource = readFileSync(new URL("./AiTestsPage.tsx", import.meta.url), "utf8");
assert.doesNotMatch(pageSource, /autoRunStarted|Opening this workspace previews/,
  "opening AI Tests must not start a scenario automatically");
assert.match(pageSource, /onClick=\{\(\) => void runScenario\(selected\)\}/,
  "the visible Run button remains the explicit scenario trigger");
assert.equal(pageSource.match(/saveAiBenchmarkCases/g)?.length, 1,
  "the only database write is the explicit approval handler");
assert.match(pageSource, /Approve & save/,
  "a completed draft exposes an explicit human approval action");
assert.match(pageSource, /Edit conditions[\s\S]*ExpectedConditionsEditor/,
  "expected-result conditions can be edited manually from their own panel");
assert.match(pageSource, /This stays in your browser as a draft[\s\S]*Add draft/i,
  "materializing a new case creates a local draft instead of a database record");
assert.doesNotMatch(pageSource, /Saved benchmark case|Candidate runs are scored separately|ai-test-benchmark-bar/,
  "the old floating benchmark banner is absent");
assert.match(pageSource, /selected\.result && <footer className="ai-test-run-actions"/,
  "completed scenarios expose their management actions after the result");
assert.match(pageSource, /> Add<\/button>[\s\S]*> Edit<\/button>[\s\S]*> Remove<\/button>/,
  "the post-run actions include add, edit, and remove in order");

const bound = (id: number, name: string, kind: string, room: string) =>
  ({ id, name, kind, room });
const project = { house: { name: "Robin Crib" }, rooms: [
  { id: 5, title: "Living Room" }, { id: 14, title: "Kitchen" },
  { id: 15, title: "Bedroom" }, { id: 16, title: "Bathroom" },
], devices: [
  { id: 3, name: "Floor Lamp", bindings: [bound(4, "Floor Lamp", "light", "Living Room")] },
  { id: 6, name: "Left Lamp", bindings: [bound(7, "Left Lamp", "light", "Living Room")] },
  { id: 8, name: "Right Lamp", bindings: [bound(9, "Right Lamp", "light", "Living Room")] },
  { id: 10, name: "Couch lamps", bindings: [bound(11, "Couch lamps", "light", "Living Room")] },
  { id: 17, name: "Kitchen Lights", bindings: [bound(18, "Kitchen Lights", "light", "Kitchen")] },
  { id: 19, name: "Kitchen Speaker", bindings: [bound(20, "Kitchen Speaker", "media_player", "Kitchen")] },
  { id: 27, name: "Living Room TV", bindings: [bound(28, "Living Room TV", "tv", "Living Room")] },
  { id: 29, name: "Bedroom Lights", bindings: [bound(30, "Bedroom Lights", "light", "Bedroom")] },
  { id: 35, name: "Bathroom Lights", bindings: [bound(36, "Bathroom Lights", "light", "Bathroom")] },
  { id: 37, name: "Bathroom Speaker", bindings: [bound(38, "Bathroom Speaker", "media_player", "Bathroom")] },
] } as unknown as Project;
const suite = seedScenarios(project);
assert.equal(suite.length, 24, "the built-in review suite always starts with 24 scenarios");
assert.deepEqual(suite.map((scenario) => scenario.complexity), [
  1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4,
  5, 5, 5, 5, 5, 5, 5, 5,
], "complexity rises from direct household language to vague butler-style cues");
assert.deepEqual(suite.slice(0, 4).map((scenario) => scenario.title), [
  "Give me some light", "We're done in the kitchen", "Lamp by the TV",
  "Did I leave it on?",
], "the visible suite starts with realistic household conversations");
assert.ok(suite.every((scenario) => !/\b(office|foyer|hallway|porch|guest bedroom)\b/i.test(
  `${scenario.room} ${scenario.prompts.join(" ")} ${scenario.setup.map((item) => item.room).join(" ")}`)),
"the built-in suite never invents rooms outside the current floor plan");
assert.ok(suite.some((scenario) => scenario.prompts.some((prompt) => /speaker (?:beside|by) the sink/i.test(prompt)))
  && suite.some((scenario) => scenario.prompts.some((prompt) => /watch TV/i.test(prompt)))
  && suite.some((scenario) => scenario.prompts.some((prompt) => /when someone goes in/i.test(prompt))),
"the suite covers the described speaker, TV, and occupancy sensor instead of only lights");
assert.deepEqual(suite.slice(-4).map((scenario) => scenario.title),
  ["The huzz are here", "Dinner guests", "Date night", "Up early"],
  "the suite retains the selected deferred butler-style situations");
assert.ok(suite.every((scenario) => scenario.prompts.every((prompt) =>
  !/nothing else should|without changing|not the whole room|directly south|becomes occupied/i.test(prompt))),
"hidden oracle constraints never leak into what the resident says");
assert.ok(suite.every((scenario) => !/canonical|contract|projection|schema/i.test(
  `${scenario.title} ${scenario.prompts.join(" ")}`)),
"implementation language never leaks into the user's side of a seeded conversation");
assert.ok(suite.some((scenario) => scenario.prompts.some((prompt) => /turning in|movie time|heading to/i.test(prompt))),
  "the suite includes contextual human situations, not only exact device commands");
assert.ok(suite.every((scenario) => scenario.prompts.every((prompt) => !/\bpercent\b|\d+\s*%/i.test(prompt))),
  "seeded users describe comfort and activity instead of choosing technical light percentages");
assert.ok(suite.every((scenario) => scenario.person),
  "every seeded voice test supplies recognized-speaker microphone metadata");
assert.ok(suite.every((scenario) => scenario.prompts.every((prompt) => !/keep (?:that|this) in mind|remember (?:that|this)/i.test(prompt))),
  "people state preferences naturally instead of telling the house to remember them");
const movieTime = suite.find((scenario) => scenario.title === "Movie time");
assert.ok(movieTime?.prompts[0] === "Movie time."
  && movieTime.expected.some((condition) => condition.type === "tool_called"
    && condition.tool === "save_scene" && condition.min_calls === 2
    && condition.arguments_contain === "Movie")
  && movieTime.expected.some((condition) => condition.type === "graph_node" && condition.kind === "scene"),
"movie time tests scene creation and representation rather than only one-off lighting");
assert.ok(!movieTime?.expected.some((condition) => condition.type === "tool_called"
  && condition.tool === "room_command"),
"movie time scores the applied state and scene lifecycle instead of requiring one activation implementation");
assert.ok(suite.every((scenario) => scenario.benchmark.status === "draft"
  && scenario.benchmark.expected_result.trim()),
"seeded request/result pairs remain local drafts until a person runs and approves them");

const snapshot = (bedroomLevel: number, guestLevel = 0): HouseSnapshot => ({
  testing_mode: true,
  rooms: [
    { id: 1, key: "ignored-import-key", title: "Bedroom", aliases: [], devices: [{
      id: 10, device: 10, name: "Lights", kind: "light",
      state: bedroomLevel ? `on ${bedroomLevel}%` : "off", active: bedroomLevel > 0,
      dummy: true, raw: { on: bedroomLevel > 0, level: bedroomLevel },
    }] },
    { id: 2, key: "also-ignored", title: "Guest Bedroom", aliases: [], devices: [{
      id: 20, device: 20, name: "Lights", kind: "light",
      state: guestLevel ? `on ${guestLevel}%` : "off", active: guestLevel > 0,
      dummy: true, raw: { on: guestLevel > 0, level: guestLevel },
    }] },
  ],
});

const checks = evaluateExpectations([
  { id: "level", type: "room_lights", room: "Bedroom", state: "on", level: 25, tolerance: 2 },
  { id: "guest", type: "room_unchanged", room: "Guest Bedroom" },
  { id: "reply", type: "reply_contains", text: "done" },
  { id: "context", type: "room_context", room: "Bedroom" },
  { id: "scheduled", type: "scheduled_room_lights", room: "Guest Bedroom", state: "off",
    min_seconds: 60, max_seconds: 120 },
], snapshot(0), snapshot(25), [{ prompt: "Dim it", turn: {
  reply: "Done", room: "Bedroom", tool_calls: [{ name: "schedule_actions", arguments: {
    delay_seconds: 90, actions: [{ room: "Guest Bedroom", command: "all_lights_off" }],
  } }], seconds: .1,
} }]);
assert.ok(checks.every((check) => check.passed), checks);

const lifecycleCalls = evaluateExpectations([
  { id: "scene-updated", type: "tool_called", tool: "save_scene", min_calls: 2,
    arguments_contain: "Movie" },
], snapshot(0), snapshot(0), [{ prompt: "Movie time", turn: {
  reply: "", room: "Bedroom", seconds: .1, tool_calls: [
    { name: "save_scene", arguments: { name: "Movie", steps: [] }, result: { ok: true } },
    { name: "save_scene", arguments: { name: "Movie", steps: [{ room: "Hallway" }] }, result: { ok: true } },
  ],
} }]);
assert.equal(lifecycleCalls[0].passed, true,
  "a benchmark can require repeated argument-specific calls for a scene lifecycle");

const noChanges = evaluateExpectations(
  [{ id: "none", type: "no_changes" }], snapshot(0), snapshot(25), [],
);
assert.equal(noChanges[0].passed, false, "a raw level mutation fails no_changes");

const usefulLight = evaluateExpectations(
  [{ id: "some", type: "room_has_light_on", room: "Bedroom" }],
  snapshot(0), snapshot(25), [],
);
assert.equal(usefulLight[0].passed, true,
  "an outcome-level request can accept one useful light without requiring every fixture");

const softerRoom = evaluateExpectations(
  [{ id: "dimmer", type: "room_lights_dimmer", room: "Bedroom" }],
  snapshot(80), snapshot(35), [],
);
assert.equal(softerRoom[0].passed, true,
  "a comfort-level request checks that the room became softer without dictating a percentage");
const expectedPreview = expectedStatePreview(snapshot(80), [], [
  { id: "preview-dimmer", type: "room_lights_dimmer", room: "Bedroom" },
]);
assert.equal(expectedPreview.before.rooms[0].devices[0].raw?.level, 80,
  "reference previews never mutate their starting snapshot");
assert.equal(expectedPreview.after.rooms[0].devices[0].raw?.level, 44,
  "the expected preview materializes a qualitative condition without running the candidate AI");
const editedBenchmark = markBenchmarkDraft(suite[0]);
assert.equal(editedBenchmark.benchmark.status, "draft");
assert.equal(editedBenchmark.benchmark.revision, suite[0].benchmark.revision,
  "editing an unapproved draft keeps its working revision");
assert.throws(() => approveBenchmark(editedBenchmark), /Run this scenario/,
  "an unrun draft cannot be approved for database storage");
const approvedBenchmark = approveBenchmark({ ...editedBenchmark, result: {
  ranAt: "2026-08-22T12:00:00.000Z", before: snapshot(0), after: snapshot(25),
  exchanges: [], checks: [{ passed: true, label: "Expected", detail: "Matched" }],
} });
assert.equal(approvedBenchmark.benchmark.status, "saved");
assert.equal(approvedBenchmark.benchmark.approved_by, "human");
assert.equal(approvedBenchmark.benchmark.approved_run_at, "2026-08-22T12:00:00.000Z",
  "database-ready cases record the exact run a human approved");
assert.deepEqual(routeStages({ reply: "", room: "Bedroom", tool_calls: [], seconds: 1,
  route: "large", timing: { parse: .01, small: .2, large: .79, rounds: 2 } }),
["Deterministic parser", "Small model", "Whole-house model"],
"the visible trace shows every routing tier that actually ran");
assert.deepEqual(routeStages({ reply: "", room: "Bedroom", tool_calls: [], seconds: .8,
  route: "large", timing: { parse: .01, small: 0, large: .79, rounds: 1 } }),
["Deterministic parser", "Whole-house model"],
"a hosted-only run does not invent a small-model hop");
assert.ok(timingParts({ reply: "", room: null, tool_calls: [], seconds: .8,
  timing: { parse: .01, small: 0, large: .79, rounds: 1 } }).some((part) =>
    part.label === "Model rounds" && part.value === "1"),
"the visible trace retains model-round diagnostics");

const staleTitle = evaluateExpectations(
  [{ id: "stale", type: "room_lights", room: "Old Bedroom", state: "on" }],
  snapshot(0), snapshot(25), [],
);
assert.equal(staleTitle[0].passed, false);
assert.match(staleTitle[0].detail, /current title/i,
  "a renamed room is surfaced for manual repair instead of matching an import key");

const graph: ContextGraph = {
  schema: "juno.context_graph.v1",
  nodes: [
    { id: "house", kind: "house", attributes: { name: "Juno" } },
    { id: "room:5", kind: "room", attributes: { name: "Bedroom" } },
    { id: "memory:9", kind: "memory", attributes: { summary: "Bedroom at 25 after 9" } },
  ],
  edges: [
    { from: "house", relation: "CONTAINS", to: "room:5" },
    { from: "memory:9", relation: "ABOUT", to: "room:5" },
  ],
};
const remembered: WorkingMemory = {
  id: 9, scope: "household", subject: { kind: "room", id: 5 }, kind: "preference",
  key: "lights.level", value: 25, summary: "Bedroom at 25 after 9 PM",
  applies_to: [{ tool: "room_command", command: "all_lights_on", dayparts: ["night"] }],
  source: "explicit", created_at: 1, updated_at: 1, evidence: [],
};
const representationChecks = evaluateExpectations([
  { id: "schema", type: "graph_schema" },
  { id: "relations", type: "graph_relations" },
  { id: "count", type: "memory_count", delta: 1 },
  { id: "called", type: "tool_called", tool: "upsert_memory" },
  { id: "memory", type: "memory", scope: "household", subject_kind: "room",
    subject: "Bedroom", contains: ["25", "night"], projected: true },
], snapshot(0), snapshot(0), [{ prompt: "Remember it", turn: {
  reply: "I'll remember that.", room: "Bedroom", tool_calls: [{ name: "upsert_memory",
    arguments: {}, result: { ok: true } }], seconds: .1,
} }], { beforeMemories: [], afterMemories: [remembered], beforeGraph: graph, afterGraph: graph });
assert.ok(representationChecks.every((check) => check.passed), representationChecks);

const timestampCollision: WorkingMemory = {
  ...remembered,
  id: 64,
  value: 10,
  summary: "Bedroom at 10 at night",
  created_at: 1787643008,
  updated_at: 1787643030,
  evidence: [{ at: 1787643008, surface: "ui",
    messages: [{ role: "user", content: "It used to be 30" }] }],
};
const activeValueCheck = evaluateExpectations([
  { id: "revised", type: "memory", scope: "household", subject_kind: "room",
    subject: "Bedroom", contains: ["10", "night"], excludes: ["30"], projected: true },
], snapshot(0), snapshot(0), [], { afterMemories: [timestampCollision], afterGraph: {
  ...graph,
  nodes: graph.nodes.map((node) => node.kind === "memory" ? { ...node, id: "memory:64" } : node),
  edges: graph.edges.map((edge) => edge.from === "memory:9" ? { ...edge, from: "memory:64" } : edge),
} });
assert.equal(activeValueCheck[0].passed, true,
  "memory checks ignore numeric collisions in record metadata and audit evidence");

const browserStorage = new Map<string, string>();
Object.defineProperty(globalThis, "localStorage", { configurable: true, value: {
  getItem: (key: string) => browserStorage.get(key) ?? null,
  setItem: (key: string, value: string) => browserStorage.set(key, value),
  removeItem: (key: string) => browserStorage.delete(key),
} });
const imported = {
  id: "imported-command", title: "Captured command", complexity: 2 as const, room: "Kitchen",
  prompts: ["Turn off the kitchen."], why: "Imported from Expo Go.", setup: [],
  expected: [{ id: "expected-import", type: "room_lights" as const,
    room: "Kitchen", state: "off" as const }], custom: true,
  benchmark: { status: "draft" as const, revision: 1,
    expected_result: "The kitchen lights are off.", setup_mode: "auditor" as const },
};
browserStorage.set("juno.ai-test-suite.v1", JSON.stringify([
  { ...suite[0], title: "Local lights on" }, imported,
]));
const migrated = restoreAiTestSuite(project);
assert.equal(migrated[0].title, "Give me some light",
  "the legacy built-ins are replaced instead of restored from browser storage");
assert.equal(migrated.at(-1)?.id, imported.id,
  "custom/imported v1 situations survive the visible-suite rewrite");
browserStorage.clear();
browserStorage.set("juno.ai-test-suite.v2", JSON.stringify([
  { ...suite[0], title: "Context graph contract" }, imported,
]));
const migratedRepresentationSuite = restoreAiTestSuite(project);
assert.equal(migratedRepresentationSuite[0].title, "Give me some light",
  "saved representation-contract built-ins are visibly replaced by realistic conversations");
assert.equal(migratedRepresentationSuite.at(-1)?.id, imported.id,
  "custom/imported v2 situations survive the realistic-suite rewrite");
browserStorage.clear();
browserStorage.set("juno.ai-test-suite.v3", JSON.stringify([
  { ...suite[0], title: "Give me some light" }, imported,
]));
const migratedHumanDraft = restoreAiTestSuite(project);
assert.equal(migratedHumanDraft[0].expected[0].type, "room_has_light_on",
  "the first human-language draft receives the outcome-level oracle");
assert.equal(migratedHumanDraft.at(-1)?.id, imported.id,
  "custom/imported v3 situations survive the oracle refinement");
browserStorage.clear();
browserStorage.set("juno.ai-test-suite.v4", JSON.stringify([
  { ...suite[0], prompts: ["Set this room to 25 percent"] }, imported,
]));
const migratedPercentageDraft = restoreAiTestSuite(project);
assert.equal(migratedPercentageDraft[0].prompts[0], "Can you give me some light in here?",
  "saved percentage-oriented built-ins are replaced by experiential requests");
assert.equal(migratedPercentageDraft.at(-1)?.id, imported.id,
  "custom/imported v4 situations survive the percentage-free rewrite");
browserStorage.clear();
browserStorage.set("juno.ai-test-suite.v5", JSON.stringify([
  { ...suite[0], benchmark: undefined, verdict: "approved" },
  { ...imported, benchmark: undefined, verdict: "pending" },
]));
const migratedReviewWorkflow = restoreAiTestSuite(project);
assert.equal(migratedReviewWorkflow[0].benchmark.status, "draft",
  "legacy seeded cases return to draft because they have no human-approved run");
assert.equal(migratedReviewWorkflow[1].benchmark.status, "draft",
  "custom review cases migrate as drafts until their request/result pair is explicitly saved");
browserStorage.clear();
const staleMovie = { ...suite.find((scenario) => scenario.id === "seed-15")!,
  expected: [{ id: "old-room-call", type: "tool_called" as const, tool: "room_command" }],
  benchmark: { status: "saved" as const, revision: 1, expected_result: "Old oracle",
    setup_mode: "manual" as const, materialized_at: "seed", saved_at: "seed" } };
browserStorage.set("juno.ai-test-suite.v6", JSON.stringify([suite[0], staleMovie, imported]));
const refreshedSeed = restoreAiTestSuite(project);
const refreshedMovie = refreshedSeed.find((scenario) => scenario.id === "seed-15");
assert.equal(refreshedMovie?.benchmark.revision, 4,
  "an untouched built-in case receives its new benchmark revision from source");
assert.ok(!refreshedMovie?.expected.some((condition) => condition.type === "tool_called"
  && condition.tool === "room_command"),
"the corrected Movie oracle replaces its stale browser-owned seed");
assert.equal(refreshedSeed.at(-1)?.id, imported.id,
  "refreshing source-owned cases preserves custom benchmark drafts");
assert.ok(refreshedSeed.some((scenario) => scenario.id === "seed-24"),
  "an existing browser suite gains built-ins added by a source rewrite");
browserStorage.clear();
appendAiTestScenario(project, imported);
assert.equal(restoreAiTestSuite(project).at(-1)?.id, imported.id,
  "a command-log import is appended to the same browser-owned suite");
assert.equal(consumeImportedSelection("seed-1"), imported.id,
  "opening AI Tests selects the newly imported command");
assert.equal(consumeImportedSelection("seed-1"), "seed-1",
  "the one-shot imported selection is consumed after navigation");

const approval = { status: "saved" as const, approved_by: "human" as const,
  approved_at: "2026-08-22T12:01:00.000Z", approved_run_at: "2026-08-22T12:00:00.000Z",
  saved_at: "2026-08-22T12:01:00.000Z" };
const sharedRevision = { ...imported, title: "Teammate's revised case", custom: true,
  benchmark: { ...imported.benchmark, ...approval, revision: 2 } };
const sharedOnly = { ...imported, id: "shared-only", title: "Shared from another machine",
  benchmark: { ...imported.benchmark, ...approval, revision: 1 } };
const mergedShared = mergeSharedAiTestSuite([
  { ...imported, benchmark: { ...imported.benchmark, ...approval, revision: 1 } },
], [sharedRevision, sharedOnly]);
assert.equal(mergedShared[0].title, "Teammate's revised case",
  "the latest repository-imported saved revision replaces an older browser copy");
assert.equal(mergedShared[1].id, "shared-only",
  "a case authored on another machine becomes visible in AI Tests");
const localDraft = { ...sharedRevision, title: "Unsaved local work",
  benchmark: { ...sharedRevision.benchmark, status: "draft" as const, revision: 3 } };
assert.equal(mergeSharedAiTestSuite([localDraft], [sharedRevision])[0].title,
  "Unsaved local work", "loading shared ground truth never discards a local draft");
const legacyUnapprovedShared = { ...sharedOnly, id: "old-auto-save",
  benchmark: { ...sharedOnly.benchmark, approved_by: undefined, approved_at: undefined,
    approved_run_at: undefined } };
assert.equal(mergeSharedAiTestSuite([], [legacyUnapprovedShared]).length, 0,
  "legacy auto-saved cases without a human-approved run are not accepted as shared truth");

assert.equal(readableMemoryValue({ level: 25, color: "warm", enabled: true }),
  "Level: 25 · Color: warm · Enabled: Yes",
  "memory values are rendered as human language instead of raw JSON");
assert.equal(memoryApplicabilityLabel({ tool: "room_command", command: "all_lights_on",
  field: "level", dayparts: ["night"], time_range: ["21:00", "05:00"] }),
"Room command → All lights on → Level · Night · 21:00–05:00",
"memory applicability explains the target and timing");
assert.equal(memorySubjectLabel(project, { kind: "room", id: 15 }), "Room · Bedroom",
  "memory subjects resolve canonical ids to their current human title");

console.log("AI test suite checks passed");
