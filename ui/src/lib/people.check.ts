import assert from "node:assert/strict";
import { enrolmentForm, hasVoice, preferredRecordingType, recordingExtension } from "./people.ts";

assert.equal(preferredRecordingType((mime) => mime === "audio/mp4"), "audio/mp4");
assert.equal(preferredRecordingType(() => false), "");
assert.equal(recordingExtension("audio/webm;codecs=opus"), "webm");
assert.equal(recordingExtension("audio/mp4"), "m4a");
assert.equal(recordingExtension("audio/ogg;codecs=opus"), "ogg");

const form = enrolmentForm("  Sam  ", [
  new Blob(["one"], { type: "audio/webm;codecs=opus" }),
  new Blob(["two"], { type: "audio/mp4" }),
  new Blob(["three"], { type: "audio/ogg;codecs=opus" }),
]);
assert.equal(form.get("name"), "Sam");
assert.equal(form.getAll("audio1").length, 1);
assert.equal(form.getAll("audio2").length, 1);
assert.equal(form.getAll("audio3").length, 1);
assert.equal((form.get("audio1") as File).name, "phrase-1.webm");
assert.equal((form.get("audio2") as File).name, "phrase-2.m4a");
assert.equal((form.get("audio3") as File).name, "phrase-3.ogg");

assert.equal(hasVoice(["Sam"], "sam"), true);
assert.equal(hasVoice(["Alex"], "Sam"), false);

console.log("people enrolment helpers ok");
