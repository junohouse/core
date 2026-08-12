/**
 * The right panel on the lighting layer: set each fixture, try it in the room, and keep it.
 *
 * Takes the place of the Inspector when the layer is switched, on the same canvas and against the
 * same document. Nothing here edits the drawing — a scene is a fact about the house, not about the
 * plan — so this panel writes through `POST /scene` and never through `PUT /floorplan`.
 *
 * ## The controls are the contract's, never the device class's
 *
 * `components/widgets.tsx` picks a widget from a parameter's resolved shape, which is the rule
 * `pages/design/controls/Controls.tsx` states and the reason a proxy written tomorrow is
 * composable the day it is written. Two consequences worth saying out loud:
 *
 * **Capability is the presence of the command, never the `caps` map.** `binding.capabilities`
 * carries every key its contract declares, at the contract's default, whether the driver said
 * anything about it or not — so `dimmer: false` shows up on bulbs that dim perfectly well because
 * somebody under-declared, and a `dimmer: true` default shows up on a relay. `commands` is what
 * core resolved for this device and what `POST /scene` validates a step against, so it is the only
 * honest answer to "can this fixture do that".
 *
 * **Ranges come from `command.params[].min/max`.** Already narrowed per device by `ai::params` —
 * a bulb's kelvin slider spans that bulb's `cct_min`/`cct_max`, not a class-wide 2000–6500 — so
 * nothing here may state a range of its own.
 *
 * ## Preview drives the real house, and the page says so
 *
 * Core now has a deterministic world-model scene preview, and the legacy drawing gives the same
 * immediate no-change feedback locally — the wash on the canvas is the composed level and costs
 * nothing. Touching the house remains a button somebody presses on purpose, with **Put it back**
 * beside it. Never a slider drag: `components/widgets.tsx` commits on release for this exact
 * reason, and here even the release only composes.
 *
 * **Put it back** is entirely client-side. Core has no snapshot and no restore, and the honest
 * shape for one is not an endpoint — it is this tab remembering what `/project` was reporting
 * before it touched anything and replaying it as ordinary commands. See `lib/scene.ts`'s
 * `putBack`, which is `capture_binding` ported.
 */

import { useState } from "react";
import { toast } from "sonner";
import { api, type Binding, type Project, type Room } from "../../api";
import { CommandControl, label, primary } from "../../components/widgets";
import { bindingOf } from "../../lib/project";
import {
  composable, forget, holding, steps, tell, type Composed, type Step,
} from "../../lib/scene";
import { cx } from "../../lib/ui";
import type { Fixture } from "./draw";

/** What a capture would cover: the room somebody picked, and everything an archway joins it to. */
export type Space = { room: Room; also: Room[] };

/** What a step says, short enough to sit in a chip. The argument's name is dropped when there is
 *  only one of it — the command has already said what it is, and "Set level level 45" reads as a
 *  bug. `set_color` keeps its names, because `hue 210, sat 80` needs them. */
const said = (command: string, args: Record<string, unknown>) => {
  const at = Object.entries(args);
  return `${label(command)}`
    + (at.length === 1 ? ` ${at[0][1]}`
      : at.length ? ` ${at.map(([k, v]) => `${k} ${v}`).join(", ")}` : "");
};

