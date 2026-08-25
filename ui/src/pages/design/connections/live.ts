/** Which cables in the house are carrying something right now.
 *
 *  Its own file so it can be run under bare `node` — see `build.check.ts`. Nothing here is
 *  React or ReactFlow; it is a walk over the wiring, which is the part worth pinning down.
 */

import type { Device, Project, SignalEnds } from "../../../api/types.ts";

/**
 * Which cables are carrying something right now.
 *
 * A television reports the input it is showing, and a receiver reports the one it is on. That is
 * enough to read the live path straight off the wiring without asking core to publish a route:
 * start at the end of a chain — a box nothing leaves — and follow each device's reported input
 * backwards, one cable at a time, until something has nothing to say.
 *
 * Backwards from the end rather than forwards from every device that reports an input, because
 * an input is only carrying if what it feeds is carrying too: a receiver sitting on HDMI 1 while
 * the television is on HDMI 2 is a box on standby, and lighting its cable would say the room is
 * watching something it is not.
 *
 * A screen that says it is off ends the walk before it starts, for the same reason.
 */
export function liveSignals(project: Project, wiring: { signal_links: SignalEnds[] }): Set<string> {
  const reads = (d: Device, key: string) => {
    for (const b of d.bindings) {
      const v = (b.values ?? {})[key];
      if (v !== undefined && v !== null) return v;
    }
    return undefined;
  };
  const byId = new Map(project.devices.map((d) => [d.id, d]));
  const leaves = project.devices.filter((d) =>
    wiring.signal_links.some((l) => l.to_device === d.id)
    && !wiring.signal_links.some((l) => l.from_device === d.id));

  const live = new Set<string>();
  for (const leaf of leaves) {
    if (reads(leaf, "on") === false) continue;
    let at: Device | undefined = leaf;
    const seen = new Set<number>();
    while (at && !seen.has(at.id)) {
      seen.add(at.id);
      const showing = reads(at, "connection");
      if (typeof showing !== "number") break;
      const cable: SignalEnds | undefined = wiring.signal_links.find(
        (l) => l.to_device === at!.id && l.to_connection === showing);
      if (!cable) break;
      live.add(`s:${cable.from_device}:${cable.from_connection}:${cable.to_device}:${cable.to_connection}`);
      at = byId.get(cable.from_device);
    }
  }
  return live;
}
