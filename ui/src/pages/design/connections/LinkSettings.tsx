import { useEffect, useState } from "react";
import type { Automation, Binding, Command, Project } from "../../../api";
import {
  actionsFor, commandsFor, type Link, type Source,
} from "../../../lib/links";
import {
  ColorField, kelvinRange, LevelField, Picker, Segmented, type Color,
} from "../../../components/fields";

/** Past this many choices a row of chips stops being a row: it wraps into ragged groups, each
 *  with its own border, and the one that is selected is somewhere in the middle of them. A
 *  colour bulb offers eight commands, which is the case `Picker` was written for — see its own
 *  note about a television's inputs. Under it, chips are quicker and show every option at once. */
const TOO_MANY_FOR_CHIPS = 5;

/** What a line carries. Both ends are already drawn, so this asks only what the press does —
 *  which action of the key, and what to send. */
/** The arguments a command takes, drawn from the command's own declaration.
 *
 *  The same principle as the control surfaces: a widget follows from a parameter's shape, so a
 *  proxy written tomorrow is linkable the day it lands without anybody touching this file. Two
 *  shapes are recognized as a *pair* rather than as numbers — hue with saturation is a color,
 *  and kelvin is a white — because two sliders labelled "hue" and "sat" is not how anybody
 *  chooses a color.
 *
 *  Color and white are one field over *two* commands, and switching between them switches the
 *  command with it. Before, the picker wrote `{kelvin}` into whichever command was selected, so
 *  choosing Set color and then White saved a `set_color` carrying a temperature — a rule that
 *  looked right here and failed at nine in the evening.
 */
function Params({ command, commands, args, onChange, project, automations, scenes }: {
  command?: Command;
  /** Everything the far end will take, so the color field can move between two of them. */
  commands: Command[];
  args: Record<string, unknown>;
  onChange: (args: Record<string, unknown>, command?: string) => void;
  project: Project;
  automations: Automation[];
  scenes: { id: number; title: string }[];
}) {
  if (!command || command.params.length === 0) return null;

  const set = (patch: Record<string, unknown>) => onChange({ ...args, ...patch });
  const num = (name: string, fallback: number) =>
    typeof args[name] === "number" ? args[name] as number : fallback;

  const has = (c: Command, param: string) => c.params.some((p) => p.name === param);
  if (has(command, "hue") || has(command, "kelvin")) {
    const color = commands.find((c) => has(c, "hue"));
    const white = commands.find((c) => has(c, "kelvin"));
    const value: Color = has(command, "kelvin")
      ? { mode: "cct", kelvin: num("kelvin", 2700) }
      : { mode: "hs", hue: num("hue", 30), sat: num("sat", 60) };
    return (
      <ColorField value={value} project={project} automations={automations}
                   hue={!!color} kelvin={kelvinRange(white)}
                   onChange={(c) => onChange(
                     c.mode === "cct" ? { kelvin: c.kelvin } : { hue: c.hue, sat: c.sat },
                     c.mode === "cct" ? white?.name : color?.name,
                   )} />
    );
  }

  return (
    <>
      {command.params.map((p) => {
        // A percentage is a percentage whatever it is called — `level` on a light, `position`
        // on a blind — and deserves the same control.
        const pct = p.type === "u8" && (p.min ?? 0) === 0 && (p.max ?? 100) === 100;
        return (
          <div className="field" key={p.name}>
            <label>{p.name.replace(/_/g, " ")}{p.optional && <i className="sub"> optional</i>}</label>
            {p.values.length > 0 ? (
              <Segmented label={p.name} value={String(args[p.name] ?? p.values[0])}
                         onChange={(v) => set({ [p.name]: v })}
                         options={p.values.map((v) => ({ id: v, label: v }))} />
            ) : p.type === "bool" ? (
              <Segmented label={p.name} value={String(args[p.name] ?? false)}
                         onChange={(v) => set({ [p.name]: v === "true" })}
                         options={[{ id: "true", label: "Yes" }, { id: "false", label: "No" }]} />
            ) : pct ? (
              <LevelField value={num(p.name, 60)}
                          onChange={(v) => set({ [p.name]: v })} />
            ) : p.name === "name" && scenes.length > 0 ? (
              // `activate_scene` takes a scene's name; naming one that does not exist is the
              // rule failing at 9pm rather than here.
              <Segmented label="Scene" value={String(args.name ?? scenes[0].title)}
                         onChange={(v) => set({ name: v })}
                         options={scenes.map((sc) => ({ id: sc.title, label: sc.title }))} />
            ) : p.type === "string" ? (
              <input value={String(args[p.name] ?? "")} style={{ width: "100%" }}
                     onChange={(e) => set({ [p.name]: e.target.value })} />
            ) : (
              <input type="number" value={num(p.name, p.min ?? 0)}
                     min={p.min ?? undefined} max={p.max ?? undefined}
                     onChange={(e) => set({ [p.name]: Number(e.target.value) })} />
            )}
            {p.doc && <p className="hint" style={{ padding: "3px 0 0" }}>{p.doc}</p>}
          </div>
        );
      })}
    </>
  );
}

