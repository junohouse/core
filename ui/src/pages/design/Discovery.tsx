import { useCallback, useEffect, useRef, useState } from "react";
import { toast } from "sonner";
import { Info, Plus, Router, Wifi } from "lucide-react";
import { api, type AdapterNode, type DriverCandidate, type Sighting } from "../../api";
import { activate, useHouseEvents } from "../../lib/ui";
import { classIcon, Twisty } from "../../components/icons";
import { Tip, useDialog } from "../../components/Dialogs";

/** Kilobytes, so "how big is this download" is answerable at a glance. */
function size(bytes: number): string {
  return bytes >= 1024 * 1024
    ? `${(bytes / 1024 / 1024).toFixed(1)} MB`
    : `${Math.round(bytes / 1024)} KB`;
}

/** The display name without the serial an mDNS instance tacks on — `Hue Bridge - 6010C6`
 *  reads as `Hue Bridge`. Only a trailing ` - HEX` / ` (HEX)` of four or more hex digits is
 *  stripped, so a real name that merely ends in a word is left alone. Display only: the full
 *  name stays the sighting's identity and shows in About, where the serial is worth reading. */
function cleanName(name: string): string {
  return name.replace(/\s*[-–(]\s*[0-9A-Fa-f]{4,}\)?\s*$/, "").trim() || name;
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
  onAdoptFound,
  addresses,
}: {
  refresh: () => void;
  /** Addresses already in the project, so a thing that is here is not offered again. */
  addresses?: Set<string>;
  /** Start the driver's own setup flow for something found here, at the address it was found
   *  at — the controller seeds the flow with it rather than searching again. Absent means the
   *  panel is being shown somewhere that cannot open a wizard. */
  onAdd?: (driverId: string, address: string) => void;
  /** Adopt a find a driver reported — see `Sighting.reported_by`. There is no setup flow for
   *  one of these: the driver already found it, so this adds it directly. */
  onAdoptFound?: (s: Sighting) => void;
}) {
  const [found, setFound] = useState<Sighting[] | null>(null);
  const [scanning, setScanning] = useState(false);
  const [installing, setInstalling] = useState<string | null>(null);
  const [msg, setMsg] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);

  const [age, setAge] = useState<number | null>(null);
  const [catalog, setCatalog] = useState<number | null>(null);
  // Collapsed by default. Since the survey started asking the network what it advertises
  // rather than only what a driver declared, most of what answers is a laptop, a printer or a
  // speaker — worth being able to see, never worth being the first thing you read.
  const [showRest, setShowRest] = useState(false);
  const { info } = useDialog();
  const polling = useRef<number | null>(null);

  // Radio devices already paired to a coordinator but not yet in the project. They do not answer
  // mDNS/SSDP — core learns them from the adapter — so they arrive on a separate channel and are
  // shown as their own group. Dragging one onto a room adopts it there, the same gesture the mDNS
  // rows use (handled in SystemDesign's drop). Re-read on the house-event stream, like the survey.
  const [nodes, setNodes] = useState<AdapterNode[]>([]);
  const readNodes = useCallback(async () => {
    try {
      setNodes((await api.adapterNodes()).nodes ?? []);
    } catch {
      // The coordinator being momentarily unreachable is not a discovery error — keep the list.
    }
  }, []);
  useEffect(() => { void readNodes(); }, [readNodes]);
  useHouseEvents(readNodes);

  // Read whatever the controller already knows, and keep reading while a scan is running.
  // The scan happens on the controller's own thread — asking never waits on the network, so
  // this pane draws immediately whether or not anything has been found yet.
  async function read() {
    try {
      const r = await api.discover();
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
  }, []);

  async function scan() {
    setErr(null); setMsg(null);
    try {
      await api.rescan();
      setScanning(true);
      read();
    } catch (e) {
      setErr(String(e));
    }
  }

  // Confirmed once, with the driver named. The survey is the only place the provenance of a
  // download is visible before it happens, so the answer to "install this?" has to carry it.
  //
  // Fetching it is not the point of pressing the button — adding the television is. This used
  // to stop at the toast, so a VIZIO said "Installed vizio.tv" and then sat there: the row
  // turned from "would drive it" into "driven by", and the pairing code the set was waiting to
  // show needed a second press nothing had asked for.
  async function install(c: DriverCandidate, at: string) {
    setErr(null); setMsg(null); setInstalling(c.driver_id);
    try {
      const r = await api.installFromRegistry(c.driver_id);
      if (r.error) toast.error(`${c.name}: ${r.error}`);
      else {
        const installed = r.installed ?? [c.driver_id];
        toast.success(`Installed ${installed.join(", ")}`);
        refresh();
        await read();
        // The id the catalog offered, or failing that whatever the package actually
        // registered. A package can carry several drivers and the one the catalog listed is
        // not always the one core ends up holding — and when the lookup misses, nothing
        // opens and the press reads as having done nothing at all.
        onAdd?.(installed.includes(c.driver_id) ? c.driver_id : installed[0], at);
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
  // Anything already in the project is not something to discover. It was listed with an
  // "added" pill, which is a row that exists to say it should not be acted on — and on a house
  // that has been commissioned, that is most of the pane.
  const here = (s: Sighting) => addresses?.has(s.address) ?? false;
  const claimed = found?.filter((s) => !here(s) && (s.installed || s.candidates.length > 0)) ?? [];
  // Heard, unclaimed, and worth showing: something browses for the service it answered to.
  //
  // The mDNS meta-query asks the network what it advertises and browses all of it, which is
  // what finds a Hue bridge on a controller that has no drivers yet — and what fills this
  // group with laptops, because a MacBook answers `_raop._tcp` and an iPhone answers
  // `_remotepairing._tcp`. Nothing will ever drive either, so neither is a find.
  //
  // What is left is the near miss: a device answering a type some driver browses for whose
  // rule did not match — an Apple TV that failed `rpMd = AppleTV*`, a VIZIO that failed its
  // manufacturer. That is the row worth reading when a rule is not firing, which is what this
  // group is for and what `announced` is on it for.
  //
  // `browsed !== false` rather than `=== true`: an older controller does not send the field,
  // and a pane that hid everything against one would be worse than the noise.
  const rest = found?.filter((s) =>
    !here(s) && !s.installed && s.candidates.length === 0 && s.browsed !== false) ?? [];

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
          {/* No channel switch. Which catalog a controller follows is how it was started —
              `--channel` — and a pane that asked separately could search one the house is not
              on. */}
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

          {nodes.length > 0 && (
            <>
              <div className="tw-row" role="treeitem" aria-expanded>
                <Twisty open />
                <span className="tw-ic"><Router size={14} strokeWidth={1.8} /></span>
                <span className="tw-label">Paired, not yet added</span>
                <span className="tw-meta">{nodes.length}</span>
              </div>
              {nodes.map((n) => (
                <div className="tw-row" key={n.node} style={{ paddingLeft: 14 }} role="treeitem"
                     draggable
                     onDragStart={(e) =>
                       e.dataTransfer.setData("text/plain", `zbnode:${n.coordinator}:${n.node}`)}>
                  <Twisty />
                  {/* A node reports its own class, so it has always been able to say what it
                      is — and said it in a text column instead. */}
                  <span className="tw-ic">{classIcon(n.kind)}</span>
                  <span className="tw-label">{n.name}</span>
                  <i className={"dot " + (n.online ? "near" : "far")}
                     aria-label={n.online ? "online" : "not answering"} />
                </div>
              ))}
            </>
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

  /** One device: a name, where it is, and the two things you can do with it.
   *
   *  Not an expanding node. Every row carried a twisty that opened the same three lines, so
   *  the pane was a list of identical disclosure triangles hiding what you came to read.
   *  Adding it is a button, and what it said about itself is a button, and neither costs the
   *  row a state. */
  function row(s: Sighting) {
    const key = `${s.address}/${s.via}`;
    const candidate = s.candidates[0];
    const driverId = s.installed ?? candidate?.driver_id;
    return (
      <div className="tw-row" key={key} style={{ paddingLeft: 14 }} role="treeitem"
           // Dropping it on a room is the decision — the same gesture as dragging a driver
           // out of Items, and it carries where the thing is so the flow does not go looking
           // for something already on screen.
           draggable={!!driverId}
           onDragStart={(e) => driverId &&
             e.dataTransfer.setData("text/plain", `found:${driverId}@${s.address}`)}>
        <Twisty />
        {/* What it is, not that it is. The dot said only "installed or not" and every row
            carried the same one, so a page of finds looked like a page of identical things —
            when half the point of a survey is seeing at a glance that the new arrival is a
            television. Drawn from the class of whichever driver would claim it, so the mark
            here is the mark it keeps in the tree once it is added. */}
        <span className="tw-ic">
          {s.kind
            ? classIcon(s.kind)
            : <span className={"dot " + (s.installed ? "near" : "far")} />}
        </span>
        {/* No address column. It is the least useful thing on the row and it was taking the
            width from the one thing that tells two bridges apart — what they are called. It
            is on the Info dialog, where somebody looking for it will look. */}
        <span className="tw-label">{cleanName(s.name)}</span>
        {/* Whether it is already here, which the icon used to carry and can no longer. Same
            dot as the Items list, in the same place. */}
        {s.kind && <i className={"dot " + (s.installed ? "near" : "far")}
                      aria-label={s.installed ? "installed" : "needs fetching"} />}

        <span className="tw-acts">
          {/* The slot is held open when there is nothing to add, so Info sits in the same place
              on every row rather than sliding left on the ones nothing claims. */}
          {!(s.installed || candidate) && <span className="tw-slot" aria-hidden />}
          {/* Adding is one button whichever side of installed the driver is on. Which of the
              two happens is core's business, not something to make somebody read a label to
              find out. */}
          {(s.installed || candidate) && (
            <Tip text={s.reported_by != null
              ? `Add this — ${s.service} found it`
              : s.installed
                ? `Add this — ${s.installed} is installed`
                : `Install ${candidate!.name} and add this`}>
              <button className="icon-btn"
                      aria-label={s.installed ? `Add ${s.name}` : `Install ${candidate!.name}`}
                      disabled={installing !== null}
                      // A find a driver reported is added directly. Opening a setup flow for it
                      // would be asking the driver to go and find something it is holding.
                      onClick={() => (s.reported_by != null && onAdoptFound
                        ? onAdoptFound(s)
                        : s.installed && onAdd
                          ? onAdd(s.installed, s.address)
                          : install(candidate!, s.address))}>
                <Plus size={14} strokeWidth={2} />
              </button>
            </Tip>
          )}
          <Tip text="What it said about itself">
            <button className="icon-btn" aria-label={`About ${s.name}`}
                    onClick={() => about(s)}>
              <Info size={14} strokeWidth={2} />
            </button>
          </Tip>
        </span>
      </div>
    );
  }

  /** What one device announced, as a dialog rather than a third of the pane.
   *
   *  The fields here are the ones a discovery rule matches on, so somebody writing one reads
   *  this instead of running a packet capture — which is why it is the whole TXT and not a
   *  summary of it. */
  function about(s: Sighting) {
    info({
      title: s.name,
      summary: s.installed
        ? `Driven by ${s.installed}.`
        : s.candidates.length
          ? s.candidates.map((c) => `${c.name} v${c.version} · ${size(c.size)} · ${c.repo}`).join("  ")
          : "No driver claims this yet.",
      rows: [
        ["Address", s.port ? `${s.address}:${s.port}` : s.address],
        ["Found by", s.via],
        ...(s.service ? [["Service", s.service] as [string, string]] : []),
        ...Object.entries(s.announced ?? {}),
      ],
    });
  }
}
