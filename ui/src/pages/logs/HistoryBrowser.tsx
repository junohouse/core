import { useCallback, useEffect, useMemo, useState } from "react";
import { api, type HistoryRow } from "../../api";
import { DataGrid, gridColumns, type GridColumns } from "../../components/DataGrid";
import { Select } from "../../components/Select";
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
  const [where, setWhere] = useState("all");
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

  // The rooms this history actually mentions, rather than every room in the house: a menu
  // offering a room nothing has happened in is a filter that can only empty the sheet.
  const rooms = useMemo(
    () => [...new Set(lines.map((line) => line.room_name).filter(Boolean))].sort(),
    [lines],
  );

  const shown = useMemo(() => lines.filter((line) =>
    (kind === "all" || line.kind === kind)
    && (where === "all" || line.room_name === where)), [kind, lines, where]);

  const columns = useMemo<GridColumns<Line>>(() => [
    column.accessor("time", { header: "When", size: 150, sortFn: "text" }),
    column.accessor("kind", { header: "Kind", size: 68 }),
    // Where it happened, which is how somebody actually reads a house's history — "what went on
    // in the bedroom" rather than "what did binding 41 do". Sortable, so every row for one room
    // can be brought together whatever order they arrived in.
    column.accessor("room_name", {
      // Named for the column rather than the field behind it: the grid builds "Sort by {id}"
      // into every header, and `room_name` is the wire's word for this, not a person's.
      id: "room",
      header: "Room", size: 130, sortFn: "text",
      // A row belonging to no room says so rather than leaving a blank somebody reads as a bug.
      cell: (info) => info.getValue() || <span className="dim">—</span>,
    }),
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
      {/* Beside the kind pills rather than among them: a kind and a room are two questions, and
          a row of nine buttons where five mean one thing reads as one list of nine. */}
      {rooms.length > 1 && (
        <Select value={where} onValueChange={setWhere} label="Filter by room"
                options={[
                  { value: "all", label: "Every room" },
                  ...rooms.map((room) => ({ value: room, label: room })),
                ]} />
      )}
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
          {line.time}{line.room_name ? ` · ${line.room_name}` : ""} · {line.subject} · {line.kind}
          {line.cause ? ` · ${line.cause}` : ""}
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
