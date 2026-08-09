import { useRef, useState, type ReactNode } from "react";
import { PanelsTopLeft } from "lucide-react";
import type { Binding, Device, Project } from "../../api";
import { parseSignature } from "../../lib/doc";
import { roomOf } from "../../lib/project";
import { classIcon } from "../../components/icons";
import { Tip } from "../../components/Dialogs";

/** A palette entry. `drag` is the whole payload — what it becomes depends on the zone it
 *  lands in, which is [`RuleEditor.add`]'s job. */
type Item = { drag: string; label: string; sub: string; title?: string };

/** The house as a tree, the same shape as System Design: rooms, the devices in them, and
 *  under each device everything it reports and everything it can be told to do. Every line is
 *  draggable — the leaves say exactly which state, event or command they are, so dropping one
 *  builds the rule directly rather than leaving you to pick it again. */
export function DeviceTree({ project, reportsOnly, onPick }: {
  project: Project; reportsOnly?: boolean; onPick?: (drag: string) => void;
}) {
  const [filter, setFilter] = useState("");
  const [toggled, setToggled] = useState<Set<string>>(new Set());
  const q = filter.trim().toLowerCase();

  // Rooms start open, devices closed: the list of what is in the house, then the detail of one
  // device when you ask for it. Filtering opens everything, or matches would stay hidden.
  const isOpen = (id: string) =>
    q !== "" || (toggled.has(id) !== id.startsWith("room:"));
  const toggle = (id: string) => setToggled((prev) => {
    const next = new Set(prev);
    next.has(id) ? next.delete(id) : next.add(id);
    return next;
  });

  const leaves = (b: Binding): Item[] => [
    // The name a person uses leads; the wire name stays visible, because a rule that says
    // "Brightness" still has to be findable by someone who knows it as `level`.
    ...b.states.map((s): Item => ({
      drag: `state:${b.id}:${s.key}`, label: s.title, sub: s.key, title: `${s.key} · ${s.type}`,
    })),
    ...b.events.map((e): Item => ({
      drag: `event:${b.id}:${e.name}`, label: e.title, sub: e.name, title: e.name,
    })),
    // Parameter names only: a contract's allowed values can be a dozen strings long, and the
    // node you drop this into offers them as a dropdown anyway. The full signature is the
    // hover text.
    ...(reportsOnly ? [] : b.commands.map((c): Item => {
      const params = parseSignature(c.signature);
      return {
        drag: `cmd:${b.id}:${c.name}`, label: c.title, title: c.signature,
        sub: params.length === 0 ? c.name
          : `${c.name}(${params.map((p) => p.name + (p.optional ? "?" : "")).join(", ")})`,
      };
    })),
  ];
  const hit = (s: string) => s.toLowerCase().includes(q);
  const shown = (b: Binding) =>
    q === "" ? leaves(b) : leaves(b).filter((l) => hit(l.label) || hit(l.sub));
  // A device stays in a filtered tree if it matches itself or anything under it.
  const keep = (d: Device) => q === "" || hit(d.name)
    || d.bindings.some((b) => hit(b.name) || shown(b).length > 0);

  const unplaced = project.devices.filter((d) => !roomOf(project, d)).filter(keep);

  const branch = (d: Device) => (
    <DeviceBranch key={d.id} device={d} open={isOpen(`dev:${d.id}`)}
                  onToggle={() => toggle(`dev:${d.id}`)} shown={shown} onPick={onPick} />
  );

  return (
    <>
      <input style={{ width: "100%", marginBottom: 8 }} placeholder="Filter"
             value={filter} onChange={(e) => setFilter(e.target.value)} />
      <div className="tw">
        {project.rooms.map((room) => {
          const devices = project.devices.filter((d) => roomOf(project, d)?.id === room.id).filter(keep);
          if (q !== "" && devices.length === 0 && !hit(room.title)) return null;
          const open = isOpen(`room:${room.id}`);
          return (
            <div key={room.id}>
              <Row depth={0} open={open} onToggle={() => toggle(`room:${room.id}`)}
                   drag={onPick ? undefined : `room:${room.id}`}
                   icon={<PanelsTopLeft size={13} strokeWidth={1.8} />}
                   label={room.title} meta={`${devices.length}`} />
              {open && devices.map(branch)}
            </div>
          );
        })}

        {unplaced.length > 0 && (
          <>
            <Row depth={0} icon={<PanelsTopLeft size={13} strokeWidth={1.8} />}
                 label="Not in a room" meta={`${unplaced.length}`} />
            {unplaced.map(branch)}
          </>
        )}
      </div>
    </>
  );
}

type RowProps = {
  depth: number; icon: ReactNode; label: string; meta: string;
  drag?: string; open?: boolean; onToggle?: () => void; title?: string;
  onPick?: (drag: string) => void;
};

export function Row({ depth, icon, label, meta, drag, open, onToggle, title, onPick }: RowProps) {
  // Hovering a closed device mid-drag opens it, the way a folder does: you cannot click to
  // expand while your hand is full.
  const spring = useRef<number | undefined>(undefined);
  const hold = () => {
    if (open === false && onToggle) spring.current = window.setTimeout(onToggle, 450);
  };
  const release = () => window.clearTimeout(spring.current);

  return (
    <Tip side="right" text={title ?? (drag ? "Drag into When, If or Then" : undefined)}>
    <div className="tw-row" style={{ paddingLeft: 4 + depth * 14 }}
         draggable={drag !== undefined}
         onDragStart={(e) => drag && e.dataTransfer.setData("text/plain", drag)}
         onDragEnter={hold} onDragLeave={release} onDrop={release} onDragEnd={release}
         onClick={onToggle ?? (drag && onPick ? () => onPick(drag) : undefined)}>
      <span className="tw-tw">{open === undefined ? "" : open ? "▾" : "▸"}</span>
      <span className="tw-ic">{icon}</span>
      <span className="tw-label">{label}</span>
      {/* A signature can be longer than the panel; the name matters more than the detail. */}
      <span className="tw-meta" style={{ maxWidth: "55%", overflow: "hidden",
                                         textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
        {meta}
      </span>
    </div>
    </Tip>
  );
}

/** One device: its bindings when it has more than one, and their leaves. */
function DeviceBranch({ device, open, onToggle, shown, onPick }: {
  device: Device; open: boolean; onToggle: () => void; shown: (b: Binding) => Item[];
  onPick?: (drag: string) => void;
}) {
  const single = device.bindings.length === 1;
  return (
    <>
      <Row depth={1} open={open} onToggle={onToggle}
           drag={single && !onPick ? `binding:${device.bindings[0].id}` : undefined}
           icon={classIcon(device.bindings[0]?.kind ?? "", 13)}
           label={device.name}
           meta={device.bindings.map((b) => b.state).filter((s) => s !== "—")[0] ?? ""} />
      {open && device.bindings.map((b) => (
        <div key={b.id}>
          {!single && (
            <Row depth={2} drag={onPick ? undefined : `binding:${b.id}`} icon={classIcon(b.kind, 12)}
                 label={b.name} meta={b.kind} />
          )}
          {shown(b).map((l) => (
            <Row key={l.drag} depth={single ? 2 : 3} drag={l.drag} title={l.title} onPick={onPick}
                 icon={<span style={{ color: "var(--dim)" }}>·</span>}
                 label={l.label} meta={l.sub} />
          ))}
        </div>
      ))}
    </>
  );
}
