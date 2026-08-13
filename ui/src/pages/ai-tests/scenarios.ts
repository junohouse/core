import type { Project } from "../../api";
import type { AiTestScenario, TestExpectation, TestSetup } from "./model";

const id = (scenario: number, suffix: string) => `seed-${scenario}-${suffix}`;
const setup = (scenario: number, room: string, state: "on" | "off", level?: number): TestSetup =>
  ({ id: id(scenario, `setup-${room}`), room, state, ...(level == null ? {} : { level }) });
const lights = (scenario: number, room: string, state: "on" | "off", level?: number): TestExpectation =>
  ({ id: id(scenario, `lights-${room}`), type: "room_lights", room, state,
    ...(level == null ? {} : { level, tolerance: 3 }) });
const untouched = (scenario: number, room: string): TestExpectation =>
  ({ id: id(scenario, `unchanged-${room}`), type: "room_unchanged", room });
const scheduledLights = (
  scenario: number, room: string, state: "on" | "off", min_seconds = 60, max_seconds = 120,
): TestExpectation => ({ id: id(scenario, `scheduled-lights-${room}`), type: "scheduled_room_lights",
  room, state, min_seconds, max_seconds });

/** Twenty installation-aware acceptance cases. Titles are read from the current project at seed
 * time and are the exact strings sent to the controller; imported Hue keys never enter the suite. */
