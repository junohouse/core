/** Turning a project and its wiring into boxes and lines.
 *
 *  Kept out of the canvas component because it is arithmetic, not interaction: which devices
 *  belong in this drawing, where an unplaced box goes, and which of the four kinds of line
 *  runs between which two sockets. The component owns state and gestures; this owns the
 *  picture.
 */

import type { Edge, Node } from "@xyflow/react";
import type {
  Command, ControlLink, Device, DeviceWiring, Project, SignalEnds,
} from "../../../api";
import type { Gate, Term } from "../../../lib/doc";
import {
  DRIVABLE, canSource, commandsFor, keyList, summarize,
  type Link, type Source, type Target,
} from "../../../lib/links";
import { CONTROL_PROXIES, roomName, sourceEdges } from "../../../lib/project";
import { grid, type Spot } from "../../../lib/layout";
import { gateEdgeId, roomKey, splitRoomKey, targetTag } from "./handles";
import { liveSignals } from "./live";
import { termLabel, type DeviceData, type Socket } from "./sockets";

/** Everything the canvas is drawn from, in one answer — see `api.wiring`. */
export type Wiring = {
  devices: DeviceWiring[];
  control_links: ControlLink[];
  signal_links: SignalEnds[];
  layout: Record<string, { x: number; y: number }>;
};

/** A gate somebody has dropped but not finished wiring. It is not a rule yet — see `pending`
 *  in the canvas. */
