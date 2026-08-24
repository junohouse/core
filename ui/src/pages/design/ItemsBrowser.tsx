import { useCallback, useEffect, useMemo, useState } from "react";
import { Cpu, Info, Plus } from "lucide-react";
import { api, type CatalogDriver, type Driver, type Project, type Sighting } from "../../api";
import { activate, toggleIn } from "../../lib/ui";
import { Tip, useDialog } from "../../components/Dialogs";
import { Tabs } from "../../components/Tabs";
import { classIcon, Twisty } from "../../components/icons";
import { byVendor, withoutPrefix } from "../../lib/vendors";
import { DiscoveryPanel } from "./Discovery";

/** One driver in the catalog: a top-level one, or a child that comes with its parent.
 *
 *  A child is not draggable and cannot be picked, because it is not something anybody adds —
 *  adding the bridge is what brings it. It is listed so that searching for "bulb" finds the
 *  bridge that has them. */
function DriverRow({ d, picked, setPicked, project, onMenu, child, twisty, kids, depth, under,
                     onPlus }: {
  d: CatalogDriver;
  picked: string | null;
  setPicked: (id: string | null) => void;
  project: Project;
  onMenu: (e: React.MouseEvent, t: { kind: "driver"; driver: Driver }) => void;
  child?: boolean;
  twisty?: { open: boolean; toggle: () => void };
  kids?: number;
  /** How deep the row sits: inside a vendor group, and again under a parent driver. */
  depth?: number;
  /** The group's heading, taken off the front of the name — see `withoutPrefix`. */
  under?: string;
  /** Add this one, exactly as the button at the foot of the panel does. */
  onPlus?: (driverId: string) => void;
}) {
  const remote = d.where === "remote";
  const { info } = useDialog();
  return (
    <Tip side="left"
         text={child ? `Comes with ${d.parent}`
               : remote ? "Drag onto a room — it will be fetched and added"
               : "Drag onto a room, or select and Add"}>
      {/* The project's tree rows, and Discovery's. This list is the same question asked of a
          catalog instead of a network, and it was a third kind of row with its own metadata
          column and its own switch. */}
      <div className={"tw-row" + (picked === d.driver_id ? " sel" : "")}
           style={{ paddingLeft: (depth ?? 0) * 16 }}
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
          ? <Twisty open={twisty.open}
                    onToggle={(e) => { e.stopPropagation(); twisty.toggle(); }} />
          : <Twisty />}
        {/* What it is, from the contract it declares — the same icon the tree will draw once
            it has been added. It used to be a list of proxy names in a right-hand column,
            which is a word for a thing that has a picture. */}
        <span className="tw-ic">{classIcon(d.proxies[0] ?? "")}</span>
        <span className="tw-label">{withoutPrefix(d.name, under ?? "")}</span>
        {/* One dot, not a word. Whether this is already here is worth knowing at a glance and
            not worth a label on every row. */}
        {!child && <i className={"dot " + (remote ? "far" : "near")}
                      aria-label={remote ? "in the registry" : "installed"} />}
        {d.devices > 0 && <span className="tw-meta">{d.devices}</span>}

        <span className="tw-acts">
          {/* Same as Discovery: a child row has nothing to add, and Info still lines up. */}
          {!(!child && onPlus) && <span className="tw-slot" aria-hidden />}
          {!child && onPlus && (
            <Tip text={remote ? "Fetch and add to the selected room" : "Add to the selected room"}>
              <button className="icon-btn" aria-label={`Add ${d.name}`}
                      onClick={(e) => { e.stopPropagation(); onPlus(d.driver_id); }}>
                <Plus size={14} strokeWidth={2} />
              </button>
            </Tip>
          )}
          <Tip text="What this driver is">
            <button className="icon-btn" aria-label={`About ${d.name}`}
                    onClick={(e) => {
                      e.stopPropagation();
                      info({
                        title: d.name,
                        summary: remote
                          ? `In the registry — adding it fetches ${d.driver_id}.`
                          : `Installed${d.devices ? ` · ${d.devices} in the project` : ""}.`,
                        rows: [
                          ["Id", d.driver_id],
                          ["Manufacturer", d.manufacturer],
                          ["Version", d.version],
                          ["Provides", d.proxies.join(", ") || "—"],
                          ...(d.parent ? [["Behind", d.parent] as [string, string]] : []),
                          ...(kids ? [["Comes with", `${kids}`] as [string, string]] : []),
                        ],
                      });
                    }}>
              <Info size={14} strokeWidth={2} />
            </button>
          </Tip>
        </span>
      </div>
    </Tip>
  );
}

