import { useMemo, useState } from "react";
import { Flame, Lightbulb, Palette, Play, Plus, Save, Sparkles, Trash2, Upload, X } from "lucide-react";
import { toast } from "sonner";
import { api, type Project, type Scene } from "../../api";
import { useDialog } from "../../components/Dialogs";
import { ColourField, colourHex, type Colour } from "../../components/fields";
import { cctName } from "../../lib/color";
import {
  COLOUR_PRESETS,
  colourFromPreset,
  compileLightSteps,
  preservedSceneSteps,
  sceneLights,
  settingForLight,
  type EditableLight,
  type LightSetting,
  type SceneColour,
} from "./model";

type Draft = {
  id?: number;
  title: string;
  rooms: number[];
  settings: Record<number, LightSetting>;
  preserved: ReturnType<typeof preservedSceneSteps>;
  animation: Scene["animation"];
};

const EMPTY_ANIMATION: Scene["animation"] = {
  enabled: false,
  palette: [],
  auto_dynamic: false,
  effects: [],
};

const DYNAMIC_PALETTES: { name: string; colors: Scene["animation"]["palette"] }[] = [
  { name: "Ember", colors: [
    { x: 0.66, y: 0.32, brightness: 42 },
    { x: 0.55, y: 0.4, brightness: 58 },
    { x: 0.44, y: 0.43, brightness: 32 },
  ] },
  { name: "Ocean", colors: [
    { x: 0.15, y: 0.09, brightness: 45 },
    { x: 0.17, y: 0.32, brightness: 60 },
    { x: 0.22, y: 0.46, brightness: 38 },
  ] },
  { name: "Aurora", colors: [
    { x: 0.18, y: 0.12, brightness: 48 },
    { x: 0.29, y: 0.15, brightness: 55 },
    { x: 0.17, y: 0.52, brightness: 44 },
  ] },
];

