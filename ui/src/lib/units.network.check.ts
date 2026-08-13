// `npm run check`. Small, but every one of these has a plausible-looking wrong answer.
import assert from "node:assert/strict";
import { ago, bytes, offers, uptime } from "./units.network.ts";

assert.equal(bytes(0), "0 B");
assert.equal(bytes(512), "512 B");
assert.equal(bytes(1024), "1.0 KiB");
// The one that matters: a 16GiB machine must not read as 17.2 of anything.
assert.equal(bytes(17179869184), "16.0 GiB");

assert.equal(uptime(30), "under a minute");
assert.equal(uptime(90), "1m");
assert.equal(uptime(3700), "1h 1m");
assert.equal(uptime(2605286), "30d 3h");

assert.equal(ago(0), "never");
assert.equal(ago(Math.floor(Date.now() / 1000)), "just now");
// Seconds, not milliseconds. Passing a millisecond timestamp would read as "just now" forever;
// passing a second one to a millisecond API lands in 1970.
assert.equal(ago(Math.floor(Date.now() / 1000) - 7200), "2 hours ago");

assert.equal(offers([80, 443, 22]), "web UI, SSH");
assert.equal(offers([23]), "telnet");
assert.equal(offers([]), "no known service");

console.log("units.network ok");