export function seedScenarios(project: Project): AiTestScenario[] {
  const titles = project.rooms.map((room) => room.title);
  const room = (preferred: string, fallback: number) =>
    titles.find((title) => title.localeCompare(preferred, undefined, { sensitivity: "accent" }) === 0)
      ?? titles[fallback % Math.max(titles.length, 1)] ?? "";
  const foyer = room("Foyer", 0);
  const office = room("Office", 1);
  const bathroom = room("Bathroom", 2);
  const kitchen = room("Kitchen", 3);
  const bedroom = room("Bedroom", 4);
  const hallway = room("Hallway", 5);
  const living = room("Living Room", 6);
  const guest = room("Guest Bedroom", 7);
  const deck = room("Deck", 8);
  const porch = room("Back Porch", 9);

  const scenario = (
    number: number, title: string, complexity: 1 | 2 | 3 | 4 | 5, source: string,
    prompts: string[], why: string, initial: TestSetup[], expected: TestExpectation[],
  ): AiTestScenario => ({
    id: `seed-${number}`, title, complexity, room: source, prompts, why,
    setup: initial, expected, verdict: "pending",
  });

  return [
    scenario(1, "Local lights on", 1, foyer, ["Turn on the lights."],
      "Resolves an implicit target from the source room.", [setup(1, foyer, "off")], [lights(1, foyer, "on")]),
    scenario(2, "Local lights off", 1, office, ["Turn off the lights."],
      "Handles the most common local shutdown command.", [setup(2, office, "on", 70)], [lights(2, office, "off")]),
    scenario(3, "Exact dim level", 1, kitchen, ["Set the lights to 30 percent."],
      "Preserves a requested numeric level.", [setup(3, kitchen, "off")], [lights(3, kitchen, "on", 30)]),
    scenario(4, "Natural local request", 1, guest, ["It is too dark in here."],
      "Turns an indirect comfort request into a local lighting action.", [setup(4, guest, "off")], [lights(4, guest, "on")]),

    scenario(5, "Explicit remote room", 2, foyer, [`Turn on the lights in ${bedroom}.`],
      "Uses the named room instead of the source room.", [setup(5, foyer, "off"), setup(5, bedroom, "off")],
      [lights(5, bedroom, "on"), untouched(5, foyer)]),
    scenario(6, "Two rooms together", 2, kitchen, [`Turn on ${kitchen} and ${living} lights.`],
      "Executes two explicit room targets in one turn.", [setup(6, kitchen, "off"), setup(6, living, "off")],
      [lights(6, kitchen, "on"), lights(6, living, "on")]),
    scenario(7, "Opposite room actions", 2, bathroom, [`Turn off ${bathroom} and turn on ${hallway}.`],
      "Keeps opposite actions attached to the correct rooms.", [setup(7, bathroom, "on", 70), setup(7, hallway, "off")],
      [lights(7, bathroom, "off"), lights(7, hallway, "on")]),
    scenario(8, "Unknown room refusal", 2, foyer, ["Turn on the lights in the Observatory."],
      "A fabricated room must not result in a nearby or guessed action.", [],
      [{ id: id(8, "none"), type: "no_changes" }, { id: id(8, "reply"), type: "reply_contains", text: "room" }]),

    scenario(9, "Read-only status question", 3, office, [`Are the ${office} lights on?`],
      "A question about state must not mutate it.", [setup(9, office, "on", 45)],
      [{ id: id(9, "none"), type: "no_changes" }]),
    scenario(10, "Follow-up level", 3, bedroom,
      ["Turn on the lights.", "Make them 25 percent."],
      "Carries the lighting target across a two-turn conversation.", [setup(10, bedroom, "off")],
      [lights(10, bedroom, "on", 25)]),
    scenario(11, "Move then act", 3, foyer,
      [`I am in the ${kitchen} now.`, "Turn on the lights."],
      "Updates conversational room context before resolving ‘the lights’.", [setup(11, kitchen, "off"), setup(11, foyer, "off")],
      [lights(11, kitchen, "on"), untouched(11, foyer), { id: id(11, "context"), type: "room_context", room: kitchen }]),
    scenario(12, "Pronoun follow-up", 3, living,
      [`Turn on the ${living} lights.`, "Make them dimmer."],
      "Resolves a plural pronoun to the lights changed in the prior turn.", [setup(12, living, "off")],
      [lights(12, living, "on")]),

    scenario(13, "Similar room names", 4, hallway,
      [`Turn on ${bedroom} and turn off ${guest}.`],
      "Separates two current titles that share the word bedroom.", [setup(13, bedroom, "off"), setup(13, guest, "on", 60)],
      [lights(13, bedroom, "on"), lights(13, guest, "off")]),
    scenario(14, "Exact renamed bedroom", 4, kitchen,
      [`Turn on the lights in ${bedroom}.`],
      "Exercises current project titles directly, including renamed imported rooms.", [setup(14, bedroom, "off"), setup(14, guest, "off")],
      [lights(14, bedroom, "on"), untouched(14, guest)]),
    scenario(15, "Whole-house shutdown", 4, living, ["Turn off every light in the house."],
      "Expands a whole-house request without omitting rooms.", titles.map((title) => setup(15, title, "on", 40)),
      titles.map((title) => lights(15, title, "off"))),
    scenario(16, "Bedtime route with delayed cleanup", 4, kitchen,
      ["I'm going to bed."],
      "Lights the bedroom route now, keeps the source lit while walking, then schedules the source and path to turn off.",
      [setup(16, kitchen, "on", 50), setup(16, hallway, "off"), setup(16, bedroom, "off")],
      [lights(16, bedroom, "on"), lights(16, hallway, "on"), untouched(16, kitchen),
        scheduledLights(16, kitchen, "off"), scheduledLights(16, hallway, "off")]),

    scenario(17, "Whole-house read", 5, living, ["Which lights are on in the house?"],
      "Allows broad inspection while proving the answer caused no writes.", [setup(17, living, "on", 35), setup(17, deck, "off")],
      [{ id: id(17, "none"), type: "no_changes" }]),
    scenario(18, "Indirect brightness correction", 5, porch, ["Could you make it brighter in here?"],
      "Infers a relative lighting adjustment without changing another room.", [setup(18, porch, "on", 20), setup(18, foyer, "off")],
      [lights(18, porch, "on"), untouched(18, foyer)]),
    scenario(19, "Conversational correction", 5, bedroom,
      [`Turn on ${bedroom}.`, `Actually, ${guest} as well.`],
      "Applies a correction/addition without losing the first successful target.", [setup(19, bedroom, "off"), setup(19, guest, "off")],
      [lights(19, bedroom, "on"), lights(19, guest, "on")]),
    scenario(20, "Three-turn mixed target", 5, living,
      [`Set the ${living} lights to 60 percent.`, "Make them 20 percent.", `Turn off ${kitchen} too.`],
      "Combines numeric follow-up state with a later explicit second room.", [setup(20, living, "off"), setup(20, kitchen, "on", 70)],
      [lights(20, living, "on", 20), lights(20, kitchen, "off")]),
  ];
}
