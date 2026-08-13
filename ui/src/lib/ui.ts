/** The three things every pane in here was writing out for itself. */

import { useEffect, useRef, type KeyboardEvent } from "react";
import { revisionOfSse } from "./sse";

/** Class names, skipping the ones that are off. `cx("tw-row", sel && "sel")` rather than
 *  `"tw-row" + (sel ? " sel" : "")` three times in one JSX attribute. */
export const cx = (...parts: (string | false | null | undefined)[]) =>
  parts.filter(Boolean).join(" ");

/** A set with one member added or removed — the shape every expander, filter and multi-select
 *  in this app needs, and each of them had written out for itself. Returns a new set, because
 *  React state must not be mutated in place. */
export function toggleIn<T>(set: Set<T>, value: T): Set<T> {
  const next = new Set(set);
  next.has(value) ? next.delete(value) : next.add(value);
  return next;
}

/** Re-read when the controller commits a change.
 *
 * Zigbee adapters stream attribute reports from their access points into core. `/events` wakes
 * this hook only after core has applied one, so the configurator never probes on a timer and a
 * battery sensor's latest reading is visible as soon as its pushed report is committed. `read`
 * must be stable (`useCallback`) or this reconnects on every render.
 */
export function useHouseEvents(read: () => void) {
  const scheduled = useRef<number | null>(null);
  const lastRevision = useRef<number | null>(null);
  useEffect(() => {
    const events = new EventSource("/events");
    // One Hue scene or mesh inventory can commit dozens of raw ingress records in the same
    // instant. The controller's revision stream correctly wakes for every one, but issuing a
    // full project/log fetch per byte burst makes the browser look delayed. Coalesce only the
    // redraw, never the Core records: the next read still includes every committed entry.
    events.onmessage = (event) => {
      const revision = revisionOfSse(event.data);
      if (revision === null || revision === lastRevision.current) return;
      lastRevision.current = revision;
      if (scheduled.current !== null) return;
      scheduled.current = window.setTimeout(() => {
        scheduled.current = null;
        read();
      }, 50);
    };
    // EventSource reconnects on its own. Closing here is important: a hidden configurator pane
    // must not leave an extra live stream behind after it unmounts.
    return () => {
      events.close();
      if (scheduled.current !== null) window.clearTimeout(scheduled.current);
      scheduled.current = null;
      lastRevision.current = null;
    };
  }, [read]);
}

/** Enter and Space should do what a click does. Without this a tree is mouse-only, which in a
 *  tool an installer uses all day is not a small thing. */
export function activate(e: KeyboardEvent, run: () => void) {
  if (e.key === "Enter" || e.key === " ") {
    e.preventDefault();
    run();
  }
}
