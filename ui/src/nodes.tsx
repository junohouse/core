import { createContext, useContext } from "react";
import { Handle, Position, type NodeProps } from "@xyflow/react";
import {
  Antenna, AudioLines, Blinds, Braces, Cable, CircleDot, CircuitBoard, Cpu, House, Lamp,
  Lightbulb, Lock, MonitorPlay, Network, Parentheses, Plug, RadioTower, Slash, Speaker,
  ToggleRight, Waves,
} from "lucide-react";
import type { LucideIcon } from "lucide-react";
import type { Gate } from "./doc";

/** The boxes on the connections canvas.
 *
 *  Their own module because two things draw them: the canvas, and the palette you add them
 *  from. A palette that drew its own smaller, tidier version of a device was a palette that
 *  lied — you picked one picture and got another — and the two drifted the first time a socket
 *  was added to one of them.
 */

/** One end of a line, named the way the handles are.
 *
 *  `cls` is the HDMI/STEREO class for a signal socket, the relay/ir_out kind for a control
 *  one, the keypad binding for a key, `<state>:<0|1>` for a sensor's edge, the room command
 *  for a room, and the node id for a gate. */
export type Socket = {
  /** The device this is on. Rooms use the negative of their id and gates use 0, so one number
   *  answers "is this the same box" for all three. */
  device: number;
  kind:
    | "sig-in" | "sig-out" | "ctl" | "port" | "btn" | "edge" | "load" | "room"
    | "gate-when" | "gate-if" | "gate-out";
  id: number;
  name: string;
  cls: string;
  /** What this line does, for a socket that already has one — "Press · Toggle". Only a button
   *  link carries anything; a cable is only ever plugged in or not. */
  note?: string;
  /** Which link this end belongs to. Two lines can run from one key to one lamp, so cutting
   *  has to name the one being cut rather than the pair of ends. */
  linkId?: number;
};

/** The socket a line is being drawn from, while it is being drawn.
 *
 *  In context rather than in node data: every socket on screen has to restyle the moment a
 *  drag starts, and pushing new node data to do that would tear the graph down mid-gesture —
 *  which is the bug that made connections impossible in the first place.
 */
export const Drawing = createContext<Socket | null>(null);

/** Will a line from `from` land here? The same rule the server enforces, said in the drawing
 *  so that a socket which cannot take the line is crossed out before anybody tries. */
export function canJoin(from: Socket | null, to: Socket): boolean {
  if (!from) return true;
  if (from.device === to.device) return false;
  switch (from.kind) {
    case "sig-out": return to.kind === "sig-in" && to.cls === from.cls;
    case "sig-in": return to.kind === "sig-out" && to.cls === from.cls;
    case "port": return to.kind === "ctl" && to.cls === from.cls;
    case "ctl": return to.kind === "port" && to.cls === from.cls;
    // A source drives a load or a whole room, or goes through a gate on the way. Only a state
    // can be a *condition*: "the light is on" is something that holds, where a key press is
    // something that happens once and is over.
    case "btn": return to.kind === "load" || to.kind === "room" || to.kind === "gate-when";
    case "edge":
      return to.kind === "load" || to.kind === "room"
        || to.kind === "gate-when" || to.kind === "gate-if";
    case "load": case "room":
      return to.kind === "btn" || to.kind === "edge" || to.kind === "gate-out";
    case "gate-when": return to.kind === "btn" || to.kind === "edge";
    case "gate-if": return to.kind === "edge";
    case "gate-out": return to.kind === "load" || to.kind === "room";
  }
}

/** An icon per connection class and per control kind.
 *
 *  A node is a column of a dozen sockets whose names are all "HDMI 3" — the class is the thing
 *  that tells one row from another at a glance, and a glyph reads faster than five capitals.
 *  The word stays beside it: a diagram nobody can search is worse than a wordy one, and
 *  nothing here is obvious enough to stand alone.
 */
export const CLASS_ICONS: Record<string, LucideIcon> = {
  // Signal — the classes in §2 of the architecture.
  HDMI: MonitorPlay,
  HDMI_ARC: MonitorPlay,
  STEREO: AudioLines,
  DIGITAL_OPTICAL: Waves,
  DIGITAL_COAX: Waves,
  COMPONENT: Cable,
  COMPOSITE: Cable,
  RF_CABLE: Antenna,
  SPEAKER: Speaker,
  DANTE: Network,
  // Control — what a driver asks for rather than what a cable carries.
  relay: ToggleRight,
  contact: CircuitBoard,
  ir_out: RadioTower,
  serial_port: Cpu,
  // A load a button drives, keyed by its proxy.
  light: Lightbulb,
  switch: Lamp,
  blind: Blinds,
  lock: Lock,
};

