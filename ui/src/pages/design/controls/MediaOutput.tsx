import type { Binding } from "../../../api";
import { Transport } from "../../../components/blocks";

/**
 * A place sound comes out: the transport, and nothing a person would never type.
 *
 * An output's contract is mostly machinery. `play` takes a URL, an RFC 3339 instant to start at
 * and three optional metadata fields — it is what the controller hands an endpoint so several
 * rooms start together, not something anybody fills in by hand — and `set_services` is a wiring
 * instruction naming a coordinator and an opaque JSON blob it owns. The generic path drew both
 * as forms, so the pane for the speaker in the ceiling opened onto a text box asking for a URL
 * and another asking for a service configuration.
 *
 * Neither is hidden because it is dangerous. They are hidden because a control surface is a list
 * of things a person can decide, and those two are not: whatever an installer typed into them
 * would be a guess at what core is going to send anyway.
 *
 * What is left is the row that was always the point — stop what is playing here, hold it, carry
 * on — and the volume, which the generic path already draws as a slider.
 */
export function MediaOutput({ binding, busy, send }: {
  binding: Binding; busy: string | null;
  send: (command: string, args?: Record<string, unknown>) => void;
}) {
  // `play` is claimed but never offered: it cannot be pressed without a URL, and a button that
  // sends an empty one is a button whose only outcome is an error in a toast.
  const names = binding.commands.map((c) => c.name).filter((c) => c !== "play");
  return <Transport commands={names} busy={busy} send={(c) => send(c)}
                    title="Playing here" />;
}
