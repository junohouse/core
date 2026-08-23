import { useState } from "react";
import { House, Plus, Router, TriangleAlert, Wand2 } from "lucide-react";
import type { Device, Project, Room } from "../../api";
import { dragPayload, draggedDevices } from "../../lib/dragsel";
import { activate, cx } from "../../lib/ui";
import { ownedByItsParent } from "../../lib/project";
import { classIcon, RoomIcon, Twisty } from "../../components/icons";
import { Tip } from "../../components/Dialogs";
import { bridgesOf, devicesIn, summaryOf, unplacedOf } from "./tree";
import type { MenuTarget, Sel } from "./SystemDesign";

/** Dragging several rows should look like several rows, or the drag says "one" while the
 *  selection says "five" — which is the whole reason anyone doubted it moved them all. The
 *  browser reads the element once, during `dragstart`, so it is attached, handed over, and
 *  taken away on the next tick. */
function dragGhost(count: number): HTMLElement {
  const el = document.createElement("div");
  el.className = "tw-ghost";
  el.textContent = `${count} devices`;
  document.body.appendChild(el);
  setTimeout(() => el.remove(), 0);
  return el;
}

/** The house as it is: bridges, then rooms and what is in them, then anything nobody has
 *  filed yet. Selection, expansion and what a drag carries live above this — see
 *  `SystemDesign` — because a shift-range and the context menu both need them. */
export function SystemTree({
  project, sel, marked, expanded, open, openBridges,
  onSelect, onPick, onExpand, onToggleRoom, onToggleBridges, onMenu,
  onDropDevices, onDropDriver, onDeleteMarked, onAddRoom,
}: {
  project: Project;
  sel: Sel;
  /** Rows in a multi-selection — what Delete and the context menu act on. */
  marked: Set<number>;
  /** Devices whose own children or group members are showing. */
  expanded: Set<number>;
  /** Rooms that are open. */
  open: Set<number>;
  openBridges: boolean;
  onSelect: (s: Sel) => void;
  onPick: (id: number, e: React.MouseEvent | React.KeyboardEvent) => void;
  onExpand: (id: number) => void;
  onToggleRoom: (id: number) => void;
  onToggleBridges: () => void;
  onMenu: (e: React.MouseEvent, t: MenuTarget) => void;
  onDropDevices: (ids: number[], roomTitle: string) => void;
  onDropDriver: (driverId: string, room: Room | null) => void;
  onDeleteMarked: () => void;
  onAddRoom: () => void;
}) {
  // A room id, or the project itself. Dropping onto the project rather than into a room is
  // how a bridge arrives: it lives in a cupboard and serves the whole house, so there is no
  // true answer to "which room", and every room row being the only target meant the gesture
  // needed a lie to complete.
  const [dropRoom, setDropRoom] = useState<number | "project" | null>(null);
  const bridges = bridgesOf(project);
  const unplaced = unplacedOf(project);

  // Dropped on the project, or on the Bridges group: added with no room. What that means is
  // `addTo`'s to decide — a bridge is placed nowhere, and anything else is told to pick a room
  // rather than being filed into whichever one was first in the list.
  const intoProject = {
    onDragOver: (e: React.DragEvent) => { e.preventDefault(); setDropRoom("project"); },
    onDragLeave: () => setDropRoom(null),
    onDrop: (e: React.DragEvent) => {
      e.preventDefault();
      setDropRoom(null);
      const p = e.dataTransfer.getData("text/plain");
      // Devices are moved between rooms, and there is no room here to move them to.
      if (draggedDevices(p)) return;
      onDropDriver(p, null);
    },
  };

  return (
  <div className="panel">
    <div className="panel-head">
      <span className="panel-title">System</span>
      <span style={{ marginLeft: "auto" }} />
      <Tip text="Add room">
        <button className="icon-btn" aria-label="Add room" onClick={onAddRoom}>
          <Plus size={15} strokeWidth={2} />
        </button>
      </Tip>
    </div>
    <div className="panel-body">
      <div className="tw" role="tree" aria-label="System" tabIndex={-1}
           onKeyDown={(e) => {
             if (e.key !== "Delete" && e.key !== "Backspace") return;
             if (marked.size === 0) return;
             e.preventDefault();
             onDeleteMarked();
           }}>
        <div className={cx("tw-row", sel.kind === "project" && "sel",
                           dropRoom === "project" && "drop")}
             role="treeitem" tabIndex={0} aria-selected={sel.kind === "project"}
             onKeyDown={(e) => activate(e, () => onSelect({ kind: "project" }))}
             onClick={() => onSelect({ kind: "project" })}
             {...intoProject}>
          <Twisty open />
          <span className="tw-ic"><House size={14} strokeWidth={1.8} /></span>
          <span className="tw-label">Project</span>
          <span className="tw-meta">{project.devices.length}</span>
        </div>

        {bridges.length > 0 && (
          <>
            <div className={cx("tw-row", dropRoom === "project" && "drop")}
                 style={{ paddingLeft: 14 }}
                 role="treeitem" tabIndex={0} aria-expanded={openBridges}
                 onKeyDown={(e) => activate(e, () => onToggleBridges())}
                 onClick={() => onToggleBridges()}
                 {...intoProject}>
              <Twisty open={openBridges} />
              <span className="tw-ic"><Router size={14} strokeWidth={1.8} /></span>
              <span className="tw-label">Bridges</span>
              <span className="tw-meta">{bridges.length}</span>
            </div>
            {openBridges && bridges.map((d) => (
              <DeviceNode key={d.id} device={d} project={project} depth={1}
                          sel={sel} marked={marked} expanded={expanded}
                          onExpand={onExpand} onPick={onPick}
                          onMenu={onMenu} />
            ))}
          </>
        )}

        {project.rooms.map((room) => {
          const devices = devicesIn(project, room);
          const isOpen = open.has(room.id);
          return (
            <div key={room.id}>
              <div className={cx("tw-row",
                                 sel.kind === "room" && sel.id === room.id && "sel",
                                 dropRoom === room.id && "drop")}
                   style={{ paddingLeft: 14 }}
                   role="treeitem" tabIndex={0}
                   aria-selected={sel.kind === "room" && sel.id === room.id}
                   aria-expanded={isOpen}
                   onKeyDown={(e) => activate(e, () => onSelect({ kind: "room", id: room.id }))}
                   onContextMenu={(e) => {
                     onSelect({ kind: "room", id: room.id });
                     onMenu(e, { kind: "room", room });
                   }}
                   onClick={() => onSelect({ kind: "room", id: room.id })}
                   onDragOver={(e) => { e.preventDefault(); setDropRoom(room.id); }}
                   onDragLeave={() => setDropRoom(null)}
                   onDrop={(e) => {
                     e.preventDefault(); setDropRoom(null);
                     const p = e.dataTransfer.getData("text/plain");
                     const dragged = draggedDevices(p);
                     if (dragged) onDropDevices(dragged, room.title);
                     else onDropDriver(p, room);
                   }}>
                <Twisty open={devices.length ? isOpen : undefined}
                        onToggle={(e) => { e.stopPropagation(); onToggleRoom(room.id); }} />
                <span className="tw-ic">
                  <RoomIcon title={room.title} icon={room.icon} />
                </span>
                <span className="tw-label">{room.title}</span>
                <span className="tw-meta">{devices.length}</span>
              </div>

              {isOpen && devices.map((d) => (
                <DeviceNode key={d.id} device={d} project={project} depth={1}
                            sel={sel} marked={marked} expanded={expanded}
                            onExpand={onExpand} onPick={onPick}
                            onMenu={onMenu} />
              ))}
            </div>
          );
        })}

        {unplaced.length > 0 && (
          <>
            <div className="tw-row" style={{ paddingLeft: 14, color: "var(--dim)" }}>
              <Twisty open />
              <span className="tw-ic"><Wand2 size={14} strokeWidth={1.8} /></span>
              <span className="tw-label">Not in a room</span>
              <span className="tw-meta">{unplaced.length}</span>
            </div>
            {unplaced.map((d) => (
              <DeviceNode key={d.id} device={d} project={project} depth={1}
                          sel={sel} marked={marked} expanded={expanded}
                          onExpand={onExpand} onPick={onPick}
                          onMenu={onMenu} />
            ))}
          </>
        )}
      </div>
    </div>
  </div>
  );
}

