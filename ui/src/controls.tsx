import { useEffect, useState } from "react";
import { api, type Binding, type Command, type Param } from "./api";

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

  // A keypad's command list is empty by contract, and used to end here — one grey sentence for
  // the one class whose whole purpose is to start things. What it *sends* is the interesting
  // half, so offer that instead of a dead end.
  if (binding.commands.length === 0) {
    return (
      <div className="ctl">
        <p className="hint">This one only reports; it takes no commands.</p>
        <Report binding={binding} />
      </div>
    );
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

      <Report binding={binding} />
    </div>
  );
}

/** Fire one of the things this device reports, as though it had reported it.
 *
 *  Commissioning. A rule that starts with a press cannot be tried without pressing, which means
 *  walking to the keypad — and for the four-button dimmer at the top of the stairs, walking to it
 *  four times. The engine runs for real: the rule fires, the lights move, the journal records it.
 *
 *  Recorded as a person at a screen rather than as the device, so a fortnight of testing never
 *  teaches the habit miner a routine nobody has.
 *
 *  It cannot reach the far side of a hub. A Hue bridge runs its own behaviours off the radio and
 *  offers no way in — its `button` resource refuses a written `last_event`, ignores a written
 *  `button_report`, and answers "the instance doesn't support triggers" to a behaviour. A rule
 *  living on the bridge has to be tried by hand, or imported and tried here.
 */
function Report({ binding }: { binding: Binding }) {
  const [err, setErr] = useState<string | null>(null);
  const [sent, setSent] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  if (binding.events.length === 0) return null;

  async function fire(name: string, params: Record<string, unknown>, what: string) {
    setErr(null);
    setBusy(true);
    try {
      const r = await api.reportEvent(binding.id, name, params);
      if (r.error) setErr(String(r.error));
      else {
        // What it set off, not just that it went. "Nothing" is the answer somebody testing a
        // rule most needs, and the one a success tick hides.
        const n = r.fired ?? 0;
        setSent(`${what} — ${n === 0 ? "no rule ran" : `${n} rule${n === 1 ? "" : "s"} ran`}`);
        setTimeout(() => setSent(null), 4000);
      }
    } catch (e) { setErr(String(e)); } finally { setBusy(false); }
  }

  // How many keys, and what is printed on them. Both come off the resolved contract, so a
  // one-button smart button draws one and a Tap Dial draws four with their real names.
  const count = Math.max(1, Number(binding.caps?.key_count ?? 1));
  const labels = String(binding.caps?.key_labels ?? "")
    .split(",").map((s) => s.trim()).filter(Boolean);
  const keyed = binding.events.filter((e) => e.params.some((p) => p.name === "key"));
  const rest = binding.events.filter((e) => !e.params.some((p) => p.name === "key"));

  return (
    <div className="ctl-block" style={{ marginTop: 14 }}>
      <div className="section" style={{ marginTop: 0 }}>Report an event</div>
      <p className="hint" style={{ marginTop: 0 }}>
        Fires it as though the device had, so rules here run for real. A rule that lives on a
        hub is not reached — only this controller's own.
      </p>
      {err && <p className="err">{err}</p>}
      {sent && <p className="hint" style={{ color: "var(--on)" }}>{sent}</p>}

      {/* One row per key, because that is the object: four rows of the same three verbs beats
          twelve buttons in a heap, and the labels are what is actually printed on the wall. */}
      {keyed.length > 0 && Array.from({ length: count }, (_, i) => i + 1).map((key) => (
        <div className="ctl-row wrap" key={key} style={{ marginBottom: 6 }}>
          <span style={{ minWidth: 90, color: "var(--dim)", fontSize: 12 }}>
            {labels[key - 1] ?? `Key ${key}`}
          </span>
          {keyed.map((e) => (
            <button key={e.name} className="act" disabled={busy}
                    onClick={() => fire(e.name, { key }, `${labels[key - 1] ?? `Key ${key}`} ${label(e.name).toLowerCase()}`)}>
              {e.title || label(e.name)}
            </button>
          ))}
        </div>
      ))}

      {/* Everything else it can say — a battery reading, going offline, a dial turning. */}
      {rest.map((e) => (
        <ReportOther key={e.name} event={e} binding={binding} busy={busy}
                     onFire={(params) => fire(e.name, params, e.title || label(e.name))} />
      ))}
    </div>
  );
}

