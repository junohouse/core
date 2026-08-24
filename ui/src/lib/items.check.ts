import assert from "node:assert/strict";
import { connectedDifferently, driversOf, overWhat, products, shelves, waysIn }
  from "./items.ts";
import type { CatalogDriver } from "../api/types.ts";

function d(o: Partial<CatalogDriver> & { driver_id: string; name: string }): CatalogDriver {
  return {
    manufacturer: "", proxies: [], version: "1.0.0", parent: null, devices: 0,
    where: "local", ...o,
  } as CatalogDriver;
}

const LIGHT = { kind: "light", title: "Light", group: "lighting" };
const PLAYER = { kind: "media_player", title: "Media Player", group: "av" };
const TV = { kind: "tv", title: "TV", group: "av" };
const SENSOR = { kind: "sensor", title: "Sensor", group: "environment" };

// The catalog as it actually arrives: a Hue family behind one bridge, an Apple TV reachable
// two ways, a Roku that is a streamer or a television, a lone set, and one of core's own.
const catalog = [
  d({ driver_id: "signify.hue.bridge", name: "Philips Hue Bridge", proxies: ["bridge"],
      product: "Philips Hue", ...LIGHT, devices: 1, connections: ["network"] }),
  d({ driver_id: "signify.hue.light", name: "Philips Hue Light", parent: "signify.hue.bridge",
      proxies: ["light"], ...LIGHT, devices: 9 }),
  d({ driver_id: "signify.hue.motion", name: "Philips Hue Motion Sensor",
      parent: "signify.hue.bridge", proxies: ["sensor"], ...SENSOR }),
  d({ driver_id: "apple.tv", name: "Apple TV", proxies: ["media_player"], ...PLAYER,
      connections: ["network"] }),
  d({ driver_id: "apple.tv.ir", name: "Apple TV (IR)", variant_of: "apple.tv",
      proxies: ["media_player"], ...PLAYER, connections: ["ir_out"] }),
  d({ driver_id: "roku.player", name: "Roku", proxies: ["media_player"], ...PLAYER,
      connections: ["network"] }),
  d({ driver_id: "roku.tv", name: "Roku TV", variant_of: "roku.player",
      proxies: ["tv", "media_player"], ...TV, connections: ["network"] }),
  d({ driver_id: "vizio.tv", name: "VIZIO TV", proxies: ["tv", "media_player"], ...TV,
      where: "remote" }),
  d({ driver_id: "juno.group.light", name: "Light Group", proxies: ["light"], ...LIGHT,
      runtime: "builtin" }),
];

const all = products(catalog);
assert.deepEqual(
  all.map((p) => p.name),
  ["Apple TV", "Light Group", "Philips Hue", "Roku", "VIZIO TV"],
  "one row per product, not per driver, in name order",
);

const hue = all.find((p) => p.name === "Philips Hue")!;
// The package said what it is called and what it is. Neither is readable off the bridge that
// leads it: a bridge is how the lights are reached, not what anybody bought.
assert.deepEqual(hue.kinds.map((k) => k.kind), ["light"]);
assert.equal(hue.children.length, 2);
// Devices across the whole product, so a bridge with none of its own still reads as in use.
assert.equal(hue.devices, 10);

// One Roku, on two shelves. Its `roku.tv` half is a television; its `roku.player` half is not.
const roku = all.find((p) => p.name === "Roku")!;
assert.deepEqual(roku.kinds.map((k) => k.kind), ["media_player", "tv"]);

// A set that also implements `media_player` is still one thing on one shelf. Somebody bought a
// television, and putting it under Media Players as well would double every set in the house.
assert.deepEqual(all.find((p) => p.name === "VIZIO TV")!.kinds.map((k) => k.kind), ["tv"]);

const apple = all.find((p) => p.name === "Apple TV")!;
assert.deepEqual(apple.kinds.map((k) => k.kind), ["media_player"]);
assert.deepEqual(apple.variants.map((v) => v.driver_id), ["apple.tv.ir"]);

// Nothing of the VIZIO is installed; everything of the Hue is.
assert.equal(all.find((p) => p.name === "VIZIO TV")!.remote, true);
assert.equal(hue.remote, false);
assert.equal(all.find((p) => p.name === "Light Group")!.internal, true);

assert.deepEqual(driversOf(apple).map((x) => x.driver_id), ["apple.tv", "apple.tv.ir"]);

// Having a variant is not what makes it another way in — being connected differently is.
assert.deepEqual(waysIn(apple).map((x) => x.driver_id), ["apple.tv.ir"]);
assert.deepEqual(waysIn(roku), [], "a Roku settles itself; offering a choice would be theatre");
assert.deepEqual(waysIn(hue), []);

assert.deepEqual(
  shelves(all).map((s) => [s.title, s.items.map((p) => p.name)]),
  [
    ["Lights", ["Light Group", "Philips Hue"]],
    ["Media Players", ["Apple TV", "Roku"]],
    ["TVs", ["Roku", "VIZIO TV"]],
  ],
  "one shelf per kind, families in working order, and a Roku on both of its",
);

// A kind this build does not recognise stays reachable rather than vanishing, and sorts last.
const odd = products([d({ driver_id: "x.y", name: "X", proxies: ["nonesuch"] })]);
assert.deepEqual(shelves(odd).map((s) => s.title), ["Nonesuches"]);

// Nothing declared at all: the name is what the drivers agree on and the kind is the proxy
// the lead leads with. This is every package written before any of the fields existed.
const inferred = products([
  d({ driver_id: "denon.avr", name: "Denon AVR", proxies: ["receiver"] }),
]);
assert.equal(inferred[0].name, "Denon AVR");
assert.deepEqual(inferred[0].kinds.map((k) => k.kind), ["receiver"]);

// A manifest that points at itself through others must not hang the panel.
const cyclic = products([
  d({ driver_id: "a.one", name: "One", variant_of: "a.two" }),
  d({ driver_id: "a.two", name: "Two", variant_of: "a.one" }),
]);
assert.ok(cyclic.length >= 1);

// The words the choice dialog puts under each answer. A contract's spelling is not one.
assert.equal(overWhat(["network"]), "Over the network");
assert.equal(overWhat(["ir_out"]), "Over an IR emitter");
assert.equal(overWhat(["zigbee"]), "Over the mesh");
assert.equal(overWhat(["mqtt"]), "Over MQTT");
assert.equal(overWhat([]), "");
assert.equal(overWhat(undefined), "");

// A panel reached over TCP or over MQTT is two ways in; one declared connection either side
// that happens to be the same is not.
assert.equal(connectedDifferently(["tcp"], ["mqtt"]), true);
assert.equal(connectedDifferently(["network"], ["network"]), false);
assert.equal(connectedDifferently(undefined, undefined), false,
             "two drivers that declare nothing are not two ways in");

console.log("items.check ok");