export function ClassIcon({ cls }: { cls: string }) {
  const Icon = CLASS_ICONS[cls] ?? Plug;
  return <Icon size={11} strokeWidth={1.9} className="gicon" />;
}

export type DeviceData = {
  onPick: (s: Socket) => void;
  label: string;
  keys: { key: number; label: string; binding: number }[];
  edges: { key: string; to: boolean; label: string; binding: number }[];
  loads: { id: number; name: string; kind: string }[];
  room: string;
  focused: boolean;
  signal: { id: number; dir: "provider" | "consumer"; class: string; name: string }[];
  control: { id: number; kind: string; name: string; required: boolean }[];
  ports: { id: number; name: string; kind: string }[];
  /** Drawn in the palette rather than on the canvas: same box, no handles to drag from and
   *  nothing to click. */
  preview?: boolean;
};

export type RoomData = {
  onPick: (s: Socket) => void;
  room: number;
  label: string;
  /** Which of the room's commands this box is. One box per endpoint — "Cinema · all lights
   *  on" — because that is the thing an installer draws a line to. */
  command: string;
  title: string;
  preview?: boolean;
};

export type GateData = {
  op: Gate["op"];
  /** What is wired into it, in words, for the times the sensor itself is off screen. */
  terms: string[];
  onOp: (op: Gate["op"]) => void;
  /** Drawn but not yet part of a rule — no trigger, or nothing it drives, or nothing in it. */
  pending: boolean;
  preview?: boolean;
};

/** One box. Inputs and things it needs down the left, outputs and ports it offers down the
 *  right — the way a rack diagram is drawn, signal travelling left to right. */
export function DeviceNode({ id, data }: NodeProps) {
  const d = data as unknown as DeviceData;
  const device = Number(id);
  const drawing = useContext(Drawing);
  const ins = d.signal.filter((s) => s.dir === "consumer");
  const outs = d.signal.filter((s) => s.dir === "provider");

  // The label is a button, so a socket can be reached with Tab and opened with Enter — the
  // handle beside it stays the thing you drag. Everything drawable by dragging is drawable
  // without a pointer at all, which is the difference between a diagram and a mouse toy.
  const port = (s: Socket, cls: string, children: React.ReactNode) => (
    <button type="button" className={"gport-btn " + cls}
            title={d.preview ? undefined : "Connect…"} tabIndex={d.preview ? -1 : 0}
            onClick={(e) => { e.stopPropagation(); if (!d.preview) d.onPick(s); }}>
      {children}
    </button>
  );
  const grip = (type: "source" | "target", id: string) =>
    d.preview ? null
      : <Handle type={type} position={type === "source" ? Position.Right : Position.Left}
                id={id} />;

  // While a line is being drawn, every socket says whether it will take it — see `canJoin`.
  const mark = (s: Socket) =>
    !drawing || d.preview ? "" : canJoin(drawing, s) ? " ok" : " no";

  return (
    <div className={"gnode" + (d.focused ? " focused" : "")}>
      <div className="gnode-head">
        <b>{d.label}</b>
        <span className="sub">{d.room}</span>
      </div>
      <div className="gnode-body">
        <div className="gnode-col">
          {ins.map((s) => (
            <div className={"gport in" + mark(sig(device, s, "sig-in"))} key={`i${s.id}`}>
              {grip("target", `sig-in-${s.id}`)}
              {port({ device, kind: "sig-in", id: s.id, name: s.name, cls: s.class }, "",
                    <><ClassIcon cls={s.class} /><span>{s.name}</span>
                      <i className="gclass">{s.class}</i></>)}
            </div>
          ))}
          {d.control.map((c) => (
            <div className={"gport in ctl" + (c.required ? " needed" : "")
                           + mark({ device, kind: "ctl", id: c.id, name: c.name, cls: c.kind })}
                 key={`c${c.id}`}>
              {grip("target", `ctl-${c.id}`)}
              {port({ device, kind: "ctl", id: c.id, name: c.name, cls: c.kind }, "",
                    <><ClassIcon cls={c.kind} /><span>{c.name}</span>
                      <i className="gclass">{c.kind}</i></>)}
            </div>
          ))}
          {d.loads.map((l) => (
            <div className={"gport in load"
                           + mark({ device, kind: "load", id: l.id, name: l.name, cls: l.kind })}
                 key={`l${l.id}`}>
              {grip("target", `load-${l.id}`)}
              {port({ device, kind: "load", id: l.id, name: l.name, cls: l.kind }, "",
                    <><ClassIcon cls={l.kind} /><span>{l.name}</span>
                      <i className="gclass">{l.kind}</i></>)}
            </div>
          ))}
        </div>
        <div className="gnode-col right">
          {outs.map((s) => (
            <div className={"gport out" + mark(sig(device, s, "sig-out"))} key={`o${s.id}`}>
              {port({ device, kind: "sig-out", id: s.id, name: s.name, cls: s.class }, "",
                    <><i className="gclass">{s.class}</i><span>{s.name}</span>
                      <ClassIcon cls={s.class} /></>)}
              {grip("source", `sig-out-${s.id}`)}
            </div>
          ))}
          {d.ports.map((p) => (
            <div className={"gport out ctl"
                           + mark({ device, kind: "port", id: p.id, name: p.name, cls: p.kind })}
                 key={`p${p.id}`}>
              {port({ device, kind: "port", id: p.id, name: p.name, cls: p.kind }, "",
                    <><i className="gclass">{p.kind}</i><span>{p.name}</span>
                      <ClassIcon cls={p.kind} /></>)}
              {grip("source", `port-${p.id}`)}
            </div>
          ))}
          {/* A key is an output: the press leaves the keypad and arrives at the load. */}
          {/* A sensor's edges: two sockets a state, because "motion" and "clear" are two
              lines an installer draws, not one line with a setting. */}
          {d.edges.map((e) => (
            <div className={"gport out btn"
                           + mark({ device, kind: "edge", id: e.binding, name: e.label,
                                    cls: `${e.key}:${e.to ? 1 : 0}` })}
                 key={`e${e.binding}-${e.key}-${e.to}`}>
              {port({ device, kind: "edge", id: e.binding, name: e.label,
                      cls: `${e.key}:${e.to ? 1 : 0}` }, "",
                    <><i className="gclass">{e.to ? "on" : "off"}</i><span>{e.label}</span>
                      <CircleDot size={11} strokeWidth={1.9} className="gicon" /></>)}
              {grip("source", `edge-${e.binding}-${e.key}-${e.to ? 1 : 0}`)}
            </div>
          ))}
          {d.keys.map((k) => (
            <div className={"gport out btn"
                           + mark({ device, kind: "btn", id: k.key, name: k.label,
                                    cls: String(k.binding) })}
                 key={`k${k.binding}-${k.key}`}>
              {port({ device, kind: "btn", id: k.key, name: k.label, cls: String(k.binding) },
                    "", <><i className="gclass">key</i><span>{k.label}</span>
                          <CircleDot size={11} strokeWidth={1.9} className="gicon" /></>)}
              {grip("source", `btn-${k.binding}-${k.key}`)}
            </div>
          ))}
        </div>
      </div>
    </div>
  );
}

