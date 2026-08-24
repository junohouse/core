/** The three things every pane in here was writing out for itself. */

import { useEffect, useRef, useState, type KeyboardEvent } from "react";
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

/** Fired by every `useHouseEvents` subscriber as its stream drops and comes back. `detail` is
 *  true when that stream is down. Not a module-level variable: the panes are code-split, so two
 *  of them can be holding two copies of this module, and a window event is one bus either way. */
export const HOUSE_STREAM_EVENT = "juno:house-stream";

/** Whether the controller's event stream has stopped answering.
 *
 *  This app polls nothing after its first load — see `useHouseEvents` below — so when the
 *  stream dies every panel silently freezes on whatever it last read and the page goes on
 *  looking perfectly correct. Somebody presses a light and nothing moves. That failure had no
 *  surface at all: the footer says "reconnecting…" only when a *fetch* failed, and with the
 *  stream down nothing ever fetches again, so it never said it.
 *
 *  Graced, because `EventSource` fires `error` on every ordinary reconnect — a controller
 *  restarting for a driver install is back inside a second, and a card that flashes up for each
 *  of those is a card people learn to look past.
 */
export function useControllerDown(grace = 3_000): boolean {
  const [down, setDown] = useState(false);
  useEffect(() => {
    let waiting = 0;
    const heard = (event: Event) => {
      if (!(event as CustomEvent<boolean>).detail) {
        if (waiting) window.clearTimeout(waiting);
        waiting = 0;
        setDown(false);
        return;
      }
      // Already counting down. A second stream reporting the same outage must not restart it.
      if (waiting) return;
      waiting = window.setTimeout(() => { waiting = 0; setDown(true); }, grace);
    };
    window.addEventListener(HOUSE_STREAM_EVENT, heard);
    return () => {
      window.removeEventListener(HOUSE_STREAM_EVENT, heard);
      if (waiting) window.clearTimeout(waiting);
    };
  }, [grace]);
  return down;
}

const report = (down: boolean) =>
  window.dispatchEvent(new CustomEvent(HOUSE_STREAM_EVENT, { detail: down }));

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
    let events: EventSource | null = null;
    let reopen = 0;
    let stopped = false;

    const open = () => {
      if (stopped) return;
      const stream = new EventSource("/events");
      events = stream;
      stream.onopen = () => report(false);
      // `EventSource` retries a connection it *lost* and gives up for good on one the server
      // answered wrongly — a proxy 502 while the controller is restarting, an error page
      // instead of `text/event-stream`. `CLOSED` is that second case, and nothing reopens it:
      // the page then sits there looking correct and frozen for the rest of the afternoon,
      // which is the failure this whole path exists to stop. So reopen it ourselves.
      stream.onerror = () => {
        report(stream.readyState !== EventSource.OPEN);
        if (stream.readyState !== EventSource.CLOSED || reopen) return;
        // Two seconds, matching `Unreachable`'s retry. Long enough not to hammer a controller
        // that is mid-restart, short enough that coming back is not something you wait for.
        reopen = window.setTimeout(() => { reopen = 0; open(); }, 2_000);
      };
      // One Hue scene or mesh inventory can commit dozens of raw ingress records in the same
      // instant. The controller's revision stream correctly wakes for every one, but issuing a
      // full project/log fetch per byte burst makes the browser look delayed. Coalesce only the
      // redraw, never the Core records: the next read still includes every committed entry.
      stream.onmessage = (event) => {
        report(false);
        const revision = revisionOfSse(event.data);
        if (revision === null || revision === lastRevision.current) return;
        lastRevision.current = revision;
        if (scheduled.current !== null) return;
        scheduled.current = window.setTimeout(() => {
          scheduled.current = null;
          read();
        }, 50);
      };
    };
    open();

    // Closing here is important: a hidden configurator pane must not leave an extra live
    // stream behind after it unmounts — nor a timer that opens a new one.
    return () => {
      stopped = true;
      events?.close();
      if (reopen) window.clearTimeout(reopen);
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
