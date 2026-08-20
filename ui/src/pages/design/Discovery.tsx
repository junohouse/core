import { useEffect, useRef, useState } from "react";
import { toast } from "sonner";
import { Router, Wifi } from "lucide-react";
import { api, type DriverCandidate, type Sighting } from "../../api";
import { activate, useHouseEvents } from "../../lib/ui";
import { Twisty } from "../../components/icons";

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
  const [catalog, setCatalog] = useState<number | null>(null);
  // Collapsed by default. Since the survey started asking the network what it advertises
  // rather than only what a driver declared, most of what answers is a laptop, a printer or a
  // speaker — worth being able to see, never worth being the first thing you read.
  const [showRest, setShowRest] = useState(false);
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
      setCatalog(r.catalog);
      return r.scanning;
    } catch (e) {
      setErr(String(e));
      setScanning(false);
      return false;
    }
  }

  // The controller scans on its own timer now, and says so on the revision stream like every
  // other change. So this pane is not a poller with a stream bolted on: it reads once for the
  // state that already exists — a scan finished before this was ever opened still draws
  // immediately — and after that the stream drives it.
  useHouseEvents(read);

  useEffect(() => {
    let live = true;
    const tick = async () => {
      const busy = await read();
      if (!live) return;
      // The one thing the revision stream cannot carry: a scan *starting* changes nothing a
      // person can see except the spinner, and bumping the house revision to animate a button
      // would wake every screen in the house. So poll while one is running, and stop.
      polling.current = busy ? window.setTimeout(tick, 1000) : null;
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

  // What somebody can act on, and everything else. Since the survey started asking the network
  // what it advertises rather than only what a driver declared, the second list is most of it —
  // a laptop's AirPlay receiver, a printer, a speaker. Worth being able to see; never worth
  // being what you read first when you came here to find a bridge.
  const claimed = found?.filter((s) => s.installed || s.candidates.length > 0) ?? [];
  const rest = found?.filter((s) => !s.installed && s.candidates.length === 0) ?? [];

  return (
    <>
      {/* Same shape as the Items search above it — this is a second way to fill the same
          list, and it read as a different application. */}
      <div className="items-search">
        <div className="disc-bar">
          <button className="act primary" onClick={scan} disabled={scanning}>
            {scanning ? <><i className="spin" /> Listening…</>
              : found ? "Scan again" : "Scan the network"}
          </button>
          <span className="grow" />
          {age !== null && !scanning && (
            <span className="sub">{age < 60 ? `${age}s` : `${Math.round(age / 60)}m`} ago</span>
          )}
        </div>
        <div className="chips">
          <button className={beta ? "on" : ""} aria-pressed={beta}
                  onClick={() => setBeta(!beta)}>Beta builds</button>
          {found && <span className="sub" style={{ alignSelf: "center" }}>
            {/* Both numbers, because they answer different questions: whether the scan is
                working at all, and whether any of it is something you can add. */}
            {claimed.length} with a driver · {found.length} answered
          </span>}
        </div>
        {msg && <p className="disc-msg">{msg}</p>}
        {err && <p className="err" style={{ margin: "7px 0 0" }}>{err}</p>}
      </div>

      {/* The same tree the project uses, because this is the same question asked of the
          network instead of the house: a group, the things in it, and what each one is. It
          was a flat stack of cards, which read as a different application bolted to the side
          of the one it lives in. Same `tw` rows, same twisty, same meta column. */}
      <div className="panel-body">
        <div className="tw" role="tree" aria-label="Discovered">
          {found?.length === 0 && !scanning && (
            <p className="hint" style={{ padding: "14px 12px" }}>
              Nothing answered. mDNS, SSDP and SDDP are multicast, which a bridged container
              never hears — if the controller is in Docker, that is the first thing to check.
            </p>
          )}

          {claimed.length > 0 && (
            <>
              <div className="tw-row" role="treeitem" aria-expanded>
                <Twisty open />
                <span className="tw-ic"><Router size={14} strokeWidth={1.8} /></span>
                <span className="tw-label">Ready to add</span>
                <span className="tw-meta">{claimed.length}</span>
              </div>
              {claimed.map(row)}
            </>
          )}

          {/* Why nothing is claimed, when that is the answer. An empty registry and a network
              full of unsupported hardware look identical on this pane otherwise, and the first
              reading everybody reaches for is that discovery is broken. */}
          {catalog === 0 && claimed.length === 0 && found && found.length > 0 && (
            <p className="hint" style={{ padding: "14px 12px" }}>
              The driver catalog is empty, so nothing found here can be matched to a driver.
              Install one by hand, or drop a <code>.junodrv</code> onto this window.
            </p>
          )}

          {rest.length > 0 && (
            <>
              <div className="tw-row" role="treeitem" aria-expanded={showRest}
                   tabIndex={0}
                   onKeyDown={(e) => activate(e, () => setShowRest((v) => !v))}
                   onClick={() => setShowRest((v) => !v)}>
                <Twisty open={showRest} />
                <span className="tw-ic"><Wifi size={14} strokeWidth={1.8} /></span>
                <span className="tw-label">Nothing claims these</span>
                <span className="tw-meta">{rest.length}</span>
              </div>
              {showRest && rest.map(row)}
            </>
          )}
        </div>
      </div>
    </>
  );

  /** One device, as a tree row that opens to show what it said and what can be done with it. */
  function row(s: Sighting) {
    const key = `${s.address}/${s.via}`;
    const here = addresses?.has(s.address);
    const open = shown.has(key);
    return (
      <div key={key}>
        <div className="tw-row" style={{ paddingLeft: 14 }}
             role="treeitem" tabIndex={0} aria-expanded={open}
             onKeyDown={(e) => activate(e, () => toggle(key))}
             onClick={() => toggle(key)}>
          <Twisty open={open} />
          <span className="tw-ic">
            <span className={"dot " + (s.installed ? "near" : "far")} />
          </span>
          <span className="tw-label">{s.name}</span>
          {here && <span className="tag accent">added</span>}
          <span className="tw-meta">{s.address}</span>
        </div>

        {open && (
          <div className="disc-detail" style={{ paddingLeft: 34 }}>
            <div className="found-addr">{s.via}{s.service && ` · ${s.service}`}</div>

            {s.installed && !here && (
              <div className="found-act">
                <span className="sub">Driven by {s.installed}</span>
                {/* Finding a thing and adding it are one intention, so they are one click.
                    Telling somebody who just found a bridge to go and look for it again in
                    another pane is asking them to do the search twice. */}
                {onAdd
                  ? <button className="act primary" onClick={() => onAdd(s.installed!)}>Add</button>
                  : <span className="sub">Add it from its room.</span>}
              </div>
            )}

            {!s.installed && s.candidates.map((c) => (
              <div className="found-act" key={c.driver_id}>
                <span className="sub">
                  <b style={{ color: "var(--text)" }}>{c.name}</b><br />
                  {/* The provenance behind the Certified badge, shown before the download
                      rather than after it. */}
                  v{c.version} · {size(c.size)} · {c.repo}
                </span>
                <button className="act primary" disabled={installing !== null}
                        onClick={() => install(c)}>
                  {installing === c.driver_id ? "Installing…" : "Install"}
                </button>
              </div>
            ))}

            {!s.installed && s.candidates.length === 0 && (
              <div className="found-act">
                <span className="sub">No certified driver claims this yet.</span>
              </div>
            )}

            {/* The fields a `[[discovery.sddp]]` rule matches on, and the TXT a
                `{ service, txt }` mDNS rule reads. Here so writing one is reading this table
                rather than running a packet capture. */}
            {s.announced && Object.keys(s.announced).length > 0 && (
              <table className="announced">
                <tbody>
                  {Object.entries(s.announced).map(([k, v]) => (
                    <tr key={k}><td>{k}</td><td>{v}</td></tr>
                  ))}
                </tbody>
              </table>
            )}
          </div>
        )}
      </div>
    );
  }

  function toggle(key: string) {
    setShown((prev) => {
      const next = new Set(prev);
      next.has(key) ? next.delete(key) : next.add(key);
      return next;
    });
  }
}
