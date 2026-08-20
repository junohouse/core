/** Grouping the driver catalog by who makes it.
 *
 *  A Hue bridge brings eleven drivers — a bridge, five kinds of bulb, three controls, a sensor —
 *  and they arrived as eleven rows between the Ecobee ones and the Lutron ones. The list read
 *  as a flat inventory of a warehouse rather than as the handful of *products* it actually is.
 *
 *  The vendor is the first segment of a driver id, which the registry's schema already
 *  guarantees exists: an id is `vendor.product`, and a bare one is refused. So the grouping is
 *  read off a thing that is enforced rather than guessed from names.
 */

/** The words the names agree on, which for one vendor's family is its product.
 *
 *  `Philips Hue Bridge` beside `Philips Hue Colour Bulb` is `Philips Hue`. Whole words, or two
 *  drivers called `Screen` and `Screenshot` would agree on a group called `Scr`.
 */
export function sharedName(names: string[]): string {
  if (names.length === 0) return "";
  let shared = names[0].split(/\s+/);
  for (const name of names.slice(1)) {
    const words = name.split(/\s+/);
    let i = 0;
    while (i < shared.length && i < words.length && shared[i] === words[i]) i++;
    shared = shared.slice(0, i);
  }
  // No agreement at all: the vendor segment is a worse label than one of the real names, but a
  // group of two unrelated names has to be called something, and the first is at least true of
  // one of them.
  return shared.length ? shared.join(" ") : names[0];
}

export type Grouped<T> = { vendor: string; label: string; entries: T[] };

/** One group per vendor that has more than one product, in name order.
 *
 *  A vendor with a single driver is left at the top level: a heading over one row is a level of
 *  nesting that hides something rather than organising it.
 */
export function byVendor<T>(
  entries: T[],
  idOf: (entry: T) => string,
  nameOf: (entry: T) => string,
): Grouped<T>[] {
  const groups = new Map<string, T[]>();
  for (const entry of entries) {
    const vendor = idOf(entry).split(".")[0] ?? "";
    const list = groups.get(vendor);
    if (list) list.push(entry); else groups.set(vendor, [entry]);
  }
  return [...groups.entries()]
    .map(([vendor, list]) => ({
      vendor,
      label: list.length > 1 ? sharedName(list.map(nameOf)) : nameOf(list[0]),
      entries: list,
    }))
    .sort((a, b) => a.label.localeCompare(b.label));
}

/** A driver's name with its group's heading taken off the front.
 *
 *  Under a heading reading `Philips Hue`, a row called `Philips Hue Colour Bulb` says the
 *  heading twice and then runs out of room for the two words that distinguish it — every child
 *  truncated to `Philips Hue Dimma…`. What is left is what the row is *for*.
 *
 *  Whole words, and never nothing: a driver whose name is exactly its group's keeps it, because
 *  a blank row is worse than a repeated one.
 */
export function withoutPrefix(name: string, prefix: string): string {
  if (!prefix || name === prefix) return name;
  const words = prefix.split(/\s+/);
  const parts = name.split(/\s+/);
  if (words.length >= parts.length) return name;
  for (let i = 0; i < words.length; i++) {
    if (parts[i] !== words[i]) return name;
  }
  return parts.slice(words.length).join(" ");
}
