import { useState } from "react";
import { House, PanelLeftClose, Plus, Router, TriangleAlert, Wand2 } from "lucide-react";
import type { Binding, Device, Project, Room } from "../../api";
import {
  DEVICE_DRAG, ROOM_DRAG, dragPayload, draggedDevices, draggedRoom, roomPayload,
} from "../../lib/dragsel";
import { activate, cx } from "../../lib/ui";
import { ownedByItsParent, roomOf } from "../../lib/project";
import { classIcon, inputIcon, RoomIcon, Twisty } from "../../components/icons";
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

/** Where in a row the pointer is: near an edge, or in the body of it.
 *
 *  A room row means two things to a drop. Over its middle it is a container — "put these devices
 *  in the Kitchen" — and near its top or bottom edge it is a position, "the Kitchen goes here".
 *  Splitting the row rather than adding a separate gutter between rows keeps the target big
 *  enough to hit: a 4px gap is not a drop target anybody can land on.
 *
 *  `band` is the fraction of the row's height each edge claims. A device row passes 0.5, which
 *  is to say it has no middle: nothing is dropped *into* a device.
 */
function edgeOf(e: React.DragEvent, band: number): "before" | "after" | null {
  const box = e.currentTarget.getBoundingClientRect();
  const down = (e.clientY - box.top) / (box.height || 1);
  if (down < band) return "before";
  if (down > 1 - band) return "after";
  return null;
}

/** Where the thing being dragged will land. Zero net height, so rows do not shuffle under the
 *  pointer as the line moves between them — the same trick the rule editor's zones use. */
const Line = ({ indent }: { indent: number }) =>
  <div className="drop-line" style={{ marginLeft: indent }} />;

/** What a drop is carrying, read off the drag's types — `getData` is not readable until the
 *  drop itself. See `dragsel`. */
const carrying = (e: React.DragEvent) =>
  e.dataTransfer.types.includes(ROOM_DRAG) ? "room"
  : e.dataTransfer.types.includes(DEVICE_DRAG) ? "device"
  : "driver";

/** The house as it is: bridges, then rooms and what is in them, then anything nobody has
 *  filed yet. Selection, expansion and what a drag carries live above this — see
 *  `SystemDesign` — because a shift-range and the context menu both need them. */
