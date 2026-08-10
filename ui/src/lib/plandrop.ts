/**
 * What a drag onto the floorplan board carries.
 *
 * Two things can be dragged onto the drawing: a tool out of the strip, and a device out of the
 * "not on the plan yet" list. One payload rather than a MIME type each, because the board has one
 * drop handler and a second type is a second thing to forget to read — and because a drag out of
 * anywhere else in the app has to fall straight through: a row out of the device tree carries
 * `device:1,2,3` in `text/plain`, a driver out of the catalogue carries a bare id, and a
 * `.junodrv` carries a file. None of those may put a room on the plan, and one `null` here is
 * cheaper than a test in every handler.
 *
 * The tool is a plain string rather than `Tool`, and that is the one thing about this file that is
 * not free choice: `Tool` is declared in `pages/plan/draw.tsx`, and `lib/` may not reach into a
 * page — nothing here touches a DOM, which is what lets `plandrop.check.ts` run it under bare
 * node. The page tests the string against `TOOLS`, which is the table that decides what a tool is
 * anyway, so an unknown one is refused by the same list that draws the buttons.
 */

const TOOL = "tool:";
const DEVICE = "device:";

/** The payload a draggable block carries. Read by the canvas's drop handler. Matches the
 *  convention `pages/design/connections/Palette.tsx` set with `application/juno-block`. */
export const PLAN_MIME = "application/juno-plan";

export type PlanDrop =
  | { kind: "tool"; tool: string }
  | { kind: "device"; binding: number };

export function planDrag(what: PlanDrop): string {
  return what.kind === "tool" ? TOOL + what.tool : DEVICE + what.binding;
}

/** What a drop should place, or `null` when the payload is not one of ours — or is one of ours
 *  with nothing usable in it, which is the same answer: a drop that cannot say what it is must
 *  leave the drawing alone rather than guess. */
export function planDrop(payload: string): PlanDrop | null {
  if (payload.startsWith(TOOL)) {
    const tool = payload.slice(TOOL.length);
    return tool ? { kind: "tool", tool } : null;
  }
  if (payload.startsWith(DEVICE)) {
    const binding = Number(payload.slice(DEVICE.length));
    // `Number("")` is 0 and `Number("1,2,3")` is NaN, so the integer test is doing two jobs:
    // it refuses an empty payload rather than moving binding 0, and it refuses the device tree's
    // multi-row payload rather than reading the first id out of it.
    return payload.slice(DEVICE.length) !== "" && Number.isInteger(binding)
      ? { kind: "device", binding }
      : null;
  }
  return null;
}

/**
 * Run by `npm run check`. In the module rather than in `plandrop.check.ts` because
 * `tsconfig.json` excludes `src/lib/*.check.ts` from the build, so assertions written in the
 * runner are never seen by `tsc` and one that stopped compiling would pass in silence.
 */
export function check(): string {
  const ok = (c: boolean, why: string) => {
    if (!c) throw new Error(why);
  };
  const same = (a: unknown, b: unknown, why: string) =>
    ok(JSON.stringify(a) === JSON.stringify(b), `${why}: ${JSON.stringify(a)}`);

  same(planDrop(planDrag({ kind: "tool", tool: "room" })), { kind: "tool", tool: "room" },
       "a tool did not survive the round trip");
  same(planDrop(planDrag({ kind: "tool", tool: "halfwall" })), { kind: "tool", tool: "halfwall" },
       "a two-word tool did not survive the round trip");
  same(planDrop(planDrag({ kind: "device", binding: 18 })), { kind: "device", binding: 18 },
       "a device did not survive the round trip");

  // Everything else in the app that can be dragged. Each of these lands on the board sooner or
  // later, and none of them may place anything.
  ok(planDrop("") === null, "an empty payload placed something");
  ok(planDrop("signify.hue.bulb") === null, "a driver id out of the catalogue placed something");
  ok(planDrop("device:1,2,3") === null, "a device tree row placed one of its devices");
  ok(planDrop("device:") === null, "an id-less device payload moved binding 0");
  ok(planDrop("device:abc") === null, "a device payload that is not a number placed something");
  ok(planDrop("device:1.5") === null, "half a binding id placed something");
  ok(planDrop("tool:") === null, "a nameless tool placed something");

  return "plandrop ok";
}
