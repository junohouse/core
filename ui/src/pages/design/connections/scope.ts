/** Who belongs on a drawing.
 *
 *  Split out of `build.ts` because it is the one part of the picture that is pure arithmetic
 *  over a project — no React, no canvas, no icons — and so the one part a `.check.ts` can load
 *  and pin down.
 */

import type { Project } from "../../../api";
import type { Link } from "../../../lib/links";
// Explicit extension so the `.check.ts` harness can load this — see `design/tree.ts`.
import { deviceOfBinding, roomName, roomOf } from "../../../lib/project.ts";
import type { Wiring } from "./build";

/** Could a line ever run between these two?
 *
 *  The test is about *ends*, not about what is already drawn: a receiver and a television are
 *  compatible because one has an HDMI output and the other an HDMI input, whether or not a
 *  cable has been run. Anything already joined is compatible by definition — including a line
 *  drawn before somebody edited a manifest, which should not vanish from the picture just
 *  because the two ends stopped matching.
 */
export function joined(
  project: Project, wiring: Wiring, links: Link[], a: number, b: number,
): boolean {
  if (a === b) return true;
  return wiring.signal_links.some((l) =>
      (l.from_device === a && l.to_device === b) || (l.from_device === b && l.to_device === a))
    || wiring.control_links.some((l) => {
      const owner = project.devices.find((d) => d.bindings.some((x) => x.id === l.to))?.id;
      return (l.device === a && owner === b) || (l.device === b && owner === a);
    })
    || links.some((l) => {
      const from = project.devices
        .find((d) => d.bindings.some((x) => x.id === l.source.binding))?.id;
      const has = (id: number, binding: number) =>
        !!project.devices.find((d) => d.id === id)?.bindings.some((x) => x.id === binding);
      const drives = (id: number) => l.targets.some((t) => t.kind === "binding"
        && has(id, t.id));
      // A device that only supplies a condition is part of this line too — leave it out and
      // the gate has a line coming into it from nowhere.
      const asks = (id: number) => (l.gate?.terms ?? []).some((t) => has(id, t.binding));
      return (from === a && (drives(b) || asks(b)))
        || (from === b && (drives(a) || asks(a)));
    });
}

/** Is this device worth a box on a *room's* drawing?
 *
 *  In the room, and joined to something the drawing will also show. "Joined to anything at
 *  all" was not the same question: a keypad in the kitchen driving a lamp in the den put the
 *  lamp on the den's drawing on its own, a box with no line reaching it, because the keypad
 *  holding the other end of that line lives on the kitchen's drawing instead.
 *
 *  Anything physically wired is the exception, because a cable brings its far end onto the
 *  drawing wherever that lives — see `buildGraph`. A television fed by a matrix in a rack two
 *  floors down keeps its line and belongs here; the matrix comes with it. A button link does
 *  not work that way: the keypad stays on the drawing of the room it is in.
 */
export function inRoom(
  project: Project, wiring: Wiring, links: Link[], room: number, id: number,
): boolean {
  const at = (device: number) =>
    roomOf(project, project.devices.find((d) => d.id === device))?.id;
  if (at(id) !== room) return false;
  return cabled(project, wiring, id)
    || project.devices.some((d) =>
      d.id !== id && at(d.id) === room && joined(project, wiring, links, id, d.id));
}

/** Does a cable or a control connection reach this device? */
const cabled = (project: Project, wiring: Wiring, id: number) =>
  wiring.signal_links.some((l) => l.from_device === id || l.to_device === id)
    || wiring.control_links.some((l) =>
      l.device === id || deviceOfBinding(project, l.to)?.id === id);

/** The sockets on this drawing whose line leaves it, as `device → handle → where the far end
 *  is`.
 *
 *  A room's drawing is not the whole house. The matrix feeding the television in here has
 *  seven other outputs and they go to seven other rooms — drawn as bare sockets they read as
 *  the free ones, which is the opposite of the truth: they are the ones already taken. So a
 *  socket whose every connection lands off this drawing is crossed out and says where the
 *  other end went.
 *
 *  Per socket, not per device: half a matrix is in this room and half of it is not, and that
 *  is the whole point of drawing it.
 */
export function awaySockets(
  project: Project, wiring: Wiring, links: Link[], here: Set<number>,
): Map<number, Record<string, string>> {
  /** Sockets with a line on this drawing, and sockets with a line off it. A socket can have
   *  both — one key driving a lamp in here and a lamp next door — and then it is wired, not
   *  gone. */
  const drawn = new Set<string>();
  const gone = new Map<string, [number, string, string]>();
  const at = (device: number) =>
    roomName(project, project.devices.find((d) => d.id === device), "another room");
  /** One end of one connection, from the point of view of the box it is on. */
  const end = (device: number | undefined, handle: string,
               far: number | undefined, both: boolean) => {
    if (device === undefined || !here.has(device)) return;
    if (both) drawn.add(`${device}\u0000${handle}`);
    else gone.set(`${device}\u0000${handle}`,
                  [device, handle, far === undefined ? "another room" : at(far)]);
  };

  for (const l of wiring.signal_links) {
    const both = here.has(l.from_device) && here.has(l.to_device);
    end(l.from_device, `sig-out-${l.from_connection}`, l.to_device, both);
    end(l.to_device, `sig-in-${l.to_connection}`, l.from_device, both);
  }
  for (const l of wiring.control_links) {
    const owner = deviceOfBinding(project, l.to)?.id;
    const both = here.has(l.device) && owner !== undefined && here.has(owner);
    end(l.device, `ctl-${l.control}`, owner, both);
    end(owner, `port-${l.to}`, l.device, both);
  }
  for (const l of links) {
    const from = deviceOfBinding(project, l.source.binding)?.id;
    const handle = l.source.kind === "key"
      ? `btn-${l.source.binding}-${l.source.key}`
      : `edge-${l.source.binding}-${l.source.key}-${l.source.to ? 1 : 0}`;
    for (const t of l.targets) {
      // A room is a box on this drawing whenever the thing driving it is — see `wantRooms` —
      // so a line into a room never leaves the picture.
      const to = t.kind === "room" ? from : deviceOfBinding(project, t.id)?.id;
      const both = from !== undefined && here.has(from) && to !== undefined && here.has(to);
      end(from, handle, to, both);
      if (t.kind === "binding") end(to, `load-${t.id}`, from, both);
    }
  }

  const away = new Map<number, Record<string, string>>();
  for (const [key, [device, handle, room]] of gone) {
    if (drawn.has(key)) continue;
    away.set(device, { ...(away.get(device) ?? {}), [handle]: room });
  }
  return away;
}