export function SystemTree({
  project, sel, marked, expanded, open, openBridges,
  onSelect, onPick, onExpand, onToggleRoom, onToggleBridges, onMenu,
  onDropDevices, onDropDriver, onMoveDevices, onMoveRoom, onDeleteMarked, onAddRoom, onRepair,
  onHide,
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
  /** Put these devices where the line was: next to `target`, and in its room if that differs. */
  onMoveDevices: (ids: number[], target: number, edge: "before" | "after") => void;
  onMoveRoom: (room: number, target: number, edge: "before" | "after") => void;
  onDeleteMarked: () => void;
  /** A device that is answering and refusing this controller, pressed. The way out of a stale
   *  credential is the driver's own setup flow, and this is what opens it. */
  onRepair: (device: Device) => void;
  /** Collapse this pane. The composer owns the panel; this is only the button. */
  onHide: () => void;
  onAddRoom: () => void;
}) {
  // A room id, or the project itself. Dropping onto the project rather than into a room is
  // how a bridge arrives: it lives in a cupboard and serves the whole house, so there is no
  // true answer to "which room", and every room row being the only target meant the gesture
  // needed a lie to complete.
  const [dropRoom, setDropRoom] = useState<number | "project" | null>(null);
  // Where an insertion line is showing, if one is: the row it is against and which side. Kept
  // apart from `dropRoom` because they are two different answers to the same gesture — a line
  // means "here, in this order" and a highlighted room means "in there" — and showing both at
  // once would leave the drop ambiguous at the moment somebody lets go.
  const [dropAt, setDropAt] =
    useState<{ kind: "room" | "device"; id: number; edge: "before" | "after" } | null>(null);
  const clear = () => { setDropRoom(null); setDropAt(null); };
  const lineAt = (kind: "room" | "device", id: number, edge: "before" | "after") =>
    dropAt?.kind === kind && dropAt.id === id && dropAt.edge === edge;
  const bridges = bridgesOf(project);
  const unplaced = unplacedOf(project);

  // Dropped on the project, or on the Bridges group: added with no room. What that means is
  // `addTo`'s to decide — a bridge is placed nowhere, and anything else is told to pick a room
  // rather than being filed into whichever one was first in the list.
  const intoProject = {
    onDragOver: (e: React.DragEvent) => {
      if (carrying(e) === "room") return; // a room is ordered among rooms, not filed in the house
      e.preventDefault();
      setDropAt(null);
      setDropRoom("project");
    },
    onDragLeave: () => setDropRoom(null),
    onDrop: (e: React.DragEvent) => {
      e.preventDefault();
      clear();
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
      <Tip text="Hide the tree">
        <button className="icon-btn" aria-label="Hide the system tree" onClick={onHide}>
          <PanelLeftClose size={15} strokeWidth={2} />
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
                          onMenu={onMenu} onMoveDevices={onMoveDevices} onRepair={onRepair}
                          dropAt={dropAt} setDropAt={setDropAt} clearDrop={clear} />
            ))}
          </>
        )}

        {project.rooms.map((room) => {
          const devices = devicesIn(project, room);
          const isOpen = open.has(room.id);
          return (
            <div key={room.id}>
              {lineAt("room", room.id, "before") && <Line indent={14} />}
              <div className={cx("tw-row",
                                 sel.kind === "room" && sel.id === room.id && "sel",
                                 dropRoom === room.id && "drop")}
                   style={{ paddingLeft: 14 }}
                   role="treeitem" tabIndex={0}
                   draggable
                   aria-selected={sel.kind === "room" && sel.id === room.id}
                   aria-expanded={isOpen}
                   onKeyDown={(e) => activate(e, () => onSelect({ kind: "room", id: room.id }))}
                   onContextMenu={(e) => {
                     onSelect({ kind: "room", id: room.id });
                     onMenu(e, { kind: "room", room });
                   }}
                   onClick={() => onSelect({ kind: "room", id: room.id })}
                   onDragStart={(e) => {
                     e.dataTransfer.setData("text/plain", roomPayload(room.id));
                     // Read during `dragover`, when the payload above is not. See `dragsel`.
                     e.dataTransfer.setData(ROOM_DRAG, "");
                   }}
                   onDragEnd={clear}
                   onDragOver={(e) => {
                     e.preventDefault();
                     // Only a room is ordered against a room. Devices and drivers go *in* one,
                     // wherever on the row they were let go of — "put this bulb above the
                     // Kitchen" is not a thing anybody means.
                     const edge = carrying(e) === "room" ? edgeOf(e, 0.5) : null;
                     if (edge) { setDropRoom(null); setDropAt({ kind: "room", id: room.id, edge }); }
                     else { setDropAt(null); setDropRoom(carrying(e) === "room" ? null : room.id); }
                   }}
                   onDragLeave={() => setDropRoom(null)}
                   onDrop={(e) => {
                     e.preventDefault();
                     clear();
                     const p = e.dataTransfer.getData("text/plain");
                     const movedRoom = draggedRoom(p);
                     if (movedRoom !== null) {
                       // Measured again here rather than read back off `dropAt`. That state
                       // exists to draw the line; taking the decision from it would make the
                       // drop depend on a re-render having landed between the last `dragover`
                       // and this, which is true in a real drag and not guaranteed.
                       const edge = edgeOf(e, 0.5);
                       if (edge && movedRoom !== room.id) onMoveRoom(movedRoom, room.id, edge);
                       return;
                     }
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
                            onMenu={onMenu} onMoveDevices={onMoveDevices} onRepair={onRepair}
                            dropAt={dropAt} setDropAt={setDropAt} clearDrop={clear} />
              ))}
              {/* After the room's devices, not after its header row: a room dropped "below the
                  Kitchen" goes below the Kitchen and everything in it. */}
              {lineAt("room", room.id, "after") && <Line indent={14} />}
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
                          onMenu={onMenu} onMoveDevices={onMoveDevices} onRepair={onRepair}
                          dropAt={dropAt} setDropAt={setDropAt} clearDrop={clear} />
            ))}
          </>
        )}
      </div>
    </div>
  </div>
  );
}

