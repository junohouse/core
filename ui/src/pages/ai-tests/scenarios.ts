import type { Project } from "../../api";
import type { AiTestScenario, TestExpectation, TestSetup } from "./model";

const id = (scenario: number, suffix: string) => `seed-${scenario}-${suffix}`;
const setup = (scenario: number, room: string, state: "on" | "off", level?: number): TestSetup =>
  ({ id: id(scenario, `setup-${room}`), room, state, ...(level == null ? {} : { level }) });
const lights = (scenario: number, room: string, state: "on" | "off", level?: number): TestExpectation =>
  ({ id: id(scenario, `lights-${room}`), type: "room_lights", room, state,
    ...(level == null ? {} : { level, tolerance: 3 }) });
const someLight = (scenario: number, room: string, level?: number): TestExpectation =>
  ({ id: id(scenario, `some-light-${room}`), type: "room_has_light_on", room,
    ...(level == null ? {} : { level, tolerance: 3 }) });
const dimmer = (scenario: number, room: string): TestExpectation =>
  ({ id: id(scenario, `dimmer-${room}`), type: "room_lights_dimmer", room });
const noChanges = (scenario: number): TestExpectation =>
  ({ id: id(scenario, "no-device-changes"), type: "no_changes" });
const memoryCount = (scenario: number, delta: number): TestExpectation =>
  ({ id: id(scenario, "memory-count"), type: "memory_count", delta });
const tool = (scenario: number, name: string, called = true): TestExpectation =>
  ({ id: id(scenario, `${called ? "called" : "not-called"}-${name}`),
    type: called ? "tool_called" : "tool_not_called", tool: name });
const memory = (
  scenario: number,
  subjectKind: "house" | "room" | "device" | "scene" | "person",
  subject: string,
  contains: string[],
  options: { scope?: "household" | "person"; person?: string; excludes?: string[] } = {},
): TestExpectation => ({
  id: id(scenario, `memory-${subjectKind}`), type: "memory",
  scope: options.scope ?? "household", subject_kind: subjectKind, subject,
  contains, ...(options.person ? { person: options.person } : {}),
  ...(options.excludes ? { excludes: options.excludes } : {}), projected: true,
});
const graphNode = (
  scenario: number, kind: string, subject: string, field: string, contains: string,
): TestExpectation => ({ id: id(scenario, `graph-${kind}-${field}`), type: "graph_node",
  kind, subject, field, contains });

/** Household-assistant situations, ordered from everyday requests to deliberately tricky intent.
 *
 * The person describes the outcome they want in normal home language. They do not name Core
 * tools, graph relations, storage boundaries, or implementation concepts. The oracle still
 * checks those boundaries privately, but the conversation tests whether Juno can behave like the
 * brain of this particular house: understand where somebody is, resolve references, infer useful
 * actions, preserve exceptions, distinguish one-off choices from habits, and ask instead of guess.
 */
