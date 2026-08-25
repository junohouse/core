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
/** A device class a product belongs to: what it is called, and which family of shelves it
 *  sorts under. Both come off the proxy contract, sent per row by core. */
export type Kind = { kind: string; title: string; group: string };

export type Product = {
  /** The driver the product leads with — what `Add` acts on when there is no choice to make. */
  lead: CatalogDriver;
  name: string;
  /** What it is, as a device class — one entry per shelf it belongs on.
   *
   *  Usually one. A Roku is two: `roku.player` is a streamer and `roku.tv` is a television
   *  with a streamer inside it, and they are one product, one download, one row — but a
   *  television is not a media player, and somebody looking for either has to find it. So it
   *  sits on both shelves, drawn as whichever that shelf is. */
  kinds: Kind[];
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
        // The lead's, and every variant's that differs. Only variants: a television that also
        // implements `media_player` is still one thing on one shelf — a Hisense is a set, not
        // a set and a streamer — so a driver's *other* proxies say nothing here.
        kinds: kindsOf([lead, ...variants]),
        variants,
        children,
        devices: all.reduce((n, d) => n + d.devices, 0),
        remote: all.every((d) => d.where === "remote"),
        // Where a driver said so, and the runtime otherwise. Shipping inside core is a fact
        // about how a driver arrives, not about what it is: a light group is plumbing and a
        // games console on an HDMI lead is the most-added device in a house, and both are
        // `builtin`. See `DriverDecl::internal`.
        internal: lead.internal ?? lead.runtime === "builtin",
      };
    })
    .sort((a, b) => a.name.localeCompare(b.name));
}

/** The distinct device classes a set of drivers leads with, in the order they were declared. */
export function kindsOf(drivers: CatalogDriver[]): Kind[] {
  const out: Kind[] = [];
  for (const d of drivers) {
    const kind = d.kind || d.proxies[0] || "";
    if (!kind || out.some((k) => k.kind === kind)) continue;
    // The contract's own title, and failing that the kind made readable — a build talking to a
    // newer core can meet a proxy it has no name for, and `security_partition` as a heading is
    // still better than nothing there.
    out.push({
      kind,
      title: d.title || kind.replace(/_/g, " ").replace(/^./, (c) => c.toUpperCase()),
      group: d.group || "other",
    });
  }
  return out;
}

/** Every driver a product is made of. What a search has to look through, and what `In
 *  project` has to count: a Hue bridge with no devices of its own still belongs in that list
 *  when nine of its bulbs are in the house. */
export function driversOf(p: Product): CatalogDriver[] {
  return [p.lead, ...p.variants, ...p.children];
}

/** Whether two drivers are connected differently.
 *
 *  The one test behind both halves of what a variant means. An Apple TV is a Companion socket
 *  or an IR emitter: only somebody standing in the room knows which, so both are offered and
 *  the answer decides which setup runs. A Roku is `roku:ecp` either way — what differs is
 *  whether the box has a screen, which its own setup flow reads off the device — so there is
 *  nothing to offer and nothing to ask.
 *
 *  Read off the `[[control]]` kinds each driver declares, which is the one place a manifest
 *  says how its hardware is reached.
 */
export function connectedDifferently(a?: string[], b?: string[]): boolean {
  return (a ?? []).join("+") !== (b ?? []).join("+");
}

/** The words for how something is connected, when they are worth reading.
 *
 *  A connection's kind is spelled the way the manifest is — `ir_out`, `network`, `mqtt` —
 *  which is right in a contract and wrong in front of somebody choosing between two of them.
 *  Only the kinds that read badly are here; an acronym is already what a person would say.
 */
const OVER: Record<string, string> = {
  network: "the network",
  ir_out: "an IR emitter",
  relay: "a relay",
  contact: "a contact closure",
  serial: "a serial port",
  serial_port: "a serial port",
  zigbee: "the mesh",
};

/** `Over the network`, `Over an IR emitter`. Empty when the driver declares nothing — a child
 *  of a bridge is reached through whatever its parent holds, which is not this row's business. */
export function overWhat(kinds?: string[]): string {
  if (!kinds?.length) return "";
  return `Over ${kinds.map((k) => OVER[k] ?? k.toUpperCase()).join(" and ")}`;
}

/** The other ways into the same hardware.
 *
 *  Not every variant. One reached the same way as the lead is the same box seen from the other
 *  side, and giving it a row of its own would offer somebody a second thing to add that adds
 *  the first. It appears as a second *shelf* instead — see `Product.kinds`.
 */
export function waysIn(p: Product): CatalogDriver[] {
  return p.variants.filter((v) => connectedDifferently(v.connections, p.lead.connections));
}

/** The families of shelves, in the order an installer works down them.
 *
 *  The keys are the proxy contracts' own `category`, so a new proxy joins a family without
 *  this list changing. What is here is only the order — which is a matter of the panel rather
 *  than of the contract. A shelf is one *kind* inside a family, because a television and a
 *  streamer are both `av` and are not the same thing to go looking for.
 */
const FAMILIES = ["lighting", "av", "environment", "security", "interface", "voice",
                  "connection", "system"];

/** Shelf names that read badly as a plural of the contract's own title. Short on purpose:
 *  anything not here is the title with an `s` on it, which is right for almost all of them. */
const NAMED: Record<string, string> = {
  media_output: "Speakers",
  security_partition: "Security Panels",
  weather: "Weather",
};

/** `TV` → `TVs`, `Switch` → `Switches`. */
function plural(word: string): string {
  return /(?:s|x|ch|sh)$/i.test(word) ? `${word}es` : `${word}s`;
}

export type Shelf = { kind: string; title: string; items: Product[] };

/** Products under their shelves, empty shelves dropped.
 *
 *  A product with two kinds appears on both, which is the point: one Roku, found by whoever
 *  is looking for a television and by whoever is looking for a streamer.
 */
export function shelves(list: Product[]): Shelf[] {
  const out = new Map<string, Shelf>();
  const rank = new Map<string, number>();
  for (const p of list) {
    for (const k of p.kinds) {
      let shelf = out.get(k.kind);
      if (!shelf) {
        out.set(k.kind, (shelf = {
          kind: k.kind,
          title: NAMED[k.kind] ?? plural(k.title),
          items: [],
        }));
        // A family this build does not know sorts last rather than first, which is where an
        // unrecognised thing belongs.
        const family = FAMILIES.indexOf(k.group);
        rank.set(k.kind, family < 0 ? FAMILIES.length : family);
      }
      shelf.items.push(p);
    }
  }
  return [...out.values()].sort((a, b) =>
    (rank.get(a.kind)! - rank.get(b.kind)!) || a.title.localeCompare(b.title));
}
