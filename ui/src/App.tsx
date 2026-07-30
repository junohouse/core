import { useCallback, useEffect, useState } from "react";
import { api, type Project } from "./api";
import { AutomationsPane } from "./automations";
import { DiscoveryPane } from "./discovery";
import { Toaster } from "sonner";
import { DriversPane } from "./panes";
import { SystemDesign } from "./composer";

type View = "design" | "automations" | "discovery" | "drivers";

const VIEWS: { id: View; label: string }[] = [
  { id: "design", label: "System Design" },
  { id: "automations", label: "Automations" },
  // Before Drivers on purpose: a controller out of the box has none, and the answer to
  // "what do I do first" is to look at the network rather than to go shopping in a catalog.
  { id: "discovery", label: "Discovery" },
  { id: "drivers", label: "Drivers" },
];

export default function App() {
  const [project, setProject] = useState<Project | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [view, setView] = useState<View>("design");

  const refresh = useCallback(async () => {
    try {
      setProject(await api.project());
      setError(null);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  useEffect(() => {
    refresh();
    // Other things change the house — a rule firing, a voice command, a wall switch.
    const t = setInterval(refresh, 2000);
    return () => clearInterval(t);
  }, [refresh]);

  if (error && !project) {
    return (
      <div className="pane">
        <h1>Controller unreachable</h1>
        <p className="lede">{error}</p>
        <p className="mono">docker compose up -d core</p>
      </div>
    );
  }
  if (!project) return <div className="pane"><p className="empty">Loading…</p></div>;

  return (
    <div className="app">
      <div className="tabs">
        {VIEWS.map((v) => (
          <button key={v.id} className={view === v.id ? "on" : ""}
                  onClick={() => setView(v.id)}>
            {v.label}
            {v.id === "automations" && project.automations.length > 0 &&
              ` (${project.automations.length})`}
          </button>
        ))}
        <span className="grow" />
        <a className="ctl" href="/">Control →</a>
      </div>

      <div className="work">
        {view === "design" ? <SystemDesign project={project} refresh={refresh} />
         : view === "automations"
           ? <div className="pane"><AutomationsPane project={project} refresh={refresh} /></div>
         : view === "discovery"
           ? <div className="pane"><DiscoveryPane refresh={refresh} /></div>
           : <div className="pane"><DriversPane project={project} refresh={refresh} /></div>}
      </div>

      <footer className="status">
        <span>{project.rooms.length} rooms</span>
        <span>{project.devices.length} devices</span>
        <span>{project.drivers.length} drivers</span>
        <span>{project.automations.length} automations</span>
        <span style={{ marginLeft: "auto" }}>{error ? "reconnecting…" : "connected"}</span>
      </footer>
      {/* Dark to match the configurator; rich colours so a failure reads as one at a glance. */}
      <Toaster theme="dark" richColors position="bottom-right" closeButton />
    </div>
  );
}
