import { lazy, Suspense, useCallback, useEffect, useState } from "react";
import { Toaster } from "sonner";
import { api, type LogEntry, type Project, type SpatialPreview } from "./api";
import { useControllerDown, useHouseEvents } from "./lib/ui";
import { Dialogs } from "./components/Dialogs";
import { PackageDropZone } from "./components/PackageDropZone";
import { Notifications, ADOPT_FROM_HUB_EVENT, SHOW_DISCOVERY_EVENT } from "./components/Notifications";
// The developer badge: whether this checkout is behind, and the button that pulls. Everything it
// is lives in `dev/`, and it draws nothing unless the controller was built with `--features
// devtools` — see `dev/DevUpdate.tsx`. This line is its only tie to the app.
import { DevUpdate } from "./dev/DevUpdate";
import type { AiConfigurationView } from "./pages/ai/AiConfigurationPage";
import logo from "./juno-logo.svg";

// One chunk per tab. Only one of these is ever on screen, and between them they carry every
// heavyweight dependency the configurator has — the node graph, the terminal emulator, the
// code editor — which as a single bundle was 1.5MB of JavaScript parsed before the first
// panel could draw. Loaded on the click that needs them instead, over a LAN, from a
// controller that is also running the house.
//
// `.then` unwrapping because these are named exports; `lazy` wants a module whose `default`
// is the component. Same shape as `RuleEditor`'s editor and the floorplan's importer, which
// were split first and for the same reason.
const SystemDesign = lazy(() => import("./pages/design/SystemDesign").then((m) => ({ default: m.SystemDesign })));
const DriversPage = lazy(() => import("./pages/drivers/DriversPage").then((m) => ({ default: m.DriversPage })));
const AutomationsPage = lazy(() => import("./pages/automations/AutomationsPage").then((m) => ({ default: m.AutomationsPage })));
const LogsPage = lazy(() => import("./pages/logs/LogsPage").then((m) => ({ default: m.LogsPage })));
const WorldModelPage = lazy(() => import("./pages/world/WorldModelPage").then((m) => ({ default: m.WorldModelPage })));
const NetworkPage = lazy(() => import("./pages/network/NetworkPage").then((m) => ({ default: m.NetworkPage })));
const PeoplePage = lazy(() => import("./pages/people/PeoplePage").then((m) => ({ default: m.PeoplePage })));
const AiConfigurationPage = lazy(() => import("./pages/ai/AiConfigurationPage").then((m) => ({ default: m.AiConfigurationPage })));
const ScenesPage = lazy(() => import("./pages/scenes/ScenesPage").then((m) => ({ default: m.ScenesPage })));
import { WORLD_SIMULATION_EVENT, type WorldSimulationRequest } from "./lib/simulation";

// Drivers and Discovery both live in the System Design panel now: choosing a driver
// and finding the hardware it drives are the same job, and were two tabs away from
// each other and from the room you were putting it in.
// House Settings is not here: a house's name, position, clock and backup are properties of the
// project, and they live on the Project selection in System Design — see `ProjectProperties`.
type View = "design" | "world" | "scenes" | "automations" | "ai" | "people" | "network"
  | "drivers" | "logs";

const VIEWS: { id: View; label: string }[] = [
  { id: "design", label: "System Design" },
  { id: "world", label: "World Model" },
  { id: "scenes", label: "Scenes" },
  { id: "automations", label: "Automations" },
  { id: "ai", label: "AI Configuration" },
  { id: "people", label: "People" },
  // Not "Devices": these are the things Juno does *not* drive — a switch, a UPS, a router — and
  // calling them devices next to a System Design tab full of actual devices is how somebody
  // looks for their dimmer in here.
  { id: "network", label: "Network" },
  // What the controller has, and which build — see `DriversPage`. Next to Network because both
  // are about the machinery rather than about the house.
  { id: "drivers", label: "Drivers" },
  { id: "logs", label: "Logs" },
];

