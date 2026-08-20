import assert from "node:assert/strict";
import type { Driver } from "../api/types.ts";
import { goingWith, inUse, list } from "./drivers.ts";

const d = (
  driver_id: string,
  opts: { package?: string; parent?: string; devices?: number } = {},
): Driver => ({
  driver_id,
  name: driver_id,
  manufacturer: "",
  version: "1.0.0",
  runtime: "wasm",
  proxies: [],
  origin: "package",
  parent: opts.parent ?? null,
  devices: opts.devices ?? 0,
  readme: null,
  package: opts.package,
});

// One package is a product line. Removing the bridge takes the file, and the file is the
// light and the remote as well.
const hue = [
  d("signify.hue.bridge", { package: "hue.junodrv" }),
  d("signify.hue.light", { package: "hue.junodrv", parent: "signify.hue.bridge" }),
  d("signify.hue.motion", { package: "hue.junodrv", parent: "signify.hue.bridge" }),
  d("vizio.tv", { package: "vizio.junodrv" }),
];
assert.deepEqual(
  goingWith(hue[0], hue).map((x) => x.driver_id).sort(),
  ["signify.hue.bridge", "signify.hue.light", "signify.hue.motion"],
);
// And nothing else's.
assert.deepEqual(goingWith(hue[3], hue).map((x) => x.driver_id), ["vizio.tv"]);

// The parent rule reaches across packages, because the reason is the declaration rather than
// the file: somebody else's bulb driver for this bridge still cannot be adopted without it.
const across = [
  d("acme.bridge", { package: "acme.junodrv" }),
  d("other.bulb", { package: "other.junodrv", parent: "acme.bridge" }),
];
assert.deepEqual(
  goingWith(across[0], across).map((x) => x.driver_id).sort(),
  ["acme.bridge", "other.bulb"],
);
// Not symmetrical, and must not be: a bridge stands on its own.
assert.deepEqual(goingWith(across[1], across).map((x) => x.driver_id), ["other.bulb"]);

// Transitive. A child that is itself a parent takes its own children.
const deep = [
  d("a.hub", { package: "a.junodrv" }),
  d("b.sub", { package: "b.junodrv", parent: "a.hub" }),
  d("c.leaf", { package: "c.junodrv", parent: "b.sub" }),
];
assert.equal(goingWith(deep[0], deep).length, 3);

// The count that decides whether removal is offered at all is over the whole set: a light
// still in the project has to refuse the bridge, or the button offers what core refuses.
const inProject = [
  d("signify.hue.bridge", { package: "hue.junodrv" }),
  d("signify.hue.light", { package: "hue.junodrv", parent: "signify.hue.bridge", devices: 9 }),
];
assert.equal(inUse(inProject[0], inProject), 9);
assert.equal(inUse(inProject[0], null), 0);

assert.equal(list([]), "");
assert.equal(list(["the light"]), "the light");
assert.equal(list(["the light", "the remote"]), "the light and the remote");
assert.equal(
  list(["the light", "the remote", "the sensor"]),
  "the light, the remote and the sensor",
);

console.log("driver removal set ok");
