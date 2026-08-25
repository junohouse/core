import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { toast } from "sonner";
import { api, type Adapter, type AdapterNode, type Device, type Project } from "../../api";
import { Tip } from "../../components/Dialogs";
import { Select } from "../../components/Select";
import { useHouseEvents } from "../../lib/ui";

/** The fallback pane for an adapter whose driver ships no screen of its own.
 *
 *  An adapter is not a device with properties — it is a whole foreign system behind a child
 *  process, and none of what matters about one fits the properties table: whether the process is
 *  alive, what it has found that nobody has adopted, and the driver's own screen.
 *
 *  A driver that ships one gets tabs of its own instead — see `DriverUi` and `Manifest::tab` —
 *  and this used to be drawn above it regardless, which said the same three things twice: the
 *  Zigbee driver draws its adapter's health, its networks and every device on each of them, and
 *  had core's summary of all three stacked on top of it. The offers list was the worse half. An
 *  offered node is a find; it is in Discovery beside every other find with a notification behind
 *  it, and a second list of the same rows in a pane somebody has to go looking for is not a
 *  second chance to see them.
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
    void read();
  }, [read]);
  // Offers and reachability arrive through the adapter's pushed stream. Re-read only when core
  // says that stream changed, never on a three-second timer that delays or misses a battery
  // sensor waking on the Zigbee mesh.
  useHouseEvents(read);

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
      if (r.error || r.ok === false) {
        const detail = r.error ?? r.problems?.join("; ") ?? "The devices could not be added.";
        const count = r.added?.length ?? 0;
        if (count) toast.warning(`Added ${count}; ${detail}`, { id: t });
        else toast.error(detail, { id: t });
        refresh();
        read();
      }
      else {
        toast.success(`Added ${r.added?.length ?? wanted.length}`, { id: t });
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
    <div className="ctl-adapter">
      <Health adapter={adapter} coordinators={adapter?.coordinators.length ?? 0} />

      {nodes.length > 0 && (
        <div className="card">
          <h3>
            Found, not yet added
            <span className="grow" />
            <span className="tag accent">{wanted.length} of {nodes.length}</span>
          </h3>

          <div className="ctl-row" style={{ gap: 8, alignItems: "center", margin: "10px 0 8px" }}>
            <span className="k">Rooms not named by the system</span>
            <Select value={fallbackRoom} onValueChange={setRoom}
                    label="Rooms not named by the system"
                    options={project.rooms.map((r) => ({ value: r.title, label: r.title }))} />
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
        </div>
      )}

      {!nodes.length && (
        <p className="empty">
          Nothing waiting. Anything this system finds appears here and in Discovery.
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
    <div className="card">
      <h3>
        <span className="ctl-row" style={{ gap: 8 }}>
          <span className={"dot " + (adapter.running ? "near" : idle ? "" : "far")} />
          {adapter.running ? "Running" : idle ? "Idle" : "Not running"}
        </span>
        <span className="grow" />
        {adapter.restarts > 0 && (
          <Tip text="A process that keeps dying and coming back looks healthy in a snapshot.
                     This is how you see it.">
            <span className="tag warn">{adapter.restarts} restarts</span>
          </Tip>
        )}
        {adapter.dropped > 0 && <span className="tag">{adapter.dropped} dropped</span>}
      </h3>
      <p>
        {adapter.name} {adapter.version} · {adapter.devices} device
        {adapter.devices === 1 ? "" : "s"}
      </p>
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
/** The design tokens a driver's page is handed, read off the running app.
 *
 *  Listed rather than scraped from the stylesheet: these are the ones a page has any business
 *  using, and a driver reaching for an internal variable that gets renamed is a page that breaks
 *  on a controller update. Read once — the palette does not move while somebody is looking at a
 *  device.
 */
const TOKENS = ["--bg", "--bar", "--side", "--line", "--text", "--dim", "--accent", "--on",
                "--warn", "--bad"] as const;

function themeOf() {
  const root = getComputedStyle(document.documentElement);
  return {
    scheme: root.colorScheme || "dark",
    tokens: TOKENS
      .map((t) => `${t}:${root.getPropertyValue(t).trim()}`)
      .filter((pair) => !pair.endsWith(":"))
      .join(";"),
  };
}

export function DriverUi({ driverId, device, pane }: {
  driverId: string; device: number; pane: string;
}) {
  const theme = useMemo(themeOf, []);
  const [html, setHtml] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const [height, setHeight] = useState(460);
  const frame = useRef<HTMLIFrameElement>(null);

  useEffect(() => {
    let live = true;
    api.adapterUi(driverId)
      .then((r) => { if (live) r.html ? setHtml(r.html) : setErr(r.error ?? "no page"); })
      .catch((e) => { if (live) setErr(String(e)); });
    return () => { live = false; };
  }, [driverId]);

  // Which pane the strip is on. Posted rather than re-rendered: the frame stays mounted across
  // the driver's tabs, so a four-hundred-kilobyte page is parsed once and switching costs a
  // message. Re-mounting it per tab would re-fetch and re-parse the whole thing every click.
  useEffect(() => {
    frame.current?.contentWindow?.postMessage({ juno: "pane", id: pane }, "*");
  }, [pane, html]);

  // A page that says how tall it is gets to be that tall. A fixed frame is fine for a driver
  // with three buttons and wrong for one with a device table in it: the inner scrollbar hides
  // exactly the rows somebody opened the page to read. Clamped, because the frame is still a
  // panel in somebody else's layout and a page with an arithmetic bug must not take the tab.
  useEffect(() => {
    const onMessage = (e: MessageEvent) => {
      if (e.source !== frame.current?.contentWindow) return;
      const wanted = Number((e.data as { juno?: string; height?: number })?.height);
      if ((e.data as { juno?: string })?.juno === "height" && Number.isFinite(wanted)) {
        setHeight(Math.max(200, Math.min(2400, Math.ceil(wanted))));
      }
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, []);

  if (err) return <p className="err">{err}</p>;
  if (html === null) return <p className="empty">Loading the driver's page…</p>;

  

  // Which coordinator the page is looking at. A house with two Directors renders this twice,
  // and a page that had to work out which one it was would get it wrong. Prepended rather
  // than passed in a query string because `srcdoc` has no URL to put one on. Both values are
  // a number and an installed driver's id, so there is nothing here to escape.
  //
  // The theme goes with it. A frame is a document of its own: none of the configurator's
  // stylesheet reaches inside, so a driver's page either hard-codes colours that will not match
  // or follows the operating system and renders a light page inside a dark app. These are the
  // live values off `:root`, so a driver that writes `var(--line)` matches whatever the app is
  // wearing, today and after the palette moves.
  const context =
    `<script>window.JUNO=${JSON.stringify({ device, driverId, pane })}</script>\n`
    + `<style>:root{color-scheme:${theme.scheme};${theme.tokens}}</style>\n`;

  return (
    <iframe
      ref={frame}
      title={`${driverId} settings`}
      srcDoc={context + html}
      // `allow-downloads` so a driver can hand somebody a file — a Zigbee network backup is
      // the case, and a backup that cannot leave the screen is not a backup.
      sandbox="allow-scripts allow-same-origin allow-forms allow-downloads"
      style={{
        width: "100%", height, border: "1px solid var(--line, #333)",
        borderRadius: 6, background: "transparent", resize: "vertical",
      }}
    />
  );
}
