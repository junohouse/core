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

  if (binding.commands.length === 0) {
    return <p className="hint">This one only reports; it takes no commands.</p>;
  }

  // A few classes earn a purpose-built surface: a d-pad is a cross, not a dropdown, and a
  // channel is something you recognise by its logo. Those commands are claimed here and drawn
  // properly; everything else still goes through the generic path, which is what keeps a
  // newly written proxy controllable without anyone touching this file.
  const special = binding.kind === "media_player"
    ? <MediaPlayer binding={binding} busy={busy} send={send} />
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
};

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
  const shown = draft ?? value ?? live ?? min;

  // Follow the device while nobody is dragging, so a light changed elsewhere is reflected.
  useEffect(() => { setDraft(null); }, [live]);

  return (
    <div className="ctl-row">
      <input type="range" min={min} max={max} step={param.type === "f32" ? 0.1 : 1}
             value={shown} disabled={busy}
             onChange={(e) => setDraft(Number(e.target.value))}
             onMouseUp={(e) => onCommit(Number((e.target as HTMLInputElement).value))}
             onKeyUp={(e) => onCommit(Number((e.target as HTMLInputElement).value))}
             onTouchEnd={(e) => onCommit(Number((e.target as HTMLInputElement).value))} />
      <span className="ctl-val">{Math.round(shown * 10) / 10}</span>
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
