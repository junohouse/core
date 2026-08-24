import type { Binding } from "../../../api";
import { Channels, DPad, Transport } from "../../../components/blocks";

/** A box you watch things on: its d-pad, its transport row, and what it can play.
 *
 *  Three lines, because all three shapes are shared — see `components/blocks`. What is left
 *  here is the only part that is about a media player specifically: where its artwork comes
 *  from, which is either the box itself or the app catalog, proxied by core because the device
 *  is on the LAN and the browser may not be.
 */
export function MediaPlayer({ binding, busy, send }: {
  binding: Binding; busy: string | null;
  send: (command: string, args?: Record<string, unknown>) => void;
}) {
  const names = binding.commands.map((c) => c.name);
  const keys = binding.commands.find((c) => c.name === "dpad")
    ?.params.find((p) => p.name === "key")?.values ?? [];

  // From the resolved parameter, not from the `apps` state key underneath it. They are the same
  // list for a box that will say what it has, and only the parameter has an answer for one that
  // will not: a VIZIO takes `/app/launch` all day and keeps its app list in VIZIO's cloud, so
  // reading the state key drew an empty pane beside a television full of apps. Core narrows the
  // parameter to the platform's column in that case — see `Runtime::playable_apps` — and it is
  // the same list the room's rail and the assistant are working from, so all three agree.
  const apps = binding.commands.find((c) => c.name === "launch_app")
    ?.params.find((p) => p.name === "app")?.values ?? [];

  // The box's own artwork where it published some, the catalog's where it did not. That order,
  // rather than the catalog first, because this pane is *this box* — its list, its spelling,
  // its order — and a channel it serves a logo for should be drawn as it draws it. `app_icons`
  // is positional against the same list, which is why it is indexed rather than looked up.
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
          artwork={(app, i) => (icons[i]
            ? `/artwork?binding=${binding.id}&i=${i}`
            : `/artwork?app=${encodeURIComponent(app)}`)}
          send={(app) => send("launch_app", { app })}
        />
      )}
    </>
  );
}
