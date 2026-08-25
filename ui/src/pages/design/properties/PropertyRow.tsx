import { useState, type ReactNode } from "react";
import { Switch } from "../../../components/Switch";

/** One row of a property table: a label, and a value you can type over.
 *
 *  Every properties pane in the app is a table of these, so the "what you typed beats what the
 *  poll last brought back" rule is written once.
 */
export function Row({ label, value, onSave, readOnly, secret, hint }: {
  label: string; value: string; onSave?: (v: string) => void;
  readOnly?: boolean; secret?: boolean; hint?: string;
}) {
  const [draft, setDraft] = useState(value);
  const [editing, setEditing] = useState(false);
  // While someone is typing, their text wins over whatever the poll last brought back.
  const shown = editing ? draft : value;

  return (
    <Field label={label} hint={hint}>
      {readOnly || !onSave ? (
        <div className="ro">{secret ? "••••••" : value || "—"}</div>
      ) : (
        <input type={secret ? "password" : "text"} value={shown}
               onFocus={() => { setDraft(value); setEditing(true); }}
               onChange={(e) => setDraft(e.target.value)}
               onBlur={() => { setEditing(false); if (draft !== value) onSave(draft); }}
               onKeyDown={(e) => { if (e.key === "Enter") (e.target as HTMLInputElement).blur(); }} />
      )}
    </Field>
  );
}

/** One row whose value is on or off, drawn as a switch rather than a two-item `<select>` — a
 *  choice between two full sentences reads as a decision; a choice between on and off reads as
 *  a state, which is what most of these actually are. */
export function SwitchRow({ label, value, onSave, hint, disabled }: {
  label: string; value: boolean; onSave: (v: boolean) => void;
  hint?: string; disabled?: boolean;
}) {
  return (
    <Field label={label} hint={hint}>
      <Switch checked={value} onCheckedChange={onSave} disabled={disabled} label={label} />
    </Field>
  );
}

/** One row whose value is one of a fixed, named set — an enum, not a boolean, so a switch would
 *  have to lie about one of its two positions. The same `<select>` every one of these was
 *  already hand-rolling, written once. */
export function SelectRow<T extends string>({ label, value, options, onSave, hint, disabled }: {
  label: string; value: T; options: readonly { value: T; label: string }[];
  onSave: (v: T) => void; hint?: string; disabled?: boolean;
}) {
  return (
    <Field label={label} hint={hint}>
      <select value={value} disabled={disabled} onChange={(e) => onSave(e.target.value as T)}>
        {options.map((o) => <option key={o.value} value={o.value}>{o.label}</option>)}
      </select>
    </Field>
  );
}

/** The shell every property row shares — a label cell, its hint, and a value cell — so a picker
 *  button, a switch and a text input all sit in the same two columns rather than each row
 *  deciding its own layout. */
export function Field({ label, hint, children }: {
  label: string; hint?: string; children: ReactNode;
}) {
  return (
    <tr>
      <td className="k">{label}{hint && <><br /><span style={{ fontSize: 10.5, opacity: .7 }}>{hint}</span></>}</td>
      <td className="v">{children}</td>
    </tr>
  );
}
