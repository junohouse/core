import assert from "node:assert/strict";
import { revisionOfSse } from "./sse.ts";

assert.equal(revisionOfSse('{"revision":42}'), 42);
assert.equal(revisionOfSse('{"revision":0}'), 0);
assert.equal(revisionOfSse('{"revision":"42"}'), null);
assert.equal(revisionOfSse('{"sensor":{"detected":true}}'), null);
assert.equal(revisionOfSse("not json"), null);

console.log("sse ok");