function DeviceNode({ device, project, depth, sel, marked, expanded, onExpand, onPick,
                      onMenu, showRoom }: {
  device: Device; project: Project; depth: number;
  sel: Sel; marked: Set<number>;
  expanded: Set<number>; onExpand: (id: number) => void;
  onPick: (id: number, e: React.MouseEvent | React.KeyboardEvent) => void;
  onMenu: (e: React.MouseEvent, t: { kind: "device"; device: Device }) => void;
  showRoom?: boolean;
}) {
  const open = expanded.has(device.id);
  // Reachability is not state. A television unplugged at the wall reports nothing at all,
  // which reads identically to one that is simply switched off — so it is drawn differently
  // rather than left to look like an ordinary quiet device.
  // Why this device is not the control path, when core says it is not. Only a CEC link ever
  // has one — see `Runtime::cec_status`.
  const stoodDown = device.bindings.map((b) => b.cec).find(Boolean)?.in_use === false
    ? device.bindings.map((b) => b.cec).find(Boolean)?.why ?? ""
    : null;
  const offline = device.reachable === false;
  const disconnected = device.bindings.some((binding) => binding.connected === false);
  // What it is *doing*, read off the values rather than the prose. This tested the summary
  // for the words "off" and "—", so a television whose `tv` binding said off and whose
  // `media_player` binding said "stopped" came out green: "stopped" is neither of those
  // strings, and `some` only needs one. Stopped is the opposite of live.
  const live = !offline && device.bindings.some((b) => {
    if (b.values.on === true) return true;
    if (typeof b.values.level === "number" && b.values.level > 0) return true;
    return b.values.transport === "playing";
  });
  const isBridge = device.children.length > 0;
  // A group's members hang off it exactly the way a bridge's children do. Same twisty, same
  // nesting — the tree already knew how to draw "these belong to that", and a group is that.
  const nested = device.is_group ? device.members : device.children;
  const children = project.devices.filter((d) => nested.includes(d.id));

  return (
    <>
      <div className={cx("tw-row",
                         sel.kind === "device" && sel.id === device.id && "sel",
                         marked.has(device.id) && "marked")}
           style={{ paddingLeft: 14 + depth * 16 }}
           draggable
           role="treeitem" tabIndex={0}
           aria-selected={sel.kind === "device" && sel.id === device.id}
           onDragStart={(e) => {
             // Dragging inside the selection takes all of it; dragging outside acts on that
             // row alone — the same rule the context menu below follows.
             e.dataTransfer.setData("text/plain", dragPayload(device.id, marked));
             if (marked.has(device.id) && marked.size > 1) {
               e.dataTransfer.setDragImage(dragGhost(marked.size), 12, 12);
             }
           }}
           onKeyDown={(e) => activate(e, () => onPick(device.id, e))}
           onContextMenu={(e) => {
             // Right-clicking outside the selection acts on that row instead, the way a file
             // manager does; inside it, the whole selection stands.
             if (!marked.has(device.id)) onPick(device.id, e);
             onMenu(e, { kind: "device", device });
           }}
           onClick={(e) => onPick(device.id, e)}>
        <Twisty open={device.bindings.length > 1 || isBridge || children.length > 0
                  ? open : undefined}
                onToggle={(e) => { e.stopPropagation(); onExpand(device.id); }} />
        <span className="tw-ic" style={{ color: live ? "var(--on)" : undefined }}>
          {classIcon(device.bindings[0]?.kind ?? "")}
        </span>
        {/* A device that is there and is not the control path — a screen's CEC link in a room
            whose television has its own two-way driver. Struck out rather than hidden or removed:
            the wire has not gone anywhere, and a row that vanished would leave somebody looking
            for a device they remember adopting. The tooltip is the whole point of it. */}
        <Tip text={stoodDown ?? ""}>
          <span className={cx("tw-label", offline && "dim", stoodDown && "struck")}>
            {device.name}
          </span>
        </Tip>
        {offline && (
          <Tip text="The controller cannot reach this — it did not answer.">
            <span className="tw-off" aria-label="offline">
              <TriangleAlert size={12} strokeWidth={2.2} />
            </span>
          </Tip>
        )}
        {!offline && disconnected && (
          <Tip text="Not connected — this video source has no path to a room display.">
            <span className="tw-off" aria-label="not connected">
              <TriangleAlert size={12} strokeWidth={2.2} />
            </span>
          </Tip>
        )}
        {device.dummy
          ? <span className="tag">simulated</span>
          : project.testing_mode && <span className="tag warn">test</span>}
        {/* Added, but not finished. The row is the only place this is visible — the device
            otherwise looks like any other until something is asked of it and nothing
            happens. The tooltip names the fields so the fix is one click into Properties. */}
        {device.missing.length > 0 && (
          <Tip text={`Setup unfinished — no ${device.missing.join(", ")}`}>
            <span style={{ color: "var(--warn)", display: "flex", marginLeft: 4 }}>
              <TriangleAlert size={13} strokeWidth={2} />
            </span>
          </Tip>
        )}
        <span className="tw-meta">
          {/* A device its parent owns has no room of its own and is not looking for one — a
              screen's CEC line is wherever that screen is. "no room" beside it reads as
              something left unfiled, which is the one thing it is not. */}
          {showRoom && !ownedByItsParent(project, device)
            ? device.bindings.map((b) => b.room).find(Boolean) ?? "no room"
            : summaryOf(device)}
        </span>
      </div>

      {open && device.bindings.length > 1 && device.bindings.map((b) => (
        <div key={b.id} className="tw-row" style={{ paddingLeft: 14 + (depth + 1) * 16 }}>
          <span className="tw-tw" />
          <span className="tw-ic" style={{ opacity: .6 }}>{classIcon(b.kind, 12)}</span>
          <span className="tw-label" style={{ color: "var(--dim)" }}>{b.name}</span>
          <span className="tw-meta">{b.kind}</span>
        </div>
      ))}
      {/* Under a bridge, show what is behind it — with the room each one ended up in, since
          that is the question you ask while looking at a bridge. */}
      {open && children.map((c) => (
        <DeviceNode key={c.id} device={c} project={project} depth={depth + 1}
                    sel={sel} marked={marked} expanded={expanded} onExpand={onExpand}
                    onPick={onPick} onMenu={onMenu} showRoom />
      ))}
    </>
  );
}
