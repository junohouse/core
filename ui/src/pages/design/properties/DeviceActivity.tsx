import { useCallback, useEffect, useMemo, useState } from "react";
import { api, type Device } from "../../../api";
import { DataGrid, gridColumns, type GridColumns } from "../../../components/DataGrid";
import { useHouseEvents } from "../../../lib/ui";

/** One state or event, widened with the binding it came from and a display time — the same
 *  shape the Logs grid widens its own entries into, and for the same reason: recomputed once
 *  per refresh rather than once per cell. */
type Line = {
  at: number; kind: "state" | "event"; name: string; value: unknown;
  binding: string; time: string;
};

const column = gridColumns<Line>();

/** What this device has actually said, newest first — the same grid the Logs page uses, on the
 *  house's own state-and-event store instead of the log buffer.
 *
 *  Its own tab rather than a collapsed section at the bottom of Controls: a `<details>` with a
 *  six-row table in it was the wrong tool for "everything a driver bring-up asks", which is
 *  exactly what the Logs page already is for the controller's own account of things. Read on
 *  open and on the house's event stream, not polled: history that is seconds stale is still
 *  history, and a request per second per open device is a real cost for a screen nobody is
 *  reading. */
export function DeviceActivity({ device }: { device: Device }) {
  const [rows, setRows] = useState<Line[]>([]);
  const [query, setQuery] = useState("");
  const [err, setErr] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    setErr(null);
    try {
      const bindings = device.bindings;
      const pages = await Promise.all(
        bindings.map((b) => api.activity(b.id, 100).then((r) => ({ binding: b, r }))),
      );
      const lines = pages.flatMap(({ binding, r }) => (r.activity ?? []).map((entry) => ({
        ...entry,
        binding: binding.name,
        time: new Date(entry.at * 1000).toLocaleString([], {
          month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", second: "2-digit",
        }),
      })));
      lines.sort((a, b) => b.at - a.at);
      setRows(lines);
    } catch (e) {
      setErr(String(e));
    }
    // Bindings themselves, not just their ids: a rename changes what a row should say without
    // changing which bindings exist to ask.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [device.bindings]);

  useEffect(() => { void refresh(); }, [refresh]);
  useHouseEvents(refresh);

  const multiBinding = device.bindings.length > 1;
  const columns = useMemo<GridColumns<Line>>(() => [
    column.accessor("time", { header: "Time", size: 150, sortFn: "text" }),
    ...(multiBinding
      ? [column.accessor("binding", { header: "Binding", size: 140 })] : []),
    column.accessor("kind", { header: "Kind", size: 72 }),
    column.accessor("name", { header: "Name", size: 160 }),
    column.accessor("value", {
      header: "Value", size: 320,
      cell: (info) => {
        const v = info.getValue();
        return v === null || v === undefined ? <i className="dim">—</i>
          : typeof v === "object" ? JSON.stringify(v) : String(v);
      },
    }),
  ], [multiBinding]);

  if (err) return <p className="err">{err}</p>;

  return <div className="logs-page">
    <div className="logs-controls">
      <input aria-label="Filter activity" placeholder="Find in any column" value={query}
             onChange={(event) => setQuery(event.target.value)} />
    </div>
    <DataGrid rows={rows} columns={columns} query={query}
      empty="Nothing recorded for this one yet."
      getRowId={(line, index) => `${line.at}-${index}-${line.name}`}
      detail={(line) => <>
        <span className="grid-formula-key">{line.time} · {line.binding} · {line.kind}</span>
        <pre>{line.value === null || line.value === undefined ? "—"
          : typeof line.value === "object" ? JSON.stringify(line.value, null, 2)
          : String(line.value)}</pre>
      </>} />
  </div>;
}
