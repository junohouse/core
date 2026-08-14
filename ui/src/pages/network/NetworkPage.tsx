import { useCallback, useEffect, useState } from "react";
import { Cpu, ExternalLink, Radar, SquareTerminal, Trash2 } from "lucide-react";
import { api, type Agents, type Sighted, type SystemStats } from "../../api";
import { ago, bytes, offers, uptime } from "../../lib/units.network.ts";
import { DeviceTerminal } from "./DeviceTerminal";

/** What is on this network, and what the controller itself is doing.
 *
 *  Neither is core's own work. Both come from optional services beside it — `netmon` sweeps the
 *  network and `sysmon` reads a box — which core finds over mDNS and forwards to. So everything
 *  here is an ordinary call to the controller, and this file never learns where a network
 *  monitor actually is.
 *
 *  The page exists because the person who needs it most is standing in the rack: a managed
 *  switch, a UPS, a NAS and a router are none of them Juno devices, and all of them things
 *  somebody has to identify, label and reach.
 */
export function NetworkPage() {
  const [agents, setAgents] = useState<Agents | null>(null);
  const [devices, setDevices] = useState<Sighted[]>([]);
  const [problem, setProblem] = useState<string | null>(null);
  const [scanning, setScanning] = useState(false);
  const [terminal, setTerminal] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    setAgents(await api.agents().catch(() => null));
    const found = await api
      .inventory()
      .catch((e): Awaited<ReturnType<typeof api.inventory>> => ({ error: String(e) }));
    if (found.error) {
      setProblem(found.error);
      setDevices([]);
    } else {
      setProblem(null);
      setDevices(found.inventory ?? []);
    }
  }, []);

  useEffect(() => { void refresh(); }, [refresh]);

  async function scan() {
    setScanning(true);
    // A sweep is 254 addresses on four ports and answers when it is done, so this waits rather
    // than polling. Nothing else on this page changes while it runs.
    const result = await api
      .scanNetwork()
      .catch((e): Awaited<ReturnType<typeof api.scanNetwork>> => ({ error: String(e) }));
    setScanning(false);
    if (result.error) setProblem(result.error);
    await refresh();
  }

  return <div className="network-page pane">
    <div className="logs-head">
      <div>
        <h2>Network</h2>
        <p>Everything found on this controller's network, whether or not Juno drives it.</p>
      </div>
      <button className="act" onClick={() => void scan()} disabled={scanning || !agents?.network}>
        <Radar size={14} /> {scanning ? "Sweeping…" : "Scan the network"}
      </button>
    </div>

    <Controller online={!!agents?.system} />

    {!agents?.network && <div className="network-missing">
      <h3>No network monitor is running</h3>
      <p>
        Scanning, the device list and the terminals come from <code>netmond</code>, a separate
        service. It is optional — a house with no managed network does not need it — and a site
        with several VLANs can run one on each.
      </p>
      <p className="mono small">netmond &nbsp;·&nbsp; announces <code>_juno-netmon._tcp</code> &nbsp;·&nbsp; or set <code>JUNO_NETMON</code></p>
    </div>}

    {problem && agents?.network && <p className="network-problem">{problem}</p>}

    {agents?.network && <DeviceTable devices={devices} refresh={refresh}
      onProblem={setProblem} onTerminal={setTerminal} />}

    {terminal && <DeviceTerminal target={terminal} onClose={() => setTerminal(null)} />}
  </div>;
}

/** The controller's own hardware, when something is reporting it. */
function Controller({ online }: { online: boolean }) {
  const [stats, setStats] = useState<SystemStats | null>(null);

  useEffect(() => {
    if (!online) return;
    const read = async () => {
      const answer = await api.system().catch(() => ({ stats: undefined }));
      if (answer.stats) setStats(answer.stats);
    };
    void read();
    // The sampler refreshes every fifteen seconds; asking faster returns the same numbers.
    const timer = setInterval(read, 15_000);
    return () => clearInterval(timer);
  }, [online]);

  if (!online) return <div className="network-missing">
    <h3>No system monitor is running</h3>
    <p>
      CPU, memory, disk and temperature come from <code>sysmond</code>. It runs on this
      controller and on anything else worth watching — an access point, a bridge.
    </p>
    <p className="mono small">sysmond &nbsp;·&nbsp; announces <code>_juno-sysmon._tcp</code> &nbsp;·&nbsp; or set <code>JUNO_SYSMON</code></p>
  </div>;

  if (!stats) return <p className="empty">Waiting for a sample…</p>;

  const swapping = stats.memory.swap_used > 0;
  return <div className="network-stats">
    <div className="stat wide">
      <div className="stat-head"><Cpu size={14} /> {stats.host.name}</div>
      <p className="small">{stats.host.os} · {stats.host.arch}</p>
      <p className="small dim">up {uptime(stats.host.uptime_s)} · load {stats.load[0].toFixed(2)}</p>
    </div>

    <Meter label="CPU" pct={stats.cpu_pct} note={`${stats.cpu_cores} cores`} />
    <Meter
      label="Memory"
      pct={(1 - stats.memory.available / stats.memory.total) * 100}
      note={`${bytes(stats.memory.available)} available of ${bytes(stats.memory.total)}`}
    />
    {stats.disks.map((disk) => <Meter key={disk.mount}
      label={disk.mount}
      pct={(1 - disk.available / disk.total) * 100}
      note={`${bytes(disk.available)} free of ${bytes(disk.total)}`} />)}

    {/* Any swap in use on a controller is worth seeing. It is the earliest sign that something
        no longer fits in memory — the resident model, usually — and it never shows up as high
        CPU, so nothing else on this page would say so. */}
    {swapping && <div className="stat warn">
      <div className="stat-head">Swapping</div>
      <p className="small">
        {bytes(stats.memory.swap_used)} of swap in use. On a controller that usually means
        something no longer fits in memory.
      </p>
    </div>}

    {(stats.temperatures ?? []).slice(0, 2).map((t) => <div className="stat" key={t.label}>
      <div className="stat-head">{t.label}</div>
      <p className="small">{t.celsius.toFixed(1)}°C{t.max_celsius ? ` of ${t.max_celsius.toFixed(0)}°C` : ""}</p>
    </div>)}
  </div>;
}