export default function App() {
  const [project, setProject] = useState<Project | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [view, setView] = useState<View>("design");
  const [aiView, setAiView] = useState<AiConfigurationView>("commands");
  const [worldSimulation, setWorldSimulation] = useState<SpatialPreview | null>(null);
  const [simulationReturnView, setSimulationReturnView] = useState<View>("automations");
  // A hub whose new hardware somebody pressed Adopt on. Handed down as a prop rather than
  // left for System Design to hear itself: the notification can be opened from any tab, so
  // the page that owns the wizard may not be mounted when the event fires.
  const [adoptFrom, setAdoptFrom] = useState<number | null>(null);
  // Bumped rather than set true: pressing Show on a second notification while the pane is
  // already open still has to be a request, and a boolean that is already true is not one.
  const [showDiscovery, setShowDiscovery] = useState(0);
  // The controller stopped answering *after* this page loaded — the case `Unreachable` below
  // never saw, because it only ever drew when the very first read failed.
  const down = useControllerDown();
  const [ignoreDown, setIgnoreDown] = useState(false);
  // Dismissing is for this outage only. When the stream comes back the card is armed again, so
  // "I know, I am restarting it" does not turn into silence the next time it matters.
  useEffect(() => { if (!down) setIgnoreDown(false); }, [down]);

  const refresh = useCallback(async () => {
    try {
      setProject(await api.project());
      setError(null);
    } catch (e) {
      // `String(new Error(…))` prefixes "Error: ", which is noise in front of a sentence that
      // already reads as one.
      setError(String(e).replace(/^Error:\s*/, ""));
    }
  }, []);

  // Load once, then let the controller's event stream drive every subsequent status update.
  // A Zigbee sensor report follows its access point's pushed frame through core to this stream;
  // there is intentionally no interval fetch here.
  useEffect(() => { void refresh(); }, [refresh]);
  useHouseEvents(refresh);


  useEffect(() => {
    const open = (event: Event) => {
      const request = (event as CustomEvent<WorldSimulationRequest>).detail;
      setSimulationReturnView(view);
      setWorldSimulation(request.preview); setView("world");
    };
    window.addEventListener(WORLD_SIMULATION_EVENT, open);
    return () => window.removeEventListener(WORLD_SIMULATION_EVENT, open);
  }, [view]);

  // Same shape as Adopt below, and for the same reason: the notification can be opened from
  // any tab, so the pane that owns Discovery is usually not mounted when this fires.
  useEffect(() => {
    const show = () => { setShowDiscovery((n) => n + 1); setView("design"); };
    window.addEventListener(SHOW_DISCOVERY_EVENT, show);
    return () => window.removeEventListener(SHOW_DISCOVERY_EVENT, show);
  }, []);

  useEffect(() => {
    const adopt = (event: Event) => {
      setAdoptFrom((event as CustomEvent<number>).detail);
      setView("design");
    };
    window.addEventListener(ADOPT_FROM_HUB_EVENT, adopt);
    return () => window.removeEventListener(ADOPT_FROM_HUB_EVENT, adopt);
  }, []);

  if (error && !project) return <Unreachable says={error} retry={refresh} />;
  if (!project) return <div className="pane"><p className="empty">Loading…</p></div>;

  return (
    <Dialogs>
    <div className="app">
      <div className="tabs">
        <img className="brand-logo" src={logo} alt="Juno" />
        {VIEWS.map((v) => (
          <button key={v.id} className={view === v.id ? "on" : ""}
                  onClick={() => setView(v.id)}>
            {v.label}
            {v.id === "automations" && project.automations.length > 0 &&
              ` (${project.automations.length})`}
          </button>
        ))}
        <span className="grow" />
        <DevUpdate />
        <Notifications />
      </div>

      {/* System Design and the World Model fill `.work` themselves — it is
          `flex:1; min-height:0; overflow:hidden` and both are a full-height layout with their own
          panels. Automations is a document, so it gets the scrolling `.pane` the two states
          above use. */}
      <div className="work">
        <Suspense fallback={<div className="pane"><p className="empty">Loading…</p></div>}>
        {view === "design"
          ? <SystemDesign project={project} refresh={refresh}
              adoptFrom={adoptFrom} onAdoptOpened={() => setAdoptFrom(null)}
              showDiscovery={showDiscovery} />
          : view === "world"
          ? <WorldModelPage project={project} refresh={refresh} simulation={worldSimulation}
              onCloseSimulation={() => {
                setWorldSimulation(null);
                setView(simulationReturnView);
              }} />
          : view === "automations"
            ? <div className="pane"><AutomationsPage project={project} refresh={refresh} /></div>
            : view === "scenes"
            ? <ScenesPage project={project} refresh={refresh} />
            : view === "ai"
            ? <AiConfigurationPage project={project} refresh={refresh} page={aiView}
                setPage={setAiView} />
            : view === "people"
            ? <PeoplePage />
            : view === "network"
            ? <NetworkPage />
            : view === "drivers"
            ? <DriversPage />
            : <LogsPage project={project} />}
        </Suspense>
      </div>

      <footer className="status">
        {/* What the house just did, rather than how much of it there is. The counts that were
            here answered a question nobody asks twice — a house does not change size while you
            watch it — and the thing you actually want while wiring something up is whether the
            press you just made arrived. */}
        <LatestEvent project={project} />
        <span style={{ marginLeft: "auto" }}>{error ? "reconnecting…" : "connected"}</span>
      </footer>
      {down && !ignoreDown && <Unreachable overlay retry={refresh}
        title="Lost the controller"
        lede="This page is still showing what the house looked like when the connection dropped. Nothing on it is live."
        says="The house event stream stopped answering."
        onDismiss={() => setIgnoreDown(true)} />}
      <PackageDropZone refresh={refresh} />
      {/* Dark to match the configurator; rich colors so a failure reads as one at a glance. */}
      <Toaster theme="dark" richColors position="bottom-right" closeButton />
    </div>
    </Dialogs>
  );
}

