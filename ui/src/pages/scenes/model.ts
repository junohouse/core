import type { Binding, Device, Project, Room, Scene, SceneStep } from "../../api";

export type SceneColour =
  | { mode: "hs"; hue: number; sat: number }
  | { mode: "cct"; kelvin: number };

export type EditableLight = {
  binding: Binding;
  device: Device;
  room: Room;
  level: boolean;
  colour: boolean;
  cct: boolean;
  kelvin: { min: number; max: number } | undefined;
};

export type LightSetting = {
  included: boolean;
  level: number;
  colourEnabled: boolean;
  colour: SceneColour;
};

export type ColourPreset = {
  id: string;
  name: string;
  hint: string;
  kind: "white" | "colour";
  kelvin?: number;
  hue: number;
  sat: number;
};

/** A short, house-shaped palette rather than every colour in a rainbow. Colour-capable lights
 * receive hue/saturation; tunable-white lights receive the matching useful temperature. */
export const COLOUR_PRESETS: ColourPreset[] = [
  { id: "candle", name: "Candle", hint: "Very warm evening light", kind: "white",
    kelvin: 2200, hue: 28, sat: 72 },
  { id: "warm", name: "Warm", hint: "Comfortable warm white", kind: "white",
    kelvin: 2700, hue: 38, sat: 38 },
  { id: "soft", name: "Soft", hint: "Soft white", kind: "white",
    kelvin: 3000, hue: 42, sat: 22 },
  { id: "neutral", name: "Neutral", hint: "Balanced task light", kind: "white",
    kelvin: 4000, hue: 45, sat: 8 },
  { id: "daylight", name: "Daylight", hint: "Cool daylight white", kind: "white",
    kelvin: 6500, hue: 210, sat: 24 },
  { id: "amber", name: "Amber", hint: "Rich amber colour", kind: "colour",
    kelvin: 2200, hue: 30, sat: 92 },
  { id: "ocean", name: "Ocean", hint: "Cool blue colour", kind: "colour",
    kelvin: 6500, hue: 205, sat: 72 },
];

const has = (binding: Binding, command: string) =>
  binding.commands.some((candidate) => candidate.name === command);

const command = (binding: Binding, name: string) =>
  binding.commands.find((candidate) => candidate.name === name);

/** Individual room lights in the editor's scope. Core groups are intentionally excluded: a
 * scene should not send one level to a group and then race it with the member levels below. */
export function sceneLights(project: Project, rooms: number[]): EditableLight[] {
  const roomByBinding = new Map<number, Room>();
  for (const room of project.rooms) {
    for (const binding of room.bindings) roomByBinding.set(binding, room);
  }
  const roomSet = new Set(rooms);
  const allRooms = rooms.length === 0;
  const out: EditableLight[] = [];
  for (const device of project.devices) {
    if (device.is_group) continue;
    for (const binding of device.bindings) {
      const room = roomByBinding.get(binding.id);
      if (binding.kind !== "light" || !room || (!allRooms && !roomSet.has(room.id))) continue;
      const cctCommand = command(binding, "set_cct");
      const kelvinParam = cctCommand?.params.find((param) => param.name === "kelvin");
      out.push({
        binding,
        device,
        room,
        level: has(binding, "set_level"),
        colour: has(binding, "set_color"),
        cct: !!cctCommand,
        kelvin: kelvinParam
          ? { min: kelvinParam.min ?? 2000, max: kelvinParam.max ?? 6500 }
          : undefined,
      });
    }
  }
  return out.sort((a, b) =>
    a.room.title.localeCompare(b.room.title) || a.binding.name.localeCompare(b.binding.name));
}

const number = (value: unknown) => typeof value === "number" && Number.isFinite(value)
  ? value : undefined;

const clamp = (value: number, min: number, max: number) =>
  Math.min(max, Math.max(min, value));

/** Open an existing scene at exactly what it says, or a new one at each light's current state.
 * A light newly brought into an existing scene starts excluded so widening a scene is deliberate. */