/** An event that is not about a key: collect whatever it does take, then send. */
function ReportOther(
  { event, binding, busy, onFire }: {
    event: Binding["events"][number];
    binding: Binding;
    busy: boolean;
    onFire: (params: Record<string, unknown>) => void;
  },
) {
  const [args, setArgs] = useState<Record<string, unknown>>({});
  const needed = event.params.filter((p) => !p.optional);

  return (
    <div className="ctl-row wrap" style={{ marginBottom: 6 }}>
      <span style={{ minWidth: 90, color: "var(--dim)", fontSize: 12 }}>
        {event.title || label(event.name)}
      </span>
      {needed.map((p) => (
        <Widget key={p.name} param={p} binding={binding} busy={busy}
                value={args[p.name]}
                onCommit={(v) => setArgs({ ...args, [p.name]: v })} />
      ))}
      <button className="act" disabled={busy || needed.some((p) => args[p.name] === undefined)}
              onClick={() => onFire(args)}>
        Report
      </button>
    </div>
  );
}

/** Commands a bespoke surface draws itself, so the generic renderer leaves them alone. */
const CLAIMED: Record<string, string[]> = {
  media_player: ["dpad", "launch_app"],
  thermostat: ["set_mode", "set_heat_setpoint", "set_cool_setpoint"],
};

/** A thermostat, drawn the way one looks.
 *
 *  Everything on the wire is Celsius — that is the proxy contract, and a unit conversion
 *  belongs at one edge, not scattered through a UI. But the thermostat on the wall shows what
 *  it shows, and a panel disagreeing with the wall is a panel nobody trusts, so `display_unit`
 *  decides what is *read*. Edits convert straight back before they are sent.
 */
