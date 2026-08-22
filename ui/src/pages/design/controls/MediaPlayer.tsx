import type { Binding } from "../../../api";
import { Channels, DPad, Transport } from "../../../components/blocks";

/** A box you watch things on: its d-pad, its transport row, and what it can play.
 *
 *  Three lines, because all three shapes are shared — see `components/blocks`. What is left
 *  here is the only part that is about a media player specifically: where its artwork comes
 *  from, which is off the box itself, proxied by core because the device is on the LAN and the
 *  browser may not be.
 */
export function MediaPlayer({ binding, busy, send }: {
  binding: Binding; busy: string | null;
  send: (command: string, args?: Record<string, unknown>) => void;
}) {
  const names = binding.commands.map((c) => c.name);
  const keys = binding.commands.find((c) => c.name === "dpad")
    ?.params.find((p) => p.name === "key")?.values ?? [];
  const apps = (binding.values.apps as string[] | undefined) ?? [];
  const icons = (binding.values.app_icons as string[] | undefined) ?? [];

  return (
    <>
      <DPad keys={keys} busy={busy === "dpad"} send={(key) => send("dpad", { key })} />
      <Transport commands={names} busy={busy} send={(c) => send(c)} />
      {names.includes("launch_app") && (
        <Channels
          apps={apps}
          playing={binding.values.app as string | undefined}
          busy={busy === "launch_app"}
          artwork={(_, i) => (icons[i] ? `/artwork?binding=${binding.id}&i=${i}` : null)}
          send={(app) => send("launch_app", { app })}
        />
      )}
    </>
  );
}
