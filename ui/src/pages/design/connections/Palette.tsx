import { useMemo, useState } from "react";
import { DeviceNode, GATE_OPS, GateNode, RoomNode } from "./nodes";
import type { RoomData, GateData } from "./sockets";
import type { Gate } from "../../../lib/doc";
import type { Command, DeviceWiring, Project } from "../../../api";
import { roomName } from "../../../lib/project";
import { deviceData } from "./build";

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
    return project.devices
      .filter((d) => !needle || `${d.name} ${roomName(project, d, "")}`.toLowerCase()
        .includes(needle))
      .map((d) => ({
        device: d,
        data: deviceData(project, wiring.find((w) => w.device === d.id), d,
                         { onPick: () => {}, preview: true }),
      }));
  }, [project, wiring, q]);

  const roomControls = useMemo(() => {
    const needle = q.trim().toLowerCase();
    return project.rooms.flatMap((room) => roomCommands
      .filter((command) => !needle ||
        `${room.title} ${command.title} ${command.name}`.toLowerCase().includes(needle))
      .map((command) => ({ room, command })));
  }, [project.rooms, roomCommands, q]);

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
        <>
          <input className="palette-search" placeholder="Search room controls" value={q}
                 onChange={(e) => setQ(e.target.value)} />
          <div className="palette-body blocks scroll">
          {roomControls.map(({ room, command }) =>
            block(`${room.id}-${command.name}`,
              { kind: "room", id: room.id, command: command.name, title: command.title },
              <RoomNode id={`palette-room-${room.id}-${command.name}`} type="room" zIndex={0}
                        isConnectable={false} positionAbsoluteX={0} positionAbsoluteY={0}
                        dragging={false} selectable={false} deletable={false} draggable={false}
                        selected={false}
                        data={{ onPick: () => {}, room: room.id, label: room.title,
                                command: command.name, title: command.title,
                                preview: true } satisfies RoomData as never} />))}
          {project.rooms.length === 0 && (
            <p className="hint" style={{ padding: 0 }}>No rooms yet.</p>
          )}
          {project.rooms.length > 0 && roomControls.length === 0 && (
            <p className="hint" style={{ padding: 0 }}>Nothing matches.</p>
          )}
          </div>
        </>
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