export function settingForLight(
  light: EditableLight,
  scene: Scene | undefined,
  includeNew: boolean,
): LightSetting {
  const steps = scene?.steps.filter((step) => step.binding === light.binding.id) ?? [];
  const levelStep = steps.find((step) => step.command === "set_level");
  const colourStep = steps.find((step) => step.command === "set_color");
  const cctStep = steps.find((step) => step.command === "set_cct");
  const isOff = steps.some((step) => step.command === "off");
  const isOn = steps.some((step) => step.command === "on");
  const liveLevel = light.binding.values.on === false
    ? 0
    : number(light.binding.values.level)
      ?? (light.binding.values.on === true ? 100 : undefined);
  const storedLevel = number(levelStep?.args.level);
  const level = isOff ? 0 : storedLevel ?? (isOn ? Math.max(1, liveLevel ?? 100) : liveLevel ?? 100);

  let colour: SceneColour;
  if (cctStep && light.cct) {
    colour = { mode: "cct", kelvin: number(cctStep.args.kelvin) ?? 2700 };
  } else if (colourStep && light.colour) {
    colour = {
      mode: "hs",
      hue: number(colourStep.args.hue) ?? 30,
      sat: number(colourStep.args.sat) ?? 60,
    };
  } else if (light.cct && typeof light.binding.values.kelvin === "number") {
    colour = { mode: "cct", kelvin: light.binding.values.kelvin };
  } else if (light.colour) {
    colour = {
      mode: "hs",
      hue: number(light.binding.values.hue) ?? 30,
      sat: number(light.binding.values.sat) ?? 60,
    };
  } else {
    colour = { mode: "cct", kelvin: light.kelvin?.min ?? 2700 };
  }

  return {
    included: scene
      ? steps.some((step) => ["on", "off", "set_level", "set_color", "set_cct"].includes(step.command))
      : includeNew,
    level: Math.round(clamp(level, 0, 100)),
    // A new scene starts as the room is now, colour included. The level and the colour were
    // both already read off the live bindings, and then colour was left switched off — so a
    // scene captured from a room lit warm and low saved the brightness and dropped the warmth,
    // and recalling it changed the room somebody had just set up by hand.
    colourEnabled: scene ? !!(colourStep || cctStep) : includeNew,
    colour,
  };
}

/** Apply a named colour across unlike fittings without promising capabilities they do not have. */
export function colourFromPreset(light: EditableLight, preset: ColourPreset): SceneColour | null {
  // A dual-mode bulb gets actual colour for named colours, not a white temperature that merely
  // approximates it. The warmth presets deliberately prefer the bulb's tunable-white channel.
  if (preset.kind === "colour" && light.colour) {
    return { mode: "hs", hue: preset.hue, sat: preset.sat };
  }
  if (light.cct && preset.kelvin !== undefined) {
    const range = light.kelvin ?? { min: 2000, max: 6500 };
    return { mode: "cct", kelvin: Math.round(clamp(preset.kelvin, range.min, range.max)) };
  }
  if (light.colour) return { mode: "hs", hue: preset.hue, sat: preset.sat };
  return null;
}

/** Compile the editor back to Core's command document. Brightness and colour are separate steps
 * for one binding; off is always one step alone, matching `house::scene`'s invariant. */
export function compileLightSteps(
  lights: EditableLight[],
  settings: Record<number, LightSetting>,
  preserved: SceneStep[] = [],
): SceneStep[] {
  const steps = [...preserved];
  for (const light of lights) {
    const setting = settings[light.binding.id];
    if (!setting?.included) continue;
    if (setting.level <= 0) {
      steps.push({ binding: light.binding.id, command: "off", args: {} });
      continue;
    }
    if (light.level) {
      steps.push({
        binding: light.binding.id,
        command: "set_level",
        args: { level: Math.round(clamp(setting.level, 1, 100)) },
      });
    } else {
      steps.push({ binding: light.binding.id, command: "on", args: {} });
    }
    if (!setting.colourEnabled) continue;
    if (setting.colour.mode === "cct" && light.cct) {
      const range = light.kelvin ?? { min: 2000, max: 6500 };
      steps.push({
        binding: light.binding.id,
        command: "set_cct",
        args: { kelvin: Math.round(clamp(setting.colour.kelvin, range.min, range.max)) },
      });
    } else if (setting.colour.mode === "hs" && light.colour) {
      steps.push({
        binding: light.binding.id,
        command: "set_color",
        args: {
          hue: clamp(setting.colour.hue, 0, 360),
          sat: clamp(setting.colour.sat, 0, 100),
        },
      });
    }
  }
  return steps;
}

/** Steps the light editor does not own—future scene actions and group-level steps—survive an
 * edit instead of disappearing because this screen cannot draw them yet. */
export function preservedSceneSteps(project: Project, scene?: Scene): SceneStep[] {
  if (!scene) return [];
  const editable = new Set(
    sceneLights(project, scene.rooms).map((light) => light.binding.id),
  );
  const owned = new Set(["on", "off", "set_level", "set_color", "set_cct"]);
  return scene.steps.filter((step) => !editable.has(step.binding) || !owned.has(step.command));
}
