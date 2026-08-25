import { useCallback, useEffect, useMemo, useState } from "react";
import { AlertTriangle, Bug, Info, Radio, SlidersHorizontal, XCircle } from "lucide-react";
import { api, type DriverLogLevel, type LogEntry, type Project } from "../../api";
import { DataGrid, gridColumns, type GridColumns } from "../../components/DataGrid";
import { Tabs } from "../../components/Tabs";
import { useHouseEvents } from "../../lib/ui";
import { HistoryBrowser } from "./HistoryBrowser";

type Filter = "all" | "error" | "warn" | "info" | "debug" | "trace" | "raw";

const LEVELS = ["error", "warn", "info", "debug", "trace"] as const;

/** One log line as the sheet holds it: the entry, plus the two things that take the whole
 *  project to work out and would otherwise be recomputed per cell, per render, per row. */
type Line = LogEntry & { source: string; driverName: string; time: string };

const column = gridColumns<Line>();

/** Two questions that were one page.
 *
 *  What the controller *observed while doing something* is a ring buffer that forgets, is pruned
 *  by nothing but its own capacity, and is read while bringing a driver up. What the house *did*
 *  is durable, kept on a retention window, and is what the miner and the assistant read. This
 *  page's own doc comment has said they are different for as long as it has existed; they are two
 *  tabs now rather than one sheet with a note about it.
 *
 *  Separate components rather than one with a branch in it, so the tab nobody is looking at is
 *  not also polling. */
export function LogsPage({ project }: { project: Project }) {
  const [tab, setTab] = useState<"system" | "history">("system");
  return <div className="logs-page">
    <Tabs value={tab} onChange={setTab} className="detail-tabs" tabs={[
      { id: "system", label: "System logs" },
      { id: "history", label: "History" },
    ]} />
    {tab === "system" ? <SystemLogs project={project} /> : <HistoryBrowser />}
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
function SystemLogs({ project }: { project: Project }) {
  const [entries, setEntries] = useState<LogEntry[]>([]);
  const [filter, setFilter] = useState<Filter>("all");
  const [source, setSource] = useState("all");
  const [query, setQuery] = useState("");
  const [drivers, setDrivers] = useState<DriverLogLevel[]>([]);
  const [tuning, setTuning] = useState(false);

  const refresh = useCallback(async () => {
    const result = await api.logs();
    if (!result.error) setEntries(result.entries);
  }, []);
  useEffect(() => { void refresh(); }, [refresh]);
  useHouseEvents(refresh);

  // Separately, and not on the house's event stream: levels change when somebody changes one,
  // which is a few times an hour at the very most, and re-reading the driver list on every
  // sensor report would be a request per frame for an answer that has not moved.
  const readLevels = useCallback(async () => {
    const result = await api.logLevels();
    if (!result.error) setDrivers(result.drivers);
  }, []);
  useEffect(() => { void readLevels(); }, [readLevels]);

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
    return (filter === "all" || (filter === "raw" ? isRaw : line.level === filter))
      && (source === "all" || (source === "core" ? line.driver === undefined : line.driver === source));
  }), [filter, lines, source]);

  const columns = useMemo<GridColumns<Line>>(() => [
    column.accessor("time", { header: "Time", size: 92, sortFn: "text" }),
    column.accessor("level", {
      header: "Level", size: 68,
      cell: (info) => <b className={`log-level ${info.getValue()}`}>{info.getValue()}</b>,
    }),
    column.accessor("source", { header: "Source", size: 168 }),
    column.accessor("driverName", { header: "Driver", size: 128 }),
    // What `JUNO_LOG` filters on, which is the reason it is worth a column at all — it is the
    // string somebody copies into an environment variable to see more of this.
    column.accessor("target", { header: "Module", size: 176 }),
    column.accessor("message", { header: "Message", size: 640 }),
  ], []);

  return <>
    <div className="logs-controls">
      {(["all", "raw", "error", "warn", "info", "debug", "trace"] as Filter[]).map((level) => <button key={level}
        className={filter === level ? "on" : ""} onClick={() => setFilter(level)}>
        {mark(level)}{label(level)}
      </button>)}
      <select aria-label="Filter by source" value={source} onChange={(event) => setSource(event.target.value)}>
        <option value="all">Everything</option>
        <option value="core">Core only</option>
        {drivers.map((driver) => <option key={driver.driver_id} value={driver.driver_id}>{driver.name}</option>)}
      </select>
      <input aria-label="Filter logs" placeholder="Find in any column" value={query}
             onChange={(event) => setQuery(event.target.value)} />
      {/* What each driver is allowed to *say*, which is a different question from what this
          page is currently *showing* — hence a control of its own rather than another pill.
          No Refresh beside it: the sheet is on the house's event stream. */}
      <button className={`logs-levels-toggle${tuning ? " on" : ""}`} title="What each driver logs"
              onClick={() => setTuning((open) => !open)}>
        <SlidersHorizontal size={12} /> Driver levels
      </button>
    </div>
    {tuning && <DriverLevels drivers={drivers} onChange={readLevels} />}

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
  </>;
}

/** How much each driver is allowed to say.
 *
 *  Only the drivers that declared a level in their manifest get a control. The rest are listed
 *  at the level they sit at and left alone: a menu that silently changes nothing is worse than
 *  no menu, and the honest thing to say is that this driver never offered the choice. */
function DriverLevels({ drivers, onChange }: { drivers: DriverLogLevel[]; onChange: () => Promise<void> }) {
  const [saving, setSaving] = useState<string | null>(null);
  const [failed, setFailed] = useState<string | null>(null);

  const set = async (driver: string, level: string | null) => {
    setSaving(driver);
    setFailed(null);
    try {
      const result = await api.setLogLevel(driver, level);
      if (result.error) setFailed(result.error);
      await onChange();
    } catch (e) {
      setFailed(String(e));
    } finally {
      setSaving(null);
    }
  };

  if (drivers.length === 0) return <div className="log-levels"><p className="empty">No drivers installed.</p></div>;

  return <div className="log-levels">
    <p className="small dim">
      What each driver is allowed to say about itself. Anything it prints rather than logs is
      taken as <b>debug</b>. Core's own account of a device — that it stopped answering, that a
      command failed — is not a driver's line and is always kept.
    </p>
    {failed && <p className="log-levels-failed">{failed}</p>}
    <div className="log-levels-rows">
      {drivers.map((driver) => <div key={driver.driver_id} className="log-level-row">
        <span className="log-level-name" title={driver.driver_id}>{driver.name}</span>
        <span className="small dim">{driver.devices === 1 ? "1 device" : `${driver.devices} devices`}</span>
        {driver.adjustable
          ? <>
              <select aria-label={`${driver.name} log level`} value={driver.level}
                      disabled={saving === driver.driver_id}
                      onChange={(event) => void set(driver.driver_id, event.target.value)}>
                {LEVELS.map((level) => <option key={level} value={level}>{level}</option>)}
              </select>
              {/* Only when there is something to undo. Clearing hands the driver back to its
                  manifest rather than pinning that value as a choice somebody made. */}
              <button className="link" disabled={!driver.chosen || saving === driver.driver_id}
                      onClick={() => void set(driver.driver_id, null)}>
                {driver.chosen ? "Reset" : "Default"}
              </button>
            </>
          : <span className="small dim log-level-fixed" title="This driver's manifest does not declare a log level">
              {driver.level} · fixed
            </span>}
      </div>)}
    </div>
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
