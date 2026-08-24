/** Naming a family of drivers, and stopping its members from repeating that name.
 *
 *  A package declares what it is called — see `DriverMeta::product` — and most do not need to,
 *  because the drivers in one already agree: `Philips Hue Bridge` beside six `Philips Hue …`
 *  rows agree on `Philips Hue`. That agreement is what `sharedName` finds and `withoutPrefix`
 *  removes.
 *
 *  It is a fallback, not the answer. Where the names genuinely disagree — a `TP-Link Account`
 *  shipping a `Tapo Dimmer Switch` — it produces one product's name for the whole family, which
 *  is why a package can say instead. See `lib/items`, which is what the Items list groups by
 *  now; `byVendor` below is the Drivers page's, where the subject really is who made a thing.
 */

/** The words the names agree on, which for one vendor's family is its product.
 *
 *  `Philips Hue Bridge` beside `Philips Hue Colour Bulb` is `Philips Hue`. Whole words, or two
 *  drivers called `Screen` and `Screenshot` would agree on a group called `Scr`.
 */
export function sharedName(names: string[]): string {
  const shared = agreedWords(names);
  // No agreement at all: the vendor segment is a worse label than one of the real names, but a
  // group of two unrelated names has to be called something, and the first is at least true of
  // one of them.
  return shared.length ? shared.join(" ") : (names[0] ?? "");
}

/** The leading words every name begins with. Empty when they agree on nothing. */
function agreedWords(names: string[]): string[] {
  if (names.length === 0) return [];
  let shared = names[0].split(/\s+/);
  for (const name of names.slice(1)) {
    const words = name.split(/\s+/);
    let i = 0;
    while (i < shared.length && i < words.length && shared[i] === words[i]) i++;
    shared = shared.slice(0, i);
  }
  return shared;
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
  // Every name the entry brings, not just its own: a Hue bridge arrives with ten devices
  // nested under it, and the family name is what all eleven agree on. Asking only the top-level
  // rows would give `Philips Hue Bridge` for a vendor whose one root is a bridge — the whole
  // row's name, which is the wrong thing to take off the front of the bulbs beneath it.
  namesOf: (entry: T) => string[],
): Grouped<T>[] {
  const groups = new Map<string, T[]>();
  for (const entry of entries) {
    const vendor = idOf(entry).split(".")[0] ?? "";
    const list = groups.get(vendor);
    if (list) list.push(entry); else groups.set(vendor, [entry]);
  }
  // A vendor whose products share no name is not a family, and grouping one is worse than not:
  // the heading has to be called something, so it borrows one product's name and files the rest
  // underneath it. `juno` is the case that made this obvious — a light group, a screen, a
  // microphone and a list of streaming apps, collapsed under whichever happened to sort first.
  // Philips Hue is a family and still groups, because eleven drivers really do all begin
  // "Philips Hue".
  for (const [vendor, list] of [...groups.entries()]) {
    if (list.length > 1 && agreedWords(list.flatMap(namesOf)).length === 0) {
      groups.delete(vendor);
      list.forEach((entry, i) => groups.set(`${vendor}\u0000${i}`, [entry]));
    }
  }
  return [...groups.entries()]
    .map(([vendor, list]) => ({
      vendor,
      // Always what the vendor's names agree on, even for a group of one: the label is both the
      // heading (when there is one) and the prefix its children should stop repeating, and for
      // a lone bridge those are different things — `Philips Hue Bridge` is the row, `Philips
      // Hue` is what the bulbs under it should not say again.
      label: sharedName(list.flatMap(namesOf)),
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
  const rest = parts.slice(words.length).join(" ");
  // What is left of `Apple TV (IR)` under a heading reading `Apple TV` is `(IR)`, and a row
  // labelled with a bracket is a parenthetical about a name that is no longer on screen. The
  // brackets were doing the work the heading now does.
  return /^\(.*\)$/.test(rest) ? rest.slice(1, -1) : rest;
}
