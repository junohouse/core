import { useMemo, useState } from "react";
import Wheel from "@uiw/react-color-wheel";
import ShadeSlider from "@uiw/react-color-shade-slider";
import EditableInputRGBA from "@uiw/react-color-editable-input-rgba";
import Swatch from "@uiw/react-color-swatch";
import { hsvaToHex, hexToHsva, type HsvaColor } from "@uiw/color-convert";
import type { Automation, Command, Project } from "../api";
import {
  cctGradient, cctName, cctPresets, cctToHex, mired, projectColors, STOCK, type Hs,
} from "../lib/color";

/** What a light is being told to become.
 *
 *  Three ways of saying it, because the trade uses all three and they are not interchangeable:
 *
 *    · **colour** — hue and saturation, picked off a wheel. What `set_color` takes.
 *    · **RGB** — the same colour, typed. Some people have the number written down.
 *    · **white** — a colour temperature in kelvin. A different command (`set_cct`) and a
 *      different thing: 2700K is not "orange at 40%", it is what a warm bulb *is*, and a
 *      tunable-white fitting has no hue to set at all.
 *
 *  The wheel, the shade slider, the RGB boxes and the swatch grid are `@uiw/react-color` —
 *  a picker is a solved problem with edge cases (pointer capture, wrap-around at 360°, the
 *  8-bit round trip) that are not worth rediscovering. The conversions are its own, so there
 *  is one implementation rather than two that disagree at the corners.
 *
 *  White is the exception: nothing in that library knows what a kelvin looks like, and the one
 *  library that does — iro.js — is a canvas widget with its own lifecycle to hold in step with
 *  React, which is a great deal of machinery for a gradient and a handle. It is a range input
 *  painted by `cctGradient`, so it drags, arrows, tabs and reads aloud like every other slider
 *  here. See `cctGradient` for the rest of that argument.
 *
 *  Which modes are offered follows the target, not the widget: `kelvin` is the range this
 *  fitting can actually reach, and its absence means there is no tunable white to offer. Both
 *  callers work this out from the command the device declares, so a fitting is never shown a
 *  tab that sends something its driver will refuse.
 */
export type Colour =
  | { mode: "hs"; hue: number; sat: number }
  | { mode: "cct"; kelvin: number };

export const asHs = (c: Colour): Hs =>
  c.mode === "hs" ? { hue: c.hue, sat: c.sat } : { hue: 30, sat: 20 };

/** Hue and saturation as the library's own colour, with value pinned: how bright the lamp is
 *  set is the level slider's business, not the colour's. */
const toHsva = (hs: Hs): HsvaColor => ({ h: hs.hue, s: hs.sat, v: 100, a: 1 });

export const colourHex = (c: Colour): string =>
  c.mode === "cct" ? cctToHex(c.kelvin) : hsvaToHex(toHsva(asHs(c)));

/** What a `set_cct` command says this fitting can reach.
 *
 *  Read off the command rather than assumed, because core resolves the contract's `cct_min` and
 *  `cct_max` per device: a downlight that stops at 4000K reports 4000 here, and offering it
 *  6500 would send a temperature its driver silently clamps — leaving the light somewhere the
 *  picker never showed. Undefined where there is no `set_cct` at all, which is what hides the
 *  White tab rather than drawing one that cannot be sent.
 */
export function kelvinRange(command?: Command) {
  const p = command?.params.find((x) => x.name === "kelvin");
  return p ? { min: p.min ?? 2000, max: p.max ?? 6500 } : undefined;
}

