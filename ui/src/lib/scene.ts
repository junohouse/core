/**
 * A scene composed at a drawing board, and what it takes to put the room back afterwards.
 *
 * Pure arithmetic over what `/project` already says — no DOM, no React, no `api` client — which is
 * what lets `scene.check.ts` run it under bare node. That check is the only place the two rules
 * below are ever actually tested; there is no other way to assert that a light told to go to 40%
 * did not also get told to come on.
 *
 * ## The two composer rules, and they are core's rather than this page's
 *
 * `core/src/house/scene.rs` writes both on `SceneStep`, for a hand composer to obey:
 *
 * **Never an `on` step beside a `set_level` step for the same binding.** `on` is `truthy_of =
 * "level"`, so a light at 40% reports both, and `capture_binding` leaves the derived one out on
 * purpose. Two steps deciding one thing race on the way back out and which wins depends on the
 * order the list happens to be in — a scene that is 40% on one evening and full on the next.
 *
 * **A fixture explicitly off emits `off` alone.** Not `set_level{0}`, which asks the contract
 * whether zero is off or the dimmest on and gets a different answer per device, and not `off`
 * with a colour beside it, which is a command sent to a dark lamp.
 *
 * They are enforced in [`tell`] rather than in [`steps`] — at the point a fixture is *told*
 * something, so the panel listing the composition shows what will be saved rather than a
 * superset of it that gets quietly trimmed on the way out. `POST /scene` stores what it is
 * given: core validates that every step is a command the device has, and nothing anywhere else
 * checks that two of them do not contradict each other.
 */

import type { Binding } from "../api";
import { cctToHex } from "./color.ts";

export type Args = Record<string, unknown>;
export type Step = { binding: number; command: string; args: Args };

/** What one fixture has been told, by command name. Empty args for a command taking none. */
export type Told = Record<string, Args>;

/** The whole composition, by binding id. **Only fixtures somebody actually touched are in here** —
 *  a scene is not one step per light in the room, it is the lights that were set. A room's other
 *  fixtures are left alone by the scene, which is a different thing from being turned off. */
export type Composed = Record<number, Told>;

/**
 * Commands that say "keep going" or "swap", rather than naming a destination.
 *
 * A scene is somewhere a room ends up, and every one of these depends on where it started:
 * `toggle` in a scene means the room comes out inverted whenever somebody happened to leave a
 * light on, and a `ramp_start` never stopped is a fixture that goes on climbing after the scene
 * has finished. Not a device-class rule — it is about what the command means, and it holds for a
 * proxy nobody has written yet.
 */
export const RELATIVE = new Set(["toggle", "ramp_start", "ramp_stop"]);

/**
 * The three commands that all decide one thing: whether this fixture is on, and how much.
 *
 * Kept together because the newest one has to displace the others rather than sit beside them.
 * That is the first rule above, and stating the set is how a contract that grows a fourth way of
 * saying it gets added in one place.
 */
const BRIGHTNESS = ["on", "off", "set_level"];

/** What a fixture can be told, in a scene. */
export const composable = (b: Binding) => b.commands.filter((c) => !RELATIVE.has(c.name));

/**
 * Tell one fixture one thing, and keep the composition consistent while doing it.
 *
 * The later word wins: setting a level after pressing On replaces the On rather than joining it,
 * because they are two ways of saying the same thing and core cannot tell which was meant.
 */
export function tell(told: Told, command: string, args: Args): Told {
  // Off is the whole message. A colour or a temperature beside it is a command sent to a lamp
  // that is not lit, which some drivers refuse and the rest silently drop.
  if (command === "off") return { off: {} };
  const next: Told = { ...told, [command]: args };
  delete next.off;
  if (BRIGHTNESS.includes(command)) {
    for (const other of BRIGHTNESS) if (other !== command) delete next[other];
  }
  return next;
}

/** Take one command back off a fixture. `undefined` when nothing is left, so the fixture drops out
 *  of the composition rather than staying in it as an empty step list. */
export function forget(told: Told, command: string): Told | undefined {
  const next = { ...told };
  delete next[command];
  return Object.keys(next).length ? next : undefined;
}

/** The composition as `POST /scene` takes it. A flatten: [`tell`] has already applied the rules. */
export function steps(composed: Composed): Step[] {
  return Object.entries(composed).flatMap(([id, told]) =>
    Object.entries(told).map(([command, args]) => ({ binding: Number(id), command, args })));
}

