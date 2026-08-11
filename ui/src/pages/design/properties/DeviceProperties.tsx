import { useCallback, useEffect, useMemo, useState } from "react";
import { TriangleAlert } from "lucide-react";
import {
  api, type ControlConn, type Device, type Driver, type Project, type Room, type SignalConn,
} from "../../../api";
import { DRIVABLE, canSource } from "../../../lib/links";
import { coerce } from "../../../lib/project";
import { classIcon } from "../../../components/icons";
import { Markdown } from "../../../components/Markdown";
import { Tabs, titled } from "../../../components/Tabs";
import { Actions } from "../Actions";
import { AdapterTab } from "../AdapterTab";
import { Controls } from "../controls/Controls";
import { ConnectionsGraph } from "../connections/ConnectionsGraph";
import { Row } from "./PropertyRow";
import { Simulate } from "./Simulate";

export function DeviceProperties({ device, project, refresh, room, onBrowse, onPair, onAddDriver,
                            onGone }: {
  device: Device; project: Project; refresh: () => void; room: Room | null;
  onBrowse: (device: number, driver: Driver) => void;
  /** Run the driver's own setup and write the answers onto this device. */
  onPair: (device: number, driver: Driver) => void;
  /** Add a driver dropped onto the connections canvas — into this device's room. */
  onAddDriver: (driverId: string, room: Room | null) => void;
  onGone: () => void;
}) {
  const [tab, setTab] =
    useState<
      "properties" | "controls" | "info" | "connections" | "docs"
    >("properties");
  const driver = project.drivers.find((d) => d.driver_id === device.driver_id);
  const bridge = device.parent ? project.devices.find((d) => d.id === device.parent) : null;
  const own = Object.keys(device.properties);
  const inherited = Object.entries(device.inherited).filter(([k]) => !own.includes(k));
  const isBridge = device.bindings.some((b) => b.kind === "bridge");
  // Every bridge this device could be behind. With more than one, which is which matters.
  const bridges = project.devices.filter((d) => d.driver_id === driver?.parent);
  // The near side of a foreign system: an adapter's own top-level device, not one of the
  // nodes behind it. Only this one has a process and a list of offers to show.
  const isCoordinator = driver?.runtime === "adapter" && device.parent === null;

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
    binding.commands.some((command) => !hiddenCommands.includes(command.name)),
  );
  const hasRegularActions = actionNames.some((name) => name !== "remove_node");
  const hasMeshRemoval = actionNames.includes("remove_node");
  // A keypad has no commands and no readings — it only reports. Its Controls tab held the test
  // events and nothing else, so with those gone it would open onto an empty pane, which reads
  // as a device that failed to load rather than one with nothing to drive.
  const hasControls = sensorBindings.length > 0 || commandBindings.length > 0
    || isCoordinator || hasRegularActions || hasMeshRemoval;

  const tabs = [
    "properties",
    ...(hasControls ? ["controls"] as const : []),
    ...(hasWiring ? ["connections"] as const : []),
    "info",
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
        Project <span>›</span>
        {bridge && <>{bridge.name} <span>›</span> </>}
        <b>{device.name}</b>
      </div>
      <Tabs value={tab} onChange={setTab}
            tabs={tabs.map((t) => ({ id: t, label: titled(t) }))} />

      <div className="panel-body">
        {tab === "properties" && (
          <>
            <table className="pg">
              <thead><tr><th>Property</th><th>Value</th></tr></thead>
              <tbody>
                <Row label="Name" value={device.name}
                     onSave={(v) => api.renameDevice(device.id, v).then(refresh)} />
                {own.map((k) => (
                  <Row key={k} label={k}
                       value={String(device.properties[k] ?? "")}
                       secret={/password|token|key/i.test(k)}
                       onSave={(v) => api.setProperty(device.id, k, coerce(v)).then(refresh)} />
                ))}
              </tbody>
            </table>

            {/* Added without being set up — Skip setup, or a driver whose flow was cancelled.
                The tree marks it; this is where the marking is answerable, rather than
                deleting the device and adding it again to get the questions back. */}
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

            {project.dev && driver?.origin === "dummy" && (
              <Simulate device={device} refresh={refresh} />
            )}

            {inherited.length > 0 && (
              <>
                <div className="section">From {bridge?.name ?? "its bridge"}</div>
                <p className="hint">
                  Held once on the bridge. Change it there and everything behind it follows —
                  which is why these are not editable here.
                </p>
                <table className="pg">
                  <tbody>
                    {inherited.map(([k, v]) => (
                      <tr key={k} className="inherited">
                        <td className="k">{k}</td>
                        <td className="v">
                          <div className="ro">
                            {/password|token|key/i.test(k) ? "••••••" : String(v)}
                          </div>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </>
            )}

            {driver?.parent && (
              <>
                <div className="section">Bridge</div>
                <table className="pg">
                  <tbody>
                    <tr>
                      <td className="k">Behind</td>
                      <td className="v">
                        <select value={device.parent ?? ""}
                                onChange={async (e) => {
                                  const r = await api.setParent(device.id, Number(e.target.value));
                                  if (r.error) alert(r.error); else refresh();
                                }}>
                          <option value="" disabled>choose a bridge</option>
                          {bridges.map((b) => (
                            <option key={b.id} value={b.id}>{b.name}</option>
                          ))}
                        </select>
                      </td>
                    </tr>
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
              <button className="act danger" onClick={async () => {
                const r = await api.removeDevice(device.id);
                if (r.error) alert(r.error); else { onGone(); refresh(); }
              }}>Remove device</button>
            </div>
          </>
        )}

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
                <Controls binding={b} project={project} refresh={refresh} showCommands={false} />
              </div>
            ))}
            {isCoordinator && (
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

        {tab === "info" && (
          <>
            <table className="pg">
              <thead><tr><th>Driver</th><th>Value</th></tr></thead>
              <tbody>
                <Row label="Driver" value={driver?.name ?? device.driver_id} readOnly />
                <Row label="Id" value={device.driver_id} readOnly />
                <Row label="Version" value={driver?.version ?? "—"} readOnly />
                <Row label="Runtime" value={driver?.runtime ?? "—"} readOnly />
                <Row label="Origin" value={driver?.origin ?? "—"} readOnly />
                <Row label="Provides" value={driver?.proxies.join(", ") ?? "—"} readOnly />
                {bridge && <Row label="Behind" value={bridge.name} readOnly />}
                {device.children.length > 0 &&
                  <Row label="Devices behind it" value={String(device.children.length)} readOnly />}
                {device.driver_id === "juno.zigbee" && device.bindings.map((binding) => (
                  <Row key={`linkquality-${binding.id}`}
                       label={device.bindings.length === 1
                         ? "Link quality"
                         : `${binding.name} link quality`}
                       value={linkQuality(binding.values.linkquality)} readOnly />
                ))}
              </tbody>
            </table>
          </>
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
