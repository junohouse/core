import type { CatalogDriver } from "../api";
import { sharedName } from "./vendors.ts";

/** One thing somebody can add to a house.
 *
 *  The catalog is a list of *drivers*, and that is not what an installer is looking for. A
 *  Philips Hue package is seven drivers — a bridge, a light, a motion sensor and four
 *  remotes — and it is one product. An Apple TV is two drivers, a native one over its
 *  Companion link and a `commands.toml` of IR codes, and it is one product reached two ways.
 *  Listed as drivers, the shelf reads as a warehouse: eleven equal rows where there are two
 *  things to buy, and a bridge icon on the row somebody was looking for a bulb under.
 */
export type Product = {
  /** The driver the product leads with — what `Add` acts on when there is no choice to make. */
  lead: CatalogDriver;
  name: string;
  /** What it is, as a device class. Decides the icon. */
  kind: string;
  /** Which shelf it sits on — the proxy contract's own category. */
  group: string;
  /** Other ways into the same hardware: network or IR, panel or panel-with-automation.
   *  Empty for almost everything. */
  variants: CatalogDriver[];
  /** Everything that arrives with it, at any depth. Not draggable — adding the bridge is
   *  what brings them. */
  children: CatalogDriver[];
  /** Devices in the project across the whole product. */
  devices: number;
  /** Nothing of it is on this controller yet. */
  remote: boolean;
  /** Core's own — a light group, a screen, the voice endpoint. Not something anybody buys. */
  internal: boolean;
};

/** The driver a row acts on: follow `variant_of`, then `parent`, until neither leads anywhere.
 *
 *  Both hops, and in that order. A variant of a bridge's child is not a shape anything ships
 *  today, but a chain that stops halfway files a driver under a product that is itself filed
 *  under another, and the row disappears. The `seen` guard is for a hand-edited manifest that
 *  points at itself through two others: a cycle here would hang the panel rather than show a
 *  wrong row, which is the worse of the two.
 */
function leadOf(
  d: CatalogDriver,
  byId: Map<string, CatalogDriver>,
  seen = new Set<string>(),
): CatalogDriver {
  if (seen.has(d.driver_id)) return d;
  seen.add(d.driver_id);
  const up = (d.variant_of ? byId.get(d.variant_of) : undefined)
    ?? (d.parent ? byId.get(d.parent) : undefined);
  return up ? leadOf(up, byId, seen) : d;
}

/** Every product in a catalog, in name order. */
export function products(catalog: CatalogDriver[]): Product[] {
  const byId = new Map(catalog.map((d) => [d.driver_id, d]));
  const under = new Map<string, CatalogDriver[]>();
  for (const d of catalog) {
    const lead = leadOf(d, byId);
    if (lead.driver_id === d.driver_id) continue;
    const list = under.get(lead.driver_id);
    if (list) list.push(d); else under.set(lead.driver_id, [d]);
  }

  return catalog
    .filter((d) => leadOf(d, byId).driver_id === d.driver_id)
    .map((lead) => {
      const rest = under.get(lead.driver_id) ?? [];
      // A variant is another way in; anything else came with the product.
      const variants = rest.filter((d) => d.variant_of);
      const children = rest.filter((d) => !d.variant_of);
      const all = [lead, ...variants, ...children];
      return {
        lead,
        // What the package says it is called, else what its drivers agree on — which for a
        // real family is the family: `Philips Hue Bridge` beside six `Philips Hue …` is
        // `Philips Hue`. The fallback is why most packages need not declare anything, and it
        // fails exactly where the names disagree, which is what `product` is for.
        name: lead.product || sharedName(all.map((d) => d.name)),
        kind: lead.kind || lead.proxies[0] || "",
        group: lead.group || "other",
        variants,
        children,
        devices: all.reduce((n, d) => n + d.devices, 0),
        remote: all.every((d) => d.where === "remote"),
        internal: lead.runtime === "builtin",
      };
    })
    .sort((a, b) => a.name.localeCompare(b.name));
}

/** Every driver a product is made of. What a search has to look through, and what `In
 *  project` has to count: a Hue bridge with no devices of its own still belongs in that list
 *  when nine of its bulbs are in the house. */
export function driversOf(p: Product): CatalogDriver[] {
  return [p.lead, ...p.variants, ...p.children];
}

/** The shelves, in the order an installer works down them, and what each is called.
 *
 *  The keys are the proxy contracts' own `category` — core reads it off the contract and
 *  sends it with each row, so a new proxy joins a shelf without this list changing. What is
 *  here is the *order* and the wording, which are a matter of the panel rather than of the
 *  contract: `av` is the contract's word and "Audio & Video" is the shelf's.
 */
const GROUPS: [string, string][] = [
  ["lighting", "Lighting"],
  ["av", "Audio & Video"],
  ["environment", "Climate & Sensors"],
  ["security", "Security"],
  ["interface", "Screens"],
  ["voice", "Voice"],
  ["connection", "Wiring"],
  ["system", "System"],
];

export type Shelf = { group: string; title: string; items: Product[] };

/** Products under their shelves, empty shelves dropped.
 *
 *  A category nothing declares is not a mistake worth a heading of its own, but it is worth
 *  showing: `Other` at the bottom is how a product with a kind this build does not recognise
 *  stays reachable instead of vanishing out of the list.
 */
export function byGroup(list: Product[]): Shelf[] {
  const known = new Set(GROUPS.map(([g]) => g));
  const shelves: Shelf[] = GROUPS.map(([group, title]) => ({
    group,
    title,
    items: list.filter((p) => p.group === group),
  }));
  const other = list.filter((p) => !known.has(p.group));
  if (other.length) shelves.push({ group: "other", title: "Other", items: other });
  return shelves.filter((s) => s.items.length > 0);
}
