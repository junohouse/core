import { useCallback, useEffect, useMemo, useState } from "react";
import { AlertTriangle, Bug, Info, ListRestart, SlidersHorizontal, XCircle } from "lucide-react";
import { api, type DriverLogLevel, type LogEntry, type Project } from "../../api";
import { useHouseEvents } from "../../lib/ui";

type Filter = "all" | "error" | "warn" | "info" | "debug" | "trace" | "raw";

const LEVELS = ["error", "warn", "info", "debug", "trace"] as const;

/** A compact, live operational trail. Core owns the buffer; this view only filters and renders
 * it, so a controller restart or a second browser never makes a device look quieter than it is.
 *
 * State changes are not here and are not meant to be. The house keeps a timestamped history of
 * every one of those, durably, and it answers a different question — what happened — where this
 * answers why the controller thinks so. */
export function LogsPage({ project }: { project: Project }) {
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

  const names = useMemo(() => new Map(project.devices.map((device) => [device.id, device.name])), [project.devices]);
  // Which driver a line belongs to. Core attributes what it can — a driver's own lines carry
  // the id — and the rest is the device's driver, because "everything the Hue bridge said" has
  // to include core's own account of that bridge going quiet.
  const driverOf = useMemo(() => {
    const byDevice = new Map(project.devices.map((device) => [device.id, device.driver_id]));
    return (entry: LogEntry) => entry.driver ?? (entry.device === undefined ? undefined : byDevice.get(entry.device));
  }, [project.devices]);

  const shown = entries.filter((entry) => {
    const level = normalLevel(entry.level);
    const driver = driverOf(entry);
    const text = `${entry.message} ${entry.target} ${entry.device === undefined ? "core" : names.get(entry.device) ?? `Device #${entry.device}`}`.toLowerCase();
    const isRaw = entry.message.startsWith("raw ");
    return (filter === "all" || (filter === "raw" ? isRaw : level === filter))
      && (source === "all" || (source === "core" ? driver === undefined : driver === source))
      && text.includes(query.toLowerCase());
  });

  return <div className="logs-page pane">
    <div className="logs-head">
      <div><h2>Live logs</h2><p>Recent core, driver, and device events. New entries appear as they happen.</p></div>
      <div className="logs-head-acts">
        <button className={`act${tuning ? " on" : ""}`} onClick={() => setTuning((open) => !open)}>
          <SlidersHorizontal size={14} /> Levels
        </button>
        <button className="act" onClick={() => void refresh()}><ListRestart size={14} /> Refresh</button>
      </div>
    </div>
    {tuning && <DriverLevels drivers={drivers} onChange={readLevels} />}
    <div className="logs-controls">
      {(["all", "raw", "error", "warn", "info", "debug", "trace"] as Filter[]).map((level) => <button key={level}
        className={filter === level ? "on" : ""} onClick={() => setFilter(level)}>{label(level)}</button>)}
      <select aria-label="Filter by source" value={source} onChange={(event) => setSource(event.target.value)}>
        <option value="all">Everything</option>
        <option value="core">Core only</option>
        {drivers.map((driver) => <option key={driver.driver_id} value={driver.driver_id}>{driver.name}</option>)}
      </select>
      <input aria-label="Filter logs" placeholder="Filter messages or devices" value={query} onChange={(event) => setQuery(event.target.value)} />
    </div>
    <div className="logs-list" aria-live="polite">
      {shown.map((entry, index) => <LogRow key={`${entry.at}-${index}-${entry.message}`} entry={entry}
        device={entry.device === undefined ? undefined : names.get(entry.device) ?? `Device #${entry.device}`} />)}
      {shown.length === 0 && <p className="empty">No matching recent logs.</p>}
    </div>
  </div>;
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

function LogRow({ entry, device }: { entry: LogEntry; device?: string }) {
  const level = normalLevel(entry.level);
  const Icon = level === "error" ? XCircle : level === "warn" ? AlertTriangle
    : level === "debug" || level === "trace" ? Bug : Info;
  const raw = entry.message.startsWith("raw ");
  // The device if this was about one, else the driver that said it, else core. Named in that
  // order because "Kitchen Lamp" is what somebody is looking for and the driver behind it is
  // only useful when there is no device to name.
  const source = device ?? entry.driver ?? "Core";
  return <article className={`log-row ${level} ${raw ? "raw" : ""}`}>
    <Icon size={16} aria-hidden="true" />
    <time>{new Date(entry.at * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" })}</time>
    {/* The module is the title rather than a column: it is what `JUNO_LOG` filters on, so it
        is worth being able to find, and it is not worth a column of `junod::` on every row. */}
    <span className="log-source" title={entry.target}>{source}</span>
    {raw ? <pre>{entry.message}</pre> : <p>{entry.message}</p>}
  </article>;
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
