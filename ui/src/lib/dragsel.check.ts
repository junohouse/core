/** Run with `npm run check` (node strips the types). Pins the rule a drag out of the device
 *  tree follows: highlight five rows, drag one, and all five move. */
import assert from "node:assert/strict";
import { dragPayload, draggedDevices, draggedRoom, roomPayload } from "./dragsel.ts";

// A row inside the selection carries the whole selection.
assert.equal(dragPayload(2, new Set([1, 2, 3])), "device:1,2,3");
// A row outside it acts on itself alone — the selection is not dragged along behind it.
assert.equal(dragPayload(9, new Set([1, 2, 3])), "device:9");
// Nothing selected at all is still a perfectly good one-row drag.
assert.equal(dragPayload(4, new Set()), "device:4");
// A lone marked row is not a special case.
assert.equal(dragPayload(7, new Set([7])), "device:7");

assert.deepEqual(draggedDevices("device:1,2,3"), [1, 2, 3]);
assert.deepEqual(draggedDevices("device:7"), [7]);
// A driver dragged out of the catalog is a different kind of drop, not a device drag.
assert.equal(draggedDevices("signify.hue.bulb"), null);
// Malformed rather than empty: dropping this must not move device 0.
assert.equal(draggedDevices("device:"), null);
assert.equal(draggedDevices("device:,"), null);

// A room dragged to reorder is a third kind of payload and must not read as either of the
// others — a room id parsed as a device id would move a device nobody touched.
assert.equal(roomPayload(3), "room:3");
assert.equal(draggedRoom("room:3"), 3);
assert.equal(draggedRoom("device:3"), null);
assert.equal(draggedRoom("signify.hue.bulb"), null);
assert.equal(draggedRoom("room:"), null);
assert.equal(draggedDevices(roomPayload(3)), null);

console.log("dragsel ok");
