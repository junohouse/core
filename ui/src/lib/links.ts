import { api, type Automation, type Binding, type Command, type Project } from "../api";
import {
  conditionOf, gateOf,
  type Action, type Condition, type Doc, type Gate, type Term, type Trigger,
} from "./doc";
import { bindingOf } from "./project";

/** A key on a keypad wired to a load — the third kind of line on the connections canvas.
 *
 *  It is a *connection*, not a setting on the keypad: an installer draws a keypad to the lights
 *  it drives the same way they draw an output into an input, and the picture is the wiring of
 *  the house either way. So this file is the model — what a link is, how it is read back and
 *  what it is written as — and the canvas draws it.
 *
 *  Underneath it is an ordinary automation. This house already has a rule format, an execution
 *  path, journalling and an editor; "press this, do that" is a rule, and inventing a second
 *  engine for the same sentence would mean two things to keep working. The rules this writes
 *  carry `created_by: "button"`, which is how they are found again. Open one on the Automations
 *  page and it is a rule like any other — editable into something the canvas can no longer
 *  draw, which is the point rather than a leak.
 *
 *  What the trade needs, and a rule editor makes tedious:
 *    · **many to one and one to many** — three keypads may drive the hall light, and one key
 *      may drive every light in a room. Neither is special: they are separate lines.
 *    · **toggle**, because half the buttons in a house are one rocker.
 *    · **a level or a color carried with the press** — "this key is the 30% one" is drawn
 *      rather than programmed.
 */
/** What starts the line.
 *
 *  A keypad key was the first one and is no longer the only one: a motion sensor and a door
 *  contact are inputs in exactly the same sense, and an installer wiring "motion → lights on"
 *  is drawing the same kind of line as "key 1 → lights on". So the source is a union, and the
 *  canvas draws a socket per source whatever the device is.
 *
 *  A sensor triggers on **state**, not on its notification: `detected_changed` fires on both
 *  edges and carries which one in a parameter, while `detected → true` is the thing somebody
 *  means by "when there is motion". Both are legal rules; this is the one you would write. */
export type Source =
  | { kind: "key"; binding: number; key: number; action: string }
  | { kind: "state"; binding: number; key: string; to: boolean };

/** What the line drives. A room is a target in its own right — "everything off", "all lights
 *  on", a scene — and is not reducible to the bindings in it: the room knows things about
 *  itself that its devices do not. */
export type Target =
  | { kind: "binding"; id: number }
  | { kind: "room"; id: number };

export type { Gate, Term } from "./doc";

export type Link = {
  /** The automation behind it, once saved. */
  id?: number;
  source: Source;
  /** What must hold for the line to do anything. */
  gate?: Gate;
  /** Conditions this canvas cannot draw — a time range, a nested group, a comparison against a
   *  number. Kept verbatim and written back untouched, so opening a rule here and saving it
   *  does not quietly delete the half somebody wrote in the editor. */
  keep?: Condition[];
  /** What to send, named the way the target's own contract names it: `toggle`, `set_level`,
   *  `set_color`, `set_cct`, `open`, `set_speed`.
   *
   *  Derived, never listed here. Core resolves each device's contract against what its
   *  hardware said it can do — a bulb that cannot change color has no `set_color` in its
   *  command set, a fan has `set_speed`, a blind has `open` — so what this offers is exactly
   *  what the thing on the other end can be asked. A fixed list of five would have been wrong
   *  for the sixth device anybody added. */
  command: string;
  /** Its parameters, built from the same declarations the control surfaces are built from. */
  args: Record<string, unknown>;
  /** What it drives. One line on the canvas is one target; the rule format allows several,
   *  and a rule written elsewhere with several still reads back here. */
  targets: Target[];
};

export const sameTarget = (a: Target, b: Target) => a.kind === b.kind && a.id === b.id;

export const sameSource = (a: Source, b: Source) =>
  a.kind === b.kind && a.binding === b.binding
  && (a.kind === "key"
    ? a.key === (b as Extract<Source, { kind: "key" }>).key
    : a.key === (b as Extract<Source, { kind: "state" }>).key
      && a.to === (b as Extract<Source, { kind: "state" }>).to);

