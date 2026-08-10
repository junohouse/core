/**
 * The right-hand panel while a drawing is being imported: what was read, what it will make, and
 * what it could not do.
 *
 * Loaded lazily by `FloorplanPage`, the way `CodeEditor` is by the rule editor, and it is the only
 * thing that imports `lib/import.ts` — so the DXF reader is a chunk of its own and an installer who
 * never imports a drawing never fetches it.
 *
 * ## Nothing here writes the plan
 *
 * The panel produces a **candidate** and hands it upwards on every change, which the canvas draws
 * over the drawing in the accent colour. Pressing Accept is the only thing that turns it into
 * rooms, and from that moment they are ordinary rooms — snappable, editable, clamped, undoable.
 * That gap is the whole design: a DXF recovers walls by shape recognition, its mistakes look
 * plausible, and a plausibly-wrong wall becomes a wrong adjacency, which decides what "here" means
 * to a voice command and which rooms a captured scene covers. Seeing it before accepting it is what
 * makes a fallible reader safe to have at all.
 *
 * ## Which controls are here, and why those
 *
 * Units and layers, because those are the two decisions that are made wrong silently. A plan read
 * as metres when it was drawn in millimetres is a house three hundred metres across; picking the
 * wall layer is most of the recognition, done for free by somebody who can see the layer names.
 * The tolerance is here because the number of segments it squared is only meaningful next to the
 * knob that decided it.
 */

import { useEffect, useMemo, useState } from "react";
import { X } from "lucide-react";
import type { Storey } from "../../api";
import { useDialog } from "../../components/Dialogs";
import {
  UNITS, guessUnit, read, recognise, wallLayers, type Candidate, type Source,
} from "../../lib/import";
import { toggleIn } from "../../lib/ui";
import { Field } from "./Inspector";

/** How far off square a wall may be and still be turned onto the axis. Two degrees is about the
 *  worst a drawing gets from an honest mistake; past that it is a splay, a curve, or a plan drawn
 *  at an angle to its own axes, none of which this model can hold. */
const TOLERANCE = 2;

