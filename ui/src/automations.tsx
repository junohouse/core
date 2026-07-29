import { useState, type ReactNode } from "react";
import { api, type Automation, type Binding, type Project, type Room } from "./api";
import {
  emptyDoc, parseSignature, toYaml,
  type Action, type Condition, type Doc, type Trigger,
} from "./doc";

type Refresh = () => void;
type Zone = "when" | "if" | "then";

/** A palette entry. `drag` is the whole payload — what it becomes depends on the zone it
 *  lands in, which is [`Editor.add`]'s job. */
type Item = { drag: string; label: string; sub: string };

/** The controller infers a trigger key from the kind of thing a device is; mirror that so a
 *  dropped sensor already says "detected" rather than making you go and find it. */
const PREFERRED: Record<string, string> = {
  sensor: "detected", light: "on", switch: "on", lock: "locked", contact: "closed",
};

function defaultKey(b: Binding): string {
  const want = PREFERRED[b.kind];
  return b.states.some((s) => s.key === want) ? want : (b.states[0]?.key ?? "on");
}

const typeOf = (b: Binding | undefined, key: string) =>
  b?.states.find((s) => s.key === key)?.type ?? "bool";

export function AutomationsPane({ project, refresh }: { project: Project; refresh: Refresh }) {
  const [doc, setDoc] = useState<Doc | null>(null);
  const [err, setErr] = useState<string | null>(null);

  async function remove(a: Automation) {
    const r = await api.call("delete_automation", { automation: String(a.id) });
    if (r.error) setErr(String(r.error)); else refresh();
  }

  async function toggle(a: Automation) {
    const r = await api.saveAutomation({ ...a.doc, enabled: !a.enabled });
    if (r.error) setErr(r.error); else refresh();
  }

  return (
    <>
      <div className="row between">
        <div>
          <h1>Automations</h1>
          <p className="lede" style={{ marginBottom: 0 }}>
            Drag a device into <b>When</b> to start a rule, then into <b>Then</b> to program
            what happens. One document for this editor, the assistant and a text file — every
            action is checked against the same device contracts, so a rule that cannot run
            cannot be saved.
          </p>
        </div>
        <button className="act primary" onClick={() => { setErr(null); setDoc(doc ? null : emptyDoc()); }}>
          {doc ? "Cancel" : "New rule"}
        </button>
      </div>
      {err && <p className="err" style={{ marginTop: 10 }}>{err}</p>}

      {doc && (
        <Editor project={project} doc={doc} setDoc={setDoc}
                onSaved={() => { setDoc(null); refresh(); }} onError={setErr} />
      )}

      <div style={{ marginTop: 18 }}>
        {project.automations.length === 0 && !doc ? (
          <div className="card">
            <p className="empty">No rules yet.</p>
            <p style={{ marginTop: 8 }}>
              Build one above, or ask Juno:{" "}
              <em>"when the bedroom sensor sees motion, turn on the bedside lamp"</em>
            </p>
          </div>
        ) : project.automations.map((a) => (
          <div className="card" key={a.id}>
            <h3>
              {a.name}
              <span className={"tag " + (a.enabled ? "on" : "")}>{a.enabled ? "on" : "off"}</span>
              {a.created_by && <span className="tag">{a.created_by}</span>}
              <span className="spread row">
                <button className="act" onClick={() => toggle(a)}>
                  {a.enabled ? "Disable" : "Enable"}
                </button>
                <button className="act" onClick={() => { setErr(null); setDoc(a.doc); }}>Edit</button>
                <button className="act danger" onClick={() => remove(a)}>Delete</button>
              </span>
            </h3>
            <p>{a.summary}</p>
            <p style={{ marginTop: 6, fontSize: 12 }}>
              ran {a.runs}×{a.last_run ? ` · last ${a.last_run}` : ""}
            </p>
          </div>
        ))}
      </div>
    </>
  );
}

/** The canvas: three drop zones and the document they build, side by side with the palette
 *  of everything in the house. */
