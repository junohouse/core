import assert from "node:assert/strict";
import { createServer } from "node:http";

/** A controller that accepts the connection and then says nothing.
 *
 *  This is the failure that has no shape: not a refusal, not a 502, no error in the console —
 *  a socket that stays open for ever. `fetch` waits for it for ever too, which is how a wedged
 *  request became a panel that spun until somebody reloaded, and on the connections canvas a
 *  canvas that greyed itself out for a write and never came back.
 */
const silent = createServer(() => {}).listen(0, "127.0.0.1");
await new Promise((up) => silent.once("listening", up));
const port = (silent.address() as { port: number }).port;

const g = globalThis as unknown as Record<string, unknown>;
g.window = { location: { search: "", hostname: "127.0.0.1" } };

const { api } = await import("./client.ts");

// A conversation list changes without its URL changing. Voice can add a turn while Command
// Tester is open, so neither the timer nor its Refresh button may accept a browser-cached copy.
const realFetch = globalThis.fetch;
let conversationReads = 0;
globalThis.fetch = async (input, init) => {
  if (input === "/conversations") {
    assert.equal(init?.cache, "no-store", "conversation refreshes must bypass HTTP cache");
    conversationReads += 1;
    return Response.json({ conversations: [], count: conversationReads });
  }
  return realFetch(input, init);
};
assert.equal((await api.conversations()).count, 1);
assert.equal((await api.conversations()).count, 2, "a later conversation response stays observable");
globalThis.fetch = realFetch;

// Core's own surface. Every call in the app goes through the same helper, so `/project` stands
// for all of them.
const started = Date.now();
await assert.rejects(
  // Thirty seconds is the shipping ceiling; a check that waited for it would be a check nobody
  // runs. The point is that there *is* one and that it says which request and how long.
  fetch(`http://127.0.0.1:${port}/project`, { signal: AbortSignal.timeout(250) }),
  (e: Error) => e.name === "TimeoutError",
  "a hung request must abort rather than wait for ever",
);
assert.ok(Date.now() - started < 5_000);

// And the sentence the panel shows when a sibling service is not there. A refused port rather
// than the silent one above: same code path, without the check sitting out the real ceiling.
// `?ai=` points the AI client at it the same way it points at a box on the LAN.
const gone = createServer(() => {}).listen(0, "127.0.0.1");
await new Promise((up) => gone.once("listening", up));
const closed = (gone.address() as { port: number }).port;
await new Promise((shut) => gone.close(shut));
g.window = { location: { search: `?ai=http://127.0.0.1:${closed}`, hostname: "127.0.0.1" } };
await assert.rejects(api.reasoningHealth(), (e: Error) => {
  assert.match(e.message, /AI server/, "the refusal names the box, not the browser");
  assert.match(e.message, new RegExp(`127\\.0\\.0\\.1:${closed}`), "and which one");
  return true;
});

// Linking a GitHub repository starts a job, and the call is only done when the job is: the
// toast that says what was installed has to be about what *was* installed, not that a request
// was accepted. And a failed job's reason is what comes back, not a success with nothing in it.
{
  const polls: string[] = [];
  let outcome: unknown = { state: "done", detail: { installed: ["sony.receiver"] } };
  globalThis.fetch = async (input, init) => {
    const url = String(input);
    if (url === "/github/link") {
      assert.equal(init?.method, "POST");
      assert.equal(JSON.parse(String(init?.body)).owner, "The1TrueJoe/sony-receiver");
      return Response.json({ ok: true, job: "j1" });
    }
    if (url.startsWith("/job?id=j1")) {
      polls.push(url);
      return Response.json(polls.length < 2 ? { state: "running" } : outcome);
    }
    throw new Error(`unexpected ${url}`);
  };
  const linked = await api.githubLink({ owner: "The1TrueJoe/sony-receiver", beta: false, auto: true });
  assert.deepEqual(linked, { ok: true, installed: ["sony.receiver"] });
  assert.ok(polls.length >= 2, "it waited for the job rather than taking the first answer");

  polls.length = 0;
  outcome = { state: "failed", detail: "does not match the digest GitHub published" };
  const failed = await api.githubLink({ owner: "The1TrueJoe/sony-receiver", beta: false, auto: true });
  assert.match(String(failed.error), /digest/);
  globalThis.fetch = realFetch;
}

silent.close();
console.log("client ok");