export function Import({ file, storey, onPreview, onAccept, onClose }: {
  file: File;
  /** The floor the rooms would join. Named in the button, and counted before it is pressed. */
  storey: Storey;
  /** Handed up on every change, so the canvas can draw it. `null` clears the preview. */
  onPreview: (c: Candidate | null) => void;
  onAccept: (c: Candidate) => void;
  onClose: () => void;
}) {
  const dialog = useDialog();
  const [source, setSource] = useState<Source | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const [unit, setUnit] = useState("m");
  const [layers, setLayers] = useState<Set<string>>(new Set());
  const [tol, setTol] = useState(TOLERANCE);

  // Read once, on the file. `file.text()` is the platform's own decoder and it is a promise, so the
  // panel renders a sentence rather than nothing while a twenty-megabyte drawing is being read.
  useEffect(() => {
    let gone = false;
    void file.text().then(
      (text) => {
        if (gone) return;
        try {
          const got = read(file.name, text);
          setSource(got);
          if (got.kind === "dxf") {
            setUnit(guessUnit(got.dxf).id);
            setLayers(new Set(wallLayers(got.dxf)));
          }
        } catch (e) {
          setFailed(e instanceof Error ? e.message : String(e));
        }
      },
      (e: unknown) => { if (!gone) setFailed(String(e)); },
    );
    return () => { gone = true; };
  }, [file]);

  const candidate = useMemo((): Candidate | null => {
    if (!source) return null;
    if (source.kind !== "dxf") return source.candidate;
    return recognise(source.dxf, layers, unit, tol);
  }, [source, layers, unit, tol]);

  // The preview is the page's to draw, so it is pushed rather than returned — and cleared on the
  // way out, or a cancelled import leaves its rooms drawn over the plan with nothing left on screen
  // that could remove them.
  useEffect(() => {
    onPreview(candidate);
    return () => onPreview(null);
  }, [candidate, onPreview]);

  const count = candidate
    ? candidate.rooms.length + candidate.openings.length + candidate.items.length : 0;

  const accept = async () => {
    if (!candidate) return;
    // Appending, never replacing — but a floor that already has a drawing on it is one where two
    // plans are about to sit on top of each other, and that is worth a sentence before it happens
    // rather than an undo afterwards.
    const drawn = storey.rooms.length + storey.items.length;
    if (drawn > 0) {
      const ok = await dialog.confirm({
        title: `Add to ${storey.name}?`,
        description: `${storey.name} already has ${drawn} thing${drawn === 1 ? "" : "s"} drawn on `
          + "it. These are added alongside, at the top-left of the page — nothing already drawn is "
          + "removed or moved, so the two will overlap until you drag them apart.",
        confirmLabel: "Add them",
      });
      if (!ok) return;
    }
    onAccept(candidate);
  };

  return (
    <div className="panel pl-inspector">
      <div className="panel-head">
        <span className="panel-title">Import</span>
        <span className="spread" />
        <button className="icon-btn" onClick={onClose} title="Cancel the import"
                aria-label="Cancel the import"><X size={15} /></button>
      </div>

      <div className="panel-body pl-form">
        <p className="pl-hint"><strong>{file.name}</strong></p>

        {failed && (
          <div className="pl-refusal">
            <strong>That file could not be read.</strong>
            <p>{failed}</p>
            <button className="act" onClick={onClose}>Close</button>
          </div>
        )}

        {!source && !failed && <p className="empty">Reading it…</p>}

        {source?.kind === "dxf" && (<>
          <div className="pl-section">
            <div className="group">Units</div>
            <label className="pl-num">
              <span>Drawn in</span>
              <select value={unit} onChange={(e) => setUnit(e.target.value)}
                      aria-label="What one drawing unit is">
                {UNITS.map((u) => <option key={u.id} value={u.id}>{u.label}</option>)}
              </select>
            </label>
            {/* The one failure that is completely silent. A plan read as metres when it was drawn
                in millimetres is a house three hundred metres across, and nothing about it looks
                wrong except the numbers in the middle of every room. */}
            <p className="pl-hint">
              {guessUnit(source.dxf).why}. Check a room&rsquo;s area in the preview — if it reads
              like a cupboard or like a car park, it is this.
            </p>
          </div>

          <div className="pl-section">
            <div className="group">Which layers are walls</div>
            <ul className="pl-layers">
              {source.dxf.layers.map((l) => (
                <li key={l.name}>
                  <label>
                    {/* Named here as well as in the two spans beside it: those run together into
                        "A-WALL6" when a screen reader builds the name out of them, and the count
                        is the thing that says which layer is the walls. */}
                    <input type="checkbox" checked={layers.has(l.name)}
                           aria-label={`${l.name}, ${l.count} on it`}
                           onChange={() => setLayers(toggleIn(layers, l.name))} />
                    <span className="pl-layer-name">{l.name}</span>
                    <span className="sub">{l.count}</span>
                  </label>
                </li>
              ))}
            </ul>
            <p className="pl-hint">
              Picking the wall layer is most of the recognition. Everything else — furniture,
              dimensions, text, the title block — is left where it is.
            </p>
          </div>

          <div className="pl-section">
            <div className="group">Squaring</div>
            <Field label="Within" value={tol} lo={0} hi={15} step={0.5} suffix="°"
                   onChange={setTol} />
            <p className="pl-hint">
              A wall this far off square is turned onto the axis; anything further is left out. Every
              shape here is axis-aligned, which is what lets an opening sit on a wall.
            </p>
          </div>
        </>)}

        {candidate && (
          <div className="pl-section">
            <div className="group">What that makes</div>
            <p className="pl-hint">
              <strong>
                {candidate.rooms.length} room{candidate.rooms.length === 1 ? "" : "s"}
                {candidate.openings.length > 0
                  && `, ${candidate.openings.length} opening${candidate.openings.length === 1 ? "" : "s"}`}
                {candidate.items.length > 0
                  && `, ${candidate.items.length} item${candidate.items.length === 1 ? "" : "s"}`}
              </strong>
              {candidate.squared > 0 && <>
                {" · "}{candidate.squared} segment{candidate.squared === 1 ? "" : "s"} squared, by up
                to {candidate.worst.toFixed(1)}°
              </>}
              {/* Counted and shown rather than rounded into the nearest rectangle. An importer that
                  invents a wall is an importer nobody can check afterwards. */}
              {candidate.unfitted > 0 && <>
                {" · "}<strong>{candidate.unfitted}</strong> closed region
                {candidate.unfitted === 1 ? "" : "s"} that no rectangle, L, U or T fits — left out
              </>}
            </p>
            {candidate.notes.length > 0 && (
              <ul className="pl-notes">{candidate.notes.map((n) => <li key={n}>{n}</li>)}</ul>
            )}
            {count === 0 && (
              <p className="pl-hint">
                Nothing to add yet. If this is a wall layer whose lines stop short of each other,
                nothing is enclosed — or export the page as a PNG and trace over it instead, which
                takes any drawing at all.
              </p>
            )}
            <button className="act primary" disabled={count === 0} onClick={() => void accept()}>
              Add to {storey.name}
            </button>
            <button className="act" onClick={onClose}>Cancel</button>
          </div>
        )}
      </div>
    </div>
  );
}
