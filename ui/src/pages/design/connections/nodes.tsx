import { createContext, useContext, useState, type ReactElement } from "react";
import { Handle, Position, type NodeProps } from "@xyflow/react";
import {
  Antenna, Blinds, Braces, CircleDot, CircuitBoard, House, Lamp,
  Lightbulb, Lock, Network, Parentheses, Plug, RadioTower, Slash, Speaker,
  Plus, ToggleRight,
} from "lucide-react";
import type { LucideIcon } from "lucide-react";
import type { Gate } from "../../../lib/doc";
import { HdmiGlyph, OpticalGlyph, RcaGlyph, SerialGlyph } from "../../../components/connectors";
import {
  canJoin, sig, type DeviceData, type GateData, type RoomData, type Socket,
} from "./sockets";

/** The boxes on the connections canvas.
 *
 *  Their own module because two things draw them: the canvas, and the palette you add them
 *  from. A palette that drew its own smaller, tidier version of a device was a palette that
 *  lied — you picked one picture and got another — and the two drifted the first time a socket
 *  was added to one of them.
 *
 *  What a box is *made of* — its sockets and the data behind them — is in `sockets.ts`.
 */

/** The socket a line is being drawn from, while it is being drawn.
 *
 *  In context rather than in node data: every socket on screen has to restyle the moment a
 *  drag starts, and pushing new node data to do that would tear the graph down mid-gesture —
 *  which is the bug that made connections impossible in the first place.
 */
export const Drawing = createContext<Socket | null>(null);

/** The signal classes drawn as their own connector rather than borrowed from lucide's set — see
 *  `components/connectors` for the glyphs themselves. Its own map rather than folded into
 *  `CLASS_ICONS` below: a `LucideIcon` is a `forwardRef` with a stricter shape than a plain
 *  function component, so the two kinds cannot share one type. */
const CLASS_GLYPHS: Record<string, (p: { size?: number; className?: string }) => ReactElement> = {
  HDMI: HdmiGlyph,
  HDMI_ARC: HdmiGlyph,
  STEREO: (p) => <RcaGlyph colors={["#e5e5e5", "#ef4444"]} {...p} />,
  DIGITAL_OPTICAL: OpticalGlyph,
  DIGITAL_COAX: (p) => <RcaGlyph colors={["#f97316"]} {...p} />,
  COMPONENT: (p) => <RcaGlyph colors={["#22c55e", "#3b82f6", "#ef4444"]} {...p} />,
  COMPOSITE: (p) => <RcaGlyph colors={["#eab308", "#e5e5e5", "#ef4444"]} {...p} />,
  // A control kind, not a cable class, but it has as real a connector as HDMI does and belongs
  // beside it rather than in `CLASS_ICONS` under a borrowed lucide symbol.
  serial_port: SerialGlyph,
};

/** An icon per connection class and per control kind.
 *
 *  A node is a column of a dozen sockets whose names are all "HDMI 3" — the class is the thing
 *  that tells one row from another at a glance, and a glyph reads faster than five capitals.
 *  The word stays beside it: a diagram nobody can search is worse than a wordy one, and
 *  nothing here is obvious enough to stand alone.
 */
export const CLASS_ICONS: Record<string, LucideIcon> = {
  // Signal classes without a distinctive connector of their own — see `CLASS_GLYPHS` above for
  // the ones drawn as themselves.
  SPEAKER: Speaker,
  DANTE: Network,
  // A cable, not the wireless kind, but the same aerial icon reads faster than "RF" does.
  RF_CABLE: Antenna,
  RF_UHF_VHF: Antenna,
  // Control — what a driver asks for rather than what a cable carries.
  relay: ToggleRight,
  contact: CircuitBoard,
  ir_out: RadioTower,
  // A load a button drives, keyed by its proxy.
  light: Lightbulb,
  switch: Lamp,
  blind: Blinds,
  lock: Lock,
};

export function ClassIcon({ cls }: { cls: string }) {
  const Glyph = CLASS_GLYPHS[cls];
  if (Glyph) return <Glyph size={11} className="gicon" />;
  const Icon = CLASS_ICONS[cls] ?? Plug;
  return <Icon size={11} strokeWidth={1.9} className="gicon" />;
}

/** One box. Inputs and things it needs down the left, outputs and ports it offers down the
 *  right — the way a rack diagram is drawn, signal travelling left to right. */
