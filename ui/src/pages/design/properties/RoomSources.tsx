import { useCallback, useEffect, useMemo, useState } from "react";
import { ChevronRight } from "lucide-react";
import { toast } from "sonner";
import { api, type PathHop, type Room, type SourceRoute } from "../../../api";
import { DataGrid, gridColumns, type GridColumns } from "../../../components/DataGrid";
import { Switch } from "../../../components/Switch";
import { titled } from "../../../components/Tabs";
import { useHouseEvents } from "../../../lib/ui";
import { ClassIcon } from "../connections/nodes";

const column = gridColumns<SourceRoute>();

/** Video path, audio path, one row per source — the same grid the Logs page uses, over
 *  `Runtime::room_source_paths` instead of the log buffer.
 *
 *  Only sources with a *resolved* path are ever in the rows: a matrix or receiver behind IR or
 *  serial routes the moment it is cabled, long before core has been taught the codes to drive
 *  it, and a row for a source nothing can actually switch to would be a button that looks like
 *  it works and does nothing. An IP-controlled box is resolved from the moment it exists.
 *
 *  The switch does not touch a cable. It is purely "don't offer this here" — see
 *  `Room::hidden_sources` — which is why a disabled row stays on the sheet instead of vanishing:
 *  this grid is the only way back to turning it on again. */
export function RoomSources({ room }: { room: Room }) {
  const [rows, setRows] = useState<SourceRoute[]>([]);
  const [query, setQuery] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [busy, setBusy] = useState<number | null>(null);

  const refresh = useCallback(async () => {
    const r = await api.roomSources(room.id);
    if (r.error) setErr(r.error);
    else { setErr(null); setRows(r.sources ?? []); }
  }, [room.id]);

  useEffect(() => { void refresh(); }, [refresh]);
  useHouseEvents(refresh);

  const setEnabled = async (source: SourceRoute, enabled: boolean) => {
    setBusy(source.binding);
    const r = await api.setSourceHidden(room.id, source.binding, !enabled);
    setBusy(null);
    if (r.error) toast.error(r.error);
    else setRows(r.sources ?? rows);
  };

  const columns = useMemo<GridColumns<SourceRoute>>(() => [
    column.accessor("name", { header: "Source", size: 176 }),
    column.accessor("kind", {
      header: "Kind", size: 108,
      cell: (info) => titled(info.getValue()),
    }),
    column.display({
      id: "video", header: "Video path", size: 340,
      cell: (info) => <PathCell hops={info.row.original.video} />,
    }),
    column.display({
      id: "audio", header: "Audio path", size: 340,
      cell: (info) => <PathCell hops={info.row.original.audio} />,
    }),
    column.accessor("enabled", {
      header: "Enabled", size: 84,
      cell: (info) => {
        const source = info.row.original;
        return (
          <Switch checked={info.getValue()} disabled={busy === source.binding}
                  label={`Offer ${source.name} in ${room.title}`}
                  onCheckedChange={(v) => void setEnabled(source, v)} />
        );
      },
    }),
  ], [busy, room.id, room.title]); // eslint-disable-line react-hooks/exhaustive-deps

  if (err) return <p className="err">{err}</p>;

  return <div className="logs-page">
    <div className="logs-controls">
      <input aria-label="Find a source" placeholder="Find in any column" value={query}
             onChange={(event) => setQuery(event.target.value)} />
    </div>
    <DataGrid rows={rows} columns={columns} query={query}
      empty="Nothing routes here yet — a source shows up once it is wired and its control is
             resolved."
      getRowId={(row) => String(row.binding)}
      rowClass={(row) => row.enabled ? undefined : "source-row-disabled"} />
  </div>;
}

/** A path as a spreadsheet cell reads one: the devices it passes through, each connector's own
 *  icon between them — see `ClassIcon`, which draws HDMI's plug and composite's three colors
 *  rather than a generic glyph. `—` where this room has no route for that signal at all. */
function PathCell({ hops }: { hops?: PathHop[] }) {
  if (!hops || hops.length === 0) return <span className="source-path-none">—</span>;
  return (
    <span className="source-path">
      {hops.map((hop, i) => (
        <span className="source-path-hop" key={i}>
          <span>{hop.device}</span>
          {hop.class && <>
            <ChevronRight size={11} />
            <ClassIcon cls={hop.class} />
          </>}
        </span>
      ))}
    </span>
  );
}
