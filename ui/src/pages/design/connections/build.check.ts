/** Which cables are carrying, read off what each box says it is showing.
 *
 *  The rack case is the one worth pinning down: a chain is only live end to end, and a box on
 *  standby in the middle of it must not light the cable feeding it.
 */

import assert from "node:assert/strict";
import type { Device, Project } from "../../../api/types.ts";
import type { Link } from "../../../lib/links.ts";
import { liveSignals } from "./live.ts";
import type { Wiring } from "./build.ts";
import { inRoom } from "./scope.ts";

const device = (id: number, name: string, values: Record<string, unknown>): Device => ({
  id, name, bindings: [{ id: id * 10, name, kind: "tv", state: "", values }],
} as unknown as Device);

/** rack streamer 1 ─┐
 *  rack streamer 2 ─┴─▶ receiver ─▶ television */
const project = { devices: [
  device(1, "Apple TV", {}),
  device(2, "Roku", {}),
  device(3, "Receiver", { on: true, connection: 101 }),
  device(4, "Television", { on: true, connection: 201 }),
] } as unknown as Project;

const wiring: Wiring = {
  devices: [], control_links: [], layout: {},
  signal_links: [
    { from_device: 1, from_connection: 11, to_device: 3, to_connection: 101 },
    { from_device: 2, from_connection: 21, to_device: 3, to_connection: 102 },
    { from_device: 3, from_connection: 31, to_device: 4, to_connection: 201 },
  ],
};

// The whole path, and only it: the Roku's cable is wired and dark.
assert.deepEqual([...liveSignals(project, wiring)].sort(), [
  "s:1:11:3:101",
  "s:3:31:4:201",
]);

// The receiver on its other input moves the live half of the path with it.
const other = { devices: [
  ...project.devices.slice(0, 2),
  device(3, "Receiver", { on: true, connection: 102 }),
  project.devices[3],
] } as unknown as Project;
assert.deepEqual([...liveSignals(other, wiring)].sort(), [
  "s:2:21:3:102",
  "s:3:31:4:201",
]);

// A set that says it is off is not watching anything, whatever the boxes behind it are doing.
const dark = { devices: [
  ...project.devices.slice(0, 3),
  device(4, "Television", { on: false, connection: 201 }),
] } as unknown as Project;
assert.deepEqual([...liveSignals(dark, wiring)], []);

// And a television on an input nothing is plugged into ends the walk rather than guessing.
const bare = { devices: [
  ...project.devices.slice(0, 3),
  device(4, "Television", { on: true, connection: 209 }),
] } as unknown as Project;
assert.deepEqual([...liveSignals(bare, wiring)], []);

/** A room's drawing: the kitchen keypad drives the den lamp, and the den keypad drives it too.
 *
 *  ┌ Kitchen ┐        ┌──── Den ────┐
 *  │ keypad 1├───────▶│ lamp 3      │
 *  └─────────┘  ┌────▶│             │
 *    ┌ Den ─────┴┐    └─────────────┘
 *    │ keypad 2  │
 *    └───────────┘
 */
const house = {
  rooms: [
    { id: 1, title: "Kitchen", bindings: [10] },
    { id: 2, title: "Den", bindings: [20, 30] },
  ],
  devices: [
    { id: 1, name: "Kitchen keypad", bindings: [{ id: 10, kind: "keypad" }] },
    { id: 2, name: "Den keypad", bindings: [{ id: 20, kind: "keypad" }] },
    { id: 3, name: "Den lamp", bindings: [{ id: 30, kind: "light" }] },
  ],
} as unknown as Project;

const link = (binding: number, target: number): Link => ({
  source: { kind: "key", binding, key: 1, action: "press" },
  command: "toggle", args: {}, targets: [{ kind: "binding", id: target }],
});
const unwired: Wiring = { devices: [], control_links: [], signal_links: [], layout: {} };

// Both ends in the den: both are on the den's drawing.
const inside = [link(20, 30)];
assert.equal(inRoom(house, unwired, inside, 2, 2), true);
assert.equal(inRoom(house, unwired, inside, 2, 3), true);

// Driven from the kitchen instead, the lamp is a box with no line reaching it — the keypad
// holding the other end is on the kitchen's drawing. Neither room draws half a line.
const across = [link(10, 30)];
assert.equal(inRoom(house, unwired, across, 2, 3), false);
assert.equal(inRoom(house, unwired, across, 1, 1), false);

// A lamp on a relay in a rack somewhere else stays: `buildGraph` draws the rack with it.
const racked: Wiring = { ...unwired, control_links: [{ device: 3, control: 30, to: 99 }] };
assert.equal(inRoom(house, racked, across, 2, 3), true);

// And a device is never on another room's drawing, however it is wired.
assert.equal(inRoom(house, racked, inside, 1, 3), false);

console.log("build.check: ok");
