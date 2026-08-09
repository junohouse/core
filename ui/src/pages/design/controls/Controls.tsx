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

  // A binding that only reports still has something to show, and showing nothing is how a
  // freshly paired sensor looks identical to a broken one. Its readings are the whole surface.
  if (binding.commands.length === 0) {
    return <Readings binding={binding} />;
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

/** What a device that only reports has to say.
 *
 *  The keys come from the contract, so every reporting class gets this and no class needs a
 *  panel written for it. A key the device has not sent yet reads "not reported yet" rather
 *  than being hidden: for a battery sensor that is the normal state for hours after pairing,
 *  and an empty pane makes a working device look like a failed one — which is exactly the
 *  question somebody standing next to it is trying to answer.
 */
function Readings({ binding }: { binding: Binding }) {
  if (!binding.states.length) {
    return <p className="hint">This one only reports, and its contract declares no readings.</p>;
  }
  return (
    <div className="ctl">
      <table className="pg">
        <tbody>
          {binding.states.map((s) => {
            const v = binding.values[s.key];
            const missing = v === undefined || v === null;
            return (
              <tr key={s.key}>
                <td className="k">{s.title}</td>
                <td className={missing ? "sub" : undefined}>
                  {missing ? "not reported yet" : show(v)}
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>
    </div>
  );
}

function show(v: unknown) {
  if (typeof v === "boolean") return v ? "yes" : "no";
  return String(v);
}

/** Commands a bespoke surface draws itself, so the generic renderer leaves them alone. */
const CLAIMED: Record<string, string[]> = {
  media_player: ["dpad", "launch_app"],
  thermostat: ["set_mode", "set_heat_setpoint", "set_cool_setpoint"],
};
