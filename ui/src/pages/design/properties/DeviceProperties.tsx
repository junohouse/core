import { useCallback, useEffect, useMemo, useState } from "react";
import { TriangleAlert } from "lucide-react";
import { toast } from "sonner";
import {
  api, type ControlConn, type Device, type Driver, type Project, type Room, type SignalConn,
} from "../../../api";
import { DRIVABLE, canSource } from "../../../lib/links";
import { coerce } from "../../../lib/project";
import { Picker } from "../../../components/fields";
import { classIcon } from "../../../components/icons";
import { overWhat } from "../../../lib/items";
import { Markdown } from "../../../components/Markdown";
import { Tabs, titled } from "../../../components/Tabs";
import { SystemLogs } from "../../logs/LogsPage";
import { Actions } from "../Actions";
import { AdapterTab, DriverUi } from "../AdapterTab";
import { DeclaredPane } from "../DeclaredPane";
import { Controls } from "../controls/Controls";
import { ConnectionsGraph } from "../connections/ConnectionsGraph";
import { ContextFields } from "./ContextFields";
import { DeviceActivity } from "./DeviceActivity";
import { NativeGroup } from "./NativeGroup";
import { Row, SelectRow } from "./PropertyRow";
import { Simulate } from "./Simulate";

export function DeviceProperties({ device, project, refresh, room, onBrowse, onPair, onAddDriver,
                            onGone, onOpenDevice, onRemove }: {
  device: Device; project: Project; refresh: () => void; room: Room | null;
  onBrowse: (device: number, driver: Driver) => void;
  /** Run the driver's own setup and write the answers onto this device. */
  onPair: (device: number, driver: Driver) => void;
  /** Add a driver dropped onto the connections canvas — into this device's room. */
  onAddDriver: (driverId: string, room: Room | null) => void;
  onGone: () => void;
  /** Show another device — the bridge whose settings this one inherits. */
  onOpenDevice: (device: number) => void;
  /** Remove it, asking first and naming whatever lives behind it. One implementation, in
   *  `SystemDesign`, so this pane and the tree's context menu cannot disagree about what
   *  removing a bridge means. */
  onRemove: () => void;
}) {
  // `driver:<id>` for a pane the driver ships, so the strip carries both without core having to
  // know what any of them are — the id is the driver's own vocabulary and is handed straight
  // back to its page.
  const [tab, setTab] = useState<string>("properties");
  const driver = project.drivers.find((d) => d.driver_id === device.driver_id);
  const bridge = device.parent ? project.devices.find((d) => d.id === device.parent) : null;
  const own = Object.keys(device.properties);
  const inherited = Object.entries(device.inherited).filter(([k]) => !own.includes(k));
  const isBridge = device.bindings.some((b) => b.kind === "bridge");
  // Every bridge this device could be behind. With more than one, which is which matters.
  const bridges = project.devices.filter((d) => d.driver_id === driver?.parent);
  // The near side of a foreign system: an adapter's own top-level device, not one of the
  // nodes behind it. Only this one has a process and a list of offers to show.
  // A radio under its adapter. The adapter itself is the parentless one and gets the pane
  // below instead — process health and the driver's own configuration, which are facts about
  // the system rather than about any one radio. See `Runtime::adapter_device`.
  const isCoordinator = driver?.runtime === "adapter" && device.parent !== null
    && project.devices.some((d) => d.id === device.parent && d.driver_id === device.driver_id);
  const isAdapter = driver?.runtime === "adapter" && device.parent === null;
  const saveContext = async (patch: Record<string, unknown>) => {
    const result = await api.updateDeviceContext(device.id, patch);
    if (result.error) toast.error(result.error); else refresh();
  };

  // Connections only where there is wiring to draw. A Hue bulb has no relays and no HDMI, and
  // an empty tab on every device is a tab nobody learns to ignore.
  const [wiring, setWiring] = useState<{ control: ControlConn[]; signal: SignalConn[] } | null>(null);
  const loadWiring = useCallback(async () => {
    try {
      const r = await api.connections(device.id);
      setWiring(r.error ? { control: [], signal: [] } : r);
    } catch { setWiring({ control: [], signal: [] }); }
  }, [device.id]);
  useEffect(() => { loadWiring(); }, [loadWiring]);
  // A sensor is a source even before its first report arrives: its Connections pane is where an
  // installer wires "someone is here → turn the lights on". A keypad declares no connections,
  // nor does a bulb — so having something to draw is wider than the manifest: it is anything
  // that can start a line or be driven by one.
  const hasWiring = (!!wiring && (wiring.control.length > 0 || wiring.signal.length > 0))
    || device.bindings.some((b) => b.kind === "sensor" || canSource(b) || DRIVABLE.has(b.kind));

  // Whether this device has driver-specific controls. Asked per device rather than read off
  // the project, because two devices sharing a driver can differ — a Zigbee coordinator offers
  // pairing while a sensor behind it offers a hold time. They live in Controls beside normal
  // proxy commands, rather than on a second, competing pane.
  const [actionNames, setActionNames] = useState<string[]>([]);
  useEffect(() => {
    let live = true;
    setActionNames([]);
    api.deviceActions(device.id)
      .then((r) => {
        if (!live) return;
        const names = (r.actions ?? []).map((a) => a.name);
        setActionNames(names);
      })
      .catch(() => { /* no extra controls rather than a red box */ });
    return () => { live = false; };
  }, [device.id]);

  // The sensor contract has protocol-neutral fallback commands. When a driver provides a
  // device-specific version (with its own range, converter and Send action), show that one
  // once rather than two controls that change the same setting.
  const hiddenCommands = [
    ...(actionNames.includes("set_presence_hold") ? ["set_hold_seconds"] : []),
    ...(actionNames.includes("set_presence_sensitivity") ? ["set_sensitivity"] : []),
  ];
  // Driver actions such as a presence hold are settings rather than proxy commands. Their last
  // reported values live on the binding, and Actions uses this merged view to open at the
  // setting actually in the sensor instead of a manifest's factory-default placeholder.
  const controlValues = useMemo(
    () => Object.assign({}, ...device.bindings.map((binding) => binding.values)),
    [device.bindings],
  );
  const sensorBindings = device.bindings.filter((binding) => binding.kind === "sensor");
  const commandBindings = device.bindings.filter((binding) =>
    binding.commands.some(
      (command) => !command.internal && !hiddenCommands.includes(command.name),
    ),
  );
  const hasRegularActions = actionNames.some((name) => name !== "remove_node");
  // The panes the driver ships, resolved for *this* device — an adapter offers different ones
  // from a radio under it, and both are the same driver. Read from the controller rather than
  // announced by the page at load, so the strip is right before four hundred kilobytes of
  // driver page has been fetched.
  const [driverTabs, setDriverTabs] =
    useState<{ id: string; title: string; block?: unknown[] }[]>([]);
  useEffect(() => {
    let live = true;
    setDriverTabs([]);
    api.deviceTabs(device.id)
      .then((r) => { if (live) setDriverTabs(r.tabs ?? []); })
      .catch(() => { /* A driver with no panes is the ordinary case, not a fault. */ });
    return () => { live = false; };
  }, [device.id]);

  // A declared pane called `properties` is not a tab of its own — it goes under the property
  // table, which is where somebody already looks for facts about a device.
  //
  // The case is a driver that has one or two things to show and no screen: an account a
  // controller created for itself, a firmware version, an address a service reported. A tab
  // apiece for those is a tab somebody has to find, next to a tab called Properties that is
  // exactly where they went looking. Only a declared one — a driver's own *page* on this pane
  // would be a document inside a form.
  const propertyBlocks = driverTabs.find((t) => t.id === "properties" && (t.block?.length ?? 0) > 0);
  const paneTabs = driverTabs.filter((t) => t.id !== "properties");

  const hasMeshRemoval = actionNames.includes("remove_node");
  // A keypad has no commands and no readings — it only reports. Its Controls tab held the test
  // events and nothing else, so with those gone it would open onto an empty pane, which reads
  // as a device that failed to load rather than one with nothing to drive.
  // An adapter with no screen of its own still needs somewhere for its health and its offers;
  // one that ships panes has them in the strip, and drawing the fallback underneath as well was
  // how the Zigbee coordinator said the same three things twice.
  const hasControls = sensorBindings.length > 0 || commandBindings.length > 0
    || ((isCoordinator || isAdapter) && paneTabs.length === 0)
    || hasRegularActions || hasMeshRemoval;

  // Which of the two a driver pane is. A tab that declared blocks is drawn by core; one that
  // declared none means "render the page I shipped".
  const pageTabs = paneTabs.filter((t) => !t.block?.length);
  const openDriverTab = tab.startsWith("driver:") ? tab.slice("driver:".length) : null;
  const declaredTab = paneTabs.find(
    (t) => t.id === openDriverTab && (t.block?.length ?? 0) > 0)?.id ?? null;
  const pageTab = pageTabs.some((t) => t.id === openDriverTab) ? openDriverTab : null;

  const tabs = [
    "properties",
    ...paneTabs.map((t) => `driver:${t.id}`),
    ...(hasControls ? ["controls"] as const : []),
    ...(device.bindings.length > 0 ? ["activity"] as const : []),
    ...(hasWiring ? ["connections"] as const : []),
    // Its own sheet for the things somebody actually debugs: a bridge, and anything reached
    // over IP on its own — a television, a receiver, an account. Not a bulb or a Pico behind a
    // hub, where the interesting log is the hub's and a tab on each of forty children is forty
    // tabs nobody opens. The level set here is the one the Logs page shows, because it is the
    // same value in core rather than a second copy — see `useDriverLevels`.
    ...(device.parent === null ? ["logs"] as const : []),
    // The driver's own documentation — how to pair it, what its properties mean, what it does
    // not do. It was a wall of unrendered Markdown at the bottom of Info, which is where
    // documentation goes to not be read.
    ...(driver?.readme ? ["docs"] as const : []),
  ] as const;

  // Selecting a different device keeps whichever tab was open, which is right until that device
  // does not have it — a receiver's Connections while an adapter is selected drew a pane with
  // no tab above it lit.
  const open = tabs.join();
  useEffect(() => {
    if (!open.split(",").includes(tab)) setTab("properties");
  }, [open, tab]);

  return (
    <>
      <div className="crumbs">
        <a onClick={onGone}>Project</a> <span>›</span>
        {bridge && <><a onClick={() => onOpenDevice(bridge.id)}>{bridge.name}</a> <span>›</span> </>}
        <b>{device.name}</b>
        {device.dummy
          ? <span className="tag">simulated</span>
          : project.testing_mode && <span className="tag warn">test</span>}
      </div>
      <Tabs value={tab} onChange={setTab}
            tabs={tabs.map((t) => ({
              id: t,
              label: t.startsWith("driver:")
                ? driverTabs.find((d) => `driver:${d.id}` === t)?.title ?? titled(t)
                : titled(t),
            }))} />

      <div className="panel-body">
        {/* A driver's pane is one of two things, and the difference is the whole point of the
            declarative path: a pane it *described* is drawn here in core's own components, and a
            pane it *wrote* is its own page in a frame. Most drivers should never need the
            second — it exists for the one whose screen is genuinely a program. */}
        {declaredTab && <DeclaredPane device={device.id} tab={declaredTab} refresh={refresh} />}

        {/* Mounted while the driver has a page pane at all, and hidden rather than unmounted
            when the strip is elsewhere. The frame holds a page the driver ships whole — the
            Zigbee one is four hundred kilobytes of converters table — and re-mounting it per
            tab would re-fetch and re-parse all of it on every click. */}
        {pageTabs.length > 0 && (
          <div style={{ display: pageTab ? "block" : "none" }}>
            <DriverUi driverId={device.driver_id} device={device.id}
                      pane={pageTab ?? pageTabs[0].id} />
          </div>
        )}
        {tab === "properties" && (
          <>
            <table className="pg">
              <thead><tr><th>Property</th><th>Value</th></tr></thead>
              <tbody>
                <Row label="Name" value={device.name}
                     onSave={(v) => api.renameDevice(device.id, v).then(refresh)} />
                {!isBridge && (
                  <SelectRow label="Room" value={String(room?.id ?? "")}
                             onSave={async (v) => {
                               const target = project.rooms.find(
                                 (candidate) => candidate.id === Number(v),
                               );
                               if (!target) return;
                               const result = await api.setDeviceRoom(device.id, target.title);
                               if (result.error) toast.error(result.error); else refresh();
                             }}
                             options={[
                               ...(!room ? [{ value: "", label: "Not in a room" }] : []),
                               ...project.rooms.map((candidate) => (
                                 { value: String(candidate.id), label: candidate.title }
                               )),
                             ]} />
                )}
                {/* A list where the driver named one, a box otherwise. "What is connected to
                    this input" was somebody spelling `chromecast` correctly from memory. */}
                {own.map((k) => {
                  const options = device.property_options?.[k];
                  return options?.length
                    ? <SelectRow key={k} label={k}
                                 value={String(device.properties[k] ?? "")}
                                 options={options.map((v) => ({ value: v, label: v }))}
                                 onSave={(v) => api.setProperty(device.id, k, v).then(refresh)} />
                    : <Row key={k} label={k}
                           value={String(device.properties[k] ?? "")}
                           secret={/password|token|key/i.test(k)}
                           onSave={(v) => api.setProperty(device.id, k, coerce(v)).then(refresh)} />;
                })}
              </tbody>
            </table>

            {/* What the driver has to say about this device, in core's own components. Under the
                table rather than above it: the rows above are what somebody set, and these are
                what came back. */}
            {propertyBlocks && (
              <DeclaredPane device={device.id} tab="properties" refresh={refresh} />
            )}

            {device.is_group && <NativeGroup device={device} />}

            {/* A bridge is plumbing: it sits in no room and is never named to the assistant,
                so spoken names and a description for it would go nowhere. */}
            {!isBridge && (
              <>
                <div className="section">Context for the assistant</div>
                <p className="hint">
                  Spoken names and details that identify this item or explain its role. These are
                  shown to the assistant with the live state and never sent to the driver.
                </p>
                <ContextFields aliases={device.aliases} description={device.description}
                               onSave={saveContext} />
              </>
            )}

            {/* A restored/imported project can still contain a device whose required properties
                are missing. The tree marks it; this is where the marking is answerable, rather
                than deleting the device and adding it again to get the questions back. */}
            {device.missing.length > 0 && driver && (
              <div className="unfinished">
                <TriangleAlert size={14} strokeWidth={2} />
                <span>
                  Not set up: no {device.missing.join(", ")}. Type them in above, or let the
                  driver find it.
                </span>
                <button className="act primary" onClick={() => onPair(device.id, driver)}>
                  Run setup
                </button>
              </div>
            )}

            {/* The other kind of unfinished, and the one nobody can type their way out of: the
                device is set up and answering, and will not accept the credential this
                controller holds. Whoever issued it was the device, so there is nothing to paste
                back in — pairing again is the only fix. Offered here as well as on the tree's
                mark, because this is where somebody ends up when they open the thing that is
                not working. */}
            {typeof device.refused === "number" && driver && (
              <div className="unfinished">
                <TriangleAlert size={14} strokeWidth={2} />
                <span>
                  Answering, and refusing this controller — HTTP {device.refused}. Its
                  credentials are no longer accepted: paired again somewhere else, revoked, or
                  expired.
                </span>
                <button className="act primary" onClick={() => onPair(device.id, driver)}>
                  Pair again
                </button>
              </div>
            )}

            {(device.dummy || project.testing_mode) && (
              <Simulate device={device} refresh={refresh} temporary={!device.dummy} />
            )}

            {/* What this device is, rather than what it is set to. Its own tab until now,
                which split one short page in two and made "which tab was the version on"
                a question. */}
            <div className="section">Driver</div>
            <table className="pg">
              <thead><tr><th>Driver</th><th>Value</th></tr></thead>
              <tbody>
                <Row label="Driver" value={driver?.name ?? device.driver_id} readOnly />
                <Row label="Id" value={device.driver_id} readOnly />
                <Row label="Version" value={driver?.version ?? "—"} readOnly />
                <Row label="Runtime" value={driver?.runtime ?? "—"} readOnly />
                <Row label="Origin" value={driver?.origin ?? "—"} readOnly />
                {device.simulated_from &&
                  <Row label="Copied from driver" value={device.simulated_from} readOnly />}
                <Row label="Provides" value={driver?.proxies.join(", ") ?? "—"} readOnly />
                {/* Which way in this unit uses. Only when the driver offers a choice: a
                    television reached one way has nothing to answer, and a row saying so is a
                    row that reads like a setting. A panel that speaks a security protocol on
                    one port and an automation protocol on another is the case — same driver,
                    same product, and only this says which one is in front of you. */}
                {(device.connections?.length ?? 0) > 1 && (
                  <tr>
                    <td className="k">Connection</td>
                    <td className="v">
                      <Picker value={device.connection ?? undefined}
                              options={device.connections!.map((c) => ({
                                id: c.id,
                                label: c.name,
                                hint: c.patched ? "wired to a port" : overWhat([c.kind]),
                              }))}
                              placeholder="not set"
                              onChange={async (id) => {
                                const r = await api.setDeviceConnection(device.id, id);
                                if (r.error) toast.error(r.error); else refresh();
                              }} />
                    </td>
                  </tr>
                )}
                {/* A combo jack: one socket, two contracts, decided by what was plugged into
                    it. Refused while something is wired to it, and the refusal names what to
                    unplug — see `Runtime::set_binding_type`. */}
                {device.bindings.filter((b) => (b.alternates?.length ?? 0) > 1).map((b) => (
                  <tr key={`alt-${b.id}`}>
                    <td className="k">{b.name}</td>
                    <td className="v">
                      <Picker value={b.kind}
                              options={b.alternates!.map((a) => ({
                                id: a.type,
                                label: a.title,
                              }))}
                              onChange={async (want) => {
                                const r = await api.setBindingType(b.id, want);
                                if (r.error) toast.error(r.error); else refresh();
                              }} />
                    </td>
                  </tr>
                ))}
                {bridge && <Row label="Behind" value={bridge.name} readOnly />}
                {device.children.length > 0 &&
                  <Row label="Devices behind it" value={String(device.children.length)} readOnly />}
                {device.driver_id === "juno.zigbee" && device.bindings.flatMap((binding) =>
                  zigbeeStats(binding.values).map(([label, value]) => (
                    <Row key={`zigbee-${binding.id}-${label}`}
                         label={device.bindings.length === 1 ? label : `${binding.name} ${label}`}
                         value={value} readOnly />
                  )),
                )}
              </tbody>
            </table>

            {/* Not a second copy of the bridge's settings. They are held once, on the bridge,
                and were listed here read-only on every device behind it — so a Hue bulb's
                properties page was mostly the bridge's address and application key, grayed
                out, above the two fields that are actually the bulb's. Say where they live
                and go there. */}
            {inherited.length > 0 && bridge && (
              <>
                <div className="section">Inherited</div>
                <p className="hint">
                  {inherited.length} setting{inherited.length === 1 ? "" : "s"} held on{" "}
                  <button className="link" onClick={() => onOpenDevice(bridge.id)}>
                    {bridge.name}
                  </button>
                  . Change them there and everything behind it follows.
                </p>
              </>
            )}

            {driver?.parent && (
              <>
                <div className="section">Bridge</div>
                <table className="pg">
                  <tbody>
                    <SelectRow label="Behind" value={String(device.parent ?? "")}
                               onSave={async (v) => {
                                 const r = await api.setParent(device.id, Number(v));
                                 if (r.error) toast.error(r.error); else refresh();
                               }}
                               options={[
                                 ...(!device.parent ? [{ value: "", label: "choose a bridge" }] : []),
                                 ...bridges.map((b) => ({ value: String(b.id), label: b.name })),
                               ]} />
                  </tbody>
                </table>
                {!device.parent && (
                  <p className="err" style={{ padding: "10px 14px" }}>
                    No bridge selected, so this device cannot reach anything.
                  </p>
                )}
              </>
            )}

            {isBridge && (
              <>
                <div className="section">Devices behind it</div>
                {isCoordinator ? (
                  // A mesh has nothing to browse. Its devices arrive by being paired, one at a
                  // time, and they show up under Controls — so sending somebody to a browse
                  // dialog here would offer them an empty list and no way to fill it.
                  <p className="hint">
                    This one pairs rather than browses: open the network in Controls,
                    put the device into pairing mode, and it appears there to be added.
                  </p>
                ) : (
                  <>
                    <p className="hint">
                      Lights, remotes and sensors — read straight off the bridge. Adding another
                      does not need pairing again.
                    </p>
                    <div className="toolbar" style={{ borderTop: 0, background: "transparent" }}>
                      <button className="act primary"
                              disabled={!room && project.rooms.length === 0}
                              onClick={() => driver && onBrowse(device.id, driver)}>
                        Add devices from this bridge
                      </button>
                    </div>
                  </>
                )}
              </>
            )}

            <div className="toolbar" style={{ borderTop: 0, background: "transparent" }}>
              {/* This used to call the API straight and report a refusal through the browser's
                  own `alert`, which in a dark UI looks like a phishing box and said only
                  "remove them first" — leaving the person to work out what "them" was. */}
              <button className="act danger" onClick={onRemove}>
                {device.children.length > 0
                  ? `Remove device and ${device.children.length} behind it`
                  : "Remove device"}
              </button>
            </div>
          </>
        )}

        {tab === "activity" && <DeviceActivity device={device} />}

        {tab === "connections" && (
          <ConnectionsGraph project={project} focus={device}
                            onAddDriver={(driverId) => onAddDriver(driverId, room)} />
        )}

        {tab === "controls" && (
          <>
            {/* A sensor answers its first question before it offers a setting: is it online and
                what did it most recently see? Settings and finally mesh removal follow below so
                a destructive action cannot sit between normal work. */}
            {sensorBindings.map((b) => (
              <div key={`status-${b.id}`} className="ctl-block">
                <div className="section" style={{ marginTop: 0 }}>
                  {classIcon(b.kind, 13)} {b.name}
                  <span className="tag">Status</span>
                  <span style={{ marginLeft: "auto", color: "var(--dim)" }}>{b.state}</span>
                </div>
                <Controls binding={b} project={project} refresh={refresh} showCommands={false} showReadings={false} />
                {device.driver_id === "juno.zigbee" && <ZigbeeSensorStats values={b.values} />}
              </div>
            ))}
            {(isCoordinator || isAdapter) && driverTabs.length === 0 && (
              <div className="ctl-block">
                <AdapterTab device={device} project={project} refresh={refresh} />
              </div>
            )}
            {hasRegularActions && (
              <div className="ctl-block">
                <div className="section" style={{ marginTop: 0 }}>
                  Device controls
                </div>
                <Actions device={device.id} settings={controlValues} mode="regular" onRan={refresh}
                         onRemoved={() => { onGone(); refresh(); }} />
              </div>
            )}
            {/* The heading names which binding these controls drive, which is worth saying on a
                television — a `tv` and a `media_player` in one device, with a card each and no
                other way to tell whose Play button is whose. On a device with one binding it
                repeats the breadcrumb directly above it, so it is not drawn. */}
            {commandBindings.map((b) => (
              <div key={`controls-${b.id}`} className="ctl-block">
                {commandBindings.length > 1 && (
                  <div className="section" style={{ marginTop: 0 }}>
                    {classIcon(b.kind, 13)} {b.name}
                    <span className="tag">{b.kind}</span>
                    <span style={{ marginLeft: "auto", color: "var(--dim)" }}>{b.state}</span>
                  </div>
                )}
                <Controls binding={b} project={project} refresh={refresh}
                          hiddenCommands={hiddenCommands} showReadings={false} />
              </div>
            ))}
            {hasMeshRemoval && (
              <div className="ctl-block">
                <div className="section" style={{ marginTop: 0 }}>Leave mesh</div>
                <Actions device={device.id} settings={controlValues} mode="destructive" onRan={refresh}
                         onRemoved={() => { onGone(); refresh(); }} />
              </div>
            )}
          </>
        )}

        {tab === "logs" && (
          <SystemLogs project={project} only={{
            driver: device.driver_id,
            // This device and whatever hangs off it: a bridge's tab has to carry core's account
            // of its children, which is where "the bulb stopped answering" is said.
            devices: [device.id, ...project.devices.filter((d) => d.parent === device.id)
                                                   .map((d) => d.id)],
          }} />
        )}

        {tab === "docs" && driver?.readme && <Markdown text={driver.readme} />}
      </div>
    </>
  );
}

