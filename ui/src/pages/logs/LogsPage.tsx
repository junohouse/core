import { useCallback, useEffect, useMemo, useState } from "react";
import { AlertTriangle, Bug, Info, Radio, SlidersHorizontal, XCircle } from "lucide-react";
import { api, type LogEntry, type Project } from "../../api";
import { DataGrid, gridColumns, type GridColumns } from "../../components/DataGrid";
import { Tabs } from "../../components/Tabs";
import { useHouseEvents } from "../../lib/ui";
import { DriverLevelPicker, DriverLevelsDialog, useDriverLevels } from "./DriverLevels";
import { HistoryBrowser } from "./HistoryBrowser";
import { ConversationViewer } from "./ConversationViewer";

type Filter = "all" | "error" | "warn" | "info" | "debug" | "trace" | "raw";

/** One device's sheet rather than the house's: everything this driver said, plus core's own
 *  account of this device and anything behind it. What a bridge's own Logs tab passes in. */
export type OnlyThis = { driver: string; devices: number[] };

/** One log line as the sheet holds it: the entry, plus the two things that take the whole
 *  project to work out and would otherwise be recomputed per cell, per render, per row. */
type Line = LogEntry & { source: string; driverName: string; time: string };

const column = gridColumns<Line>();

/** Two questions that were one page.
 *
 *  What the controller *observed while doing something* is a ring buffer that forgets, is pruned
 *  by nothing but its own capacity, and is read while bringing a driver up. What the house *did*
 *  is durable, kept on a retention window, and is what the miner and the assistant read. This
 *  page's own doc comment has said they are different for as long as it has existed; they are
 *  separate tabs rather than one sheet with a note about it. Retained assistant execution is a
 *  third question, and gets the conversation trace beside them.
 *
 *  Separate components rather than one with a branch in it, so the tab nobody is looking at is
 *  not also polling. */
export function LogsPage({ project }: { project: Project }) {
  const [tab, setTab] = useState<"system" | "history" | "conversations">("system");
  return <div className="logs-page">
    <Tabs value={tab} onChange={setTab} className="detail-tabs" tabs={[
      { id: "system", label: "System logs" },
      { id: "history", label: "History" },
      { id: "conversations", label: "Conversations" },
    ]} />
    {tab === "system" && <SystemLogs project={project} />}
    {tab === "history" && <HistoryBrowser />}
    {tab === "conversations" && <ConversationViewer />}
  </div>;
}

/** A compact, live operational trail. Core owns the buffer; this view only filters and renders
 * it, so a controller restart or a second browser never makes a device look quieter than it is.
 *
 * A spreadsheet, because that is what it is: a thousand rows of the same six fields, and the
 * questions asked of it are spreadsheet questions — everything from this driver, everything in
 * the last minute, sorted by level. It was a list of stacked cards that could only be read top
 * to bottom, and a line long enough to wrap pushed the next timestamp off the fold.
 *
 * State changes are not here and are not meant to be. The house keeps a timestamped history of
 * every one of those, durably, and it answers a different question — what happened — where this
 * answers why the controller thinks so. That history is the tab beside this one. */
