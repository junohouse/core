import { useState } from "react";
import { api, type Device } from "../../../api";
import { coerce } from "../../../lib/project";

/** Set a simulated device's state by hand.
 *
 *  A sensor declares no commands — that is what a sensor *is* — so the Controls tab has nothing
 *  to offer one and there would otherwise be no way to make a mocked house do anything. The
 *  value goes through the driver rather than into the state table, so a hand-tripped motion
 *  sensor is validated, journalled and fires rules exactly as the real one would at 3am.
 *
 *  Built from the contract's own state keys, like every other control surface here, so a
 *  proxy written tomorrow is simulable the day it lands. */
export function Simulate({ device, refresh, temporary = false }: {
  device: Device; refresh: () => void; temporary?: boolean;
}) {
  const [err, setErr] = useState<string | null>(null);

  async function set(binding: number, key: string, value: unknown) {
    const r = await api.setDummyState(binding, key, value);
    if (r.error) setErr(String(r.error));
    else { setErr(null); refresh(); }
  }

  return (
    <>
      <div className="section">Simulate</div>
      <p className="hint">
        {temporary
          ? "Testing Mode is handling this device locally. Set what it would report and the house reacts without contacting its bridge."
          : "There is no hardware behind this one. Set what it would be reporting and the house reacts as it would to the real thing."}
      </p>
      {err && <p className="err" style={{ padding: "0 14px 8px" }}>{err}</p>}

      {device.bindings.map((b) => {
        // A list of strings is not something anyone types into a box, and nothing triggers on
        // one — the installed-app list of a mocked television is not worth a widget.
        const keys = b.states.filter((s) => s.type !== "string_list" && s.type !== "bytes");
        if (keys.length === 0) return null;
        return (
          <table className="pg" key={b.id}>
            {device.bindings.length > 1 &&
              <thead><tr><th>{b.name}</th><th>{b.kind}</th></tr></thead>}
            <tbody>
              {keys.map((s) => (
                <tr key={s.key}>
                  <td className="k">{s.title}</td>
                  <td className="v">
                    {s.type === "bool" ? (
                      <div className="ctl-row">
                        {[true, false].map((v) => (
                          <button key={String(v)}
                                  className={"act" + (b.values[s.key] === v ? " primary" : "")}
                                  onClick={() => set(b.id, s.key, v)}>
                            {DETECTION[s.key]?.[v ? 0 : 1] ?? (v ? "Yes" : "No")}
                          </button>
                        ))}
                      </div>
                    ) : (
                      <input defaultValue={String(b.values[s.key] ?? "")}
                             key={String(b.values[s.key])}
                             onBlur={(e) => e.target.value !== String(b.values[s.key] ?? "")
                               && set(b.id, s.key, coerce(e.target.value))}
                             onKeyDown={(e) =>
                               e.key === "Enter" && (e.target as HTMLInputElement).blur()} />
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        );
      })}
    </>
  );
}

/** Yes/No is the wrong pair for most of what a sensor says. `[true, false]`. */
const DETECTION: Record<string, [string, string]> = {
  detected: ["Detected", "Clear"],
  closed: ["Closed", "Open"],
  locked: ["Locked", "Unlocked"],
  on: ["On", "Off"],
  online: ["Reachable", "Away"],
  mute: ["Muted", "Unmuted"],
};
