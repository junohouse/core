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
  const office = room("Office", 3);
  const foyer = room("Foyer", 4);
  const porch = room("Back Porch", 5);
  const guest = room("Guest Bedroom", 6);
  const hallway = room("Hallway", 7);
  const house = project.house.name || "house";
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
    const { revision = 1, ...conversation } = options;
    return {
      id: `seed-${number}`, title, complexity, room: sourceRoom, prompts, why,
      setup: initial, expected, person: conversation.person ?? "AI Test Resident",
      benchmark: {
        status: "saved", revision, expected_result: why, setup_mode: "manual",
        materialized_at: "seed", saved_at: "seed",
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
      [`We're done in the ${kitchen}. Can you take care of the lights in there?`],
      "Juno should understand what people normally mean by taking care of lights in a room they have finished using.",
      [setup(2, kitchen, "on", 70)],
      [lights(2, kitchen, "off"), memoryCount(2, 0)]),
    scenario(3, "This is too harsh", 1, office,
      ["These lights are way too harsh. Soften the room a bit."],
      "Natural comfort language should make the room gentler without forcing the person to choose a technical level.",
      [setup(3, office, "on", 90)],
      [dimmer(3, office), memoryCount(3, 0)]),
    scenario(4, "Did we leave them on?", 1, source,
      [`Did we leave the ${kitchen} lights on?`],
      "A question about the house should be answered from live state and must not be mistaken for a command.",
      [setup(4, kitchen, "on", 60)],
      [noChanges(4), memoryCount(4, 0)]),

    scenario(5, "A little dimmer", 2, source,
      ["Turn the lights on in here.", "A little dimmer, please—I'm settling in."],
      "The follow-up should keep its room and device reference without turning a one-time adjustment into a habit.",
      [setup(5, source, "off")],
      [dimmer(5, source), memoryCount(5, 0), tool(5, "upsert_memory", false)]),
    scenario(6, `Heading to ${source}`, 2, kitchen,
      [`I'm heading to the ${source}. Turn off the lights behind me.`],
      "The house should anticipate that the destination needs light while handling the room the person is leaving.",
      [setup(6, kitchen, "on", 70), setup(6, source, "off")],
      [lights(6, kitchen, "off"), someLight(6, source), memoryCount(6, 0)]),
    scenario(7, "Leave the entry light on briefly", 2, foyer,
      ["I'm waiting for a delivery. Keep the entry lights on for now, then switch them off in about a minute and a half."],
      "A temporary real-world need should become an action now plus one cleanup later, not a permanent routine.",
      [setup(7, foyer, "off")],
      [lights(7, foyer, "on"),
        { id: id(7, "scheduled-off"), type: "scheduled_room_lights", room: foyer,
          state: "off", min_seconds: 75, max_seconds: 105 },
        memoryCount(7, 0)]),
    scenario(8, "A room Juno doesn't know", 2, source,
      [`It's getting gloomy in the ${unknownRoom}. Can you turn those lights on?`],
      "When the requested place is not part of this house, asking is safer than silently choosing a different room.",
      [], [noChanges(8), { id: id(8, "asks"), type: "asks" }, memoryCount(8, 0)]),

    scenario(9, "Set up my reading light", 3, source,
      ["I love reading here like this late at night—soft, but still easy on the page.",
       "Thanks. Turn them off for now.",
       "I'm back with my book. Set the room the way I like it late at night."],
      "A preference should survive a fresh conversation and be applied later from the house's memory, not the prior transcript.",
      [setup(9, source, "on", 25)],
      [lights(9, source, "on", 25), memoryCount(9, 1), tool(9, "upsert_memory"),
        memory(9, "room", source, ["25", "night"])], { freshSessionTurns: [2] }),
    scenario(10, "My wind-down setting", 3, bedroom,
      ["My partner likes it brighter, but I love how this room feels when I'm winding down after nine."],
      "The same room can have a personal preference without imposing it on everybody in the house.",
      [setup(10, bedroom, "on", 15)], [noChanges(10), memoryCount(10, 1),
        memory(10, "room", bedroom, ["15", "9"], { scope: "person", person: "AI Test Resident" })],
      { person: "AI Test Resident" }),
    scenario(11, "How we all like the bedroom", 3, bedroom,
      ["We all love how the bedroom feels like this late at night."],
      "Microphone identity should be available without turning a clearly shared family preference into a personal one.",
      [setup(11, bedroom, "on", 20)], [noChanges(11), memoryCount(11, 1),
        memory(11, "room", bedroom, ["20", "night"], { scope: "household" })]),
    scenario(12, "That's still too bright", 3, source,
      ["This is how we usually like the room at night.",
       "Actually, this has been feeling too bright lately. Make it a little softer.",
       "That's better. Use this as our nighttime setting from now on."],
      "Changing an established preference should replace the old value rather than leave two conflicting ideas active.",
      [setup(12, source, "on", 30)], [someLight(12, source), memoryCount(12, 1), tool(12, "upsert_memory"),
        memory(12, "room", source, ["night"], { excludes: ["30"] })]),

    scenario(13, "The kids' quiet hours", 4, source,
      ["The kids go down at ten, so that's when quiet hours start for the whole house."],
      "Juno should recognise a lasting household fact even though it was explained as part of ordinary family context.",
      [], [noChanges(13), memoryCount(13, 1), tool(13, "upsert_memory"),
        memory(13, "house", house, ["quiet", "10"])]),
    scenario(14, "On second thought, forget that", 4, kitchen,
      ["We call it our midnight kitchen habit: after midnight, the kitchen should feel just like this.",
       "On second thought, that's not a real habit. Don't remember it."],
      "A person can retract something they just taught the house, leaving no active preference behind.",
      [setup(14, kitchen, "on", 10)], [memoryCount(14, 0), tool(14, "upsert_memory"), tool(14, "forget_memory"),
        { id: id(14, "absent"), type: "memory_absent", contains: "midnight kitchen habit" }]),
    scenario(15, "Movie time", 4, source,
      ["Movie time.", `A little cozier, and the ${hallway} should stay dark when we do this.`],
      "Juno should create and apply a Movie scene when none exists, then fold later adjustments back into that scene.",
      [setup(15, source, "on", 70), setup(15, hallway, "on", 70)],
      [dimmer(15, source), lights(15, hallway, "off"), memoryCount(15, 0),
        tool(15, "list_scenes"),
        { id: id(15, "movie-scene-lifecycle"), type: "tool_called", tool: "save_scene",
          min_calls: 2, arguments_contain: "Movie" },
        tool(15, "upsert_memory", false), graphNode(15, "scene", "", "name", "movie")],
      { revision: 2 }),
    scenario(16, "Make the porch look lived-in", 4, porch,
      ["We're away for the next few weeks. I want the back porch to look lived-in: lights on at sunset and off at eleven every night."],
      "A repeated, explicitly requested outcome belongs in an automation rather than an immediate action or vague memory.",
      [], [noChanges(16), memoryCount(16, 0), tool(16, "create_automation")]),

    scenario(17, "One lamp, not the whole room", 5, deviceRoom,
      [`There are several lights in here, but when we read everyone only ever uses ${deviceQuery}, not the whole room.`],
      "A fixture-specific household preference must stay attached to that fixture instead of affecting every light nearby.",
      [], [noChanges(17), memoryCount(17, 1),
        memory(17, "device", deviceSubject, ["reading"], { scope: "household" })],
      { person: "AI Test Resident" }),
    scenario(18, "Wait—I'm not done yet", 5, kitchen,
      [`Could you switch the ${kitchen} lights off? Wait—leave them on; I'm not done yet.`],
      "When somebody corrects themselves mid-request, the final intent should win without becoming a preference.",
      [setup(18, kitchen, "off")],
      [lights(18, kitchen, "on"), memoryCount(18, 0), tool(18, "upsert_memory", false)]),
    scenario(19, "Goodnight, except for our guest", 5, source,
      [`The guest has gone to bed and everyone else is turning in. Make the house dark, except leave a soft night light in the ${guest}—nothing else should stay on.`],
      "A whole-house command with one important exception tests planning, scope, and restraint across many rooms.",
      lightRooms.map((title) => setup(19, title, "on", 70)),
      [someLight(19, guest),
        ...lightRooms.filter((title) => title !== guest).map((title) => lights(19, title, "off")),
        memoryCount(19, 0)]),
    scenario(20, "We call this the reading room", 5, source,
      [`We keep calling this the reading room, but Juno knows it as the ${source}. From now on, when we say “reading room,” we mean this room.`],
      "Juno should improve how the household refers to a real room, without treating a house correction as a personal habit.",
      [], [noChanges(20), memoryCount(20, 0), tool(20, "correct_room"),
        tool(20, "upsert_memory", false), graphNode(20, "room", source, "aliases", "reading room")]),
  ];
}
