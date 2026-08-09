import { useMemo, useRef, useState, useCallback, useEffect } from "react";
import {
  CircleDot, Cpu, Gauge, House, Lamp, Lightbulb, Link2, MonitorSpeaker, PanelsTopLeft, Pencil,
  Plus, RadioTower, Router, Speaker, Thermometer, Trash2, TriangleAlert, Tv, Volume2, Wand2,
} from "lucide-react";
import { toast } from "sonner";
import { marked as markdown } from "marked";
import DOMPurify from "dompurify";
import { ROOM_ICONS, RoomIcon, roomIcon } from "./roomicons";
import { Tip, useDialog } from "./dialog";
import { DiscoveryPanel } from "./discovery";
import {
  api, type CatalogDriver, type ControlConn, type Device, type Driver, type Project,
  type Room, type SignalConn,
} from "./api";
import { dragPayload, draggedDevices } from "./dragsel";
import { ContextMenu, useContextMenu, type MenuItem } from "./menu";
import { Controls } from "./controls";
import { SetupWizard } from "./setup";
import { AdapterTab } from "./adapters";
import { ConnectionsGraph } from "./connections";
import { DRIVABLE, canSource } from "./buttonlink";

/** An icon for a device class. Recognising a thermostat at a glance is most of what a tree
 *  is for; text alone makes every row look the same. */
export function classIcon(kind: string, size = 14) {
  const p = { size, strokeWidth: 1.8 };
  switch (kind) {
    case "light": return <Lightbulb {...p} />;
    case "switch": return <Lamp {...p} />;
    case "bridge": return <Router {...p} />;
    case "thermostat": return <Thermometer {...p} />;
    case "sensor": return <Gauge {...p} />;
    case "keypad": return <CircleDot {...p} />;
    case "media_player": return <MonitorSpeaker {...p} />;
    case "tv": return <Tv {...p} />;
    case "receiver": return <Volume2 {...p} />;
    case "relay": case "contact": return <Link2 {...p} />;
    case "ir_out": return <RadioTower {...p} />;
    case "serial_port": return <Cpu {...p} />;
    default: return <Speaker {...p} />;
  }
}

/** Enter and Space should do what a click does. Without this the tree is mouse-only, which
 *  in a tool an installer uses all day is not a small thing. */
function activate(e: React.KeyboardEvent, run: () => void) {
  if (e.key === "Enter" || e.key === " ") {
    e.preventDefault();
    run();
  }
}

type Sel =
  | { kind: "project" }
  | { kind: "room"; id: number }
  | { kind: "device"; id: number }
  | { kind: "binding"; id: number };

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

/** System Design: the tree of what exists, the properties of whatever is selected, and the
 *  catalogue of what can be added — Composer's three panes. */
