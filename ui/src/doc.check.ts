/** Run with `npm run check` (node strips the types). The YAML the editor shows is what a
 *  person and, later, the assistant will read back — if it is malformed nobody notices until
 *  they try to use it. */
import assert from "node:assert/strict";
import { fromServer, parseSignature, toYaml, type Doc } from "./doc.ts";

const rule: Doc = {
  name: "Motion light",
  enabled: true,
  trigger: [{ kind: "state", binding: 18, key: "detected", to: true }],
  condition: [{ kind: "time_range", after: "22:00", before: "06:00" }],
  action: [{ kind: "device", binding: 22, command: "set_level", args: { level: 40 } }],
  created_by: "ui",
};

assert.equal(
  toYaml(rule),
  `name: Motion light
enabled: true
trigger:
  - kind: state
    binding: 18
    key: detected
    to: true
condition:
  - kind: time_range
    after: "22:00"
    before: "06:00"
action:
  - kind: device
    binding: 22
    command: set_level
    args:
      level: 40
created_by: ui
`,
);

// A rule read back from the controller arrives alphabetised and carrying its run history.
// It must still show as the document a person would write.
assert.equal(
  toYaml(fromServer({ ...rule, id: 1, runs: 3, last_run: "day1 00:00Z" } as Doc)),
  "id: 1\n" + toYaml(rule),
);

// A scheduled rule: the times stay strings, and a comparison reads in the document's order.
assert.equal(
  toYaml({
    name: "Wake",
    trigger: [{ kind: "time", at: "07:00", days: [1, 2, 3, 4, 5] }],
    condition: [{ kind: "state", binding: 20, key: "temperature_c", op: "lt", value: 19 }],
  }),
  `name: Wake
trigger:
  - kind: time
    at: "07:00"
    days:
      - 1
      - 2
      - 3
      - 4
      - 5
condition:
  - kind: state
    binding: 20
    key: temperature_c
    op: lt
    value: 19
`,
);

// An empty rule still has to render as valid YAML, or the pane is broken while you build.
assert.equal(toYaml({ trigger: [], args: {} }), "args: {}\ntrigger: []\n");
// `on` and `off` are YAML booleans; a command named `off` must survive the round trip.
assert.equal(toYaml({ command: "off" }), 'command: "off"\n');

assert.deepEqual(parseSignature("on"), []);
assert.deepEqual(parseSignature("set_level(level=0-100,ramp_ms?)"), [
  { name: "level", optional: false, values: [], min: 0, max: 100 },
  { name: "ramp_ms", optional: true, values: [] },
]);
assert.deepEqual(parseSignature("set_mode(mode=heat|cool|auto)"), [
  { name: "mode", optional: false, values: ["heat", "cool", "auto"] },
]);
// Negative bounds are written the same way, and `-40-120` is two numbers, not three.
assert.deepEqual(parseSignature("set_target(celsius=-40-120)"), [
  { name: "celsius", optional: false, values: [], min: -40, max: 120 },
]);

console.log("doc.ts ok");