export function ColourField({ value, onChange, project, automations, kelvin, hue = true }: {
  value: Colour;
  onChange: (c: Colour) => void;
  project: Project;
  automations: Automation[];
  /** What this fitting's tunable white can reach. Absent means it has none. */
  kelvin?: { min: number; max: number };
  /** False for a tunable-white-only fitting: there is no hue on it to pick. */
  hue?: boolean;
}) {
  // Opens on white when that is what it holds, or when white is all this fitting has. A rule
  // carrying a kelvin that was retargeted onto a colour-only light opens on Colour instead:
  // there would be no tab to leave White by.
  const [mode, setMode] = useState<"hs" | "rgb" | "cct">(
    !hue || (value.mode === "cct" && !!kelvin) ? "cct" : "hs",
  );
  const hs = asHs(value);
  const hsva = toHsva(hs);
  const hex = colourHex(value);
  const range = kelvin ?? { min: 2000, max: 6500 };
  const clamp = (k: number) => Math.min(range.max, Math.max(range.min, k));
  // Where White opens when it has not been chosen yet: 2700K if this fitting reaches it, and
  // otherwise the nearest thing it does — a 4000-6500K downlight has no warm white to default to.
  const kelvinOf = (c: Colour) => clamp(c.mode === "cct" ? c.kelvin : 2700);

  const setHs = (c: HsvaColor) => onChange({ mode: "hs", hue: Math.round(c.h), sat: Math.round(c.s) });

  const swatches = useMemo(() => {
    const used = projectColors(project, automations);
    const key = (h: Hs) => `${h.hue}:${h.sat}`;
    const have = new Set(used.map(key));
    return [...used, ...STOCK.filter((s) => !have.has(key(s)))]
      .slice(0, 14)
      .map((s) => hsvaToHex(toHsva(s)));
  }, [project, automations]);

  return (
    <div className="colourfield">
      {/* One tab and there is nothing to choose between, so the row is not drawn at all. */}
      {hue && kelvin && (
        <Segmented value={mode} onChange={(m) => {
          setMode(m as typeof mode);
          // Switching to white is choosing a different command, so it takes a value with it.
          if (m === "cct" && value.mode !== "cct") onChange({ mode: "cct", kelvin: kelvinOf(value) });
          if (m !== "cct" && value.mode === "cct") onChange({ mode: "hs", hue: 30, sat: 60 });
        }} options={[
          { id: "hs", label: "Colour" },
          { id: "rgb", label: "RGB" },
          { id: "cct", label: "White" },
        ]} />
      )}
      {hue && !kelvin && (
        <Segmented value={mode} onChange={(m) => setMode(m as typeof mode)} options={[
          { id: "hs", label: "Colour" },
          { id: "rgb", label: "RGB" },
        ]} />
      )}

      {mode === "hs" && (
        <div className="colourfield-body">
          <Wheel color={hsva} width={150} height={150} onChange={(c) => setHs(c.hsva)} />
          <div className="colourfield-side">
            <span className="swatch big" style={{ background: hex }} aria-hidden />
            <span className="sub">hue {Math.round(hs.hue)}°</span>
            <span className="sub">sat {Math.round(hs.sat)}%</span>
          </div>
        </div>
      )}

      {mode === "rgb" && (
        <div className="colourfield-body">
          <span className="swatch big" style={{ background: hex }} aria-hidden />
          <EditableInputRGBA hsva={hsva} onChange={(c) => setHs(c.hsva)} />
        </div>
      )}

      {mode === "cct" && <Cct value={kelvinOf(value)} range={range}
                              onChange={(k) => onChange({ mode: "cct", kelvin: k })} />}

      {mode !== "cct" && (
        <>
          {/* Shade only tells the wheel how bright to *look*; the light's own brightness is
              the level command. Kept because a dark swatch is unreadable otherwise. */}
          <ShadeSlider hsva={hsva} onChange={(s) => setHs({ ...hsva, ...s })} />
          <Swatch colors={swatches} color={hex}
                  rectProps={{ style: { width: 22, height: 22, borderRadius: 6 } }}
                  onChange={(c: HsvaColor) => setHs(hexToHsva(hsvaToHex(c)))} />
        </>
      )}
    </div>
  );
}

