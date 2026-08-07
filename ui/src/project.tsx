import { useState } from "react";
import { useDialog } from "./dialog";
import { api, type Device, type Driver, type Project, type Room } from "./api";
import { SetupWizard } from "./setup";

/** The project scaffold: rooms down the left, everything in them beneath, and the drivers
 *  you can add on the right. Dragging a driver onto a room adds one of those there.
 *
 *  This replaces the old separate Rooms, Devices, Discovery and Classes pages — they were
 *  four views of one question ("what is in this house, and what else could be").
 */
export function ProjectPane({ project, refresh }: {
  project: Project; refresh: () => void;
}) {
  const dialog = useDialog();
  const [over, setOver] = useState<number | null>(null);
  const [wizard, setWizard] = useState<{ driver: Driver; room: string } | null>(null);
  const [selected, setSelected] = useState<number | null>(null);
  const [err, setErr] = useState<string | null>(null);

  const deviceFor = (id: number) => project.devices.find((d) => d.id === id);
  const roomOf = (d: Device) =>
    project.rooms.find((r) => d.bindings.some((b) => r.bindings.includes(b.id)));

  /** Devices whose bindings are not in any room yet. */
  const unplaced = project.devices.filter((d) => !roomOf(d));

  async function drop(room: Room, e: React.DragEvent) {
    e.preventDefault();
    setOver(null);
    setErr(null);
    const payload = e.dataTransfer.getData("text/plain");

    // Dragging an existing device moves it; dragging a driver adds a new one.
    if (payload.startsWith("device:")) {
      const id = Number(payload.slice(7));
      const r = await api.setDeviceRoom(id, room.title);
      if (r.error) setErr(r.error); else refresh();
      return;
    }
    const driver = project.drivers.find((d) => d.driver_id === payload);
    if (!driver) return;

    // A driver that lives behind a bridge cannot be added on its own.
    if (driver.parent) {
      const bridge = project.drivers.find((d) => d.driver_id === driver.parent);
      setErr(
        `${driver.name} lives behind a ${bridge?.name ?? driver.parent} — set that up and its ` +
        `devices come with it.`,
      );
      return;
    }
    setWizard({ driver, room: room.title });
  }

  if (wizard) {
    return (
      <SetupWizard
        driver={wizard.driver}
        room={wizard.room}
        project={project}
        onDone={() => { setWizard(null); refresh(); }}
        onCancel={() => setWizard(null)}
      />
    );
  }

  return (
    <div className="scaffold">
      <div>
        <div className="row between" style={{ marginBottom: 14 }}>
          <div>
            <h1>Project</h1>
            <p className="lede" style={{ marginBottom: 0 }}>
              Drag a driver onto a room to add one. Drag a device between rooms to move it.
            </p>
          </div>
          <button className="act" onClick={async () => {
            const title = await dialog.ask({
              title: "New room", placeholder: "Kitchen", confirmLabel: "Add",
            });
            if (title) { await api.addRoom(title); refresh(); }
          }}>Add room</button>
        </div>
        {err && <p className="err">{err}</p>}

        {project.rooms.length === 0 && (
          <div className="card"><p className="empty">No rooms yet. Add one to begin.</p></div>
        )}

        {project.rooms.map((room) => {
          const devices = project.devices.filter((d) => roomOf(d)?.id === room.id);
          return (
            <div key={room.id}
                 className={"room-drop" + (over === room.id ? " over" : "")}
                 onDragOver={(e) => { e.preventDefault(); setOver(room.id); }}
                 onDragLeave={() => setOver(null)}
                 onDrop={(e) => drop(room, e)}>
              <div className="room-head">
                <span className="room-title">{room.title}</span>
                {room.aliases.length > 0 && (
                  <span className="kind">{room.aliases.join(", ")}</span>
                )}
                <span className="spread kind">{devices.length}</span>
              </div>

              {devices.length === 0 ? (
                <p className="empty" style={{ margin: "6px 0 0", fontSize: 13 }}>
                  Drop a driver here.
                </p>
              ) : devices.map((d) => (
                <DeviceRow key={d.id} device={d} project={project}
                           selected={selected === d.id}
                           onSelect={() => setSelected(selected === d.id ? null : d.id)}
                           refresh={refresh} />
              ))}
            </div>
          );
        })}

        {unplaced.length > 0 && (
          <div className="room-drop" style={{ borderStyle: "dashed" }}>
            <div className="room-head">
              <span className="room-title">Not in a room</span>
              <span className="spread kind">{unplaced.length}</span>
            </div>
            {unplaced.map((d) => (
              <DeviceRow key={d.id} device={d} project={project}
                         selected={selected === d.id}
                         onSelect={() => setSelected(selected === d.id ? null : d.id)}
                         refresh={refresh} />
            ))}
          </div>
        )}
      </div>

      <aside>
        <h2 style={{ marginTop: 4 }}>Drivers</h2>
        <p style={{ color: "var(--dim)", fontSize: 12.5, margin: "0 0 12px" }}>
          Drag one onto a room.
        </p>
        {project.drivers.map((d) => (
          <div key={d.driver_id}
               className={"palette" + (d.parent ? " child" : "")}
               draggable={!d.parent}
               onDragStart={(e) => e.dataTransfer.setData("text/plain", d.driver_id)}
               title={d.parent ? `Lives behind ${d.parent}` : "Drag onto a room"}>
            <div className="palette-name">{d.name}</div>
            <div className="kind">
              {d.parent ? `behind ${d.parent.split(".").pop()}` : d.proxies.join(", ")}
              {d.devices > 0 && ` · ${d.devices} in use`}
            </div>
          </div>
        ))}
      </aside>
      {selected !== null && deviceFor(selected) && (
        <DeviceDetail device={deviceFor(selected)!} project={project}
                      onClose={() => setSelected(null)} refresh={refresh} />
      )}
    </div>
  );
}