/** A room command, as one box with one socket.
 *
 *  One box per command rather than one box with thirteen sockets: "Cinema · all lights on" is
 *  a thing somebody draws a line to, and a room box with every command it has would be a menu
 *  drawn as hardware. Draw two of them and the room appears twice, which is right — they are
 *  two different endpoints. */
export function RoomNode({ data }: NodeProps) {
  const d = data as unknown as RoomData;
  const socket: Socket = {
    device: -d.room, kind: "room", id: d.room, name: d.title, cls: d.command,
  };
  const drawing = useContext(Drawing);
  const mark = !drawing || d.preview ? "" : canJoin(drawing, socket) ? " ok" : " no";

  return (
    <div className="gnode room">
      <div className="gnode-head">
        <b>{d.label}</b>
        <span className="sub">room</span>
      </div>
      <div className={"gport in load" + mark}>
        {!d.preview && <Handle type="target" position={Position.Left}
                               id={`room-${d.room}-${d.command}`} />}
        <button type="button" className="gport-btn" title={d.preview ? undefined : "Connect…"}
                tabIndex={d.preview ? -1 : 0}
                onClick={(e) => { e.stopPropagation(); if (!d.preview) d.onPick(socket); }}>
          <House size={11} strokeWidth={1.9} className="gicon" />
          <span>{d.title}</span>
        </button>
      </div>
    </div>
  );
}

export const GATE_OPS: { op: Gate["op"]; label: string; hint: string; icon: LucideIcon }[] = [
  { op: "all", label: "All of", hint: "every condition holds", icon: Braces },
  { op: "any", label: "Any of", hint: "one is enough", icon: Parentheses },
  { op: "not", label: "Not", hint: "the opposite", icon: Slash },
];

/** A gate on a line: what has to be true for the press — or the motion — to do anything.
 *
 *  Three sockets and a sentence: *when* this happens, *if* these hold, *then* do that. The
 *  conditions are lines drawn from the same state sockets a sensor already offers as sources,
 *  because "there is motion" and "when motion starts" are the same fact read two ways. */
