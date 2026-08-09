import { useCallback, useEffect, useMemo, useState } from "react";
import { toast } from "sonner";
import { api, type Adapter, type AdapterNode, type Device, type Project } from "../../api";
import { Tip } from "../../components/Dialogs";
import { Actions } from "./Actions";

/** Everything an adapter coordinator has to say about itself.
 *
 *  An adapter is not a device with properties — it is a whole foreign system behind a child
 *  process, and none of what matters about one fits the properties table: whether the process
 *  is alive, what it has found that nobody has adopted, and the driver's own screen. Until
 *  this existed a Control4 project with sixty-three devices in it looked, from here, exactly
 *  like a device with two properties set.
 */
export function AdapterTab({ device, project, refresh }: {
  device: Device; project: Project; refresh: () => void;
}) {
  const [adapter, setAdapter] = useState<Adapter | null>(null);
  const [nodes, setNodes] = useState<AdapterNode[]>([]);
  const [skip, setSkip] = useState<Set<string>>(new Set());
  const [room, setRoom] = useState<string>("");
  const [busy, setBusy] = useState(false);

  const read = useCallback(async () => {
    try {
      const [a, n] = await Promise.all([api.adapters(), api.adapterNodes()]);
      setAdapter(a.adapters.find((x) => x.driver_id === device.driver_id) ?? null);
      setNodes(n.nodes.filter((x) => x.coordinator === device.id));
    } catch {
      // The controller going away for a poll is not worth a red box — the footer already
      // says "reconnecting". Keep the last good numbers on screen.
    }
  }, [device.driver_id, device.id]);

  useEffect(() => {
    read();
    // Offers arrive on the adapter's own schedule: a mesh finds a node when somebody pairs
    // one, and a Control4 project changes when somebody is in Composer changing it.
    const t = setInterval(read, 3000);
    return () => clearInterval(t);
  }, [read]);

  const wanted = useMemo(() => nodes.filter((n) => !skip.has(n.node)), [nodes, skip]);

  // Where a node did not name its own room. Nodes that named one get it regardless — see
  // the adopt endpoint — so this is the fallback, not the destination.
  const fallbackRoom = room || project.rooms[0]?.title || "";

  async function adopt() {
    if (!wanted.length) return;
    setBusy(true);
    const t = toast.loading(`Adopting ${wanted.length}…`);
    try {
      const all = wanted.length === nodes.length;
      const r = await api.adapterAdopt(
        device.id,
        fallbackRoom || undefined,
        all ? undefined : wanted.map((n) => n.node),
      );
      if (r.error) toast.error(r.error, { id: t });
      else {
        toast.success(`Adopted ${r.adopted ?? wanted.length}`, { id: t });
        setSkip(new Set());
        refresh();
        read();
      }
    } catch (e) {
      toast.error(String(e), { id: t });
    } finally {
      setBusy(false);
    }
  }

  function toggle(node: string) {
    const next = new Set(skip);
    next.has(node) ? next.delete(node) : next.add(node);
    setSkip(next);
  }

  // Grouped by the room the far side named. A flat list of sixty-three rows says nothing;
  // the same rows under "Lanai 19 / Front Garage 13" is the shape of the house arriving.
  const groups = useMemo(() => {
    const by = new Map<string, AdapterNode[]>();
    for (const n of nodes) {
      const k = n.room || "—";
      by.set(k, [...(by.get(k) ?? []), n]);
    }
    return [...by.entries()].sort((a, b) => b[1].length - a[1].length);
  }, [nodes]);

  return (
    <div className="panel-body">
      <Health adapter={adapter} coordinators={adapter?.coordinators.length ?? 0} />

      {/* Pairing belongs here, next to the list it fills.
        *
        * A mesh is not a bridge: there is nothing to browse until somebody opens the network
        * and presses a button on the device, so "found, not yet added" is empty by design
        * until that happens. Putting the control anywhere else — or nowhere, which is where it
        * was — leaves this pane reading "Nothing waiting" with no way to make anything wait. */}
      <div className="section" style={{ marginTop: 0 }}>Pairing</div>
      <Actions device={device.id} onRan={read} />

      {nodes.length > 0 && (
        <>
          <div className="panel-head" style={{ paddingLeft: 0 }}>
            <span className="panel-title">Found, not yet added</span>
            <span className="grow" />
            <span className="sub">{wanted.length} of {nodes.length}</span>
          </div>

          <div className="ctl-row" style={{ gap: 8, alignItems: "center", marginBottom: 8 }}>
            <label className="k" htmlFor="adapter-room">Rooms not named by the system</label>
            <select id="adapter-room" value={fallbackRoom}
                    onChange={(e) => setRoom(e.target.value)}>
              {project.rooms.map((r) => (
                <option key={r.id} value={r.title}>{r.title}</option>
              ))}
            </select>
            <span className="grow" />
            <button className="act primary" disabled={busy || !wanted.length} onClick={adopt}>
              {busy ? "Adopting…" : `Add ${wanted.length}`}
            </button>
          </div>

          <div className="zone-list" style={{ maxHeight: 320, overflow: "auto" }}>
            {groups.map(([roomName, rows]) => (
              <div key={roomName}>
                <div className="group-head">
                  <span className="tw-label">{roomName === "—" ? "No room given" : roomName}</span>
                  <span className="tw-meta">{rows.length}</span>
                </div>
                {rows.map((n) => (
                  <label key={n.node} className="tw-row" style={{ paddingLeft: 14 }}>
                    <input type="checkbox" checked={!skip.has(n.node)}
                           onChange={() => toggle(n.node)} />
                    <span className="tw-label">{n.name}</span>
                    <span className="tw-meta">{n.kind}</span>
                    {!n.online && <span className="tag warn">offline</span>}
                  </label>
                ))}
              </div>
            ))}
          </div>
        </>
      )}

      {adapter?.has_ui && <DriverUi driverId={device.driver_id} device={device.id} />}

      {!nodes.length && !adapter?.has_ui && (
        <p className="empty">
          Nothing waiting. Open the network above, then put the device into pairing mode —
          on most it is a button held until the light blinks. It appears here when it joins.
        </p>
      )}
    </div>
  );
}

