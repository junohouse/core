import type { Binding } from "../../../api";
import { Tip } from "../../../components/Dialogs";
import { label } from "../../../components/widgets";

/** Where each d-pad key sits on a three-by-three cross.
 *
 *  Only the keys the device's own contract declares are drawn — a player without `info` gets
 *  no `info` button rather than a dead one. */
const DPAD: (string | null)[] = [
  null, "up", null,
  "left", "select", "right",
  null, "down", null,
];

export function MediaPlayer({ binding, busy, send }: {
  binding: Binding; busy: string | null;
  send: (command: string, args?: Record<string, unknown>) => void;
}) {
  const dpad = binding.commands.find((c) => c.name === "dpad");
  const keys = dpad?.params.find((p) => p.name === "key")?.values ?? [];
  const launch = binding.commands.find((c) => c.name === "launch_app");
  const apps = (binding.values.apps as string[] | undefined) ?? [];
  const icons = (binding.values.app_icons as string[] | undefined) ?? [];
  const playing = binding.values.app as string | undefined;

  return (
    <>
      {keys.length > 0 && (
        <div className="ctl-cmd">
          <label>Navigation</label>
          <div className="dpad">
            {DPAD.map((k, i) =>
              k && keys.includes(k) ? (
                <Tip key={i} text={k}>
                  <button className={"dpad-key" + (k === "select" ? " mid" : "")}
                          disabled={busy === "dpad"}
                          onClick={() => send("dpad", { key: k })}>
                    {k === "select" ? "OK" : ARROW[k] ?? k}
                  </button>
                </Tip>
              ) : (
                <span key={i} />
              ),
            )}
          </div>
          {/* The keys that are not part of the cross — back, home, info — sit under it. */}
          <div className="ctl-row wrap">
            {keys.filter((k) => !DPAD.includes(k)).map((k) => (
              <button key={k} className="act" disabled={busy === "dpad"}
                      onClick={() => send("dpad", { key: k })}>
                {label(k)}
              </button>
            ))}
          </div>
        </div>
      )}

      {launch && apps.length > 0 && (
        <div className="ctl-cmd">
          <label>Channels</label>
          <div className="tiles">
            {apps.map((app, i) => (
              <Tip key={app} text={app}>
              <button className={"tile" + (app === playing ? " on" : "")}
                      disabled={busy === "launch_app"}
                      onClick={() => send("launch_app", { app })}>
                {/* The artwork comes off the box itself, proxied by core because the device
                    is on the LAN and the browser may not be. A channel with none — an HDMI
                    input — falls back to its name, and so does one whose fetch fails. */}
                {icons[i] ? (
                  <img src={`/artwork?binding=${binding.id}&i=${i}`} alt=""
                       loading="lazy"
                       onError={(e) => { e.currentTarget.style.display = "none"; }} />
                ) : null}
                <span>{app}</span>
              </button>
              </Tip>
            ))}
          </div>
        </div>
      )}
    </>
  );
}

const ARROW: Record<string, string> = {
  up: "▲", down: "▼", left: "◀", right: "▶",
};