function Meter({ label, pct, note }: { label: string; pct: number; note: string }) {
  const value = Math.max(0, Math.min(100, pct));
  return <div className="stat">
    <div className="stat-head">{label}<span>{value.toFixed(0)}%</span></div>
    <div className="stat-bar"><div className={value > 90 ? "fill hot" : "fill"} style={{ width: `${value}%` }} /></div>
    <p className="small dim">{note}</p>
  </div>;
}

function DeviceTable({
  devices,
  refresh,
  onProblem,
  onTerminal,
}: {
  devices: Sighted[];
  refresh: () => Promise<void>;
  onProblem: (why: string | null) => void;
  onTerminal: (target: string) => void;
}) {
  const [editing, setEditing] = useState<string | null>(null);
  const [draft, setDraft] = useState({ label: "", note: "" });

  async function save(ip: string) {
    const result = await api
      .noteDevice(ip, draft.label, draft.note)
      .catch((e): Awaited<ReturnType<typeof api.noteDevice>> => ({ error: String(e) }));
    if (result.error) onProblem(result.error);
    setEditing(null);
    await refresh();
  }

  if (devices.length === 0) return <p className="empty">
    Nothing found yet. A sweep knocks on ports 80, 443, 22 and 23 across this controller's own
    network — a device with none of them open stays invisible, because it is one nobody could
    reach anyway.
  </p>;

  return <table className="network-table">
    <thead>
      <tr>
        <th>Address</th><th>Vendor</th><th>Name and notes</th><th>Offers</th><th>Seen</th><th />
      </tr>
    </thead>
    <tbody>
      {devices.map((device) => <tr key={device.ip}>
        <td className="mono">
          {device.ip}
          {device.mac && <div className="small dim mono">{device.mac}</div>}
        </td>
        <td>{device.vendor || <span className="dim">unknown</span>}</td>
        <td className="network-notes">
          {editing === device.ip
            ? <>
              <input autoFocus value={draft.label} placeholder="AV rack switch"
                onChange={(e) => setDraft({ ...draft, label: e.target.value })} />
              <textarea value={draft.note} placeholder="Do not power cycle — feeds the Dante network"
                onChange={(e) => setDraft({ ...draft, note: e.target.value })} />
              <div className="network-note-actions">
                <button className="act" onClick={() => void save(device.ip)}>Save</button>
                <button onClick={() => setEditing(null)}>Cancel</button>
              </div>
            </>
            : <button className="network-note-open" onClick={() => {
              setEditing(device.ip);
              setDraft({ label: device.label, note: device.note });
            }}>
              <strong>{device.label || device.hostname || "Name this"}</strong>
              {device.note && <span className="small dim">{device.note}</span>}
            </button>}
        </td>
        <td className="small">{offers(device.ports)}</td>
        <td className="small dim">{ago(device.last_seen)}</td>
        <td className="network-actions">
          {/* A plain link, not a proxy. This browser is on the same network as the device, so
              there is nothing to tunnel — the proxy exists for the remote case, where the
              browser is not. Opening a new tab keeps the configurator where it was. */}
          {device.scheme && <a className="act" target="_blank" rel="noreferrer"
            href={`${device.scheme}://${device.ip}`}>
            <ExternalLink size={13} /> Open
          </a>}
          {/* Telnet where the device offers it: it prompts for itself, so there is nothing to
              type here first. Port 22 is SSH and asks for a username and password. */}
          {(device.ports.includes(23) || device.ports.includes(22)) && <button
            title={device.ports.includes(23)
              ? "Telnet — the device does its own prompting"
              : "SSH — you will be asked for a username and password"}
            onClick={() => onTerminal(`${device.ip}:${device.ports.includes(23) ? 23 : 22}`)}>
            <SquareTerminal size={13} />
          </button>}
          <button title="Forget this device until the next scan finds it again"
            onClick={async () => {
              await api.forgetDevice(device.ip).catch(() => undefined);
              await refresh();
            }}>
            <Trash2 size={13} />
          </button>
        </td>
      </tr>)}
    </tbody>
  </table>;
}
