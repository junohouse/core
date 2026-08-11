import { useMemo, useRef, useState } from "react";
import Wheel from "@uiw/react-color-wheel";
import EditableInputRGBA from "@uiw/react-color-editable-input-rgba";
import { hsvaToHex, type HsvaColor } from "@uiw/color-convert";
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
    return [...used, ...STOCK.filter((s) => !have.has(key(s)))].slice(0, 12);
  }, [project, automations]);

  return (
    <div className="colourfield" style={{ ["--puck" as string]: `${PUCK}px` }}>
      {/* One tab and there is nothing to choose between, so the row is not drawn at all. */}
      {hue && (
        <Segmented value={mode} onChange={(m) => {
          setMode(m);
          // Switching to white is choosing a different command, so it takes a value with it.
          if (m === "cct" && value.mode !== "cct") onChange({ mode: "cct", kelvin: kelvinOf(value) });
          if (m !== "cct" && value.mode === "cct") onChange({ mode: "hs", hue: 30, sat: 60 });
        }} options={[
          { id: "hs" as const, label: "Colour" },
          { id: "rgb" as const, label: "RGB" },
          ...(kelvin ? [{ id: "cct" as const, label: "White" }] : []),
        ]} />
      )}

      {/* Colour and white are the same object three times over: what it is now, a wheel to
          choose it on, and the ones already worth reaching for. Only the middle changes. Two
          pickers laid out differently is two things to learn about one decision. */}
      <div className="picker">
        <div className="picker-read">
          <span className="swatch dot lg" style={{ background: hex }} aria-hidden />
          {mode === "cct"
            ? <><b>{cctName(kelvinOf(value))}</b><span className="sub">{kelvinOf(value)}K</span></>
            : <>
                <b>{hex.toUpperCase()}</b>
                <span className="sub">hue {Math.round(hs.hue)}° · sat {Math.round(hs.sat)}%</span>
              </>}
        </div>

        {mode === "hs" && (
          <Wheel color={hsva} width={WHEEL} height={WHEEL} onChange={(c) => setHs(c.hsva)}
                 pointer={({ style }) => <span className="picker-puck" style={style} />} />
        )}

        {mode === "rgb" && (
          <div className="picker-rgb">
            {/* No alpha. A bulb has no transparency, and a fourth box that does nothing is a
                thing to wonder about every time. */}
            <EditableInputRGBA hsva={hsva} aProps={false} onChange={(c) => setHs(c.hsva)} />
          </div>
        )}

        {mode === "cct" && <CctWheel value={kelvinOf(value)} range={range}
                                     onChange={(k) => onChange({ mode: "cct", kelvin: k })} />}

        {/* The ones already worth reaching for: this house's own colours, or the whites that
            have names. Same dot, same size, same ring on the one that is set. */}
        <div className="picker-chips">
          {mode === "cct"
            ? cctPresets(range.min, range.max).map((k) => (
              <button key={k} type="button" title={`${k}K`}
                      className={"chip" + (k === kelvinOf(value) ? " on" : "")}
                      aria-pressed={k === kelvinOf(value)}
                      aria-label={`${cctName(k)}, ${k} kelvin`}
                      onClick={() => onChange({ mode: "cct", kelvin: k })}>
                <span className="swatch dot" style={{ background: cctToHex(k) }} aria-hidden />
                {cctName(k)}
              </button>
            ))
            : swatches.map((s) => {
              const c = hsvaToHex(toHsva(s));
              return (
                <button key={`${s.hue}:${s.sat}`} type="button" title={c}
                        className={"swatch dot" + (c === hex ? " on" : "")}
                        aria-pressed={c === hex}
                        aria-label={`hue ${s.hue}, saturation ${s.sat}`}
                        style={{ background: c }}
                        onClick={() => onChange({ mode: "hs", hue: s.hue, sat: s.sat })} />
              );
            })}
        </div>
      </div>
    </div>
  );
}

/** Both wheels are this across, and their handles this big. Two numbers, so the pair cannot
 *  drift apart — the CSS reads them off `--wheel` and `--puck` rather than keeping its own. */
const WHEEL = 168;
const PUCK = 28;
/** How far the puck's centre may leave the middle: the radius, less its own and a hair of rim
 *  so the ring never sits on the edge. */
const TRAVEL = WHEEL / 2 - PUCK / 2 - 2;
/** The same distance as a percentage of the disc, for painting. The gradient has to stop where
 *  the puck stops, or the rim shows temperatures that cannot be chosen. */
