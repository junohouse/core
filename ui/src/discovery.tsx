import { useEffect, useRef, useState } from "react";
import { toast } from "sonner";
import { api, type DriverCandidate, type Sighting } from "./api";

/** Kilobytes, so "how big is this download" is answerable at a glance. */
function size(bytes: number): string {
  return bytes >= 1024 * 1024
    ? `${(bytes / 1024 / 1024).toFixed(1)} MB`
    : `${Math.round(bytes / 1024)} KB`;
}

/** What is on the network, and what could drive it.
 *
 * The pane a controller out of the box should open on. It lists what answered — including
 * devices whose driver is *not installed*, because the match runs against the registry index
 * rather than against what happens to be loaded. Without that, a new controller shows an empty
 * screen and a catalog to go shopping in.
 *
 * Looking never installs. A broadcast on a network is not consent to fetch and load code, so
 * every row says what it *would* install — which driver, which version, how big, and from
 * which repo — and waits to be asked.
 */
export function DiscoveryPanel({
  refresh,
  onAdd,
  addresses,
}: {
  refresh: () => void;
  /** Addresses already in the project, so a thing that is here is not offered again. */
  addresses?: Set<string>;
  /** Start the driver's own setup flow for something found here. Absent means the panel is
   *  being shown somewhere that cannot open a wizard, and it falls back to saying where to go. */
  onAdd?: (driverId: string) => void;
}) {
  const [found, setFound] = useState<Sighting[] | null>(null);
  const [scanning, setScanning] = useState(false);
  const [beta, setBeta] = useState(false);
  const [installing, setInstalling] = useState<string | null>(null);
  const [msg, setMsg] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [shown, setShown] = useState<Set<string>>(new Set());

  const [age, setAge] = useState<number | null>(null);
  const polling = useRef<number | null>(null);

  // Read whatever the controller already knows, and keep reading while a scan is running.
  // The scan happens on the controller's own thread — asking never waits on the network, so
  // this pane draws immediately whether or not anything has been found yet.
  async function read() {
    try {
      const r = await api.discover(beta ? "beta" : "stable");
      setFound(r.found);
      setScanning(r.scanning);
      setAge(r.age_secs);
      return r.scanning;
    } catch (e) {
      setErr(String(e));
      setScanning(false);
      return false;
    }
  }

  useEffect(() => {
    let live = true;
    const tick = async () => {
      const busy = await read();
      if (!live) return;
      // Only poll while something is happening. A finished scan is a static answer, and
      // polling it forever would be a request a second for nothing.
      polling.current = window.setTimeout(tick, busy ? 1000 : 15000);
    };
    tick();
    return () => {
      live = false;
      if (polling.current) window.clearTimeout(polling.current);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [beta]);

  async function scan() {
    setErr(null); setMsg(null);
    try {
      await api.rescan(beta ? "beta" : "stable");
      setScanning(true);
      read();
    } catch (e) {
      setErr(String(e));
    }
  }

  // Confirmed once, with the driver named. The survey is the only place the provenance of a
  // download is visible before it happens, so the answer to "install this?" has to carry it.
  async function install(c: DriverCandidate) {
    setErr(null); setMsg(null); setInstalling(c.driver_id);
    try {
      const r = await api.installFromRegistry(c.driver_id, beta ? "beta" : "stable");
      if (r.error) toast.error(`${c.name}: ${r.error}`);
      else {
        toast.success(`Installed ${(r.installed ?? [c.driver_id]).join(", ")}`);
        refresh();
        await read();
      }
    } catch (e) {
      setErr(String(e));
    } finally {
      setInstalling(null);
    }
  }

  return (
    <>
      <div className="card">
        <div className="row">
          <button className="act primary" onClick={scan} disabled={scanning}>
            {scanning ? "Listening…" : found ? "Scan again" : "Scan the network"}
          </button>
          {age !== null && !scanning && (
            <span style={{ opacity: 0.6 }}>
              last looked {age < 60 ? `${age}s` : `${Math.round(age / 60)}m`} ago
            </span>
          )}
          <label className="row" style={{ gap: 6 }}>
            <input type="checkbox" checked={beta} onChange={(e) => setBeta(e.target.checked)} />
            Include beta builds
          </label>
        </div>
        {msg && <p style={{ marginTop: 8, color: "var(--on)" }}>{msg}</p>}
        {err && <p className="err" style={{ marginTop: 8 }}>{err}</p>}
      </div>


      {found?.map((s) => {
        const key = `${s.address}/${s.via}`;
        return (
          <div className="card" key={key}>
            <h3>
              <span>{s.name}</span>
              <span className="tag">{s.via}</span>
              {s.installed && <span className="tag accent">driver installed</span>}
            </h3>
            <p className="mono">
              {s.address}
              {s.service && ` · ${s.service}`}
            </p>

            {s.installed && (
              <div className="row" style={{ marginTop: 8, gap: 8, flexWrap: "wrap" }}>
                <span style={{ flex: 1, minWidth: 180 }}>
                  Driven by <code>{s.installed}</code>.
                  {addresses?.has(s.address) && " Already added."}
                </span>
                {/* Finding a thing and adding it are one intention, so they are one click.
                    Telling somebody who just found a bridge to go and look for it again in
                    another pane is asking them to do the search twice. */}
                {onAdd && !addresses?.has(s.address) ? (
                  <button className="act primary" onClick={() => onAdd(s.installed!)}>
                    Add it
                  </button>
                ) : addresses?.has(s.address) ? null : (
                  <span className="mono">Add it from its room, or from Drivers.</span>
                )}
              </div>
            )}

            {!s.installed && s.candidates.length > 0 && (
              <div style={{ marginTop: 10 }}>
                {s.candidates.map((c) => (
                  <div className="row" key={c.driver_id} style={{ marginBottom: 6 }}>
                    <span style={{ flex: 1, minWidth: 240 }}>
                      <strong>{c.name}</strong>{" "}
                      <span className="mono">
                        {c.driver_id} · v{c.version} · {size(c.size)}
                      </span>
                      <br />
                      {/* The provenance behind the Certified badge, shown before the download
                          rather than after it. */}
                      <span className="mono">{c.repo}</span>
                    </span>
                    <button
                      className="act primary"
                      disabled={installing !== null}
                      onClick={() => install(c)}
                    >
                      {installing === c.driver_id ? "Installing…" : "Install driver"}
                    </button>
                  </div>
                ))}
              </div>
            )}

            {!s.installed && s.candidates.length === 0 && (
              <p style={{ marginTop: 6 }}>
                No certified driver claims this yet.
                {s.announced && (
                  <>
                    {" "}
                    <button
                      className="act"
                      onClick={() =>
                        setShown((prev) => {
                          const next = new Set(prev);
                          next.has(key) ? next.delete(key) : next.add(key);
                          return next;
                        })
                      }
                    >
                      {shown.has(key) ? "Hide" : "What it announced"}
                    </button>
                  </>
                )}
              </p>
            )}

            {/* The fields a `[[discovery.sddp]]` rule matches on. Here so writing one is
                reading this table rather than running a packet capture. */}
            {shown.has(key) && s.announced && (
              <table style={{ marginTop: 8, fontSize: "0.9em" }}>
                <tbody>
                  {Object.entries(s.announced).map(([k, v]) => (
                    <tr key={k}>
                      <td className="mono" style={{ paddingRight: 12, opacity: 0.7 }}>{k}</td>
                      <td className="mono">{v}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </div>
        );
      })}
    </>
  );
}
