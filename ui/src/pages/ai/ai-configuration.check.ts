import assert from "node:assert/strict";
import { AI_CONFIGURATION_PAGES } from "./model.ts";

assert.deepEqual(
  AI_CONFIGURATION_PAGES,
  [
    { id: "commands", label: "Command Tester" },
    { id: "tests", label: "AI Tests" },
    { id: "memory", label: "Memory" },
  ],
  "the single AI Configuration destination owns the three former top-level pages",
);
assert.equal(new Set(AI_CONFIGURATION_PAGES.map((page) => page.id)).size, 3);

console.log("AI configuration navigation checks passed");