/** The white picker: a panel of the whites this fitting can make, with a puck to drag across
 *  it, and the ones worth a name underneath.
 *
 *  Big and painted, in the shape the bridge apps have taught everybody, because nobody chooses
 *  3000K by its number — they choose the one that looks like the rest of the room, and then
 *  want to know what it was so they can ask for it again. So the name leads, the number follows
 *  it, and the puck carries the colour it is standing on.
 *
 *  It is still a range input under the paint. That is the whole trick: the panel is its track
 *  and the puck is its thumb, so dragging, clicking anywhere along it, the arrow keys, Home and
 *  End, touch, focus and "slider, 2700, minimum 2700, maximum 6500" all come free and correct.
 *  A div with pointer handlers would have been the same picture and none of that.
 */
function Cct({ value, range, onChange }: {
  value: number; range: { min: number; max: number }; onChange: (kelvin: number) => void;
}) {
  // The slider runs in mireds from the warm end, which is what makes the panel worth dragging
  // along — see `mired`. One mired a step is finer than anybody can see. Kelvin comes back
  // rounded to ten, because 3704K is a conversion artefact and 3700K is a temperature.
  const span = Math.max(1, Math.round(mired(range.min) - mired(range.max)));
  const at = (kelvin: number) => Math.round(mired(range.min) - mired(kelvin));
  const kelvinAt = (step: number) => Math.min(range.max, Math.max(range.min,
    Math.round(mired(mired(range.min) - step) / 10) * 10));

  return (
    <div className="cctfield">
      <div className="cct-read">
        <b>{cctName(value)}</b>
        <span className="sub">{value}K</span>
      </div>

      <input className="cct-panel" type="range" step={1} min={0} max={span} value={at(value)}
             aria-label="Colour temperature" aria-valuetext={`${cctName(value)}, ${value} kelvin`}
             style={{
               ["--cct" as string]: cctGradient(range.min, range.max),
               ["--k" as string]: cctToHex(value),
             }}
             onChange={(e) => onChange(kelvinAt(Number(e.target.value)))} />

      <div className="cctpresets">
        {cctPresets(range.min, range.max).map((k) => (
          <button key={k} type="button" className={"cctname" + (k === value ? " on" : "")}
                  aria-pressed={k === value} aria-label={`${cctName(k)}, ${k} kelvin`}
                  title={`${k}K`} onClick={() => onChange(k)}>
            <span className="swatch" style={{ background: cctToHex(k) }} aria-hidden />
            {cctName(k)}
          </button>
        ))}
      </div>
    </div>
  );
}

/** A row of choices, one of them on. What a dropdown was doing, without hiding the options —
 *  three or four fit in the width a select took, and nobody has to open anything. */
export function Segmented<T extends string>({ value, onChange, options, label }: {
  value: T;
  onChange: (v: T) => void;
  options: { id: T; label: string; hint?: string }[];
  label?: string;
}) {
  return (
    <div className="segmented" role="group" aria-label={label}>
      {options.map((o) => (
        <button key={o.id} type="button" className={value === o.id ? "on" : ""}
                aria-pressed={value === o.id} title={o.hint}
                onClick={() => onChange(o.id)}>
          {o.label}
        </button>
      ))}
    </div>
  );
}

/** Brightness: the slider to reach for, the box to type the 30 somebody was told to use. */
export function LevelField({ value, onChange }: {
  value: number; onChange: (level: number) => void;
}) {
  return (
    <div className="levelfield">
      <input type="range" min={1} max={100} value={value} aria-label="Level"
             onChange={(e) => onChange(Number(e.target.value))} />
      <input type="number" min={1} max={100} value={value} className="levelfield-n"
             aria-label="Level, percent"
             onChange={(e) => {
               const n = Number(e.target.value);
               if (Number.isFinite(n)) onChange(Math.min(100, Math.max(1, Math.round(n))));
             }} />
      <span className="sub">%</span>
    </div>
  );
}
