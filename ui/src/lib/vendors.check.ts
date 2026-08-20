import assert from "node:assert/strict";
import { byVendor, sharedName, withoutPrefix } from "./vendors.ts";

assert.equal(sharedName(["Philips Hue Bridge", "Philips Hue Colour Bulb"]), "Philips Hue");
assert.equal(sharedName(["Roku TV", "Roku"]), "Roku");
// Whole words. A shared run of characters would call these both `Scr`.
assert.equal(sharedName(["Screen", "Screenshot"]), "Screen");
assert.equal(sharedName(["Denon AVR", "Marantz AVR"]), "Denon AVR");
assert.equal(sharedName([]), "");

const drivers = [
  { id: "signify.hue.bridge", name: "Philips Hue Bridge" },
  { id: "signify.hue.bulb.color", name: "Philips Hue Color Bulb" },
  { id: "signify.hue.motion", name: "Philips Hue Motion Sensor" },
  { id: "vizio.tv", name: "VIZIO TV" },
  { id: "roku.player", name: "Roku" },
  { id: "roku.tv", name: "Roku TV" },
];
const grouped = byVendor(drivers, (d) => d.id, (d) => [d.name]);

assert.deepEqual(
  grouped.map((g) => [g.label, g.entries.length]),
  [["Philips Hue", 3], ["Roku", 2], ["VIZIO TV", 1]],
  "one group per vendor, labelled by what its products agree on, in name order",
);

// A vendor with one driver keeps its own name and is not given a heading of its own.
assert.equal(grouped[2].vendor, "vizio");
assert.equal(grouped[2].entries.length, 1);

assert.equal(withoutPrefix("Philips Hue Colour Bulb", "Philips Hue"), "Colour Bulb");
assert.equal(withoutPrefix("Philips Hue Bridge", "Philips Hue"), "Bridge");
// Exactly the heading: keep it, because a blank row is worse than a repeated one.
assert.equal(withoutPrefix("Roku", "Roku"), "Roku");
// Not actually prefixed, or prefixed only by a partial word.
assert.equal(withoutPrefix("Ecobee Thermostat", "Philips Hue"), "Ecobee Thermostat");
assert.equal(withoutPrefix("Screenshot", "Screen"), "Screenshot");
assert.equal(withoutPrefix("Denon AVR", ""), "Denon AVR");

// A vendor whose single root brings its family with it: the label is what the whole family
// agrees on, not the root's own name — the bulbs under a bridge should not repeat `Philips
// Hue`, and they cannot be asked to drop `Philips Hue Bridge` because that is not their prefix.
const withKids = byVendor(
  [{ id: "signify.hue.bridge", names: ["Philips Hue Bridge", "Philips Hue Color Bulb",
                                       "Philips Hue Motion Sensor"] }],
  (d) => d.id,
  (d) => d.names,
);
assert.equal(withKids[0].label, "Philips Hue");
assert.equal(withoutPrefix("Philips Hue Color Bulb", withKids[0].label), "Color Bulb");

console.log("vendor grouping ok");