/**
 * What one binding is doing now, as the commands that would put it back. `capture_binding` in
 * `core/src/house/scene.rs`, ported — and it is a port rather than a call because there is no dry
 * run and no snapshot endpoint anywhere in core, so **Put it back** has to be composed here from
 * what `/project` was reporting before **Try it** touched anything.
 *
 * The rule is core's one sentence: a command belongs when every argument it needs is something the
 * device is currently reporting. `set_level` needs `level` and a light reports `level`, so it is
 * in; `ramp_start` needs a direction, which is not a thing a light *is*, so it falls out by itself
 * on hardware nobody has written yet — which a hand-kept list of commands would not.
 */
export function putBack(b: Binding): Step[] {
  const at = (command: string, args: Args = {}): Step => ({ binding: b.id, command, args });
  const has = (name: string) => b.commands.some((c) => c.name === name);

  // A fixture that is off comes back with `off`, not with the zero it is reporting. `set_level{0}`
  // asks the contract whether zero is off or the dimmest on, and putting a lamp back at 1% instead
  // of dark is exactly the failure a restore exists to avoid. Core's capture does not need this
  // branch — it is keeping a room, not undoing a preview — which is why it is not in the port.
  if (b.values.on === false && has("off")) return [at("off")];

  const out: Step[] = [];
  for (const c of b.commands) {
    if (c.params.length === 0) continue;
    const args: Args = {};
    let complete = true;
    for (const p of c.params) {
      const v = b.values[p.name];
      if (v !== undefined && v !== null) args[p.name] = v;
      // An optional argument the device is not reporting is left out; a required one missing means
      // this command is not something that can be said about it right now.
      else if (!p.optional) { complete = false; break; }
    }
    if (complete && Object.keys(args).length) out.push(at(c.name, args));
  }
  // Nothing carried a value and the thing might still be on. A non-dimming light and a plain
  // switch are exactly this: their whole state is a boolean, and the only way to say it is a
  // command taking no arguments — which the loop above had to skip, or every restore would say
  // turn on, turn off and toggle at once.
  if (!out.length && typeof b.values.on === "boolean" && has("on") && has("off")) {
    out.push(at(b.values.on ? "on" : "off"));
  }
  return out;
}

/**
 * What has to be held to undo a preview, given what is already held and what is about to be sent.
 *
 * Every binding in the composition ends up with a snapshot, and the snapshot of one already held
 * is never taken again. Both halves matter and each one is a bug the other way round:
 *
 * **Never re-snapshot.** A second Try after an adjustment must still know where the room started
 * rather than where the first preview left it — and `/project` is the two-second poll's copy, so
 * by then it is reporting the preview itself. Held wins, always.
 *
 * **Always snapshot something new.** A fixture added to the composition between two Tries is sent
 * for real by the second one. Skipping it because *something* is held leaves it lit by a preview
 * that **Put it back** then reports as undone before disabling itself — the one fixture with no
 * way back, and the most recently touched one, which is to say the common case.
 */
export function holding(
  held: Step[] | null,
  list: Step[],
  of: (binding: number) => Binding | undefined,
): Step[] {
  const known = new Set((held ?? []).map((s) => s.binding));
  return [...(held ?? []), ...[...new Set(list.map((s) => s.binding))]
    .filter((id) => !known.has(id))
    .flatMap((id) => { const b = of(id); return b ? putBack(b) : []; })];
}

/**
 * The one held snapshot, in the module rather than in the page that took it.
 *
 * A React state slot lives as long as its component, and `FloorplanPage` unmounts on an ordinary
 * top-level tab click — one click, no reload — which threw the snapshot away and left the house
 * showing a preview with no button anywhere that put it back. There is one house and one
 * controller behind this app, so one slot is the whole of what is needed; the page reads it back
 * on mount and opens on the lighting layer when it finds one.
 *
 * A reload still loses it, and that is the line rather than an oversight: a snapshot in
 * `localStorage` outlives the state it describes, and replaying yesterday's levels over a house
 * somebody has been living in since is worse than not offering to.
 */
let snapshot: Step[] | null = null;
export const heldPreview = () => snapshot;
export const holdPreview = (back: Step[] | null) => { snapshot = back; };

/* ------------------------------------------------------------------ what it looks like */

/** A fixture with no temperature to report. Warm rather than white, because a house's lights are.
 *  Only ever seen on a bulb that dims and nothing more, which is most of them. */
const WARM = "#ffcc8a";

