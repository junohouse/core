import type { Binding } from "../../../api";

/** A thermostat, drawn the way one looks.
 *
 *  Everything on the wire is Celsius — that is the proxy contract, and a unit conversion
 *  belongs at one edge, not scattered through a UI. But the thermostat on the wall shows what
 *  it shows, and a panel disagreeing with the wall is a panel nobody trusts, so `display_unit`
 *  decides what is *read*. Edits convert straight back before they are sent.
 */
export function Thermostat({ binding, busy, send }: {
  binding: Binding; busy: string | null;
  send: (command: string, args?: Record<string, unknown>) => void;
}) {
  const v = binding.values ?? {};
  const num = (k: string) => (typeof v[k] === "number" ? (v[k] as number) : null);
  const fahrenheit = v.display_unit === "°F";

  const toDisplay = (c: number) => (fahrenheit ? c * 9 / 5 + 32 : c);
  const toCelsius = (d: number) => (fahrenheit ? (d - 32) * 5 / 9 : d);
  // A degree Fahrenheit is the smaller step, and stepping in whole displayed degrees is what
  // the hardware's own buttons do. Half a degree Celsius is the equivalent nudge.
  const step = fahrenheit ? 1 : 0.5;
  // A reading and a setpoint round differently, and conflating them showed 21.7° as "21.5°".
  // A setpoint snaps to the step because that is the only place it can sit; a measurement is
  // just what the room is, and rounding it away loses real precision.
  const showTemp = (c: number) =>
    `${fahrenheit ? Math.round(toDisplay(c)) : Math.round(c * 10) / 10}°`;
  const showSet = (c: number) => {
    const d = toDisplay(c);
    return `${fahrenheit ? Math.round(d) : Math.round(d * 2) / 2}°`;
  };

  const mode = typeof v.mode === "string" ? v.mode : "off";
  const temperature = num("temperature_c");
  const humidity = num("humidity");
  const hvac = typeof v.hvac_state === "string" ? v.hvac_state : null;

  const modes = binding.commands
    .find((c) => c.name === "set_mode")
    ?.params.find((p) => p.name === "mode")?.values ?? [];

  // In auto the thermostat holds a band, so both edges are real and both are editable. In heat
  // or cool it holds one number — showing a second setpoint nobody set is the thing this
  // replaced.
  const band: { key: string; label: string; command: string; celsius: number }[] =
    mode === "auto"
      ? [
          { key: "heat", label: "Heat to", command: "set_heat_setpoint", celsius: num("heat_setpoint_c") ?? 20 },
          { key: "cool", label: "Cool to", command: "set_cool_setpoint", celsius: num("cool_setpoint_c") ?? 24 },
        ]
      : mode === "off"
        ? []
        : [{
            key: "set",
            label: "Set to",
            command: mode === "cool" ? "set_cool_setpoint" : "set_heat_setpoint",
            celsius: num("setpoint_c") ?? num(mode === "cool" ? "cool_setpoint_c" : "heat_setpoint_c") ?? 21,
          }];

  const nudge = (b: { command: string; celsius: number }, by: number) =>
    send(b.command, { celsius: Math.round(toCelsius(toDisplay(b.celsius) + by) * 10) / 10 });

  return (
    <div className="tstat">
      <div className="tstat-now">
        <div className="tstat-temp">
          {temperature === null ? "—" : showTemp(temperature)}
          <span className="tstat-unit">{fahrenheit ? "F" : "C"}</span>
        </div>
        <div className="tstat-sub">
          {hvac && <span className={"tstat-hvac " + hvac}>{hvac}</span>}
          {humidity !== null && <span>{Math.round(humidity)}% humidity</span>}
        </div>
      </div>

      {modes.length > 0 && (
        <div className="tstat-modes">
          {modes.map((m) => (
            <button key={m} className={mode === m ? "on" : ""}
                    disabled={busy === "set_mode"}
                    onClick={() => send("set_mode", { mode: m })}>
              {m}
            </button>
          ))}
        </div>
      )}

      {band.map((b) => (
        <div key={b.key} className="tstat-set">
          <span className="tstat-set-label">{b.label}</span>
          <button aria-label={`${b.label} lower`} disabled={busy === b.command}
                  onClick={() => nudge(b, -step)}>−</button>
          <span className="tstat-set-value">{showSet(b.celsius)}</span>
          <button aria-label={`${b.label} higher`} disabled={busy === b.command}
                  onClick={() => nudge(b, step)}>+</button>
        </div>
      ))}

      {mode === "off" && <p className="hint">Off — nothing is being held.</p>}
    </div>
  );
}
