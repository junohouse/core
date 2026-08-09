import { useState } from "react";
import { api, type Binding } from "../../../api";
import { MediaPlayer } from "./MediaPlayer";
import { Thermostat } from "./Thermostat";
import { CommandControl, label, primary } from "./widgets";

/** Controls are generated from the proxy contract, never written per device class.
 *
 *  A contract already says everything a control needs to know: `set_level` takes a `level`
 *  between 0 and 100, `set_mute` takes a bool, `launch_app` takes one of the channels this
 *  box reported. Hand-writing a panel for each of the sixteen classes would be sixteen places
 *  to forget a parameter, and a seventeenth proxy would arrive with no way to drive it. So the
 *  widget follows from the parameter's shape, and a new proxy is controllable the day it is
 *  written.
 *
 *  ponytail: widget choice is by param shape alone, so a `u8` named `level` and one named
 *  `transition` both draw a slider. Add a `ui` hint to the contract if that stops being good
 *  enough.
 */
export function Controls({ binding, refresh }: { binding: Binding; refresh: () => void }) {
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);

  async function send(command: string, args: Record<string, unknown> = {}) {
    setErr(null);
    setBusy(command);
    try {
      const r = await api.call("device_command", {
        device: binding.name,
        command,
        args,
      });
      // Core reports a driver that only warned as a failure — surface it rather than
      // flashing success at someone whose light did not move.
      if (r.error) setErr(String(r.error));
      else refresh();
    } catch (e) {
      setErr(String(e));
    } finally {
      setBusy(null);
    }
  }

  if (binding.commands.length === 0) {
    return <p className="hint">This one only reports; it takes no commands.</p>;
  }

  // A few classes earn a purpose-built surface: a d-pad is a cross, not a dropdown, and a
  // channel is something you recognise by its logo. Those commands are claimed here and drawn
  // properly; everything else still goes through the generic path, which is what keeps a
  // newly written proxy controllable without anyone touching this file.
  const special = binding.kind === "media_player"
    ? <MediaPlayer binding={binding} busy={busy} send={send} />
    : binding.kind === "thermostat"
      ? <Thermostat binding={binding} busy={busy} send={send} />
      : null;
  const claimed = special ? CLAIMED[binding.kind] ?? [] : [];

  const rest = binding.commands.filter((c) => !claimed.includes(c.name));
  const bare = rest.filter((c) => c.params.length === 0);
  const withArgs = rest.filter((c) => c.params.length > 0);

  return (
    <div className="ctl">
      {err && <p className="err">{err}</p>}

      {bare.length > 0 && (
        <div className="ctl-row wrap">
          {bare.map((c) => (
            <button key={c.name} className={"act" + (primary(c.name) ? " primary" : "")}
                    disabled={busy === c.name} onClick={() => send(c.name)}>
              {label(c.name)}
            </button>
          ))}
        </div>
      )}

      {special}

      {withArgs.map((c) => (
        <CommandControl key={c.name} command={c} binding={binding}
                        busy={busy === c.name} onSend={(a) => send(c.name, a)} />
      ))}
    </div>
  );
}

/** Commands a bespoke surface draws itself, so the generic renderer leaves them alone. */
const CLAIMED: Record<string, string[]> = {
  media_player: ["dpad", "launch_app"],
  thermostat: ["set_mode", "set_heat_setpoint", "set_cool_setpoint"],
};
