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

  // Bare commands read as a row of buttons — on, off, toggle, play, pause. Anything with
  // parameters gets a row of its own, because it needs somewhere to put them.
  const bare = binding.commands.filter((c) => c.params.length === 0);
  const withArgs = binding.commands.filter((c) => c.params.length > 0);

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

      {withArgs.map((c) => (
        <CommandControl key={c.name} command={c} binding={binding}
                        busy={busy === c.name} onSend={(a) => send(c.name, a)} />
      ))}
    </div>
  );
}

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

  if (NUMERIC.includes(param.type) && param.min !== null && param.max !== null
      && param.max - param.min <= 1000) {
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
