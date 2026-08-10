import { useCallback, useEffect, useState } from "react";
import { Toaster } from "sonner";
import { api, type Project } from "./api";
import { heldPreview } from "./lib/scene";
import { useHouseEvents } from "./lib/ui";
import { Dialogs } from "./components/Dialogs";
import { PackageDropZone } from "./components/PackageDropZone";
import { SystemDesign } from "./pages/design/SystemDesign";
import { AutomationsPage } from "./pages/automations/AutomationsPage";
import { WorldModelPage } from "./pages/world/WorldModelPage";
import { LogsPage } from "./pages/logs/LogsPage";
import { FloorplanPage } from "./pages/plan/FloorplanPage";
import logo from "./juno-logo.svg";

// Drivers and Discovery both live in the System Design panel now: choosing a driver
// and finding the hardware it drives are the same job, and were two tabs away from
// each other and from the room you were putting it in.
type View = "design" | "world" | "plan" | "automations" | "logs";

const VIEWS: { id: View; label: string }[] = [
  { id: "design", label: "System Design" },
  { id: "world", label: "World Model" },
  { id: "plan", label: "Floorplan" },
  { id: "automations", label: "Automations" },
  { id: "logs", label: "Logs" },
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

  // Load once, then let the controller's event stream drive every subsequent status update.
  // A Zigbee sensor report follows its access point's pushed frame through core to this stream;
  // there is intentionally no interval fetch here.
  useEffect(() => { void refresh(); }, [refresh]);
  useHouseEvents(refresh);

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

      {/* System Design and the Floorplan fill `.work` themselves — it is
          `flex:1; min-height:0; overflow:hidden` and both are a full-height layout with their own
          panels. Automations is a document, so it gets the scrolling `.pane` the two states
          above use. */}
      <div className="work">
        {view === "design"
          ? <SystemDesign project={project} refresh={refresh} />
          : view === "world"
          ? <WorldModelPage project={project} />
          : view === "plan"
          ? <FloorplanPage project={project} />
          : view === "automations"
            ? <div className="pane"><AutomationsPage project={project} refresh={refresh} /></div>
            : <LogsPage project={project} />}
      </div>

      <footer className="status">
        {/* The lighting layer's **Try it** moves the real house, and its **Put it back** is on a
            page that is not mounted from anywhere else in this app. The snapshot survives the tab
            change — it is held in `lib/scene.ts`, not in the page — but a house left showing a
            preview while somebody wires up a driver two tabs away has to say so somewhere that is
            always on screen. Read on every render, which the two-second poll makes plentiful;
            module state does not notify and does not need to for a line that appears within one
            poll of the button being pressed. */}
        {heldPreview() && view !== "plan" && (
          <button className="status-warn" onClick={() => setView("plan")}>
            The lights are showing a preview — put it back
          </button>
        )}
        <span>{project.rooms.length} rooms</span>
        <span>{project.devices.length} devices</span>
        <span>{project.drivers.length} drivers</span>
        <span>{project.automations.length} automations</span>
        <span style={{ marginLeft: "auto" }}>{error ? "reconnecting…" : "connected"}</span>
      </footer>
      <PackageDropZone refresh={refresh} />
      {/* Dark to match the configurator; rich colours so a failure reads as one at a glance. */}
      <Toaster theme="dark" richColors position="bottom-right" closeButton />
    </div>
    </Dialogs>
  );
}