export function ScenesPage({ project, refresh }: { project: Project; refresh: () => void }) {
  const dialog = useDialog();
  const [draft, setDraft] = useState<Draft | null>(null);
  const [dirty, setDirty] = useState(false);
  const [saving, setSaving] = useState(false);

  const makeDraft = (scene?: Scene): Draft => {
    const rooms = scene?.rooms ?? (project.rooms[0] ? [project.rooms[0].id] : []);
    const settings = Object.fromEntries(
      sceneLights(project, rooms).map((light) => [
        light.binding.id,
        settingForLight(light, scene, !scene),
      ]),
    );
    return {
      id: scene?.id,
      title: scene?.title ?? "",
      rooms,
      settings,
      preserved: preservedSceneSteps(project, scene),
      animation: scene?.animation ?? { ...EMPTY_ANIMATION },
    };
  };

  async function replaceDraft(next: Draft) {
    if (dirty && !await dialog.confirm({
      title: "Discard unsaved scene changes?",
      description: "The scene has changes that have not been saved.",
      confirmLabel: "Discard changes",
      danger: true,
    })) return;
    setDraft(next);
    setDirty(false);
  }

  const lights = useMemo(
    () => draft ? sceneLights(project, draft.rooms) : [],
    [project, draft?.rooms],
  );
  const sourceScene = draft?.id === undefined
    ? undefined
    : project.scenes.find((scene) => scene.id === draft.id);
  const borrowed = sourceScene?.authority === "borrowed";
  const visibleSettings: Record<number, LightSetting> = draft ? { ...draft.settings } : {};
  if (draft) {
    for (const light of lights) {
      visibleSettings[light.binding.id] ??=
        settingForLight(light, sourceScene, draft.id === undefined);
    }
  }
  const steps = draft ? compileLightSteps(lights, visibleSettings, draft.preserved) : [];
  const included = lights.filter((light) => visibleSettings[light.binding.id]?.included).length;

  function change(patch: Partial<Draft>) {
    if (borrowed) return;
    setDraft((current) => current ? { ...current, ...patch } : current);
    setDirty(true);
  }

  function setRooms(rooms: number[]) {
    if (!draft) return;
    const source = draft.id === undefined
      ? undefined
      : project.scenes.find((scene) => scene.id === draft.id);
    const settings = { ...draft.settings };
    for (const light of sceneLights(project, rooms)) {
      settings[light.binding.id] ??= settingForLight(light, source, draft.id === undefined);
    }
    change({ rooms, settings });
  }

  function setSetting(binding: number, next: LightSetting) {
    if (!draft) return;
    change({ settings: { ...draft.settings, [binding]: next } });
  }

  function applyPreset(preset: (typeof COLOUR_PRESETS)[number]) {
    if (!draft) return;
    const settings = { ...draft.settings };
    for (const light of lights) {
      const current = settings[light.binding.id];
      if (!current?.included) continue;
      const colour = colourFromPreset(light, preset);
      if (colour) settings[light.binding.id] = { ...current, colour, colourEnabled: true };
    }
    change({ settings });
  }

  async function save() {
    if (!draft) return;
    if (!draft.title.trim()) {
      toast.error("Name the scene first");
      return;
    }
    if (steps.length === 0) {
      toast.error("Include at least one light");
      return;
    }
    setSaving(true);
    try {
      const result = await api.saveScene(
        draft.title.trim(), draft.rooms, steps, draft.id, draft.animation,
      );
      if (result.error || result.scene === undefined) {
        toast.error(result.error ?? "The scene was not saved");
        return;
      }
      setDraft({ ...draft, id: result.scene, title: draft.title.trim() });
      setDirty(false);
      toast.success("Scene saved");
      await refresh();
    } catch (error) {
      toast.error(String(error));
    } finally {
      setSaving(false);
    }
  }

  async function recall(mode: "static" | "dynamic") {
    if (!draft?.id) return;
    const result = await api.activateScene(draft.id, mode);
    if (!result.ok) {
      toast.error(result.error ?? result.problems?.join("; ") ?? "Hue could not recall the scene");
      return;
    }
    toast.success(`${draft.title} recalled ${mode === "dynamic" ? "dynamically" : "statically"}`);
  }

  async function publish() {
    if (!draft?.id || borrowed) return;
    if (dirty) {
      toast.error("Save the scene before publishing it to Hue");
      return;
    }
    const result = await api.nativeScene(draft.id, "synchronize");
    if (!result.ok) {
      toast.error(result.error ?? result.response?.problem ?? "Hue could not publish the scene");
      return;
    }
    toast.success("Hue scene publish started");
  }

  async function remove() {
    if (!draft?.id) return;
    if (!await dialog.confirm({
      title: `Delete ${draft.title}?`,
      description: "Automations or keypads that refer to it will no longer be able to run it.",
      confirmLabel: "Delete scene",
      danger: true,
    })) return;
    const result = await api.removeScene(draft.id);
    if (result.error) {
      toast.error(result.error);
      return;
    }
    setDraft(null);
    setDirty(false);
    toast.success("Scene deleted");
    refresh();
  }

  return (
    <div className="scenes-page">
      <header className="scenes-head">
        <div>
          <h1>Scenes</h1>
          <p>Save the brightness and colour of each light without changing the live house.</p>
        </div>
        <button className="act primary" onClick={() => void replaceDraft(makeDraft())}>
          <Plus size={15} /> New scene
        </button>
      </header>

      <div className="scenes-layout">
        <aside className="scene-list" aria-label="Saved scenes">
          {project.scenes.map((scene) => {
            const roomNames = scene.rooms.length === 0
              ? "Whole house"
              : scene.rooms.map((id) => project.rooms.find((room) => room.id === id)?.title)
                .filter(Boolean).join(", ");
            const fixtures = new Set(scene.steps.map((step) => step.binding)).size;
            return (
              <button key={scene.id} className={draft?.id === scene.id ? "on" : ""}
                      onClick={() => void replaceDraft(makeDraft(scene))}>
                <span className="scene-list-icon"><Lightbulb size={16} /></span>
                <span>
                  <b>{scene.title}</b>
                  <small>{roomNames || "No rooms"} · {fixtures} light{fixtures === 1 ? "" : "s"}</small>
                </span>
              </button>
            );
          })}
          {project.scenes.length === 0 && (
            <div className="scene-list-empty">
              <Lightbulb size={22} />
              <span>No scenes yet.</span>
            </div>
          )}
        </aside>

        <main className="scene-editor">
          {!draft ? (
            <div className="scene-welcome">
              <Palette size={30} />
              <h2>Choose a scene to edit</h2>
              <p>Or create one and set every light exactly where you want it.</p>
              <button className="act primary" onClick={() => void replaceDraft(makeDraft())}>
                <Plus size={15} /> New scene
              </button>
            </div>
          ) : (
            <>
              <div className="scene-editor-head">
                <div className="scene-name-field">
                  <label htmlFor="scene-name">Scene name</label>
                  <input id="scene-name" value={draft.title} placeholder="For example, Relax"
                         readOnly={borrowed}
                         autoFocus={draft.id === undefined}
                         onChange={(event) => change({ title: event.target.value })} />
                </div>
                {dirty && <span className="tag warn">Unsaved</span>}
                {borrowed && <span className="tag">Hue · read-only</span>}
                <div className="scene-actions">
                  {draft.id !== undefined && !borrowed && (
                    <button className="act danger" aria-label="Delete scene" onClick={remove}>
                      <Trash2 size={14} /> <span>Delete</span>
                    </button>
                  )}
                  <button className="act" onClick={() => {
                    const source = draft.id === undefined
                      ? null : project.scenes.find((scene) => scene.id === draft.id) ?? null;
                    if (source) setDraft(makeDraft(source)); else setDraft(null);
                    setDirty(false);
                  }}>
                    <X size={14} /> Cancel
                  </button>
                  {draft.id !== undefined && (
                    <button className="act" onClick={() => void recall("static")}>
                      <Play size={14} /> Static
                    </button>
                  )}
                  {draft.id !== undefined && (
                    <button className="act" disabled={borrowed
                      ? !sourceScene?.borrowed?.dynamic_palette
                      : !draft.animation.enabled}
                            onClick={() => void recall("dynamic")}>
                      <Sparkles size={14} /> Dynamic
                    </button>
                  )}
                  {!borrowed && draft.id !== undefined && (
                    <button className="act" disabled={dirty} onClick={() => void publish()}>
                      <Upload size={14} /> Publish to Hue
                    </button>
                  )}
                  {!borrowed && (
                    <button className="act primary" disabled={saving} onClick={save}>
                      <Save size={14} /> {saving ? "Saving…" : "Save"}
                    </button>
                  )}
                </div>
              </div>

              {borrowed && (
                <section className="scene-borrowed-note">
                  <Sparkles size={18} />
                  <div>
                    <b>This scene stays owned by Hue.</b>
                    <p>Juno recalls the original Hue resource directly and will never rename,
                      edit, publish over, or delete it.</p>
                  </div>
                </section>
              )}

              <section className="scene-scope">
                <label>Rooms</label>
                <div className="scene-room-chips">
                  <button className={draft.rooms.length === 0 ? "on" : ""}
                          disabled={borrowed}
                          aria-pressed={draft.rooms.length === 0}
                          onClick={() => setRooms([])}>Whole house</button>
                  {project.rooms.map((room) => {
                    const on = draft.rooms.includes(room.id);
                    return (
                      <button key={room.id} className={on ? "on" : ""} aria-pressed={on}
                              disabled={borrowed}
                              onClick={() => setRooms(on
                                ? (draft.rooms.length === 1
                                  ? draft.rooms : draft.rooms.filter((id) => id !== room.id))
                                : draft.rooms.length === 0 ? [room.id] : [...draft.rooms, room.id])}>
                        {room.title}
                      </button>
                    );
                  })}
                </div>
              </section>

              <section className="scene-presets">
                <div>
                  <label>Colour presets</label>
                  <p>Apply to the {included} included light{included === 1 ? "" : "s"} that support it.</p>
                </div>
                <div className="scene-preset-row">
                  {COLOUR_PRESETS.map((preset) => (
                    <button key={preset.id} disabled={borrowed || included === 0} title={preset.hint}
                            onClick={() => applyPreset(preset)}>
                      <i style={{ background: preset.kind === "white" && preset.kelvin
                        ? colourHex({ mode: "cct", kelvin: preset.kelvin })
                        : `hsl(${preset.hue} ${preset.sat}% 58%)` }} />
                      {preset.name}
                    </button>
                  ))}
                </div>
              </section>

              {!borrowed && (
                <section className="scene-dynamic">
                  <div className="scene-dynamic-head">
                    <div>
                      <label className="scene-colour-toggle">
                        <input type="checkbox" checked={draft.animation.enabled}
                               onChange={(event) => change({ animation: {
                                 ...draft.animation, enabled: event.target.checked,
                               } })} />
                        <span>Run this scene on the Hue bridge and lights</span>
                      </label>
                      <p>No Core REST animation loop is used.</p>
                    </div>
                    <Sparkles size={20} />
                  </div>
                  {draft.animation.enabled && (
                    <div className="scene-dynamic-body">
                      <div>
                        <label>Dynamic palette</label>
                        <div className="scene-preset-row">
                          {DYNAMIC_PALETTES.map((palette) => (
                            <button key={palette.name}
                                    className={JSON.stringify(draft.animation.palette)
                                      === JSON.stringify(palette.colors) ? "on" : ""}
                                    onClick={() => change({ animation: {
                                      ...draft.animation,
                                      palette: palette.colors.map((color) => ({ ...color })),
                                    } })}>
                              <i style={{ background: `linear-gradient(135deg,
                                hsl(${palette.name === "Ember" ? 22 : palette.name === "Ocean" ? 202 : 285} 80% 58%),
                                hsl(${palette.name === "Ember" ? 48 : palette.name === "Ocean" ? 174 : 140} 75% 50%))` }} />
                              {palette.name}
                            </button>
                          ))}
                        </div>
                      </div>
                      <label className="scene-speed">
                        <span>Animation speed</span>
                        <input type="range" min={0} max={1} step={0.05}
                               value={draft.animation.speed ?? 0.5}
                               onChange={(event) => change({ animation: {
                                 ...draft.animation, speed: Number(event.target.value),
                               } })} />
                        <small>{Math.round((draft.animation.speed ?? 0.5) * 100)}%</small>
                      </label>
                      <label className="scene-colour-toggle">
                        <input type="checkbox" checked={draft.animation.auto_dynamic}
                               onChange={(event) => change({ animation: {
                                 ...draft.animation, auto_dynamic: event.target.checked,
                               } })} />
                        <span>Start dynamically on an active Hue recall</span>
                      </label>
                    </div>
                  )}
                </section>
              )}

              <div className="scene-lights">
                {lights.map((light) => {
                  // A discovery or room-assignment event can add a light while this document is
                  // open. Give it the same deliberate default as widening the room scope instead
                  // of rendering one refresh with an undefined setting.
                  const setting = visibleSettings[light.binding.id];
                  return (
                    <LightEditor key={light.binding.id} light={light} project={project}
                                 setting={setting}
                                 readOnly={borrowed}
                                 effect={draft.animation.effects.find(
                                   (candidate) => candidate.binding === light.binding.id,
                                 )?.effect}
                                 onEffect={(effect) => change({ animation: {
                                   ...draft.animation,
                                   enabled: draft.animation.enabled || !!effect,
                                   effects: [
                                     ...draft.animation.effects.filter(
                                       (candidate) => candidate.binding !== light.binding.id,
                                     ),
                                     ...(effect ? [{ binding: light.binding.id, effect }] : []),
                                   ],
                                 } })}
                                 onChange={(next) => setSetting(light.binding.id, next)} />
                  );
                })}
                {lights.length === 0 && (
                  <div className="scene-no-lights">
                    <Lightbulb size={24} />
                    <p>No individual lights are assigned to this scope.</p>
                    <span>Add or place lights in System Design, then return here.</span>
                  </div>
                )}
              </div>

              {draft.preserved.length > 0 && (
                <p className="scene-preserved">
                  {draft.preserved.length} existing non-fixture or group step{draft.preserved.length === 1 ? " is" : "s are"}
                  {" "}kept unchanged.
                </p>
              )}
            </>
          )}
        </main>
      </div>
    </div>
  );
}