/** The whole screen when there is no controller behind it.
 *
 *  This is the first thing anybody sees when something is wrong, and it used to be a heading, a
 *  raw error string, and a docker command that is not how most people here start it — which
 *  reads as "you did something wrong" while saying nothing about what.
 *
 *  It retries by itself. The app loads once and then lives off the controller's event stream,
 *  so a first fetch that lost a race with a controller still coming up left this on screen
 *  until somebody thought to reload the page. Now the page that says it cannot reach the
 *  controller is the page that notices when it can.
 */
function Unreachable({ says, retry, overlay = false, title = "No controller behind this page",
                      lede = "The configurator is running — it is what drew this. What it forwards to did not answer.",
                      onDismiss }: {
  says: string;
  retry: () => Promise<void>;
  /** Over a page that already loaded, rather than instead of one that never did. */
  overlay?: boolean;
  title?: string;
  lede?: string;
  /** Offered only on the overlay: a controller being restarted deliberately — a driver
   *  install, a dev rebuild — should not lock somebody out of reading the tree in front of
   *  them for a minute. */
  onDismiss?: () => void;
}) {
  const [tries, setTries] = useState(0);
  useEffect(() => {
    // Every two seconds. A controller comes back in the time a build takes, and nothing here
    // costs anything while it is down — one request against a socket that is refusing.
    const t = setInterval(() => { setTries((n) => n + 1); void retry(); }, 2000);
    return () => clearInterval(t);
  }, [retry]);

  return (
    <div className={overlay ? "downed overlay" : "downed"} role={overlay ? "alertdialog" : undefined}>
      <div className="downed-card">
        <img className="downed-logo" src={logo} alt="Juno" />
        <h1>{title}</h1>
        <p className="lede">{lede}</p>
        <p className="downed-said">{says}</p>
        {/* Only when there was never one. Over a page that has been working all afternoon,
            "start a controller from the repository" is advice about a different problem. */}
        {!overlay && <>
          <p className="downed-how">Start one from the repository:</p>
          <pre className="downed-cmd">./run.sh</pre>
          <p className="downed-how">
            or, if this house runs in Docker: <code>docker compose up -d core</code>
          </p>
        </>}
        <div className="downed-foot">
          <span className="downed-spin"><i className="spin" />Retrying…</span>
          <button className="act" onClick={() => { setTries((n) => n + 1); void retry(); }}>
            Try now
          </button>
          {onDismiss && <button className="act" onClick={onDismiss}>Dismiss</button>}
        </div>
        {/* Counted, because "retrying" that has been saying so for five minutes is a different
            situation from one that started ten seconds ago, and only the number says which. */}
        {tries > 0 && <p className="downed-tries">{tries} attempt{tries === 1 ? "" : "s"}</p>}
      </div>
    </div>
  );
}

/** The most recent thing the controller recorded: a button arriving, a state changing, a command
 *  going out.
 *
 *  Read from the same journal the Logs page shows, on the house's own event stream rather than a
 *  timer — a press has to appear the moment it lands, and a house that is doing nothing should
 *  cost nothing. The device is named where the entry names one, because "on → true" is only
 *  useful once you know what turned on.
 */
function LatestEvent({ project }: { project: Project }) {
  const [latest, setLatest] = useState<LogEntry | null>(null);

  const read = useCallback(async () => {
    try {
      // Skip `debug` and `trace`: those levels are the raw adapter frames and whatever a driver
      // printed on its way through, and one `present` inventory is a screenful of JSON that
      // would sit here hiding the button press underneath it. What is wanted is what the house
      // *did* — a press arriving, a state changing, a command going out.
      const r = await api.logs(40);
      setLatest(r.entries?.find((e) => e.level !== "debug" && e.level !== "trace") ?? null);
    } catch {
      // The footer already says "reconnecting…" beside this. Keep the last line rather than
      // blanking it, so a brief hiccup does not erase what you were watching for.
    }
  }, []);
  useEffect(() => { void read(); }, [read]);
  useHouseEvents(read);

  if (!latest) return <span className="sub">waiting for the house to do something</span>;
  const device = project.devices.find((d) => d.id === latest.device);
  return (
    <span className="sub" style={{ minWidth: 0, overflow: "hidden", textOverflow: "ellipsis",
                                   whiteSpace: "nowrap" }}
          title={`${new Date(latest.at * 1000).toLocaleTimeString()} · ${latest.message}`}>
      <span style={{ opacity: 0.6 }}>{new Date(latest.at * 1000).toLocaleTimeString()}</span>
      {device && <> · <b style={{ fontWeight: 600 }}>{device.name}</b></>}
      {" · "}{latest.message.length > 120
        ? `${latest.message.slice(0, 120)}…`
        : latest.message}
    </span>
  );
}
