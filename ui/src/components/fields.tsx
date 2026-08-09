import { useMemo, useState } from "react";
import Wheel from "@uiw/react-color-wheel";
import ShadeSlider from "@uiw/react-color-shade-slider";
import EditableInputRGBA from "@uiw/react-color-editable-input-rgba";
import Swatch from "@uiw/react-color-swatch";
import { hsvaToHex, hexToHsva, type HsvaColor } from "@uiw/color-convert";
import type { Automation, Project } from "../api";
import { cctToHex, projectColors, STOCK, type Hs } from "../lib/color";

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

export function ColourField({ value, onChange, project, automations }: {
  value: Colour;
  onChange: (c: Colour) => void;
  project: Project;
  automations: Automation[];
}) {
  const [mode, setMode] = useState<"hs" | "rgb" | "cct">(value.mode === "cct" ? "cct" : "hs");
  const hs = asHs(value);
  const hsva = toHsva(hs);
  const hex = colourHex(value);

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
      <Segmented value={mode} onChange={(m) => {
        setMode(m as typeof mode);
        // Switching to white is choosing a different command, so it takes a value with it.
        if (m === "cct" && value.mode !== "cct") onChange({ mode: "cct", kelvin: 2700 });
        if (m !== "cct" && value.mode === "cct") onChange({ mode: "hs", hue: 30, sat: 60 });
      }} options={[
        { id: "hs", label: "Colour" },
        { id: "rgb", label: "RGB" },
        { id: "cct", label: "White" },
      ]} />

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

      {mode === "cct" && (
        <div className="colourfield-body cct">
          <span className="swatch big" style={{ background: hex }} aria-hidden />
          <div className="cctrow">
            <input type="range" min={2000} max={6500} step={100}
                   value={value.mode === "cct" ? value.kelvin : 2700}
                   aria-label="Colour temperature"
                   onChange={(e) => onChange({ mode: "cct", kelvin: Number(e.target.value) })} />
            <span className="sub">{value.mode === "cct" ? value.kelvin : 2700}K</span>
          </div>
          <Swatch colors={[2200, 2700, 3000, 4000, 5000, 6500].map(cctToHex)} color={hex}
                  rectProps={{ style: { width: 22, height: 22, borderRadius: 6 } }}
                  onChange={(c: HsvaColor) => {
                    // Back to the kelvin that painted it, so the rule stores a temperature
                    // rather than the colour it happens to look like.
                    const k = [2200, 2700, 3000, 4000, 5000, 6500]
                      .find((k) => cctToHex(k) === hsvaToHex(c));
                    if (k) onChange({ mode: "cct", kelvin: k });
                  }} />
        </div>
      )}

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
