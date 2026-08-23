import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { AI_CONFIGURATION_PAGES } from "./model.ts";

assert.deepEqual(
  AI_CONFIGURATION_PAGES,
  [
    { id: "system", label: "System Prompt" },
    { id: "commands", label: "Command Tester" },
    { id: "tests", label: "AI Tests" },
    { id: "memory", label: "Memory" },
  ],
  "AI Configuration exposes system behavior alongside the three former top-level pages",
);
assert.equal(new Set(AI_CONFIGURATION_PAGES.map((page) => page.id)).size, 4);

const systemPromptPage = readFileSync(new URL("./SystemPromptPage.tsx", import.meta.url), "utf8");
for (const tab of ["Active Prompt", "Template", "Fields", "Tools"]) {
  assert.match(systemPromptPage, new RegExp(`label: "${tab}"`), `the System Prompt page owns its ${tab} tab`);
}
assert.match(systemPromptPage, /api\.saveAiSystem/, "changes activate through Core's atomic save API");
assert.match(systemPromptPage, /runtime_context/, "the editor explains its live runtime field");
assert.match(systemPromptPage, /Parameter schema/, "tool parameter schemas are editable");
assert.match(systemPromptPage, /execution contract stays fixed in Core/, "the UI distinguishes model metadata from execution");

const credentialControl = readFileSync(new URL("./ApiKeySubmit.tsx", import.meta.url), "utf8");
assert.match(credentialControl, /type="password"/, "the submitted key must stay masked");
assert.match(credentialControl, /Submit API key/, "AI Configuration owns the submit action");
assert.doesNotMatch(
  credentialControl,
  /type="text"[^>]*api[_-]?key|show.*api[_-]?key/i,
  "the credential control must not grow a reveal path",
);

console.log("AI configuration navigation checks passed");
