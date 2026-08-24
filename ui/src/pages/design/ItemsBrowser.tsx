import { useCallback, useEffect, useMemo, useState } from "react";
import { Info, Plus } from "lucide-react";
import { api, type CatalogDriver, type Driver, type Project, type Sighting } from "../../api";
import { activate, toggleIn } from "../../lib/ui";
import { Tip, useDialog } from "../../components/Dialogs";
import { Tabs } from "../../components/Tabs";
import { classIcon, Twisty } from "../../components/icons";
import { driversOf, kindsOf, products, shelves, waysIn, type Kind, type Product }
  from "../../lib/items";
import { withoutPrefix } from "../../lib/vendors";
import { DiscoveryPanel } from "./Discovery";

/** One driver's row.
 *
 *  Three kinds sit on the same rails. A **product** is the thing somebody adds. A **variant**
 *  is the same hardware over a different wire — draggable in its own right, because an
 *  installer who already knows they are wiring an emitter should not have to answer a question
 *  about it. A **child** is neither: it arrives with its product, so it cannot be picked and
 *  has no Add. It is listed so that searching for "bulb" finds the bridge that has them.
 */
function DriverRow({ d, name, kinds, picked, setPicked, project, onMenu, child, twisty, kids,
                     depth, onPlus, about }: {
  d: CatalogDriver;
  /** What this row is called here, which is not always the driver's own name. */
  name: string;
  /** What to draw it as. More than one when a search has collapsed the shelves and the row
   *  stands for a product that is on several of them — see `MarkFor`. */
  kinds: Kind[];
  picked: string | null;
  setPicked: (id: string | null) => void;
  project: Project;
  onMenu: (e: React.MouseEvent, t: { kind: "driver"; driver: Driver }) => void;
  child?: boolean;
  twisty?: { open: boolean; toggle: () => void };
  kids?: number;
  /** How deep the row sits: under a shelf, and again under a product. */
  depth?: number;
  /** Add this one, exactly as the button at the foot of the panel does. */
  onPlus?: (driverId: string) => void;
  /** Extra lines for the About dialog, over the ones every row has. */
  about?: [string, string][];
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
        <MarkFor kinds={kinds} />
        <span className="tw-label">{name}</span>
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
              <button className="icon-btn" aria-label={`Add ${name}`}
                      onClick={(e) => { e.stopPropagation(); onPlus(d.driver_id); }}>
                <Plus size={14} strokeWidth={2} />
              </button>
            </Tip>
          )}
          <Tip text="What this driver is">
            <button className="icon-btn" aria-label={`About ${name}`}
                    onClick={(e) => {
                      e.stopPropagation();
                      info({
                        title: name,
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
                          ...(about ?? []),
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

/** What a row is, drawn.
 *
 *  One icon, unless the shelves are down. A search shows every product once, and a Roku is a
 *  television *and* a streamer — so it wears both marks with a slash between them, which is
 *  how the same box gets found by whoever is looking for either. On a shelf there is nothing
 *  to disambiguate: the heading has already said which one this is.
 */
function MarkFor({ kinds }: { kinds: Kind[] }) {
  return (
    <span className="tw-ic" title={kinds.map((k) => k.title).join(" / ")}>
      {kinds.map((k, i) => (
        <span key={k.kind}>
          {i > 0 && <i className="slash">/</i>}
          {classIcon(k.kind)}
        </span>
      ))}
    </span>
  );
}

/** The chips over the list. Any number can be on at once — see `matches`. */
type Filter = "used" | "registry" | "internal";

const FILTERS: { id: Filter; label: string }[] = [
  { id: "used", label: "In project" },
  { id: "registry", label: "Registry" },
  { id: "internal", label: "Internal" },
];

/** True when a product satisfies *any* chip that is on — union, not intersection.
 *
 *  Intersection reads better on paper and is wrong in the hand: somebody who ticks two filters
 *  plainly means "show me both".
 *
 *  `internal` is not in here, and deliberately. The other two narrow a list of things to buy;
 *  that one admits a different kind of thing to it — see where it is applied. */
function matches(p: Product, on: Set<Filter>): boolean {
  return (on.has("used") && p.devices > 0) || (on.has("registry") && p.remote);
}

export function ItemsBrowser({ project, picked, setPicked, onMenu, refresh, onAdd, onAdoptFound,
                               onPlus, showDiscovery }: {
  project: Project; picked: string | null; setPicked: (id: string | null) => void;
  onMenu: (e: React.MouseEvent, t: { kind: "driver"; driver: Driver }) => void;
  refresh: () => void;
  /** Start a driver's setup flow for something Discovery found. Owned by `SystemDesign`,
   *  which is where the wizard lives. */
  onAdd: (driverId: string, address?: string) => void;
  /** Adopt a find a driver reported rather than one heard on the network — passed straight
   *  through to the discovery list, which is where such a row appears. */
  onAdoptFound?: (s: Sighting) => void;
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
        product: d.product, kind: d.kind, variant_of: d.variant_of, runtime: d.runtime,
      })));
    }
  }, [project.drivers]);

  useEffect(() => { load(); }, [load]);

  // The filters combine rather than replace each other; a chip row where picking one drops the
  // last is a radio button wearing a chip's clothes.
  const [filters, setFilters] = useState<Set<Filter>>(new Set());
  const toggleFilter = (f: Filter) => setFilters((prev) => toggleIn(prev, f));

  // Products, not drivers. A Hue package is seven drivers and one thing to buy; an Apple TV is
  // two drivers and one thing to buy. See `lib/items`.
  const all = useMemo(() => products(catalog ?? []), [catalog]);

  const counts = useMemo(() => ({
    used: all.filter((p) => !p.internal && p.devices > 0).length,
    registry: all.filter((p) => !p.internal && p.remote).length,
    internal: all.filter((p) => p.internal).length,
  }), [all]);

  const needle = q.trim().toLowerCase();

  const shown = useMemo(() => all.filter((p) => {
    // Core's own — a light group, the voice endpoint — are not things anybody buys, and a
    // catalog that lists them beside Philips Hue is describing two different kinds of thing
    // in one list. Still reachable, because they are still drivers and somebody debugging a
    // house needs to see them.
    if (p.internal !== filters.has("internal")) return false;
    if (filters.size > 0 && !p.internal && !matches(p, filters)) return false;
    // The whole product, not just its lead: searching for "bulb" has to find the bridge that
    // brings them, and searching for "IR" has to find the Apple TV that can be reached that
    // way. A match anywhere shows the product; the row that matched is underneath it.
    return !needle || driversOf(p).some((d) =>
      `${p.name} ${d.name} ${d.manufacturer} ${d.proxies.join(" ")}`
        .toLowerCase().includes(needle));
  }), [all, needle, filters]);

  // Searching takes the shelves down.
  //
  // Somebody who typed "roku" has already said what they are looking for, and headings then
  // split three matches across two of them and show the Roku twice. Flat, each product is one
  // row wearing every mark it has — see `MarkFor` — which is the same information without the
  // furniture.
  const grouped = useMemo(() => (needle ? [] : shelves(shown)), [shown, needle]);

  // A Hue bulb is not a thing you add — it arrives with the bridge. Flat, the list said that
  // in gray text on nine rows; nested, the shape says it.
  const [open, setOpen] = useState<Set<string>>(new Set());
  const expandAll = q.trim().length > 0;
  const isOpen = (key: string) => expandAll || open.has(key);
  const toggle = (key: string) => setOpen((prev) => toggleIn(prev, key));

  return (
    <>
      {/* The link to the Drivers page used to sit here, on the tab strip, where it read as a
          third tab that behaved differently from the other two. It is a button under Add now —
          see the panel's toolbar. */}
      <Tabs className="panel-tabs" value={tab} onChange={setTab}
            tabs={[{ id: "items" as const, label: "Items" },
                   { id: "discovery" as const, label: "Discovery" }]} />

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
            <input placeholder="Search products" value={q}
                   onChange={(e) => setQ(e.target.value)} />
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
            {needle
              ? shown.map((p) => productRow(p, p.kinds))
              : grouped.map((shelf) => {
                const key = `shelf:${shelf.kind}`;
                // Shelves start open. There are a handful of them and the whole point is to
                // be able to see, without doing anything, that this house's lighting is two
                // products and its televisions are three.
                const open_ = !open.has(key);
                return (
                  <div key={key}>
                    <div className="tw-row shelf" role="treeitem" tabIndex={0}
                         aria-expanded={open_}
                         onKeyDown={(e) => activate(e, () => toggle(key))}
                         onClick={() => toggle(key)}>
                      <Twisty open={open_} />
                      <span className="tw-label">{shelf.title}</span>
                      <span className="tw-meta">{shelf.items.length}</span>
                    </div>
                    {/* Drawn as this shelf's kind, not as everything it is. Under `TVs`, a
                        Roku is a television; the heading has already said so. */}
                    {open_ && shelf.items.map((p) =>
                      productRow(p, p.kinds.filter((k) => k.kind === shelf.kind)))}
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

  /** One product, and underneath it the other ways in and whatever comes with it.
   *
   *  `marks` is what to draw it as here, which is not always everything it is: on a shelf it
   *  is that shelf's kind, and in a search it is all of them.
   */
  function productRow(p: Product, marks: Kind[]) {
    const shown = isOpen(p.lead.driver_id);
    const alternatives = waysIn(p);
    // What actually opens. Not every variant: a Roku's second driver is suppressed here (it is
    // the same box, on a second shelf) and a twisty over it would open onto nothing.
    const under = [...alternatives, ...p.children];
    return (
      <div key={p.lead.driver_id}>
        <DriverRow d={p.lead} name={p.name} kinds={marks} picked={picked} setPicked={setPicked}
                   project={project} onMenu={onMenu} onPlus={onPlus} depth={1}
                   twisty={under.length > 0
                     ? { open: shown, toggle: () => toggle(p.lead.driver_id) }
                     : undefined}
                   kids={p.children.length}
                   about={alternatives.length
                     ? [["Also reachable", alternatives.map((v) => v.name).join(", ")]]
                     : undefined} />
        {shown && alternatives.map((v) => (
          <DriverRow key={v.driver_id} d={v} kinds={kindsOf([v])}
                     name={withoutPrefix(v.name, p.name)} picked={picked} setPicked={setPicked}
                     project={project} onMenu={onMenu} onPlus={onPlus} depth={2}
                     about={[["Another way into", p.name]]} />
        ))}
        {shown && p.children.map((c) => (
          <DriverRow key={c.driver_id} d={c} kinds={kindsOf([c])}
                     name={withoutPrefix(c.name, p.name)} picked={picked} setPicked={setPicked}
                     project={project} onMenu={onMenu} child depth={2} />
        ))}
      </div>
    );
  }
}
