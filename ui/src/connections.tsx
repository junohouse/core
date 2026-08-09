import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Background, Controls as FlowControls, MiniMap, ReactFlow,
  useEdgesState, useNodesState, type ReactFlowInstance,
  type Connection, type Edge, type Node,
} from "@xyflow/react";
import "@xyflow/react/dist/style.css";
import { draggedDevices } from "./dragsel";
import { clear, grid, type Spot } from "./layout";
import { PALETTE_MIME, Palette, type Dropped } from "./palette";
import {
  Drawing, NODE_TYPES, socketOf, type DeviceData, type RoomData, type Socket,
} from "./nodes";
import { toast } from "sonner";
import type { Gate, Term } from "./doc";
import {
  api, type Automation, type Binding, type Command, type ControlLink, type Device,
  type DeviceWiring, type Project, type Room, type SignalEnds,
} from "./api";
import {
  DRIVABLE, LinkSettings, canSource, commandsFor, cutLink, keyList, linksOf, loadName, newLink,
  sameSource, sameTarget, sameTerm, saveLink, summarise, type Link, type Source, type Target,
} from "./buttonlink";

/** The wiring of the house, drawn.
 *
 *  Rows were honest and unreadable: a receiver has eleven inputs and a TV two, and "what is
 *  plugged into what" asked of a list is a question you answer by holding six rows in your
 *  head. A cable is a line between two sockets, so the picture is the notation the trade
 *  already uses — this is the pane every control system has and the one Composer calls
 *  Connections.
 *
 *  Two kinds of line, and they are different things:
 *    · **signal** — an actual cable in the house, an output into an input, typed by class so
 *      HDMI cannot be drawn into a speaker terminal.
 *    · **control** — how a driver reaches its hardware at all: a relay, a contact, an IR
 *      emitter, a serial port. The line runs from somebody's port to the driver that needs it.
 *
 *  Rooms are a filter rather than a layout: the graph of a whole house is a hairball, and the
 *  question is nearly always about one or two rooms at a time.
 */
/** A room command as one string, because a room appears on this canvas once per command it is
 *  asked for — "Cinema · all lights on" and "Cinema · everything off" are two boxes. */
const roomKey = (room: number, command: string) => `${room}:${command}`;
const splitRoomKey = (key: string): [number, string] => {
  const cut = key.indexOf(":");
  return [Number(key.slice(0, cut)), key.slice(cut + 1)];
};

/** A gate somebody has dropped but not finished wiring. It is not a rule yet — see `pending`. */
type PendingGate = {
  id: string;
  op: Gate["op"];
  when?: Source;
  outs: Target[];
  terms: Term[];
  /** The room command the first thing it drives was, if that is what it drives. */
  command?: string;
};

/** A gate as the canvas draws it, whether it is already a rule's `condition` or still being
 *  put together. */
type DrawnGate = {
  id: string;
  op: Gate["op"];
  terms: Term[];
  when?: Source;
  outs: Target[];
  /** The rule it belongs to, once it has one. */
  link?: Link;
};

/** The source a handle names, for the two handle kinds that start a line. */
function sourceOfHandle(handle: string): Source | null {
  if (handle.startsWith("btn-")) {
    const [, binding, key] = handle.split("-");
    return { kind: "key", binding: Number(binding), key: Number(key), action: "clicked" };
  }
  if (handle.startsWith("edge-")) {
    const [, binding, key, to] = handle.split("-");
    return { kind: "state", binding: Number(binding), key, to: to === "1" };
  }
  return null;
}

/** The target a handle names, and — for a room — which of its commands the box is. */
function targetOfHandle(handle: string): { target: Target; command?: string } | null {
  if (handle.startsWith("load-")) return { target: { kind: "binding", id: Number(handle.slice(5)) } };
  if (handle.startsWith("room-")) {
    const [, id, ...rest] = handle.split("-");
    return { target: { kind: "room", id: Number(id) }, command: rest.join("-") };
  }
  return null;
}

/** The id of a line around a gate.
 *
 *  Pipes rather than colons: a gate's own id has colons in it (`gate:12`, `gate:new:3`), and
 *  an id you cannot split back apart is an id that deletes the wrong thing. */
const gateEdgeId = (gate: string, part: "when" | "if" | "out", what = "") =>
  `g|${part}|${gate}|${what}`;

const targetTag = (t: Target) => t.kind === "room" ? `r${t.id}` : `b${t.id}`;

function readGateEdge(id: string):
  { gate: string; part: "when" | "if" | "out"; term?: Term; out?: Target } | null {
  if (!id.startsWith("g|")) return null;
  const [, part, gate, what] = id.split("|");
  if (part === "if") {
    const [binding, key, to] = what.split("~");
    return { gate, part, term: { binding: Number(binding), key, to: to === "1" } };
  }
  if (part === "out") {
    return { gate, part, out: what.startsWith("r")
      ? { kind: "room", id: Number(what.slice(1)) }
      : { kind: "binding", id: Number(what.slice(1)) } };
  }
  return { gate, part: "when" };
}

/** What a condition says, in the words on the sockets: "Hall motion · Detected". */
function termLabel(project: Project, t: Term): string {
  const owner = project.devices.find((d) => d.bindings.some((b) => b.id === t.binding));
  const what = sourceLabel(project, { kind: "state", binding: t.binding, key: t.key, to: t.to });
  return owner ? `${owner.name} · ${what}` : what;
}