export type PendingGate = {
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

/** The sockets a device box shows.
 *
 *  One builder, used by the canvas and by the palette you drag boxes out of — a palette that
 *  drew its own tidier version of a device was a palette that lied, and the two drifted the
 *  first time a socket was added to one of them.
 */
export function deviceData(
  project: Project,
  wired: DeviceWiring | undefined,
  d: Device,
  opts: {
    onPick: (s: Socket) => void; focused?: boolean; preview?: boolean;
    /** Edges a line already runs from — see `DeviceData.linked`. */
    linked?: Set<string>;
  },
): DeviceData {
  return {
    onPick: opts.onPick,
    label: d.name,
    // Sources are outputs and loads are inputs, which is what they are: the press — or the
    // motion — leaves here and arrives at the light.
    keys: d.bindings.filter((b) => b.kind === "keypad")
      .flatMap((b) => keyList(b).map((k) => ({ ...k, binding: b.id }))),
    // Qualified only when the device has more than one binding that offers edges — see
    // `sourceEdges`. A television that is both a player and a screen offers `Muted` from each.
    edges: (() => {
      const offering = d.bindings.filter((b) => sourceEdges(b).length > 0);
      return offering.flatMap((b) => sourceEdges(b, offering.length > 1));
    })(),
    // Which of those a line already runs from, as `<binding>:<key>:<0|1>`. A socket somebody
    // has wired must be on the block whatever else is hidden — the alternative is a line drawn
    // to nothing.
    linked: opts.linked ?? new Set<string>(),
    loads: d.bindings.filter((b) => DRIVABLE.has(b.kind))
      .map((b) => ({ id: b.id, name: b.name, kind: b.kind })),
    room: roomName(project, d),
    focused: opts.focused ?? false,
    signal: wired?.signal ?? [],
    control: wired?.control ?? [],
    ports: d.bindings.filter((b) => CONTROL_PROXIES.has(b.kind))
      .map((b) => ({ id: b.id, name: b.name, kind: b.kind })),
    ...(opts.preview ? { preview: true } : {}),
  };
}

/** Is this device worth a box at all? A keypad declares no connections and neither does a
 *  bulb, and both are now ends of a line — so "has something to wire" is wider than the
 *  manifest's own view of it. */
export const wirable = (d: Device, wired: boolean) =>
  wired || d.bindings.some((b) => canSource(b) || DRIVABLE.has(b.kind));

export function buildGraph({
  project, wiring, links, pending, focus, roomCommands, addedRooms, inScope, onPick, onOp,
}: {
  project: Project;
  wiring: Wiring;
  links: Link[];
  pending: PendingGate[];
  focus?: Device;
  roomCommands: Command[];
  addedRooms: Set<string>;
  inScope: (id: number) => boolean;
  onPick: (s: Socket) => void;
  onOp: (gate: string, op: Gate["op"]) => void;
}): { nodes: Node[]; edges: Edge[] } {
  const wired = new Map(wiring.devices.map((w) => [w.device, w]));
  const shown = project.devices.filter((d) => wirable(d, wired.has(d.id)) && inScope(d.id));

  // Providers of control — the relay banks and IR ports — are ordinary bindings on ordinary
  // devices, so they are drawn as sockets on whatever device has them.
  const ports = new Map<number, { id: number; name: string; kind: string }[]>();
  for (const d of project.devices) {
    const p = d.bindings.filter((b) => CONTROL_PROXIES.has(b.kind));
    if (p.length) ports.set(d.id, p.map((b) => ({ id: b.id, name: b.name, kind: b.kind })));
  }
  // A device with nothing but control ports is still worth drawing when something in scope is
  // wired to it — otherwise the line runs off the edge of the picture.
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

  // Where each box goes. A saved position wins; anything nobody has moved gets the next free
  // slot on a grid — *free* meaning not on top of a box that was moved there, which is how a
  // keypad and the lamp it drives ended up drawn exactly on top of each other.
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
        onPick, room: r.id, label: r.title, command,
        title: roomCommands.find((c) => c.name === command)?.title
          ?? command.replace(/_/g, " "),
      },
    }];
  });

  // Every state edge a line already starts from, saved or half-drawn. A block hides the
  // outputs nobody has asked for, and this is what it must never hide.
  const edgeKey = (s: Source) =>
    s.kind === "state" ? `${s.binding}:${s.key}:${s.to ? 1 : 0}` : null;
  const linkedEdges = new Set<string>(
    [
      ...links.map((l) => l.source),
      // A gate's own trigger counts too: it is a line from that socket like any other.
      ...pending.map((g) => g.when).filter((w): w is Source => !!w),
    ].flatMap((s) => {
      const key = s ? edgeKey(s) : null;
      return key ? [key] : [];
    }),
  );

  const nodes: Node[] = all.map((d) => ({
    id: String(d.id),
    type: "device",
    position: wiring.layout[String(d.id)] ?? nextFree(),
    data: deviceData(project, wired.get(d.id), d,
                     { onPick, focused: focus?.id === d.id, linked: linkedEdges }),
  }));

  const here = new Set(all.map((d) => d.id));
  const deviceOf = (binding: number) =>
    project.devices.find((d) => d.bindings.some((b) => b.id === binding))?.id;

  /** Every gate on this drawing: the ones a saved rule already has, and the ones somebody has
   *  dropped but not finished. Both draw identically — an unfinished one is a gate with a
   *  socket still empty, not a different kind of box. */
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
      onOp: (op: Gate["op"]) => onOp(g.id, op),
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

  // Which cables are carrying, house-wide. Worked out over the whole wiring rather than over
  // what is in this drawing: a chain that starts in a rack and ends at a television in here runs
  // through devices the room filter has excluded, and following it inside the filter would lose
  // the path halfway along it.
  const carrying = liveSignals(project, wiring);

  const edges: Edge[] = [
    // One line per thing a link drives: a rule with three lights is three lines, so cutting
    // one is cutting one. A link with a gate is drawn through it instead — see below.
    ...links.filter((l) => !gateFor(l)).flatMap((l) => {
      const from = startsAt(l.source);
      if (!from) return [];
      const label = summarize(l, commandsFor(project, l.targets, roomCommands));
      return l.targets.flatMap((t) => {
        const to = endsAt(t, l.command);
        return to ? [{
          id: `b:${l.id}:${t.kind === "room" ? `r${t.id}` : t.id}`,
          ...from, ...to, className: "edge-button", label,
        }] : [];
      });
    }),
    // A gated line is three families of line: the trigger into the gate, whatever has to hold
    // into its `if`, and what it drives coming out.
    ...gates.flatMap((g): Edge[] => {
      const label = g.link
        ? summarize(g.link, commandsFor(project, g.link.targets, roomCommands))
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
      .map((l) => {
        const id = `s:${l.from_device}:${l.from_connection}:${l.to_device}:${l.to_connection}`;
        // The one cable in the room that is actually carrying, drawn as such. Every other line
        // on this canvas says what the house *could* do; this says what it is doing, which is
        // the question somebody standing in front of a set that is on the wrong input has.
        const live = carrying.has(id);
        return {
          id,
          source: String(l.from_device), sourceHandle: `sig-out-${l.from_connection}`,
          target: String(l.to_device), targetHandle: `sig-in-${l.to_connection}`,
          className: live ? "edge-signal live" : "edge-signal", animated: live,
        };
      }),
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
}

/** Could a line ever run between these two?
 *
 *  The test is about *ends*, not about what is already drawn: a receiver and a television are
 *  compatible because one has an HDMI output and the other an HDMI input, whether or not a
 *  cable has been run. Anything already joined is compatible by definition — including a line
 *  drawn before somebody edited a manifest, which should not vanish from the picture just
 *  because the two ends stopped matching.
 */
export function joined(
  project: Project, wiring: Wiring, links: Link[], a: number, b: number,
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
export function compatible(
  project: Project, wiring: Wiring, links: Link[], a: number, b: number,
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
