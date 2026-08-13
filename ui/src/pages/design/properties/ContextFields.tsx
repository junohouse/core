import { useEffect, useState } from "react";

type ContextPatch = Record<string, unknown>;

/** The two pieces of authored meaning that are useful during ordinary setup. Core still retains
 * older notes/facts when they exist; this focused surface does not overwrite or expose them. */
export function ContextFields({
  aliases, description, onSave,
}: {
  aliases: string[];
  description: string;
  onSave: (patch: ContextPatch) => Promise<void> | void;
}) {
  return (
    <div className="context-fields">
      <ContextText label="Description" value={description} multiline
                   placeholder="What this is for, where it is, or what makes it distinctive"
                   onSave={(value) => onSave({ description: value })} />
      <StringList label="Aliases" values={aliases} placeholder="Add a spoken name"
                  onSave={(values) => onSave({ aliases: values })} />
    </div>
  );
}

function ContextText({ label, value, placeholder, multiline = false, onSave }: {
  label: string; value: string; placeholder?: string; multiline?: boolean;
  onSave: (value: string) => void;
}) {
  const [draft, setDraft] = useState(value);
  const [editing, setEditing] = useState(false);
  useEffect(() => { if (!editing) setDraft(value); }, [value, editing]);
  const save = () => {
    setEditing(false);
    const next = draft.trim();
    if (next !== value) onSave(next);
  };
  return (
    <label className="context-field">
      <span className="context-label">{label}</span>
      {multiline ? (
        <textarea rows={3} value={draft} placeholder={placeholder}
                  onFocus={() => setEditing(true)} onChange={(e) => setDraft(e.target.value)}
                  onBlur={save} />
      ) : (
        <input value={draft} placeholder={placeholder}
               onFocus={() => setEditing(true)} onChange={(e) => setDraft(e.target.value)}
               onBlur={save}
               onKeyDown={(e) => { if (e.key === "Enter") e.currentTarget.blur(); }} />
      )}
    </label>
  );
}

function StringList({ label, values, placeholder, multiline = false, onSave }: {
  label: string; values: string[]; placeholder: string; multiline?: boolean;
  onSave: (values: string[]) => void;
}) {
  const [adding, setAdding] = useState("");
  const add = () => {
    const value = adding.trim();
    if (!value) return;
    setAdding("");
    onSave([...values, value]);
  };
  return (
    <div className="context-field">
      <div className="context-label">{label}</div>
      <div className="context-list">
        {values.map((value, index) => (
          <div className="context-entry" key={`${index}-${value}`}>
            <ContextText label="" value={value} multiline={multiline}
              onSave={(next) => onSave(values.map((item, at) => at === index ? next : item)
                .filter(Boolean))} />
            <button className="context-remove" title={`Remove ${label.toLowerCase().slice(0, -1)}`}
                    onClick={() => onSave(values.filter((_, at) => at !== index))}>×</button>
          </div>
        ))}
        <div className="context-add">
          {multiline ? (
            <textarea rows={2} value={adding} placeholder={placeholder}
                      onChange={(e) => setAdding(e.target.value)} />
          ) : (
            <input value={adding} placeholder={placeholder}
                   onChange={(e) => setAdding(e.target.value)}
                   onKeyDown={(e) => { if (e.key === "Enter") add(); }} />
          )}
          <button className="act" disabled={!adding.trim()} onClick={add}>Add</button>
        </div>
      </div>
    </div>
  );
}
