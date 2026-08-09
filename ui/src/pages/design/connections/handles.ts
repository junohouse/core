/** The ids the canvas writes onto its handles and edges, and how to read them back.
 *
 *  React Flow gives a line two strings and nothing else, so every fact about what a line *is*
 *  has to survive a round trip through them. Encoding and decoding sit together here because
 *  the only bug either can have is disagreeing with the other.
 */

import type { Source, Target } from "../../../lib/links";
import type { Term } from "../../../lib/doc";

/** A room command as one string, because a room appears on the canvas once per command it is
 *  asked for — "Cinema · all lights on" and "Cinema · everything off" are two boxes. */
export const roomKey = (room: number, command: string) => `${room}:${command}`;

export const splitRoomKey = (key: string): [number, string] => {
  const cut = key.indexOf(":");
  return [Number(key.slice(0, cut)), key.slice(cut + 1)];
};

/** The source a handle names, for the two handle kinds that start a line. */
export function sourceOfHandle(handle: string): Source | null {
  if (handle.startsWith("btn-")) {
    const [, binding, key] = handle.split("-");
    return { kind: "key", binding: Number(binding), key: Number(key), action: "clicked" };
  }
  if (handle.startsWith("edge-")) {
    const [, binding, key, to] = handle.split("-");
    return { kind: "state", binding: Number(binding), key, to: to === "1" };
  }
  return null;
}

/** The target a handle names, and — for a room — which of its commands the box is. */
export function targetOfHandle(handle: string): { target: Target; command?: string } | null {
  if (handle.startsWith("load-")) {
    return { target: { kind: "binding", id: Number(handle.slice(5)) } };
  }
  if (handle.startsWith("room-")) {
    const [, id, ...rest] = handle.split("-");
    return { target: { kind: "room", id: Number(id) }, command: rest.join("-") };
  }
  return null;
}

/** The id of a line around a gate.
 *
 *  Pipes rather than colons: a gate's own id has colons in it (`gate:12`, `gate:new:3`), and
 *  an id you cannot split back apart is an id that deletes the wrong thing. */
export const gateEdgeId = (gate: string, part: "when" | "if" | "out", what = "") =>
  `g|${part}|${gate}|${what}`;

export const targetTag = (t: Target) => t.kind === "room" ? `r${t.id}` : `b${t.id}`;

export function readGateEdge(id: string):
  { gate: string; part: "when" | "if" | "out"; term?: Term; out?: Target } | null {
  if (!id.startsWith("g|")) return null;
  const [, part, gate, what] = id.split("|");
  if (part === "if") {
    const [binding, key, to] = what.split("~");
    return { gate, part, term: { binding: Number(binding), key, to: to === "1" } };
  }
  if (part === "out") {
    return { gate, part, out: what.startsWith("r")
      ? { kind: "room", id: Number(what.slice(1)) }
      : { kind: "binding", id: Number(what.slice(1)) } };
  }
  return { gate, part: "when" };
}