function Editor({ project, doc, setDoc, onSaved, onError }: {
  project: Project; doc: Doc; setDoc: (d: Doc) => void;
  onSaved: () => void; onError: (e: string | null) => void;
}) {
  const [over, setOver] = useState<Zone | null>(null);
  const [busy, setBusy] = useState(false);
  const [filter, setFilter] = useState("");

  const bindings = project.devices.flatMap((d) => d.bindings);
  const bindingOf = (id: number) => bindings.find((b) => b.id === id);
  const roomOf = (id: number) => project.rooms.find((r) => r.id === id);
  const roomCommands = project.proxies.find((p) => p.name === "room")?.commands ?? [];

  const items: Item[] = [
    ...bindings.map((b): Item => ({
      drag: `binding:${b.id}`, label: b.name, sub: `${b.kind}${b.room ? ` · ${b.room}` : ""}`,
    })),
    ...project.rooms.map((r): Item => ({
      drag: `room:${r.id}`, label: r.title, sub: `room · ${r.bindings.length} devices`,
    })),
    { drag: "time", label: "Time window", sub: "only between two times" },
  ];
  const shown = items.filter((i) =>
    (i.label + i.sub).toLowerCase().includes(filter.toLowerCase()));

  /** One place decides what a dropped thing becomes, so the palette's keyboard fallback and
   *  the drag both go through it. */
  function add(zone: Zone, payload: string) {
    onError(null);
    const id = Number(payload.split(":")[1]);
    const b = payload.startsWith("binding:") ? bindingOf(id) : undefined;
    const r = payload.startsWith("room:") ? roomOf(id) : undefined;

    if (zone === "when") {
      if (!b) return onError("A rule starts with a device changing. Rooms and time windows go in If.");
      const key = defaultKey(b);
      return setDoc({ ...doc, trigger: [...doc.trigger, { kind: "state", binding: b.id, key, to: true }] });
    }
    if (zone === "if") {
      if (payload === "time") {
        return setDoc({
          ...doc,
          condition: [...doc.condition, { kind: "time_range", after: "22:00", before: "06:00" }],
        });
      }
      if (!b) return onError("A condition tests a device's state, or a time window.");
      return setDoc({
        ...doc,
        condition: [...doc.condition, { kind: "state", binding: b.id, key: defaultKey(b), equals: true }],
      });
    }
    if (b) {
      const command = b.commands[0]?.name;
      if (!command) return onError(`${b.name} takes no commands, so nothing can be done to it.`);
      return setDoc({ ...doc, action: [...doc.action, { kind: "device", binding: b.id, command }] });
    }
    if (r) {
      const command = roomCommands[0];
      if (!command) return onError("The room contract declares no commands.");
      return setDoc({ ...doc, action: [...doc.action, { kind: "room", room: r.id, command }] });
    }
    onError("A time window is a condition, not an action — drop it in If.");
  }

  async function save() {
    onError(null);
    setBusy(true);
    try {
      const r = await api.saveAutomation({ ...doc, name: doc.name.trim() });
      if (r.error) onError(r.error); else onSaved();
    } catch (e) { onError(String(e)); } finally { setBusy(false); }
  }

  const zone = (id: Zone, title: string, hint: string, body: ReactNode) => (
    <div className={"room-drop" + (over === id ? " over" : "")}
         onDragOver={(e) => { e.preventDefault(); setOver(id); }}
         onDragLeave={() => setOver(null)}
         onDrop={(e) => { e.preventDefault(); setOver(null); add(id, e.dataTransfer.getData("text/plain")); }}>
      <div className="room-head">
        <span className="room-title">{title}</span>
        <span style={{ color: "var(--dim)", fontSize: 12 }}>{hint}</span>
        {/* Dragging is the point, but a rule should not be unbuildable from the keyboard. */}
        <select className="spread" value="" style={{ padding: "3px 6px" }}
                onChange={(e) => { add(id, e.target.value); e.target.value = ""; }}>
          <option value="">Add…</option>
          {items.map((i) => <option key={i.drag} value={i.drag}>{i.label}</option>)}
        </select>
      </div>
      {body}
    </div>
  );

  const empty = <p className="empty" style={{ margin: "6px 0 0", fontSize: 13 }}>Drop something here.</p>;

  return (
    <div className="scaffold" style={{ marginTop: 16 }}>
      <div>
        <div className="row" style={{ marginBottom: 12 }}>
          <input style={{ flex: 1, minWidth: 220 }} value={doc.name} placeholder="Rule name"
                 onChange={(e) => setDoc({ ...doc, name: e.target.value })} />
          <label style={{ margin: 0, textTransform: "none", letterSpacing: 0 }}>
            <input type="checkbox" checked={doc.enabled}
                   onChange={(e) => setDoc({ ...doc, enabled: e.target.checked })} /> Enabled
          </label>
          <button className="act primary" disabled={busy} onClick={save}>
            {doc.id ? "Save changes" : "Save rule"}
          </button>
        </div>

        {zone("when", "When", "any of these", doc.trigger.length === 0 ? empty : doc.trigger.map((t, i) => (
          <TriggerNode key={i} trigger={t} binding={bindingOf(t.binding)}
                       onChange={(next) => setDoc({ ...doc, trigger: doc.trigger.map((x, j) => j === i ? next : x) })}
                       onRemove={() => setDoc({ ...doc, trigger: doc.trigger.filter((_, j) => j !== i) })} />
        )))}

        {zone("if", "If", "all of these", doc.condition.length === 0
          ? <p className="empty" style={{ margin: "6px 0 0", fontSize: 13 }}>Optional. Drop a device or a time window here.</p>
          : doc.condition.map((c, i) => (
            <ConditionNode key={i} condition={c} binding={c.kind === "state" ? bindingOf(c.binding) : undefined}
                           onChange={(next) => setDoc({ ...doc, condition: doc.condition.map((x, j) => j === i ? next : x) })}
                           onRemove={() => setDoc({ ...doc, condition: doc.condition.filter((_, j) => j !== i) })} />
          )))}

        {zone("then", "Then", "in order", doc.action.length === 0 ? empty : doc.action.map((a, i) => (
          <ActionNode key={i} action={a}
                      binding={a.kind === "device" ? bindingOf(a.binding) : undefined}
                      room={a.kind === "room" ? roomOf(a.room) : undefined}
                      roomCommands={roomCommands}
                      onChange={(next) => setDoc({ ...doc, action: doc.action.map((x, j) => j === i ? next : x) })}
                      onRemove={() => setDoc({ ...doc, action: doc.action.filter((_, j) => j !== i) })} />
        )))}

        <div className="card" style={{ marginTop: 14 }}>
          <h3>What gets saved</h3>
          <p style={{ marginBottom: 8 }}>
            The rule itself, not a picture of it. The assistant writes this same document.
          </p>
          <pre className="yaml mono">{toYaml(doc)}</pre>
        </div>
      </div>

      <aside>
        <h2 style={{ marginTop: 4 }}>Palette</h2>
        <input style={{ width: "100%", marginBottom: 10 }} placeholder="Filter"
               value={filter} onChange={(e) => setFilter(e.target.value)} />
        {shown.map((i) => (
          <div key={i.drag} className="palette" draggable
               onDragStart={(e) => e.dataTransfer.setData("text/plain", i.drag)}
               title="Drag into When, If or Then">
            <div className="palette-name">{i.label}</div>
            <div style={{ color: "var(--dim)", fontSize: 12 }}>{i.sub}</div>
          </div>
        ))}
        {shown.length === 0 && <p className="empty">Nothing matches.</p>}
      </aside>
    </div>
  );
}

