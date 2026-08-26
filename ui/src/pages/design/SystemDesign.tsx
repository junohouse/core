import { useEffect, useState } from "react";
import { Cpu, Download, Link2, PanelLeftOpen, PanelRightClose, PanelRightOpen,
         PanelsTopLeft, Pencil, Plus, Trash2 } from "lucide-react";
// Dragging a divider, remembering where it was left, and collapsing a pane to nothing and back
// are three things every editor grows and nobody should write twice. This owns all three; the
// look below is still ours — see `.composer` in `design.css`.
import { Group, Panel, Separator, useDefaultLayout, usePanelRef } from "react-resizable-panels";
import { toast } from "sonner";
import { api, type Device, type Driver, type Project, type Room } from "../../api";
import { roomOf } from "../../lib/project";
import { toggleIn } from "../../lib/ui";
import { useDialog, Tip } from "../../components/Dialogs";
import { ContextMenu, useContextMenu, type MenuItem } from "../../components/ContextMenu";
import { ItemsBrowser } from "./ItemsBrowser";
import { connectedDifferently, overWhat } from "../../lib/items";
import { SetupWizard } from "./SetupWizard";
import { SystemTree } from "./SystemTree";
import { visibleDevices } from "./tree";
import { DeviceProperties } from "./properties/DeviceProperties";
import { NewRoom } from "./properties/NewRoom";
import { ProjectProperties, type ProjectTab } from "./properties/ProjectProperties";
import { RoomProperties } from "./properties/RoomProperties";

/** What the properties pane is showing. */
export type Sel =
  | { kind: "project" }
  | { kind: "room"; id: number }
  | { kind: "device"; id: number }
  | { kind: "binding"; id: number };

/** What a right-click was on. */
export type MenuTarget =
  | { kind: "room"; room: Room }
  | { kind: "device"; device: Device }
  | { kind: "driver"; driver: Driver };

/** System Design: the tree of what exists, the properties of whatever is selected, and the
 *  catalog of what can be added — Composer's three panes.
 *
 *  Drivers and Discovery both live here now: choosing a driver and finding the hardware it
 *  drives are the same job, and were two tabs away from each other and from the room you were
 *  putting it in. */
