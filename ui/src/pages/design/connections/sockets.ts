/** What a box on the connections canvas is made of.
 *
 *  A socket is one end of a line. Everything that draws, offers or validates a line agrees on
 *  this type — the canvas, the side panel and the palette — so "can this reach that" has one
 *  answer rather than three that nearly agree.
 */

import type { Project } from "../../../api";
import type { Gate } from "../../../lib/doc";
import { deviceOfBinding, allBindings } from "../../../lib/project";
import { keyList, type Source, type Target } from "../../../lib/links";

/** One end of a line, named the way the handles are.
 *
 *  `cls` is the HDMI/STEREO class for a signal socket, the relay/ir_out kind for a control
 *  one, the keypad binding for a key, `<state>:<0|1>` for a sensor's edge, the room command
 *  for a room, and the node id for a gate. */
export type Socket = {
  /** The device this is on. Rooms use the negative of their id and gates use 0, so one number
   *  answers "is this the same box" for all three. */
  device: number;
  kind:
    | "sig-in" | "sig-out" | "ctl" | "port" | "btn" | "edge" | "load" | "room"
    | "gate-when" | "gate-if" | "gate-out";
  id: number;
  name: string;
  cls: string;
  /** What this line does, for a socket that already has one — "Press · Toggle". Only a button
   *  link carries anything; a cable is only ever plugged in or not. */
  note?: string;
  /** Which link this end belongs to. Two lines can run from one key to one lamp, so cutting
   *  has to name the one being cut rather than the pair of ends. */
  linkId?: number;
};

export type DeviceData = {
  onPick: (s: Socket) => void;
  label: string;
  keys: { key: number; label: string; binding: number }[];
  edges: { key: string; to: boolean; label: string; binding: number }[];
  /** Of those, the ones a line already runs from — `<binding>:<key>:<0|1>`. Always drawn,
   *  whatever else the block is hiding, or a line would end at nothing. */
  linked: Set<string>;
  loads: { id: number; name: string; kind: string }[];
  room: string;
  focused: boolean;
  signal: { id: number; dir: "provider" | "consumer"; class: string; name: string }[];
  control: { id: number; kind: string; name: string; required: boolean }[];
  ports: { id: number; name: string; kind: string }[];
  /** Sockets whose every line leaves this drawing, as `handle → the room the far end is in`.
   *  Crossed out rather than left looking free: a matrix output already cabled to another room
   *  is the one socket you cannot use. See `awaySockets`. */
  away: Record<string, string>;
  /** Drawn in the palette rather than on the canvas: same box, no handles to drag from and
   *  nothing to click. */
  preview?: boolean;
};

export type RoomData = {
  onPick: (s: Socket) => void;
  room: number;
  label: string;
  /** Which of the room's commands this box is. One box per endpoint — "Cinema · all lights
   *  on" — because that is the thing an installer draws a line to. */
  command: string;
  title: string;
  preview?: boolean;
};

export type GateData = {
  op: Gate["op"];
  /** What is wired into it, in words, for the times the sensor itself is off screen. */
  terms: string[];
  onOp: (op: Gate["op"]) => void;
  /** Drawn but not yet part of a rule — no trigger, or nothing it drives, or nothing in it. */
  pending: boolean;
  preview?: boolean;
};

/** Will a line from `from` land here? The same rule the server enforces, said in the drawing
 *  so that a socket which cannot take the line is crossed out before anybody tries. */
export function canJoin(from: Socket | null, to: Socket): boolean {
  if (!from) return true;
  if (from.device === to.device) return false;
  switch (from.kind) {
    case "sig-out": return to.kind === "sig-in" && to.cls === from.cls;
    case "sig-in": return to.kind === "sig-out" && to.cls === from.cls;
    case "port": return to.kind === "ctl" && to.cls === from.cls;
    case "ctl": return to.kind === "port" && to.cls === from.cls;
    // A source drives a load or a whole room, or goes through a gate on the way. Only a state
    // can be a *condition*: "the light is on" is something that holds, where a key press is
    // something that happens once and is over.
    case "btn": return to.kind === "load" || to.kind === "room" || to.kind === "gate-when";
    case "edge":
      return to.kind === "load" || to.kind === "room"
        || to.kind === "gate-when" || to.kind === "gate-if";
    case "load": case "room":
      return to.kind === "btn" || to.kind === "edge" || to.kind === "gate-out";
    case "gate-when": return to.kind === "btn" || to.kind === "edge";
    case "gate-if": return to.kind === "edge";
    case "gate-out": return to.kind === "load" || to.kind === "room";
  }
}

/** A signal endpoint as a socket. */
export function sig(device: number, s: { id: number; name: string; class: string },
                    kind: "sig-in" | "sig-out"): Socket {
  return { device, kind, id: s.id, name: s.name, cls: s.class };
}

