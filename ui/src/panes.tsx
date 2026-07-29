import { useState } from "react";
import { api, type Automation, type Command, type Device, type Driver, type Project, type Room } from "./api";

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

export function AutomationsPane({ project, refresh }: { project: Project; refresh: Refresh }) {
  const [err, setErr] = useState<string | null>(null);
  const [building, setBuilding] = useState(false);

  async function remove(a: Automation) {
    const r = await api.call("delete_automation", { automation: String(a.id) });
    if (r.error) setErr(String(r.error)); else refresh();
  }

  return (
    <>
      <div className="row between">
        <div>
          <h1>Automations</h1>
          <p className="lede" style={{ marginBottom: 0 }}>
            One format for this editor, the assistant, and a text file. Every action is checked
            against the same device contracts, so a rule that cannot run cannot be saved.
          </p>
        </div>
        <button className="act primary" onClick={() => setBuilding(!building)}>
          {building ? "Cancel" : "New rule"}
        </button>
      </div>
      {err && <p className="err">{err}</p>}

      {building && (
        <Builder project={project}
                 onSaved={() => { setBuilding(false); refresh(); }}
                 onError={setErr} />
      )}

      <div style={{ marginTop: 18 }}>
        {project.automations.length === 0 && !building ? (
          <div className="card">
            <p className="empty">No rules yet.</p>
            <p style={{ marginTop: 8 }}>
              Build one above, or ask Juno:{" "}
              <em>"when the bedroom sensor sees motion, turn on the bedside lamp"</em>
            </p>
          </div>
        ) : project.automations.map((a) => (
          <div className="card" key={a.id}>
            <h3>
              {a.name}
              <span className={"tag " + (a.enabled ? "on" : "")}>{a.enabled ? "on" : "off"}</span>
              {a.created_by && <span className="tag">{a.created_by}</span>}
              <span className="spread">
                <button className="act danger" onClick={() => remove(a)}>Delete</button>
              </span>
            </h3>
            <p>{a.summary}</p>
            <p style={{ marginTop: 6, fontSize: 12 }}>
              ran {a.runs}×{a.last_run ? ` · last ${a.last_run}` : ""}
            </p>
          </div>
        ))}
      </div>
    </>
  );
}

/** Build a rule by hand. Produces exactly what the assistant produces — same tool, same
 *  validation — so the two can never drift into writing different things. */
function Builder({ project, onSaved, onError }: {
  project: Project; onSaved: () => void; onError: (e: string | null) => void;
}) {
  const bindings = project.devices.flatMap((d) => d.bindings);
  const triggers = bindings.filter((b) =>
    ["sensor", "contact", "light", "switch", "lock"].includes(b.kind));
  const actionable = bindings.filter((b) => b.commands.length > 0);

  const [name, setName] = useState("");
  const [when, setWhen] = useState(triggers[0]?.name ?? "");
  const [becomes, setBecomes] = useState("true");
  const [target, setTarget] = useState(actionable[0]?.name ?? "");
  const [command, setCommand] = useState("");
  const [arg, setArg] = useState("");
  const [between, setBetween] = useState(false);
  const [after, setAfter] = useState("22:00");
  const [before, setBefore] = useState("06:00");
  const [busy, setBusy] = useState(false);

  const targetBinding = actionable.find((b) => b.name === target);
  // Only offer what this device can actually do — the same resolved contract everything else
  // is held to.
  const commands = targetBinding?.commands ?? [];
  const chosen = commands.find((c) => c.name === command) ?? commands[0];
  const needsArg = chosen?.signature.includes("(") ?? false;
  const argName = needsArg
    ? chosen!.signature.slice(chosen!.signature.indexOf("(") + 1).split(/[,)=]/)[0]
    : "";

  async function save() {
    onError(null);
    setBusy(true);
    try {
      const action: Record<string, unknown> = { device: target, command: chosen?.name };
      if (needsArg && arg !== "") {
        const n = Number(arg);
        action.args = { [argName]: Number.isNaN(n) ? arg : n };
      }
      const spec: Record<string, unknown> = {
        name: name || `${when} → ${target}`,
        when_device: when,
        when_becomes: becomes === "true" ? true : becomes === "false" ? false : becomes,
        then: [action],
      };
      if (between) spec.only_between = [after, before];

      const r = await api.call("create_automation", spec);
      if (r.error) onError(String(r.error)); else onSaved();
    } catch (e) { onError(String(e)); } finally { setBusy(false); }
  }

  if (triggers.length === 0 || actionable.length === 0) {
    return (
      <div className="card">
        <p className="empty">
          A rule needs something to watch and something to act on. Add a device first.
        </p>
      </div>
    );
  }

  return (
    <div className="card">
      <h3>New rule</h3>
      <div className="field">
        <label>Name</label>
        <input style={{ width: 320, maxWidth: "100%" }} value={name}
               placeholder="Motion light" onChange={(e) => setName(e.target.value)} />
      </div>

      <div className="row" style={{ alignItems: "flex-end" }}>
        <div className="field" style={{ marginBottom: 0 }}>
          <label>When</label>
          <select value={when} onChange={(e) => setWhen(e.target.value)}>
            {triggers.map((b) => <option key={b.id} value={b.name}>{b.name}</option>)}
          </select>
        </div>
        <div className="field" style={{ marginBottom: 0 }}>
          <label>Becomes</label>
          <select value={becomes} onChange={(e) => setBecomes(e.target.value)}>
            <option value="true">detected / on</option>
            <option value="false">clear / off</option>
          </select>
        </div>
      </div>

      <div className="row" style={{ alignItems: "flex-end", marginTop: 12 }}>
        <div className="field" style={{ marginBottom: 0 }}>
          <label>Then</label>
          <select value={target} onChange={(e) => { setTarget(e.target.value); setCommand(""); }}>
            {actionable.map((b) => <option key={b.id} value={b.name}>{b.name}</option>)}
          </select>
        </div>
        <div className="field" style={{ marginBottom: 0 }}>
          <label>Do</label>
          <select value={chosen?.name ?? ""} onChange={(e) => setCommand(e.target.value)}>
            {commands.map((c) => <option key={c.name} value={c.name}>{c.name}</option>)}
          </select>
        </div>
        {needsArg && (
          <div className="field" style={{ marginBottom: 0 }}>
            <label>{argName}</label>
            <input style={{ width: 110 }} value={arg} placeholder={argName}
                   onChange={(e) => setArg(e.target.value)} />
          </div>
        )}
      </div>
      {needsArg && (
        <p style={{ color: "var(--dim)", fontSize: 12, marginTop: 6 }}>
          {chosen?.signature}
        </p>
      )}

      <div className="row" style={{ marginTop: 14, alignItems: "center" }}>
        <label style={{ margin: 0, textTransform: "none", letterSpacing: 0 }}>
          <input type="checkbox" checked={between}
                 onChange={(e) => setBetween(e.target.checked)} /> Only between
        </label>
        {between && (
          <>
            <input style={{ width: 80 }} value={after} onChange={(e) => setAfter(e.target.value)} />
            <span style={{ color: "var(--dim)" }}>and</span>
            <input style={{ width: 80 }} value={before} onChange={(e) => setBefore(e.target.value)} />
          </>
        )}
      </div>

      <div className="row" style={{ marginTop: 16 }}>
        <button className="act primary" disabled={busy} onClick={save}>Save rule</button>
      </div>
    </div>
  );
}