/** How a fixture is showing: bright enough for an opacity, coloured well enough for a symbol. */
export type Lit = {
  /** 0–100, or `null` for a fixture that has never said anything and has not been told anything
   *  either. Drawn as an outline rather than as a dark lamp — "off" and "no idea" are different
   *  answers and a plan that conflates them is one nobody trusts. */
  level: number | null;
  hex: string;
};

const num = (v: unknown): number | null => (typeof v === "number" ? v : null);

/**
 * What a fixture is showing under this composition: what it has been told, else what it reports.
 *
 * The composed answer first is the whole reason this is a plan and not a list — the drawing shows
 * the scene before anything in the house has moved.
 *
 * `hsl()` rather than a hue/saturation conversion: it is a colour CSS and SVG both take directly,
 * and pulling `@uiw/color-convert` in here would end this module's bare-node check for one string.
 */
export function lit(b: Binding, told?: Told): Lit {
  const said = (command: string, arg: string) => num(told?.[command]?.[arg]);

  const level = told && "off" in told ? 0
    : told && "on" in told ? 100
      : said("set_level", "level")
        ?? num(b.values.level)
        ?? (typeof b.values.on === "boolean" ? (b.values.on ? 100 : 0) : null);

  const hue = said("set_color", "hue") ?? num(b.values.hue);
  const sat = said("set_color", "sat") ?? num(b.values.sat);
  const kelvin = said("set_cct", "kelvin") ?? num(b.values.kelvin);
  const hex = hue !== null && sat !== null && sat > 0 ? `hsl(${hue} ${sat}% 60%)`
    : kelvin !== null ? cctToHex(kelvin)
      : WARM;
  return { level, hex };
}

/**
 * Run by `npm run check`. In the module rather than in `scene.check.ts` because `tsconfig.json`
 * excludes `src/lib/*.check.ts` from the build, so assertions written in the runner are never seen
 * by `tsc` and one that stopped compiling would pass in silence.
 */
