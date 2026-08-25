import { useState, type ReactNode } from "react";
import { Switch } from "../../../components/Switch";

/** One row of a property table: a label, and a value you can type over.
 *
 *  Every properties pane in the app is a table of these, so the "what you typed beats what the
 *  poll last brought back" rule is written once.
 */
export function Row({ label, value, onSave, readOnly, secret }: {
  label: string; value: string; onSave?: (v: string) => void;
  readOnly?: boolean; secret?: boolean;
}) {
  const [draft, setDraft] = useState(value);
  const [editing, setEditing] = useState(false);
  // While someone is typing, their text wins over whatever the poll last brought back.
  const shown = editing ? draft : value;

  return (
    <Field label={label}>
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
export function SwitchRow({ label, value, onSave, disabled }: {
  label: string; value: boolean; onSave: (v: boolean) => void; disabled?: boolean;
}) {
  return (
    <Field label={label}>
      <Switch checked={value} onCheckedChange={onSave} disabled={disabled} label={label} />
    </Field>
  );
}

/** One row whose value is one of a fixed, named set — an enum, not a boolean, so a switch would
 *  have to lie about one of its two positions. The same `<select>` every one of these was
 *  already hand-rolling, written once. */
export function SelectRow<T extends string>({ label, value, options, onSave, disabled }: {
  label: string; value: T;
  options: readonly { value: T; label: string; disabled?: boolean }[];
  onSave: (v: T) => void; disabled?: boolean;
}) {
  return (
    <Field label={label}>
      <select value={value} disabled={disabled} onChange={(e) => onSave(e.target.value as T)}>
        {options.map((o) => (
          <option key={o.value} value={o.value} disabled={o.disabled}>{o.label}</option>
        ))}
      </select>
    </Field>
  );
}

/** The shell every property row shares — a label cell and a value cell — so a picker button, a
 *  switch and a text input all sit in the same two columns rather than each row deciding its
 *  own layout. Label only, no subtitle: a property list is scanned, not read, and a second line
 *  under every row is a paragraph nobody asked to read on the way to the control. */
export function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <tr>
      <td className="k">{label}</td>
      <td className="v">{children}</td>
    </tr>
  );
}
