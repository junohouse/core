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
  for (const scene of project.scenes) {
    for (const step of scene.steps) {
      if (step.command === "set_color") add(step.args.hue, step.args.sat);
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
 *  candlelight and 6500K as daylight, which is all a swatch has to do.
 *
 *  Then leant towards blue at the cool end, which is not the physics. 6500K is *the* white
 *  point: a blackbody curve renders it as white, and the top half of a picker painted honestly
 *  comes out as one flat cream nobody can aim at. Every lighting app draws cool white as light
 *  blue instead, because that is how a 6500K lamp reads in a room that has anything warmer in
 *  it, and because a picker has to show a difference where the light makes one. Below 4000K,
 *  untouched.
 */
export function cctToHex(kelvin: number): string {
  const t = Math.min(Math.max(kelvin, 1000), 10000) / 100;
  const ch = (v: number) => Math.round(Math.min(Math.max(v, 0), 255))
    .toString(16).padStart(2, "0");
  const r = t <= 66 ? 255 : 329.7 * Math.pow(t - 60, -0.1332);
  const g = t <= 66 ? 99.47 * Math.log(t) - 161.12 : 288.12 * Math.pow(t - 60, -0.0755);
  const b = t >= 66 ? 255 : t <= 19 ? 0 : 138.52 * Math.log(t - 10) - 305.04;
  const cool = Math.min(1, Math.max(0, (kelvin - 4000) / 4000)) * 0.8;
  const lean = (v: number, to: number) => v + (to - v) * cool;
  return `#${ch(lean(r, 168))}${ch(lean(g, 206))}${ch(lean(b, 255))}`;
}

/** Kelvin, reciprocated. Its own inverse, so it converts both ways.
 *
 *  Kelvin is not a scale anybody can pick along. Between 2700 and 3700 a bulb changes from
 *  candle to office; between 5500 and 6500 it hardly changes at all — so a picker laid out in
 *  kelvin gives a third of its width to the part where everything happens and the rest to a
 *  flat cream. Reciprocal megakelvin — mireds — is roughly perceptual, which is why the bridges
 *  speak it: Hue's own `ct` is in mireds, 153 to 500. Everything here is still kelvin at the
 *  edges, because that is what the contract, the driver and the person all say.
 */
export const mired = (n: number) => 1_000_000 / n;

/** The white range as a strip to drag along, warm on the left.
 *
 *  This is the whole of what a "kelvin picker" library would sell. iro.js is the only one that
 *  ships a real one, and it is a vanilla-JS canvas widget with its own lifecycle to keep in
 *  step with React state — forty kilobytes and an effect, for a gradient and a handle. A range
 *  input painted with `cctToHex` is the same control, and it arrives with the keyboard, the
 *  screen reader and the touch handling already right.
 *
 *  Sampled rather than interpolated between the two ends, because the curve is not linear: a
 *  straight blend from 2700 to 6500 goes through a grey that no bulb makes. Sampled evenly in
 *  mireds so that it matches the slider underneath it, which is laid out that way — the colour
 *  under the handle has to be the colour the handle is choosing.
 */
export function cctGradient(min: number, max: number, stops = 9, inset = 0): string {
  const [warm, cool] = [mired(min), mired(max)];
  const at = (i: number) => cctToHex(mired(warm + ((cool - warm) * i) / (stops - 1)));
  // `inset` holds the two ends flat over the first and last slice, for a picker whose handle
  // cannot reach the edge of what it is painted on — a round one, where the handle would hang
  // over the rim. Without it the rim shows temperatures the fitting cannot be sent.
  const pos = (i: number) => inset + ((100 - 2 * inset) * i) / (stops - 1);
  return `linear-gradient(90deg, ${
    Array.from({ length: stops }, (_, i) => `${at(i)} ${pos(i).toFixed(1)}%`).join(", ")})`;
}

/** The temperatures worth a swatch, kept to the ones this fitting can actually reach.
 *
 *  A tunable-white downlight that stops at 4000K should not be offered 6500: the swatch would
 *  send a temperature the driver clamps, and the light would settle somewhere the picker never
 *  showed. The ends are always offered — "as warm as it goes" is a thing people ask for. */
export function cctPresets(min: number, max: number): number[] {
  const inside = STOCK_CCT.filter((k) => k > min && k < max);
  // A Set because a fitting whose range ends on a stock temperature would otherwise draw that
  // swatch twice, and because a fixed-temperature one draws it once rather than as a pair.
  return [...new Set([min, ...inside, max])];
}

/** One per name below, so no two swatches in a row read the same. */
const STOCK_CCT = [2200, 2700, 3000, 4000, 5000, 6500];

/** What a temperature is called.
 *
 *  Nobody asks for 2700K. They ask for the warm one, and then want to know what it was so they
 *  can ask for it again — so the name leads and the number follows it, rather than a number
 *  with nothing to hang it on.
 *
 *  Plainly descriptive rather than the mood words a bridge's own app uses: those are that app's
 *  scene names, they mean different temperatures in different apps, and a house here is full of
 *  fittings from several. "Warm" is the same warm on all of them.
 */
export function cctName(kelvin: number): string {
  if (kelvin <= 2400) return "Candle";
  if (kelvin <= 2900) return "Warm";
  if (kelvin <= 3600) return "Soft";
  if (kelvin <= 4600) return "Neutral";
  if (kelvin <= 5600) return "Cool";
  return "Daylight";
}

/** One runnable check, over the things this file still owns.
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

  // The strip runs warm to cool across the fitting's own range, and its ends are that range —
  // a gradient that starts at some other temperature is a picker showing a colour it cannot
  // send.
  const strip = cctGradient(2700, 6500);
  const ends = strip.match(/#[0-9a-f]{6}/g) ?? [];
  if (ends[0] !== cctToHex(2700) || ends[ends.length - 1] !== cctToHex(6500)) {
    throw new Error(`gradient ends: ${strip}`);
  }
  // Inset holds those same ends flat over the rim of a round picker rather than painting past
  // what the fitting can be sent.
  const round = cctGradient(2700, 6500, 5, 12);
  if (!round.includes(`${cctToHex(2700)} 12.0%`) || !round.includes(`${cctToHex(6500)} 88.0%`)) {
    throw new Error(`gradient inset: ${round}`);
  }

  // Cool white is drawn blue rather than as the white the physics says, or the top half of a
  // picker is one flat cream. Warm is left alone.
  if (!(rgb(cctToHex(6500)).b > rgb(cctToHex(6500)).r)) {
    throw new Error(`cool end is not blue: ${cctToHex(6500)}`);
  }
  if (rgb(cctToHex(3000)).r !== 255 || rgb(cctToHex(3000)).b >= rgb(cctToHex(3000)).g) {
    throw new Error(`warm end was leant on: ${cctToHex(3000)}`);
  }

  // And it is laid out in mireds, so its middle stop is the temperature halfway *to look at*
  // rather than halfway in kelvin. Halfway between 2700 and 6500 is 3800-ish, not 4600: the
  // kelvin midpoint gave the flat cream half the panel and squeezed the whole warm end into
  // the first third.
  const middle = cctGradient(2700, 6500, 3).match(/#[0-9a-f]{6}/g)?.[1];
  if (middle !== cctToHex(mired((mired(2700) + mired(6500)) / 2))) {
    throw new Error(`gradient midpoint: ${middle}`);
  }
  if (mired(mired(2700)) !== 2700) throw new Error("mired does not invert itself");

  // Presets stay inside what the fitting can reach, ends included, and strictly ascending —
  // which also catches the duplicate a range ending on a stock temperature used to produce.
  for (const [min, max] of [[2700, 6500], [2700, 4000], [3000, 3000], [2000, 2200]]) {
    const ks = cctPresets(min, max);
    if (ks[0] !== min || ks[ks.length - 1] !== max) {
      throw new Error(`presets ${min}-${max}: ${ks.join()}`);
    }
    if (ks.some((k, i) => i > 0 && k <= ks[i - 1])) {
      throw new Error(`presets out of order ${min}-${max}: ${ks.join()}`);
    }
  }

  // The stock temperatures are one per name. Two swatches side by side both saying "Warm" is
  // two things to choose between with nothing to choose on.
  const names = STOCK_CCT.map(cctName);
  if (new Set(names).size !== names.length) {
    throw new Error(`names repeat: ${names.join()}`);
  }
  // And the names run warm to cool with the numbers, so the row reads in one direction.
  if (cctName(2000) !== "Candle" || cctName(2700) !== "Warm" || cctName(6500) !== "Daylight") {
    throw new Error(`names: ${[2000, 2700, 6500].map(cctName).join()}`);
  }

  return "colour ok";
}