const CCT_INSET = (100 * (WHEEL / 2 - TRAVEL)) / WHEEL;

const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));

/** The white wheel: a disc of the whites this fitting can make, warm on one side and cool blue
 *  on the other, with the same puck the colour wheel has.
 *
 *  A wheel because the other one is a wheel, and because these two are the same decision made
 *  twice — a disc beside a strip was two controls that happened to share a dialog.
 *
 *  The puck goes wherever it is dragged inside the disc, like the colour wheel's does. Only how
 *  far across it is means anything — a temperature is one number — but a handle that snaps back
 *  to a line makes the disc feel like a slider wearing a circle, and the pointer has to be on
 *  that line to be picked up at all.
 *
 *  Which is why this is no longer a range input, and why the keyboard and the screen reader are
 *  written out here instead: `role="slider"` with the arrows, Page and Home/End, because a
 *  picker that only answers to a mouse is not finished. `y` is remembered rather than derived —
 *  it means nothing, so the one thing it must not do is jump about while somebody drags across.
 *
 *  Dragging works in mireds and the keys work in kelvin, which is not an inconsistency: a drag
 *  is a distance across a disc and the keys are a nudge of the number on the label. Stepping the
 *  keys by a mired instead looked right and was not — a mired is under 10K at the warm end, so
 *  the rounding below swallowed it and roughly every other press did nothing at all.
 */
function CctWheel({ value, range, onChange }: {
  value: number; range: { min: number; max: number }; onChange: (kelvin: number) => void;
}) {
  // Where the puck sits runs in mireds from the warm side, which is what makes the disc worth
  // dragging across — see `mired`. Kelvin comes back rounded to ten, because 3704K is a
  // conversion artefact and 3700K is a temperature.
  const span = Math.max(1, mired(range.min) - mired(range.max));
  const across = (kelvin: number) => (mired(range.min) - mired(kelvin)) / span;
  const round = (kelvin: number) => clamp(Math.round(kelvin / 10) * 10, range.min, range.max);
  const kelvinAt = (fraction: number) =>
    round(mired(mired(range.min) - clamp(fraction, 0, 1) * span));

  const disc = useRef<HTMLDivElement>(null);
  const [drop, setDrop] = useState(0);

  // Across the disc first, then as far up or down as the disc still allows at that x. Clamping
  // in that order is what keeps both ends reachable: the circle is narrow out there, and
  // clamping to it first would put the warmest white out of reach of a high pointer.
  const x = across(value) * 2 * TRAVEL - TRAVEL;
  const lift = Math.sqrt(Math.max(0, TRAVEL * TRAVEL - x * x));
  const y = clamp(drop, -lift, lift);

  function track(e: React.PointerEvent<HTMLDivElement>) {
    const box = disc.current?.getBoundingClientRect();
    if (!box) return;
    const dx = clamp(e.clientX - box.left - WHEEL / 2, -TRAVEL, TRAVEL);
    const room = Math.sqrt(Math.max(0, TRAVEL * TRAVEL - dx * dx));
    setDrop(clamp(e.clientY - box.top - WHEEL / 2, -room, room));
    onChange(kelvinAt((dx + TRAVEL) / (2 * TRAVEL)));
  }

  return (
    <div ref={disc} className="cctwheel" tabIndex={0} role="slider"
         aria-label="Colour temperature" aria-orientation="horizontal"
         aria-valuemin={range.min} aria-valuemax={range.max} aria-valuenow={value}
         aria-valuetext={`${cctName(value)}, ${value} kelvin`}
         style={{
           width: WHEEL, height: WHEEL,
           ["--cct" as string]: cctGradient(range.min, range.max, 9, CCT_INSET),
         }}
         onPointerDown={(e) => { e.currentTarget.setPointerCapture(e.pointerId); track(e); }}
         onPointerMove={(e) => { if (e.buttons === 1) track(e); }}
         onKeyDown={(e) => {
           const step = { ArrowRight: 10, ArrowUp: 10, ArrowLeft: -10, ArrowDown: -10,
                          PageUp: 100, PageDown: -100 }[e.key];
           const to = step !== undefined ? value + step
             : e.key === "Home" ? range.min
               : e.key === "End" ? range.max
                 : null;
           if (to === null) return;
           e.preventDefault();
           onChange(round(to));
         }}>
      <span className="picker-puck" style={{ left: WHEEL / 2 + x, top: WHEEL / 2 + y }} />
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
