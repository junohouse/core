/** How the system tree is divided up, and in what order its rows appear.
 *
 *  Shared between the tree that draws the rows and the selection that runs over them: a
 *  shift-range is "everything between these two rows", so if the order it walks is not the
 *  order on screen it selects devices that are not between them — and then moves or deletes
 *  them.
 */

import type { Device, Project, Room } from "../../api";
// Explicit extension so the `.check.ts` harness can load this: `node --experimental-strip-types`
// resolves paths itself and does not guess at one. Type-only imports are erased and need none.
import { isBridge, ownedByItsParent, roomOf } from "../../lib/project.ts";

/** Infrastructure, drawn above the rooms rather than filed in one of them.
 *
 *  Only the ones at the top. A bridge can sit under another — an adapter is a device now and its
 *  radios hang beneath it — and those are drawn by the row that owns them, from `children`.
 *  Listing every bridge here as well put the adapter and its own access point side by side under
 *  `Bridges`, as though they were two unrelated systems. */
export const bridgesOf = (project: Project) =>
  project.devices.filter((d) => isBridge(d) && !d.parent);

/** A grouped light is drawn under its group, not beside it — the group is where somebody
 *  reaches for it now. It keeps its room, so this hides it from the room's top level only. */
const loose = (d: Device, project: Project) =>
  !isBridge(d) && d.group === null && !ownedByItsParent(project, d);

export const devicesIn = (project: Project, room: Room) =>
  project.devices.filter((d) => loose(d, project) && roomOf(project, d)?.id === room.id);

export const unplacedOf = (project: Project) =>
  project.devices.filter((d) => loose(d, project) && !roomOf(project, d));

/** Device rows in the order they appear, which is what a shift-range has to run over. */
export function visibleDevices(project: Project, expansion: {
  open: Set<number>; openBridges: boolean; expanded: Set<number>;
}): number[] {
  const out: number[] = [];
  const walk = (d: Device) => {
    out.push(d.id);
    if (expansion.expanded.has(d.id)) {
      // Same nesting the rows use — a group's members hang off it exactly the way a bridge's
      // children do.
      const nested = d.is_group ? d.members : d.children;
      project.devices.filter((c) => nested.includes(c.id)).forEach(walk);
    }
  };
  if (expansion.openBridges) bridgesOf(project).forEach(walk);
  for (const room of project.rooms) {
    if (!expansion.open.has(room.id)) continue;
    devicesIn(project, room).forEach(walk);
  }
  unplacedOf(project).forEach(walk);
  return out;
}

/** The one line about a device, chosen from whichever of its bindings is actually answering the
 *  question somebody asked by looking at it.
 *
 *  This took the first binding with anything to say, which is the first one its manifest happens
 *  to declare. A VIZIO declares the player first and the television second, so a set that was on
 *  and showing HDMI 2 was summarised as "stopped" — true of SmartCast, which was not playing
 *  anything, and the opposite of true about the television in the room.
 *
 *  Power comes first because "is it on" is the first thing anybody wants to know, and the
 *  binding that reports `on` is the one that can answer it.
 */
export function summaryOf(device: Device): string {
  const said = device.bindings.filter((b) => b.state && b.state !== "—");
  const powered = said.find((b) => b.values.on !== undefined);
  return (powered ?? said[0])?.state ?? "";
}
