import { useCallback, useEffect, useMemo, useState } from "react";
import { ChevronDown, ChevronRight } from "lucide-react";
import { api, type CatalogDriver, type Driver, type Project } from "../../api";
import { activate, toggleIn } from "../../lib/ui";
import { Tip } from "../../components/Dialogs";
import { Tabs } from "../../components/Tabs";
import { DiscoveryPanel } from "./Discovery";

/** One driver in the catalogue: a top-level one, or a child that comes with its parent.
 *
 *  A child is not draggable and cannot be picked, because it is not something anybody adds —
 *  adding the bridge is what brings it. It is listed so that searching for "bulb" finds the
 *  bridge that has them. */
function DriverRow({ d, picked, setPicked, project, onMenu, child, nested, twisty, kids }: {
  d: CatalogDriver;
  picked: string | null;
  setPicked: (id: string | null) => void;
  project: Project;
  onMenu: (e: React.MouseEvent, t: { kind: "driver"; driver: Driver }) => void;
  child?: boolean;
  nested?: boolean;
  twisty?: { open: boolean; toggle: () => void };
  kids?: number;
}) {
  const remote = d.where === "remote";
  return (
    <Tip side="left"
         text={child ? `Comes with ${d.parent}`
               : remote ? "Drag onto a room — it will be fetched and added"
               : "Drag onto a room, or select and Add"}>
      <div className={"item" + (picked === d.driver_id ? " sel" : "")
                       + (child || nested ? " child" : "")}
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
              {twisty.open ? <ChevronDown size={13} strokeWidth={2} />
                           : <ChevronRight size={13} strokeWidth={2} />}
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

/** A visual folder, not a driver. Dummy sensors and switches are separate drivers because each
 * carries a different proxy contract, but presenting them as adjacent top-level rows makes that
 * implementation detail the catalogue's dominant feature. Children remain draggable drivers. */
function DriverGroupRow({ name, detail, open, toggle }: {
  name: string; detail: string; open: boolean; toggle: () => void;
}) {
  return (
    <div className="item" role="button" tabIndex={0} aria-expanded={open}
         onClick={toggle} onKeyDown={(event) => activate(event, toggle)}>
      <button className="item-tw" aria-label={open ? "Collapse" : "Expand"}
              aria-expanded={open}
              onClick={(event) => { event.stopPropagation(); toggle(); }}>
        {open ? "▾" : "▸"}
      </button>
      <div className="item-name">{name}</div>
      <div className="item-meta">{detail}</div>
    </div>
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

export function ItemsBrowser({ project, picked, setPicked, onMenu, refresh, onAdd }: {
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

  // The filters combine rather than replace each other: "in the project" and "dummy" together
  // is a real question — which of these fakes did I actually put in the house — and a chip row
  // where picking one drops the last is a radio button wearing a chip's clothes.
  const [filters, setFilters] = useState<Set<Filter>>(new Set());
  const toggleFilter = (f: Filter) => setFilters((prev) => toggleIn(prev, f));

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
    const dummies: CatalogDriver[] = [];
    const node = (d: CatalogDriver) => {
      let n = out.get(d.driver_id);
      if (!n) out.set(d.driver_id, (n = { driver: d, children: [] }));
      return n;
    };
    for (const d of shown) {
      if (d.origin === "dummy") {
        dummies.push(d);
        continue;
      }
      const parent = d.parent ? byId.get(d.parent) : undefined;
      // The parent is shown even when the search only matched the child — otherwise a hit
      // appears under nothing, or not at all.
      if (parent) node(parent).children.push(d); else node(d);
    }
    const drivers = [...out.values()].map((entry) => ({
      kind: "driver" as const, key: entry.driver.driver_id, ...entry,
    }));
    const groups = dummies.length > 0 ? [{
      kind: "group" as const,
      key: "dummy-items",
      name: "Dummy",
      children: dummies.sort((a, b) => a.name.localeCompare(b.name)),
    }] : [];
    return [...drivers, ...groups].sort((a, b) => {
      const aName = a.kind === "group" ? a.name : a.driver.name;
      const bName = b.kind === "group" ? b.name : b.driver.name;
      return aName.localeCompare(bName);
    });
  }, [shown, catalog]);


  return (
    <>
      <Tabs className="panel-tabs" value={tab} onChange={setTab}
            tabs={[{ id: "items" as const, label: "Items" },
                   { id: "discovery" as const, label: "Discovery" }]} />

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
            {tree.map((entry) => {
              const open = expandAll || openDrivers.has(entry.key);
              if (entry.kind === "group") {
                return (
                  <div key={entry.key}>
                    <DriverGroupRow name={entry.name}
                                    detail={`${entry.children.length} virtual item${entry.children.length === 1 ? "" : "s"}`}
                                    open={open}
                                    toggle={() => setOpenDrivers((prev) => toggleIn(prev, entry.key))} />
                    {open && entry.children.map((child) => (
                      <DriverRow key={child.driver_id} d={child} picked={picked}
                                 setPicked={setPicked} project={project} onMenu={onMenu} nested />
                    ))}
                  </div>
                );
              }
              const { driver: d, children } = entry;
              return (
                <div key={d.driver_id}>
                  <DriverRow d={d} picked={picked} setPicked={setPicked} project={project}
                             onMenu={onMenu}
                             twisty={children.length > 0
                               ? { open,
                                   toggle: () =>
                                     setOpenDrivers((prev) => toggleIn(prev, d.driver_id)) }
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