export function DeviceNode({ id, data }: NodeProps) {
  const d = data as unknown as DeviceData;
  const device = Number(id);
  const drawing = useContext(Drawing);
  const ins = d.signal.filter((s) => s.dir === "consumer");
  const outs = d.signal.filter((s) => s.dir === "provider");

  // Which event outputs this block is showing.
  //
  // Every boolean state used to be a socket, both ways, always: a television arrived with ten
  // of them — muted, not muted, on, off, and the same again for its other binding — and the
  // one somebody wanted was in a column of near-identical rows. So the block shows power,
  // because that is what a line is nearly always drawn from, plus anything already wired,
  // because hiding one of those would leave a line ending at nothing. The rest are added by
  // asking.
  //
  // Deliberately not persisted. What matters is which lines exist, and those are rules that
  // already save themselves — this is only which unused sockets are on screen, and it costing
  // one click after a reload is better than a project file that records window dressing.
  const [added, setAdded] = useState<Set<string>>(new Set());
  const [picking, setPicking] = useState(false);
  const edgeKey = (e: { binding: number; key: string; to: boolean }) =>
    `${e.binding}:${e.key}:${e.to ? 1 : 0}`;
  // `on` and `detected` are drawn without being asked for, because they are what the device is
  // for. A lamp is a thing that goes on and off; a sensor is a thing that detects — a motion
  // that has to be found in a menu before it can be wired is a sensor whose one purpose is the
  // hidden option. Everything else stays behind the menu: a television has half a dozen boolean
  // states and drawing them all is a wall of sockets nobody wired.
  const shown = (e: { binding: number; key: string; to: boolean }) =>
    e.key === "on" || e.key === "detected"
    || d.linked.has(edgeKey(e)) || added.has(edgeKey(e));
  const hidden = d.edges.filter((e) => !shown(e));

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

  // A socket wired to something that is not on this drawing — the matrix output already
  // cabled to the room next door. Crossed out and told where it went: drawn plain it reads as
  // one of the free ones, which is exactly backwards. See `awaySockets`.
  const off = (handle: string) => d.away?.[handle];
  const gone = (handle: string) => (off(handle) ? " away" : "");
  const went = (handle: string) => {
    const room = off(handle);
    return room ? `Connected in ${room}` : undefined;
  };

  return (
    <div className={"gnode" + (d.focused ? " focused" : "")}>
      <div className="gnode-head">
        <b>{d.label}</b>
        <span className="sub">{d.room}</span>
      </div>
      <div className="gnode-body">
        <div className="gnode-col">
          {ins.map((s) => (
            <div className={"gport in" + mark(sig(device, s, "sig-in"))
                           + gone(`sig-in-${s.id}`)}
                 title={went(`sig-in-${s.id}`)} key={`i${s.id}`}>
              {grip("target", `sig-in-${s.id}`)}
              {port({ device, kind: "sig-in", id: s.id, name: s.name, cls: s.class }, "",
                    <><ClassIcon cls={s.class} /><span>{s.name}</span>
                      <i className="gclass">{s.class}</i></>)}
            </div>
          ))}
          {d.control.map((c) => (
            <div className={"gport in ctl" + (c.required ? " needed" : "")
                           + mark({ device, kind: "ctl", id: c.id, name: c.name, cls: c.kind })
                           + gone(`ctl-${c.id}`)}
                 title={went(`ctl-${c.id}`)} key={`c${c.id}`}>
              {grip("target", `ctl-${c.id}`)}
              {port({ device, kind: "ctl", id: c.id, name: c.name, cls: c.kind }, "",
                    <><ClassIcon cls={c.kind} /><span>{c.name}</span>
                      <i className="gclass">{c.kind}</i></>)}
            </div>
          ))}
          {d.loads.map((l) => (
            <div className={"gport in load"
                           + mark({ device, kind: "load", id: l.id, name: l.name, cls: l.kind })
                           + gone(`load-${l.id}`)}
                 title={went(`load-${l.id}`)} key={`l${l.id}`}>
              {grip("target", `load-${l.id}`)}
              {port({ device, kind: "load", id: l.id, name: l.name, cls: l.kind }, "",
                    <><ClassIcon cls={l.kind} /><span>{l.name}</span>
                      <i className="gclass">{l.kind}</i></>)}
            </div>
          ))}
        </div>
        <div className="gnode-col right">
          {outs.map((s) => (
            <div className={"gport out" + mark(sig(device, s, "sig-out"))
                           + gone(`sig-out-${s.id}`)}
                 title={went(`sig-out-${s.id}`)} key={`o${s.id}`}>
              {port({ device, kind: "sig-out", id: s.id, name: s.name, cls: s.class }, "",
                    <><i className="gclass">{s.class}</i><span>{s.name}</span>
                      <ClassIcon cls={s.class} /></>)}
              {grip("source", `sig-out-${s.id}`)}
            </div>
          ))}
          {d.ports.map((p) => (
            <div className={"gport out ctl"
                           + mark({ device, kind: "port", id: p.id, name: p.name, cls: p.kind })
                           + gone(`port-${p.id}`)}
                 title={went(`port-${p.id}`)} key={`p${p.id}`}>
              {port({ device, kind: "port", id: p.id, name: p.name, cls: p.kind }, "",
                    <><i className="gclass">{p.kind}</i><span>{p.name}</span>
                      <ClassIcon cls={p.kind} /></>)}
              {grip("source", `port-${p.id}`)}
            </div>
          ))}
          {/* A key is an output: the press leaves the keypad and arrives at the load. It's a
              connection — a keypad button is wired, not triggered — so it groups with the
              ports above rather than with the events below. */}
          {d.keys.map((k) => (
            <div className={"gport out btn"
                           + mark({ device, kind: "btn", id: k.key, name: k.label,
                                    cls: String(k.binding) })
                           + gone(`btn-${k.binding}-${k.key}`)}
                 title={went(`btn-${k.binding}-${k.key}`)} key={`k${k.binding}-${k.key}`}>
              {port({ device, kind: "btn", id: k.key, name: k.label, cls: String(k.binding) },
                    "", <><i className="gclass">key</i><span>{k.label}</span>
                          <CircleDot size={11} strokeWidth={1.9} className="gicon" /></>)}
              {grip("source", `btn-${k.binding}-${k.key}`)}
            </div>
          ))}
          {/* Below the line: events, not connections — a state changing, not a signal wired.
              Power, mute, a light going on or off. */}
          {(d.edges.filter(shown).length > 0 || hidden.length > 0) && (
            <div className="gnode-sep" />
          )}
          {/* A sensor's edges: two sockets a state, because "motion" and "clear" are two
              lines an installer draws, not one line with a setting. */}
          {d.edges.filter(shown).map((e) => (
            <div className={"gport out btn"
                           + mark({ device, kind: "edge", id: e.binding, name: e.label,
                                    cls: `${e.key}:${e.to ? 1 : 0}` })
                           + gone(`edge-${e.binding}-${e.key}-${e.to ? 1 : 0}`)}
                 title={went(`edge-${e.binding}-${e.key}-${e.to ? 1 : 0}`)}
                 key={`e${e.binding}-${e.key}-${e.to}`}>
              {port({ device, kind: "edge", id: e.binding, name: e.label,
                      cls: `${e.key}:${e.to ? 1 : 0}` }, "",
                    <><i className="gclass">{e.to ? "on" : "off"}</i><span>{e.label}</span>
                      <CircleDot size={11} strokeWidth={1.9} className="gicon" /></>)}
              {grip("source", `edge-${e.binding}-${e.key}-${e.to ? 1 : 0}`)}
            </div>
          ))}
          {/* What else this device could be wired from. A menu rather than a wall of sockets:
              the ones nobody has asked for are noise until the moment somebody wants one. */}
          {hidden.length > 0 && (
            <div className="gport out add">
              <button className="gadd" onClick={() => setPicking(!picking)}
                      aria-expanded={picking}
                      aria-label={`Add an output to ${d.label}`}>
                <Plus size={11} strokeWidth={2.2} />
                <span>{picking ? "Close" : `${hidden.length} more`}</span>
              </button>
              {picking && (
                <div className="gadd-list" role="menu">
                  {hidden.map((e) => (
                    <button key={edgeKey(e)} role="menuitem"
                            onClick={() => {
                              setAdded(new Set([...added, edgeKey(e)]));
                              setPicking(false);
                            }}>
                      <i className="gclass">{e.to ? "on" : "off"}</i>
                      <span>{e.label}</span>
                    </button>
                  ))}
                </div>
              )}
            </div>
          )}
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