export function Lighting({
  project, fixtures, roomOf, sel, setSel, composed, setComposed, name, setName, space,
  sceneId, setSceneId, preview, setPreview,
}: {
  project: Project;
  /** The lights on the floor being shown, already coloured by the composition. */
  fixtures: Fixture[];
  /** Which core room a binding is in. The plan does not decide this and must not — System Design
   *  does — but the scene's `rooms` are exactly these, so the panel has to ask. */
  roomOf: (binding: number) => Room | undefined;
  sel: number | null;
  setSel: (binding: number) => void;
  composed: Composed;
  setComposed: (next: Composed) => void;
  name: string;
  setName: (name: string) => void;
  sceneId: number | null;
  setSceneId: (id: number | null) => void;
  space: Space | null;
  /** What the house was doing before **Try it** first touched it, as the commands that put it
   *  back. Held by the page rather than here so that switching to the draw layer with the lights
   *  up does not throw away the only way back. */
  preview: Step[] | null;
  setPreview: (back: Step[] | null) => void;
}) {
  const [busy, setBusy] = useState<string | null>(null);
  /** Core's refusal, word for word. Not a toast: `"nothing in that room is reporting anything to
   *  save"` is what a freshly restarted controller looks like, and it is a sentence somebody has
   *  to read and act on rather than watch fade. */
  const [refused, setRefused] = useState<string | null>(null);

  const binding = sel === null ? undefined : bindingOf(project, sel);
  const list = steps(composed);
  const rooms = [...new Set(list.map((s) => roomOf(s.binding)?.id).filter((r) => r != null))];

  const set = (id: number, command: string, args: Record<string, unknown>) =>
    setComposed({ ...composed, [id]: tell(composed[id] ?? {}, command, args) });

  const drop = (id: number, command?: string) => {
    const next = { ...composed };
    const left = command ? forget(next[id] ?? {}, command) : undefined;
    if (left) next[id] = left; else delete next[id];
    setComposed(next);
  };

  /**
   * One step, sent for real.
   *
   * The binding id in `device`, as a string: `device_command` parses a bare number as a binding
   * before it tries to resolve a name, which is the only unambiguous way to name a fixture here —
   * this house has two devices called "Ceiling Light" and a name would reach whichever one the
   * resolver liked.
   */
  const send = async (s: Step) => {
    const r = await api.call("device_command",
                             { device: String(s.binding), command: s.command, args: s.args });
    if (r.error) throw new Error(String(r.error));
  };

  /** In order and one at a time. A scene is a handful of steps, and a bridge handed six at once
   *  rate-limits the tail of them — which is how a preview comes out half applied. */
  const run = async (what: string, todo: Step[], then: () => void) => {
    setRefused(null);
    setBusy(what);
    try {
      for (const s of todo) await send(s);
      then();
    } catch (e) {
      setRefused(String(e instanceof Error ? e.message : e));
    } finally {
      setBusy(null);
    }
  };

  const tryIt = () => {
    /**
     * Snapshotted before a single command goes out, and once per fixture.
     *
     * Before, because the whole snapshot is `project`'s values and `project` is the two-second
     * poll's copy — take it after the commands have landed and a poll in between would have
     * snapshotted the preview itself, leaving **Put it back** replaying the thing it is supposed
     * to undo. `holding` is where the once-per-fixture rule is written down and checked; it is
     * the one rule in this panel with nothing else standing behind it.
     *
     * Stored before the run rather than in its `then`, so a preview that fails halfway — a bridge
     * that dropped one of five — still has a way back for the fixtures that did move.
     */
    const back = holding(preview, list, (id) => bindingOf(project, id));
    setPreview(back);
    void run("try", list,
             () => toast(`${list.length} fixture${list.length === 1 ? "" : "s"} moved for real.`));
  };

  const putItBack = () =>
    void run("back", preview ?? [], () => {
      setPreview(null);
      toast("The room is back where it was.");
    });

  const save = async () => {
    setRefused(null);
    setBusy("save");
    try {
      const r = await api.saveScene(name, rooms, list, sceneId ?? undefined);
      if (r.error) setRefused(r.error);
      else {
        if (typeof r.scene === "number") setSceneId(r.scene);
        toast(`${sceneId === null ? "Saved" : "Updated"} “${name.trim()}”. It is on ${rooms.length === 1 ? "that room" : "those rooms"} now.`);
      }
    } catch (e) {
      setRefused(String(e));
    } finally {
      setBusy(null);
    }
  };

  const load = (id: number | null) => {
    setRefused(null);
    setSceneId(id);
    if (id === null) {
      setName("");
      setComposed({});
      return;
    }
    const scene = project.scenes.find((candidate) => candidate.id === id);
    if (!scene) return;
    const next: Composed = {};
    for (const step of scene.steps) {
      next[step.binding] = tell(next[step.binding] ?? {}, step.command, step.args);
    }
    setName(scene.title);
    setComposed(next);
  };

  const remove = async () => {
    if (sceneId === null) return;
    setBusy("remove");
    setRefused(null);
    try {
      const result = await api.removeScene(sceneId);
      if (result.error) setRefused(result.error);
      else {
        toast(`Removed “${name}”.`);
        load(null);
      }
    } catch (error) {
      setRefused(String(error));
    } finally {
      setBusy(null);
    }
  };

  const capture = async () => {
    if (!space) return;
    setRefused(null);
    setBusy("capture");
    try {
      // One room by name, deliberately: naming a single room is what makes core widen through
      // `open_space_of`, and the button above already says which rooms that will be. Passing the
      // widened list would get the same scene by a route that stops being the same the moment
      // somebody draws another archway.
      const r = await api.captureScene(name, space.room.title);
      if (r.error) setRefused(r.error);
      else toast(`Kept what ${[space.room, ...space.also].map((x) => x.title).join(" + ")} `
        + `${space.also.length ? "are" : "is"} doing, as “${name.trim()}”.`);
    } catch (e) {
      setRefused(String(e));
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="panel pl-inspector">
      <div className="panel-head">
        <span className="panel-title">Lighting</span>
      </div>

      <div className="panel-body pl-form">
        {refused && (
          <div className="pl-refusal" role="alert">
            <strong>The controller said no.</strong>
            <p>{refused}</p>
          </div>
        )}

        <div className="group">Scenes stored on Core</div>
        <label className="pl-num wide">
          <span>Open</span>
          <select value={sceneId ?? ""} onChange={(event) => load(event.target.value ? Number(event.target.value) : null)}>
            <option value="">New scene</option>
            {project.scenes.map((scene) => <option key={scene.id} value={scene.id}>{scene.title}</option>)}
          </select>
        </label>
        <div className="pl-try">
          <button className="act" onClick={() => load(null)}>New</button>
          <button className="act danger" disabled={sceneId === null || !!busy}
                  onClick={() => void remove()}>{busy === "remove" ? "Removing…" : "Delete"}</button>
        </div>
        <p className="pl-hint">Scenes live in Core. Loading one here edits the same id, including when it is renamed.</p>

        {/* Every light on the floor, whether it is in the scene or not.
            The list is not a convenience beside the canvas — it is the second complete surface,
            the same bargain the Inspector makes on the draw layer. A fixture is reachable with
            Tab, its level is a number somebody can type, and nothing here needs a pointer. */}
        <div className="group">Lights on this floor</div>
        {fixtures.length === 0 && (
          <p className="empty">
            No lights drawn here yet. Link a shape to a room under <em>Is</em> on the draw layer
            and its bulbs appear.
          </p>
        )}
        <ul className="pl-fixtures">
          {fixtures.map((f) => {
            const told = composed[f.binding];
            return (
              <li key={f.binding} className={cx(sel === f.binding && "on")}>
                <button className="pl-fixture-pick" onClick={() => setSel(f.binding)}
                        aria-current={sel === f.binding}
                        aria-label={`${f.name}, ${roomOf(f.binding)?.title ?? "no room"}, `
                          + `${f.level === null ? "not reporting" : `${Math.round(f.level)} percent`}`
                          + `${told ? ", in this scene" : ""}`}>
                  <span className="swatch" aria-hidden
                        style={{ background: f.hex, opacity: 0.25 + (f.level ?? 0) / 100 * 0.75 }} />
                  <span className="pl-fixture-label">{f.name}</span>
                  <span className="sub">
                    {roomOf(f.binding)?.title ?? "no room"}
                    {" · "}
                    {told ? Object.entries(told).map(([c, a]) => said(c, a)).join(", ")
                      : f.level === null ? "not reporting" : `now ${Math.round(f.level)}%`}
                  </span>
                </button>
                {told && (
                  <button className="act" onClick={() => drop(f.binding)}
                          aria-label={`Take ${f.name} out of this scene`}>Clear</button>
                )}
              </li>
            );
          })}
        </ul>

        {binding && (
          <>
            <div className="group">{binding.name}</div>
            <Controls binding={binding}
                      onSet={(command, args) => set(binding.id, command, args)} />
            {composed[binding.id] && (
              <p className="pl-hint">
                In the scene as{" "}
                {Object.entries(composed[binding.id]).map(([c, a]) => (
                  <button key={c} className="pl-chip" onClick={() => drop(binding.id, c)}
                          aria-label={`Remove ${label(c)} from ${binding.name}`}>
                    {said(c, a)} ✕
                  </button>
                ))}
              </p>
            )}
          </>
        )}
        {!binding && fixtures.length > 0 && (
          <p className="pl-hint">
            Pick a light above or on the drawing. Only the fixtures you actually set become steps —
            a scene is not one line per bulb in the room.
          </p>
        )}

        {/* ---------------------------------------------------------------- the scene */}

        <div className="group">This scene</div>
        <label className="pl-num wide">
          <span>Name</span>
          <input value={name} aria-label="Scene name" placeholder="Evening"
                 onChange={(e) => setName(e.target.value)} />
        </label>
        <p className="sub">
          {list.length === 0 ? "Nothing set yet."
            : `${list.length} step${list.length === 1 ? "" : "s"} over `
              + `${rooms.map((id) => project.rooms.find((r) => r.id === id)?.title ?? id).join(" + ")}`}
        </p>
        <button className="act primary pl-wide" disabled={!!busy || list.length === 0}
                onClick={() => void save()}>
          {busy === "save" ? "Saving…" : sceneId === null ? "Save this as a scene" : "Update scene"}
        </button>
        <p className="pl-hint">
          Saving the same name over any of the same rooms replaces it rather than making a second
          one — including one kept by the button below. Two rooms that share nothing keep their
          own “Evening”.
        </p>

        {/* ---------------------------------------------------------------- the preview */}

        <div className="group">Try it in the room</div>
        <p className="pl-hint">
          The drawing above is the safe preview. This button moves the real lights and every
          command is journalled. <strong>Put it back</strong> replays what the fixtures were doing
          before the first try.
        </p>
        <div className="pl-try">
          <button className="act" disabled={!!busy || list.length === 0}
                  onClick={tryIt}>
            {busy === "try" ? "Sending…" : "Try it in the room"}
          </button>
          <button className="act" disabled={!!busy || !preview} onClick={putItBack}>
            {busy === "back" ? "Restoring…" : "Put it back"}
          </button>
        </div>
        {preview && (
          <p className="pl-hint warn">
            The house is showing this now. {preview.length === 0
              ? "Nothing was reporting when it was tried, so there is nothing to put back."
              : `${preview.length === 1 ? "1 command is" : `${preview.length} commands are`} `
                + "held to undo it."}
          </p>
        )}

        {/* ---------------------------------------------------------------- capture */}

        <div className="group">Or keep what the room is doing</div>
        {space
          ? (
            <>
              <button className="act pl-wide" disabled={!!busy} onClick={() => void capture()}>
                {busy === "capture" ? "Keeping…"
                  : `Capture ${[space.room, ...space.also].map((r) => r.title).join(" + ")}`
                    + `${space.also.length ? " (one space)" : ""}`}
              </button>
              {space.also.length > 0 && (
                <p className="pl-hint">
                  Highlighted on the drawing. An archway makes these one space, so a capture of one
                  of them keeps all of them — that is the controller's own rule, and this is the
                  only screen that can show it before you press the button.
                </p>
              )}
              <p className="pl-hint">
                Reads the lights as they are now, rather than as they are set above. Nothing that
                has not reported anything since the controller started is kept.
              </p>
            </>
          )
          : <p className="pl-hint">Pick a light, and this offers to keep its room as it stands.</p>}
      </div>
    </div>
  );
}

/**
 * What one fixture can be told, built from its contract.
 *
 * `bare` and `withArgs` split the same way `Controls.tsx` does, and `CommandControl` is the same
 * component — the difference is only what `onSend` means. There it goes to the device; here it
 * goes into the composition and the house does not move.
 *
 * Keyed per command *and* per binding: `CommandControl` holds its half-typed arguments in its own
 * state, so without the binding in the key, clicking from one bulb to the next would carry the
 * first one's unsent hue across to the second.
 */
function Controls({ binding, onSet }: {
  binding: Binding;
  onSet: (command: string, args: Record<string, unknown>) => void;
}) {
  const can = composable(binding);
  const bare = can.filter((c) => c.params.length === 0);
  const withArgs = can.filter((c) => c.params.length > 0);

  if (can.length === 0) {
    return <p className="pl-hint">This one reports but cannot be told anything.</p>;
  }
  return (
    <div className="ctl">
      {bare.length > 0 && (
        <div className="ctl-row wrap">
          {bare.map((c) => (
            <button key={c.name} className={cx("act", primary(c.name) && "primary")}
                    onClick={() => onSet(c.name, {})}>
              {label(c.name)}
            </button>
          ))}
        </div>
      )}
      {withArgs.map((c) => (
        <CommandControl key={`${binding.id}:${c.name}`} command={c} binding={binding} busy={false}
                        onSend={(args) => onSet(c.name, args)} />
      ))}
    </div>
  );
}
