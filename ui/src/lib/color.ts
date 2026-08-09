/** The two colour facts that are this project's rather than a picker library's.
 *
 *  Hue/saturation/RGB conversion belongs to `@uiw/color-convert`, which the pickers use — one
 *  implementation, with the corners already found. What is left here is the part no picker
 *  knows about: what a *kelvin* looks like, and which colours this house already uses.
 */
import type { Automation, Project } from "../api";

export type Hs = { hue: number; sat: number };

/** The colours this house already uses.
 *
 *  An installer setting the third keypad in a room is reaching for the same amber they chose
 *  for the first two, and picking it out of a wheel again gets it nearly-but-not-quite right.
 *  So the palette is the project's own: every colour a rule sends and every colour a light is
 *  currently showing, most-used first.
 */
export function projectColors(project: Project, automations: Automation[]): Hs[] {
  const seen = new Map<string, { hs: Hs; n: number }>();
  const add = (hue: unknown, sat: unknown) => {
    if (typeof hue !== "number" || typeof sat !== "number") return;
    // A wash of near-identical ambers is not a palette. Rounded to five degrees and five
    // percent, which is finer than anybody can tell apart on a wall.
    const hs = { hue: Math.round(hue / 5) * 5, sat: Math.round(sat / 5) * 5 };
    if (hs.sat === 0) return;
    const k = `${hs.hue}:${hs.sat}`;
    const at = seen.get(k);
    if (at) at.n += 1; else seen.set(k, { hs, n: 1 });
  };

  for (const a of automations) {
    for (const act of a.doc.action) {
      if (act.kind === "device" && act.command === "set_color") {
        add(act.args?.hue, act.args?.sat);
      }
    }
  }
  for (const d of project.devices) {
    for (const b of d.bindings) add(b.values?.hue, b.values?.sat);
  }

  return [...seen.values()].sort((a, b) => b.n - a.n).map((x) => x.hs);
}

/** Somewhere to start on a project that has no colours yet. Deliberately short and warm: the
 *  ones a house actually uses, not a rainbow. */
export const STOCK: Hs[] = [
  { hue: 30, sat: 60 },   // candle
  { hue: 40, sat: 35 },   // warm white
  { hue: 210, sat: 25 },  // cool
  { hue: 0, sat: 85 },    // red
  { hue: 30, sat: 95 },   // amber
  { hue: 120, sat: 70 },  // green
  { hue: 200, sat: 80 },  // cyan
  { hue: 260, sat: 70 },  // violet
  { hue: 320, sat: 70 },  // pink
];


/** Kelvin as something to paint. A rough blackbody curve — right enough that 2200K reads as
 *  candlelight and 6500K as daylight, which is all a swatch has to do. */
export function cctToHex(kelvin: number): string {
  const t = Math.min(Math.max(kelvin, 1000), 10000) / 100;
  const ch = (v: number) => Math.round(Math.min(Math.max(v, 0), 255))
    .toString(16).padStart(2, "0");
  const r = t <= 66 ? 255 : 329.7 * Math.pow(t - 60, -0.1332);
  const g = t <= 66 ? 99.47 * Math.log(t) - 161.12 : 288.12 * Math.pow(t - 60, -0.0755);
  const b = t >= 66 ? 255 : t <= 19 ? 0 : 138.52 * Math.log(t - 10) - 305.04;
  return `#${ch(r)}${ch(g)}${ch(b)}`;
}

/** One runnable check, over the two things this file still owns.
 *
 *     node --experimental-strip-types src/color.check.ts
 */
export function check() {
  const rgb = (hex: string) => {
    const n = parseInt(hex.slice(1), 16);
    return { r: (n >> 16) & 255, g: (n >> 8) & 255, b: n & 255 };
  };

  // Warm is warmer than cool: the red channel never rises with kelvin, the blue never falls.
  const warm = rgb(cctToHex(2200));
  const cool = rgb(cctToHex(6500));
  if (!(warm.b < cool.b && warm.r >= cool.r)) {
    throw new Error(`cct: ${JSON.stringify(warm)} vs ${JSON.stringify(cool)}`);
  }
  // And it stays inside the range whatever it is handed — a driver reporting 50000K should
  // not paint a swatch out of gamut.
  for (const k of [0, 1000, 2700, 6500, 50000]) {
    const c = rgb(cctToHex(k));
    if ([c.r, c.g, c.b].some((v) => v < 0 || v > 255 || Number.isNaN(v))) {
      throw new Error(`cct ${k}: ${JSON.stringify(c)}`);
    }
  }

  return "colour ok";
}