function DeviceRow({ device, project, selected, onSelect, refresh }: {
  device: Device; project: Project; selected: boolean;
  onSelect: () => void; refresh: () => void;
}) {
  const live = device.bindings.some((b) => b.state !== "off" && b.state !== "—");
  const bridge = device.parent ? project.devices.find((d) => d.id === device.parent) : null;
  return (
    <div className={"device-row" + (selected ? " sel" : "")}
         draggable
         onDragStart={(e) => e.dataTransfer.setData("text/plain", `device:${device.id}`)}
         onClick={onSelect}>
      <span className={"dot" + (live ? " on" : "")} />
      <span style={{ flex: 1 }}>
        {device.name}
        {bridge && <span className="kind"> · behind {bridge.name}</span>}
        {device.children.length > 0 && (
          <span className="kind"> · {device.children.length} behind it</span>
        )}
      </span>
      <span className="kind">
        {device.bindings.map((b) => b.state).filter((s) => s !== "—").join(" · ")}
      </span>
      <button className="act danger" style={{ padding: "2px 8px", fontSize: 12 }}
              onClick={async (e) => {
                e.stopPropagation();
                const r = await api.removeDevice(device.id);
                if (r.error) alert(r.error); else refresh();
              }}>Remove</button>
    </div>
  );
}

function DeviceDetail({ device, project, onClose, refresh }: {
  device: Device; project: Project; onClose: () => void; refresh: () => void;
}) {
  const driver = project.drivers.find((d) => d.driver_id === device.driver_id);
  const own = Object.keys(device.properties);
  const inheritedOnly = Object.entries(device.inherited).filter(([k]) => !own.includes(k));

  return (
    <div className="detail">
      <div className="row between">
        <h3 style={{ margin: 0 }}>{device.name}</h3>
        <button className="act" onClick={onClose}>Close</button>
      </div>
      <p className="mono" style={{ color: "var(--dim)", fontSize: 12 }}>{device.driver_id}</p>

      <h2 style={{ marginTop: 16 }}>Controls</h2>
      {device.bindings.map((b) => (
        <div key={b.id} className="row" style={{ marginBottom: 5 }}>
          <span style={{ flex: 1 }}>{b.name}</span>
          <span className="tag">{b.kind}</span>
          <span className="kind">{b.state}</span>
        </div>
      ))}

      {own.length > 0 && (
        <>
          <h2 style={{ marginTop: 16 }}>Settings</h2>
          {own.map((k) => (
            <div key={k} className="row" style={{ marginBottom: 4 }}>
              <span style={{ flex: 1 }}>{k}</span>
              <span className="mono kind">
                {/password|token|key/i.test(k) ? "••••••" : JSON.stringify(device.properties[k])}
              </span>
            </div>
          ))}
        </>
      )}

      {inheritedOnly.length > 0 && (
        <>
          <h2 style={{ marginTop: 16 }}>From its bridge</h2>
          <p style={{ color: "var(--dim)", fontSize: 12, margin: "0 0 8px" }}>
            Held once on the bridge. Change it there and everything behind it follows.
          </p>
          {inheritedOnly.map(([k, v]) => (
            <div key={k} className="row" style={{ marginBottom: 4 }}>
              <span style={{ flex: 1 }}>{k}</span>
              <span className="mono kind">
                {/password|token|key/i.test(k) ? "••••••" : JSON.stringify(v)}
              </span>
            </div>
          ))}
        </>
      )}

      {driver?.parent && !device.parent && (
        <p className="err" style={{ marginTop: 14 }}>
          This device has no bridge, so it cannot reach anything.
        </p>
      )}
      <div className="row" style={{ marginTop: 16 }}>
        <button className="act danger" onClick={async () => {
          const r = await api.removeDevice(device.id);
          if (r.error) alert(r.error); else { onClose(); refresh(); }
        }}>Remove device</button>
      </div>
    </div>
  );
}