function Node({ children, onRemove }: { children: ReactNode; onRemove: () => void }) {
  return (
    <div className="rule-node">
      {children}
      <button className="act danger spread" style={{ padding: "2px 8px" }} onClick={onRemove}>✕</button>
    </div>
  );
}

function TriggerNode({ trigger, binding, onChange, onRemove }: {
  trigger: Trigger; binding: Binding | undefined;
  onChange: (t: Trigger) => void; onRemove: () => void;
}) {
  const name = binding?.name ?? `device ${trigger.binding}`;
  return (
    <Node onRemove={onRemove}>
      <b>{name}</b>
      {binding && binding.events.length > 0 && (
        <select value={trigger.kind}
                onChange={(e) => onChange(e.target.value === "event"
                  ? { kind: "event", binding: trigger.binding, name: binding.events[0] }
                  : { kind: "state", binding: trigger.binding, key: defaultKey(binding), to: true })}>
          <option value="state">state changes</option>
          <option value="event">sends</option>
        </select>
      )}
      {trigger.kind === "state" ? (
        <>
          <select value={trigger.key}
                  onChange={(e) => onChange({ ...trigger, key: e.target.value, to: true })}>
            {(binding?.states ?? [{ key: trigger.key, type: "bool" }]).map((s) => (
              <option key={s.key} value={s.key}>{s.key}</option>
            ))}
          </select>
          <span style={{ color: "var(--dim)" }}>becomes</span>
          <ValueInput type={typeOf(binding, trigger.key)} value={trigger.to}
                      onChange={(v) => onChange({ ...trigger, to: v })} />
        </>
      ) : (
        <select value={trigger.name} onChange={(e) => onChange({ ...trigger, name: e.target.value })}>
          {(binding?.events ?? [trigger.name]).map((n) => <option key={n} value={n}>{n}</option>)}
        </select>
      )}
    </Node>
  );
}