/** Zigbee reports LQI on the radio frame, on a 0–255 scale. It is identity and connectivity
 * telemetry, so it belongs in Info rather than beside controls or a simulated event. */
function linkQuality(raw: unknown) {
  const value = Number(raw);
  if (!Number.isFinite(value) || value < 0) return "not reported yet";
  const lqi = Math.min(255, Math.round(value));
  return `${lqi}/255 (${Math.round((lqi / 255) * 100)}%)`;
}

function ZigbeeSensorStats({ values }: { values: Record<string, unknown> }) {
  const stats = zigbeeStats(values);
  return (
    <table className="pg" style={{ marginTop: 8 }}>
      <tbody>
        {stats.map(([label, value]) => (
          <Row key={label} label={label} value={value} readOnly />
        ))}
      </tbody>
    </table>
  );
}

function zigbeeStats(values: Record<string, unknown>): [string, string][] {
  const out: [string, string][] = [["Link quality", linkQuality(values.linkquality)]];
  const add = (key: string, label: string, render: (value: unknown) => string = String) => {
    const value = values[key];
    if (value !== undefined && value !== null) out.push([label, render(value)]);
  };
  add("battery", "Battery", (value) => `${value}%`);
  add("voltage", "Battery voltage", (value) => `${value} mV`);
  add("battery_low", "Battery low", yesNo);
  add("tamper", "Tamper", yesNo);
  add("occupancy_sensitivity", "Sensitivity", titleCase);
  add("occupancy_timeout", "Presence hold", seconds);
  add("motion_timeout", "Motion hold", seconds);
  add("illumination", "Illumination", titleCase);
  if (values.illuminance_lux !== undefined && values.illuminance_lux !== null) {
    add("illuminance_lux", "Illuminance", (value) => `${value} lx`);
  } else {
    add("illuminance", "Illuminance", (value) => `${value} lx`);
  }
  add("device_temperature", "Device temperature", (value) => `${value} °C`);
  add("power_outage_count", "Power outages");
  add("power_source", "Power source");
  add("software_build_id", "Firmware");
  add("last_seen", "Last seen", localTime);
  add("last_report", "Last report", localTime);
  return out;
}

const yesNo = (value: unknown) => value ? "Yes" : "No";
const titleCase = (value: unknown) => {
  const text = String(value);
  return text ? text[0].toUpperCase() + text.slice(1) : text;
};
const seconds = (value: unknown) => `${value} s`;
const localTime = (value: unknown) => {
  const date = new Date(Number(value));
  return Number.isNaN(date.getTime()) ? String(value) : date.toLocaleString();
};
