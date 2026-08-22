import type { Binding } from "../../../api";
import { DPad, Transport } from "../../../components/blocks";

/** A Juno screen: the page somebody is looking at, and nothing else.
 *
 *  The television it is plugged into is a device of its own — see `CecLink`, which hangs under
 *  this one. It was two buttons here, which made `tv_power` read as a way to turn the screen off.
 *  It is not; it is the set, down a different wire, answered by a different process on the Pi.
 */
export function Navigator({ binding, busy, send }: {
  binding: Binding; busy: string | null;
  send: (command: string, args?: Record<string, unknown>) => void;
}) {
  const names = binding.commands.map((c) => c.name);
  const keys = binding.commands.find((c) => c.name === "dpad")
    ?.params.find((p) => p.name === "key")?.values ?? [];
  return (
    <>
      <DPad keys={keys} busy={busy === "dpad"} send={(key) => send("dpad", { key })}
            title="Navigate this screen" />
      <Transport commands={names} busy={busy} send={(c) => send(c)}
                 title="Playing on this screen" />

    </>
  );
}