export function SystemDesign({ project, refresh, adoptFrom, onAdoptOpened, showDiscovery }: {
  project: Project; refresh: () => void;
  /** A hub somebody pressed Adopt on in the notification bell, if any. */
  adoptFrom?: number | null;
  onAdoptOpened?: () => void;
  /** Bumped when somebody pressed Show on something the controller found. Handed straight
   *  down to the Items panel, which owns the tabs. */
  showDiscovery?: number;
}) {
  const dialog = useDialog();
  /**
   * A device that is answering and refusing us, pressed in the tree.
   *
   * The mark says what is wrong; this is the way out of it. A stale credential cannot be typed
   * back in — nobody has the token, the television issued it — so the only fix is the driver's
   * own setup flow, which is what `applyTo` runs: the same conversation as adopting, with the
   * answers written onto the device already in the tree rather than adding a second one.
   *
   * Asked first, because it is a conversation with hardware: a VIZIO puts a code on screen and
   * waits, so somebody has to be standing in front of the television before this starts.
   */
  async function repair(device: Device) {
    const driver = project.drivers.find((d) => d.driver_id === device.driver_id);
    if (!driver) return;
    const status = typeof device.refused === "number" ? device.refused : null;
    if (!await dialog.confirm({
      title: `${device.name} is refusing this controller`,
      description:
        `It is answering${status ? ` — HTTP ${status}` : ""}, so it is powered on and on the `
        + "network. What it will not accept is the credential this controller holds: paired "
        + "again somewhere else, revoked, or expired. Nobody can type it back in — the device "
        + "issued it — so the fix is to pair it again.\n\n"
        + "Have the device in front of you: this may put a code on its screen.",
      confirmLabel: "Pair again",
    })) return;
    // Seeded with the address it already has, so re-pairing does not start by asking somebody
    // to find a television the project has known the address of all along. Core looks the
    // address up in what the survey found — a device it has not seen this session simply falls
    // back to the flow's own search, which is what it did before.
    const address = Object.entries(device.inherited ?? device.properties ?? {})
      .find(([key]) => key === "Address" || key.endsWith(" Address"))?.[1];
    setWizard({
      driver,
      room: "",
      applyTo: device.id,
      foundAt: typeof address === "string" && address.trim() ? address.trim() : undefined,
    });
  }

  const [sel, setSel] = useState<Sel>({ kind: "project" });
  // Which tab the Project pane is on. Up here rather than inside that component because Items'
  // "Manage drivers" opens it — see `onManageDrivers` below.
  const [projectTab, setProjectTab] = useState<ProjectTab>("properties");
  const tree = usePanelRef();
  const items = usePanelRef();
  const [treeShut, setTreeShut] = useState(false);
  const [itemsShut, setItemsShut] = useState(false);
  // Same bump-not-set shape as `showDiscovery` above, for the rail's own "Discovery" row —
  // collapsed Items has no mounted tab state to flip, so reopening it has to carry the request
  // the way the bell's does.
  const [railDiscovery, setRailDiscovery] = useState(0);
  // Where the dividers were left, per browser. An installer sets these once for the screen
  // they work on and should not set them again every morning.
  const layout = useDefaultLayout({ id: "composer", storage: localStorage });

  // Whatever is selected can be deleted out from under this — from the context menu, from a
  // bulk remove, or by another tab. Reading it back with a `!` was a lie that blanked the
  // whole page on every delete. Resolve it, and fall back when it is gone.
  const selectedDevice =
    sel.kind === "device" ? project.devices.find((d) => d.id === sel.id) ?? null : null;
  // Deliberately not calling setSel here. Everything below reads the resolved values, so a
  // stale id harms nothing, and writing state during render is its own class of bug.
  const [open, setOpen] = useState<Set<number>>(new Set(project.rooms.map((r) => r.id)));
  const [openBridges, setOpenBridges] = useState(true);
  const [wizard, setWizard] =
    useState<{
      driver: Driver; room: string; browse?: number; applyTo?: number; roomFixed?: boolean;
      foundAt?: string;
      /** Which of the driver's connections was chosen, when it offers more than one. Carried
       *  to adoption rather than into the flow: the driver's setup does not need to know, and
       *  the device it produces does. */
      connection?: number;
    } | null>(null);
  const [pickedDriver, setPicked] = useState<string | null>(null);

  // Adopt, pressed on a notification. The same wizard the bridge's own context menu opens —
  // browsing a hub for what is new is one call, and it already exists.
  useEffect(() => {
    if (adoptFrom == null) return;
    const device = project.devices.find((d) => d.id === adoptFrom);
    const driver = device && project.drivers.find((d) => d.driver_id === device.driver_id);
    // No room: a hub's devices are scattered across the house, so the first room in the list
    // would be a guess dressed up as an answer. They come in unplaced and get filed from the tree.
    if (driver) setWizard({ driver, room: "", browse: adoptFrom });
    onAdoptOpened?.();
  }, [adoptFrom, project.devices, project.drivers, onAdoptOpened]);
  // Whether what is highlighted in Items is a hub — the Add button needs no room for one.
  const pickedIsBridge = !!pickedDriver
    && (project.drivers.find((d) => d.driver_id === pickedDriver)?.proxies.includes("bridge")
        ?? false);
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
  const menu = useContextMenu<MenuTarget>();

  const selectedRoom =
    sel.kind === "room" ? project.rooms.find((r) => r.id === sel.id) ?? null
    : selectedDevice
      ? roomOf(project, selectedDevice) ?? null
      : null;

  /** Every way into a driver's hardware, by kind. What tells one variant from another. */
  const kinds = (d: Driver) => d.connections?.map((c) => c.kind);

  async function addTo(rawDriverId: string, room: Room | null) {
    setErr(null);
    // A radio device dragged out of Discovery's "Paired" group. It is already joined to a
    // coordinator, so there is no driver setup to run — dropping it on a room just adopts it
    // there, through the adapter. Payload is `zbnode:<coordinator device id>:<node ieee>`.
    if (rawDriverId.startsWith("zbnode:")) {
      const [, coord, node] = rawDriverId.split(":");
      const t = toast.loading("Adding…");
      try {
        const r = await api.adapterAdopt(Number(coord), room?.title, [node]);
        if (r.error || r.ok === false) toast.error(r.error ?? r.problems?.join("; ") ?? "Could not add it.", { id: t });
        else { toast.success(`Added ${r.added?.[0]?.name ?? "device"}`, { id: t }); refresh(); }
      } catch (e) {
        toast.error(String(e), { id: t });
      }
      return;
    }
    const simulated = rawDriverId.startsWith("simulate:");
    // Dragged out of Discovery, which knows where the thing is. Carried through so the flow
    // does not open by searching the network for the device that was just dropped on a room.
    const found = rawDriverId.startsWith("found:")
      ? rawDriverId.slice("found:".length).split("@")
      : null;
    const driverId = simulated
      ? rawDriverId.slice("simulate:".length)
      : found
        ? found[0]
        : rawDriverId;
    // The whole installed list, not just the one driver: a product with more than one way in
    // is several drivers, and after a fetch none of them are in this render's copy.
    let installed = project.drivers;
    let driver = installed.find((d) => d.driver_id === driverId);

    // Dragged from the registry rather than from what is installed. Dropping it is the
    // decision, so the download happens here rather than behind a button that has to be
    // found and pressed first.
    if (!driver) {
      const t = toast.loading(`Fetching ${driverId}…`);
      try {
        // No channel: the controller follows the one it was started on. This said `beta`
        // outright, so dropping a driver onto a room fetched from a catalog the house might
        // not be on.
        const r = await api.installFromRegistry(driverId);
        if (r.error) { toast.error(r.error, { id: t }); return; }
        toast.success(`Installed ${(r.installed ?? [driverId]).join(", ")}`, { id: t });
        // The wizard needs the driver as the controller now describes it, not as the
        // catalog did.
        const fresh = await api.project();
        installed = fresh.drivers;
        driver = installed.find((d) => d.driver_id === driverId);
        refresh();
      } catch (e) {
        toast.error(String(e), { id: t });
        return;
      }
      // Installed, and still not there: something in the package failed to load. Silence here
      // was the whole of the bug — the toast said Installed and the wizard never opened.
      if (!driver) {
        toast.error(`${driverId} installed but did not load — its setup cannot open.`);
        return;
      }
    }
    // A protocol stack has no setup conversation to run: there is no module in the controller
    // to hold one, only a child process that is not started until something needs it. Opening
    // the wizard for one finished having offered nothing and said so — "the driver finished
    // without offering anything to add" — which reads as a broken driver rather than the wrong
    // question. What adding a stack means is its device: the place its address and its process
    // health live, with its radios underneath. Its radios are found, not added here.
    if (driver.runtime === "adapter") {
      const t = toast.loading(`Adding ${driver.name}…`);
      const r = await api.adapterAdd(driver.driver_id);
      if (r.error) toast.error(r.error, { id: t });
      else { toast.success(`${driver.name} is in the project`, { id: t }); refresh(); }
      return;
    }

    // The same hardware reached more than one way — an Apple TV over its Companion link or
    // over an IR emitter. One product, and a question, because the answer changes the whole
    // setup that follows: the network flow pairs and shows a code on the television, the IR
    // flow asks which emitter port is pointed at the box.
    //
    // Only when they are reached *differently*. A Roku's two drivers are both `roku:ecp` on
    // 8060; what differs is whether the box has a screen, and its own setup flow reads that
    // off the device — so there is nothing to ask and asking would offer to disbelieve it.
    // Same test as the panel's, and for the same reason: see `reachedDifferently`.
    //
    // Not asked when Discovery sent this: something heard on the network was heard *as* one of
    // them, and asking would be offering to disbelieve what was just found. Not asked either
    // when a variant's own row was the thing dragged — that row *is* the answer.
    const ways = installed.filter((d) =>
      d.variant_of === driver!.driver_id && connectedDifferently(kinds(d), kinds(driver!)));
    if (ways.length > 0 && !found) {
      const chosen = await dialog.choose({
        title: `How is ${driver.product ?? driver.name} connected?`,
        description: "This changes the setup that follows.",
        // What differs between them, in words, because that is the whole question. The id is
        // the fallback rather than the answer: two rows both reading `Fixture Box` with
        // nothing under them is the dialog this replaced.
        options: [driver, ...ways].map((d) => ({
          id: d.driver_id,
          label: d.name,
          // Its own name for the connection when it has one — `Companion link` beats
          // `Over the network`, because the driver author knew what to call it.
          detail: (d.connections?.length === 1 && d.connections[0].name)
            || overWhat(kinds(d))
            || d.driver_id,
        })),
      });
      if (!chosen) return;
      driver = installed.find((d) => d.driver_id === chosen);
      if (!driver) {
        setErr(`${chosen} is not installed on this controller.`);
        return;
      }
    }

    if (driver.parent) {
      const parents = project.devices.filter((device) => device.driver_id === driver!.parent);
      if (parents.length === 0) {
        const bridge = project.drivers.find((candidate) => candidate.driver_id === driver!.parent);
        if (!bridge) {
          setErr(`${driver.name} needs ${driver.parent}, which is not installed.`);
          return;
        }
        setWizard({ driver: bridge, room: "", foundAt: found?.[1] });
        return;
      }
      if (parents.length > 1) {
        setErr(`${driver.name} has ${parents.length} possible ${driver.parent} parents. ` +
               "Open the right one and add its devices from there.");
        return;
      }
    }
    // A bridge is infrastructure, not furniture. It lives in a cupboard and serves the whole
    // house, so "which room" is a question with no true answer, and refusing to add one until
    // it is answered makes somebody invent a lie to get past the button. Its devices are placed
    // one at a time afterwards — usually by the hub itself, which knows its own rooms better
    // than a dropdown does.
    if (!room && !found && !driver.proxies.includes("bridge")) {
      setErr("Pick a room first.");
      return;
    }
    if (simulated) {
      const result = await api.addSimulatedDriver(driverId, room?.id);
      if (result.error) {
        toast.error(result.error);
        return;
      }
      toast.success(`Added simulated ${driver.name}`);
      refresh();
      return;
    }
    // Which way in, when the driver offers more than one. A Qolsys panel answers a security
    // protocol on one port and an automation protocol on another, and which of them a
    // particular panel offers is how a dealer configured it — nothing here can tell, and
    // guessing dials the wrong port for ever.
    //
    // Asked before the flow opens, like the variant question above it and for the same reason:
    // the answer decides which socket the setup talks over, so it cannot come afterwards.
    let connection: number | undefined;
    const declared = driver.connections ?? [];
    if (declared.length > 1) {
      const chosen = await dialog.choose({
        title: `How is ${driver.product ?? driver.name} connected?`,
        description: "This changes the setup that follows, and which port the controller opens.",
        options: declared.map((c) => ({
          id: String(c.id),
          label: c.name,
          detail: c.patched
            ? "Wired to a port on another device"
            : overWhat([c.kind]) || c.kind,
        })),
      });
      if (!chosen) return;
      connection = Number(chosen);
    }

    // Dropped onto a room, or added to the selected one. Either way the room is settled and
    // the wizard should not ask for it again on the last screen. With no room, the wizard's
    // last screen asks — and "Assign later" is one of the answers.
    setWizard({
      driver,
      room: room?.title ?? "",
      roomFixed: !!room,
      foundAt: found?.[1],
      connection,
    });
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

  /** Drop between two rows: put these devices there, and in that row's room if it differs.
   *
   *  Both halves of one gesture. Dragging a bulb from the Hall to sit between two Kitchen lights
   *  is obviously a move to the Kitchen; doing only the reorder would leave it drawn in the Hall
   *  in a position nobody can see, which reads as the drag having failed.
   *
   *  The order is the whole device list with the dragged ones lifted out and put back at the
   *  target, rather than just the room's — a device arriving from another room has no position
   *  in this room's list to reorder within. */
  async function placeDevices(ids: number[], target: number, edge: "before" | "after") {
    const into = roomOf(project, project.devices.find((d) => d.id === target)!);
    const moving = ids.filter((id) => {
      const device = project.devices.find((d) => d.id === id);
      return device && into && roomOf(project, device)?.id !== into.id;
    });
    // Order first. `moveDevices` refreshes, and reordering against a project the tree has
    // already redrawn from would be computing positions in the list somebody is looking at.
    const order = project.devices.map((d) => d.id).filter((id) => !ids.includes(id));
    const at = order.indexOf(target) + (edge === "after" ? 1 : 0);
    order.splice(at, 0, ...ids);
    const r = await api.reorder({ devices: order });
    if (r.error) { setErr(r.error); return; }
    if (moving.length) await moveDevices(moving, into!.title);
    else refresh();
  }

  /** Rooms in the order the house is walked, which is not the order they were added in. */
  async function placeRoom(room: number, target: number, edge: "before" | "after") {
    const order = project.rooms.map((r) => r.id).filter((id) => id !== room);
    const at = order.indexOf(target) + (edge === "after" ? 1 : 0);
    order.splice(at, 0, room);
    const r = await api.reorder({ rooms: order });
    if (r.error) setErr(r.error); else refresh();
  }

  /** Every device behind this one, at every level. What a cascading remove is about to take,
   *  which is the list somebody has to be shown before they agree to it. */
  function behind(device: Device): Device[] {
    const kids = project.devices.filter((d) => d.parent === device.id);
    return kids.flatMap((k) => [k, ...behind(k)]);
  }

  /** Remove one device, taking whatever lives behind it once that has been agreed to.
   *
   *  A bridge cannot go on its own — its children would be left with a parent id resolving to
   *  nothing — and the old answer was a menu item greyed out with no explanation and, in the
   *  properties pane, a browser `alert` saying to remove them first. Both left the person to
   *  work out what "them" meant and delete a dozen rows by hand. This says what goes and does it.
   */
  async function removeDevice(device: Device) {
    const kids = behind(device);
    if (kids.length && !await dialog.confirm({
      title: `Remove ${device.name} and the ${kids.length} device`
        + `${kids.length === 1 ? "" : "s"} behind it?`,
      description: kids.map((k) => k.name).join(", ")
        + ". They cannot stay without it — it is how they are reached.",
      confirmLabel: `Remove all ${kids.length + 1}`, danger: true,
    })) return;
    if (!kids.length && !await dialog.confirm({
      title: `Remove ${device.name}?`,
      description: "Its scenes and rules keep working without it; anything that was only "
        + "about this device goes with it.",
      confirmLabel: "Remove", danger: true,
    })) return;

    const r = await api.removeDevice(device.id, kids.length > 0);
    if (r.error) toast.error(`${device.name}: ${r.error}`);
    else toast.success(kids.length
      ? `Removed ${device.name} and ${kids.length} behind it`
      : `Removed ${device.name}`);
    if (sel.kind === "device" && sel.id === device.id) setSel({ kind: "project" });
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

  /** Plain click selects one. Shift extends from the last one clicked; ctrl/cmd adds or
   *  removes a single row without disturbing the rest. */
  function pickDevice(id: number, e: React.MouseEvent | React.KeyboardEvent) {
    setSel({ kind: "device", id });
    if (e.shiftKey && anchor !== null && anchor !== id) {
      const order = visibleDevices(project, { open, openBridges, expanded });
      const a = order.indexOf(anchor);
      const b = order.indexOf(id);
      if (a >= 0 && b >= 0) {
        const [lo, hi] = a < b ? [a, b] : [b, a];
        setMarked(new Set(order.slice(lo, hi + 1)));
        return;
      }
    }
    if (e.metaKey || e.ctrlKey) {
      setMarked(toggleIn(marked, id));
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
    // Anything behind a selected bridge that was not itself selected. It goes too — it cannot
    // stay — so it is named here rather than discovered afterwards.
    const alsoGoing = ids
      .flatMap((id) => {
        const device = project.devices.find((d) => d.id === id);
        return device ? behind(device) : [];
      })
      .filter((d) => !ids.includes(d.id));
    if (!await dialog.confirm({
      title: `Remove ${ids.length} devices?`,
      description: alsoGoing.length
        ? `${named.join(", ")}. Also, behind them: `
          + `${[...new Set(alsoGoing.map((d) => d.name))].join(", ")}.`
        : named.join(", "),
      confirmLabel: "Remove", danger: true,
    })) return;

    // Children first, and cascading: core refuses to remove a bridge while anything is still
    // behind it, so a selection holding a bridge and its bulbs only works in that order — and
    // one holding a bridge whose bulbs were *not* selected only works by taking them too, which
    // the confirmation above listed by name.
    const depth = (id: number) =>
      project.devices.find((d) => d.id === id)?.children.length ?? 0;
    const failed: string[] = [];
    for (const id of ids.sort((a, b) => depth(a) - depth(b))) {
      // Already gone, taken by a bridge earlier in the run.
      if (!project.devices.some((d) => d.id === id)) continue;
      const r = await api.removeDevice(id, true);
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
        // Fetching the driver again is how a device gets a fix. It is on the device rather
        // than tucked away in a driver list because that is where somebody is standing when
        // they notice their television has stopped switching inputs — and the driver a device
        // runs is a fact about that device.
        ...(driver
          ? [{ label: "Update driver", icon: <Download size={14} />,
               onSelect: () => updateDriver(driver) }]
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
        // Not disabled for a bridge any more. A greyed-out item explains nothing and leaves
        // the person to delete a dozen rows by hand; `removeDevice` names what goes and offers
        // to take it.
        { label: device.children.length > 0
            ? `Remove device and ${device.children.length} behind it`
            : "Remove device",
          icon: <Trash2 size={14} />, danger: true,
          onSelect: () => removeDevice(device) },
      ];
    }

    const driver = target.driver;
    return [
      { label: `Add ${driver.name}…`, icon: <Plus size={14} />, disabled: !!driver.parent,
        onSelect: () => addTo(driver.driver_id, selectedRoom) },
      { label: "Update driver", icon: <Download size={14} />,
        onSelect: () => updateDriver(driver) },
      { label: "Show in Drivers", icon: <Cpu size={14} />,
        onSelect: () => setPicked(driver.driver_id) },
    ];
  }

  /** Fetch this driver again from the catalog the controller follows.
   *
   *  The same call adding one from the registry makes — core verifies the digest before the
   *  file is written and validates the manifest against the proxy contracts before any of its
   *  code runs, so "update" is "install again" and needs no separate path. What it needs is to
   *  say which version arrived, because "Updated" on its own is indistinguishable from having
   *  refetched the build already installed.
   */
  async function updateDriver(driver: Driver) {
    const before = driver.version;
    const t = toast.loading(`Updating ${driver.name}…`);
    try {
      const r = await api.installFromRegistry(driver.driver_id);
      if (r.error) { toast.error(`${driver.name}: ${r.error}`, { id: t }); return; }
      const fresh = (await api.project()).drivers
        .find((d) => d.driver_id === driver.driver_id);
      const after = fresh?.version;
      toast.success(
        after && after !== before
          ? `${driver.name} ${before} → ${after}`
          : `${driver.name} is already ${before}`,
        { id: t },
      );
      refresh();
    } catch (e) {
      toast.error(String(e), { id: t });
    }
  }

  return (
    <Group className="composer" orientation="horizontal" {...layout}>
      {/* Collapsed to a rail rather than to nothing. A pane that vanishes needs a button
          somewhere to bring it back, and the only place always on screen is the middle one —
          where it sat on top of the breadcrumb. A rail is its own way back. */}
      <Panel id="tree" className="composer-pane" collapsible collapsedSize={27}
             defaultSize={288} minSize={190} maxSize={480} panelRef={tree}
             onResize={(size) => setTreeShut(size.inPixels < 40)}>
      {treeShut
        ? <button className="composer-rail" title="Show the system tree"
                  onClick={() => tree.current?.expand()}>
            <PanelLeftOpen size={13} /><span>System</span>
          </button>
        : <SystemTree project={project} sel={sel} marked={marked} expanded={expanded}
                  open={open} openBridges={openBridges}
                  onSelect={setSel} onPick={pickDevice}
                  onExpand={(id) => setExpanded(toggleIn(expanded, id))}
                  onToggleRoom={(id) => setOpen(toggleIn(open, id))}
                  onToggleBridges={() => setOpenBridges(!openBridges)}
                  onMenu={menu.show}
                  onDropDevices={moveDevices} onDropDriver={addTo}
                  onMoveDevices={placeDevices} onMoveRoom={placeRoom}
                  onDeleteMarked={removeMarked} onAddRoom={() => setNewRoom(true)}
                  onRepair={repair}
                  onHide={() => tree.current?.collapse()} />}
      </Panel>
      <Separator className="composer-grip" />

      {/* ---- properties ------------------------------------------------------------ */}
      <Panel id="properties" className="composer-pane" minSize={320}>
      <div className="panel">
        {err && <p className="err" style={{ padding: "10px 14px 0" }}>{err}</p>}
        {sel.kind === "room" && selectedRoom
          ? <RoomProperties room={selectedRoom} project={project} refresh={refresh}
                            onAddDriver={addTo}
                            onGone={() => setSel({ kind: "project" })} />
          : selectedDevice
            ? <DeviceProperties device={selectedDevice}
                                project={project} refresh={refresh}
                                room={selectedRoom}
                                onBrowse={(d, driver) =>
                                  setWizard({ driver, room: "", browse: d })}
                                onPair={(d, driver) =>
                                  setWizard({ driver, room: "", applyTo: d })}
                                onAddDriver={addTo}
                                onGone={() => setSel({ kind: "project" })}
                                onOpenDevice={(id) => setSel({ kind: "device", id })}
                                onRemove={() => removeDevice(selectedDevice)} />
            : <ProjectProperties project={project} refresh={refresh}
                                 tab={projectTab} onTab={setProjectTab} />}
      </div>
      </Panel>
      <Separator className="composer-grip" />

      {/* ---- items ----------------------------------------------------------------- */}
      <Panel id="items" className="composer-pane items" collapsible collapsedSize={27}
             defaultSize={288} minSize={210} maxSize={520} panelRef={items}
             onResize={(size) => setItemsShut(size.inPixels < 40)}>
      {itemsShut
        ? <div className="composer-rail">
            <button className="composer-rail-btn" title="Show items"
                    onClick={() => items.current?.expand()}>
              <PanelRightOpen size={13} /><span>Items</span>
            </button>
            <button className="composer-rail-btn" title="Show discovery"
                    onClick={() => { setRailDiscovery((n) => n + 1); items.current?.expand(); }}>
              <PanelRightOpen size={13} /><span>Discovery</span>
            </button>
          </div>
        : <div className="panel items">
        {/* Mirrored, not copied: the tree on the far left reads title-then-controls because
            its controls are on the inside edge, and this panel's are on the other one. Both
            put the button against the outside of the window and the title against the work. */}
        <div className="panel-head">
          <Tip text="Hide items">
            <button className="icon-btn" aria-label="Hide items"
                    onClick={() => items.current?.collapse()}>
              <PanelRightClose size={15} strokeWidth={2} />
            </button>
          </Tip>
          <span style={{ marginLeft: "auto" }} />
          <span className="panel-title">Items</span>
        </div>
        <ItemsBrowser project={project} picked={pickedDriver} setPicked={setPicked}
                      refresh={refresh} onMenu={menu.show}
                      showDiscovery={(showDiscovery ?? 0) + railDiscovery}
                      onPlus={(driverId) => addTo(driverId, selectedRoom)}
                      onAdd={async (driverId, foundAt) => {
                        // Read again when it is not in the copy this render is holding: a
                        // driver installed a moment ago from the Discovery row is on the
                        // controller before `refresh` has come back, and refusing then would
                        // mean "not installed" about the thing just installed.
                        //
                        // One read, no grace period. `installFromRegistry` waits for the
                        // install job now, so by here the controller is holding it or the
                        // press has already failed with a reason.
                        let driver = project.drivers.find((d) => d.driver_id === driverId);
                        if (!driver) {
                          driver = (await api.project()).drivers
                            .find((d) => d.driver_id === driverId);
                        }
                        // No room preselected: something just found on the network has not said
                        // where it lives, and the first room in the list is a guess dressed up
                        // as an answer.
                        if (driver) setWizard({ driver, room: "", foundAt });
                        else {
                          // Said out loud. A wizard that does not open is indistinguishable
                          // from a button that does nothing.
                          setErr(`${driverId} is not installed on this controller.`);
                          toast.error(`${driverId} did not load — its setup cannot open.`);
                        }
                      }}
                      onAdoptFound={async (s) => {
                        // No wizard: the driver that reported it already knows what it is, and
                        // core adopts it behind that same driver's device. No room either —
                        // whoever is holding the phone knows a bulb turned up on the hub, not
                        // which of the nine is the landing one. It waits in the tree unplaced.
                        const t = toast.loading("Adding…");
                        const r = await api.adoptFound(s.address);
                        if (r.error) toast.error(r.error, { id: t });
                        else { toast.success(`Added ${s.name}`, { id: t }); refresh(); }
                      }} />
        {/* Two rows, and the second is deliberately not a second Add. What is installed and
            which build is a different job from picking something to put in a room — it was a
            link on the tab strip, where it read as a third tab that behaved unlike the other
            two. Under the button, styled as the quieter thing it is. */}
        <div className="toolbar stack">
          <Tip text={selectedRoom ? "Add to the selected room"
                     : pickedIsBridge ? "A hub serves the whole house — its devices get their "
                                        + "rooms afterwards"
                     : "Select a room first"}>
            {/* A disabled button swallows pointer events and with them the tooltip, so the
                span is what the pointer actually reaches. */}
            <span style={{ width: "100%" }}>
              <button className="act primary" style={{ width: "100%" }}
                      disabled={!pickedDriver || (!selectedRoom && !pickedIsBridge)}
                      onClick={() => addTo(pickedDriver!, selectedRoom)}>
                {selectedRoom
                  ? `Add to ${selectedRoom.title}`
                 : pickedIsBridge
                   ? "Add — no room needed"
                 : "Select a room"}
              </button>
            </span>
          </Tip>
          <button className="act quiet" onClick={() => {
            setSel({ kind: "project" });
            setProjectTab("drivers");
          }}>
            <Cpu size={13} /> Manage drivers
          </button>
        </div>
      </div>}
      </Panel>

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
      {/* No dismiss-on-scrim. Setup is a conversation with hardware — a pairing code typed
          into a form, a link button pressed thirty seconds ago — and losing it to a stray
          click beside the dialog means starting the whole thing again. Escape and the close
          button are the ways out, and both are deliberate. */}
      {wizard && (
        <div className="scrim">
          <div className="modal" onMouseDown={(e) => e.stopPropagation()} role="dialog"
               aria-modal="true" aria-label={`Set up ${wizard.driver.name}`}>
            <div className="modal-head">
              <h2>{wizard.driver.name}</h2>
              <span className="sub">
                {wizard.browse !== undefined ? "add devices"
                  : wizard.applyTo !== undefined ? "pair again"
                  : `into ${wizard.room}`}
              </span>
              <button aria-label="Close" onClick={() => setWizard(null)}>✕</button>
            </div>
            <div className="modal-body">
              <SetupWizard key={`${wizard.driver.driver_id}:${wizard.browse ?? "new"}:${wizard.foundAt ?? ""}`}
                           driver={wizard.driver} room={wizard.room} project={project}
                           roomFixed={wizard.roomFixed} browseDevice={wizard.browse}
                           applyTo={wizard.applyTo} foundAt={wizard.foundAt}
                           connection={wizard.connection}
                           onDone={(browse) => {
                             refresh();
                             if (browse === undefined) setWizard(null);
                             else setWizard({ driver: wizard.driver, room: "", browse });
                           }}
                           onCancel={() => setWizard(null)} />
            </div>
          </div>
        </div>
      )}
    </Group>
  );
}