function Thermostat({ binding, busy, send }: {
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

/** Where each d-pad key sits on a three-by-three cross.
 *
 *  Only the keys the device's own contract declares are drawn — a player without `info` gets
 *  no `info` button rather than a dead one. */
const DPAD: (string | null)[] = [
  null, "up", null,
  "left", "select", "right",
  null, "down", null,
];

function MediaPlayer({ binding, busy, send }: {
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
                <button key={i} className={"dpad-key" + (k === "select" ? " mid" : "")}
                        disabled={busy === "dpad"} title={k}
                        onClick={() => send("dpad", { key: k })}>
                  {k === "select" ? "OK" : ARROW[k] ?? k}
                </button>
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
              <button key={app} className={"tile" + (app === playing ? " on" : "")}
                      disabled={busy === "launch_app"} title={app}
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

/** The commands worth reaching for first. Everything else is a plain button. */
function primary(name: string) {
  return name === "on" || name === "off" || name === "toggle";
}

function label(name: string) {
  return name.replace(/_/g, " ").replace(/^./, (c) => c.toUpperCase());
}

const NUMERIC = ["u8", "u32", "i32", "f32"];

/** One command that takes parameters.
 *
 *  The single-parameter cases are the ones people actually use, so they act immediately: move
 *  the slider and the light moves, pick a channel and it launches. Multi-parameter commands
 *  collect their arguments and wait for Send, since firing on every keystroke of a hue value
 *  would flood the device.
 */
function CommandControl({ command, binding, busy, onSend }: {
  command: Command; binding: Binding; busy: boolean;
  onSend: (args: Record<string, unknown>) => void;
}) {
  const required = command.params.filter((p) => !p.optional);
  const [args, setArgs] = useState<Record<string, unknown>>({});
  const set = (name: string, v: unknown) => setArgs((a) => ({ ...a, [name]: v }));

  // One required parameter and nothing else to decide: act on the spot.
  const immediate = required.length === 1 && command.params.length === 1;
  const only = required[0];

  if (immediate && only) {
    return (
      <div className="ctl-cmd">
        <label>{label(command.name)}</label>
        <Widget param={only} binding={binding} busy={busy}
                onCommit={(v) => onSend({ [only.name]: v })} />
      </div>
    );
  }

  return (
    <div className="ctl-cmd">
      <label title={command.signature}>{label(command.name)}</label>
      <div className="ctl-row wrap">
        {command.params.map((p) => (
          <div key={p.name} className="ctl-arg">
            <span className="ctl-argname">{p.name}{p.optional && <i> optional</i>}</span>
            <Widget param={p} binding={binding} busy={busy} value={args[p.name]}
                    onCommit={(v) => set(p.name, v)} />
          </div>
        ))}
        <button className="act primary" disabled={busy || required.some((p) => args[p.name] === undefined)}
                onClick={() => onSend(args)}>
          Send
        </button>
      </div>
    </div>
  );
}

/** The widget for one parameter, chosen from its resolved shape. */
function Widget({ param, binding, busy, value, onCommit }: {
  param: Param; binding: Binding; busy: boolean;
  value?: unknown; onCommit: (v: unknown) => void;
}) {
  // A parameter usually reports itself back under its own name — `set_level(level)` against
  // `level`. Where it does, the widget starts where the device is.
  const live = binding.values[param.name];

  if (param.type === "bool") {
    return (
      <div className="ctl-row">
        <button className="act" disabled={busy} onClick={() => onCommit(true)}>Yes</button>
        <button className="act" disabled={busy} onClick={() => onCommit(false)}>No</button>
      </div>
    );
  }

  if (param.values.length > 0) {
    // A handful reads better as buttons than as a dropdown nobody opens; a Roku with forty
    // channels does not.
    if (param.values.length <= 4) {
      return (
        <div className="ctl-row wrap">
          {param.values.map((v) => (
            <button key={v} className="act" disabled={busy} onClick={() => onCommit(v)}>{v}</button>
          ))}
        </div>
      );
    }
    return (
      <select disabled={busy} defaultValue=""
              onChange={(e) => e.target.value && onCommit(e.target.value)}>
        <option value="" disabled>choose…</option>
        {param.values.map((v) => <option key={v} value={v}>{v}</option>)}
      </select>
    );
  }

  // Stated bounds mean a slider. A parameter with none — `ramp_ms`, which is a u32 spanning
  // the whole type — gets a box to type in, because a slider across four billion values is
  // not a control.
  if (NUMERIC.includes(param.type) && param.min !== null && param.max !== null) {
    return <Slider param={param} busy={busy}
                   live={typeof live === "number" ? live : undefined}
                   value={typeof value === "number" ? value : undefined}
                   onCommit={onCommit} />;
  }

  return (
    <input style={{ width: 130 }} disabled={busy}
           placeholder={param.doc || param.type}
           defaultValue={live !== undefined ? String(live) : ""}
           onBlur={(e) => e.target.value !== "" && onCommit(coerce(e.target.value, param))}
           onKeyDown={(e) => e.key === "Enter" && (e.target as HTMLInputElement).blur()} />
  );
}

/** A range with its value beside it.
 *
 *  Committed on release rather than on every pixel of the drag: a dimmer told to go to each of
 *  sixty intermediate levels is sixty round trips, and the bridges rate-limit long before the
 *  slider stops moving.
 */
function Slider({ param, busy, live, value, onCommit }: {
  param: Param; busy: boolean; live?: number; value?: number;
  onCommit: (v: number) => void;
}) {
  const min = param.min ?? 0;
  const max = param.max ?? 100;
  const [draft, setDraft] = useState<number | null>(null);
  // What is in the box while it is being typed into. Held apart from `draft` because "" and
  // "4" on the way to "40" are not levels, and turning them into one as each key lands sends
  // the light to 4% before anybody has finished asking for 40%.
  const [typed, setTyped] = useState<string | null>(null);
  const shown = draft ?? value ?? live ?? min;

  // Follow the device while nobody is dragging, so a light changed elsewhere is reflected.
  useEffect(() => { setDraft(null); }, [live]);

  /** Take what was typed, or put the box back the way it was if it was not a number. */
  function commitTyped() {
    const text = typed;
    setTyped(null);
    if (text === null || text.trim() === "") return;
    const n = Number(text);
    if (Number.isNaN(n)) return;
    // 150 in a 0–100 box means "all the way", not an error worth a message.
    const clamped = Math.min(max, Math.max(min, n));
    setDraft(clamped);
    onCommit(clamped);
  }

  return (
    <div className="ctl-row">
      <input type="range" min={min} max={max} step={param.type === "f32" ? 0.1 : 1}
             value={shown} disabled={busy}
             onChange={(e) => { setTyped(null); setDraft(Number(e.target.value)); }}
             onMouseUp={(e) => onCommit(Number((e.target as HTMLInputElement).value))}
             onKeyUp={(e) => onCommit(Number((e.target as HTMLInputElement).value))}
             onTouchEnd={(e) => onCommit(Number((e.target as HTMLInputElement).value))} />
      {/* Typing 40 beats dragging for 40: a slider 170px wide cannot be aimed at a percent,
          and "the same as last time" is the most common thing anyone wants from a dimmer. */}
      <input className="ctl-val ctl-num" type="number" min={min} max={max}
             step={param.type === "f32" ? 0.1 : 1} disabled={busy}
             aria-label={param.name}
             value={typed ?? String(Math.round(shown * 10) / 10)}
             onChange={(e) => setTyped(e.target.value)}
             onBlur={commitTyped}
             onKeyDown={(e) => {
               if (e.key === "Enter") (e.target as HTMLInputElement).blur();
               // Escape abandons the edit rather than committing half a number.
               else if (e.key === "Escape") { setTyped(null); (e.target as HTMLInputElement).blur(); }
             }} />
    </div>
  );
}

function coerce(v: string, param: Param): unknown {
  if (NUMERIC.includes(param.type)) {
    const n = Number(v);
    return Number.isNaN(n) ? v : n;
  }
  return v;
}