export function LinkSettings({ link, source, from, to, project, automations, roomCommands,
                               scenes, onSave, onCut, onClose }: {
  link: Link;
  /** The binding the line starts at — a keypad, a motion sensor, a door contact. */
  source: Binding;
  from: string;
  to: string;
  /** What a room can be asked, and which scenes exist. Empty unless this line drives a room. */
  roomCommands: Command[];
  scenes: { id: number; title: string }[];
  /** For the color picker: the palette is the project's own — see `projectColors`. */
  project: Project;
  automations: Automation[];
  onSave: (l: Link) => void;
  onCut: () => void;
  onClose: () => void;
}) {
  const [draft, setDraft] = useState<Link>(link);
  const set = (patch: Partial<Link>) => setDraft({ ...draft, ...patch });

  // Backspace or Delete cuts the line, the way it does on the canvas behind this. The dialog
  // holds focus while it is open, so React Flow's own delete key never reaches it and the only
  // way out was the button — a step nobody expects after selecting a line and reaching for the
  // key. Not while somebody is typing: in a field those keys are for the field.
  useEffect(() => {
    if (link.id === undefined) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Backspace" && e.key !== "Delete") return;
      const el = e.target as HTMLElement | null;
      if (el?.tagName === "INPUT" || el?.tagName === "TEXTAREA" || el?.isContentEditable) return;
      e.preventDefault();
      onCut();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [link.id, onCut]);
  const actions = actionsFor(source);
  // What the far end can actually be asked — see `commandsFor`.
  const commands = commandsFor(project, draft.targets, roomCommands);

  return (
    <div className="scrim" onMouseDown={onClose}>
      <div className="modal" style={{ width: "min(460px, 100%)" }}
           onMouseDown={(e) => e.stopPropagation()}
           role="dialog" aria-modal="true" aria-label="Button link">
        <div className="modal-head">
          <h2>{from} → {to}</h2>
          <button aria-label="Close" onClick={onClose}>✕</button>
        </div>

        <div className="wiz">
          {draft.source.kind === "key" ? (
            <div className="field">
              <label>When it is</label>
              <Segmented label="When it is" value={draft.source.action}
                         onChange={(action) => set({
                           source: { ...(draft.source as Extract<Source, { kind: "key" }>),
                                     action },
                         })}
                         options={actions.map((a) => ({ id: a.id, label: a.label }))} />
            </div>
          ) : (
            // A sensor's socket already says which edge — "Detected" and "Not detected" are
            // two sockets, not one socket with a setting.
            <p className="hint" style={{ padding: 0 }}>
              When {from.toLowerCase()}.
            </p>
          )}

          <div className="field">
            <label>Send</label>
            {commands.length === 0
              ? <p className="hint" style={{ padding: 0 }}>
                  These loads have nothing in common to send.
                </p>
              : commands.length >= TOO_MANY_FOR_CHIPS
                ? <Picker value={draft.command} width={240}
                          onChange={(command) => set({ command, args: {} })}
                          options={commands.map((c) => ({ id: c.name, label: c.title,
                                                          hint: c.signature }))} />
                : <Segmented label="Send" value={draft.command}
                             onChange={(command) => set({ command, args: {} })}
                             options={commands.map((c) => ({ id: c.name, label: c.title,
                                                             hint: c.signature }))} />}
          </div>

          {/* Whatever that command takes, drawn from its own declaration. The color field can
              also move the line from `set_color` to `set_cct` and back — see `Params`. */}
          <Params command={commands.find((c) => c.name === draft.command)} commands={commands}
                  args={draft.args}
                  onChange={(args, command) => set(command ? { args, command } : { args })}
                  project={project} automations={automations} scenes={scenes} />

          {draft.targets.length > 1 && (
            <p className="hint" style={{ padding: 0 }}>
              This rule drives {draft.targets.length} loads. Changing it here changes all of
              them; cut one line and the rest stay.
            </p>
          )}

          <div className="wiz-foot">
            {link.id !== undefined && (
              <button className="act danger skip" onClick={onCut}
                      title="Cut this line — or press Delete">Cut</button>
            )}
            <button className="act" onClick={onClose}>Cancel</button>
            <button className="act primary" onClick={() => onSave(draft)}>Save</button>
          </div>
        </div>
      </div>
    </div>
  );
}