/** The socket a handle id names, using what the node already knows about itself. */
export function socketOf(device: number, handle: string, d: DeviceData): Socket | null {
  if (handle.startsWith("sig-in-")) {
    const c = d.signal.find((s) => s.dir === "consumer" && s.id === Number(handle.slice(7)));
    return c ? { device, kind: "sig-in", id: c.id, name: c.name, cls: c.class } : null;
  }
  if (handle.startsWith("sig-out-")) {
    const c = d.signal.find((s) => s.dir === "provider" && s.id === Number(handle.slice(8)));
    return c ? { device, kind: "sig-out", id: c.id, name: c.name, cls: c.class } : null;
  }
  if (handle.startsWith("ctl-")) {
    const c = d.control.find((c) => c.id === Number(handle.slice(4)));
    return c ? { device, kind: "ctl", id: c.id, name: c.name, cls: c.kind } : null;
  }
  if (handle.startsWith("port-")) {
    const p = d.ports.find((p) => p.id === Number(handle.slice(5)));
    return p ? { device, kind: "port", id: p.id, name: p.name, cls: p.kind } : null;
  }
  if (handle.startsWith("btn-")) {
    const [, binding, key] = handle.split("-");
    const k = d.keys.find((k) => k.binding === Number(binding) && k.key === Number(key));
    return k ? { device, kind: "btn", id: k.key, name: k.label, cls: String(k.binding) } : null;
  }
  if (handle.startsWith("edge-")) {
    const [, binding, key, to] = handle.split("-");
    const e = d.edges.find((e) => e.binding === Number(binding) && e.key === key
      && e.to === (to === "1"));
    return e ? { device, kind: "edge", id: e.binding, name: e.label,
                 cls: `${e.key}:${e.to ? 1 : 0}` } : null;
  }
  const l = d.loads.find((l) => l.id === Number(handle.slice(5)));
  return l ? { device, kind: "load", id: l.id, name: l.name, cls: l.kind } : null;
}

/** The source a socket names, for the two socket kinds that start a line. */
export function sourceOf(s: Socket): Source | null {
  if (s.kind === "btn") {
    return { kind: "key", binding: Number(s.cls), key: s.id, action: "clicked" };
  }
  // `cls` on an edge socket is `<state key>:<0|1>`.
  if (s.kind === "edge") {
    const [key, to] = s.cls.split(":");
    return { kind: "state", binding: s.id, key, to: to === "1" };
  }
  return null;
}

/** The target a socket names. */
export function targetOf(s: Socket): Target | null {
  if (s.kind === "load") return { kind: "binding", id: s.id };
  if (s.kind === "room") return { kind: "room", id: s.id };
  return null;
}

/** What to call a line's source in the rule's own name. */
export function sourceLabel(project: Project, s: Source): string {
  const b = allBindings(project).find((x) => x.id === s.binding);
  if (s.kind === "key") {
    return keyList(b ?? ({ capabilities: {} } as never))
      .find((k) => k.key === s.key)?.label ?? `Key ${s.key}`;
  }
  const st = b?.states?.find((x) => x.key === s.key);
  const title = st?.title ?? s.key;
  return s.to ? title : `Not ${title.toLowerCase()}`;
}

/** What a condition says, in the words on the sockets: "Hall motion · Detected". */
export function termLabel(project: Project, t: { binding: number; key: string; to: boolean }) {
  const owner = deviceOfBinding(project, t.binding);
  const what = sourceLabel(project, { kind: "state", binding: t.binding, key: t.key, to: t.to });
  return owner ? `${owner.name} · ${what}` : what;
}

/** A link's source as the socket that draws it. */
export function sourceSocket(project: Project, s: Source): Socket | null {
  const owner = deviceOfBinding(project, s.binding);
  if (!owner) return null;
  return s.kind === "key"
    ? { device: owner.id, kind: "btn", id: s.key, name: sourceLabel(project, s),
        cls: String(s.binding) }
    : { device: owner.id, kind: "edge", id: s.binding, name: sourceLabel(project, s),
        cls: `${s.key}:${s.to ? 1 : 0}` };
}

/** A load — a light, a blind — as a socket. */
export function loadSocket(project: Project, binding: number): Socket | null {
  for (const d of project.devices) {
    const b = d.bindings.find((b) => b.id === binding);
    if (b) return { device: d.id, kind: "load", id: b.id, name: b.name, cls: b.kind };
  }
  return null;
}

/** A provider binding — a relay, an IR port — as a socket. */
export function portSocket(project: Project, binding: number): Socket | null {
  for (const d of project.devices) {
    const b = d.bindings.find((b) => b.id === binding);
    if (b) return { device: d.id, kind: "port", id: b.id, name: b.name, cls: b.kind };
  }
  return null;
}

/** Join or cut a line named by its two ends, whichever way round they were clicked. */
export function signalEnds(a: Socket, b: Socket) {
  const out = a.kind === "sig-out" ? a : b;
  const inn = a.kind === "sig-out" ? b : a;
  return {
    from_device: out.device, from_connection: out.id,
    to_device: inn.device, to_connection: inn.id,
  };
}

/** A room command as a socket. A room is on the canvas once per command it is asked for — see
 *  the node set — so the command is part of which socket this is. */
export function roomSocket(
  project: Project, id: number, command: string, title: string,
): Socket | null {
  const r = project.rooms.find((r) => r.id === id);
  return r ? { device: -id, kind: "room", id, name: `${r.title} · ${title}`, cls: command }
    : null;
}
