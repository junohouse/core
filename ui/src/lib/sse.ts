/** Read the only payload Core's house event stream emits.
 *
 * EventSource handles SSE framing and reconnects; this validates the JSON inside each `data:`
 * field so a proxy error page, malformed frame, or future event type cannot trigger a stale
 * project read and masquerade as a sensor update.
 */
export function revisionOfSse(data: string): number | null {
  try {
    const revision = (JSON.parse(data) as { revision?: unknown }).revision;
    return typeof revision === "number" && Number.isSafeInteger(revision) && revision >= 0
      ? revision
      : null;
  } catch {
    return null;
  }
}
