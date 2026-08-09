import { useState } from "react";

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
    <tr>
      <td className="k">{label}{hint && <><br /><span style={{ fontSize: 10.5, opacity: .7 }}>{hint}</span></>}</td>
      <td className="v">
        {readOnly || !onSave ? (
          <div className="ro">{secret ? "••••••" : value || "—"}</div>
        ) : (
          <input type={secret ? "password" : "text"} value={shown}
                 onFocus={() => { setDraft(value); setEditing(true); }}
                 onChange={(e) => setDraft(e.target.value)}
                 onBlur={() => { setEditing(false); if (draft !== value) onSave(draft); }}
                 onKeyDown={(e) => { if (e.key === "Enter") (e.target as HTMLInputElement).blur(); }} />
        )}
      </td>
    </tr>
  );
}
