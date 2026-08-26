/** Who belongs on a drawing.
 *
 *  Split out of `build.ts` because it is the one part of the picture that is pure arithmetic
 *  over a project — no React, no canvas, no icons — and so the one part a `.check.ts` can load
 *  and pin down.
 */

import type { Project } from "../../../api";
import type { Link } from "../../../lib/links";
// Explicit extension so the `.check.ts` harness can load this — see `design/tree.ts`.
import { roomOf } from "../../../lib/project.ts";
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
 *  Whatever supplies a control port is the exception — `buildGraph` draws a relay bank
 *  wherever it lives, so a device wired to one has its line however far away the rack is.
 */
export function inRoom(
  project: Project, wiring: Wiring, links: Link[], room: number, id: number,
): boolean {
  const at = (device: number) =>
    roomOf(project, project.devices.find((d) => d.id === device))?.id;
  if (at(id) !== room) return false;
  return wiring.control_links.some((l) => l.device === id)
    || project.devices.some((d) =>
      d.id !== id && at(d.id) === room && joined(project, wiring, links, id, d.id));
}