export const sameTerm = (a: Term, b: Term) =>
  a.binding === b.binding && a.key === b.key && a.to === b.to;

/** Can a line start here? A keypad's keys, or anything with a state that goes two ways — a
 *  motion sensor's `detected`, a contact's `closed`. `online` is excluded: a device dropping
 *  off the network is a fault, not a switch. */
export function canSource(b: Binding): boolean {
  return b.kind === "keypad"
    || (b.states ?? []).some((s) => s.type === "bool" && s.key !== "online");
}

/** Proxies a button can drive. Deliberately short: this is for the everyday link, and a keypad
 *  that has to set a thermostat is a rule somebody should read before it runs.
 *
 *  A fan belongs here for the same reason a blind does — a wall keypad turning the ceiling fan
 *  off on the way out of the room is the everyday link, not a rule anybody needs to read. */
export const DRIVABLE = new Set(["light", "switch", "blind", "lock", "fan"]);

/** What the key did. `clicked` is the one every keypad has; the rest need the hardware to be
 *  able to tell them apart, which its capabilities say. */
export const ACTIONS = [
  { id: "clicked", label: "Press", cap: null },
  { id: "double_clicked", label: "Double press", cap: "has_double" },
  { id: "held", label: "Hold", cap: "has_hold" },
  { id: "released", label: "Release", cap: "has_hold" },
] as const;

/** The order the everyday commands read in. Anything a driver offers that is not here follows,
 *  in the contract's own order — this is presentation, not a whitelist. */
const FIRST = ["toggle", "on", "off", "set_level", "set_color", "set_cct"];

/** What the loads on the far end of a line can be asked to do.
 *
 *  The intersection when a line drives several: offering `set_color` for two bulbs and a
 *  switch would write a rule that half-fails, and a rule that half-fails is worse than one
 *  that was never offered. */
export function commandsFor(
  project: Project, targets: Target[], roomCommands: Command[] = [],
): Command[] {
  // A room's command set is the house's, served by core — see `Runtime::COMMANDS`. A line
  // into a room and a line into a lamp are different vocabularies, and mixing them would
  // offer `set_level` to a room that has no such command.
  if (targets.some((t) => t.kind === "room")) return roomCommands;
  const sets = targets.map((t) => bindingOf(project, t.id)?.commands ?? []);
  if (sets.length === 0) return [];
  const [first, ...rest] = sets;
  const shared = first.filter((c) => rest.every((s) => s.some((x) => x.name === c.name)));
  return [...shared].sort((a, b) => {
    const ai = FIRST.indexOf(a.name), bi = FIRST.indexOf(b.name);
    return (ai < 0 ? 99 : ai) - (bi < 0 ? 99 : bi);
  });
}

/** A new line does the thing a button does when nobody has said otherwise. `toggle` where the
 *  load has one, its first command where it does not — a blind has no toggle and a scene has
 *  only `activate`. */
export const newLink = (source: Source, target: Target, commands: Command[] = []): Link => ({
  source,
  command: commands.some((c) => c.name === "toggle") ? "toggle"
    : commands[0]?.name ?? "toggle",
  args: {},
  targets: [target],
});

/** The keys a keypad has, named the way the device names them. */
export function keyList(keypad: Binding): { key: number; label: string }[] {
  const caps = keypad.capabilities ?? {};
  const count = Number(caps.key_count ?? 0) || 1;
  const labels = String(caps.key_labels ?? "").split(",").map((s) => s.trim());
  return Array.from({ length: count }, (_, i) => ({
    key: i + 1,
    label: labels[i] || `Key ${i + 1}`,
  }));
}

/** Which actions this keypad can actually report. A hold offered on hardware that cannot tell
 *  one from a press is a line that never fires. */
export function actionsFor(keypad: Binding) {
  const caps = keypad.capabilities ?? {};
  return ACTIONS.filter((a) => !a.cap || caps[a.cap] === true);
}

/** Every saved rule that is a button link. Anything edited into a shape this cannot draw is
 *  skipped rather than mangled. */