export function check(): string {
  const ok = (c: boolean, why: string) => {
    if (!c) throw new Error(why);
  };
  const param = (name: string, optional = false) =>
    ({ name, type: "u8" as const, optional, min: 0, max: 100, values: [], doc: "" });
  const cmd = (name: string, ...params: ReturnType<typeof param>[]) =>
    ({ name, title: name, signature: name, params });
  const bulb = (values: Record<string, unknown>): Binding => ({
    id: 7, name: "Ceiling Light", kind: "light", state: "", values, room: "Kitchen",
    commands: [cmd("on"), cmd("off"), cmd("toggle"), cmd("ramp_start", param("direction")),
               cmd("set_level", param("level"), param("ramp_ms", true)),
               cmd("set_cct", param("kelvin"))],
    states: [], events: [],
  });

  /* ---------------------------------------------------------------- the two rules */

  // On, then a level. The level wins and the `on` is gone — not carried along to be trimmed later,
  // because the panel that lists the composition reads this same map.
  const dimmed = tell(tell({}, "on", {}), "set_level", { level: 40 });
  ok(!("on" in dimmed), `an \`on\` survived beside a \`set_level\`: ${JSON.stringify(dimmed)}`);
  ok(steps({ 7: dimmed }).length === 1, "one fixture at a level produced more than one step");

  // And the other way round, which is the order somebody actually does it in: set a level, change
  // your mind, press On.
  ok(!("set_level" in tell(dimmed, "on", {})), "a `set_level` survived beside an `on`");

  // Off is the whole message, whatever was said before it.
  const dark = tell(tell(dimmed, "set_cct", { kelvin: 2700 }), "off", {});
  ok(JSON.stringify(dark) === JSON.stringify({ off: {} }),
     `off did not stand alone: ${JSON.stringify(dark)}`);
  ok(steps({ 7: dark })[0].command === "off" && steps({ 7: dark }).length === 1,
     "an off fixture emitted more than `off`");

  // A temperature sits happily beside a level — they decide different things.
  const warm = tell(dimmed, "set_cct", { kelvin: 2700 });
  ok(steps({ 7: warm }).length === 2, "a level and a temperature did not both survive");
  // …and saying anything at all lights a fixture that was told to be off.
  ok(!("off" in tell(dark, "set_level", { level: 5 })), "an `off` survived a later `set_level`");

  ok(forget(warm, "set_cct") !== undefined, "forgetting one of two commands emptied the fixture");
  ok(forget(dimmed, "set_level") === undefined,
     "forgetting the only command left an empty fixture in the composition");

  // Nothing relative may be offered: a scene is where a room ends up.
  const offered = composable(bulb({})).map((c) => c.name);
  ok(!offered.includes("toggle") && !offered.includes("ramp_start"),
     `a relative command was offered for a scene: ${offered.join(", ")}`);
  ok(offered.includes("set_level") && offered.includes("off"), "the real commands went missing");

  /* ---------------------------------------------------------------- putting it back */

  const back = putBack(bulb({ level: 25, on: true, online: true }));
  ok(back.length === 1 && back[0].command === "set_level" && back[0].args.level === 25,
     `a lit dimmer did not come back as its level: ${JSON.stringify(back)}`);
  // `ramp_ms` is optional and unreported, so it is left out rather than sent as null; `ramp_start`
  // needs a direction nothing reports, so it never appears at all.
  ok(!("ramp_ms" in back[0].args), "an unreported optional argument was sent anyway");

  const dead = putBack(bulb({ level: 0, on: false, online: true }));
  ok(dead.length === 1 && dead[0].command === "off",
     `a dark lamp came back as ${JSON.stringify(dead)} rather than \`off\``);

  // A plain switch: no command carries a value, so the boolean is the only thing to say.
  const relay: Binding = {
    ...bulb({ on: true, online: true }),
    id: 18, kind: "switch", commands: [cmd("on"), cmd("off"), cmd("toggle")],
  };
  const flipped = putBack(relay);
  ok(flipped.length === 1 && flipped[0].command === "on",
     `a switch did not come back as on: ${JSON.stringify(flipped)}`);

  // A device that has reported nothing has nothing to restore, and inventing a default would put
  // a bulb somewhere it never was on the way back out of a preview.
  ok(putBack(bulb({})).length === 0, "a silent device produced a restore step");

  // Set a light, try it, add another, try again — and the second one has to be in the snapshot or
  // it is left lit by a preview the page has just declared undone.
  const hall: Binding = { ...bulb({ level: 0, on: false, online: true }), id: 30, name: "Hall" };
  const kitchen = bulb({ level: 0, on: false, online: true });
  const of = (id: number) => (id === hall.id ? hall : id === kitchen.id ? kitchen : undefined);
  const first = holding(null, [{ binding: 7, command: "set_level", args: { level: 60 } }], of);
  ok(first.length === 1 && first[0].binding === 7, `the first Try held ${JSON.stringify(first)}`);
  const second = holding(first, [
    { binding: 7, command: "set_level", args: { level: 60 } },
    { binding: 30, command: "set_level", args: { level: 90 } },
  ], of);
  ok(second.map((s) => s.binding).join() === "7,30",
     `a fixture added between two tries was not held: ${JSON.stringify(second)}`);
  // …and the one already held keeps the state it was in before the *first* try, not the one the
  // preview left it in. Handed a bulb now reporting 60, the held step is still the original off.
  const moved = holding(second, [{ binding: 7, command: "set_level", args: { level: 60 } }],
                        (id) => (id === 7 ? bulb({ level: 60, on: true }) : of(id)));
  ok(moved.filter((s) => s.binding === 7).length === 1 && moved[0].command === "off",
     `a held snapshot was taken again from the preview: ${JSON.stringify(moved)}`);

  /* ---------------------------------------------------------------- what it looks like */

  ok(lit(bulb({ level: 60, on: true })).level === 60, "a lit fixture read the wrong level");
  ok(lit(bulb({ level: 60, on: true }), { off: {} }).level === 0,
     "a fixture told to be off still drew as lit");
  ok(lit(bulb({ level: 0, on: false }), { set_level: { level: 80 } }).level === 80,
     "the composition did not beat the live state");
  ok(lit(bulb({})).level === null, "a fixture that has said nothing claimed to be off");
  ok(lit(bulb({ on: true })).level === 100, "a non-dimming light on did not read as full");

  const cool = lit(bulb({ level: 50, kelvin: 6500 })).hex;
  const cosy = lit(bulb({ level: 50, kelvin: 2200 })).hex;
  ok(cool !== cosy && cool.startsWith("#"), `kelvin did not colour the symbol: ${cool} ${cosy}`);
  ok(lit(bulb({ level: 50 }), { set_cct: { kelvin: 2200 } }).hex === cosy,
     "a composed temperature did not colour the symbol");
  ok(lit(bulb({ level: 50, hue: 210, sat: 80 })).hex === "hsl(210 80% 60%)",
     "a colour bulb did not draw its colour");
  ok(lit(bulb({ level: 50, hue: 210, sat: 0 })).hex === WARM,
     "a bulb sitting at zero saturation drew as a colour rather than as white");

  return "scene ok";
}
