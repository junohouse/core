import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Background, Controls as FlowControls, MiniMap, ReactFlow,
  useEdgesState, useNodesState, type ReactFlowInstance,
  type Connection, type Edge, type Node,
} from "@xyflow/react";
import "@xyflow/react/dist/style.css";
import { toast } from "sonner";
import { api, type Automation, type Command, type Device, type Param, type Project, type Room } from "../../../api";
import type { Gate } from "../../../lib/doc";
import { draggedDevices } from "../../../lib/dragsel";
import { clear } from "../../../lib/layout";
import { useHouseEvents } from "../../../lib/ui";
import {
  canSource, cutLink, linksOf, saveLink, type Link,
} from "../../../lib/links";
import { loadName, roomOf } from "../../../lib/project";
import { buildGraph, compatible, joined, type PendingGate, type Wiring } from "./build";
import { readGateEdge, roomKey } from "./handles";
import {
  commitGate, connect, deleteSelection, editGate, joinSockets, type Edits,
} from "./edits";
import { LinkSettings } from "./LinkSettings";
import { Drawing, NODE_TYPES } from "./nodes";
import { Palette, PALETTE_MIME, type Dropped } from "./Palette";
import { SocketPicker } from "./SocketPicker";
import {
  socketOf, sourceLabel, type DeviceData, type RoomData, type Socket,
} from "./sockets";

/** How long a line stays lit after its key is pressed. Long enough to catch out of the corner
 *  of an eye, short enough that a held key does not leave the canvas green. */
const FLASH_MS = 700;

/** Which button-link lines are firing right now, as source handles.
 *
 *  A button link is drawn as wiring, because what a key *could* do is not something that is
 *  happening. The one moment it is worth more than that is the moment it fires.
 *
 *  There is no event stream to the browser to hear that on: `/events` carries a revision and
 *  the pane re-reads the project. So a press is a *change* between two reads of the keypad's
 *  own `last_action` — `key 2 pressed`, which every keypad proxy carries. A click is a press
 *  and a release, so pressing the same key twice still reads as two changes rather than one
 *  value that happens to be equal to itself.
 *
 *  ponytail: a press that lands and is undone between two reads is not seen. Polling is what
 *  there is; a line that misses a flash is a line that looks like every other line, which is
 *  the state it spends its life in anyway.
 */
function useFiring(project: Project): Set<string> {
  const [firing, setFiring] = useState<Set<string>>(new Set());
  const was = useRef<Map<number, string> | null>(null);

  useEffect(() => {
    const now = new Map<number, string>();
    for (const device of project.devices) {
      for (const binding of device.bindings) {
        const action = (binding.values ?? {}).last_action;
        if (typeof action === "string") now.set(binding.id, action);
      }
    }
    const before = was.current;
    was.current = now;
    // The first read is the baseline. Everything in it is new, and none of it just happened.
    if (!before) return;

    const lit = [...now].flatMap(([binding, action]) => {
      const key = Number(/key (\d+)/.exec(action)?.[1]);
      const changed = before.has(binding) && before.get(binding) !== action;
      return changed && key ? [`btn-${binding}-${key}`] : [];
    });
    if (lit.length === 0) return;

    setFiring((prev) => new Set([...prev, ...lit]));
    const done = window.setTimeout(
      () => setFiring((prev) => new Set([...prev].filter((h) => !lit.includes(h)))),
      FLASH_MS);
    return () => window.clearTimeout(done);
  }, [project]);

  return firing;
}

/**
 * What type each room-command argument is.
 *
 * `/room/commands` publishes argument *names* and nothing else, so a keypad button's editor has
 * to decide here what control to draw for each. Device commands do not need this — their proxy
 * contract carries real types — but a room command is core's own vocabulary and has none.
 *
 * It was previously inlined as `name === "level" || name === "percent" ? "u8" : "string"`, and
 * the `percent` half of that was a workaround for core publishing an argument name its own
 * handler did not read. That is fixed in core; what remains is that everything unlisted fell to
 * `"string"` — so a Mute button offered a text field, sent `"true"` as a string, and core
 * ignored it. Mute worked by coincidence, because ignoring the argument left the default `true`;
 * **unmute was impossible from a keypad.**
 *
 * Keep in step with `Room::COMMANDS` in `core/src/house/room.rs`. An argument missing here is
 * drawn as a text field rather than being lost, which is the right way round to fail.
 */
