import { useMemo, useState } from "react";
import { DeviceNode, GATE_OPS, GateNode, RoomNode } from "./nodes";
import type { DeviceData, RoomData, GateData } from "./nodes";
import type { Gate } from "./doc";
import { DRIVABLE, canSource, keyList } from "./buttonlink";
import type { Binding, Command, Device, DeviceWiring, Project } from "./api";

/** What can be dragged onto the connections canvas.
 *
 *  A drop-up rather than a strip along the top: the canvas is the pane, and a palette that is
 *  only open while you are reaching into it costs the drawing nothing the rest of the time.
 *
 *  Every entry is the *actual node* the canvas will draw, rendered smaller and with nothing to
 *  drag from. A palette that drew its own tidier version of a device was a palette that lied —
 *  you picked one picture and got another — and the two drifted the first time a socket was
 *  added to one of them.
 */
export type Dropped =
  | { kind: "device"; id: number }
  | { kind: "room"; id: number; command: string; title: string }
  | { kind: "logic"; op: Gate["op"] };

/** The payload a palette block carries. Read by the canvas's drop handler. */
export const PALETTE_MIME = "application/juno-block";

/** The sockets a device box shows, built the way the canvas builds them. Passing the wiring in
 *  means the preview has the receiver's eleven inputs on it, not a guess at them. */
function deviceData(project: Project, wiring: DeviceWiring | undefined, d: Device): DeviceData {
  const sourceEdges = (b: Binding) =>
    b.kind === "keypad" ? [] : (b.states ?? [])
      .filter((st) => st.type === "bool" && st.key !== "online")
      .flatMap((st) => [
        { key: st.key, to: true, label: st.title, binding: b.id },
        { key: st.key, to: false, label: `Not ${st.title.toLowerCase()}`, binding: b.id },
      ]);
  return {
    onPick: () => {},
    label: d.name,
    keys: d.bindings.filter((b) => b.kind === "keypad")
      .flatMap((b) => keyList(b).map((k) => ({ ...k, binding: b.id }))),
    edges: d.bindings.flatMap(sourceEdges),
    loads: d.bindings.filter((b) => DRIVABLE.has(b.kind))
      .map((b) => ({ id: b.id, name: b.name, kind: b.kind })),
    room: project.rooms.find((r) => d.bindings.some((b) => r.bindings.includes(b.id)))?.title
      ?? "no room",
    focused: false,
    signal: wiring?.signal ?? [],
    control: wiring?.control ?? [],
    ports: d.bindings.filter((b) => CONTROL_PROXIES.has(b.kind))
      .map((b) => ({ id: b.id, name: b.name, kind: b.kind })),
    preview: true,
  };
}

const CONTROL_PROXIES = new Set(["relay", "contact", "ir_out", "serial_port"]);

export function Palette({ project, wiring, roomCommands, showLogic, onPick, onClose }: {
  project: Project;
  wiring: DeviceWiring[];
  roomCommands: Command[];
  /** Logic and room control only mean anything on a drawing that has a button link in it —
   *  a cable does not have conditions, and a room is not something an HDMI output reaches. */
  showLogic: boolean;
  /** Clicking a block places it too. Dragging says *where*; clicking says *what*, and it is the
   *  only one of the two a keyboard can do. */
  onPick: (what: Dropped) => void;
  onClose: () => void;
}) {
  const [tab, setTab] = useState<"logic" | "rooms" | "devices">(
    showLogic ? "logic" : "devices");
  const [q, setQ] = useState("");

  const devices = useMemo(() => {
    const needle = q.trim().toLowerCase();
    const roomOf = (d: Device) =>
      project.rooms.find((r) => d.bindings.some((b) => r.bindings.includes(b.id)));
    return project.devices
      .filter((d) => !needle || `${d.name} ${roomOf(d)?.title ?? ""}`.toLowerCase()
        .includes(needle))
      .map((d) => ({
        device: d,
        data: deviceData(project, wiring.find((w) => w.device === d.id), d),
      }));
  }, [project, wiring, q]);

  const drag = (e: React.DragEvent, what: Dropped) => {
    e.dataTransfer.setData(PALETTE_MIME, JSON.stringify(what));
    e.dataTransfer.effectAllowed = "copy";
  };

  /** One entry: the box as it will be drawn, wrapped in the thing you press or drag. */
  const block = (key: string, what: Dropped, node: React.ReactNode) => (
    <button key={key} type="button" className="block" draggable
            onDragStart={(e) => drag(e, what)} onClick={() => onPick(what)}>
      <span className="block-node">{node}</span>
    </button>
  );

  const tabs = [
    ...(showLogic ? [{ id: "logic" as const, label: "Logic" },
                     { id: "rooms" as const, label: "Room control" }] : []),
    { id: "devices" as const, label: "Devices" },
  ];

  return (
    <div className="palette" role="dialog" aria-label="Blocks">
      <div className="palette-tabs">
        {tabs.map((t) => (
          <button key={t.id} className={tab === t.id ? "on" : ""}
                  aria-pressed={tab === t.id}
                  onClick={() => setTab(t.id)}>{t.label}</button>
        ))}
        <span className="grow" />
        <button className="act quiet" aria-label="Close" onClick={onClose}>✕</button>
      </div>

      {tab === "logic" && showLogic && (
        <div className="palette-body blocks">
          {GATE_OPS.map((o) => block(o.op, { kind: "logic", op: o.op },
            <GateNode id={`palette-${o.op}`} type="gate" zIndex={0} isConnectable={false}
                      positionAbsoluteX={0} positionAbsoluteY={0} dragging={false}
                      selectable={false} deletable={false} draggable={false} selected={false}
                      data={{ op: o.op, terms: [], pending: true, preview: true,
                              onOp: () => {} } satisfies GateData as never} />))}
        </div>
      )}

      {tab === "rooms" && showLogic && (
        <div className="palette-body blocks scroll">
          {project.rooms.flatMap((r) =>
            roomCommands.map((c) => block(`${r.id}-${c.name}`,
              { kind: "room", id: r.id, command: c.name, title: c.title },
              <RoomNode id={`palette-room-${r.id}-${c.name}`} type="room" zIndex={0}
                        isConnectable={false} positionAbsoluteX={0} positionAbsoluteY={0}
                        dragging={false} selectable={false} deletable={false} draggable={false}
                        selected={false}
                        data={{ onPick: () => {}, room: r.id, label: r.title,
                                command: c.name, title: c.title,
                                preview: true } satisfies RoomData as never} />)))}
          {project.rooms.length === 0 && (
            <p className="hint" style={{ padding: 0 }}>No rooms yet.</p>
          )}
        </div>
      )}

      {tab === "devices" && (
        <>
          <input className="palette-search" placeholder="Search devices" value={q}
                 onChange={(e) => setQ(e.target.value)} />
          <div className="palette-body blocks scroll">
            {devices.map(({ device, data }) => block(String(device.id),
              { kind: "device", id: device.id },
              <DeviceNode id={String(device.id)} type="device" zIndex={0} isConnectable={false}
                          positionAbsoluteX={0} positionAbsoluteY={0} dragging={false}
                          selectable={false} deletable={false} draggable={false}
                          selected={false} data={data as never} />))}
            {devices.length === 0 && <p className="hint" style={{ padding: 0 }}>Nothing.</p>}
          </div>
        </>
      )}
    </div>
  );
}

/** Whether a device is worth offering at all — the same test the canvas uses to decide a box
 *  has something to wire. */
export const wirable = (d: Device, wired: boolean) =>
  wired || d.bindings.some((b) => canSource(b) || DRIVABLE.has(b.kind));