export function SystemLogs({ project, only }: { project: Project; only?: OnlyThis }) {
  const [entries, setEntries] = useState<LogEntry[]>([]);
  const [filter, setFilter] = useState<Filter>("all");
  const [source, setSource] = useState("all");
  const [query, setQuery] = useState("");
  const [tuning, setTuning] = useState(false);
  const { drivers, reload: readLevels } = useDriverLevels();
  // The one driver this sheet is about, when it is about one. Its level is offered inline
  // rather than behind the popup: somebody on a bridge's own Logs tab is already looking at
  // the driver whose level they want to turn up. Same value either way — see `useDriverLevels`.
  const mine = only && drivers.find((driver) => driver.driver_id === only.driver);

  const refresh = useCallback(async () => {
    const result = await api.logs();
    if (!result.error) setEntries(result.entries);
  }, []);
  useEffect(() => { void refresh(); }, [refresh]);
  useHouseEvents(refresh);

  const driverNames = useMemo(
    () => new Map(drivers.map((driver) => [driver.driver_id, driver.name])), [drivers]);

  // Widened once per refresh rather than per cell. Which driver a line belongs to is core's
  // attribution where it has one — a driver's own lines carry the id — and the device's driver
  // otherwise, because "everything the Hue bridge said" has to include core's own account of
  // that bridge going quiet.
  const lines = useMemo<Line[]>(() => {
    const names = new Map(project.devices.map((device) => [device.id, device.name]));
    const byDevice = new Map(project.devices.map((device) => [device.id, device.driver_id]));
    return entries.map((entry) => {
      const driver = entry.driver ?? (entry.device === undefined ? undefined : byDevice.get(entry.device));
      const device = entry.device === undefined ? undefined : names.get(entry.device) ?? `Device #${entry.device}`;
      return {
        ...entry,
        level: normalLevel(entry.level),
        // The device if this was about one, else the driver that said it, else core. Named in
        // that order because "Kitchen Lamp" is what somebody is looking for, and the driver
        // behind it is only useful when there is no device to name.
        source: device ?? (driver ? driverNames.get(driver) ?? driver : "Core"),
        driverName: driver ? driverNames.get(driver) ?? driver : "core",
        time: new Date(entry.at * 1000).toLocaleTimeString([], {
          hour: "2-digit", minute: "2-digit", second: "2-digit",
        }),
        // Kept on the row so the source filter below does not have to redo the attribution.
        driver,
      };
    });
  }, [driverNames, entries, project.devices]);

  // The pills and the source menu, which are exact choices. The search box is the grid's own
  // free-text filter and is not repeated here.
  const rows = useMemo(() => lines.filter((line) => {
    const isRaw = line.message.startsWith("raw ");
    // A device's own sheet is its driver's lines plus core's account of it and of anything
    // behind it — a bridge going quiet is core talking about the bridge, not the driver, and a
    // tab that dropped it would show a healthy log for a dead hub.
    //
    // Attribution only. This matched the driver id in the message text for a while, because
    // core said several things about a driver — that it was updated, that two packages here
    // provide it — with no `driver` field to find them by, and the tab opened empty beside four
    // lines about that exact driver. Those lines carry their driver now (`log::about`), so the
    // substring is gone with them: a sheet that keeps a text match once the real field arrives
    // is a sheet that quietly shows one driver's lines under another's name.
    const wanted = !only
      || line.driver === only.driver
      || (line.device !== undefined && only.devices.includes(line.device));
    return wanted
      && (filter === "all" || (filter === "raw" ? isRaw : line.level === filter))
      && (source === "all" || (source === "core" ? line.driver === undefined : line.driver === source));
  }), [filter, lines, only, source]);

  const columns = useMemo<GridColumns<Line>>(() => [
    column.accessor("time", { header: "Time", size: 92, sortFn: "text" }),
    column.accessor("level", {
      header: "Level", size: 68,
      cell: (info) => <b className={`log-level ${info.getValue()}`}>{info.getValue()}</b>,
    }),
    // Absent on a device's own tab, same as the source menu above: the source and its driver
    // are already decided, and a column whose answer never changes is width spent on nothing.
    ...(only ? [] : [
      column.accessor("source", { header: "Source", size: 168 }),
      column.accessor("driverName", { header: "Driver", size: 128 }),
    ]),
    // What `JUNO_LOG` filters on, which is the reason it is worth a column at all — it is the
    // string somebody copies into an environment variable to see more of this.
    column.accessor("target", { header: "Module", size: 176 }),
    column.accessor("message", { header: "Message", size: 640 }),
  ], [only]);

  // Its own column rather than a fragment: the sheet has to be told to fill whatever is holding
  // it, or the grid sizes to its rows and the footer — the row count and Copy as CSV — floats
  // in the middle of the pane with empty space under it. That is what a device's Logs tab
  // looked like with four lines in it.
  return <div className="logs-sheet">
    <div className="logs-controls">
      {/* What each driver is allowed to *say*, which is a different question from what this
          page is currently *showing*. Beside the filters rather than at the far end of the row:
          it is the control somebody reaches for the moment the answer to "why is this quiet" is
          that the driver was never allowed to speak, and it was the last thing on the line, past
          a search box, where nobody found it. No Refresh beside it either — the sheet is on the
          house's event stream. */}
      {only
        ? mine && <span className="logs-levels-inline">
            <SlidersHorizontal size={12} /> This driver logs
            <DriverLevelPicker driver={mine} onChange={readLevels} />
          </span>
        : <button className="logs-levels-toggle" title="What each driver logs"
                  onClick={() => setTuning(true)}>
            <SlidersHorizontal size={12} /> Driver levels
          </button>}
      {(["all", "raw", "error", "warn", "info", "debug", "trace"] as Filter[]).map((level) => <button key={level}
        className={filter === level ? "on" : ""} onClick={() => setFilter(level)}>
        {mark(level)}{label(level)}
      </button>)}
      {/* Absent on a device's own tab: the source is the device, and a menu whose answer is
          already decided is a menu to explain rather than use. */}
      {!only && <select aria-label="Filter by source" value={source}
                        onChange={(event) => setSource(event.target.value)}>
        <option value="all">Everything</option>
        <option value="core">Core only</option>
        {drivers.map((driver) => <option key={driver.driver_id} value={driver.driver_id}>{driver.name}</option>)}
      </select>}
      <input aria-label="Filter logs" placeholder="Find in any column" value={query}
             onChange={(event) => setQuery(event.target.value)} />
    </div>
    {tuning && <DriverLevelsDialog drivers={drivers} onChange={readLevels}
                                   onClose={() => setTuning(false)} />}

    <DataGrid rows={rows} columns={columns} query={query}
      empty="No matching recent logs."
      rowClass={(line) => `log-${line.level}${line.message.startsWith("raw ") ? " log-raw" : ""}`}
      // The buffer is newest-first and lines arrive in bursts, so neither the timestamp nor the
      // index is unique on its own. Both, plus the text, is — and a stable id is what keeps the
      // selected row selected across a refresh.
      getRowId={(line, index) => `${line.at}-${index}-${line.message}`}
      // A message is one line in its cell, the way a spreadsheet shows one. The whole of it,
      // wrapped, goes here — including the raw ingress frames, which are a screenful of JSON.
      detail={(line) => <>
        <span className="grid-formula-key">{line.time} · {line.source} · {line.target}</span>
        <pre>{line.message}</pre>
      </>} />
  </div>;
}

function normalLevel(level: string): Exclude<Filter, "all" | "raw"> {
  const lowered = level.toLowerCase();
  if (lowered === "error" || lowered === "warn" || lowered === "debug" || lowered === "trace") return lowered;
  return "info";
}
function label(level: Filter) {
  return level === "all" ? "All" : level === "raw" ? "Raw ingress" : level === "warn" ? "Warnings"
    : `${level[0].toUpperCase()}${level.slice(1)}`;
}

/** The same mark the level column carries, on the pill that filters for it — so the shape in
 *  the row and the shape in the filter are one thing rather than two vocabularies. */
function mark(level: Filter) {
  const size = 11;
  switch (level) {
    case "error": return <XCircle size={size} />;
    case "warn": return <AlertTriangle size={size} />;
    case "info": return <Info size={size} />;
    case "debug": case "trace": return <Bug size={size} />;
    case "raw": return <Radio size={size} />;
    default: return null;
  }
}