type DropAt = { kind: "room" | "device"; id: number; edge: "before" | "after" } | null;

function DeviceNode({ device, project, depth, sel, marked, expanded, onExpand, onPick,
                      onMenu, onMoveDevices, onRepair, dropAt, setDropAt, clearDrop,
                      showRoom }: {
  device: Device; project: Project; depth: number;
  sel: Sel; marked: Set<number>;
  expanded: Set<number>; onExpand: (id: number) => void;
  onPick: (id: number, e: React.MouseEvent | React.KeyboardEvent) => void;
  onMenu: (e: React.MouseEvent, t: { kind: "device"; device: Device }) => void;
  onMoveDevices: (ids: number[], target: number, edge: "before" | "after") => void;
  /** A device answering and refusing this controller, pressed — see the mark below. */
  onRepair: (device: Device) => void;
  dropAt: DropAt; setDropAt: (at: DropAt) => void; clearDrop: () => void;
  showRoom?: boolean;
}) {
  const open = expanded.has(device.id);
  // Reachability is not state. A television unplugged at the wall reports nothing at all,
  // which reads identically to one that is simply switched off — so it is drawn differently
  // rather than left to look like an ordinary quiet device.
  // Why a binding is not the control path, when core says it is not. Only a `cec_link` ever has
  // one — see `Runtime::cec_status` — so this is per binding, not per device.
  //
  // It used to be per device, taken off whichever binding had a status. On a screen that is one
  // device with three proxies — the navigator, its media output and its CEC line — that struck
  // out the whole screen because the *wire* was standing down. The screen is fine; the picture
  // and the sound are still coming out of it. Only the line up to the television is not the way
  // the set is being driven.
  const stoodDownOn = (b: Binding) => (b.cec && b.cec.in_use === false ? b.cec.why : null);
  // A device with one binding has no sub-row to carry it, so the device row is where it goes.
  const stoodDown = device.bindings.length === 1 ? stoodDownOn(device.bindings[0]) : null;
  const offline = device.reachable === false;
  // Answering, and refusing us. Not the same as unreachable and drawn separately, because the
  // fix is different: an unreachable device needs a cable or a power lead, and this one needs
  // pairing again. It reads as perfectly healthy everywhere else — the request got through.
  const refused = typeof device.refused === "number" ? device.refused : null;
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

  const indent = 14 + depth * 16;
  // Only a row that is in a room takes an insertion line. Dropping *into* the Bridges group or
  // "Not in a room" would have to unfile the device, and there is no way to say that — core's
  // `/device/room` resolves a name and has no "none". So those rows are not targets at all,
  // rather than targets that accept the drop and then quietly leave the row where it was. The
  // other direction works: an unplaced device dropped between two Kitchen lights is filed there.
  const orderable = !!roomOf(project, device);
  const line = (edge: "before" | "after") =>
    orderable && dropAt?.kind === "device" && dropAt.id === device.id && dropAt.edge === edge;

  return (
    <>
      {line("before") && <Line indent={indent} />}
      <div className={cx("tw-row",
                         sel.kind === "device" && sel.id === device.id && "sel",
                         marked.has(device.id) && "marked")}
           style={{ paddingLeft: indent }}
           draggable
           role="treeitem" tabIndex={0}
           aria-selected={sel.kind === "device" && sel.id === device.id}
           onDragStart={(e) => {
             // Dragging inside the selection takes all of it; dragging outside acts on that
             // row alone — the same rule the context menu below follows.
             e.dataTransfer.setData("text/plain", dragPayload(device.id, marked));
             // Read during `dragover`, when the payload above is not. See `dragsel`.
             e.dataTransfer.setData(DEVICE_DRAG, "");
             if (marked.has(device.id) && marked.size > 1) {
               e.dataTransfer.setDragImage(dragGhost(marked.size), 12, 12);
             }
           }}
           onDragEnd={clearDrop}
           onDragOver={(e) => {
             // No middle: nothing is dropped *into* a device, so the row is halves. A driver
             // dragged out of the catalog is not offered a position — it has no place in the
             // order until it exists — and a room is ordered against rooms, not against this.
             if (carrying(e) !== "device" || !orderable) return;
             e.preventDefault();
             const edge = edgeOf(e, 0.5);
             if (edge) setDropAt({ kind: "device", id: device.id, edge });
           }}
           onDrop={(e) => {
             e.preventDefault();
             clearDrop();
             if (!orderable) return;
             const dragged = draggedDevices(e.dataTransfer.getData("text/plain"));
             const edge = edgeOf(e, 0.5);
             // Dropping a row on itself is a click that wandered, not a move.
             if (!dragged || !edge || dragged.includes(device.id)) return;
             onMoveDevices(dragged, device.id, edge);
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
          {/* A Basic Input is drawn as what is on the end of its cable, not as a plug. Four of
              them in a room are a console, a Blu-ray player, a Mac and a camera — and as one
              icon four times they are four rows nobody can tell apart. */}
          {device.bindings[0]?.kind === "input"
            ? inputIcon(device.bindings[0]?.values?.kind as string | undefined)
            : classIcon(device.bindings[0]?.kind ?? "")}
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
        {/* Pressable, because the mark is only half of it: a stale credential cannot be typed
            back in — the device issued it — so the only way out is the driver's own setup flow,
            and this is the one place somebody is already looking when they want it. */}
        {!offline && refused !== null && (
          <Tip text={`Answering, but refusing this controller (HTTP ${refused}). Press to pair it again.`}>
            <button className="tw-off" aria-label="Refusing this controller — pair it again"
                    onClick={(e) => { e.stopPropagation(); onRepair(device); }}>
              <TriangleAlert size={12} strokeWidth={2.2} />
            </button>
          </Tip>
        )}
        {!offline && refused === null && disconnected && (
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

      {open && device.bindings.length > 1 && device.bindings.map((b) => {
        const down = stoodDownOn(b);
        return (
          <div key={b.id} className="tw-row" style={{ paddingLeft: indent + 16 }}>
            <span className="tw-tw" />
            <span className="tw-ic" style={{ opacity: .6 }}>{classIcon(b.kind, 12)}</span>
            {/* Struck out rather than hidden: the wire has not gone anywhere, and one press is
                still how you test it. The tooltip is the whole point of it. */}
            <Tip text={down ?? ""}>
              <span className={cx("tw-label", down && "struck")} style={{ color: "var(--dim)" }}>
                {b.name}
              </span>
            </Tip>
            <span className="tw-meta">{b.kind}</span>
          </div>
        );
      })}
      {/* Under a bridge, show what is behind it — with the room each one ended up in, since
          that is the question you ask while looking at a bridge. */}
      {open && children.map((c) => (
        <DeviceNode key={c.id} device={c} project={project} depth={depth + 1}
                    sel={sel} marked={marked} expanded={expanded} onExpand={onExpand}
                    onPick={onPick} onMenu={onMenu} onMoveDevices={onMoveDevices}
                    onRepair={onRepair}
                    dropAt={dropAt} setDropAt={setDropAt} clearDrop={clearDrop} showRoom />
      ))}
      {/* Below everything this row owns, so "after the bridge" is after its children too. */}
      {line("after") && <Line indent={indent} />}
    </>
  );
}
