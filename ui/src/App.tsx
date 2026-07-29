import { useCallback, useEffect, useState } from "react";
import { api, type Project } from "./api";
import {
  AutomationsPane, DevicePane, DiscoveryPane, DriversPane, ProxiesPane, RoomPane,
} from "./panes";

type Section = "rooms" | "devices" | "drivers" | "automations" | "discovery" | "classes";

const SECTIONS: { id: Section; icon: string; label: string }[] = [
  { id: "rooms", icon: "▤", label: "Rooms" },
  { id: "devices", icon: "◈", label: "Devices" },
  { id: "discovery", icon: "◎", label: "Discovery" },
  { id: "automations", icon: "⚡", label: "Automations" },
  { id: "drivers", icon: "⬗", label: "Drivers" },
  { id: "classes", icon: "☰", label: "Device classes" },
];

export default function App() {
  const [project, setProject] = useState<Project | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [section, setSection] = useState<Section>("rooms");
  const [selected, setSelected] = useState<number | null>(null);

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
    // The controller is the source of truth and other things change it — a voice command, a
    // rule firing, someone touching a wall switch. Polling keeps this honest without a
    // websocket to reconnect.
    const t = setInterval(refresh, 1000);
    return () => clearInterval(t);
  }, [refresh]);

  if (error && !project) {
    return (
      <div className="pane">
        <h1>Controller unreachable</h1>
        <p className="lede">{error}</p>
        <p className="mono">cargo run --bin juno-demo -- --serve 127.0.0.1:7420 --empty</p>
      </div>
    );
  }
  if (!project) return <div className="pane"><p className="empty">Loading…</p></div>;

  const device = project.devices.find((d) => d.id === selected);
  const room = project.rooms.find((r) => r.id === selected);

  return (
    <div className="shell">
      <nav className="activity">
        {SECTIONS.map((s) => {
          const badge =
            s.id === "discovery" ? project.discovered.length :
            s.id === "automations" ? project.automations.length : 0;
          return (
            <button key={s.id} title={s.label} className={section === s.id ? "on" : ""}
                    onClick={() => { setSection(s.id); setSelected(null); }}>
              {s.icon}
              {badge > 0 && <span className="count">{badge}</span>}
            </button>
          );
        })}
      </nav>

      <aside className="tree">
        <Tree project={project} section={section} selected={selected}
              onSelect={setSelected} refresh={refresh} />
      </aside>

      <main className="pane">
        {section === "drivers" ? <DriversPane project={project} refresh={refresh} />
         : section === "discovery" ? <DiscoveryPane project={project} refresh={refresh} />
         : section === "automations" ? <AutomationsPane project={project} refresh={refresh} />
         : section === "classes" ? <ProxiesPane project={project} />
         : device ? <DevicePane device={device} project={project} refresh={refresh} />
         : room ? <RoomPane room={room} project={project} />
         : <Welcome project={project} />}
      </main>

      <footer className="status">
        <span>{project.rooms.length} rooms</span>
        <span>{project.devices.length} devices</span>
        <span>{project.drivers.length} drivers</span>
        <span>{project.automations.length} automations</span>
        {project.discovered.length > 0 && (
          <span style={{ color: "var(--accent)" }}>{project.discovered.length} found</span>
        )}
        <span style={{ marginLeft: "auto" }}>{error ? "reconnecting…" : "connected"}</span>
      </footer>
    </div>
  );
}

function Tree({ project, section, selected, onSelect, refresh }: {
  project: Project; section: Section; selected: number | null;
  onSelect: (id: number) => void; refresh: () => void;
}) {
  if (section === "rooms") {
    return (
      <>
        <h2>
          Rooms
          <button title="Add a room" onClick={async () => {
            const title = prompt("Room name");
            if (title) { await api.addRoom(title); refresh(); }
          }}>+</button>
        </h2>
        {project.rooms.map((r) => (
          <div key={r.id} className={"node" + (selected === r.id ? " sel" : "")}
               onClick={() => onSelect(r.id)}>
            <span>{r.title}</span>
            <span className="sub">{r.bindings.length}</span>
          </div>
        ))}
        {project.rooms.length === 0 && <p className="empty" style={{ padding: "0 14px" }}>No rooms yet.</p>}
      </>
    );
  }

  if (section === "devices") {
    // Grouped by driver, because "which of these are Hue?" is the question you actually ask.
    const byDriver = [...new Set(project.devices.map((d) => d.driver_id))].sort();
    return (
      <>
        <h2>Devices</h2>
        {byDriver.map((id) => (
          <div key={id}>
            <div className="group">{project.drivers.find((x) => x.driver_id === id)?.name ?? id}</div>
            {project.devices.filter((d) => d.driver_id === id).map((d) => {
              const live = d.bindings.some((b) => b.state !== "off" && b.state !== "—");
              return (
                <div key={d.id} className={"node" + (selected === d.id ? " sel" : "")}
                     onClick={() => onSelect(d.id)}>
                  <span className={"dot" + (live ? " on" : "")} />
                  <span>{d.name}</span>
                  <span className="sub">{d.bindings[0]?.room ?? "—"}</span>
                </div>
              );
            })}
          </div>
        ))}
        {project.devices.length === 0 && (
          <p className="empty" style={{ padding: "0 14px" }}>Nothing set up. Try Discovery.</p>
        )}
      </>
    );
  }

  const items =
    section === "drivers" ? project.drivers.map((d) => d.name) :
    section === "discovery" ? project.discovered.map((d) => d.found) :
    section === "automations" ? project.automations.map((a) => a.name) :
    project.proxies.map((p) => p.name);

  return (
    <>
      <h2>{section}</h2>
      {items.map((label, i) => <div className="node" key={i}><span>{label}</span></div>)}
      {items.length === 0 && <p className="empty" style={{ padding: "0 14px" }}>Nothing here yet.</p>}
    </>
  );
}

function Welcome({ project }: { project: Project }) {
  return (
    <>
      <h1>Juno</h1>
      <p className="lede">
        {project.devices.length === 0
          ? "Nothing is set up yet. Open Discovery to adopt what is on the network — or just ask Juno to find your devices."
          : "Pick a room or a device on the left."}
      </p>
      <div className="card">
        <h3>How this fits together</h3>
        <p>
          Every driver bends to a device <em>class</em>, so the controller knows what a light
          is regardless of vendor. That is what lets a keypad, an automation, and the
          assistant all speak one vocabulary — and why a command a device cannot honour
          simply does not appear.
        </p>
      </div>
    </>
  );
}
