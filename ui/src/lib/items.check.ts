import assert from "node:assert/strict";
import { byGroup, driversOf, products } from "./items.ts";
import type { CatalogDriver } from "../api/types.ts";

function d(o: Partial<CatalogDriver> & { driver_id: string; name: string }): CatalogDriver {
  return {
    manufacturer: "", proxies: [], version: "1.0.0", parent: null, devices: 0,
    where: "local", ...o,
  } as CatalogDriver;
}

// The catalog as it actually arrives: a Hue family behind one bridge, an Apple TV reachable
// two ways, a lone television, and one of core's own.
const catalog = [
  d({ driver_id: "signify.hue.bridge", name: "Philips Hue Bridge", proxies: ["bridge"],
      product: "Philips Hue", kind: "light", group: "lighting", devices: 1 }),
  d({ driver_id: "signify.hue.light", name: "Philips Hue Light", parent: "signify.hue.bridge",
      proxies: ["light"], kind: "light", group: "lighting", devices: 9 }),
  d({ driver_id: "signify.hue.motion", name: "Philips Hue Motion Sensor",
      parent: "signify.hue.bridge", proxies: ["sensor"], kind: "sensor", group: "environment" }),
  d({ driver_id: "apple.tv", name: "Apple TV", proxies: ["media_player"],
      kind: "media_player", group: "av" }),
  d({ driver_id: "apple.tv.ir", name: "Apple TV (IR)", variant_of: "apple.tv",
      proxies: ["media_player"], kind: "media_player", group: "av" }),
  d({ driver_id: "vizio.tv", name: "VIZIO TV", proxies: ["tv", "media_player"],
      kind: "tv", group: "av", where: "remote" }),
  d({ driver_id: "juno.group.light", name: "Light Group", proxies: ["light"],
      kind: "light", group: "lighting", runtime: "builtin" }),
];

const all = products(catalog);
assert.deepEqual(
  all.map((p) => p.name),
  ["Apple TV", "Light Group", "Philips Hue", "VIZIO TV"],
  "one row per product, not per driver, in name order",
);

const hue = all.find((p) => p.name === "Philips Hue")!;
// The package said what it is called and what it is. Neither is readable off the bridge that
// leads it: a bridge is how the lights are reached, not what anybody bought.
assert.equal(hue.kind, "light");
assert.equal(hue.group, "lighting");
assert.equal(hue.children.length, 2);
assert.equal(hue.variants.length, 0);
// Devices across the whole product, so a bridge with none of its own still reads as in use.
assert.equal(hue.devices, 10);

const apple = all.find((p) => p.name === "Apple TV")!;
assert.equal(apple.lead.driver_id, "apple.tv");
assert.deepEqual(apple.variants.map((v) => v.driver_id), ["apple.tv.ir"]);
assert.equal(apple.children.length, 0);

// Nothing of the VIZIO is installed; everything of the Hue is.
assert.equal(all.find((p) => p.name === "VIZIO TV")!.remote, true);
assert.equal(hue.remote, false);
assert.equal(all.find((p) => p.name === "Light Group")!.internal, true);
assert.equal(hue.internal, false);

assert.deepEqual(driversOf(apple).map((x) => x.driver_id), ["apple.tv", "apple.tv.ir"]);

assert.deepEqual(
  byGroup(all).map((s) => [s.title, s.items.map((p) => p.name)]),
  [["Lighting", ["Light Group", "Philips Hue"]], ["Audio & Video", ["Apple TV", "VIZIO TV"]]],
  "shelves in working order, and an empty one is not a heading",
);

// A driver whose kind this build does not recognise stays reachable rather than vanishing.
const odd = products([d({ driver_id: "x.y", name: "X", proxies: ["nonesuch"] })]);
assert.equal(odd[0].group, "other");
assert.deepEqual(byGroup(odd).map((s) => s.title), ["Other"]);

// Nothing declared at all: the name is what the drivers agree on and the kind is the proxy
// the lead leads with. This is every package written before any of the three fields existed.
const inferred = products([
  d({ driver_id: "roku.player", name: "Roku", proxies: ["media_player"], group: "av" }),
  d({ driver_id: "roku.tv", name: "Roku TV", variant_of: "roku.player", proxies: ["tv"] }),
]);
assert.equal(inferred[0].name, "Roku");
assert.equal(inferred[0].kind, "media_player");

// A manifest that points at itself through others must not hang the panel. Whatever rows come
// out, the call has to come back.
const cyclic = products([
  d({ driver_id: "a.one", name: "One", variant_of: "a.two" }),
  d({ driver_id: "a.two", name: "Two", variant_of: "a.one" }),
]);
assert.ok(cyclic.length >= 1);

console.log("items.check ok");
