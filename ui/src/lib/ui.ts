/** The three things every pane in here was writing out for itself. */

import { useEffect, type KeyboardEvent } from "react";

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

/** Read now, and keep reading.
 *
 *  Other things change the house — a rule firing, a voice command, a wall switch, another
 *  tab — so every pane that shows live state polls. `read` must be stable (`useCallback`) or
 *  this restarts the timer on every render.
 */
export function usePoll(read: () => void, ms: number) {
  useEffect(() => {
    read();
    const t = setInterval(read, ms);
    return () => clearInterval(t);
  }, [read, ms]);
}

/** Enter and Space should do what a click does. Without this a tree is mouse-only, which in a
 *  tool an installer uses all day is not a small thing. */
export function activate(e: KeyboardEvent, run: () => void) {
  if (e.key === "Enter" || e.key === " ") {
    e.preventDefault();
    run();
  }
}