const ROOM_ARG_TYPE: Record<string, Param["type"]> = {
  level: "u8",   // all_lights_on, set_volume — 0–100, drawn as a percentage
  step: "u8",    // dim_up, dim_down
  source: "u32", // watch, listen — a binding id
  mute: "bool",  // set_mute
};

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
 *  A third — a **button link** — is a rule underneath; see `lib/links.ts`. On this canvas it
 *  is a line like any other.
 *
 *  Rooms are a filter rather than a layout: the graph of a whole house is a hairball, and the
 *  question is nearly always about one or two rooms at a time.
 */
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
  const [wiring, setWiring] = useState<Wiring | null>(null);
  const [busy, setBusy] = useState(false);

  /** The button links, which are rules — see `lib/links.ts` for why. Read here rather than in
   *  a pane of their own, because on this canvas they are lines like any other. */
  const [links, setLinks] = useState<Link[]>([]);
  // Kept as well as the links they became: the color picker's palette is every color the
  // project uses, which includes rules that are not button links.
  const [automations, setAutomations] = useState<Automation[]>([]);
  /** What a *room* can be asked to do. Served by core rather than written down here — see
   *  `Runtime::COMMANDS` — with the project's scenes alongside, so "activate scene" is a list
   *  rather than a typed name. */
  const [roomCommands, setRoomCommands] = useState<Command[]>([]);
  const [scenes, setScenes] = useState<{ id: number; title: string }[]>([]);

  const load = useCallback(async () => {
    try {
      const [w, a, r] = await Promise.all([
        api.wiring(), api.automations(), api.roomCommands(),
      ]);
      setWiring(w);
      setRoomCommands(r.commands.map((c) => ({
        name: c.name, title: c.title, signature: `${c.name}(${c.args.join(", ")})`,
        params: c.args.map((name) => ({
          name, type: ROOM_ARG_TYPE[name] ?? "string" as const,
          optional: true, min: null, max: null, values: [], doc: "",
        })),
      })));
      setScenes(r.scenes.map((x) => ({ id: x.id, title: x.title })));
      setAutomations(a.automations);
      setLinks(linksOf(a.automations));
    } catch (e) { toast.error(String(e)); }
  }, []);
  useEffect(() => {
    void load();
  }, [load]);
  // Controller changes, including a device the Zigbee adapter just discovered, refresh this
  // drawing through SSE. This keeps the installer on the same pan/zoom without polling.
  useHouseEvents(load);

  /** Devices put on the canvas by hand.
   *
   *  Opened from a device, the drawing starts as that device and whatever is already joined to
   *  it — not every box it could conceivably reach. A receiver in a house with forty lights
   *  would otherwise open onto forty boxes nobody asked about. What else belongs in the
   *  picture is the installer's choice: drag a row out of the tree, drag a driver out of the
   *  catalog, or pick one from the palette. */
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
  }, [project.devices, put]);
  useEffect(() => {
    setAdded(new Set());
    setAddedRooms(new Set());
    setPending([]);
  }, [focus?.id, room?.id]);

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
      const mine = roomOf(project, project.devices.find((d) => d.id === id))?.id === room.id;
      return mine && !!wiring && project.devices.some((d) =>
        d.id !== id && joined(project, wiring, links, id, d.id));
    }
    return false;
  }, [focus, room, project, wiring, links, added]);

  /** Which socket was clicked, if any. Clicking is the other way to draw a line: a drag is
   *  quick with a mouse and impossible without one, and on a dense node the two sockets you
   *  want are often not on screen together. */
  const [picking, setPicking] = useState<Socket | null>(null);
  /** Where the line being drawn started, so every other socket can say whether it will take
   *  it. React Flow only marks the one under the pointer. */
  const [drawing, setDrawing] = useState<Socket | null>(null);

  // What this canvas is about. It keys the flow below, so a different device or room gets a
  // fresh canvas fitted to its own boxes — while data arriving for the *same* subject leaves
  // pan and zoom exactly where somebody put them.
  const subject = focus ? `d${focus.id}` : room ? `r${room.id}` : "all";

  useEffect(() => { setPicking(null); }, [subject]);
  // Stable, so the nodes built below do not have to be rebuilt to keep it fresh.
  const pick = useCallback((s: Socket) => setPicking(s), []);
  // The op buttons live in node data built two seconds ago, so they go through a ref rather
  // than capturing the rules as they were then.
  const gateOpRef = useRef<(id: string, op: Gate["op"]) => void>(() => {});
  const onOp = useCallback((id: string, op: Gate["op"]) => gateOpRef.current(id, op), []);

  const built = useMemo(
    () => wiring
      ? buildGraph({ project, wiring, links, pending, focus, roomCommands, addedRooms,
                     inScope, onPick: pick, onOp })
      : { nodes: [] as Node[], edges: [] as Edge[] },
    [wiring, links, project, inScope, focus, roomCommands, pick, onOp, addedRooms, pending],
  );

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
    // `className` too: a cable going live changes neither id nor label, and without it the
    // canvas kept an animated line running to an input the television had already left.
    built.edges.map((e) => [e.id, e.label ?? "", e.className ?? ""]),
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

  // Lines lit by a key being pressed. Layered on rather than built in: `built` is rebuilt only
  // when the graph's *shape* changes, and a flash is neither a new line nor a new label.
  const firing = useFiring(project);
  const shown = useMemo(
    () => (firing.size === 0 ? edges : edges.map((e) =>
      firing.has(String(e.sourceHandle))
        ? { ...e, className: `${e.className ?? ""} firing` }
        : e)),
    [edges, firing]);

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

  /** Everything a gesture writes, and the one place that says the canvas is busy. See
   *  `edits.ts` — the rules about what cutting a line means live there. */
  // Through a ref: a handler built two seconds ago — a node's own button, a queued effect —
  // must still write against today's rules rather than the ones it closed over.
  const editsRef = useRef<Edits>({ project, links, roomCommands, setPending, reload: load });
  editsRef.current = { project, links, roomCommands, setPending, reload: load };
  const write = useCallback(async (run: (e: Edits) => Promise<unknown>) => {
    setBusy(true);
    try { await run(editsRef.current); } finally { setBusy(false); }
  }, []);

  gateOpRef.current = (id, op) => { void write((e) => editGate(e, id, { op })); };

  /** A finished gate becomes a rule as soon as it has a trigger, something it drives and
   *  something in it. Guarded, because the effect re-runs while the write is in flight. */
  const committing = useRef<Set<string>>(new Set());
  useEffect(() => {
    const g = pending.find((p) => p.when && p.outs.length > 0 && p.terms.length > 0
      && !committing.current.has(p.id));
    if (!g) return;
    committing.current.add(g.id);
    void write(async (e) => {
      const at = flow.current?.getNode(g.id)?.position;
      if (!await commitGate(e, g, at)) committing.current.delete(g.id);
    });
  }, [pending, write]);

  const join = useCallback(
    (a: Socket, b: Socket, cut = false) => write((e) => joinSockets(e, a, b, cut)), [write]);
  const onDelete = useCallback(
    (sel: { nodes: Node[]; edges: Edge[] }) => void write((e) => deleteSelection(e, sel)),
    [write]);

  /** Opening a line: what a press sends is the only thing about it that is not already on
   *  screen. Signal and control lines carry nothing, so only a button line has anything to
   *  open. */
  const [editing, setEditing] = useState<Link | null>(null);
  // A line drawn is half a sentence: this key does *something* to that lamp. What it does is
  // the next thing somebody was going to say, and until this it meant finding the line again
  // and clicking it — so a freshly drawn button link opens its own settings. Only a fresh one:
  // `connect` returns nothing for a cable or a control binding, which carry no question.
  const onConnect = useCallback((c: Connection) => void write(async (e) => {
    const made = await connect(e, c);
    if (made) setEditing(made);
  }), [write]);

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
               const strangers = focus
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
             // A driver out of the catalog: add one to the room this drawing is about, which
             // is the wizard's job, and put it on the canvas when it arrives.
             if (onAddDriver) { catching.current = true; onAddDriver(raw); }
           }}>
        {nodes.length > 0 && (
        <Drawing.Provider value={drawing}>
        <ReactFlow key={subject} nodes={nodes} edges={shown} nodeTypes={NODE_TYPES}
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
            the tree, out of the catalog, or out of this. */}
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
                      onCut={async (other) => { await join(picking, other, true); }}
                      onChanged={() => { setPicking(null); void load(); }} />
      )}
    </div>
  );
}
