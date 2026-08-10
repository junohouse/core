import { useCallback, useEffect, useMemo, useState } from "react";
import { AlertTriangle, Bug, Info, ListRestart, XCircle } from "lucide-react";
import { api, type LogEntry, type Project } from "../../api";
import { useHouseEvents } from "../../lib/ui";

type Filter = "all" | "error" | "warn" | "info" | "debug" | "raw";

/** A compact, live operational trail. Core owns the buffer; this view only filters and renders
 * it, so a controller restart or a second browser never makes a device look quieter than it is. */
export function LogsPage({ project }: { project: Project }) {
  const [entries, setEntries] = useState<LogEntry[]>([]);
  const [filter, setFilter] = useState<Filter>("all");
  const [query, setQuery] = useState("");

  const refresh = useCallback(async () => {
    const result = await api.logs();
    if (!result.error) setEntries(result.entries);
  }, []);
  useEffect(() => { void refresh(); }, [refresh]);
  useHouseEvents(refresh);

  const names = useMemo(() => new Map(project.devices.map((device) => [device.id, device.name])), [project.devices]);
  const shown = entries.filter((entry) => {
    const level = normalLevel(entry.level);
    const text = `${entry.message} ${entry.device === undefined ? "core" : names.get(entry.device) ?? `Device #${entry.device}`}`.toLowerCase();
    const isRaw = entry.message.startsWith("raw ");
    return (filter === "all" || (filter === "raw" ? isRaw : level === filter))
      && text.includes(query.toLowerCase());
  });

  return <div className="logs-page pane">
    <div className="logs-head">
      <div><h2>Live logs</h2><p>Recent core, driver, and device events. New entries appear as they happen.</p></div>
      <button className="act" onClick={() => void refresh()}><ListRestart size={14} /> Refresh</button>
    </div>
    <div className="logs-controls">
      {(["all", "raw", "error", "warn", "info", "debug"] as Filter[]).map((level) => <button key={level}
        className={filter === level ? "on" : ""} onClick={() => setFilter(level)}>{label(level)}</button>)}
      <input aria-label="Filter logs" placeholder="Filter messages or devices" value={query} onChange={(event) => setQuery(event.target.value)} />
    </div>
    <div className="logs-list" aria-live="polite">
      {shown.map((entry, index) => <LogRow key={`${entry.at}-${index}-${entry.message}`} entry={entry} device={entry.device === undefined ? "Core" : names.get(entry.device) ?? `Device #${entry.device}`} />)}
      {shown.length === 0 && <p className="empty">No matching recent logs.</p>}
    </div>
  </div>;
}

function LogRow({ entry, device }: { entry: LogEntry; device: string }) {
  const level = normalLevel(entry.level);
  const Icon = level === "error" ? XCircle : level === "warn" ? AlertTriangle : level === "debug" ? Bug : Info;
  const raw = entry.message.startsWith("raw ");
  return <article className={`log-row ${level} ${raw ? "raw" : ""}`}>
    <Icon size={16} aria-hidden="true" />
    <time>{new Date(entry.at * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" })}</time>
    <span className="log-source">{device}</span>
    {raw ? <pre>{entry.message}</pre> : <p>{entry.message}</p>}
  </article>;
}

function normalLevel(level: string): Exclude<Filter, "all" | "raw"> {
  const lowered = level.toLowerCase();
  if (lowered === "error" || lowered === "warn" || lowered === "debug") return lowered;
  return "info";
}
function label(level: Filter) { return level === "all" ? "All" : level === "raw" ? "Raw ingress" : level === "warn" ? "Warnings" : `${level[0].toUpperCase()}${level.slice(1)}`; }