function Health({ adapter, coordinators }: { adapter: Adapter | null; coordinators: number }) {
  if (!adapter) return <p className="empty">Reading…</p>;
  // Stopped with nothing to talk to is the resting state. Stopped *with* a system configured
  // is the fault, and those two must not look the same.
  const idle = !adapter.running && coordinators === 0;
  return (
    <div className="ctl-row" style={{ gap: 10, alignItems: "center", marginBottom: 10 }}>
      <span className={"dot " + (adapter.running ? "near" : idle ? "" : "far")} />
      <b>{adapter.running ? "Running" : idle ? "Idle" : "Not running"}</b>
      <span className="sub">{adapter.name} {adapter.version}</span>
      <span className="grow" />
      {adapter.restarts > 0 && (
        <Tip text="A process that keeps dying and coming back looks healthy in a snapshot.
                   This is how you see it.">
          <span className="tag warn">{adapter.restarts} restarts</span>
        </Tip>
      )}
      {adapter.dropped > 0 && <span className="tag">{adapter.dropped} dropped</span>}
      <span className="sub">{adapter.devices} devices</span>
    </div>
  );
}

/** The driver's own settings screen.
 *
 *  Rendered from text into a frame rather than loaded from a URL: the controller serves no
 *  HTML, so the page arrives as a string and is handed to `srcdoc`. One self-contained file —
 *  a second file it tried to fetch would not be there.
 *
 *  It runs same-origin, which means it can call the controller with plain relative `fetch`
 *  and needs no bridge object invented for it. That is a real grant, and the honest reason it
 *  is acceptable: this driver's *binary already runs on the controller*. A page is strictly
 *  less privileged than the process that shipped it.
 */
function DriverUi({ driverId, device }: { driverId: string; device: number }) {
  const [html, setHtml] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    api.adapterUi(driverId)
      .then((r) => { if (live) r.html ? setHtml(r.html) : setErr(r.error ?? "no page"); })
      .catch((e) => { if (live) setErr(String(e)); });
    return () => { live = false; };
  }, [driverId]);

  if (err) return <p className="err">{err}</p>;
  if (html === null) return <p className="empty">Loading the driver's page…</p>;

  // Which coordinator the page is looking at. A house with two Directors renders this twice,
  // and a page that had to work out which one it was would get it wrong. Prepended rather
  // than passed in a query string because `srcdoc` has no URL to put one on. Both values are
  // a number and an installed driver's id, so there is nothing here to escape.
  const context =
    `<script>window.JUNO=${JSON.stringify({ device, driverId })}</script>\n`;

  return (
    <iframe
      title={`${driverId} settings`}
      srcDoc={context + html}
      sandbox="allow-scripts allow-same-origin allow-forms"
      style={{
        width: "100%", height: 460, border: "1px solid var(--line, #333)",
        borderRadius: 6, background: "transparent", resize: "vertical",
      }}
    />
  );
}
