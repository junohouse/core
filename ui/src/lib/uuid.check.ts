import assert from "node:assert/strict";
import { browserUuid } from "./uuid.ts";

assert.equal(browserUuid(() => "native-uuid"), "native-uuid");

const bytes = Uint8Array.from({ length: 16 }, (_value, index) => index);
assert.equal(
  browserUuid(null, (target) => {
    target.set(bytes);
    return target;
  }),
  "00010203-0405-4607-8809-0a0b0c0d0e0f",
);

console.log("Browser UUID checks passed");
