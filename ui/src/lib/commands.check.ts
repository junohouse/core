import assert from "node:assert/strict";
import { deviceCommandArguments } from "./commands.ts";

const bathroom = { id: 125, name: "Lights", room: "Bathroom" };
const hallway = { id: 130, name: "Lights", room: "Hallway" };

assert.deepEqual(deviceCommandArguments(bathroom, "on"), {
  device: "125", command: "on", args: {},
});
assert.notEqual(
  deviceCommandArguments(bathroom, "on").device,
  deviceCommandArguments(hallway, "on").device,
  "duplicate display names must still address different bindings",
);

console.log("command targets ok");