export function linksOf(automations: Automation[]): Link[] {
  return automations.flatMap((a): Link[] => {
    if (a.created_by !== "button") return [];
    const t = a.doc.trigger[0];
    if (!t) return [];

    const source: Source | null =
      t.kind === "event" && t.params?.key !== undefined
        ? { kind: "key", binding: t.binding, key: Number(t.params.key), action: t.name }
        : t.kind === "state"
          ? { kind: "state", binding: t.binding, key: t.key, to: t.to === true }
          : null;
    if (!source) return [];

    const actions = a.doc.action.filter(
      (x): x is Extract<Action, { kind: "device" } | { kind: "room" }> =>
        x.kind === "device" || x.kind === "room");
    if (actions.length === 0) return [];
    const first = actions[0];

    return [{
      id: a.id,
      source,
      ...gateOf(a.doc.condition ?? []),
      command: first.command,
      args: first.args ?? {},
      targets: actions.map((x): Target =>
        x.kind === "device" ? { kind: "binding", id: x.binding } : { kind: "room", id: x.room }),
    }];
  });
}

/** One line in words: "Press · Toggle", "Hold · 60%", "Press · 2700K". What the canvas labels
 *  an edge with — the argument says more than the command's own name, so it wins when there
 *  is one. */
export function summarize(l: Link, commands: Command[] = []): string {
  const src = l.source;
  const action = src.kind === "key"
    ? ACTIONS.find((a) => a.id === src.action)?.label ?? src.action
    : src.to ? "On" : "Off";
  const a = l.args ?? {};
  const what = typeof a.level === "number" ? `${a.level}%`
    : typeof a.kelvin === "number" ? `${a.kelvin}K`
    : typeof a.hue === "number" ? `${a.hue}° ${a.sat ?? 100}%`
    : typeof a.speed === "number" ? `speed ${a.speed}`
    : typeof a.position === "number" ? `${a.position}%`
    : commands.find((c) => c.name === l.command)?.title ?? l.command.replace(/_/g, " ");
  return `${action} · ${what}`;
}

/** The same, for a line on a canvas.
 *
 *  What the press sends, because the drawing does not say it anywhere else: three keys of a
 *  Pico running into one dimmer are three identical curves, and which of them is on, off and
 *  toggle is the whole question somebody has in front of that picture. The argument comes with
 *  it when there is one — "Press · 60%" is why the same key can run to the same lamp twice.
 *
 *  A line into a room is the exception: the box it lands on is already "Cinema · all lights
 *  on", so the label would be reading it back. Unless it carries an argument, which the box
 *  does not show.
 */
export function labelFor(l: Link, commands: Command[] = []): string {
  const carries = Object.keys(l.args ?? {}).length > 0;
  const toRooms = l.targets.length > 0 && l.targets.every((t) => t.kind === "room");
  return !carries && toRooms ? "" : summarize(l, commands);
}

/** The rule a link is: one trigger, one action per thing it drives. */
export function toDoc(link: Link, sourceLabel: string): Doc {
  const args = Object.keys(link.args ?? {}).length ? { args: link.args } : {};
  const trigger: Trigger = link.source.kind === "key"
    ? {
        kind: "event", binding: link.source.binding, name: link.source.action,
        params: { key: link.source.key },
      }
    // A sensor's edge: `detected → true` rather than the notification, which fires on both.
    : { kind: "state", binding: link.source.binding, key: link.source.key, to: link.source.to };

  return {
    id: link.id,
    // Something findable in a list of forty. The source is already named, so the summary
    // contributes only what it sends — "Detected → off", not "Detected on · off".
    name: `${sourceLabel} → ${summarize(link).split(" · ").pop()}`,
    enabled: true,
    trigger: [trigger],
    condition: conditionOf(link.gate, link.keep),
    action: link.targets.map((t): Action =>
      t.kind === "binding"
        ? { kind: "device", binding: t.id, command: link.command, ...args }
        : { kind: "room", room: t.id, command: link.command, ...args }),
    created_by: "button",
  };
}

export async function saveLink(link: Link, keyLabel: string) {
  return api.saveAutomation(toDoc(link, keyLabel));
}

export async function cutLink(link: Link) {
  if (link.id === undefined) return { error: undefined };
  const r = await api.call("delete_automation", { automation: String(link.id) });
  return { error: r.error ? String(r.error) : undefined };
}