/** The chips over the driver list. Any number can be on at once — see `matches`. */
type Filter = "used" | "registry";

const FILTERS: { id: Filter; label: string }[] = [
  { id: "used", label: "In project" },
  { id: "registry", label: "Registry" },
];

/** True when a driver satisfies *any* chip that is on — union, not intersection.
 *
 *  Intersection reads better on paper and is wrong in the hand: somebody who ticks two filters
 *  plainly means "show me both". */
function matches(d: CatalogDriver, on: Set<Filter>): boolean {
  return (on.has("used") && d.devices > 0)
    || (on.has("registry") && d.where === "remote");
}

export function ItemsBrowser({ project, picked, setPicked, onMenu, refresh, onAdd, onAdoptFound,
                               onPlus, showDiscovery, onManageDrivers }: {
  project: Project; picked: string | null; setPicked: (id: string | null) => void;
  onMenu: (e: React.MouseEvent, t: { kind: "driver"; driver: Driver }) => void;
  refresh: () => void;
  /** Start a driver's setup flow for something Discovery found. Owned by `SystemDesign`,
   *  which is where the wizard lives. */
  onAdd: (driverId: string, address?: string) => void;
  /** Adopt a find a driver reported rather than one heard on the network — passed straight
   *  through to the discovery list, which is where such a row appears. */
  onAdoptFound?: (s: Sighting) => void;
  /** Select the project and open its Drivers tab. */
  onManageDrivers: () => void;
  /** Add a driver straight from its row — the same thing the panel's Add button does. */
  onPlus: (driverId: string) => void;
  /** Bumped when somebody pressed Show on a notification about something on the network. */
  showDiscovery?: number;
}) {
  const [tab, setTab] = useState<"items" | "discovery">("items");

  // Not on mount: this panel is mounted the whole time System Design is open, so only a
  // change means somebody just asked.
  useEffect(() => {
    if (showDiscovery) setTab("discovery");
  }, [showDiscovery]);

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
  // for "Roku" wants to find it whether or not this controller has it yet. Listing and
  // installing must both follow the controller's configured channel.
  const load = useCallback(async () => {
    try {
      setCatalog((await api.catalog()).drivers);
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

  // The filters combine rather than replace each other; a chip row where picking one drops the
  // last is a radio button wearing a chip's clothes.
  const [filters, setFilters] = useState<Set<Filter>>(new Set());
  const toggleFilter = (f: Filter) => setFilters((prev) => toggleIn(prev, f));

  const counts = useMemo(() => {
    const all = catalog ?? [];
    return {
      used: all.filter((d) => d.devices > 0).length,
      registry: all.filter((d) => d.where === "remote").length,
    };
  }, [catalog]);

  const shown = useMemo(() => {
    const needle = q.trim().toLowerCase();
    return (catalog ?? []).filter((d) => {
      if (filters.size > 0 && !matches(d, filters)) return false;
      return !needle
        || `${d.name} ${d.manufacturer} ${d.proxies.join(" ")}`.toLowerCase().includes(needle);
    });
  }, [catalog, q, filters]);

  // A Hue bulb is not a thing you add — it arrives with the bridge. Flat, the list said that
  // in gray text on nine rows; nested, the shape says it. A driver whose parent is not in the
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
    const entries = [...out.values()]
      .map((entry) => ({ key: entry.driver.driver_id, ...entry }))
      .sort((a, b) => a.driver.name.localeCompare(b.driver.name));
    // One row per vendor rather than per driver. A Hue bridge brings eleven of them, and they
    // sat between the Ecobee ones and the Lutron ones as eleven equal rows — a flat inventory
    // where the list is really a handful of products.
    return byVendor(
      entries,
      (e) => e.driver.driver_id,
      (e) => [e.driver.name, ...e.children.map((c) => c.name)],
    );
  }, [shown, catalog]);


  return (
    <>
      <Tabs className="panel-tabs" value={tab} onChange={setTab}
            tabs={[{ id: "items" as const, label: "Items" },
                   { id: "discovery" as const, label: "Discovery" }]}>
        {/* This list is what a house *could* have; what it already has, and which build, is
            the Project's Drivers tab. Same subject from the other end, two panels away, and
            with no link nothing here said the other existed. */}
        <button className="panel-tabs-link" onClick={onManageDrivers}>
          <Cpu size={12} /> Manage drivers
        </button>
      </Tabs>

      {tab === "discovery" ? (
        <DiscoveryPanel
          refresh={() => { refresh(); load(); }}
          onAdd={onAdd}
          onAdoptFound={onAdoptFound}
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
            {tree.map((group) => {
              // A vendor with one product is left where it is: a heading over a single row is
              // a level of nesting that hides something rather than organising it.
              // One product: no heading, and the row keeps its whole name because nothing
              // above it is saying half of it. Its children still lose the family prefix.
              if (group.entries.length === 1) {
                return driverRow(group.entries[0], 0, undefined, group.label);
              }
              const open = expandAll || openDrivers.has(`vendor:${group.vendor}`);
              return (
                <div key={`vendor:${group.vendor}`}>
                  <div className="tw-row" role="treeitem" tabIndex={0} aria-expanded={open}
                       onKeyDown={(e) => activate(e, () =>
                         setOpenDrivers((prev) => toggleIn(prev, `vendor:${group.vendor}`)))}
                       onClick={() =>
                         setOpenDrivers((prev) => toggleIn(prev, `vendor:${group.vendor}`))}>
                    <Twisty open={open} />
                    <span className="tw-ic">
                      {classIcon(group.entries[0].driver.proxies[0] ?? "")}
                    </span>
                    <span className="tw-label">{group.label}</span>
                    <span className="tw-meta">{group.entries.length}</span>
                  </div>
                  {open && group.entries.map((entry) =>
                    driverRow(entry, 1, group.label, group.label))}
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

  /** One driver and whatever comes with it, at `depth` inside its vendor's group. */
  /** `under` is the heading this row sits beneath, if any; `family` is the product name its
   *  children sit beneath, which is the heading when there is one and this row's own name when
   *  it is the root — a bridge at the top level still says "Philips Hue" for the bulbs under
   *  it, and they should not repeat it. */
  function driverRow(
    entry: { key: string; driver: CatalogDriver; children: CatalogDriver[] },
    depth: number,
    under?: string,
    family?: string,
  ) {
              const open = expandAll || openDrivers.has(entry.key);
              const { driver: d, children } = entry;
              return (
                <div key={d.driver_id}>
                  <DriverRow d={d} picked={picked} setPicked={setPicked} project={project}
                             onMenu={onMenu} onPlus={onPlus} depth={depth} under={under}
                             twisty={children.length > 0
                               ? { open,
                                   toggle: () =>
                                     setOpenDrivers((prev) => toggleIn(prev, d.driver_id)) }
                               : undefined}
                             kids={children.length} />
                  {open && children.map((c) => (
                    <DriverRow key={c.driver_id} d={c} picked={picked} setPicked={setPicked}
                               project={project} onMenu={onMenu} child depth={depth + 1}
                               under={family ?? under} />
                  ))}
                </div>
              );
  }
}
