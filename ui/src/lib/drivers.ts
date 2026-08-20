import type { Driver } from "../api";

/** Every driver that goes when this one does.
 *
 *  Two reasons, and core applies both — see `Runtime::removal_set`. A package is one file
 *  carrying a whole product line, and half a file cannot be deleted. And a driver that declares
 *  `parent` cannot be adopted without one, so leaving a bulb driver behind a removed bridge
 *  leaves a row in the catalog that can never become a device.
 *
 *  Worked out here as well as there so the confirmation can name them *before* anybody agrees
 *  to it. Kept in step by tests on both sides.
 */
export function goingWith(driver: Driver, all: Driver[]): Driver[] {
  const going = new Map<string, Driver>([[driver.driver_id, driver]]);
  if (driver.package) {
    for (const d of all) {
      if (d.package === driver.package) going.set(d.driver_id, d);
    }
  }
  // And whatever that orphans, and whatever *that* orphans.
  for (;;) {
    const orphans = all.filter((d) => !going.has(d.driver_id) && d.parent && going.has(d.parent));
    if (orphans.length === 0) return [...going.values()];
    for (const d of orphans) going.set(d.driver_id, d);
  }
}

/** Devices across everything that would go — the count that decides whether it can. */
export function inUse(driver: Driver, all: Driver[] | null): number {
  return goingWith(driver, all ?? []).reduce((n, d) => n + d.devices, 0);
}

/** "the light", "the light and the remote", "the light, the remote and the sensor". */
export function list(names: string[]): string {
  if (names.length <= 1) return names[0] ?? "";
  return `${names.slice(0, -1).join(", ")} and ${names[names.length - 1]}`;
}
