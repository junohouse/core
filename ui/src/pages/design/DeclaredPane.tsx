import { useCallback, useEffect, useState } from "react";
import { api } from "../../api";
import { Actions } from "./Actions";
import { useHouseEvents } from "../../lib/ui";

/** A pane a driver described rather than wrote.
 *
 *  The other half of `DriverUi`. A driver's own screen is a self-contained page in a frame, which
 *  is the right answer for exactly one driver here — a Zigbee mesh map and three thousand
 *  converter rows are a program. For everything else it is the wrong one: a page has to be
 *  written, styled against an app whose palette it cannot see, polled, escaped, and kept working,
 *  for what is almost always a few readings, a list, some buttons and a sentence.
 *
 *  So a driver can declare blocks instead and this draws them, with the same cards, the same
 *  table and the same buttons as everything else in the pane. Nothing here interprets anything:
 *  core resolves `state.` / `property.` / `detail.` and answers with labels and values, so the
 *  little path language has one implementation with tests behind it rather than one per screen.
 */
export function DeclaredPane({ device, tab, refresh }: {
  device: number; tab: string; refresh: () => void;
}) {
  const [pane, setPane] = useState<Pane | null>(null);
  const [err, setErr] = useState<string | null>(null);

  const read = useCallback(async () => {
    try {
      const r = await api.devicePane(device, tab);
      if (r.error) setErr(r.error);
      else { setPane(r as Pane); setErr(null); }
    } catch {
      // A poll that missed is not worth a red box — the footer already says "reconnecting", and
      // the last good values are better than an empty pane.
    }
  }, [device, tab]);

  useEffect(() => { void read(); }, [read]);
  // The same stream everything else redraws on. A driver pane showing a reading that is one
  // event behind is a pane somebody stops trusting.
  useHouseEvents(read);

  if (err) return <p className="err">{err}</p>;
  if (!pane) return <p className="empty">Reading…</p>;

  return (
    <div className="ctl-adapter">
      {pane.blocks.map((block, i) => (
        <div className="card" key={i}>
          {block.title && <h3>{block.title}</h3>}
          {block.kind === "stats" && (
            <div className="kv">
              {block.fields.map((f) => (
                <div key={f.label}>
                  <b>{show(f.value, f.format)}{f.unit && f.value !== null ? ` ${f.unit}` : ""}</b>
                  <span>{f.label}</span>
                </div>
              ))}
            </div>
          )}
          {block.kind === "table" && (
            block.rows.length === 0
              ? <p className="empty">Nothing to list.</p>
              : (
                <div style={{ maxHeight: 420, overflow: "auto" }}>
                  <table className="pg">
                    <thead>
                      <tr>{block.columns.map((c) => <th key={c.label}>{c.label}</th>)}</tr>
                    </thead>
                    <tbody>
                      {block.rows.map((row, r) => (
                        <tr key={r}>
                          {row.map((cell, c) => (
                            <td key={c}>{show(cell, block.columns[c]?.format)}</td>
                          ))}
                        </tr>
                      ))}
                    </tbody>
                  </table>
                </div>
              )
          )}
          {/* The same component the Controls pane uses, so a declared button is the button:
              the same confirmation, the same argument form, the same red for a dangerous one. */}
          {block.kind === "actions" && (
            <Actions device={device} only={block.actions.map((a) => a.name)}
                     onRan={refresh} />
          )}
          {block.kind === "text" && <p className="note">{block.body}</p>}
        </div>
      ))}
      {pane.blocks.length === 0 && <p className="empty">This pane declares nothing to draw.</p>}
    </div>
  );
}

/** A resolved value, as a person reads it.
 *
 *  A dash for anything absent, and that is deliberate rather than lazy: a battery sensor that has
 *  not woken and a radio that has not published look the same from here, and neither is a fault
 *  worth a word. A path that could never resolve is refused at install instead.
 */
function show(value: unknown, format?: string): string {
  if (value === null || value === undefined || value === "") return "—";
  switch (format) {
    case "bool": return value ? "Yes" : "No";
    case "since": return typeof value === "number" ? ago(value) : String(value);
    case "bytes": return typeof value === "number" ? bytes(value) : String(value);
    default: return typeof value === "object" ? JSON.stringify(value) : String(value);
  }
}

const ago = (at: number) => {
  const s = Math.max(0, Math.round((Date.now() - at) / 1000));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.round(s / 60)}m`;
  if (s < 86400) return `${Math.round(s / 3600)}h`;
  return `${Math.round(s / 86400)}d`;
};

const bytes = (n: number) => {
  const units = ["B", "kB", "MB", "GB"];
  let i = 0;
  while (n >= 1024 && i < units.length - 1) { n /= 1024; i++; }
  return `${n < 10 && i > 0 ? n.toFixed(1) : Math.round(n)} ${units[i]}`;
};

type Pane = { id: string; title: string; blocks: Block[] };
type Field = { label: string; value: unknown; unit: string; format: string };
type Column = { label: string; format: string };
type Block =
  | { kind: "stats"; title: string; fields: Field[] }
  | { kind: "table"; title: string; columns: Column[]; rows: unknown[][] }
  | { kind: "actions"; title: string; actions: { name: string }[] }
  | { kind: "text"; title: string; body: string };
