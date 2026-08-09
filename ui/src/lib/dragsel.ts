/** What a drag out of the device tree carries.
 *
 *  Dragging a row that is part of the selection takes the whole selection with it; dragging a
 *  row outside it acts on that row alone and leaves the selection be. That is the rule the
 *  tree's context menu already follows, and writing it down here is what stops the two from
 *  drifting apart: the drag used to name only the row under the cursor, so a shift-selected
 *  run of five lights highlighted five and moved one.
 *
 *  Kept out of `composer.tsx` so it can be checked without a DOM — see `dragsel.check.ts`.
 */

const PREFIX = "device:";

export function dragPayload(deviceId: number, marked: Iterable<number>): string {
  const set = new Set(marked);
  const ids = set.has(deviceId) ? [...set] : [deviceId];
  return PREFIX + ids.join(",");
}

/** The devices a drop should act on, or `null` when the payload is a driver id dragged out of
 *  the catalogue rather than a row dragged out of the tree. */
export function draggedDevices(payload: string): number[] | null {
  if (!payload.startsWith(PREFIX)) return null;
  const ids = payload
    .slice(PREFIX.length)
    .split(",")
    .filter((s) => s !== "")
    .map(Number)
    .filter((n) => Number.isInteger(n));
  return ids.length ? ids : null;
}