export function ConnectionsGraph({ project, focus, room, onAddDriver }: {
  project: Project;
  /** The device whose pane this is. Opened from a device, the canvas answers "what can *this*
   *  reach" — the device, what it is already joined to, and everything it could be joined to.
   *  A room's worth of thermostats and sensors it can never touch is noise in that question. */
  focus?: Device;
  /** The room whose pane this is. Opened from a room, the canvas answers the other question:
   *  everything in here and how it is wired together. */
  room?: Room;
  /** Dropping a driver on the canvas adds one to the room this drawing is about. Owned by
   *  `SystemDesign`, which is where the setup wizard lives. */
  onAddDriver?: (driverId: string) => void;
}) {
  const [wiring, setWiring] = useState<{
    devices: DeviceWiring[]; control_links: ControlLink[]; signal_links: SignalEnds[];
    layout: Record<string, { x: number; y: number }>;
  } | null>(null);
  const [busy, setBusy] = useState(false);

  /** The button links, which are rules — see `buttonlink.tsx` for why. Read here rather than
   *  in a pane of their own, because on this canvas they are lines like any other. */
  const [links, setLinks] = useState<Link[]>([]);
  // Kept as well as the links they became: the colour picker's palette is every colour the
  // project uses, which includes rules that are not button links.
  const [automations, setAutomations] = useState<Automation[]>([]);

  const load = useCallback(async () => {
    try {
      const [w, a, r] = await Promise.all([
        api.wiring(), api.automations(), api.roomCommands(),
      ]);
      setWiring(w);
      setRoomCommands(r.commands.map((c) => ({
        name: c.name, title: c.title, signature: `${c.name}(${c.args.join(", ")})`,
        params: c.args.map((name) => ({
          name, type: name === "level" || name === "percent" ? "u8" as const : "string" as const,
          optional: true, min: null, max: null, values: [], doc: "",
        })),
      })));
      setScenes(r.scenes.map((x) => ({ id: x.id, title: x.title })));
      setAutomations(a.automations);
      setLinks(linksOf(a.automations));
    } catch (e) { toast.error(String(e)); }
  }, []);
  useEffect(() => {
    load();
    // Devices, links and cables all change from elsewhere — another tab, the assistant, a
    // driver that just found something — and a canvas that only re-read after its own edits
    // showed a house that had moved on without it.
    //
    // What must *not* move underneath somebody is where they are looking: positions are
    // merged rather than replaced (below), the canvas is only handed a new graph when its
    // shape changes, and `fitView` runs once on mount — so a poll leaves pan and zoom alone.
    const t = setInterval(load, 4000);
    return () => clearInterval(t);
  }, [load]);

  /** Devices put on the canvas by hand.
   *
   *  Opened from a device, the drawing starts as that device and whatever is already joined to
   *  it — not every box it could conceivably reach. A receiver in a house with forty lights
   *  would otherwise open onto forty boxes nobody asked about. What else belongs in the
   *  picture is the installer's choice: drag a row out of the tree, drag a driver out of the
   *  catalogue, or pick one from the same tree in a popup. */
  const [added, setAdded] = useState<Set<number>>(new Set());
  /** Bumped whenever somebody puts a device on the canvas by hand. Adding is a deliberate act
   *  and its result has to be on screen — unlike the poll, which must never move the view. */
  const [addedAt, setAddedAt] = useState(0);
  /** Room commands put on the canvas by hand, as `<room>:<command>` — one box per endpoint,
   *  which is what `roomKey` names throughout. */
  const [addedRooms, setAddedRooms] = useState<Set<string>>(new Set());
  const put = useCallback((ids: number[]) => {
    setAdded((prev) => new Set([...prev, ...ids]));
    setAddedAt((n) => n + 1);
  }, []);

  /** Gates drawn but not yet part of a rule.
   *
   *  A gate becomes a rule's `condition` the moment it has a trigger, something it drives and
   *  something in it; until then there is nothing to write — an empty `any` would be a rule
   *  that never fires — so it lives here. Reloading the page loses an unfinished one, which is
   *  the same thing that happens to a half-drawn cable. */
  const [pending, setPending] = useState<PendingGate[]>([]);
  const nextGate = useRef(0);

  /** A block from the palette, however it got here — dropped on the canvas or just clicked.
   *  Clicking has to work: a drag is not reachable from a keyboard. */
  const place = useCallback((b: Dropped) => {
    if (b.kind === "device") put([b.id]);
    else if (b.kind === "room") {
      setAddedRooms((prev) => new Set([...prev, roomKey(b.id, b.command)]));
      setAddedAt((n) => n + 1);
    } else {
      nextGate.current += 1;
      setPending((prev) => [...prev, {
        id: `gate:new:${nextGate.current}`, op: b.op, outs: [], terms: [],
      }]);
      setAddedAt((n) => n + 1);
    }
  }, [put]);
  const [adding, setAdding] = useState(false);
  /** Set while a driver dropped on the canvas is being set up, so the device it becomes lands
   *  in the picture rather than only in the tree. */
  const catching = useRef(false);
  const known = useRef<Set<number>>(new Set());

  useEffect(() => {
    const now = new Set(project.devices.map((d) => d.id));
    if (catching.current) {
      const fresh = [...now].filter((id) => !known.current.has(id));
      if (fresh.length) {
        catching.current = false;
        put(fresh);
      }
    }
    known.current = now;
  }, [project.devices]);
  useEffect(() => {
    setAdded(new Set());
    setAddedRooms(new Set());
    setPending([]);
  }, [focus?.id, room?.id]);

  const roomOf = useCallback((id: number) => {
    const d = project.devices.find((x) => x.id === id);
    return project.rooms.find((r) => d?.bindings.some((b) => r.bindings.includes(b.id)))?.id
      ?? null;
  }, [project]);

  /** Who is on the canvas.
   *
   *  The subject, whatever is already wired to it, and whatever has been added by hand. No
   *  room filter: a room is not a filter on this drawing, it is one of the things a drawing
   *  can be *about* — and a canvas that shows a room's forty devices because they share a
   *  room is a canvas nobody drew. */
  const inScope = useCallback((id: number) => {
    if (added.has(id)) return true;
    if (focus) return id === focus.id || (!!wiring && joined(project, wiring, links, focus.id, id));
    if (room) {
      // A room's drawing starts as what is actually wired in it — the rest is added by hand
      // like anywhere else.
      const mine = roomOf(id) === room.id;
      return mine && !!wiring && project.devices.some((d) =>
        d.id !== id && joined(project, wiring, links, id, d.id));
    }
    return false;
  }, [focus, room, roomOf, project, wiring, links, added]);



  /** Which socket was clicked, if any. Clicking is the other way to draw a line: a drag is
   *  quick with a mouse and impossible without one, and on a dense node the two sockets you
   *  want are often not on screen together. */
  const [picking, setPicking] = useState<Socket | null>(null);
  /** Where the line being drawn started, so every other socket can say whether it will take
   *  it. React Flow only marks the one under the pointer. */
  const [drawing, setDrawing] = useState<Socket | null>(null);
  /** What a *room* can be asked to do. Served by core rather than written down here — see
   *  `Runtime::COMMANDS` — with the project's scenes alongside, so "activate scene" is a list
   *  rather than a typed name. */
  const [roomCommands, setRoomCommands] = useState<Command[]>([]);
  const [scenes, setScenes] = useState<{ id: number; title: string }[]>([]);



  /** What this canvas is about. Changing it is a different drawing — a different device, a
   *  different room — so the socket panel closes and the view fits the new subject. Data
   *  arriving for the *same* subject must never move the view; that is the poll, and it keeps
   *  pan and zoom exactly where they were. */
  // What this canvas is about. It keys the flow below, so a different device or room gets a
  // fresh canvas fitted to its own boxes — while data arriving for the *same* subject leaves
  // pan and zoom exactly where somebody put them.
  const subject = focus ? `d${focus.id}` : room ? `r${room.id}` : "all";




  useEffect(() => { setPicking(null); }, [subject]);
  // Stable, so the nodes built below do not have to be rebuilt to keep it fresh.
  const pick = useCallback((s: Socket) => setPicking(s), []);

  const built = useMemo(() => {
    if (!wiring) return { nodes: [] as Node[], edges: [] as Edge[] };

    const wired = new Map(wiring.devices.map((w) => [w.device, w]));
    // A keypad declares no connections and neither does a bulb, and both are now ends of a
    // line — so "has something to wire" is wider than the manifest's own view of it.
    const wirable = (d: Device) =>
      wired.has(d.id) || d.bindings.some((b) => canSource(b) || DRIVABLE.has(b.kind));
    const shown = project.devices.filter((d) => wirable(d) && inScope(d.id));

    // Providers of control — the relay banks and IR ports — are ordinary bindings on ordinary
    // devices, so they are drawn as sockets on whatever device has them.
    const ports = new Map<number, { id: number; name: string; kind: string }[]>();
    for (const d of project.devices) {
      const p = d.bindings.filter((b) => CONTROL_PROXIES.has(b.kind));
      if (p.length) ports.set(d.id, p.map((b) => ({ id: b.id, name: b.name, kind: b.kind })));
    }
    // A device with nothing but control ports is still worth drawing when something in scope
    // is wired to it — otherwise the line runs off the edge of the picture.
    const linkedTo = new Set(
      wiring.control_links
        .filter((l) => shown.some((d) => d.id === l.device))
        .map((l) => project.devices.find((d) => d.bindings.some((b) => b.id === l.to))?.id)
        .filter((id): id is number => id !== undefined),
    );
    const all = [
      ...shown,
      ...project.devices.filter((d) => linkedTo.has(d.id) && !shown.includes(d)),
    ];

    // Where each box goes. A saved position wins; anything nobody has moved gets the next
    // free slot on a grid — *free* meaning not on top of a box that was moved there, which is
    // how a keypad and the lamp it drives ended up drawn exactly on top of each other.
    const taken = all
      .map((d) => wiring.layout[String(d.id)])
      .filter((p): p is Spot => !!p);
    const nextFree = grid(taken);

    // Rooms are boxes too, one per command: "Cinema · all lights on" is the thing a line is
    // drawn to. They arrive the same way anything else does — added by hand, or already driven
    // by a line.
    const drawn = new Set(all.map((d) => d.id));
    const wantRooms = new Set<string>([
      ...addedRooms,
      // Only rooms something on this canvas actually drives. Every room a link anywhere in the
      // house reaches would put a box on every drawing with no line going to it.
      ...links
        .filter((l) => drawn.has(project.devices
          .find((d) => d.bindings.some((b) => b.id === l.source.binding))?.id ?? -1))
        .flatMap((l) => l.targets.flatMap((t) =>
          t.kind === "room" ? [roomKey(t.id, l.command)] : [])),
    ]);
    const roomNodes: Node[] = [...wantRooms].flatMap((key, i) => {
      const [id, command] = splitRoomKey(key);
      const r = project.rooms.find((r) => r.id === id);
      if (!r) return [];
      return [{
        id: `room:${key}`,
        type: "room",
        position: wiring.layout[`room:${key}`] ?? { x: 620, y: 40 + i * 120 },
        data: {
          onPick: pick, room: r.id, label: r.title, command,
          title: roomCommands.find((c) => c.name === command)?.title
            ?? command.replace(/_/g, " "),
        },
      }];
    });

    const nodes: Node[] = all.map((d) => ({
      id: String(d.id),
      type: "device",
      position: wiring.layout[String(d.id)] ?? nextFree(),
      data: {
        onPick: pick,
        label: d.name,
        // Sources are outputs and loads are inputs, which is what they are: the press — or
        // the motion — leaves here and arrives at the light.
        keys: d.bindings.filter((b) => b.kind === "keypad")
          .flatMap((b) => keyList(b).map((k) => ({ ...k, binding: b.id }))),
        edges: d.bindings.flatMap((b) => sourceEdges(b)),
        loads: d.bindings.filter((b) => DRIVABLE.has(b.kind))
          .map((b) => ({ id: b.id, name: b.name, kind: b.kind })),
        room: project.rooms.find((r) => d.bindings.some((b) => r.bindings.includes(b.id)))?.title
          ?? "no room",
        focused: focus?.id === d.id,
        signal: wired.get(d.id)?.signal ?? [],
        control: wired.get(d.id)?.control ?? [],
        ports: ports.get(d.id) ?? [],
      },
    }));

    const here = new Set(all.map((d) => d.id));
    const deviceOf = (binding: number) =>
      project.devices.find((d) => d.bindings.some((b) => b.id === binding))?.id;

    /** Every gate on this drawing: the ones a saved rule already has, and the ones somebody
     *  has dropped but not finished. Both draw identically — an unfinished one is a gate with
     *  a socket still empty, not a different kind of box. */
    const gates: DrawnGate[] = [
      ...links.flatMap((l): DrawnGate[] => l.gate && l.gate.terms.length
        ? [{ id: `gate:${l.id}`, op: l.gate.op, terms: l.gate.terms, link: l,
             when: l.source, outs: l.targets }]
        : []),
      ...pending.map((p): DrawnGate => ({
        id: p.id, op: p.op, terms: p.terms, when: p.when, outs: p.outs,
      })),
    ];
    const gateFor = (l: Link) => gates.find((g) => g.link?.id === l.id);

    const gateNodes: Node[] = gates.map((g) => ({
      id: g.id,
      type: "gate",
      position: wiring.layout[g.id] ?? nextFree(),
      data: {
        op: g.op,
        terms: g.terms.map((t) => termLabel(project, t)),
        pending: !g.link,
        // Through a ref, so a box built two seconds ago still saves against today's rules.
        onOp: (op: Gate["op"]) => gateOpRef.current(g.id, op),
      },
    }));

    /** Where a line starts, as a node and a handle — or nothing, if that box is off screen. */
    const startsAt = (s: Source) => {
      const from = deviceOf(s.binding);
      if (from === undefined || !here.has(from)) return null;
      return {
        source: String(from),
        sourceHandle: s.kind === "key"
          ? `btn-${s.binding}-${s.key}`
          : `edge-${s.binding}-${s.key}-${s.to ? 1 : 0}`,
      };
    };
    /** Where a line ends. A room ends at the box for that one command. */
    const endsAt = (t: Target, command: string) => {
      if (t.kind === "room") {
        const key = roomKey(t.id, command);
        return wantRooms.has(key)
          ? { target: `room:${key}`, targetHandle: `room-${t.id}-${command}` }
          : null;
      }
      const to = deviceOf(t.id);
      return to !== undefined && here.has(to)
        ? { target: String(to), targetHandle: `load-${t.id}` }
        : null;
    };

    const edges: Edge[] = [
      // One line per thing a link drives: a rule with three lights is three lines, so cutting
      // one is cutting one. A link with a gate is drawn through it instead — see below.
      ...links.filter((l) => !gateFor(l)).flatMap((l) => {
        const from = startsAt(l.source);
        if (!from) return [];
        const label = summarise(l, commandsFor(project, l.targets, roomCommands));
        return l.targets.flatMap((t) => {
          const to = endsAt(t, l.command);
          return to ? [{
            id: `b:${l.id}:${t.kind === "room" ? `r${t.id}` : t.id}`,
            ...from, ...to, className: "edge-button", label,
          }] : [];
        });
      }),
      // A gated line is three families of line: the trigger into the gate, whatever has to
      // hold into its `if`, and what it drives coming out.
      ...gates.flatMap((g): Edge[] => {
        const label = g.link
          ? summarise(g.link, commandsFor(project, g.link.targets, roomCommands))
          : "";
        const command = g.link?.command ?? "";
        const trigger = g.when ? startsAt(g.when) : null;
        return [
          ...(trigger ? [{
            id: gateEdgeId(g.id, "when"), ...trigger,
            target: g.id, targetHandle: "gate-when", className: "edge-button",
          }] : []),
          ...g.terms.flatMap((t) => {
            const at = startsAt({ kind: "state", ...t });
            return at ? [{
              id: gateEdgeId(g.id, "if", `${t.binding}~${t.key}~${t.to ? 1 : 0}`),
              ...at, target: g.id, targetHandle: "gate-if",
              className: "edge-cond", label: g.op === "not" ? "not" : undefined,
            }] : [];
          }),
          ...g.outs.flatMap((t) => {
            const to = endsAt(t, command);
            return to ? [{
              id: gateEdgeId(g.id, "out", targetTag(t)),
              source: g.id, sourceHandle: "gate-out", ...to,
              className: "edge-button", label,
            }] : [];
          }),
        ];
      }),
      ...wiring.signal_links
        .filter((l) => here.has(l.from_device) && here.has(l.to_device))
        .map((l) => ({
          id: `s:${l.from_device}:${l.from_connection}:${l.to_device}:${l.to_connection}`,
          source: String(l.from_device), sourceHandle: `sig-out-${l.from_connection}`,
          target: String(l.to_device), targetHandle: `sig-in-${l.to_connection}`,
          className: "edge-signal", animated: false,
        })),
      ...wiring.control_links
        .map((l) => ({
          l,
          from: project.devices.find((d) => d.bindings.some((b) => b.id === l.to))?.id,
        }))
        .filter(({ l, from }) => from !== undefined && here.has(from) && here.has(l.device))
        .map(({ l, from }) => ({
          id: `c:${l.device}:${l.control}`,
          source: String(from), sourceHandle: `port-${l.to}`,
          target: String(l.device), targetHandle: `ctl-${l.control}`,
          className: "edge-control",
        })),
    ];

    // Two lines between the same two sockets — a key that toggles on press and dims on hold —
    // are the same curve drawn twice, one label on top of the other. Bow them apart.
    const seen = new Map<string, number>();
    for (const e of edges) {
      const pair = `${e.source}${e.sourceHandle}${e.target}${e.targetHandle}`;
      const n = seen.get(pair) ?? 0;
      seen.set(pair, n + 1);
      if (n > 0) {
        (e as Edge & { pathOptions?: { curvature: number } }).pathOptions =
          { curvature: 0.3 + n * 0.45 };
      }
    }

    return { nodes: [...nodes, ...roomNodes, ...gateNodes], edges };
  }, [wiring, links, project, inScope, focus, roomCommands, pick, addedRooms, pending]);

  // The project is re-read every two seconds, so `built` is a fresh array of fresh objects
  // every two seconds. Handing those straight to the canvas made it tear the graph down and
  // measure it again on a timer: nodes spent part of every second hidden and unclickable, a
  // half-drawn cable was cancelled before it could land, and anything dragged jumped home.
  //
  // So the canvas owns its nodes, and this only pushes a new graph when the *shape* changes —
  // a device or a line appearing or going. Positions of boxes already on screen are kept.
  const [nodes, setNodes, onNodesChange] = useNodesState<Node>([]);
  const [edges, setEdges, onEdgesChange] = useEdgesState<Edge>([]);
  // Ids *and* what each line says: changing a button link from Toggle to 60% changes no id,
  // and with ids alone the canvas kept the old label until something else moved.
  const shape = JSON.stringify([
    built.nodes.map((n) => {
      const d = n.data as { label?: string; op?: string; terms?: string[] };
      // A gate's op and what is in it are its label — changing All to Any changes no id.
      return [n.id, d.label ?? "", d.op ?? "", (d.terms ?? []).join("|")];
    }),
    built.edges.map((e) => [e.id, e.label ?? ""]),
  ]);

  useEffect(() => {
    setNodes((prev) => {
      const kept = new Map(prev.map((n) => [n.id, n.position]));
      // Where the boxes actually are — which is not what the saved layout says, because a box
      // nobody has dragged is sitting on a grid slot the layout has never heard of. The slot a
      // new arrival gets is picked against the layout alone, so a device added to a drawing of
      // one undragged device landed exactly on top of it.
      const taken = built.nodes.flatMap((n) => kept.get(n.id) ?? []);
      const saved = wiring?.layout ?? {};
      return built.nodes.map((n) => {
        const at = kept.get(n.id);
        if (at) return { ...n, position: at };
        // A position somebody chose is left where they put it, overlap and all.
        const p = saved[n.id] ? n.position : clear(n.position, taken);
        taken.push(p);
        return { ...n, position: p };
      });
    });
    setEdges(built.edges);
    // `built` deliberately absent: it is a new object on every poll and `shape` is the part
    // of it that matters.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [shape, setNodes, setEdges]);

  /** Where a box was let go. Saved one at a time as it happens rather than behind a Save
   *  button: nobody presses Save on a diagram they have just tidied, and the arrangement is
   *  worth no more than the drag that made it. */
  const onDragStop = useCallback(async (_: unknown, node: Node) => {
    try {
      const r = await api.saveLayout({ [node.id]: node.position });
      if (r.error) toast.error(r.error);
      else setWiring((w) => w && { ...w, layout: { ...w.layout, [node.id]: node.position } });
    } catch (e) { toast.error(String(e)); }
  }, []);

  /** Logic and room control are about button links, so they only appear on a drawing that
   *  could have one: something here starts a line, or a line already runs from something. */
  const hasLinks = useMemo(() => {
    const on = new Set(nodes.map((n) => Number(n.id)));
    return project.devices.some((d) => on.has(d.id) && d.bindings.some((b) => canSource(b)))
      || links.some((l) => on.has(
        project.devices.find((d) => d.bindings.some((b) => b.id === l.source.binding))?.id ?? -1));
  }, [nodes, project.devices, links]);

  /** Bringing a new drawing on screen, and only a new one.
   *
   *  A different device or room has to arrive fitted; the four-second poll must leave pan and
   *  zoom exactly where somebody put them. The wrinkle is that a graph arrives in pieces —
   *  the wiring, then the links — so fitting once at mount fits whatever had loaded by then,
   *  which is how a keypad's canvas ended up zoomed onto the one lamp it drives. So: refit
   *  while the picture is still settling, and stop. */
  const flow = useRef<ReactFlowInstance | null>(null);
  const settling = useRef<{ subject: string; until: number } | null>(null);

  useEffect(() => {
    if (nodes.length === 0) return;
    const now = performance.now();
    const at = settling.current;
    // `addedAt` counts as part of the subject: a device somebody just added is a new drawing
    // as far as the view is concerned, and has to be brought on screen.
    const what = `${subject}#${addedAt}`;
    if (at?.subject === what && now > at.until) return;
    if (at?.subject !== what) settling.current = { subject: what, until: now + 1500 };
    // A frame, so the boxes have been measured and the fit is around their real size.
    const id = requestAnimationFrame(() => flow.current?.fitView({ padding: 0.2 }));
    return () => cancelAnimationFrame(id);
  }, [subject, addedAt, nodes.length]);

  /** A gate is either still being drawn — client state — or the `condition` of a saved rule.
   *  One place to change either, so a line landing on a gate does not have to know which. */
  const editGate = useCallback(async (gateId: string, change: {
    when?: Source; term?: Term; out?: Target; command?: string; op?: Gate["op"];
  }) => {
    const link = links.find((l) => `gate:${l.id}` === gateId);
    if (!link) {
      setPending((prev) => prev.map((p) => p.id !== gateId ? p : {
        ...p,
        op: change.op ?? p.op,
        when: change.when ?? p.when,
        command: change.command ?? p.command,
        terms: change.term && !p.terms.some((t) => sameTerm(t, change.term!))
          ? [...p.terms, change.term] : p.terms,
        outs: change.out && !p.outs.some((t) => sameTarget(t, change.out!))
          ? [...p.outs, change.out] : p.outs,
      }));
      return;
    }
    const gate: Gate = {
      op: change.op ?? link.gate?.op ?? "all",
      terms: change.term && !(link.gate?.terms ?? []).some((t) => sameTerm(t, change.term!))
        ? [...(link.gate?.terms ?? []), change.term] : link.gate?.terms ?? [],
    };
    const targets = change.out && !link.targets.some((t) => sameTarget(t, change.out!))
      ? [...link.targets, change.out] : link.targets;
    setBusy(true);
    try {
      const r = await saveLink({ ...link, gate, targets }, sourceLabel(project, link.source));
      if (r.error) toast.error(r.error); else await load();
    } catch (e) { toast.error(String(e)); } finally { setBusy(false); }
  }, [links, project, load]);

  // The op buttons live in node data built two seconds ago, so they go through a ref rather
  // than capturing the rules as they were then.
  const gateOpRef = useRef<(id: string, op: Gate["op"]) => void>(() => {});
  gateOpRef.current = (id, op) => { void editGate(id, { op }); };

  /** A finished gate is a rule. Written the moment it has a trigger, something it drives and
   *  something in it — the three things a condition needs to mean anything. */
  const committing = useRef<Set<string>>(new Set());
  useEffect(() => {
    const g = pending.find((p) => p.when && p.outs.length > 0 && p.terms.length > 0
      && !committing.current.has(p.id));
    if (!g || !g.when) return;
    committing.current.add(g.id);
    (async () => {
      setBusy(true);
      try {
        // Conditions drawn around a line that already exists belong to *that* line, not to a
        // second rule with the same trigger and the same lamp.
        const existing = links.find((l) => sameSource(l.source, g.when!)
          && l.targets.some((t) => g.outs.some((o) => sameTarget(t, o))));
        const base = existing
          ? { ...existing,
              targets: [...existing.targets,
                        ...g.outs.filter((o) => !existing.targets.some((t) => sameTarget(t, o)))] }
          : { ...newLink(g.when!, g.outs[0], commandsFor(project, [g.outs[0]], roomCommands)),
              targets: g.outs, ...(g.command ? { command: g.command } : {}) };
        const r = await saveLink({ ...base, gate: { op: g.op, terms: g.terms } },
                                 sourceLabel(project, g.when!));
        if (r.error) { toast.error(r.error); committing.current.delete(g.id); return; }
        // The box keeps the place somebody put it, under the name it has now that it is a rule.
        const at = flow.current?.getNode(g.id)?.position;
        if (r.automation !== undefined && at) {
          await api.saveLayout({ [`gate:${r.automation}`]: at });
        }
        setPending((prev) => prev.filter((p) => p.id !== g.id));
        await load();
      } catch (e) {
        toast.error(String(e));
        committing.current.delete(g.id);
      } finally { setBusy(false); }
    })();
  }, [pending, links, project, roomCommands, load]);

  /** Every kind of line is drawn the same way, so which one this is comes from the sockets. */
  const onConnect = useCallback(async (c: Connection) => {
    if (!c.sourceHandle || !c.targetHandle) return;
    const from = sourceOfHandle(c.sourceHandle);
    // A line into a gate, or out of one: the gate takes it and decides whether that finishes a
    // rule. Nothing is saved until it does — see the effect above.
    if (c.targetHandle === "gate-when" && from) {
      // A gate that is already a rule has its trigger; changing it is a different rule.
      if (links.some((l) => `gate:${l.id}` === c.target)) {
        toast("That gate already has its trigger. Draw a new one to change it.");
        return;
      }
      void editGate(c.target, { when: from });
      return;
    }
    if (c.targetHandle === "gate-if") {
      if (!from || from.kind !== "state") {
        toast.error("A condition is a state — motion, a contact, a light that is on.");
        return;
      }
      void editGate(c.target, {
        term: { binding: from.binding, key: from.key, to: from.to },
      });
      return;
    }
    if (c.sourceHandle === "gate-out") {
      const to = targetOfHandle(c.targetHandle);
      if (!to) return;
      void editGate(c.source, { out: to.target, command: to.command });
      return;
    }

    setBusy(true);
    try {
      let r: { error?: string };
      const to = targetOfHandle(c.targetHandle);
      if (from && to) {
        // A new line toggles, which is what a button does when nobody has said otherwise;
        // the rest is set by opening it. A room box says which command it is, so a line into
        // "all lights on" does that rather than whatever the room lists first.
        const fresh = newLink(from, to.target,
                              commandsFor(project, [to.target], roomCommands));
        r = await saveLink(to.command ? { ...fresh, command: to.command } : fresh,
                           sourceLabel(project, from));
      } else if (c.sourceHandle.startsWith("port-") && c.targetHandle.startsWith("ctl-")) {
        r = await api.wire(Number(c.target), Number(c.targetHandle.slice(4)),
                           Number(c.sourceHandle.slice(5)));
      } else if (c.sourceHandle.startsWith("sig-out-") && c.targetHandle.startsWith("sig-in-")) {
        r = await api.signalLink({
          from_device: Number(c.source), from_connection: Number(c.sourceHandle.slice(8)),
          to_device: Number(c.target), to_connection: Number(c.targetHandle.slice(7)),
        });
      } else {
        toast.error("A cable runs from an output to an input.");
        return;
      }
      if (r.error) toast.error(r.error); else await load();
    } catch (e) { toast.error(String(e)); } finally { setBusy(false); }
  }, [load, links, project, roomCommands, editGate]);

  /** Join two sockets, or cut the line between them. The picker's half of `onConnect`. */
  const join = useCallback(async (a: Socket, b: Socket, cut = false) => {
    setBusy(true);
    try {
      let r: { error?: string };
      const src = sourceOf(a) ?? sourceOf(b);
      const tgt = targetOf(a) ?? targetOf(b);
      if (src && tgt) {
        // `linkId` when the picker named a line it is already showing; the pair otherwise.
        const named = a.linkId ?? b.linkId;
        const existing = named !== undefined
          ? links.find((l) => l.id === named)
          : links.find((l) => l.targets.some((t) => sameTarget(t, tgt)));
        if (cut) {
          if (!existing) return;
          const rest = existing.targets.filter((t) => !sameTarget(t, tgt));
          r = rest.length === 0
            ? await cutLink(existing)
            : await saveLink({ ...existing, targets: rest },
                             sourceLabel(project, existing.source));
        } else {
          // A room socket carries which command it is; a load has only itself to send to.
          const command = (a.kind === "room" ? a : b.kind === "room" ? b : null)?.cls;
          const fresh = newLink(src, tgt, commandsFor(project, [tgt], roomCommands));
          r = await saveLink(command ? { ...fresh, command } : fresh, sourceLabel(project, src));
        }
      } else if (a.kind === "ctl" || b.kind === "ctl") {
        const [need, port] = a.kind === "ctl" ? [a, b] : [b, a];
        r = await api.wire(need.device, need.id, cut ? null : port.id);
      } else {
        r = await api.signalLink(ends(a, b), cut);
      }
      if (r.error) toast.error(r.error); else await load();
    } catch (e) { toast.error(String(e)); } finally { setBusy(false); }
  }, [load, links]);

  /** Deleting, whatever was selected.
   *
   *  One handler for boxes and lines together rather than one each, because a box takes its
   *  lines with it: deleting a gate deletes the line feeding its trigger, and handled
   *  separately that line said "cut the rule" — so taking a condition off a rule deleted the
   *  rule. Seeing both at once is the only way to tell the two apart. */
  const onDelete = useCallback(async (
    { nodes: goneNodes, edges: gone }: { nodes: Node[]; edges: Edge[] },
  ) => {
    setBusy(true);
    try {
      // The gates going away in this same gesture. Their lines go with them, and mean nothing
      // on their own.
      const dropped = new Set(goneNodes.filter((n) => n.type === "gate").map((n) => n.id));
      setPending((prev) => prev.filter((p) => !dropped.has(p.id)));
      for (const id of dropped) {
        const l = links.find((x) => `gate:${x.id}` === id);
        if (!l) continue;
        // The rule stays and keeps doing what it did; it simply stops being conditional.
        const r = await saveLink({ ...l, gate: undefined }, sourceLabel(project, l.source));
        if (r.error) toast.error(r.error);
      }

      for (const e of gone) {
        if (dropped.has(readGateEdge(e.id)?.gate ?? "")) continue;
        // The three lines around a gate — see `gateEdgeId`. Cutting a condition takes it out
        // of the rule; cutting the trigger or the last thing it drives leaves a rule that
        // cannot fire, so that cuts the rule and leaves the box to be drawn again.
        const g = readGateEdge(e.id);
        if (g) {
          const l = links.find((x) => `gate:${x.id}` === g.gate);
          if (!l) {
            // Still being drawn: nothing is saved, so this is only a change of mind.
            setPending((prev) => prev.map((p) => p.id !== g.gate ? p : {
              ...p,
              when: g.part === "when" ? undefined : p.when,
              terms: g.term ? p.terms.filter((t) => !sameTerm(t, g.term!)) : p.terms,
              outs: g.out ? p.outs.filter((t) => !sameTarget(t, g.out!)) : p.outs,
            }));
            continue;
          }
          let r: { error?: string };
          if (g.term) {
            const terms = (l.gate?.terms ?? []).filter((t) => !sameTerm(t, g.term!));
            r = await saveLink({ ...l, gate: { op: l.gate?.op ?? "all", terms } },
                               sourceLabel(project, l.source));
          } else if (g.out) {
            const rest = l.targets.filter((t) => !sameTarget(t, g.out!));
            r = rest.length === 0
              ? await cutLink(l)
              : await saveLink({ ...l, targets: rest }, sourceLabel(project, l.source));
          } else {
            r = await cutLink(l);
          }
          if (r.error) toast.error(r.error);
          continue;
        }
        const p = e.id.split(":");
        // A button line names its rule and the one load it draws. Cutting the last load cuts
        // the rule; cutting one of several rewrites it without that load, so the other lines
        // stay exactly as they were.
        if (p[0] === "b") {
          const l = links.find((x) => x.id === Number(p[1]));
          if (!l) continue;
          const gone: Target = p[2].startsWith("r")
            ? { kind: "room", id: Number(p[2].slice(1)) }
            : { kind: "binding", id: Number(p[2]) };
          const rest = l.targets.filter((t) => !sameTarget(t, gone));
          const r = rest.length === 0
            ? await cutLink(l)
            : await saveLink({ ...l, targets: rest }, sourceLabel(project, l.source));
          if (r.error) toast.error(r.error);
          continue;
        }
        const r = p[0] === "s"
          ? await api.signalLink({
              from_device: Number(p[1]), from_connection: Number(p[2]),
              to_device: Number(p[3]), to_connection: Number(p[4]),
            }, true)
          : await api.wire(Number(p[1]), Number(p[2]), null);
        if (r.error) toast.error(r.error);
      }
      await load();
    } catch (e) { toast.error(String(e)); } finally { setBusy(false); }
  }, [load, links, project]);

  /** Opening a line: what a press sends is the only thing about it that is not already on
   *  screen. Signal and control lines carry nothing, so only a button line has anything to
   *  open. */
  const [editing, setEditing] = useState<Link | null>(null);
  const onEdgeClick = useCallback((_: unknown, edge: Edge) => {
    // What comes *out* of a gate is the line that sends something, so it opens the same way a
    // plain one does. The trigger and the conditions going in carry nothing to set.
    const g = readGateEdge(edge.id);
    if (g?.part === "out") {
      const l = links.find((x) => `gate:${x.id}` === g.gate);
      if (l) setEditing(l);
      return;
    }
    if (!edge.id.startsWith("b:")) return;
    const l = links.find((x) => x.id === Number(edge.id.split(":")[1]));
    if (l) setEditing(l);
  }, [links]);

  // Refused here as well as in core, because a line that snaps into place and then vanishes
  // when the answer comes back is worse than one that never draws.
  //
  // Only a *known* mismatch refuses. Anything this cannot resolve — a half-formed connection
  // while the pointer is still moving, a device the wiring has not caught up with — is left to
  // core, which answers with a sentence. A validator that guesses "no" refuses in silence,
  // which is the one failure with nothing to read.
  const isValid = useCallback((c: Connection | Edge) => {
    const src = c.sourceHandle;
    const dst = c.targetHandle;
    if (!src || !dst || !wiring) return true;
    // Any source — a keypad key or a sensor's edge — into any target: a load or a whole room.
    // This used to name `btn-` alone, which is why a motion sensor could not be joined to
    // anything: the catch-all below then refused it, silently.
    // A gate: the trigger and what it drives are the same ends as a plain line, and only a
    // *state* can be a condition — a press happens and is over, so there is no moment at which
    // "key 1 is pressed" is true.
    if (dst === "gate-when") return src.startsWith("btn-") || src.startsWith("edge-");
    if (dst === "gate-if") return src.startsWith("edge-");
    if (src === "gate-out") return dst.startsWith("load-") || dst.startsWith("room-");
    if (src.startsWith("btn-") || src.startsWith("edge-")) {
      return dst.startsWith("load-") || dst.startsWith("room-")
        || dst === "gate-when" || (dst === "gate-if" && src.startsWith("edge-"));
    }
    if (src.startsWith("port-")) return dst.startsWith("ctl-");
    if (src.startsWith("ctl-") || dst.startsWith("port-") || dst.startsWith("load-")
      || dst.startsWith("room-")) {
      return false;
    }
    if (!src.startsWith("sig-out-") || !dst.startsWith("sig-in-")) return false;
    const cls = (device: string | null, id: number, dir: "provider" | "consumer") =>
      wiring.devices.find((w) => w.device === Number(device))
        ?.signal.find((s) => s.id === id && s.dir === dir)?.class;
    const from = cls(c.source, Number(src.slice(8)), "provider");
    const to = cls(c.target, Number(dst.slice(7)), "consumer");
    return !from || !to || from === to;
  }, [wiring]);

  if (!wiring) return <p className="empty">Reading the wiring…</p>;

  return (
    <div className={"graph" + (picking ? " picking" : "")}>
      <div className="graph-canvas">
      {/* Dropping a row from the side panel anywhere on the canvas draws the line: the far end
          is already chosen, so what the drag says is "this one", not "here". */}
      <div className={"graph-flow" + (busy ? " busy" : "")}
           onDragOver={(e) => { e.preventDefault(); e.dataTransfer.dropEffect = "copy"; }}
           onDrop={(e) => {
             e.preventDefault();
             // A socket from the side panel: the far end is already chosen, so the drop is
             // "this one".
             const socket = e.dataTransfer.getData("application/juno-socket");
             if (socket && picking) {
               try { join(picking, JSON.parse(socket) as Socket); }
               catch { toast.error("That did not land on anything."); }
               return;
             }
             // A block out of the palette.
             const block = e.dataTransfer.getData(PALETTE_MIME);
             if (block) {
               place(JSON.parse(block) as Dropped);
               return;
             }

             const raw = e.dataTransfer.getData("text/plain");
             if (!raw) return;
             // A row out of a tree: put those devices in the picture.
             const devices = draggedDevices(raw);
             if (devices) {
               put(devices);
               const strangers = focus && wiring
                 ? devices.filter((d) => !compatible(project, wiring, links, focus.id, d))
                 : [];
               // Drawn anyway — somebody may be about to wire the thing they just added — but
               // said out loud, because a box with no socket the focused device can reach is
               // otherwise a mystery.
               if (strangers.length) {
                 toast(`${strangers.length === 1 ? "That has" : "Those have"} nothing ` +
                       `${focus?.name} can join to.`);
               }
               return;
             }
             // A driver out of the catalogue: add one to the room this drawing is about, which
             // is the wizard's job, and put it on the canvas when it arrives.
             if (onAddDriver) { catching.current = true; onAddDriver(raw); }
           }}>
        {nodes.length > 0 && (
        <Drawing.Provider value={drawing}>
        <ReactFlow key={subject} nodes={nodes} edges={edges} nodeTypes={NODE_TYPES}
                   onConnectStart={(_, p) => {
                     const node = nodes.find((n) => n.id === p.nodeId);
                     if (!p.handleId || !node) { setDrawing(null); return; }
                     // A gate's own sockets are not on a device, so they name themselves.
                     if (p.handleId.startsWith("gate-")) {
                       setDrawing({ device: 0, id: 0, name: p.handleId, cls: "",
                                    kind: p.handleId as Socket["kind"] });
                       return;
                     }
                     if (node.type === "room") {
                       const d = node.data as unknown as RoomData;
                       setDrawing({ device: -d.room, kind: "room", id: d.room, name: d.title,
                                    cls: d.command });
                       return;
                     }
                     const d = node.data as unknown as DeviceData;
                     setDrawing(socketOf(Number(p.nodeId), p.handleId, d));
                   }}
                   onConnectEnd={() => setDrawing(null)}
                   onInit={(i) => { flow.current = i; }}
                   onNodesChange={onNodesChange} onEdgesChange={onEdgesChange}
                   onNodeDragStop={onDragStop}
                   onConnect={onConnect} onDelete={onDelete} isValidConnection={isValid}
                   onEdgeClick={onEdgeClick}
                   proOptions={{ hideAttribution: true }}
                   colorMode="dark" deleteKeyCode={["Backspace", "Delete"]}>
          <Background gap={18} size={1} />
          <FlowControls showInteractive={false} />
          {nodes.length > 6 && <MiniMap pannable zoomable />}
        </ReactFlow>
        </Drawing.Provider>
        )}
        {/* Nothing arrives on this canvas by itself: it opens on its subject and whatever is
            already wired to it, and everything else is placed deliberately — dragged out of
            the tree, out of the catalogue, or out of this. */}
        <div className="palette-anchor">
          {adding && (
            <Palette project={project} wiring={wiring.devices} roomCommands={roomCommands}
                     showLogic={hasLinks} onPick={place}
                     onClose={() => setAdding(false)} />
          )}
          <button className="act primary palette-open" aria-expanded={adding}
                  onClick={() => setAdding((v) => !v)}>
            {adding ? "Close" : "+ Add"}
          </button>
        </div>

        {nodes.length === 0 && (
          <p className="empty graph-empty">
            Nothing in these rooms declares a connection. Receivers, televisions, matrices and
            anything on a relay or an IR port appear here.
          </p>
        )}
      </div>
      </div>

      {editing && (() => {
        const src = project.devices.flatMap((d) => d.bindings)
          .find((b) => b.id === editing.source.binding);
        if (!src) return null;
        const label = sourceLabel(project, editing.source);
        const to = editing.targets
          .map((t) => t.kind === "room"
            ? project.rooms.find((r) => r.id === t.id)?.title ?? "a room"
            : loadName(project, t.id))
          .join(", ");
        return (
          <LinkSettings link={editing} source={src} from={label} to={to}
                        project={project} automations={automations}
                        roomCommands={roomCommands} scenes={scenes}
                        onClose={() => setEditing(null)}
                        onSave={async (l) => {
                          const r = await saveLink(l, label);
                          if (r.error) toast.error(r.error);
                          else { setEditing(null); await load(); }
                        }}
                        onCut={async () => {
                          const r = await cutLink(editing);
                          if (r.error) toast.error(r.error);
                          else { setEditing(null); await load(); }
                        }} />
        );
      })()}

      {picking && (
        <SocketPicker socket={picking} project={project} wiring={wiring} links={links}
                      roomCommands={roomCommands} busy={busy}
                      onClose={() => setPicking(null)}
                      onJoin={async (other) => { await join(picking, other); }}
                      onCut={async (other) => { await join(picking, other, true); }} />
      )}
    </div>
  );
}

/** Join or cut a line named by its two ends, whichever way round they were clicked. */
function ends(a: Socket, b: Socket): SignalEnds {
  const out = a.kind === "sig-out" ? a : b;
  const inn = a.kind === "sig-out" ? b : a;
  return {
    from_device: out.device, from_connection: out.id,
    to_device: inn.device, to_connection: inn.id,
  };
}

/** Everything that could go on the other end of this socket, and what is already there.
 *
 *  The list is the same set the canvas would let a drag land on, written out — which is what
 *  makes it an answer to "what can this reach" as well as a way to connect without a pointer.
 */
function SocketPicker({ socket, project, wiring, links, roomCommands, busy,
                        onJoin, onCut, onClose }: {
  socket: Socket;
  project: Project;
  roomCommands: Command[];
  wiring: { devices: DeviceWiring[]; control_links: ControlLink[]; signal_links: SignalEnds[] };
  links: Link[];
  busy: boolean;
  onJoin: (other: Socket) => void;
  onCut: (other: Socket) => void;
  onClose: () => void;
}) {
  const name = (d: number) =>
    project.devices.find((x) => x.id === d)?.name ?? `device ${d}`;
  // A device with one binding usually names it the same thing, and "dummy.light ·
  // dummy.light" reads as a bug. A room has no device to qualify it with at all.
  const end = (s: Socket) =>
    s.kind === "room" || s.name === name(s.device)
      ? s.name
      : `${name(s.device)} · ${s.name}`;

  // What is on the other end now.
  const joined: Socket[] = (() => {
    // A source socket: everything it drives. A target socket: everything that drives it.
    const mine = sourceOf(socket);
    if (mine) {
      return links
        .filter((l) => l.source.kind === mine.kind && l.source.binding === mine.binding
          && (mine.kind === "key"
            ? (l.source as Extract<Source, { kind: "key" }>).key === mine.key
            : (l.source as Extract<Source, { kind: "state" }>).key === mine.key
              && (l.source as Extract<Source, { kind: "state" }>).to === mine.to))
        .flatMap((l) => l.targets.flatMap((t) => {
          const s = t.kind === "room" ? roomSocket(t.id, l.command) : loadSocket(t.id);
          return s ? [{ ...s, note: summarise(l, commandsFor(project, l.targets, roomCommands)),
                        linkId: l.id }] : [];
        }));
    }
    const target = targetOf(socket);
    if (target) {
      return links
        .filter((l) => l.targets.some((t) => sameTarget(t, target)))
        .flatMap((l) => {
          const s = sourceSocket(project, l.source);
          return s ? [{ ...s, note: summarise(l, commandsFor(project, l.targets, roomCommands)),
                        linkId: l.id }] : [];
        });
    }
    if (socket.kind === "sig-out") {
      return wiring.signal_links
        .filter((l) => l.from_device === socket.device && l.from_connection === socket.id)
        .map((l) => far(l.to_device, l.to_connection, "sig-in"));
    }
    if (socket.kind === "sig-in") {
      return wiring.signal_links
        .filter((l) => l.to_device === socket.device && l.to_connection === socket.id)
        .map((l) => far(l.from_device, l.from_connection, "sig-out"));
    }
    if (socket.kind === "ctl") {
      return wiring.control_links
        .filter((l) => l.device === socket.device && l.control === socket.id)
        .flatMap((l) => port(l.to) ?? []);
    }
    return wiring.control_links
      .filter((l) => l.to === socket.id)
      .flatMap((l): Socket[] => {
        const c = wiring.devices.find((w) => w.device === l.device)
          ?.control.find((c) => c.id === l.control);
        return c ? [{ device: l.device, kind: "ctl", id: c.id, name: c.name, cls: c.kind }] : [];
      });
  })();

  function far(device: number, id: number, kind: "sig-in" | "sig-out"): Socket {
    const c = wiring.devices.find((w) => w.device === device)?.signal.find((s) => s.id === id);
    return { device, kind, id, name: c?.name ?? String(id), cls: c?.class ?? "" };
  }

  /** A load — a light, a blind — as a socket. */
  function loadSocket(binding: number): Socket | null {
    for (const d of project.devices) {
      const b = d.bindings.find((b) => b.id === binding);
      if (b) return { device: d.id, kind: "load", id: b.id, name: b.name, cls: b.kind };
    }
    return null;
  }

  /** A room command as a socket. A room is on the canvas once per command it is asked for —
   *  see the node set — so the command is part of which socket this is. */
  function roomSocket(id: number, command: string): Socket | null {
    const r = project.rooms.find((r) => r.id === id);
    if (!r) return null;
    const title = roomCommands.find((c) => c.name === command)?.title
      ?? command.replace(/_/g, " ");
    return { device: -id, kind: "room", id, name: `${r.title} · ${title}`, cls: command };
  }

  /** A provider binding — a relay, an IR port — as a socket. */
  function port(binding: number): Socket | null {
    for (const d of project.devices) {
      const b = d.bindings.find((b) => b.id === binding);
      if (b) return { device: d.id, kind: "port", id: b.id, name: b.name, cls: b.kind };
    }
    return null;
  }

  // Everything it could reach instead.
  const options: Socket[] = (() => {
    // A source drives loads and whole rooms; a target is driven by any source in the house.
    if (socket.kind === "btn" || socket.kind === "edge") {
      return [
        ...project.devices.flatMap((d) => d.bindings
          .filter((b) => DRIVABLE.has(b.kind))
          .map((b) => ({ device: d.id, kind: "load" as const, id: b.id, name: b.name,
                         cls: b.kind }))),
        // One option per room *command*: "everything off" and "all lights on" are two
        // different things to drive, not one thing with a setting hidden behind it.
        ...project.rooms.flatMap((r) =>
          roomCommands.flatMap((c) => roomSocket(r.id, c.name) ?? [])),
      ];
    }
    if (socket.kind === "load" || socket.kind === "room") {
      return project.devices.flatMap((d) => d.bindings.flatMap((b) => [
        ...(b.kind === "keypad" ? keyList(b) : []).map((k) => ({
          device: d.id, kind: "btn" as const, id: k.key, name: k.label, cls: String(b.id),
        })),
        ...sourceEdges(b).map((e) => ({
          device: d.id, kind: "edge" as const, id: e.binding, name: e.label,
          cls: `${e.key}:${e.to ? 1 : 0}`,
        })),
      ]));
    }
    if (socket.kind === "sig-out" || socket.kind === "sig-in") {
      const want = socket.kind === "sig-out" ? "consumer" : "provider";
      return wiring.devices
        .filter((w) => w.device !== socket.device)
        .flatMap((w) => w.signal
          .filter((s) => s.dir === want && s.class === socket.cls)
          .map((s) => ({
            device: w.device, kind: want === "consumer" ? "sig-in" as const : "sig-out" as const,
            id: s.id, name: s.name, cls: s.class,
          })));
    }
    if (socket.kind === "ctl") {
      return project.devices
        .filter((d) => d.id !== socket.device)
        .flatMap((d) => d.bindings
          .filter((b) => b.kind === socket.cls)
          .map((b) => ({ device: d.id, kind: "port" as const, id: b.id, name: b.name,
                         cls: b.kind })));
    }
    return wiring.devices
      .filter((w) => w.device !== socket.device)
      .flatMap((w) => w.control
        .filter((c) => c.kind === socket.cls)
        .map((c) => ({ device: w.device, kind: "ctl" as const, id: c.id, name: c.name,
                       cls: c.kind })));
  })();

  // `cls` is part of it: two room boxes differ only by the command they are, and a sensor's
  // two edges differ only by which way the state went.
  const key = (s: Socket) => `${s.device}:${s.kind}:${s.id}:${s.cls}`;
  const already = new Set(joined.map(key));
  // A second cable into an input that already has one is meaningless, so those are hidden.
  // A second *line* from a key to a load is not: press and hold are different lines to the
  // same lamp, which is how a rocker that dims is drawn.
  const button = socket.kind === "btn" || socket.kind === "load";
  const free = button ? options : options.filter((o) => !already.has(key(o)));

  // Grouped by room, because that is how somebody looks for the thing they mean: "the amp in
  // the rack", "the TV in the cinema". Unplaced devices — the rack gear everything is wired
  // to — come first rather than last.
  const byRoom = new Map<string, Socket[]>();
  for (const o of free) {
    const r = project.rooms.find((r) =>
      project.devices.find((d) => d.id === o.device)?.bindings
        .some((b) => r.bindings.includes(b.id)))?.title ?? "No room";
    byRoom.set(r, [...(byRoom.get(r) ?? []), o]);
  }
  const groups = [...byRoom.entries()]
    .sort((a, b) => (a[0] === "No room" ? -1 : b[0] === "No room" ? 1 : a[0].localeCompare(b[0])));

  return (
    <aside className="wirepanel" aria-label={`Connect ${socket.name}`}>
      <div className="wirepanel-head">
        <div>
          <b>{socket.name}</b>
          <span className="sub">{name(socket.device)} · {socket.cls}</span>
        </div>
        <button className="act quiet" aria-label="Close" onClick={onClose}>✕</button>
      </div>

      <div className="wirepanel-body">
        {joined.length > 0 && (
          <>
            <div className="section" style={{ padding: "0 0 4px" }}>Connected to</div>
            {joined.map((o, i) => (
              <div className="wire-opt" key={`${key(o)}-${i}`}>
                <span>{end(o)}</span>
                {o.note && <i>{o.note}</i>}
                <button className="act" disabled={busy} onClick={() => onCut(o)}>Cut</button>
              </div>
            ))}
          </>
        )}

        <div className="section" style={{ padding: "12px 0 4px" }}>
          {socket.kind === "sig-out" ? "Into" : socket.kind === "sig-in" ? "From"
            : socket.kind === "ctl" ? "Driven by"
            : socket.kind === "load" ? "Pressed by" : "Drives"}
        </div>

        {free.length === 0 && (
          <p className="hint" style={{ padding: 0 }}>
            {socket.kind === "btn" ? "Nothing in the project can be driven by a button."
              : socket.kind === "load" ? "No keypad in the project."
              : `Nothing else in the project has a matching ${socket.cls}.`}
          </p>
        )}

        {groups.map(([roomName, rows]) => (
          <div key={roomName}>
            <div className="wirepanel-room">{roomName}</div>
            {rows.map((o) => (
              // Click or drag: the click is the keyboard path and the quick one, the drag is
              // what an installer's hand does when the far end is already on the canvas.
              <button className="wire-opt pick" key={key(o)} disabled={busy}
                      draggable
                      onDragStart={(e) => {
                        e.dataTransfer.setData("application/juno-socket", JSON.stringify(o));
                        e.dataTransfer.effectAllowed = "link";
                      }}
                      onClick={() => onJoin(o)}>
                <span>{end(o)}</span>
                <i>join</i>
              </button>
            ))}
          </div>
        ))}
      </div>
    </aside>
  );
}

/** Could a line ever run between these two?
 *
 *  The test is about *ends*, not about what is already drawn: a receiver and a television are
 *  compatible because one has an HDMI output and the other an HDMI input, whether or not a
 *  cable has been run. Anything already joined is compatible by definition — including a line
 *  drawn before somebody edited a manifest, which should not vanish from the picture just
 *  because the two ends stopped matching.
 */
function joined(
  project: Project,
  wiring: { devices: DeviceWiring[]; control_links: ControlLink[]; signal_links: SignalEnds[] },
  links: Link[],
  a: number,
  b: number,
): boolean {
  if (a === b) return true;
  return wiring.signal_links.some((l) =>
      (l.from_device === a && l.to_device === b) || (l.from_device === b && l.to_device === a))
    || wiring.control_links.some((l) => {
      const owner = project.devices.find((d) => d.bindings.some((x) => x.id === l.to))?.id;
      return (l.device === a && owner === b) || (l.device === b && owner === a);
    })
    || links.some((l) => {
      const from = project.devices
        .find((d) => d.bindings.some((x) => x.id === l.source.binding))?.id;
      const has = (id: number, binding: number) =>
        !!project.devices.find((d) => d.id === id)?.bindings.some((x) => x.id === binding);
      const drives = (id: number) => l.targets.some((t) => t.kind === "binding"
        && has(id, t.id));
      // A device that only supplies a condition is part of this line too — leave it out and
      // the gate has a line coming into it from nowhere.
      const asks = (id: number) => (l.gate?.terms ?? []).some((t) => has(id, t.binding));
      return (from === a && (drives(b) || asks(b)))
        || (from === b && (drives(a) || asks(a)));
    });
}

/** Could a line ever run between these two? Used to tell somebody a device they are about to
 *  drop has nothing this one can join to — see the drop handler. */
function compatible(
  project: Project,
  wiring: { devices: DeviceWiring[]; control_links: ControlLink[]; signal_links: SignalEnds[] },
  links: Link[],
  a: number,
  b: number,
): boolean {
  if (a === b || joined(project, wiring, links, a, b)) return true;

  const bindings = (id: number) => project.devices.find((d) => d.id === id)?.bindings ?? [];
  const w = (id: number) => wiring.devices.find((x) => x.device === id);
  const shares = (x: Set<string>, y: Set<string>) => [...x].some((v) => y.has(v));

  // A cable: one end's output class is the other end's input class.
  const signals = (id: number, dir: "provider" | "consumer") =>
    new Set((w(id)?.signal ?? []).filter((s) => s.dir === dir).map((s) => s.class));
  if (shares(signals(a, "provider"), signals(b, "consumer"))
    || shares(signals(b, "provider"), signals(a, "consumer"))) return true;

  // A control connection: one needs a relay, the other has one.
  const needs = (id: number) => new Set((w(id)?.control ?? []).map((c) => c.kind));
  const provides = (id: number) => new Set(bindings(id).map((x) => x.kind));
  if (shares(needs(a), provides(b)) || shares(needs(b), provides(a))) return true;

  // A button link: one is an input, the other something an input can drive.
  const keys = (id: number) => bindings(id).some((x) => canSource(x));
  const loads = (id: number) => bindings(id).some((x) => DRIVABLE.has(x.kind));
  return (keys(a) && loads(b)) || (keys(b) && loads(a));
}

/** A link's source as the socket that draws it. */
function sourceSocket(project: Project, s: Source): Socket | null {
  const owner = project.devices.find((d) => d.bindings.some((b) => b.id === s.binding));
  if (!owner) return null;
  return s.kind === "key"
    ? { device: owner.id, kind: "btn", id: s.key, name: sourceLabel(project, s),
        cls: String(s.binding) }
    : { device: owner.id, kind: "edge", id: s.binding, name: sourceLabel(project, s),
        cls: `${s.key}:${s.to ? 1 : 0}` };
}

/** What to call a line's source in the rule's own name. */
function sourceLabel(project: Project, s: Source): string {
  const b = project.devices.flatMap((d) => d.bindings).find((x) => x.id === s.binding);
  if (s.kind === "key") {
    return keyList(b ?? ({ capabilities: {} } as never))
      .find((k) => k.key === s.key)?.label ?? `Key ${s.key}`;
  }
  const st = b?.states?.find((x) => x.key === s.key);
  const title = st?.title ?? s.key;
  return s.to ? title : `Not ${title.toLowerCase()}`;
}

/** The source a socket names, for the two socket kinds that start a line. */
function sourceOf(s: Socket): Source | null {
  if (s.kind === "btn") return { kind: "key", binding: Number(s.cls), key: s.id, action: "clicked" };
  // `cls` on an edge socket is `<state key>:<0|1>`.
  if (s.kind === "edge") {
    const [key, to] = s.cls.split(":");
    return { kind: "state", binding: s.id, key, to: to === "1" };
  }
  return null;
}

/** The target a socket names. */
function targetOf(s: Socket): Target | null {
  if (s.kind === "load") return { kind: "binding", id: s.id };
  if (s.kind === "room") return { kind: "room", id: s.id };
  return null;
}

/** The edges a binding can trigger on: a boolean state going each way.
 *
 *  A motion sensor's `detected → true` and `→ false` are two sockets rather than one with a
 *  setting, because they are two different lines an installer draws — motion turns the lights
 *  on, clear turns them off — and drawing them as one would mean the second could not exist.
 *
 *  Deliberately state rather than notification: `detected_changed` fires on both edges and
 *  carries which in a parameter, so it cannot be a socket at all. */
function sourceEdges(b: Binding): { key: string; to: boolean; label: string; binding: number }[] {
  if (b.kind === "keypad") return [];
  return (b.states ?? [])
    .filter((st) => st.type === "bool" && st.key !== "online")
    .flatMap((st) => [
      { key: st.key, to: true, label: st.title, binding: b.id },
      { key: st.key, to: false, label: `Not ${st.title.toLowerCase()}`, binding: b.id },
    ]);
}

/** The proxies that *provide* a control connection, so a binding of one is a socket somebody
 *  can wire to. Mirrors `ControlKind::provider_proxy` in the SDK. */
const CONTROL_PROXIES = new Set(["relay", "contact", "ir_out", "serial_port"]);