export function GateNode({ data }: NodeProps) {
  const d = data as unknown as GateData;
  const drawing = useContext(Drawing);
  const here = (kind: "gate-when" | "gate-if" | "gate-out"): Socket =>
    ({ device: 0, kind, id: 0, name: kind, cls: "" });
  const mark = (kind: "gate-when" | "gate-if" | "gate-out") =>
    !drawing || d.preview ? "" : canJoin(drawing, here(kind)) ? " ok" : " no";
  const shown = GATE_OPS.find((o) => o.op === d.op) ?? GATE_OPS[0];
  const Icon = shown.icon;

  return (
    <div className={"gnode gate" + (d.pending ? " pending" : "")}>
      <div className="gnode-head">
        <Icon size={12} strokeWidth={1.9} className="gicon" />
        <b>{shown.label}</b>
        <span className="sub">{d.pending ? "unfinished" : "logic"}</span>
      </div>
      <div className="gnode-body">
        <div className="gnode-col">
          <div className={"gport in" + mark("gate-when")}>
            {!d.preview && <Handle type="target" position={Position.Left} id="gate-when" />}
            <span className="gport-btn flat"><i className="gclass">when</i></span>
          </div>
          <div className={"gport in" + mark("gate-if")}>
            {!d.preview && <Handle type="target" position={Position.Left} id="gate-if" />}
            <span className="gport-btn flat"><i className="gclass">if</i></span>
          </div>
        </div>
        <div className="gnode-col right">
          <div className={"gport out" + mark("gate-out")}>
            <span className="gport-btn flat"><i className="gclass">then</i></span>
            {!d.preview && <Handle type="source" position={Position.Right} id="gate-out" />}
          </div>
        </div>
      </div>
      {d.terms.length > 0 && (
        <div className="gate-terms">{d.terms.join(d.op === "any" ? " or " : " and ")}</div>
      )}
      {/* Changing what the box is is the box itself, not a dialog: three words fit. */}
      <div className="gate-ops">
        {GATE_OPS.map((o) => (
          <button key={o.op} type="button" className={o.op === d.op ? "on" : ""}
                  aria-pressed={o.op === d.op} title={o.hint} tabIndex={d.preview ? -1 : 0}
                  onClick={(e) => { e.stopPropagation(); if (!d.preview) d.onOp(o.op); }}>
            {o.label}
          </button>
        ))}
      </div>
    </div>
  );
}

export const NODE_TYPES = { device: DeviceNode, room: RoomNode, gate: GateNode };

/** A signal endpoint as a socket. */
export function sig(device: number, s: { id: number; name: string; class: string },
                    kind: "sig-in" | "sig-out"): Socket {
  return { device, kind, id: s.id, name: s.name, cls: s.class };
}

/** The socket a handle id names, using what the node already knows about itself. */
export function socketOf(device: number, handle: string, d: DeviceData): Socket | null {
  if (handle.startsWith("sig-in-")) {
    const c = d.signal.find((s) => s.dir === "consumer" && s.id === Number(handle.slice(7)));
    return c ? { device, kind: "sig-in", id: c.id, name: c.name, cls: c.class } : null;
  }
  if (handle.startsWith("sig-out-")) {
    const c = d.signal.find((s) => s.dir === "provider" && s.id === Number(handle.slice(8)));
    return c ? { device, kind: "sig-out", id: c.id, name: c.name, cls: c.class } : null;
  }
  if (handle.startsWith("ctl-")) {
    const c = d.control.find((c) => c.id === Number(handle.slice(4)));
    return c ? { device, kind: "ctl", id: c.id, name: c.name, cls: c.kind } : null;
  }
  if (handle.startsWith("port-")) {
    const p = d.ports.find((p) => p.id === Number(handle.slice(5)));
    return p ? { device, kind: "port", id: p.id, name: p.name, cls: p.kind } : null;
  }
  if (handle.startsWith("btn-")) {
    const [, binding, key] = handle.split("-");
    const k = d.keys.find((k) => k.binding === Number(binding) && k.key === Number(key));
    return k ? { device, kind: "btn", id: k.key, name: k.label, cls: String(k.binding) } : null;
  }
  if (handle.startsWith("edge-")) {
    const [, binding, key, to] = handle.split("-");
    const e = d.edges.find((e) => e.binding === Number(binding) && e.key === key
      && e.to === (to === "1"));
    return e ? { device, kind: "edge", id: e.binding, name: e.label,
                 cls: `${e.key}:${e.to ? 1 : 0}` } : null;
  }
  const l = d.loads.find((l) => l.id === Number(handle.slice(5)));
  return l ? { device, kind: "load", id: l.id, name: l.name, cls: l.kind } : null;
}
