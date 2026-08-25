import { useEffect, useState } from "react";
import type { Binding, Command, Param } from "../api";
import { Tip } from "./Dialogs";
import { Picker } from "./fields";

/** One command, and the widget for one of its parameters.
 *
 *  Chosen from the parameter's resolved shape rather than from the device's class, which is
 *  what keeps a proxy written tomorrow controllable without anybody touching this file.
 *
 *  In `components/` rather than beside `pages/design/controls/`, where it was written, because
 *  the lighting layer on the Floorplan page builds its fixture controls out of the same contract
 *  and a page may not import from another page. Copying it would have meant two answers to "what
 *  widget does a `u8` with a stated range get", and the second one would have been the one that
 *  stopped tracking the contract.
 *
 *  Nothing here talks to the controller. `onCommit`/`onSend` hand the value back and the caller
 *  decides what it means — System Design sends it at the device, the drawing board writes it into
 *  a scene without touching the house. The commit-on-release in `Slider` below is why both work:
 *  a value arrives once, when somebody has finished choosing it.
 */

/** The commands worth reaching for first. Everything else is a plain button. */
export function primary(name: string) {
  return name === "on" || name === "off" || name === "toggle";
}

export function label(name: string) {
  return name.replace(/_/g, " ").replace(/^./, (c) => c.toUpperCase());
}

const NUMERIC = ["u8", "u32", "i32", "f32"];

/** The fades worth offering. Long enough at the top for a slow evening scene, and no attempt
 *  at every number in between — a fade is a choice off a short list, not a measurement. */
const FADES = [
  { ms: 0, label: "Instant" },
  { ms: 500, label: "Half a second" },
  { ms: 1000, label: "1 second" },
  { ms: 2000, label: "2 seconds" },
  { ms: 5000, label: "5 seconds" },
  { ms: 10000, label: "10 seconds" },
  { ms: 30000, label: "30 seconds" },
  { ms: 60000, label: "1 minute" },
];

/** One command that takes parameters.
 *
 *  The single-parameter cases are the ones people actually use, so they act immediately: move
 *  the slider and the light moves, pick a channel and it launches. Multi-parameter commands
 *  collect their arguments and wait for Send, since firing on every keystroke of a hue value
 *  would flood the device.
 */
export function CommandControl({ command, binding, busy, onSend }: {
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
      <Tip text={command.signature}><label>{label(command.name)}</label></Tip>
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
export function Widget({ param, binding, busy, value, liveKey, onCommit }: {
  param: Param; binding: Binding; busy: boolean;
  value?: unknown;
  /** The state key this parameter is reported back under, where it is not the parameter's own
   *  name. `set_volume(level)` lands in `volume`, so without this a volume slider never found
   *  where the device was: it opened at the minimum and, worse, never moved when somebody
   *  turned the sound up from a phone or a wall keypad. */
  liveKey?: string;
  onCommit: (v: unknown) => void;
}) {
  // A parameter usually reports itself back under its own name — `set_level(level)` against
  // `level`. Where it does, the widget starts where the device is.
  const live = binding.values[liveKey ?? param.name];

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
          {param.values.map((v, i) => (
            <button key={v} className="act" disabled={busy}
                    onClick={() => onCommit(NUMERIC.includes(param.type) ? Number(v) : v)}>
              {param.titles?.[i] ?? v}
            </button>
          ))}
        </div>
      );
    }
    // A television's inputs are ids — 1002 is HDMI 2 — so the contract sends the names along
    // with them. Everything else is already words and is its own label.
    const named = (i: number) => param.titles?.[i] ?? param.values[i];
    // And an id has to go back down the wire as the number it is: the contract says u32, and
    // the controller refuses "1002" as the wrong type rather than guessing.
    const numeric = NUMERIC.includes(param.type);
    return (
      <Picker
        disabled={busy}
        value={typeof live === "string" || typeof live === "number" ? String(live) : undefined}
        options={param.values.map((v, i) => ({ id: v, label: named(i) }))}
        onChange={(v) => onCommit(numeric ? Number(v) : v)}
      />
    );
  }

  // A structure the contract deliberately does not describe — a page of browse results. There
  // is no widget for "whatever a music service returns", so this is a box to paste one into,
  // which is what commissioning a driver actually needs. Refuses to send anything that is not
  // valid JSON rather than handing the controller a string it will reject less clearly.
  if (param.type === "json") {
    return <JsonBox param={param} busy={busy} onCommit={onCommit} />;
  }

  // A fade time. Milliseconds on the wire and seconds to everybody else, so a raw u32 box
  // asked whoever was standing there to know both — and to guess which four-digit number the
  // fitting would take. These are the fades anybody actually sets; the milliseconds are this
  // widget's business.
  if (NUMERIC.includes(param.type) && param.name.endsWith("_ms")) {
    const ms = typeof value === "number" ? value : undefined;
    return (
      <Picker
        disabled={busy} width={116} placeholder="Instant"
        value={ms !== undefined ? String(ms) : undefined}
        options={FADES.filter((f) => param.max === null || f.ms <= param.max)
                      .map((f) => ({ id: String(f.ms), label: f.label }))}
        onChange={(v) => onCommit(Number(v))}
      />
    );
  }

  // Stated bounds mean a slider. A parameter with none — a u32 spanning the whole type — gets
  // a box to type in, because a slider across four billion values is not a control.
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
/** A box for a structure, validated before it is allowed out.
 *
 *  Parsed on every keystroke so the error appears while somebody is still looking at the line
 *  that caused it. Committed on blur like every other widget here — a partially typed object is
 *  not something to send at a device.
 */
function JsonBox({ param, busy, onCommit }: {
  param: Param; busy: boolean; onCommit: (v: unknown) => void;
}) {
  const [text, setText] = useState("");
  const [bad, setBad] = useState<string | null>(null);

  const parse = (s: string) => {
    if (s.trim() === "") return { ok: null, err: null as string | null };
    try {
      const v = JSON.parse(s);
      // The contract takes arrays and objects; a bare number satisfies JSON.parse and would be
      // refused by the controller with a less specific complaint than this one.
      if (typeof v !== "object" || v === null) {
        return { ok: null, err: "a list or an object, not a single value" };
      }
      return { ok: v, err: null };
    } catch (e) {
      return { ok: null, err: (e as Error).message };
    }
  };

  return (
    <div>
      <textarea rows={3} style={{ width: 260, fontFamily: "var(--mono, monospace)" }}
                disabled={busy} placeholder={param.doc || '[{"id": "…"}]'}
                value={text}
                onChange={(e) => { setText(e.target.value); setBad(parse(e.target.value).err); }}
                onBlur={() => { const { ok } = parse(text); if (ok !== null) onCommit(ok); }} />
      {bad && <p className="err" style={{ margin: "2px 0 0" }}>{bad}</p>}
    </div>
  );
}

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
