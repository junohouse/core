import { useState } from "react";
import { api, type Command, type Device, type Driver, type Project, type Room } from "./api";

type Refresh = () => void;

/** A form built from what the driver's manifest actually declares. */
export function DevicePane({ device, project, refresh }: {
  device: Device; project: Project; refresh: Refresh;
}) {
  const [busy, setBusy] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const driver = project.drivers.find((d) => d.driver_id === device.driver_id);

  async function run(binding: number, command: string, args: Record<string, unknown> = {}) {
    setBusy(command); setErr(null);
    try {
      const r = await api.call("device_command", { device: String(binding), command, args });
      if (r.error) setErr(String(r.error));
      refresh();
    } catch (e) { setErr(String(e)); } finally { setBusy(null); }
  }

  return (
    <>
      <h1>{device.name}</h1>
      <p className="lede">
        {driver?.name ?? device.driver_id}
        {driver && <> · v{driver.version} · <span className="tag">{driver.origin}</span></>}
      </p>
      {err && <p className="err">{err}</p>}

      {device.bindings.map((b) => (
        <div className="card" key={b.id}>
          <h3>
            <span className={"dot" + (b.state !== "off" && b.state !== "—" ? " on" : "")} />
            {b.name}
            <span className="tag">{b.kind}</span>
            <span className="spread mono">{b.state}</span>
          </h3>
          <p style={{ marginBottom: 10 }}>
            {b.room ? `in ${b.room}` : "not assigned to a room"} · binding {b.id}
          </p>
          {/* Only commands this device actually supports appear — the same resolved
              contract the assistant is shown. A command taking no arguments is a button; one
              that takes some gets a field, because guessing its values would be worse. */}
          <div className="row">
            {b.commands.filter((c) => !c.signature.includes("(")).map((c) => (
              <button className="act" key={c.name} disabled={busy === c.name}
                      onClick={() => run(b.id, c.name)}>
                {c.name}
              </button>
            ))}
          </div>
          {b.commands.some((c) => c.signature.includes("(")) && (
            <div style={{ marginTop: 12 }}>
              {b.commands.filter((c) => c.signature.includes("(")).map((c) => (
                <Parameterised key={c.name} command={c} busy={busy === c.name}
                               onRun={(args) => run(b.id, c.name, args)} />
              ))}
            </div>
          )}
        </div>
      ))}

      {Object.keys(device.properties).length > 0 && (
        <div className="card">
          <h3>Properties</h3>
          <table>
            <tbody>
              {Object.entries(device.properties).map(([k, v]) => (
                <tr key={k}>
                  <td style={{ width: 200 }}>{k}</td>
                  <td className="mono">
                    {/* Secrets are stored encrypted and never returned; do not print them. */}
                    {/password|token|key/i.test(k) ? "••••••••" : JSON.stringify(v)}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </>
  );
}

/** One row per command that needs arguments: its signature, a value, and Run. */
function Parameterised({ command, busy, onRun }: {
  command: Command; busy: boolean; onRun: (args: Record<string, unknown>) => void;
}) {
  const [raw, setRaw] = useState("");
  const inside = command.signature.slice(
    command.signature.indexOf("(") + 1, command.signature.lastIndexOf(")"),
  );
  // The first parameter is the one people mean; the rest are usually optional.
  const first = inside.split(",")[0] ?? "";
  const key = first.split("=")[0].replace("?", "").trim();

  return (
    <div className="row" style={{ marginBottom: 7 }}>
      <span className="mono" style={{ minWidth: 240, color: "var(--dim)" }}>
        {command.signature}
      </span>
      <input style={{ width: 110 }} value={raw} placeholder={key}
             onChange={(e) => setRaw(e.target.value)} />
      <button className="act" disabled={busy || raw === ""}
              onClick={() => {
                // Numbers stay numbers: the contract's ranges are numeric, and a string
                // would be refused by the same gate a voice command crosses.
                const n = Number(raw);
                onRun({ [key]: raw !== "" && !Number.isNaN(n) ? n : raw });
              }}>
        Run
      </button>
    </div>
  );
}

export function RoomPane({ room, project }: { room: Room; project: Project }) {
  const bindings = project.devices.flatMap((d) => d.bindings).filter((b) => room.bindings.includes(b.id));
  return (
    <>
      <h1>{room.title}</h1>
      <p className="lede">
        {room.floor && <>{room.floor} · </>}
        {room.aliases.length > 0 ? `also called ${room.aliases.join(", ")}` : "no aliases"}
      </p>

      <div className="card">
        <h3>Context</h3>
        <p>{room.description || <span className="empty">Nothing written yet.</span>}</p>
        {room.notes.length > 0 && (
          <ul style={{ margin: "8px 0 0", paddingLeft: 18, color: "var(--dim)" }}>
            {room.notes.map((n, i) => <li key={i}>{n}</li>)}
          </ul>
        )}
        <p style={{ marginTop: 10, fontSize: 12 }}>
          This is what makes "turn on the reading light" resolve without anyone learning a
          device name — it goes into the assistant's context for this room.
        </p>
      </div>

      <div className="card">
        <h3>Devices <span className="tag">{bindings.length}</span></h3>
        {bindings.length === 0 ? <p className="empty">Nothing in here yet.</p> : (
          <table>
            <thead><tr><th>Name</th><th>Class</th><th>State</th></tr></thead>
            <tbody>
              {bindings.map((b) => (
                <tr key={b.id}>
                  <td>{b.name}</td><td className="mono">{b.kind}</td><td className="mono">{b.state}</td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
    </>
  );
}

export function DriversPane({ project, refresh }: { project: Project; refresh: Refresh }) {
  const [path, setPath] = useState("");
  const [msg, setMsg] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);

  async function install() {
    setErr(null); setMsg(null);
    try {
      const r = await api.installDriver(path.trim());
      if (r.error) setErr(String(r.error));
      else { setMsg(`Installed ${r.driver_id}`); setPath(""); refresh(); }
    } catch (e) { setErr(String(e)); }
  }

  async function remove(id: string) {
    setErr(null); setMsg(null);
    const r = await api.removeDriver(id);
    if (r.error) setErr(String(r.error)); else refresh();
  }

  return (
    <>
      <h1>Drivers</h1>
      <p className="lede">
        Every driver this controller can use. Each is its own compiled file, installed at
        runtime — adding one does not rebuild the core.
      </p>

      <div className="card">
        <h3>Install a package</h3>
        <p style={{ marginBottom: 10 }}>
          Path to a <code>.junodrv</code> on the controller. Certified drivers come from the
          registry; anything you install here is marked third-party and never auto-updated.
        </p>
        <div className="row">
          <input style={{ flex: 1, minWidth: 320 }} placeholder="/path/to/driver.junodrv"
                 value={path} onChange={(e) => setPath(e.target.value)} />
          <button className="act primary" onClick={install} disabled={!path.trim()}>Install</button>
        </div>
        {msg && <p style={{ marginTop: 8, color: "var(--on)" }}>{msg}</p>}
        {err && <p className="err" style={{ marginTop: 8 }}>{err}</p>}
      </div>

      {project.drivers.map((d: Driver) => (
        <div className="card" key={d.driver_id}>
          <h3>
            {d.name}
            <span className={"tag " + (d.origin === "built-in" ? "" : "accent")}>{d.origin}</span>
            <span className="spread">
              <button className="act danger" disabled={d.devices > 0}
                      title={d.devices > 0 ? "devices still use this" : "remove"}
                      onClick={() => remove(d.driver_id)}>Remove</button>
            </span>
          </h3>
          <p className="mono">{d.driver_id} · v{d.version} · {d.runtime}</p>
          <p style={{ marginTop: 6 }}>
            Provides {d.proxies.join(", ")} · {d.devices} device{d.devices === 1 ? "" : "s"}
          </p>
        </div>
      ))}
    </>
  );
}