export function SystemDesign({ project, refresh }: {
  project: Project; refresh: () => void;
}) {
  const dialog = useDialog();
  const [sel, setSel] = useState<Sel>({ kind: "project" });

  // Whatever is selected can be deleted out from under this — from the context menu, from a
  // bulk remove, or by another tab. Reading it back with a `!` was a lie that blanked the
  // whole page on every delete. Resolve it, and fall back when it is gone.
  const selectedDevice =
    sel.kind === "device" ? project.devices.find((d) => d.id === sel.id) ?? null : null;
  // Deliberately not calling setSel here. Everything below reads the resolved values, so a
  // stale id harms nothing, and writing state during render is its own class of bug.
  const [open, setOpen] = useState<Set<number>>(new Set(project.rooms.map((r) => r.id)));
  const [dropRoom, setDropRoom] = useState<number | null>(null);
  const [openBridges, setOpenBridges] = useState(true);
  const [wizard, setWizard] =
    useState<{
      driver: Driver; room: string; browse?: number; applyTo?: number; roomFixed?: boolean;
    } | null>(null);
  const [pickedDriver, setPicked] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  // Multi-selection, for removing a run of devices in one go. Kept apart from `sel` — that
  // one drives the properties pane, which can only ever show one thing.
  const [marked, setMarked] = useState<Set<number>>(new Set());
  const [anchor, setAnchor] = useState<number | null>(null);
  // Expansion lives up here rather than inside each row so the order of the rows on screen
  // can be computed. A shift-range that guessed at it would select devices that are not
  // between the two you clicked — and then delete them.
  const [expanded, setExpanded] = useState<Set<number>>(new Set());
  const [newRoom, setNewRoom] = useState(false);
  const menu = useContextMenu<
    | { kind: "room"; room: Room }
    | { kind: "device"; device: Device }
    | { kind: "driver"; driver: Driver }
  >();

  const roomOf = (d: Device) =>
    project.rooms.find((r) => d.bindings.some((b) => r.bindings.includes(b.id)));

  // A bridge is infrastructure, not furniture. It lives in a cupboard and serves the whole
  // house, so filing it under one room says something untrue about where its lights are.
  const isBridge = (d: Device) => d.bindings.some((b) => b.kind === "bridge");
  const bridges = project.devices.filter(isBridge);
  // A grouped light is drawn under its group, not beside it — the group is where somebody
  // reaches for it now. It keeps its room, so this hides it from the room's top level only.
  const inRooms = (d: Device) => !isBridge(d) && !!roomOf(d) && d.group === null;
  const unplaced = project.devices.filter(
    (d) => !isBridge(d) && !roomOf(d) && d.group === null,
  );

  function toggle(id: number) {
    const next = new Set(open);
    next.has(id) ? next.delete(id) : next.add(id);
    setOpen(next);
  }

  function expandDevice(id: number) {
    const next = new Set(expanded);
    next.has(id) ? next.delete(id) : next.add(id);
    setExpanded(next);
  }

  async function addTo(driverId: string, room: Room | null) {
    setErr(null);
    let driver = project.drivers.find((d) => d.driver_id === driverId);

    // Dragged from the registry rather than from what is installed. Dropping it is the
    // decision, so the download happens here rather than behind a button that has to be
    // found and pressed first.
    if (!driver) {
      if (!room) { setErr("Pick a room first."); return; }
      const t = toast.loading(`Fetching ${driverId}…`);
      try {
        const r = await api.installFromRegistry(driverId, "beta");
        if (r.error) { toast.error(r.error, { id: t }); return; }
        toast.success(`Installed ${(r.installed ?? [driverId]).join(", ")}`, { id: t });
        // The wizard needs the driver as the controller now describes it, not as the
        // catalog did.
        const fresh = await api.project();
        driver = fresh.drivers.find((d) => d.driver_id === driverId);
        refresh();
      } catch (e) {
        toast.error(String(e), { id: t });
        return;
      }
      if (!driver) return;
    }
    if (driver.parent) {
      const bridge = project.drivers.find((d) => d.driver_id === driver.parent);
      setErr(`${driver.name} lives behind a ${bridge?.name ?? driver.parent}. Add that; its ` +
             `devices come with it.`);
      return;
    }
    if (!room) { setErr("Pick a room first."); return; }
    // Dropped onto a room, or added to the selected one. Either way the room is settled and
    // the wizard should not ask for it again on the last screen.
    setWizard({ driver, room: room.title, roomFixed: true });
  }

  /** Every device the drag named, not just the one under the cursor. Sequential because each
   *  call is a write to the same project, and reporting every failure rather than stopping at
   *  the first keeps a run of twelve from hiding eleven problems behind one. */
  async function moveDevices(deviceIds: number[], roomTitle: string) {
    setErr(null);
    const failed: string[] = [];
    for (const id of deviceIds) {
      const r = await api.setDeviceRoom(id, roomTitle);
      if (r.error) {
        const name = project.devices.find((d) => d.id === id)?.name ?? String(id);
        failed.push(`${name}: ${r.error}`);
      }
    }
    if (failed.length) setErr(failed.join(" · "));
    refresh();
  }

  /** Make a group out of the selection. The name is asked for up front because "Group" with a
   *  number after it is not something anyone would say out loud, and the whole point of a
   *  group is being able to ask for it by name. */
  async function groupMarked() {
    const ids = [...marked];
    if (ids.length < 2) return;
    const name = await dialog.ask({
      title: `Group ${ids.length} devices`,
      description: "They stay individually controllable — this adds one more thing that "
        + "controls them together.",
      placeholder: "Island Cans",
      confirmLabel: "Group",
    });
    if (!name) return;

    const r = await api.addGroup(name, ids);
    if (r.error) { setErr(r.error); return; }
    if (r.problems?.length) setErr(r.problems.join(" · "));
    else toast.success(`Grouped ${ids.length} devices as ${name}`);
    setMarked(new Set());
    if (r.group !== undefined) setSel({ kind: "device", id: r.group });
    refresh();
  }

  async function ungroup(device: Device) {
    const r = await api.setDeviceGroup(device.id, null);
    if (r.error) setErr(r.error); else refresh();
  }

  /** "Move to…", for one device or a whole selection. Typing a room that does not exist is
   *  treated as wanting it — the alternative is cancelling, going to make the room, finding
   *  the devices again, and coming back, which is four steps to answer a question the name
   *  already answered. It still asks first: a typo should not quietly add a room to the house. */
  async function moveToPrompt(deviceIds: number[], what: string) {
    const titles = project.rooms.map((r) => r.title);
    const to = await dialog.ask({
      title: `Move ${what}`,
      placeholder: "Room name",
      confirmLabel: "Move",
      options: titles,
    });
    if (!to) return;

    const existing = titles.find((t) => t.toLowerCase() === to.toLowerCase());
    if (!existing) {
      if (!await dialog.confirm({
        title: `Create room “${to}”?`,
        description: `There is no room by that name. It will be made, and ${what} moved there.`,
        confirmLabel: "Create and move",
      })) return;
      const made = await api.addRoom(to);
      if (made.error) { setErr(made.error); return; }
    }
    // The room's own spelling wins, so a house does not end up with "Den" and "den".
    await moveDevices(deviceIds, existing ?? to);
  }

  /** Device rows in the order they appear, which is what a shift-range has to run over. */
  function visibleDevices(): number[] {
    const out: number[] = [];
    const walk = (d: Device) => {
      out.push(d.id);
      if (expanded.has(d.id)) {
        // Same nesting the rows use, or a shift-range would select devices that are not
        // between the two that were clicked — and then move or delete them.
        const nested = d.is_group ? d.members : d.children;
        project.devices.filter((c) => nested.includes(c.id)).forEach(walk);
      }
    };
    if (openBridges) bridges.forEach(walk);
    for (const room of project.rooms) {
      if (!open.has(room.id)) continue;
      project.devices.filter((d) => inRooms(d) && roomOf(d)?.id === room.id).forEach(walk);
    }
    unplaced.forEach(walk);
    return out;
  }

  /** Plain click selects one. Shift extends from the last one clicked; ctrl/cmd adds or
   *  removes a single row without disturbing the rest. */
  function pickDevice(id: number, e: React.MouseEvent | React.KeyboardEvent) {
    setSel({ kind: "device", id });
    if (e.shiftKey && anchor !== null && anchor !== id) {
      const order = visibleDevices();
      const a = order.indexOf(anchor);
      const b = order.indexOf(id);
      if (a >= 0 && b >= 0) {
        const [lo, hi] = a < b ? [a, b] : [b, a];
        setMarked(new Set(order.slice(lo, hi + 1)));
        return;
      }
    }
    if (e.metaKey || e.ctrlKey) {
      const next = new Set(marked);
      next.has(id) ? next.delete(id) : next.add(id);
      setMarked(next);
      setAnchor(id);
      return;
    }
    setMarked(new Set());
    setAnchor(id);
  }

  async function removeMarked() {
    const ids = [...marked];
    if (ids.length === 0) return;
    const named = ids
      .map((id) => project.devices.find((d) => d.id === id)?.name ?? String(id));
    if (!await dialog.confirm({
      title: `Remove ${ids.length} devices?`,
      description: named.join(", "),
      confirmLabel: "Remove", danger: true,
    })) return;

    // Children first: core refuses to remove a bridge while anything is still behind it, so
    // removing a bridge and its bulbs together only works in that order.
    const depth = (id: number) =>
      project.devices.find((d) => d.id === id)?.children.length ?? 0;
    const failed: string[] = [];
    for (const id of ids.sort((a, b) => depth(a) - depth(b))) {
      const r = await api.removeDevice(id);
      if (r.error) failed.push(`${project.devices.find((d) => d.id === id)?.name}: ${r.error}`);
    }
    setMarked(new Set());
    setAnchor(null);
    setSel({ kind: "project" });
    if (failed.length) failed.forEach((f) => toast.error(f));
    else toast.success(`Removed ${ids.length} device${ids.length === 1 ? "" : "s"}`);
    refresh();
  }

  function menuItems(): MenuItem[] {
    const target = menu.open?.target;
    if (!target) return [];

    if (target.kind === "room") {
      const room = target.room;
      return [
        { label: "Rename…", icon: <Pencil size={14} />, onSelect: async () => {
            const title = await dialog.ask({
              title: "Rename room", initial: room.title, confirmLabel: "Rename",
            });
            if (title && title !== room.title) {
              await api.updateRoom(room.id, { title }); refresh();
            }
          } },
        { label: "Add a device…", icon: <Plus size={14} />, onSelect: () => {
            setSel({ kind: "room", id: room.id });
            if (pickedDriver) addTo(pickedDriver, room);
            else setErr("Pick a driver in Items, then right-click the room again.");
          } },
        { divider: true, label: "" },
        { label: "Remove room", icon: <Trash2 size={14} />, danger: true, onSelect: async () => {
            if (!await dialog.confirm({
              title: `Remove ${room.title}?`,
              description: "Its devices stay, but end up in no room.",
              confirmLabel: "Remove", danger: true,
            })) return;
            const r = await api.removeRoom(room.id);
            if (r.error) toast.error(`${room.title}: ${r.error}`);
            else toast.success(`Removed ${room.title}`);
            refresh();
          } },
      ];
    }

    // A right-click inside a multi-selection is about the selection, not the row under the
    // cursor. Offering "Rename…" for eight devices would be a lie.
    if (target.kind === "device" && marked.size > 1 && marked.has(target.device.id)) {
      return [
        { label: `Group these ${marked.size} together…`, icon: <Link2 size={14} />,
          onSelect: groupMarked },
        { label: `Move ${marked.size} devices to…`, icon: <PanelsTopLeft size={14} />,
          onSelect: () => moveToPrompt([...marked], `${marked.size} devices`) },
        { divider: true, label: "" },
        { label: `Remove ${marked.size} devices`, icon: <Trash2 size={14} />, danger: true,
          onSelect: removeMarked },
      ];
    }

    if (target.kind === "device") {
      const device = target.device;
      const driver = project.drivers.find((d) => d.driver_id === device.driver_id);
      const isBridge = device.bindings.some((b) => b.kind === "bridge");
      return [
        { label: "Rename…", icon: <Pencil size={14} />, onSelect: async () => {
            const name = await dialog.ask({
              title: "Rename device", initial: device.name, confirmLabel: "Rename",
            });
            if (name && name !== device.name) {
              await api.renameDevice(device.id, name); refresh();
            }
          } },
        { label: "Properties", icon: <PanelsTopLeft size={14} />,
          onSelect: () => setSel({ kind: "device", id: device.id }) },
        ...(isBridge && driver
          ? [{ label: "Add devices from this bridge…", icon: <Plus size={14} />,
               // No room preselected: a bridge's devices are scattered across the house, so
               // the first room in the list is a guess dressed up as an answer. They come in
               // unplaced and get filed from the tree.
               onSelect: () => setWizard({ driver, room: "", browse: device.id }) }]
          : []),
        // Moving a device between rooms without dragging, for anyone who would rather not.
        // Offered even with no rooms yet, since the prompt can make the first one.
        { label: "Move to…", icon: <PanelsTopLeft size={14} />,
          onSelect: () => moveToPrompt([device.id], device.name) },
        ...(device.group !== null
          ? [{ label: "Remove from group", icon: <Link2 size={14} />,
               onSelect: () => ungroup(device) }]
          : []),
        { divider: true, label: "" },
        { label: "Remove device", icon: <Trash2 size={14} />, danger: true,
          disabled: device.children.length > 0,
          onSelect: async () => {
            const r = await api.removeDevice(device.id);
            if (r.error) toast.error(`${device.name}: ${r.error}`);
            else toast.success(`Removed ${device.name}`);
            refresh();
          } },
      ];
    }

    const driver = target.driver;
    return [
      { label: `Add ${driver.name}…`, icon: <Plus size={14} />, disabled: !!driver.parent,
        onSelect: () => addTo(driver.driver_id, selectedRoom) },
      { label: "Show in Drivers", icon: <Cpu size={14} />,
        onSelect: () => setPicked(driver.driver_id) },
    ];
  }

  const selectedRoom =
    sel.kind === "room" ? project.rooms.find((r) => r.id === sel.id) ?? null
    : selectedDevice
      ? roomOf(selectedDevice) ?? null
      : null;

  return (
    <div className="composer">
      {/* ---- the system tree ------------------------------------------------------- */}
      <div className="panel">
        <div className="panel-head">
          <span className="panel-title">System</span>
          <span style={{ marginLeft: "auto" }} />
          <Tip text="Add room">
            <button className="icon-btn" aria-label="Add room" onClick={() => setNewRoom(true)}>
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
                 removeMarked();
               }}>
            <div className={"tw-row" + (sel.kind === "project" ? " sel" : "")}
                 role="treeitem" tabIndex={0} aria-selected={sel.kind === "project"}
                 onKeyDown={(e) => activate(e, () => setSel({ kind: "project" }))}
                 onClick={() => setSel({ kind: "project" })}>
              <span className="tw-tw">▾</span>
              <span className="tw-ic"><House size={14} strokeWidth={1.8} /></span>
              <span className="tw-label">Project</span>
              <span className="tw-meta">{project.devices.length}</span>
            </div>

            {bridges.length > 0 && (
              <>
                <div className="tw-row" style={{ paddingLeft: 14 }}
                     role="treeitem" tabIndex={0} aria-expanded={openBridges}
                     onKeyDown={(e) => activate(e, () => setOpenBridges(!openBridges))}
                     onClick={() => setOpenBridges(!openBridges)}>
                  <span className="tw-tw">{openBridges ? "▾" : "▸"}</span>
                  <span className="tw-ic"><Router size={14} strokeWidth={1.8} /></span>
                  <span className="tw-label">Bridges</span>
                  <span className="tw-meta">{bridges.length}</span>
                </div>
                {openBridges && bridges.map((d) => (
                  <DeviceNode key={d.id} device={d} project={project} depth={1}
                              sel={sel} marked={marked} expanded={expanded}
                              onExpand={expandDevice} onPick={pickDevice}
                              onMenu={menu.show} />
                ))}
              </>
            )}

            {project.rooms.map((room) => {
              const devices = project.devices.filter(
                (d) => inRooms(d) && roomOf(d)?.id === room.id,
              );
              const isOpen = open.has(room.id);
              return (
                <div key={room.id}>
                  <div className={"tw-row"
                        + (sel.kind === "room" && sel.id === room.id ? " sel" : "")
                        + (dropRoom === room.id ? " drop" : "")}
                       style={{ paddingLeft: 14 }}
                       role="treeitem" tabIndex={0}
                       aria-selected={sel.kind === "room" && sel.id === room.id}
                       aria-expanded={isOpen}
                       onKeyDown={(e) => activate(e, () => setSel({ kind: "room", id: room.id }))}
                       onContextMenu={(e) => {
                         setSel({ kind: "room", id: room.id });
                         menu.show(e, { kind: "room", room });
                       }}
                       onClick={() => setSel({ kind: "room", id: room.id })}
                       onDragOver={(e) => { e.preventDefault(); setDropRoom(room.id); }}
                       onDragLeave={() => setDropRoom(null)}
                       onDrop={(e) => {
                         e.preventDefault(); setDropRoom(null);
                         const p = e.dataTransfer.getData("text/plain");
                         const dragged = draggedDevices(p);
                         if (dragged) moveDevices(dragged, room.title);
                         else addTo(p, room);
                       }}>
                    <span className="tw-tw" onClick={(e) => { e.stopPropagation(); toggle(room.id); }}>
                      {devices.length ? (isOpen ? "▾" : "▸") : ""}
                    </span>
                    <span className="tw-ic">
                      <RoomIcon title={room.title} icon={room.icon} />
                    </span>
                    <span className="tw-label">{room.title}</span>
                    <span className="tw-meta">{devices.length}</span>
                  </div>

                  {isOpen && devices.map((d) => (
                    <DeviceNode key={d.id} device={d} project={project} depth={1}
                                sel={sel} marked={marked} expanded={expanded}
                                onExpand={expandDevice} onPick={pickDevice}
                                onMenu={menu.show} />
                  ))}
                </div>
              );
            })}

            {unplaced.length > 0 && (
              <>
                <div className="tw-row" style={{ paddingLeft: 14, color: "var(--dim)" }}>
                  <span className="tw-tw">▾</span>
                  <span className="tw-ic"><Wand2 size={14} strokeWidth={1.8} /></span>
                  <span className="tw-label">Not in a room</span>
                  <span className="tw-meta">{unplaced.length}</span>
                </div>
                {unplaced.map((d) => (
                  <DeviceNode key={d.id} device={d} project={project} depth={1}
                              sel={sel} marked={marked} expanded={expanded}
                              onExpand={expandDevice} onPick={pickDevice}
                              onMenu={menu.show} />
                ))}
              </>
            )}
          </div>
        </div>
      </div>

      {/* ---- properties ------------------------------------------------------------ */}
      <div className="panel">
        {err && <p className="err" style={{ padding: "10px 14px 0" }}>{err}</p>}
        {sel.kind === "room" && selectedRoom
          ? <RoomProperties room={selectedRoom} project={project} refresh={refresh}
                            onAddDriver={addTo} />
          : selectedDevice
            ? <DeviceProperties device={selectedDevice}
                                project={project} refresh={refresh}
                                room={selectedRoom}
                                onBrowse={(d, driver) =>
                                  setWizard({ driver, room: "", browse: d })}
                                onPair={(d, driver) =>
                                  setWizard({ driver, room: "", applyTo: d })}
                                onAddDriver={addTo}
                                onGone={() => setSel({ kind: "project" })} />
            : <ProjectProperties project={project} refresh={refresh} />}
      </div>

      {/* ---- items ----------------------------------------------------------------- */}
      <div className="panel items">
        <div className="panel-head"><span className="panel-title">Items</span></div>
        <ItemsBrowser project={project} picked={pickedDriver} setPicked={setPicked} refresh={refresh}
                      onMenu={menu.show}
                      onAdd={(driverId) => {
                        const driver = project.drivers.find((d) => d.driver_id === driverId);
                        // No room preselected: something just found on the network has not said
                        // where it lives, and the first room in the list is a guess dressed up
                        // as an answer.
                        if (driver) setWizard({ driver, room: "" });
                        else setErr(`${driverId} is not installed on this controller.`);
                      }} />
        <div className="toolbar">
          <Tip text={!selectedRoom ? "Select a room first" : "Add to the selected room"}>
            {/* A disabled button swallows pointer events and with them the tooltip, so the
                span is what the pointer actually reaches. */}
            <span style={{ width: "100%" }}>
              <button className="act primary" style={{ width: "100%" }}
                      disabled={!pickedDriver || !selectedRoom}
                      onClick={() => addTo(pickedDriver!, selectedRoom)}>
                {selectedRoom ? `Add to ${selectedRoom.title}` : "Select a room"}
              </button>
            </span>
          </Tip>
        </div>
      </div>

      {menu.open && (
        <ContextMenu x={menu.open.x} y={menu.open.y} items={menuItems()}
                     onClose={menu.close} />
      )}

      {newRoom && (
        <NewRoom onClose={() => setNewRoom(false)}
                 onAdd={async (title, icon) => {
                   const r = await api.addRoom(title, icon || undefined);
                   if (r.error) toast.error(r.error);
                   else { setNewRoom(false); refresh(); }
                 }} />
      )}

      {/* Setting a device up is a dialog over the project, not a replacement for it —
          losing sight of the tree while adding to it is disorienting. */}
      {wizard && (
        <div className="scrim" onMouseDown={() => setWizard(null)}>
          <div className="modal" onMouseDown={(e) => e.stopPropagation()} role="dialog"
               aria-modal="true" aria-label={`Set up ${wizard.driver.name}`}>
            <div className="modal-head">
              <h2>{wizard.driver.name}</h2>
              <span className="sub">
                {wizard.browse !== undefined ? "add devices" : `into ${wizard.room}`}
              </span>
              <button aria-label="Close" onClick={() => setWizard(null)}>✕</button>
            </div>
            <div className="modal-body">
              <SetupWizard driver={wizard.driver} room={wizard.room} project={project}
                           roomFixed={wizard.roomFixed} browseDevice={wizard.browse}
                           applyTo={wizard.applyTo}
                           onDone={() => { setWizard(null); refresh(); }}
                           onCancel={() => setWizard(null)} />
            </div>
          </div>
        </div>
      )}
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
  const live = device.bindings.some((b) => b.state !== "off" && b.state !== "—");
  const isBridge = device.children.length > 0;
  // A group's members hang off it exactly the way a bridge's children do. Same twisty, same
  // nesting — the tree already knew how to draw "these belong to that", and a group is that.
  const nested = device.is_group ? device.members : device.children;
  const children = project.devices.filter((d) => nested.includes(d.id));

  return (
    <>
      <div className={"tw-row"
             + (sel.kind === "device" && sel.id === device.id ? " sel" : "")
             + (marked.has(device.id) ? " marked" : "")}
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
        <span className="tw-tw" onClick={(e) => { e.stopPropagation(); onExpand(device.id); }}>
          {device.bindings.length > 1 || isBridge || children.length > 0 ? (open ? "▾" : "▸") : ""}
        </span>
        <span className="tw-ic" style={{ color: live ? "var(--on)" : undefined }}>
          {classIcon(device.bindings[0]?.kind ?? "")}
        </span>
        <span className="tw-label">{device.name}</span>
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
          {showRoom
            ? device.bindings.map((b) => b.room).find(Boolean) ?? "no room"
            : device.bindings.map((b) => b.state).filter((s) => s !== "—")[0] ?? ""}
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

/** One driver in the catalogue: a top-level one, or a child that comes with its parent.
 *
 *  A child is not draggable and cannot be picked, because it is not something anybody adds —
 *  adding the bridge is what brings it. It is listed so that searching for "bulb" finds the
 *  bridge that has them. */
function DriverRow({ d, picked, setPicked, project, onMenu, child, twisty, kids }: {
  d: CatalogDriver;
  picked: string | null;
  setPicked: (id: string | null) => void;
  project: Project;
  onMenu: (e: React.MouseEvent, t: { kind: "driver"; driver: Driver }) => void;
  child?: boolean;
  twisty?: { open: boolean; toggle: () => void };
  kids?: number;
}) {
  const remote = d.where === "remote";
  return (
    <Tip side="left"
         text={child ? `Comes with ${d.parent}`
               : remote ? "Drag onto a room — it will be fetched and added"
               : "Drag onto a room, or select and Add"}>
      <div className={"item" + (picked === d.driver_id ? " sel" : "") + (child ? " child" : "")}
           // Registry drivers drag too. Dropping one onto a room fetches it and then adds it —
           // the drop is the decision, so there is nothing to press first.
           draggable={!child}
           onDragStart={(e) => e.dataTransfer.setData("text/plain", d.driver_id)}
           role="option" tabIndex={child ? -1 : 0}
           aria-selected={picked === d.driver_id}
           aria-disabled={!!child}
           onKeyDown={(e) => !child && activate(e, () => setPicked(d.driver_id))}
           onContextMenu={(e) => {
             const installed = project.drivers.find((x) => x.driver_id === d.driver_id);
             if (installed) onMenu(e, { kind: "driver", driver: installed });
           }}
           onClick={() => !child && setPicked(d.driver_id)}>
        {twisty
          ? <button className="item-tw" aria-label={twisty.open ? "Collapse" : "Expand"}
                    aria-expanded={twisty.open}
                    onClick={(e) => { e.stopPropagation(); twisty.toggle(); }}>
              {twisty.open ? "▾" : "▸"}
            </button>
          : <span className="item-tw" />}
        <div className="item-name">
          {d.name}
          {/* One dot, not a word. Whether this is already here is worth knowing at a glance
              and not worth a label on every row. */}
          {!child && <i className={"dot " + (remote ? "far" : "near")}
                        aria-label={remote ? "in the registry" : "installed"} />}
        </div>
        <div className="item-meta">
          {d.proxies.join(", ")}
          {kids ? ` · ${kids} behind it` : ""}
          {d.devices > 0 && ` · ${d.devices} in use`}
        </div>
      </div>
    </Tip>
  );
}

/** The chips over the driver list. Any number can be on at once — see `matches`. */
type Filter = "used" | "real" | "dummy" | "registry";

const FILTERS: { id: Filter; label: string }[] = [
  { id: "used", label: "In project" },
  { id: "real", label: "Real" },
  { id: "dummy", label: "Dummy" },
  { id: "registry", label: "Registry" },
];

/** True when a driver satisfies *any* chip that is on — union, not intersection.
 *
 *  Intersection reads better on paper and is wrong in the hand: Real and Dummy together would
 *  be empty, and somebody who ticks both plainly means "show me both". */
function matches(d: CatalogDriver, on: Set<Filter>): boolean {
  return (on.has("used") && d.devices > 0)
    || (on.has("dummy") && d.origin === "dummy")
    || (on.has("real") && d.origin !== "dummy")
    || (on.has("registry") && d.where === "remote");
}

function ItemsBrowser({ project, picked, setPicked, onMenu, refresh, onAdd }: {
  project: Project; picked: string | null; setPicked: (id: string | null) => void;
  onMenu: (e: React.MouseEvent, t: { kind: "driver"; driver: Driver }) => void;
  refresh: () => void;
  /** Start a driver's setup flow for something Discovery found. Owned by `SystemDesign`,
   *  which is where the wizard lives. */
  onAdd: (driverId: string) => void;
}) {
  const [tab, setTab] = useState<"items" | "discovery">("items");

  // Every address the project already reaches something at. A bridge that is already a device
  // should not be offered again — adding it twice makes a second device pointed at the same
  // hardware, which then fights the first one for it.
  const known = new Set(
    project.devices.flatMap((d) => {
      const props = { ...d.inherited, ...d.properties } as Record<string, unknown>;
      return Object.entries(props)
        .filter(([k]) => /address/i.test(k))
        .map(([, v]) => String(v ?? "").replace(/^tcp:\/\//, "").split(":")[0])
        .filter(Boolean);
    }),
  );
  const [q, setQ] = useState("");
  const [catalog, setCatalog] = useState<CatalogDriver[] | null>(null);

  // The catalog is installed drivers plus everything the registry offers. Someone searching
  // for "Roku" wants to find it whether or not this controller has it yet.
  const load = useCallback(async () => {
    try {
      setCatalog((await api.catalog("beta")).drivers);
    } catch {
      // No registry is not an error: fall back to what is installed, which still works.
      setCatalog(project.drivers.map((d) => ({
        driver_id: d.driver_id, name: d.name, manufacturer: d.manufacturer,
        proxies: d.proxies, version: d.version, parent: d.parent,
        devices: d.devices, where: "local" as const, origin: d.origin,
      })));
    }
  }, [project.drivers]);

  useEffect(() => { load(); }, [load]);

  // In dev mode 29 of the 39 drivers are dummies, and a search for a light finds five of them
  // before the real one.
  //
  // The filters combine rather than replace each other: "in the project" and "dummy" together
  // is a real question — which of these fakes did I actually put in the house — and a chip row
  // where picking one drops the last is a radio button wearing a chip's clothes.
  const [filters, setFilters] = useState<Set<Filter>>(new Set());
  const toggleFilter = (f: Filter) => setFilters((prev) => {
    const next = new Set(prev);
    next.has(f) ? next.delete(f) : next.add(f);
    return next;
  });

  const counts = useMemo(() => {
    const all = catalog ?? [];
    return {
      used: all.filter((d) => d.devices > 0).length,
      dummy: all.filter((d) => d.origin === "dummy").length,
      real: all.filter((d) => d.origin !== "dummy").length,
      registry: all.filter((d) => d.where === "remote").length,
    };
  }, [catalog]);

  const shown = useMemo(() => {
    const needle = q.trim().toLowerCase();
    return (catalog ?? []).filter((d) => {
      // Every chip is its own yes. Real and Dummy at once is everything, which is what
      // ticking both should mean rather than nothing.
      if (filters.size > 0 && !matches(d, filters)) return false;
      return !needle
        || `${d.name} ${d.manufacturer} ${d.proxies.join(" ")}`.toLowerCase().includes(needle);
    });
  }, [catalog, q, filters]);

  // A Hue bulb is not a thing you add — it arrives with the bridge. Flat, the list said that
  // in grey text on nine rows; nested, the shape says it. A driver whose parent is not in the
  // catalog stands on its own rather than disappearing under a heading that is not there.
  const [openDrivers, setOpenDrivers] = useState<Set<string>>(new Set());
  const expandAll = q.trim().length > 0;

  const tree = useMemo(() => {
    const byId = new Map((catalog ?? []).map((d) => [d.driver_id, d]));
    const out = new Map<string, { driver: CatalogDriver; children: CatalogDriver[] }>();
    const node = (d: CatalogDriver) => {
      let n = out.get(d.driver_id);
      if (!n) out.set(d.driver_id, (n = { driver: d, children: [] }));
      return n;
    };
    for (const d of shown) {
      const parent = d.parent ? byId.get(d.parent) : undefined;
      // The parent is shown even when the search only matched the child — otherwise a hit
      // appears under nothing, or not at all.
      if (parent) node(parent).children.push(d); else node(d);
    }
    return [...out.values()];
  }, [shown, catalog]);


  return (
    <>
      <div className="panel-tabs">
        <button className={tab === "items" ? "on" : ""} onClick={() => setTab("items")}>Items</button>
        <button className={tab === "discovery" ? "on" : ""} onClick={() => setTab("discovery")}>
          Discovery
        </button>
      </div>

      {tab === "discovery" ? (
        <DiscoveryPanel
          refresh={() => { refresh(); load(); }}
          onAdd={onAdd}
          addresses={known}
        />
      ) : (
        <>
          <div className="items-search">
            <input placeholder="Search drivers" value={q} onChange={(e) => setQ(e.target.value)} />
            {catalog && (
              <div className="chips">
                {FILTERS.filter((f) => counts[f.id] > 0).map((f) => (
                  <button key={f.id} className={filters.has(f.id) ? "on" : ""}
                          aria-pressed={filters.has(f.id)}
                          onClick={() => toggleFilter(f.id)}>
                    {f.label} <span className="n">{counts[f.id]}</span>
                  </button>
                ))}
                {filters.size > 0 && (
                  <button className="clear" onClick={() => setFilters(new Set())}>
                    Clear
                  </button>
                )}
              </div>
            )}
          </div>
          <div className="panel-body">
            {tree.map(({ driver: d, children }) => {
              const open = expandAll || openDrivers.has(d.driver_id);
              return (
                <div key={d.driver_id}>
                  <DriverRow d={d} picked={picked} setPicked={setPicked} project={project}
                             onMenu={onMenu}
                             twisty={children.length > 0
                               ? { open, toggle: () => setOpenDrivers((prev) => {
                                   const next = new Set(prev);
                                   next.has(d.driver_id)
                                     ? next.delete(d.driver_id) : next.add(d.driver_id);
                                   return next;
                                 }) }
                               : undefined}
                             kids={children.length} />
                  {open && children.map((c) => (
                    <DriverRow key={c.driver_id} d={c} picked={picked} setPicked={setPicked}
                               project={project} onMenu={onMenu} child />
                  ))}
                </div>
              );
            })}
            {catalog === null && <p className="hint" style={{ paddingTop: 12 }}>Loading…</p>}
            {catalog !== null && shown.length === 0 &&
              <p className="hint" style={{ paddingTop: 12 }}>Nothing matches.</p>}
          </div>
        </>
      )}
    </>
  );
}

function ProjectProperties({ project, refresh }: { project: Project; refresh: () => void }) {
  return (
    <>
      <div className="crumbs"><b>Project</b></div>
      <div className="panel-body">
        <table className="pg">
          <thead><tr><th>Property</th><th>Value</th></tr></thead>
          <tbody>
            <tr><td className="k">Rooms</td><td className="v"><div className="ro">{project.rooms.length}</div></td></tr>
            <tr><td className="k">Devices</td><td className="v"><div className="ro">{project.devices.length}</div></td></tr>
            <tr><td className="k">Drivers installed</td><td className="v"><div className="ro">{project.drivers.length}</div></td></tr>
            <tr><td className="k">Automations</td><td className="v"><div className="ro">{project.automations.length}</div></td></tr>
          </tbody>
        </table>
        <p className="hint" style={{ paddingTop: 14 }}>
          Select a room or a device on the left. Drag a driver from Items onto a room to add
          one, or select both and press Add.
        </p>

        <div className="section">Project file</div>
        <ProjectFile project={project} refresh={refresh} />
      </div>
    </>
  );
}

/** Take the whole house away in one file, and put it back.
 *
 *  This is the backup an installer takes before touching a working system, and the thing that
 *  moves a project onto replacement hardware. */
function ProjectFile({ project, refresh }: { project: Project; refresh: () => void }) {
  const dialog = useDialog();
  const [busy, setBusy] = useState(false);
  const [msg, setMsg] = useState<string | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const file = useRef<HTMLInputElement>(null);

  async function save() {
    setBusy(true); setErr(null); setMsg(null);
    try {
      const doc = await api.exportProject();
      const stamp = new Date().toISOString().slice(0, 10);
      const a = document.createElement("a");
      a.href = URL.createObjectURL(doc);
      a.download = `juno-${stamp}.junoproj`;
      a.click();
      URL.revokeObjectURL(a.href);
      const mb = (doc.size / 1024 / 1024).toFixed(1);
      toast.success(
        `Saved ${project.devices.length} devices, ${project.rooms.length} rooms ` +
        `and their drivers (${mb} MB).`);
    } catch (e) { setErr(String(e)); } finally { setBusy(false); }
  }

  async function load(file: File) {
    // Importing replaces everything. There is no undo short of the file they hopefully took
    // first, so the count of what is about to be lost goes in the question.
    if (!await dialog.confirm({
      title: `Replace this project with ${file.name}?`,
      description:
        `${project.rooms.length} rooms, ${project.devices.length} devices and ` +
        `${project.automations.length} automations here now will be discarded.`,
      confirmLabel: "Replace", danger: true,
    })) return;

    setBusy(true); setErr(null); setMsg(null);
    try {
      const r = await api.importProject(file);
      if (r.error) { toast.error(r.error); return; }
      toast.success(
        `Imported ${r.devices ?? 0} devices into ${r.rooms ?? 0} rooms` +
        (r.installed?.length ? `, with ${r.installed.length} driver package(s).` : "."));
      // Drivers this controller has not got. The devices are still here — installing the
      // driver is what fixes them — so this is a to-do, not a failure.
      // Drivers the archive did not carry and this controller has not got.
      if (r.problems?.length) {
        toast.error(`Install these drivers to finish: ${r.problems.join("; ")}`);
      }
      refresh();
    } catch (e) { setErr(String(e)); } finally { setBusy(false); }
  }

  return (
    <>
      <p className="hint">
        Everything: rooms, devices, wiring, rules — and the keys and certificates your bridges
        issued, which no wizard can re-issue. Keep the file somewhere you would keep a password.
      </p>
      <div className="toolbar" style={{ borderTop: 0, background: "transparent" }}>
        <button className="act primary" disabled={busy} onClick={save}>Export…</button>
        {/* A real button rather than a styled `label`, which the global label rule would
            turn back into a form caption. */}
        <button className="act" disabled={busy} onClick={() => file.current?.click()}>
          Import…
        </button>
        <input ref={file} type="file" accept=".junoproj,.json,application/zip" hidden
               onChange={(e) => {
                 const f = e.target.files?.[0];
                 // Cleared so choosing the same file twice fires again.
                 e.target.value = "";
                 if (f) load(f);
               }} />
      </div>
      {msg && <p className="hint" style={{ color: "var(--on)" }}>{msg}</p>}
      {err && <p className="err" style={{ padding: "0 14px 12px" }}>{err}</p>}
    </>
  );
}

/** Naming a room, and choosing its icon if the name does not settle it.
 *
 *  Its own dialog rather than the plain text prompt, because the icon is worth choosing while
 *  the name is being typed — the picker follows what you type until you disagree with it, and
 *  most of the time you never will.
 */
function NewRoom({ onAdd, onClose }: {
  onAdd: (title: string, icon: string) => void; onClose: () => void;
}) {
  const [title, setTitle] = useState("");
  const [icon, setIcon] = useState("");

  return (
    <div className="scrim" onMouseDown={onClose}>
      <div className="modal" style={{ width: "min(420px, 100%)" }}
           onMouseDown={(e) => e.stopPropagation()}
           role="dialog" aria-modal="true" aria-label="New room">
        <div className="modal-head">
          <h2>New room</h2>
          <button aria-label="Close" onClick={onClose}>✕</button>
        </div>
        <form className="wiz" onSubmit={(e) => { e.preventDefault(); if (title.trim()) onAdd(title.trim(), icon); }}>
          <div className="field">
            <label htmlFor="room-name">Name</label>
            <input id="room-name" autoFocus value={title} placeholder="Kitchen"
                   style={{ width: "100%" }}
                   onChange={(e) => setTitle(e.target.value)} />
          </div>
          <div className="field">
            <label>Icon</label>
            <IconPicker title={title} icon={icon} onPick={setIcon} />
          </div>
          <div className="wiz-foot">
            <button type="button" className="act" onClick={onClose}>Cancel</button>
            <button type="submit" className="act primary" disabled={!title.trim()}>Add</button>
          </div>
        </form>
      </div>
    </div>
  );
}

/** The icons a room can be given, with the one its name implies marked.
 *
 *  Picking is the exception, not the rule: a room called Kitchen already draws a chef's hat,
 *  and the picker exists for the one called Zone 3 — or the study somebody uses as a nursery.
 */
function IconPicker({ title, icon, onPick }: {
  title: string; icon: string; onPick: (icon: string) => void;
}) {
  const inferred = roomIcon(title);
  return (
    <div className="iconpick">
      {Object.entries(ROOM_ICONS).map(([name, Icon]) => {
        const on = icon ? icon === name : ROOM_ICONS[name] === inferred;
        return (
          <Tip key={name} text={icon || name !== "plain" ? name : "no icon"}>
            <button type="button" className={on ? "on" : ""} aria-pressed={on}
                    aria-label={name}
                    // Picking the one it already guessed clears the choice rather than
                    // freezing it: the room should keep following its name unless somebody
                    // means to override it.
                    onClick={() => onPick(on && icon ? "" : name)}>
              <Icon size={15} strokeWidth={1.8} />
            </button>
          </Tip>
        );
      })}
    </div>
  );
}

function RoomProperties({ room, project, refresh, onAddDriver }: {
  room: Room; project: Project; refresh: () => void;
  onAddDriver: (driverId: string, room: Room | null) => void;
}) {
  const dialog = useDialog();
  const [tab, setTab] = useState<"properties" | "connections">("properties");
  const devices = project.devices.filter((d) =>
    d.bindings.some((b) => room.bindings.includes(b.id)));

  const save = (patch: Record<string, unknown>) => api.updateRoom(room.id, patch).then(refresh);

  return (
    <>
      <div className="crumbs">Project <span>›</span> <b>{room.title}</b></div>
      <div className="detail-tabs">
        {(["properties", "connections"] as const).map((t) => (
          <button key={t} className={tab === t ? "on" : ""} onClick={() => setTab(t)}>
            {t[0].toUpperCase() + t.slice(1)}
          </button>
        ))}
      </div>
      {/* A room is the other question the wiring answers: not "what can this reach" but
          "what is in here, and how is it joined up". */}
      {tab === "connections" && (
        <div className="panel-body">
          <ConnectionsGraph project={project} room={room}
                            onAddDriver={(driverId) => onAddDriver(driverId, room)} />
        </div>
      )}
      <div className="panel-body" hidden={tab !== "properties"}>
        <table className="pg">
          <thead><tr><th>Property</th><th>Value</th></tr></thead>
          <tbody>
            <Row label="Name" value={room.title} onSave={(v) => save({ title: v })} />
            <Row label="Floor" value={room.floor} onSave={(v) => save({ floor: v })} />
            <Row label="Also called" value={room.aliases.join(", ")}
                 onSave={(v) => save({ aliases: v.split(",") })} />
            <Row label="Devices" value={String(devices.length)} readOnly />
            <tr>
              <td className="k">Icon</td>
              <td className="v">
                <IconPicker title={room.title} icon={room.icon ?? ""}
                            onPick={(icon) => save({ icon })} />
              </td>
            </tr>
          </tbody>
        </table>

        <div className="section">Context for the assistant</div>
        <p className="hint">
          What someone would know walking in, that the device names do not say. This is what
          makes "turn on the reading light" find the right lamp.
        </p>
        <table className="pg">
          <tbody>
            <Row label="Description" value={room.description}
                 onSave={(v) => save({ description: v })} />
            <Row label="Notes" value={room.notes.join(" | ")}
                 hint="separate with |"
                 onSave={(v) => save({ notes: v.split("|") })} />
          </tbody>
        </table>

        <div className="toolbar" style={{ borderTop: 0, background: "transparent" }}>
          <button className="act danger" onClick={async () => {
            if (!await dialog.confirm({
              title: `Remove ${room.title}?`,
              description: "Its devices stay, but end up in no room.",
              confirmLabel: "Remove", danger: true,
            })) return;
            const r = await api.removeRoom(room.id);
            if (r.error) toast.error(`${room.title}: ${r.error}`);
            else toast.success(`Removed ${room.title}`);
            refresh();
          }}>Remove room</button>
        </div>
      </div>
    </>
  );
}

function DeviceProperties({ device, project, refresh, room, onBrowse, onPair, onAddDriver,
                            onGone }: {
  device: Device; project: Project; refresh: () => void; room: Room | null;
  onBrowse: (device: number, driver: Driver) => void;
  /** Run the driver's own setup and write the answers onto this device. */
  onPair: (device: number, driver: Driver) => void;
  /** Add a driver dropped onto the connections canvas — into this device's room. */
  onAddDriver: (driverId: string, room: Room | null) => void;
  onGone: () => void;
}) {
  const [tab, setTab] =
    useState<"properties" | "controls" | "info" | "adapter" | "connections" | "docs">(
      "properties");
  const driver = project.drivers.find((d) => d.driver_id === device.driver_id);
  const bridge = device.parent ? project.devices.find((d) => d.id === device.parent) : null;
  const own = Object.keys(device.properties);
  const inherited = Object.entries(device.inherited).filter(([k]) => !own.includes(k));
  const isBridge = device.bindings.some((b) => b.kind === "bridge");
  // Every bridge this device could be behind. With more than one, which is which matters.
  const bridges = project.devices.filter((d) => d.driver_id === driver?.parent);
  // The near side of a foreign system: an adapter's own top-level device, not one of the
  // nodes behind it. Only this one has a process and a list of offers to show.
  const isCoordinator = driver?.runtime === "adapter" && device.parent === null;

  // Connections only where there is wiring to draw. A Hue bulb has no relays and no HDMI, and
  // an empty tab on every device is a tab nobody learns to ignore.
  const [wiring, setWiring] = useState<{ control: ControlConn[]; signal: SignalConn[] } | null>(null);
  const loadWiring = useCallback(async () => {
    try {
      const r = await api.connections(device.id);
      setWiring(r.error ? { control: [], signal: [] } : r);
    } catch { setWiring({ control: [], signal: [] }); }
  }, [device.id]);
  useEffect(() => { loadWiring(); }, [loadWiring]);
  // A keypad declares no connections, nor does a bulb or a motion sensor — and a button link
  // runs between exactly those. So having something to draw is wider than the manifest: it is
  // anything that can start a line or be driven by one.
  const hasWiring = (!!wiring && (wiring.control.length > 0 || wiring.signal.length > 0))
    || device.bindings.some((b) => canSource(b) || DRIVABLE.has(b.kind));

  const tabs = [
    "properties",
    ...(isCoordinator ? ["adapter"] as const : []),
    "controls",
    ...(hasWiring ? ["connections"] as const : []),
    "info",
    // The driver's own documentation — how to pair it, what its properties mean, what it does
    // not do. It was a wall of unrendered Markdown at the bottom of Info, which is where
    // documentation goes to not be read.
    ...(driver?.readme ? ["docs"] as const : []),
  ] as const;

  // Selecting a different device keeps whichever tab was open, which is right until that device
  // does not have it — a receiver's Connections while an adapter is selected drew a pane with
  // no tab above it lit.
  const open = tabs.join();
  useEffect(() => {
    if (!open.split(",").includes(tab)) setTab("properties");
  }, [open, tab]);

  return (
    <>
      <div className="crumbs">
        Project <span>›</span>
        {bridge && <>{bridge.name} <span>›</span> </>}
        <b>{device.name}</b>
      </div>
      <div className="detail-tabs">
        {tabs.map((t) => (
          <button key={t} className={tab === t ? "on" : ""} onClick={() => setTab(t)}>
            {t[0].toUpperCase() + t.slice(1)}
          </button>
        ))}
      </div>

      <div className="panel-body">
        {tab === "properties" && (
          <>
            <table className="pg">
              <thead><tr><th>Property</th><th>Value</th></tr></thead>
              <tbody>
                <Row label="Name" value={device.name}
                     onSave={(v) => api.renameDevice(device.id, v).then(refresh)} />
                {own.map((k) => (
                  <Row key={k} label={k}
                       value={String(device.properties[k] ?? "")}
                       secret={/password|token|key/i.test(k)}
                       onSave={(v) => api.setProperty(device.id, k, coerce(v)).then(refresh)} />
                ))}
              </tbody>
            </table>

            {/* Added without being set up — Skip setup, or a driver whose flow was cancelled.
                The tree marks it; this is where the marking is answerable, rather than
                deleting the device and adding it again to get the questions back. */}
            {device.missing.length > 0 && driver && (
              <div className="unfinished">
                <TriangleAlert size={14} strokeWidth={2} />
                <span>
                  Not set up: no {device.missing.join(", ")}. Type them in above, or let the
                  driver find it.
                </span>
                <button className="act primary" onClick={() => onPair(device.id, driver)}>
                  Run setup
                </button>
              </div>
            )}

            {project.dev && driver?.origin === "dummy" && (
              <Simulate device={device} refresh={refresh} />
            )}

            {inherited.length > 0 && (
              <>
                <div className="section">From {bridge?.name ?? "its bridge"}</div>
                <p className="hint">
                  Held once on the bridge. Change it there and everything behind it follows —
                  which is why these are not editable here.
                </p>
                <table className="pg">
                  <tbody>
                    {inherited.map(([k, v]) => (
                      <tr key={k} className="inherited">
                        <td className="k">{k}</td>
                        <td className="v">
                          <div className="ro">
                            {/password|token|key/i.test(k) ? "••••••" : String(v)}
                          </div>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </>
            )}

            {driver?.parent && (
              <>
                <div className="section">Bridge</div>
                <table className="pg">
                  <tbody>
                    <tr>
                      <td className="k">Behind</td>
                      <td className="v">
                        <select value={device.parent ?? ""}
                                onChange={async (e) => {
                                  const r = await api.setParent(device.id, Number(e.target.value));
                                  if (r.error) alert(r.error); else refresh();
                                }}>
                          <option value="" disabled>choose a bridge</option>
                          {bridges.map((b) => (
                            <option key={b.id} value={b.id}>{b.name}</option>
                          ))}
                        </select>
                      </td>
                    </tr>
                  </tbody>
                </table>
                {!device.parent && (
                  <p className="err" style={{ padding: "10px 14px" }}>
                    No bridge selected, so this device cannot reach anything.
                  </p>
                )}
              </>
            )}

            {isBridge && (
              <>
                <div className="section">Devices behind it</div>
                <p className="hint">
                  Lights, remotes and sensors — read straight off the bridge. Adding another
                  does not need pairing again.
                </p>
                <div className="toolbar" style={{ borderTop: 0, background: "transparent" }}>
                  <button className="act primary"
                          disabled={!room && project.rooms.length === 0}
                          onClick={() => driver && onBrowse(device.id, driver)}>
                    Add devices from this bridge
                  </button>
                </div>
              </>
            )}

            <div className="toolbar" style={{ borderTop: 0, background: "transparent" }}>
              <button className="act danger" onClick={async () => {
                const r = await api.removeDevice(device.id);
                if (r.error) alert(r.error); else { onGone(); refresh(); }
              }}>Remove device</button>
            </div>
          </>
        )}

        {tab === "adapter" && (
          <AdapterTab device={device} project={project} refresh={refresh} />
        )}

        {tab === "connections" && (
          <ConnectionsGraph project={project} focus={device}
                            onAddDriver={(driverId) => onAddDriver(driverId, room)} />
        )}

        {tab === "controls" && (
          <>
            {device.bindings.map((b) => (
              <div key={b.id} className="ctl-block">
                <div className="section" style={{ marginTop: 0 }}>
                  {classIcon(b.kind, 13)} {b.name}
                  <span className="tag">{b.kind}</span>
                  <span style={{ marginLeft: "auto", color: "var(--dim)" }}>{b.state}</span>
                </div>
                <Controls binding={b} refresh={refresh} />
              </div>
            ))}
          </>
        )}

        {tab === "info" && (
          <>
            <table className="pg">
              <thead><tr><th>Driver</th><th>Value</th></tr></thead>
              <tbody>
                <Row label="Driver" value={driver?.name ?? device.driver_id} readOnly />
                <Row label="Id" value={device.driver_id} readOnly />
                <Row label="Version" value={driver?.version ?? "—"} readOnly />
                <Row label="Runtime" value={driver?.runtime ?? "—"} readOnly />
                <Row label="Origin" value={driver?.origin ?? "—"} readOnly />
                <Row label="Provides" value={driver?.proxies.join(", ") ?? "—"} readOnly />
                {bridge && <Row label="Behind" value={bridge.name} readOnly />}
                {device.children.length > 0 &&
                  <Row label="Devices behind it" value={String(device.children.length)} readOnly />}
              </tbody>
            </table>
          </>
        )}

        {tab === "docs" && driver?.readme && <Readme text={driver.readme} />}
      </div>
    </>
  );
}

/** A driver's own README, rendered.
 *
 *  Sanitised rather than trusted: a readme arrives inside a `.junodrv` somebody downloaded, and
 *  a driver package is third-party code. Markdown allows raw HTML, so without this a driver
 *  could put a script in its documentation and have the configurator run it.
 */
function Readme({ text }: { text: string }) {
  const html = useMemo(
    () => DOMPurify.sanitize(markdown.parse(text, { async: false }) as string),
    [text],
  );
  return <div className="md" dangerouslySetInnerHTML={{ __html: html }} />;
}

/** Set a dummy device's state by hand.
 *
 *  A sensor declares no commands — that is what a sensor *is* — so the Controls tab has nothing
 *  to offer one and there would otherwise be no way to make a mocked house do anything. The
 *  value goes through the driver rather than into the state table, so a hand-tripped motion
 *  sensor is validated, journalled and fires rules exactly as the real one would at 3am.
 *
 *  Built from the contract's own state keys, like every other control surface here, so a
 *  proxy written tomorrow is simulable the day it lands. */
function Simulate({ device, refresh }: { device: Device; refresh: () => void }) {
  const [err, setErr] = useState<string | null>(null);

  async function set(binding: number, key: string, value: unknown) {
    const r = await api.setDummyState(binding, key, value);
    if (r.error) setErr(String(r.error));
    else { setErr(null); refresh(); }
  }

  return (
    <>
      <div className="section">Simulate</div>
      <p className="hint">
        There is no hardware behind this one. Set what it would be reporting and the house
        reacts as it would to the real thing.
      </p>
      {err && <p className="err" style={{ padding: "0 14px 8px" }}>{err}</p>}

      {device.bindings.map((b) => {
        // A list of strings is not something anyone types into a box, and nothing triggers on
        // one — the installed-app list of a mocked television is not worth a widget.
        const keys = b.states.filter((s) => s.type !== "string_list" && s.type !== "bytes");
        if (keys.length === 0) return null;
        return (
          <table className="pg" key={b.id}>
            {device.bindings.length > 1 &&
              <thead><tr><th>{b.name}</th><th>{b.kind}</th></tr></thead>}
            <tbody>
              {keys.map((s) => (
                <tr key={s.key}>
                  <td className="k">{s.title}</td>
                  <td className="v">
                    {s.type === "bool" ? (
                      <div className="ctl-row">
                        {[true, false].map((v) => (
                          <button key={String(v)}
                                  className={"act" + (b.values[s.key] === v ? " primary" : "")}
                                  onClick={() => set(b.id, s.key, v)}>
                            {DETECTION[s.key]?.[v ? 0 : 1] ?? (v ? "Yes" : "No")}
                          </button>
                        ))}
                      </div>
                    ) : (
                      <input defaultValue={String(b.values[s.key] ?? "")}
                             key={String(b.values[s.key])}
                             onBlur={(e) => e.target.value !== String(b.values[s.key] ?? "")
                               && set(b.id, s.key, coerce(e.target.value))}
                             onKeyDown={(e) =>
                               e.key === "Enter" && (e.target as HTMLInputElement).blur()} />
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        );
      })}
    </>
  );
}

/** Yes/No is the wrong pair for most of what a sensor says. `[true, false]`. */
const DETECTION: Record<string, [string, string]> = {
  detected: ["Detected", "Clear"],
  closed: ["Closed", "Open"],
  locked: ["Locked", "Unlocked"],
  on: ["On", "Off"],
  online: ["Reachable", "Away"],
  mute: ["Muted", "Unmuted"],
};

/** Numbers should stay numbers: the contracts range-check them, and a string is refused. */
function coerce(v: string): unknown {
  if (v === "true") return true;
  if (v === "false") return false;
  const n = Number(v);
  return v !== "" && !Number.isNaN(n) ? n : v;
}

function Row({ label, value, onSave, readOnly, secret, hint }: {
  label: string; value: string; onSave?: (v: string) => void;
  readOnly?: boolean; secret?: boolean; hint?: string;
}) {
  const [draft, setDraft] = useState(value);
  const [editing, setEditing] = useState(false);
  // While someone is typing, their text wins over whatever the poll last brought back.
  const shown = editing ? draft : value;

  return (
    <tr>
      <td className="k">{label}{hint && <><br /><span style={{ fontSize: 10.5, opacity: .7 }}>{hint}</span></>}</td>
      <td className="v">
        {readOnly || !onSave ? (
          <div className="ro">{secret ? "••••••" : value || "—"}</div>
        ) : (
          <input type={secret ? "password" : "text"} value={shown}
                 onFocus={() => { setDraft(value); setEditing(true); }}
                 onChange={(e) => setDraft(e.target.value)}
                 onBlur={() => { setEditing(false); if (draft !== value) onSave(draft); }}
                 onKeyDown={(e) => { if (e.key === "Enter") (e.target as HTMLInputElement).blur(); }} />
        )}
      </td>
    </tr>
  );
}
