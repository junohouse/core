import assert from "node:assert/strict";

/** One stream for the whole page, however many panes are reading it.
 *
 *  The bug this pins: a browser allows six connections per origin over HTTP/1.1, a stream never
 *  ends, and six panes each opening their own left nothing for `fetch` — the connections canvas
 *  dimmed itself for a write it could not send and stayed dimmed until a reload.
 */

let opened = 0;
let live: Fake | null = null;
const timers: (() => void)[] = [];

class Fake {
  static readonly OPEN = 1;
  static readonly CLOSED = 2;
  readyState = 1;
  onopen: (() => void) | null = null;
  onerror: (() => void) | null = null;
  onmessage: ((e: { data: string }) => void) | null = null;
  url: string;
  constructor(url: string) { this.url = url; opened += 1; live = this; }
}

const g = globalThis as unknown as Record<string, unknown>;
g.EventSource = Fake;
g.window = {
  dispatchEvent: () => true,
  setTimeout: (f: () => void) => timers.push(f),
  clearTimeout: () => {},
};

const { houseStream } = await import("./ui.ts");

const bus = houseStream();
assert.equal(opened, 1);
assert.equal(live!.url, "/events");
assert.equal(houseStream(), bus, "a second pane joins the stream already open");
assert.equal(opened, 1, "six panes must not be six sockets");

const read: string[] = [];
const shell = () => read.push("shell");
const canvas = () => read.push("canvas");
bus.subs.add(shell);
bus.subs.add(canvas);

live!.onmessage!({ data: '{"revision":1}' });
live!.onmessage!({ data: '{"revision":1}' });
assert.equal(timers.length, 1, "one revision, one wake — a burst is coalesced");
timers.pop()!();
assert.deepEqual(read, ["shell", "canvas"], "every pane reads, once each");

// A pane that goes away stops being read for; the rest carry on.
bus.subs.delete(shell);
live!.onmessage!({ data: '{"revision":2}' });
timers.pop()!();
assert.deepEqual(read, ["shell", "canvas", "canvas"]);

console.log("ui ok");
