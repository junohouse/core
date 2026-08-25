import { useCallback, useEffect, useMemo, useState } from "react";
import { api, type HistoryRow } from "../../api";
import { DataGrid, gridColumns, type GridColumns } from "../../components/DataGrid";
import { useHouseEvents } from "../../lib/ui";

/** One row as the sheet holds it: the entry, plus the display time it would otherwise recompute
 *  per cell, per render, per row. Same widening the system log does, for the same reason. */
type Line = HistoryRow & { time: string; what: string };

const column = gridColumns<Line>();

/** What the house *did*, out of its own durable history.
 *
 *  A different question from the system log beside it, and the reason they are two tabs rather
 *  than one sheet: this survives a restart, is pruned on a retention window, and is what the
 *  miner and the assistant read. The log answers why the controller thinks so and is a ring
 *  buffer that forgets.
 *
 *  Rooms and bindings in one feed, because "the living room went to the Roku and its receiver
 *  switched input" is one story — reading it as two lists is how somebody reconstructs the order
 *  by hand. Core resolves the names, so a page of five hundred rows is not five hundred lookups
 *  against the project.
 */
export function HistoryBrowser() {
  const [rows, setRows] = useState<HistoryRow[]>([]);
  const [kind, setKind] = useState<"all" | "room" | "state" | "event" | "fired">("all");
  const [query, setQuery] = useState("");
  const [err, setErr] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    const result = await api.history();
    if (result.error) setErr(result.error);
    else { setErr(null); setRows(result.history ?? []); }
  }, []);
  useEffect(() => { void refresh(); }, [refresh]);
  useHouseEvents(refresh);

  const lines = useMemo<Line[]>(() => rows.map((row) => ({
    ...row,
    time: new Date(row.at * 1000).toLocaleString([], {
      month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", second: "2-digit",
    }),
    // A rule firing puts its name in `value` and has no key; everything else reads key-first.
    what: row.key ?? (typeof row.value === "string" ? row.value : ""),
  })), [rows]);

  const shown = useMemo(
    () => (kind === "all" ? lines : lines.filter((line) => line.kind === kind)),
    [kind, lines],
  );

  const columns = useMemo<GridColumns<Line>>(() => [
    column.accessor("time", { header: "When", size: 150, sortFn: "text" }),
    column.accessor("kind", { header: "Kind", size: 68 }),
    // What it was about — a device, a room, or the house. Core worked this out.
    column.accessor("subject", { header: "Subject", size: 190 }),
    column.accessor("what", { header: "What", size: 150 }),
    column.accessor("value", {
      header: "Value", size: 220,
      cell: (info) => show(info.getValue()),
    }),
    // Who is responsible, which is the column that makes this worth keeping: a history that
    // cannot tell a person from a rule reads a rule's own output back as evidence for it.
    column.accessor("cause", { header: "Cause", size: 90, cell: (info) => info.getValue() ?? "—" }),
  ], []);

  if (err) return <p className="err" style={{ padding: "10px 14px" }}>{err}</p>;

  return <>
    <div className="logs-controls">
      {(["all", "room", "state", "event", "fired"] as const).map((k) => (
        <button key={k} className={kind === k ? "on" : ""} onClick={() => setKind(k)}>
          {LABELS[k]}
        </button>
      ))}
      <input aria-label="Filter history" placeholder="Find in any column" value={query}
             onChange={(event) => setQuery(event.target.value)} />
    </div>
    <DataGrid rows={shown} columns={columns} query={query}
      empty="Nothing in the house's history yet."
      rowClass={(line) => `hist-${line.kind}`}
      // Newest-first with rows arriving in bursts, so neither the timestamp nor the index is
      // unique on its own — both, plus what it was about, is.
      getRowId={(line, index) => `${line.at}-${index}-${line.subject}`}
      detail={(line) => <>
        <span className="grid-formula-key">
          {line.time} · {line.subject} · {line.kind}{line.cause ? ` · ${line.cause}` : ""}
        </span>
        <pre>{line.what}{line.what && line.value !== null ? " → " : ""}{show(line.value, 2)}</pre>
      </>} />
  </>;
}

const LABELS = {
  all: "All",
  // Named for what they mean here rather than for the column's own word: "room" is a row about a
  // room having resolved what it is on, which "Rooms" alone does not say.
  room: "Rooms",
  state: "Values",
  event: "Events",
  fired: "Rules",
} as const;

function show(value: unknown, indent?: number) {
  if (value === null || value === undefined) return "—";
  if (typeof value === "object") return JSON.stringify(value, null, indent);
  return String(value);
}