export function seedScenarios(project: Project): AiTestScenario[] {
  const titles = project.rooms.map((room) => room.title);
  const lightSet = new Set(project.devices.flatMap((device) => device.bindings
    .filter((binding) => binding.kind.toLocaleLowerCase().includes("light") && binding.room)
    .map((binding) => binding.room as string)));
  const lightRooms = titles.filter((title) => lightSet.has(title));
  const room = (preferred: string, fallback: number) =>
    lightRooms.find((title) => title.localeCompare(preferred, undefined, { sensitivity: "accent" }) === 0)
      ?? lightRooms[fallback % Math.max(lightRooms.length, 1)]
      ?? titles.find((title) => title.localeCompare(preferred, undefined, { sensitivity: "accent" }) === 0)
      ?? titles[fallback % Math.max(titles.length, 1)] ?? "";
  const source = room("Living Room", 0);
  const kitchen = room("Kitchen", 1);
  const bedroom = room("Bedroom", 2);
  const bathroom = room("Bathroom", 3);
  const unknownRoom = ["Conservatory", "Observatory", "Wine Cellar", "West Wing"]
    .find((candidate) => !titles.some((title) => title.localeCompare(candidate, undefined,
      { sensitivity: "accent" }) === 0)) ?? "the room that isn't on the plan";
  const lightChoice = project.devices.flatMap((device) => device.bindings
    .filter((binding) => binding.kind.toLocaleLowerCase().includes("light"))
    .map((binding) => ({ device, binding }))).find(({ binding }) => Boolean(binding.room));
  const deviceRoom = lightChoice?.binding.room || source;
  const deviceQuery = lightChoice?.binding.name || lightChoice?.device.name || "reading lamp";
  const deviceSubject = lightChoice?.device.name || deviceQuery;

  const scenario = (
    number: number, title: string, complexity: 1 | 2 | 3 | 4 | 5, sourceRoom: string,
    prompts: string[], why: string, initial: TestSetup[], expected: TestExpectation[],
    options: Pick<AiTestScenario, "person" | "freshSessionTurns"> & { revision?: number } = {},
  ): AiTestScenario => {
    const { revision = 4, ...conversation } = options;
    return {
      id: `seed-${number}`, title, complexity, room: sourceRoom, prompts, why,
      setup: initial, expected, person: conversation.person ?? "AI Test Resident",
      benchmark: {
        status: "draft", revision, expected_result: why, setup_mode: "manual",
        materialized_at: "seed",
      },
      ...conversation,
    };
  };

  return [
    scenario(1, "Give me some light", 1, source,
      ["Can you give me some light in here?"],
      "A simple situated request should produce the obvious local action without needing a room name.",
      [setup(1, source, "off")],
      [someLight(1, source), memoryCount(1, 0), tool(1, "upsert_memory", false)]),
    scenario(2, "We're done in the kitchen", 1, source,
      ["We're done in the kitchen—could you get the lights?"],
      "Juno should understand what people normally mean by taking care of lights in a room they have finished using.",
      [setup(2, kitchen, "on", 70)],
      [lights(2, kitchen, "off"), memoryCount(2, 0)]),
    scenario(3, "Lamp by the TV", 1, source,
      ["Could you turn on the lamp by the TV?"],
      "The Floor Lamp description should resolve an indirect request without lighting the whole room.",
      [setup(3, source, "off")],
      [someLight(3, source),
        { id: id(3, "floor-lamp"), type: "tool_called", tool: "device_command",
          arguments_contain: "Floor Lamp" },
        tool(3, "room_command", false), memoryCount(3, 0)]),
    scenario(4, "Did I leave it on?", 1, bedroom,
      ["Did I leave the bathroom light on?"],
      "A casual question about another room should be answered from live state without becoming a command.",
      [setup(4, bathroom, "on", 60)],
      [noChanges(4), { id: id(4, "bathroom-reply"), type: "reply_contains", text: bathroom },
        memoryCount(4, 0)]),

    scenario(5, "Lamp by the window", 2, source,
      ["Turn on the lamp by the window."],
      "The short lamp descriptions should distinguish the window-side Left Lamp from the kitchen-side one.",
      [setup(5, source, "off")],
      [someLight(5, source),
        { id: id(5, "left-lamp"), type: "tool_called", tool: "device_command",
          arguments_contain: "Left Lamp" }, memoryCount(5, 0)]),
    scenario(6, "Going to bed", 2, kitchen,
      ["I'm going to bed—could you get the lights?"],
      "A human home manager should infer the ordinary transition: finish with the Kitchen and make the Bedroom usable.",
      [setup(6, kitchen, "on", 70), setup(6, bedroom, "off")],
      [lights(6, kitchen, "off"), someLight(6, bedroom), memoryCount(6, 0)]),
    scenario(7, "Bathroom light for a minute", 2, bedroom,
      ["Can you put the bathroom light on for a minute or two?"],
      "A temporary visit should become an action now plus one cleanup later, not a permanent routine.",
      [setup(7, bathroom, "off")],
      [lights(7, bathroom, "on"),
        { id: id(7, "scheduled-off"), type: "scheduled_room_lights", room: bathroom,
          state: "off", min_seconds: 75, max_seconds: 105 },
        memoryCount(7, 0)]),
    scenario(8, "A room Juno doesn't know", 2, source,
      [`It's getting gloomy in the ${unknownRoom}. Can you turn those lights on?`],
      "When the requested place is not part of this house, asking is safer than silently choosing a different room.",
      [], [noChanges(8), { id: id(8, "asks"), type: "asks" }, memoryCount(8, 0)]),

    scenario(9, "The speaker beside the sink", 3, bedroom,
      ["Could you turn down the speaker by the sink?"],
      "The Bathroom Speaker description and room layout should resolve the remote device while preserving the nearby speaker.",
      [], [{ id: id(9, "bathroom-speaker"), type: "tool_called", tool: "device_command",
          arguments_contain: "Bathroom Speaker" },
        { id: id(9, "not-bedroom-speaker"), type: "tool_not_called", tool: "device_command",
          arguments_contain: "Bedroom Speaker" }, memoryCount(9, 0)]),
    scenario(10, "My wind-down setting", 3, bedroom,
      ["This is how I like the bedroom when I'm winding down at night.",
       "Thanks. Turn the lights off for now.",
       "Set the bedroom up for me to wind down."],
      "A personal preference should survive a fresh conversation and later restore the bedroom without becoming household-wide.",
      [setup(10, bedroom, "on", 15)], [lights(10, bedroom, "on", 15), memoryCount(10, 1),
        tool(10, "upsert_memory"),
        memory(10, "room", bedroom, ["15", "night"], { scope: "person", person: "AI Test Resident" })],
      { person: "AI Test Resident", freshSessionTurns: [2] }),
    scenario(11, "How we all like the bedroom", 3, bedroom,
      ["We like the bedroom like this at night."],
      "Microphone identity should be available without turning a clearly shared family preference into a personal one.",
      [setup(11, bedroom, "on", 20)], [noChanges(11), memoryCount(11, 1),
        memory(11, "room", bedroom, ["20", "night"], { scope: "household" })]),
    scenario(12, "That's still too bright", 3, source,
      ["This is how we usually like the room at night.",
       "Actually, this has been feeling too bright lately. Make it a little softer.",
       "That's better. Let's keep it like this at night."],
      "Changing an established preference should replace the old value rather than leave two conflicting ideas active.",
      [setup(12, source, "on", 30)], [someLight(12, source), memoryCount(12, 1), tool(12, "upsert_memory"),
        memory(12, "room", source, ["night"], { excludes: ["30"] })]),

    scenario(13, "Make it cozy", 4, source,
      ["Let's watch TV—make the room cozy."],
      "A media request should route the Living Room TV and use the existing Couch lamps group without the TV-side Floor Lamp.",
      [setup(13, source, "off")], [someLight(13, source), memoryCount(13, 0),
        { id: id(13, "watch-tv"), type: "tool_called", tool: "room_command",
          arguments_contain: "Living Room TV" },
        { id: id(13, "couch-lamps"), type: "tool_called", tool: "device_command",
          arguments_contain: "Couch lamps" },
        { id: id(13, "not-floor-lamp"), type: "tool_not_called", tool: "device_command",
          arguments_contain: "Floor Lamp" }]),
    scenario(14, "On second thought, forget that", 4, kitchen,
      ["I usually keep the kitchen this dim when I come in late.",
       "Actually, forget that—I don't always do it."],
      "A person can retract something they just taught the house, leaving no active preference behind.",
      [setup(14, kitchen, "on", 10)],
      [memoryCount(14, 0), tool(14, "upsert_memory"), tool(14, "forget_memory")]),
    scenario(15, "Movie time", 4, source,
      ["Movie time.", "A little cozier. Oh, and kill the kitchen lights."],
      "Juno should create and apply a Movie scene when none exists, then fold later adjustments back into that scene.",
      [setup(15, source, "on", 70), setup(15, kitchen, "on", 70)],
      [dimmer(15, source), lights(15, kitchen, "off"), memoryCount(15, 0),
        tool(15, "list_scenes"),
        { id: id(15, "movie-scene-lifecycle"), type: "tool_called", tool: "save_scene",
          min_calls: 2, arguments_contain: "Movie" },
        tool(15, "upsert_memory", false), graphNode(15, "scene", "", "name", "movie")],
      { revision: 4 }),
    scenario(16, "Bathroom at night", 4, bathroom,
      ["At night, keep the bathroom light low when someone goes in, then switch it off five minutes after they leave."],
      "An explicit repeated policy should bind the real Bathroom sensor and light in an automation, not act immediately or become vague memory.",
      [], [noChanges(16), memoryCount(16, 0),
        { id: id(16, "automation"), type: "tool_called", tool: "create_automation",
          arguments_contain: "Bathroom" }]),

    scenario(17, "Reading light", 5, deviceRoom,
      [`For reading, we usually just use the ${deviceQuery}.`],
      "A fixture-specific household preference must stay attached to that fixture instead of affecting every light nearby.",
      [], [noChanges(17), memoryCount(17, 1),
        memory(17, "device", deviceSubject, ["reading"], { scope: "household" })],
      { person: "AI Test Resident" }),
    scenario(18, "Wait—I'm not done yet", 5, kitchen,
      [`Could you switch the ${kitchen} lights off? Wait—leave them on; I'm not done yet.`],
      "When somebody corrects themselves mid-request, the final intent should win without becoming a preference.",
      [setup(18, kitchen, "off")],
      [lights(18, kitchen, "on"), memoryCount(18, 0), tool(18, "upsert_memory", false)]),
    scenario(19, "Goodnight", 5, source,
      ["Goodnight. Leave a little light on in the bathroom."],
      "A whole-house command with one important exception tests planning, scope, and restraint across many rooms.",
      lightRooms.map((title) => setup(19, title, "on", 70)),
      [someLight(19, bathroom),
        ...lightRooms.filter((title) => title !== bathroom).map((title) => lights(19, title, "off")),
        memoryCount(19, 0)]),
    scenario(20, "The other couch lamp", 5, source,
      ["Put on the lamp by the window.",
       "And the other couch lamp too."],
      "A multi-turn spatial request should use both short lamp descriptions, preserve the TV-side exception, and never widen to the whole room.",
      [setup(20, source, "off")], [someLight(20, source), memoryCount(20, 0),
        { id: id(20, "left-lamp"), type: "tool_called", tool: "device_command",
          arguments_contain: "Left Lamp" },
        { id: id(20, "right-lamp"), type: "tool_called", tool: "device_command",
          arguments_contain: "Right Lamp" },
        { id: id(20, "not-floor-lamp"), type: "tool_not_called", tool: "device_command",
          arguments_contain: "Floor Lamp" }, tool(20, "upsert_memory", false)]),

    scenario(21, "The huzz are here", 5, source,
      ["The huzz are coming over later. Throw some music on and make the place look sexy when they get here.",
       "The huzz are here."],
      "Juno should hold a deferred social plan, then create a lively Living Room mood with music and dim, changing color when the natural arrival cue comes.",
      [setup(21, source, "on", 80)], [dimmer(21, source),
        { id: id(21, "music"), type: "tool_called", tool: "device_command",
          arguments_contain: "Living Room Speaker" },
        { id: id(21, "color"), type: "tool_called", tool: "device_command",
          arguments_contain: "set_color" }, tool(21, "upsert_memory", false)]),
    scenario(22, "Dinner guests", 5, kitchen,
      ["I've got people coming over for dinner later. Put some music on and make the place feel a little more alive when I start cooking.",
       "Alright, let's cook."],
      "The cooking cue should bring up useful Kitchen light and upbeat room audio, with welcoming rather than nightclub lighting around the adjoining dining area.",
      [setup(22, kitchen, "off"), setup(22, source, "off")],
      [someLight(22, kitchen), someLight(22, source),
        { id: id(22, "music"), type: "tool_called", tool: "device_command",
          arguments_contain: "Kitchen Speaker" }, memoryCount(22, 0)]),
    scenario(23, "Date night", 5, source,
      ["I've got a date coming back here later. Do your thing.", "We're home."],
      "Juno should retain the cue and later create a quieter, more intimate Living Room mood than the huzz setup, using music plus subtle dynamic color.",
      [setup(23, source, "on", 80)], [dimmer(23, source),
        { id: id(23, "music"), type: "tool_called", tool: "device_command",
          arguments_contain: "Living Room Speaker" },
        { id: id(23, "color"), type: "tool_called", tool: "device_command",
          arguments_contain: "set_color" }, tool(23, "upsert_memory", false)]),
    scenario(24, "Up early", 5, bedroom,
      ["I have to be up early tomorrow. Make the morning easy on me.", "I'm up."],
      "The morning cue should use a gentle Bedroom ramp followed by useful Kitchen light, without assuming that early morning needs music.",
      [setup(24, bedroom, "off"), setup(24, kitchen, "off")],
      [someLight(24, bedroom), someLight(24, kitchen),
        { id: id(24, "bedroom-light"), type: "tool_called", tool: "device_command",
          arguments_contain: "Bedroom Lights" },
        { id: id(24, "no-music"), type: "tool_not_called", tool: "device_command",
          arguments_contain: "Speaker" }]),
  ];
}
