import assert from "node:assert/strict";
import type { HouseSnapshot, Project } from "../../api/types.ts";
import { evaluateExpectations } from "./evaluate.ts";
import { seedScenarios } from "./scenarios.ts";

const project = { rooms: [
  "Foyer", "Office", "Bathroom", "Kitchen", "Bedroom", "Hallway", "Living Room",
  "Guest Bedroom", "Deck", "Back Porch",
].map((title, index) => ({ id: index + 1, title })) } as unknown as Project;
const suite = seedScenarios(project);
assert.equal(suite.length, 20, "the built-in review suite always starts with 20 scenarios");
assert.deepEqual(suite.map((scenario) => scenario.complexity), [
  1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5,
], "complexity rises evenly across the suite");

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

const noChanges = evaluateExpectations(
  [{ id: "none", type: "no_changes" }], snapshot(0), snapshot(25), [],
);
assert.equal(noChanges[0].passed, false, "a raw level mutation fails no_changes");

const staleTitle = evaluateExpectations(
  [{ id: "stale", type: "room_lights", room: "Old Bedroom", state: "on" }],
  snapshot(0), snapshot(25), [],
);
assert.equal(staleTitle[0].passed, false);
assert.match(staleTitle[0].detail, /current title/i,
  "a renamed room is surfaced for manual repair instead of matching an import key");

console.log("AI test suite checks passed");