function ConditionNode({ condition, binding, onChange, onRemove }: {
  condition: Condition; binding: Binding | undefined;
  onChange: (c: Condition) => void; onRemove: () => void;
}) {
  if (condition.kind === "time_range") {
    return (
      <Node onRemove={onRemove}>
        <b>Time</b>
        <span style={{ color: "var(--dim)" }}>between</span>
        <input style={{ width: 80 }} value={condition.after}
               onChange={(e) => onChange({ ...condition, after: e.target.value })} />
        <span style={{ color: "var(--dim)" }}>and</span>
        <input style={{ width: 80 }} value={condition.before}
               onChange={(e) => onChange({ ...condition, before: e.target.value })} />
      </Node>
    );
  }
  return (
    <Node onRemove={onRemove}>
      <b>{binding?.name ?? `device ${condition.binding}`}</b>
      <select value={condition.key}
              onChange={(e) => onChange({ ...condition, key: e.target.value, equals: true })}>
        {(binding?.states ?? [{ key: condition.key, type: "bool" }]).map((s) => (
          <option key={s.key} value={s.key}>{s.key}</option>
        ))}
      </select>
      <span style={{ color: "var(--dim)" }}>is</span>
      <ValueInput type={typeOf(binding, condition.key)} value={condition.equals}
                  onChange={(v) => onChange({ ...condition, equals: v })} />
    </Node>
  );
}

function ActionNode({ action, binding, room, roomCommands, onChange, onRemove }: {
  action: Action; binding: Binding | undefined; room: Room | undefined; roomCommands: string[];
  onChange: (a: Action) => void; onRemove: () => void;
}) {
  // Only what this device actually supports — the same resolved contract a voice command is
  // held to, so a rule cannot be built that the hardware would refuse.
  const commands = action.kind === "device"
    ? (binding?.commands ?? [])
    : roomCommands.map((name) => ({ name, signature: name }));
  const signature = commands.find((c) => c.name === action.command)?.signature ?? action.command;
  const params = parseSignature(signature);

  return (
    <Node onRemove={onRemove}>
      <b>{action.kind === "device" ? binding?.name ?? `device ${action.binding}` : room?.title ?? "room"}</b>
      <select value={action.command}
              onChange={(e) => onChange({ ...action, command: e.target.value, args: undefined })}>
        {commands.map((c) => <option key={c.name} value={c.name}>{c.name}</option>)}
      </select>
      {params.map((p) => (
        <span key={p.name} className="row" style={{ gap: 5 }}>
          <span style={{ color: "var(--dim)", fontSize: 12 }}>{p.name}{p.optional ? "?" : ""}</span>
          {p.values.length > 0 ? (
            <select value={String(action.args?.[p.name] ?? "")}
                    onChange={(e) => onChange({ ...action, args: setArg(action.args, p.name, e.target.value) })}>
              <option value="">—</option>
              {p.values.map((v) => <option key={v} value={v}>{v}</option>)}
            </select>
          ) : (
            <input style={{ width: 90 }} type={p.min !== undefined ? "number" : "text"}
                   min={p.min} max={p.max}
                   value={String(action.args?.[p.name] ?? "")}
                   onChange={(e) => onChange({
                     ...action,
                     args: setArg(action.args, p.name, e.target.value, p.min !== undefined),
                   })} />
          )}
        </span>
      ))}
    </Node>
  );
}

/** An empty field means "do not send this argument" — an optional one stays optional, and a
 *  required one is caught by the controller with the contract's own wording. */
function setArg(args: Record<string, unknown> | undefined, name: string, raw: string, numeric = false) {
  const next = { ...(args ?? {}) };
  if (raw === "") delete next[name];
  else next[name] = numeric || (raw !== "" && !Number.isNaN(Number(raw))) ? Number(raw) : raw;
  return Object.keys(next).length > 0 ? next : undefined;
}

function ValueInput({ type, value, onChange }: {
  type: string; value: unknown; onChange: (v: unknown) => void;
}) {
  if (type === "bool") {
    return (
      <select value={String(value === true)} onChange={(e) => onChange(e.target.value === "true")}>
        <option value="true">true</option>
        <option value="false">false</option>
      </select>
    );
  }
  const numeric = type !== "string" && type !== "string_list";
  return (
    <input style={{ width: 90 }} type={numeric ? "number" : "text"}
           value={value === undefined || value === null ? "" : String(value)}
           onChange={(e) => onChange(numeric ? Number(e.target.value) : e.target.value)} />
  );
}
