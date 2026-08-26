/** The questions every pane asks of a project.
 *
 *  "Which room is this device in", "which device owns this binding", "what can this binding
 *  trigger on" — each of these was written out inline in four or five places, which is four or
 *  five chances for them to stop agreeing. The tree deciding a bridge is one thing and the
 *  canvas deciding it is another is exactly the bug this file exists to prevent.
 */

import type { Binding, Device, Project, Room } from "../api";

/** The room a device is in — the one holding any of its bindings. A device is in one room; the
 *  bindings are how the project records it. */
export const roomOf = (project: Project, device: Device | undefined): Room | undefined =>
  device && project.rooms.find((r) => device.bindings.some((b) => r.bindings.includes(b.id)));

/** The room's own name, or the words the panes use when there is not one. */
export const roomName = (project: Project, device: Device | undefined, blank = "no room") =>
  roomOf(project, device)?.title ?? blank;

/** The device a binding belongs to. */
export const deviceOfBinding = (project: Project, binding: number): Device | undefined =>
  project.devices.find((d) => d.bindings.some((b) => b.id === binding));

/** Every binding in the house, for the panes that work in bindings rather than devices. */
export const allBindings = (project: Project): Binding[] =>
  project.devices.flatMap((d) => d.bindings);

export const bindingOf = (project: Project, id: number): Binding | undefined =>
  allBindings(project).find((b) => b.id === id);

/** A bridge is infrastructure, not furniture. It lives in a cupboard and serves the whole
 *  house, so filing it under one room says something untrue about where its lights are. */
export const isBridge = (d: Device) => d.bindings.some((b) => b.kind === "bridge");

/** A panel's own division of the house, rather than anything standing in a room. */
export const isPartition = (d: Device) =>
  d.bindings.some((b) => b.kind === "security_partition");

/** Drawn only under the device that owns it, never at a room's top level or in "Not in a room".
 *
 *  A screen's CEC link is the case: a wire is not in a room, it belongs to the machine at its
 *  end, and the row for it belongs under that machine. Without this it was stranded under "Not in
 *  a room" — filed away from the only thing that explains what it is.
 *
 *  Not every child. A bridge's children are things in their own right — a Hue bulb is in the
 *  kitchen, and somebody filing one looks for it in the room or in the unplaced list — so this is
 *  narrowed to a parent that is *not* a bridge, which is a device that owns its child outright.
 *
 *  A security partition is the exception that proves it. It hangs off a panel, which is a bridge,
 *  but it is not furniture: it is how that panel divides the house, and it covers as many rooms
 *  as somebody programmed into it. Filing it in one of them says something untrue, and the room
 *  it landed in was whichever the house happened to list first. Its zones are ordinary things in
 *  ordinary rooms and keep their own. */
export const ownedByItsParent = (project: Project, d: Device) =>
  d.parent !== null
  && !!project.devices.find(
    (p) => p.id === d.parent && (!isBridge(p) || isPartition(d)),
  );

/** A load's name, qualified by its device when the device has more than one. */
export function loadName(project: Project, binding: number): string {
  for (const d of project.devices) {
    const b = d.bindings.find((b) => b.id === binding);
    if (b) return d.bindings.length > 1 ? `${d.name} · ${b.name}` : d.name;
  }
  return `binding ${binding}`;
}

/** The proxies that *provide* a control connection, so a binding of one is a socket somebody
 *  can wire to. Mirrors `ControlKind::provider_proxy` in the SDK. */
export const CONTROL_PROXIES = new Set(["relay", "contact", "ir_out", "serial_port"]);

/** The edges a binding can trigger on: a boolean state going each way.
 *
 *  A motion sensor's `detected → true` and `→ false` are two sockets rather than one with a
 *  setting, because they are two different lines an installer draws — motion turns the lights
 *  on, clear turns them off — and drawing them as one would mean the second could not exist.
 *
 *  Deliberately state rather than notification: `detected_changed` fires on both edges and
 *  carries which in a parameter, so it cannot be a socket at all. */
/** What a state's two edges are called on this particular binding.
 *
 *  The contract's word for a sensor is `detected`, and for a motion or a glass break that is
 *  exactly right. A contact does not detect: it is open or closed. That is the word on the
 *  sensor, on the alarm panel and in what anybody says out loud, so a rule reading "Not
 *  detected" against a shut front door is one nobody can check at a glance. */
function edgeWords(b: Binding, key: string, title: string): [string, string] {
  if (key === "detected" && ["door", "window"].includes(String(b.capabilities?.kind ?? ""))) {
    return ["Open", "Closed"];
  }
  return [title, `Not ${title.toLowerCase()}`];
}

export function sourceEdges(b: Binding, qualify = false): {
  key: string; to: boolean; label: string; binding: number;
}[] {
  if (b.kind === "keypad") return [];
  // Qualified by which binding it belongs to when a device has more than one that could
  // offer the same thing. A VIZIO is a `media_player` and a `tv`, both contracts carry a
  // `mute` state, and both are true of it — so its block listed `Muted` twice with no way to
  // tell which was which. Same rule as `loadName`: name the part only when there is a choice.
  const of = (title: string) => (qualify ? `${b.name} · ${title}` : title);
  return (b.states ?? [])
    .filter((st) => st.type === "bool" && st.key !== "online")
    .flatMap((st) => {
      const [on, off] = edgeWords(b, st.key, st.title);
      return [
        { key: st.key, to: true, label: of(on), binding: b.id },
        { key: st.key, to: false, label: of(off), binding: b.id },
      ];
    });
}

/** Numbers should stay numbers: the contracts range-check them, and a string is refused. */
export function coerce(v: string): unknown {
  if (v === "true") return true;
  if (v === "false") return false;
  const n = Number(v);
  return v !== "" && !Number.isNaN(n) ? n : v;
}
