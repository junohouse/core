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
 *  the catalog rather than a row dragged out of the tree. */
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

/** Marks put on the drag itself, so a row can tell during `dragover` what is coming.
 *
 *  The browser hides `getData` until the drop — deliberately, so a page cannot read what is
 *  merely passing over it — but it does expose `types`. That is enough to tell a row being
 *  reordered from a driver dragged in out of the catalog, which is the difference between
 *  drawing an insertion line and lighting up a whole room as the target. Without it every row
 *  would have to guess, and guessing wrong means the gesture does something other than what it
 *  looked like it was going to do.
 */
export const DEVICE_DRAG = "application/x-juno-device";
export const ROOM_DRAG = "application/x-juno-room";

const ROOM_PREFIX = "room:";

export const roomPayload = (roomId: number): string => ROOM_PREFIX + roomId;

/** The room a drop should move, or `null` when the payload is anything else.
 *
 *  Malformed rather than zero when the id is missing: `Number("")` is 0, which is a room id,
 *  and a dropped `room:` with nothing after it would reorder whichever room happened to be
 *  issued that number. */
export function draggedRoom(payload: string): number | null {
  if (!payload.startsWith(ROOM_PREFIX)) return null;
  const text = payload.slice(ROOM_PREFIX.length);
  const id = Number(text);
  return text !== "" && Number.isInteger(id) ? id : null;
}
