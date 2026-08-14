import type { Binding, Device, Project, Room, Scene } from "../../api/types.ts";
import {
  COLOUR_PRESETS,
  colourFromPreset,
  compileLightSteps,
  preservedSceneSteps,
  sceneLights,
  settingForLight,
  type EditableLight,
} from "./model.ts";

const assert = (condition: unknown, message: string) => {
  if (!condition) throw new Error(message);
};

const room = { id: 1, title: "Living Room", bindings: [11, 12, 13] } as Room;
const command = (name: string, params: Binding["commands"][number]["params"] = []) => ({
  name, title: name, signature: name, params,
});
const binding = (id: number, commands: Binding["commands"], values = {}): Binding => ({
  id, name: `Light ${id}`, kind: "light", state: "", values, commands,
  states: [], events: [], capabilities: {}, results: null, room: room.title,
});
const device = (id: number, binding: Binding, is_group = false) => ({
  id, name: binding.name, driver_id: "test.light", dummy: false, simulated: false,
  simulated_from: null, aliases: [], description: "", notes: [], facts: {}, properties: {},
  inherited: {}, missing: [], parent: null, children: [], group: null, members: [], is_group,
  bindings: [binding],
}) as Device;

const dimmer = binding(11, [
  command("on"), command("off"),
  command("set_level", [{ name: "level", type: "u8", optional: false, min: 0, max: 100,
    values: [], doc: "" }]),
  command("set_cct", [{ name: "kelvin", type: "u32", optional: false, min: 2700, max: 4000,
    values: [], doc: "" }]),
], { level: 62, kelvin: 3000 });
const colour = binding(12, [
  command("on"), command("off"),
  command("set_color", [
    { name: "hue", type: "f32", optional: false, min: 0, max: 360, values: [], doc: "" },
    { name: "sat", type: "f32", optional: false, min: 0, max: 100, values: [], doc: "" },
  ]),
], { on: true, hue: 120, sat: 40 });
const grouped = binding(13, [command("on"), command("off")]);
const project = {
  rooms: [room], devices: [device(21, dimmer), device(22, colour), device(23, grouped, true)],
  scenes: [], automations: [],
} as unknown as Project;

const lights = sceneLights(project, [room.id]);
assert(lights.length === 2, `individual lights only: ${lights.map((light) => light.binding.id)}`);
assert(lights[0].kelvin?.min === 2700 && lights[0].kelvin?.max === 4000,
  `resolved kelvin range: ${JSON.stringify(lights[0].kelvin)}`);

const existing = {
  id: 7, key: "relax", title: "Relax", rooms: [room.id],
  steps: [
    { binding: 11, command: "set_level", args: { level: 28 } },
    { binding: 11, command: "set_cct", args: { kelvin: 2800 } },
  ],
} as Scene;
const existingSetting = settingForLight(lights[0], existing, false);
assert(existingSetting.included && existingSetting.level === 28, "existing level opens exactly");
assert(existingSetting.colourEnabled && existingSetting.colour.mode === "cct"
  && existingSetting.colour.kelvin === 2800, "existing colour temperature opens exactly");

const steps = compileLightSteps(lights, {
  11: existingSetting,
  12: { included: true, level: 100, colourEnabled: true,
    colour: { mode: "hs", hue: 205, sat: 72 } },
});
assert(steps.some((step) => step.binding === 11 && step.command === "set_level"
  && step.args.level === 28), "dimmer level compiles");
assert(steps.some((step) => step.binding === 11 && step.command === "set_cct"
  && step.args.kelvin === 2800), "warmth compiles beside level");
assert(steps.some((step) => step.binding === 12 && step.command === "on"),
  "non-dimming colour light turns on");
assert(steps.some((step) => step.binding === 12 && step.command === "set_color"
  && step.args.hue === 205), "full colour compiles");

const off = compileLightSteps([lights[0]], {
  11: { ...existingSetting, level: 0 },
});
assert(off.length === 1 && off[0].command === "off", `off is one step alone: ${JSON.stringify(off)}`);

const cctLight = lights[0] as EditableLight;
const daylight = colourFromPreset(cctLight, COLOUR_PRESETS.find((preset) => preset.id === "daylight")!);
assert(daylight?.mode === "cct" && daylight.kelvin === 4000,
  `preset clamps to the fitting: ${JSON.stringify(daylight)}`);
const dual = { ...lights[0], colour: true };
const ocean = colourFromPreset(dual, COLOUR_PRESETS.find((preset) => preset.id === "ocean")!);
assert(ocean?.mode === "hs" && ocean.hue === 205,
  `named colours use the colour channel on a dual-mode bulb: ${JSON.stringify(ocean)}`);

const switchedOff = { ...lights[1], binding: { ...lights[1].binding, values: { on: false } } };
assert(settingForLight(switchedOff, undefined, true).level === 0,
  "a new scene opens an off switch as off");

const future = { ...existing, steps: [
  ...existing.steps,
  { binding: 11, command: "fade_to", args: { seconds: 5 } },
  { binding: 13, command: "on", args: {} },
] } as Scene;
const preserved = preservedSceneSteps(project, future);
assert(preserved.some((step) => step.command === "fade_to"), "future light commands survive editing");
assert(preserved.some((step) => step.binding === 13), "group steps survive fixture editing");
const onlyFuture = { ...existing, steps: [
  { binding: 11, command: "fade_to", args: { seconds: 5 } },
] } as Scene;
assert(!settingForLight(lights[0], onlyFuture, false).included,
  "an unknown command does not invent a brightness step when edited");

console.log("scene editor model ok");
