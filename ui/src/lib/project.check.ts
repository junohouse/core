import assert from "node:assert/strict";
import { sourceEdges } from "./project.ts";

const tv = {
  id: 2, name: "Screen", kind: "tv",
  states: [{ key: "mute", title: "Muted", type: "bool" },
           { key: "online", title: "Reachable", type: "bool" }],
} as never;
const player = {
  id: 1, name: "VIZIO", kind: "media_player",
  states: [{ key: "mute", title: "Muted", type: "bool" }],
} as never;

// Both edges of a boolean, because they are two lines an installer draws.
assert.deepEqual(
  sourceEdges(tv).map((e) => [e.label, e.to]),
  [["Muted", true], ["Not muted", false]],
);

// `online` is not something to wire a rule to.
assert.equal(sourceEdges(tv).some((e) => e.key === "online"), false);

// A VIZIO is a media_player *and* a tv, and both contracts carry `mute` — so unqualified the
// block listed `Muted` twice with no way to tell which was which.
assert.deepEqual(
  [...sourceEdges(player, true), ...sourceEdges(tv, true)].map((e) => e.label),
  ["VIZIO · Muted", "VIZIO · Not muted", "Screen · Muted", "Screen · Not muted"],
);

// A keypad's presses are keys, not state edges.
assert.deepEqual(sourceEdges({ id: 3, name: "K", kind: "keypad", states: [] } as never), []);

console.log("source edges ok");
