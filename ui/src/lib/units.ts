/**
 * Metres in, whichever unit you think in out.
 *
 * Everything stored anywhere — the drawing, the arrangement, the canvas, core's document — is in
 * **metres**. One canonical unit with a display layer over it is the only version of this that
 * stays correct; the alternative is two sets of numbers that agree until somebody rounds one.
 *
 * ponytail: third small port out of webui, after `plan.ts`. This is `webui/src/units.ts`, which
 * was written for the drawing board that used to live there and has been dead code since it was
 * deleted. Two repositories, no package between them — same ceiling and same upgrade path as
 * `plan.ts`. It is forty lines and none of it can drift silently: a wrong conversion is visible
 * in the first field anybody types into.
 *
 * One rename on the way across. webui exports this module's step rounding as `snap`, and
 * `lib/snap.ts` in this app exports a `snap` that does something else entirely — inference while
 * drawing. Two imports called `snap` in the same file is a bug waiting for somebody in a hurry,
 * so the rounding is `toStep` here. It reads better beside `toMetres`/`fromMetres` anyway.
 */

export type Unit = "metric" | "imperial";

export const FEET_PER_METRE = 3.280839895013123;
export const M_PER_FT = 0.3048;

const STORAGE_KEY = "juno.units.v1";

/** Metric by default: it is what floorplans are drawn in nearly everywhere. Which unit somebody
 *  reads in is a preference of the machine they are drawing on, not a fact about the house, so
 *  it stays here rather than going in the project document. */
export function loadUnit(): Unit {
  try {
    return localStorage.getItem(STORAGE_KEY) === "imperial" ? "imperial" : "metric";
  } catch {
    return "metric";
  }
}

export function saveUnit(unit: Unit) {
  try {
    localStorage.setItem(STORAGE_KEY, unit);
  } catch {
    /* private browsing; the choice just won't survive a reload */
  }
}

/**
 * What drawing snaps to, in metres.
 *
 * 5 cm and 6 inches. Both are about the smallest step that is still meaningful for a wall you
 * have to build, and coarse enough that two rooms drawn side by side actually meet.
 */
export const step = (unit: Unit) => (unit === "metric" ? 0.05 : 0.5 * M_PER_FT);

/** A length rounded to the drawing's step. webui calls this `snap`; see the header. */
export const toStep = (metres: number, unit: Unit) => {
  const s = step(unit);
  return Math.round(metres / s) * s;
};

/* ------------------------------------------------------------------ showing a length */

/**
 * A length, the way the reference plans write it: centimetres, or feet and inches.
 *
 * Centimetres rather than metres because that is what dimension chains on an architectural
 * drawing carry — `400`, not `4.00 m` — and it keeps every number on the plan an integer.
 */
export function length(metres: number, unit: Unit): string {
  if (unit === "metric") return `${Math.round(metres * 100)}`;
  const totalInches = Math.round((metres * FEET_PER_METRE * 12) / 0.5) * 0.5;
  const feet = Math.floor(totalInches / 12);
  const inches = totalInches - feet * 12;
  if (inches === 0) return `${feet}'`;
  // A half inch is the finest thing the imperial snap can produce, so it is the finest thing
  // worth printing.
  const shown = Number.isInteger(inches) ? `${inches}` : `${Math.floor(inches)}½`;
  return `${feet}'${shown}"`;
}

/** The unit the numbers on the plan are in, for a caption or a field suffix. */
export const lengthUnit = (unit: Unit) => (unit === "metric" ? "cm" : "ft in");

/** An area, with its unit — the number in the middle of a room. */
export function area(squareMetres: number, unit: Unit): string {
  if (unit === "metric") return `${squareMetres.toFixed(2)} m²`;
  return `${(squareMetres * FEET_PER_METRE * FEET_PER_METRE).toFixed(1)} ft²`;
}

/* ------------------------------------------------------------------ typing a length */

/** What a number in an input box means, in metres. */
export const toMetres = (value: number, unit: Unit) =>
  unit === "metric" ? value / 100 : value * M_PER_FT;

/** What to put in an input box for a length, in that box's own unit. */
export const fromMetres = (metres: number, unit: Unit) =>
  unit === "metric" ? Math.round(metres * 100) : Math.round(metres * FEET_PER_METRE * 100) / 100;

/** The unit a plain input box is typed in — centimetres, or feet. */
export const inputUnit = (unit: Unit) => (unit === "metric" ? "cm" : "ft");
