/** What a binding's keys are called, and what type they are.
 *
 *  Every node in the rule editor asks these — a trigger to know whether to draw a dropdown or
 *  a number box, an action to print the name a person uses rather than the wire name.
 */

import type { Binding } from "../../api";

/** The controller infers a trigger key from the kind of thing a device is; mirror that so a
 *  dropped sensor already says "detected" rather than making you go and find it. */
const PREFERRED: Record<string, string> = {
  sensor: "detected", light: "on", switch: "on", lock: "locked", contact: "closed",
};

export function defaultKey(b: Binding): string {
  const want = PREFERRED[b.kind];
  return b.states.some((s) => s.key === want) ? want : (b.states[0]?.key ?? "on");
}

export const typeOf = (b: Binding | undefined, key: string) =>
  b?.states.find((s) => s.key === key)?.type ?? "bool";

/** What to call a state key, a notification or a command in a rule. Falls back to the wire
 *  name for a device whose contract has not been titled. */
export const stateName = (b: Binding | undefined, key: string) =>
  b?.states.find((s) => s.key === key)?.title ?? key;
export const eventName = (b: Binding | undefined, name: string) =>
  b?.events.find((e) => e.name === name)?.title ?? name;
export const commandName = (b: Binding | undefined, command: string) =>
  b?.commands.find((c) => c.name === command)?.title ?? command;
