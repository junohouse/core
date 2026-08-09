/** How the system tree is divided up, and in what order its rows appear.
 *
 *  Shared between the tree that draws the rows and the selection that runs over them: a
 *  shift-range is "everything between these two rows", so if the order it walks is not the
 *  order on screen it selects devices that are not between them — and then moves or deletes
 *  them.
 */

import type { Device, Project, Room } from "../../api";
import { isBridge, roomOf } from "../../lib/project";

/** Infrastructure, drawn above the rooms rather than filed in one of them. */
export const bridgesOf = (project: Project) => project.devices.filter(isBridge);

/** A grouped light is drawn under its group, not beside it — the group is where somebody
 *  reaches for it now. It keeps its room, so this hides it from the room's top level only. */
const loose = (d: Device) => !isBridge(d) && d.group === null;

export const devicesIn = (project: Project, room: Room) =>
  project.devices.filter((d) => loose(d) && roomOf(project, d)?.id === room.id);

export const unplacedOf = (project: Project) =>
  project.devices.filter((d) => loose(d) && !roomOf(project, d));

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