function LightEditor({ light, setting, project, readOnly, effect, onEffect, onChange }: {
  light: EditableLight;
  setting: LightSetting;
  project: Project;
  readOnly: boolean;
  effect?: string;
  onEffect: (effect: string) => void;
  onChange: (setting: LightSetting) => void;
}) {
  const supportsColour = light.colour || light.cct;
  const colour = setting.colour as Colour;
  const swatch = colourHex(colour);
  const colourName = colour.mode === "cct"
    ? `${cctName(colour.kelvin)} · ${colour.kelvin}K`
    : `Hue ${Math.round(colour.hue)}° · ${Math.round(colour.sat)}%`;
  const update = (patch: Partial<LightSetting>) => onChange({ ...setting, ...patch });

  return (
    <article className={`scene-light-card${setting.included ? " included" : ""}`}>
      <div className="scene-light-head">
        <label className="scene-include">
          <input type="checkbox" checked={setting.included}
                 disabled={readOnly}
                 onChange={(event) => update({ included: event.target.checked })} />
          <span>
            <b>{light.binding.name}</b>
            <small>{light.room.title}</small>
          </span>
        </label>
        <span className="scene-light-level">{setting.level === 0 ? "Off" : `${setting.level}%`}</span>
      </div>

      <div className="scene-light-body" aria-disabled={!setting.included}>
        {light.level ? (
          <div className="scene-level-row">
            <label htmlFor={`scene-level-${light.binding.id}`}>Brightness</label>
            <input id={`scene-level-${light.binding.id}`} type="range" min={0} max={100}
                   value={setting.level} disabled={readOnly || !setting.included}
                   onChange={(event) => update({ level: Number(event.target.value) })} />
            <input type="number" min={0} max={100} value={setting.level}
                   aria-label={`${light.binding.name} brightness percent`}
                   disabled={readOnly || !setting.included}
                   onChange={(event) => update({
                     level: Math.min(100, Math.max(0, Number(event.target.value) || 0)),
                   })} />
            <span>%</span>
          </div>
        ) : (
          <div className="scene-power-row">
            <label>Power</label>
            <div role="group" aria-label={`${light.binding.name} power`}>
              <button className={setting.level === 0 ? "on" : ""}
                      disabled={readOnly || !setting.included}
                      onClick={() => update({ level: 0 })}>Off</button>
              <button className={setting.level > 0 ? "on" : ""}
                      disabled={readOnly || !setting.included}
                      onClick={() => update({ level: 100 })}>On</button>
            </div>
          </div>
        )}

        {supportsColour && (
          <div className={`scene-colour${setting.level === 0 ? " unavailable" : ""}`}>
            <label className="scene-colour-toggle">
              <input type="checkbox" checked={setting.colourEnabled}
                     disabled={readOnly || !setting.included || setting.level === 0}
                     onChange={(event) => update({ colourEnabled: event.target.checked })} />
              <span>Set colour in this scene</span>
            </label>
            {setting.colourEnabled && setting.level > 0 && (
              <details>
                <summary>
                  <i style={{ background: swatch }} />
                  <span>{colourName}</span>
                  <small>Change</small>
                </summary>
                <ColourField key={`${light.binding.id}-${colour.mode}`}
                             value={colour} onChange={(next) => update({ colour: next as SceneColour })}
                             project={project} automations={project.automations}
                             hue={light.colour} kelvin={light.kelvin} />
              </details>
            )}
          </div>
        )}

        {(light.device.hue_effects_v2?.length ?? 0) > 0 && (
          <div className="scene-effect-row">
            <label htmlFor={`scene-effect-${light.binding.id}`}><Flame size={14} /> Hue effect</label>
            <select id={`scene-effect-${light.binding.id}`} value={effect ?? ""}
                    disabled={readOnly || !setting.included}
                    onChange={(event) => onEffect(event.target.value)}>
              <option value="">No effect</option>
              {(light.device.hue_effects_v2 ?? []).filter(
                (value) => value !== "no_effect",
              ).map((value) => (
                <option key={value} value={value}>{value.replaceAll("_", " ")}</option>
              ))}
            </select>
          </div>
        )}
      </div>
    </article>
  );
}
