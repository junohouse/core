import { useCallback, useEffect, useState } from "react";
import { api, type Project } from "./api";
import { AutomationsPane } from "./automations";
import { Toaster } from "sonner";
import { DropZone } from "./dropzone";
import { Dialogs } from "./dialog";
import { SystemDesign } from "./composer";
import logo from "./juno-logo.svg";

// Drivers and Discovery both live in the System Design panel now: choosing a driver
// and finding the hardware it drives are the same job, and were two tabs away from
// each other and from the room you were putting it in.
type View = "design" | "automations";

const VIEWS: { id: View; label: string }[] = [
  { id: "design", label: "System Design" },
  { id: "automations", label: "Automations" },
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
    <Dialogs>
    <div className="app">
      <div className="tabs">
        <img className="brand-logo" src={logo} alt="Juno" />
        {VIEWS.map((v) => (
          <button key={v.id} className={view === v.id ? "on" : ""}
                  onClick={() => setView(v.id)}>
            {v.label}
            {v.id === "automations" && project.automations.length > 0 &&
              ` (${project.automations.length})`}
          </button>
        ))}
        <span className="grow" />
      </div>

      <div className="work">
        {view === "design"
          ? <SystemDesign project={project} refresh={refresh} />
          : <div className="pane"><AutomationsPane project={project} refresh={refresh} /></div>}
      </div>

      <footer className="status">
        <span>{project.rooms.length} rooms</span>
        <span>{project.devices.length} devices</span>
        <span>{project.drivers.length} drivers</span>
        <span>{project.automations.length} automations</span>
        <span style={{ marginLeft: "auto" }}>{error ? "reconnecting…" : "connected"}</span>
      </footer>
      <DropZone refresh={refresh} />
      {/* Dark to match the configurator; rich colours so a failure reads as one at a glance. */}
      <Toaster theme="dark" richColors position="bottom-right" closeButton />
    </div>
    </Dialogs>
  );
}
