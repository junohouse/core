import { toast } from "sonner";
import { api, type Command, type Project } from "../../../api";
import { Picker } from "../../../components/fields";
import {
  DRIVABLE, commandsFor, keyList, sameTarget, summarize, type Link,
} from "../../../lib/links";
import { roomOf, sourceEdges } from "../../../lib/project";
import type { Wiring } from "./build";
import {
  loadSocket, portSocket, roomSocket, sourceOf, sourceSocket, targetOf, type Socket,
} from "./sockets";

/** Everything that could go on the other end of this socket, and what is already there.
 *
 *  The list is the same set the canvas would let a drag land on, written out — which is what
 *  makes it an answer to "what can this reach" as well as a way to connect without a pointer.
 */
export function SocketPicker({ socket, project, wiring, links, roomCommands, busy,
                               onJoin, onCut, onChanged, onClose }: {
  socket: Socket;
  project: Project;
  roomCommands: Command[];
  wiring: Wiring;
  links: Link[];
  busy: boolean;
  onJoin: (other: Socket) => void;
  onCut: (other: Socket) => void;
  /** Something about the port itself changed, rather than what it is joined to. */
  onChanged: () => void;
  onClose: () => void;
}) {
  const name = (d: number) =>
    project.devices.find((x) => x.id === d)?.name ?? `device ${d}`;

  // Every contract this jack could present. Only a control port has any, and only a combo one
  // has more than its own.
  const alternates = (socket.kind === "port"
    && project.devices.find((d) => d.id === socket.device)
      ?.bindings.find((b) => b.id === socket.id)?.alternates) || [];
  // A device with one binding usually names it the same thing, and repeating it on both sides
  // of the separator reads as a bug. A room has no device to qualify it with at all.
  const end = (s: Socket) =>
    s.kind === "room" || s.name === name(s.device)
      ? s.name
      : `${name(s.device)} · ${s.name}`;

  /** A room command as a socket, titled the way core titles it. */
  const room = (id: number, command: string) =>
    roomSocket(project, id, command,
      roomCommands.find((c) => c.name === command)?.title ?? command.replace(/_/g, " "));

  function far(device: number, id: number, kind: "sig-in" | "sig-out"): Socket {
    const c = wiring.devices.find((w) => w.device === device)?.signal.find((s) => s.id === id);
    return { device, kind, id, name: c?.name ?? String(id), cls: c?.class ?? "" };
  }

  // What is on the other end now.
  const joined: Socket[] = (() => {
    // A source socket: everything it drives. A target socket: everything that drives it.
    const mine = sourceOf(socket);
    if (mine) {
      return links
        .filter((l) => l.source.kind === mine.kind && l.source.binding === mine.binding
          && (mine.kind === "key"
            ? (l.source as Extract<typeof mine, { kind: "key" }>).key === mine.key
            : (l.source as Extract<typeof mine, { kind: "state" }>).key === mine.key
              && (l.source as Extract<typeof mine, { kind: "state" }>).to === mine.to))
        .flatMap((l) => l.targets.flatMap((t) => {
          const s = t.kind === "room" ? room(t.id, l.command) : loadSocket(project, t.id);
          return s ? [{ ...s, note: summarize(l, commandsFor(project, l.targets, roomCommands)),
                        linkId: l.id }] : [];
        }));
    }
    const target = targetOf(socket);
    if (target) {
      return links
        .filter((l) => l.targets.some((t) => sameTarget(t, target)))
        .flatMap((l) => {
          const s = sourceSocket(project, l.source);
          return s ? [{ ...s, note: summarize(l, commandsFor(project, l.targets, roomCommands)),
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
        .flatMap((l) => portSocket(project, l.to) ?? []);
    }
    return wiring.control_links
      .filter((l) => l.to === socket.id)
      .flatMap((l): Socket[] => {
        const c = wiring.devices.find((w) => w.device === l.device)
          ?.control.find((c) => c.id === l.control);
        return c ? [{ device: l.device, kind: "ctl", id: c.id, name: c.name, cls: c.kind }] : [];
      });
  })();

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
          roomCommands.flatMap((c) => room(r.id, c.name) ?? [])),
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
    const r = roomOf(project, project.devices.find((d) => d.id === o.device))?.title
      ?? "No room";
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
        {/* What this port *is*, before what it is joined to.
            A 3.5 mm jack is an emitter or a serial lead depending on what somebody plugged
            into it, and this is where they are already clicking when they are thinking about
            that jack. Only drawn for a port that has a choice, which is nearly none of them.
            Refused while something is wired to it — the error names what to unplug, because a
            cable dropped on the installer's behalf is a room that stops working silently. */}
        {alternates.length > 1 && (
          <>
            <div className="section" style={{ padding: "0 0 4px" }}>This port is</div>
            <div className="wire-opt">
              <Picker value={socket.cls}
                      options={alternates.map((a) => ({
                        id: a.type,
                        label: a.title,
                      }))}
                      disabled={busy}
                      onChange={async (want) => {
                        const r = await api.setBindingType(socket.id, want);
                        if (r.error) toast.error(r.error); else onChanged();
                      }} />
            </div>
          </>
        )}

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
