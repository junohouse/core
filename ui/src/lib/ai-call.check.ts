import assert from "node:assert/strict";
import { aiCallOutcome, aiCallSummary } from "./ai-call.ts";

const failed = {
  name: "house_command",
  arguments: { command: "all_lights_off" },
  result: { error: "exception action is missing" },
};
assert.equal(aiCallSummary(failed), "house_command · all_lights_off");
assert.deepEqual(aiCallOutcome(failed), {
  kind: "failed",
  label: "Failed",
  detail: "exception action is missing",
});

assert.equal(aiCallOutcome({ result: { ok: true } }).label, "Executed");
assert.equal(aiCallOutcome({ result: { reading: true } }).label, "Read");
assert.equal(aiCallOutcome({ result: {} }).label, "No result");

console.log("AI call outcomes ok");
