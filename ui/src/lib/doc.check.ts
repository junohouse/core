/** Run with `npm run check` (node strips the types). The YAML the editor shows is what a
 *  person and, later, the assistant will read back — if it is malformed nobody notices until
 *  they try to use it. */
import assert from "node:assert/strict";
import {
  conditionOf, fromServer, fromYaml, gateOf, parseSignature, toYaml,
  type Condition, type Doc,
} from "./doc.ts";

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
    after: 22:00
    before: 06:00
action:
  - kind: device
    binding: 22
    command: set_level
    args:
      level: 40
created_by: ui
`,
);

// The code pane is the same document: what it shows must read back as what it was given.
assert.deepEqual(fromYaml(toYaml(rule)).doc, rule);

// A rule read back from the controller arrives alphabetised and carrying its run history.
// It must still show as the document a person would write.
assert.equal(
  toYaml(fromServer({ ...rule, id: 1, runs: 3, last_run: "day1 00:00Z" } as Doc)),
  "id: 1\n" + toYaml(rule),
);

// Nested groups, and a rule that says "A, and either B or C".
const nested: Doc = {
  name: "Evening",
  enabled: true,
  trigger: [{ kind: "time", at: "18:00", days: [1, 2, 3, 4, 5] }],
  condition: [{ kind: "any", of: [
    { kind: "state", binding: 20, key: "temperature_c", op: "lt", value: 19 },
    { kind: "not", of: { kind: "state", binding: 5, key: "on", value: true } },
  ] }],
  action: [{ kind: "room", room: 1, command: "all_lights_off" }],
  created_by: "ui",
};
assert.deepEqual(fromYaml(toYaml(nested)).doc, nested);

// A rule that waits, and one that follows the sun. These are the two the suggestion miner
// writes most, so a person opening one has to see the document they would have written by hand
// rather than a shape only the controller understands.
const waiting: Doc = {
  name: "Hall light off when empty",
  enabled: true,
  trigger: [{ kind: "state_for", binding: 18, key: "detected", to: false, for_seconds: 600 }],
  condition: [{ kind: "state", binding: 22, key: "on", value: true }],
  action: [{ kind: "device", binding: 22, command: "off" }],
  created_by: "suggested",
};
assert.equal(
  toYaml(waiting),
  `name: Hall light off when empty
enabled: true
trigger:
  - kind: state_for
    binding: 18
    key: detected
    to: false
    for_seconds: 600
condition:
  - kind: state
    binding: 22
    key: on
    value: true
action:
  - kind: device
    binding: 22
    command: off
created_by: suggested
`,
);
assert.deepEqual(fromYaml(toYaml(waiting)).doc, waiting);

const dusk: Doc = {
  name: "Porch at dusk",
  enabled: true,
  trigger: [{ kind: "sun", event: "sunset", offset: -30 }],
  condition: [{ kind: "sun_range", after: "sunset", before: "sunrise" }],
  action: [{ kind: "device", binding: 9, command: "on" }],
  created_by: "suggested",
};
assert.deepEqual(fromYaml(toYaml(dusk)).doc, dusk);
// `sunset` and `off` are the two words YAML is most likely to reinterpret — 1.1 read `off` as
// false, and a rule whose command turned into a boolean would save and then never work.
assert.match(toYaml(dusk), /event: sunset/);
assert.equal(fromYaml(toYaml(dusk)).doc?.action[0]?.command, "on");

// A threshold trigger: "when it goes above 24", which needs the comparison on the trigger
// itself rather than a condition doing the real work.
const threshold: Doc = {
  name: "Too warm",
  enabled: true,
  trigger: [{ kind: "state", binding: 20, key: "temperature_c", to: 24, op: "gt" }],
  action: [{ kind: "room", room: 1, command: "all_lights_off" }],
  condition: [],
  created_by: "ui",
};
assert.deepEqual(fromYaml(toYaml(threshold)).doc, threshold);

// A half-typed document is the normal state of a text editor: report it, do not throw.
assert.match(fromYaml("name: [oops").error ?? "", /./);
assert.equal(fromYaml("trigger: not-a-list\nname: x").error, "trigger must be a list");
assert.equal(fromYaml("enabled: true").error, "name must be text");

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

// Conditions the connections canvas draws as a gate. What matters is the round trip: a rule
// saved from the canvas has to read back as the same picture, and a rule the canvas cannot
// draw has to survive being saved from it.
const motion: Condition = { kind: "state", binding: 18, key: "detected", value: true };
const dark: Condition = { kind: "state", binding: 19, key: "bright", value: false };

// A bare list is what the engine already treats as "all of these".
assert.deepEqual(gateOf([motion, dark]).gate,
  { op: "all", terms: [{ binding: 18, key: "detected", to: true },
                       { binding: 19, key: "bright", to: false }] });
assert.deepEqual(gateOf([{ kind: "any", of: [motion, dark] }]).gate?.op, "any");
// `not` holds one condition, so two terms under it are wrapped and unwrapped again.
assert.deepEqual(gateOf(conditionOf({ op: "not", terms: [{ binding: 18, key: "detected", to: true },
                                                         { binding: 19, key: "bright", to: false }] })),
  { gate: { op: "not", terms: [{ binding: 18, key: "detected", to: true },
                               { binding: 19, key: "bright", to: false }] } });
for (const op of ["all", "any", "not"] as const) {
  const gate = { op, terms: [{ binding: 18, key: "detected", to: true }] };
  assert.deepEqual(gateOf(conditionOf(gate)).gate, gate, `${op} did not round trip`);
}

// An empty gate is not a condition. `{kind:"any", of:[]}` is false, and a rule that stopped
// firing because a box on a canvas was still empty would be a very quiet bug.
assert.deepEqual(conditionOf({ op: "any", terms: [] }), []);

// Anything richer is kept whole rather than mangled into terms — and written back untouched.
const whileDark: Condition[] = [{ kind: "sun_range", after: "sunset", before: "sunrise" }];
assert.deepEqual(gateOf(whileDark), { keep: whileDark });
assert.deepEqual(conditionOf(undefined, whileDark), whileDark);
// A group with one drawable term and one that is not: all of it is kept, none of it redrawn.
const mixed: Condition[] = [{ kind: "all", of: [motion, whileDark[0]] }];
assert.deepEqual(gateOf(mixed), { keep: mixed });

console.log("doc.ts ok");
