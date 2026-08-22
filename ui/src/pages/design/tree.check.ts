import assert from "node:assert/strict";
import type { Binding, Device } from "../../api/types.ts";
import { summaryOf } from "./tree.ts";

const binding = (kind: string, state: string, values: Record<string, unknown>): Binding => ({
  id: 1, name: kind, kind, state, values,
  commands: [], states: [], events: [], room: null,
});

const device = (bindings: Binding[]): Device => ({
  id: 1, name: "Living Room", driver_id: "vizio.tv",
  dummy: false, simulated: false, simulated_from: null,
  aliases: [], description: "", notes: [], facts: {},
  properties: {}, inherited: {}, missing: [],
  parent: null, children: [], group: null, members: [], is_group: false,
  bindings,
} as unknown as Device);

// The one this exists for. A VIZIO declares the player first and the television second, so the
// first binding with anything to say was SmartCast — and "stopped" is true of SmartCast and the
// opposite of true about a television that is on and showing HDMI 2.
const tv = device([
  binding("media_player", "stopped", { online: true, transport: "stopped" }),
  binding("tv", "on", { on: true, connection: 1002 }),
]);
assert.equal(summaryOf(tv), "on");

// And when it really is off, that is what it says — power is still the binding that answers.
const off = device([
  binding("media_player", "stopped", { online: true, transport: "stopped" }),
  binding("tv", "off", { on: false, connection: 1002 }),
]);
assert.equal(summaryOf(off), "off");

// Nothing reports power: the first binding with something to say still speaks, because a
// sensor saying "20.5°" beats a row saying nothing at all.
const sensor = device([
  binding("sensor", "—", {}),
  binding("sensor", "20.5°", { celsius: 20.5 }),
]);
assert.equal(summaryOf(sensor), "20.5°");

// Nothing to say at all is empty rather than a dash.
assert.equal(summaryOf(device([binding("bridge", "—", {})])), "");
assert.equal(summaryOf(device([])), "");

console.log("device summary ok");
