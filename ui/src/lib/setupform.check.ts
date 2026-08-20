import assert from "node:assert/strict";
import { withDefaults } from "./setupform.ts";

const address = { name: "address", default: "192.168.1.175" };

// The case this exists for: a VIZIO added from Discovery opened a form asking for the address
// it was found at, because the default was drawn and never submitted.
assert.deepEqual(withDefaults([address], {}), { address: "192.168.1.175" });

// Typing wins. A default must never overwrite an answer somebody gave.
assert.deepEqual(withDefaults([address], { address: "10.0.0.9" }), { address: "10.0.0.9" });

// An empty answer is an answer — somebody cleared the box on purpose.
assert.deepEqual(withDefaults([address], { address: "" }), { address: "" });

// Nothing to default to, nothing added.
assert.deepEqual(withDefaults([{ name: "code" }], {}), {});
assert.deepEqual(withDefaults([{ name: "code", default: null }], {}), {});

// Other answers are carried through untouched.
assert.deepEqual(
  withDefaults([address, { name: "port", default: 9000 }], { code: "1234" }),
  { address: "192.168.1.175", port: "9000", code: "1234" },
);

console.log("setup form defaults ok");
