import { useState, type ReactNode } from "react";
import { Clock, PanelsTopLeft } from "lucide-react";
import { api, type Automation, type Binding, type Device, type Project, type Room } from "./api";
import { classIcon } from "./composer";
import {
  emptyDoc, fromServer, parseSignature, toYaml,
  type Action, type Condition, type Doc, type Trigger,
} from "./doc";

type Refresh = () => void;
type Zone = "when" | "if" | "then";

/** A palette entry. `drag` is the whole payload — what it becomes depends on the zone it
 *  lands in, which is [`Editor.add`]'s job. */
type Item = { drag: string; label: string; sub: string; title?: string };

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
            Everything in the house is on the right, with what each device reports and what it
            can be told to do underneath. Drag a report into <b>When</b> to start a rule and a
            command into <b>Then</b> to program what happens. One document for this editor, the
            assistant and a text file — every action is checked against the same device
            contracts, so a rule that cannot run cannot be saved.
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
                <button className="act" onClick={() => { setErr(null); setDoc(fromServer(a.doc)); }}>Edit</button>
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

  const bindings = project.devices.flatMap((d) => d.bindings);
  const bindingOf = (id: number) => bindings.find((b) => b.id === id);
  // Bindings are named for what they do ("Occupancy"), which is ambiguous across a house
  // until you say which device it belongs to.
  const deviceOf = (b: Binding) => project.devices.find((d) => d.bindings.includes(b));
  const roomOf = (id: number) => project.rooms.find((r) => r.id === id);
  const roomCommands = project.proxies.find((p) => p.name === "room")?.commands ?? [];

  const items: Item[] = [
    ...bindings.map((b): Item => ({
      drag: `binding:${b.id}`, label: b.name,
      sub: [deviceOf(b)?.name, b.kind, b.room].filter(Boolean).join(" · "),
    })),
    ...project.rooms.map((r): Item => ({
      drag: `room:${r.id}`, label: r.title, sub: `room · ${r.bindings.length} devices`,
    })),
    { drag: "time", label: "Time window", sub: "only between two times" },
  ];

  /** One place decides what a dropped thing becomes, so the tree, the whole-device drag and
   *  the keyboard fallback all go through it.
   *
   *  Payloads are `<what>:<id>[:<name>]` — a leaf of the tree names exactly which state,
   *  event or command it is, while a device or room row leaves that to the node's dropdowns. */
  function add(zone: Zone, payload: string) {
    onError(null);
    const [what, rawId, name = ""] = payload.split(":");
    const id = Number(rawId);
    const b = what === "binding" || what === "state" || what === "event" || what === "cmd"
      ? bindingOf(id) : undefined;
    const r = what === "room" || what === "roomcmd" ? roomOf(id) : undefined;
    // The value a trigger or condition defaults to: `true` reads as "detected", "on", "locked".
    // Anything numeric has no sensible default, and no value means "whenever it changes".
    const value = (key: string) => typeOf(b, key) === "bool" ? true : undefined;

    if (zone === "when") {
      if (what === "cmd") return onError(`\`${name}\` is something a device does, not something it reports — drop it in Then.`);
      if (!b) return onError("A rule starts with a device reporting something. Rooms and time windows go in If.");
      if (what === "event") {
        return setDoc({ ...doc, trigger: [...doc.trigger, { kind: "event", binding: b.id, name }] });
      }
      const key = name || defaultKey(b);
      return setDoc({
        ...doc,
        trigger: [...doc.trigger, { kind: "state", binding: b.id, key, to: value(key) }],
      });
    }
    if (zone === "if") {
      if (what === "time") {
        return setDoc({
          ...doc,
          condition: [...doc.condition, { kind: "time_range", after: "22:00", before: "06:00" }],
        });
      }
      // An event is a moment, not a state — there is nothing to still be true later.
      if (what === "event") return onError(`\`${name}\` happens and is over; a condition tests a state that lasts.`);
      if (what === "cmd" || !b) return onError("A condition tests a device's state, or a time window.");
      const key = name || defaultKey(b);
      return setDoc({
        ...doc,
        // A number has to be typed in; only a boolean has an obvious value to test for.
        condition: [...doc.condition, { kind: "state", binding: b.id, key, equals: value(key) ?? "" }],
      });
    }
    if (what === "state" || what === "event") {
      return onError(`\`${name}\` is something the house reports, not something it can do — drop it in When.`);
    }
    if (b) {
      const command = name || b.commands[0]?.name;
      if (!command) return onError(`${b.name} takes no commands, so nothing can be done to it.`);
      return setDoc({ ...doc, action: [...doc.action, { kind: "device", binding: b.id, command }] });
    }
    if (r) {
      const command = name || roomCommands[0];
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
          {items.map((i) => (
            <option key={i.drag} value={i.drag}>{i.label} — {i.sub}</option>
          ))}
        </select>
      </div>
      {body}
    </div>
  );

  const empty = <p className="empty" style={{ margin: "6px 0 0", fontSize: 13 }}>Drop something here.</p>;

  return (
    <div className="scaffold" style={{ marginTop: 16, gridTemplateColumns: "1fr 300px" }}>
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

      {/* The tree is taller than the canvas and you drag out of it constantly, so it scrolls
          on its own rather than dragging the whole page around. */}
      <aside style={{ position: "sticky", top: 0, maxHeight: "calc(100vh - 96px)",
                      overflowY: "auto" }}>
        <h2 style={{ marginTop: 4 }}>System</h2>
        <p style={{ color: "var(--dim)", fontSize: 12, margin: "0 0 8px" }}>
          What each device reports, and what it can be told to do. Drag a line into a zone.
        </p>
        <DeviceTree project={project} />
      </aside>
    </div>
  );
}

/** The house as a tree, the same shape as System Design: rooms, the devices in them, and
 *  under each device everything it reports and everything it can be told to do. Every line is
 *  draggable — the leaves say exactly which state, event or command they are, so dropping one
 *  builds the rule directly rather than leaving you to pick it again from a dropdown. */
function DeviceTree({ project }: { project: Project }) {
  const [filter, setFilter] = useState("");
  const [toggled, setToggled] = useState<Set<string>>(new Set());
  const q = filter.trim().toLowerCase();

  // Rooms start open, devices closed: the list of what is in the house, then the detail of one
  // device when you ask for it. Filtering opens everything, or matches would stay hidden.
  const isOpen = (id: string) =>
    q !== "" || (toggled.has(id) !== id.startsWith("room:"));
  const toggle = (id: string) => setToggled((prev) => {
    const next = new Set(prev);
    next.has(id) ? next.delete(id) : next.add(id);
    return next;
  });

  const roomOf = (d: Device) =>
    project.rooms.find((r) => d.bindings.some((b) => r.bindings.includes(b.id)));

  const leaves = (b: Binding): Item[] => [
    ...b.states.map((s): Item => ({ drag: `state:${b.id}:${s.key}`, label: s.key, sub: s.type })),
    ...b.events.map((n): Item => ({ drag: `event:${b.id}:${n}`, label: n, sub: "event" })),
    // Parameter names only: a contract's allowed values can be a dozen strings long, and the
    // node you drop this into offers them as a dropdown anyway. The full signature is the
    // hover text.
    ...b.commands.map((c): Item => {
      const params = parseSignature(c.signature);
      return {
        drag: `cmd:${b.id}:${c.name}`, label: c.name, title: c.signature,
        sub: params.length === 0 ? "do"
          : `(${params.map((p) => p.name + (p.optional ? "?" : "")).join(", ")})`,
      };
    }),
  ];
  const hit = (s: string) => s.toLowerCase().includes(q);
  const shown = (b: Binding) => q === "" ? leaves(b) : leaves(b).filter((l) => hit(l.label));
  // A device stays in a filtered tree if it matches itself or anything under it.
  const keep = (d: Device) => q === "" || hit(d.name)
    || d.bindings.some((b) => hit(b.name) || shown(b).length > 0);

  const unplaced = project.devices.filter((d) => !roomOf(d)).filter(keep);

  const branch = (d: Device) => (
    <DeviceBranch key={d.id} device={d} open={isOpen(`dev:${d.id}`)}
                  onToggle={() => toggle(`dev:${d.id}`)} shown={shown} />
  );

  return (
    <>
      <input style={{ width: "100%", marginBottom: 8 }} placeholder="Filter"
             value={filter} onChange={(e) => setFilter(e.target.value)} />
      <div className="tw">
        {project.rooms.map((room) => {
          const devices = project.devices.filter((d) => roomOf(d)?.id === room.id).filter(keep);
          if (q !== "" && devices.length === 0 && !hit(room.title)) return null;
          const open = isOpen(`room:${room.id}`);
          return (
            <div key={room.id}>
              <Row depth={0} open={open} onToggle={() => toggle(`room:${room.id}`)}
                   drag={`room:${room.id}`}
                   icon={<PanelsTopLeft size={13} strokeWidth={1.8} />}
                   label={room.title} meta={`${devices.length}`} />
              {open && devices.map(branch)}
            </div>
          );
        })}

        {unplaced.length > 0 && (
          <>
            <Row depth={0} icon={<PanelsTopLeft size={13} strokeWidth={1.8} />}
                 label="Not in a room" meta={`${unplaced.length}`} />
            {unplaced.map(branch)}
          </>
        )}

        <Row depth={0} drag="time" icon={<Clock size={13} strokeWidth={1.8} />}
             label="Time window" meta="condition" />
      </div>
    </>
  );
}

type RowProps = {
  depth: number; icon: ReactNode; label: string; meta: string;
  drag?: string; open?: boolean; onToggle?: () => void; title?: string;
};

function Row({ depth, icon, label, meta, drag, open, onToggle, title }: RowProps) {
  return (
    <div className="tw-row" style={{ paddingLeft: 4 + depth * 14 }}
         draggable={drag !== undefined}
         title={title ?? (drag ? "Drag into When, If or Then" : undefined)}
         onDragStart={(e) => drag && e.dataTransfer.setData("text/plain", drag)}
         onClick={onToggle}>
      <span className="tw-tw">{open === undefined ? "" : open ? "▾" : "▸"}</span>
      <span className="tw-ic">{icon}</span>
      <span className="tw-label">{label}</span>
      {/* A signature can be longer than the panel; the name matters more than the detail. */}
      <span className="tw-meta" style={{ maxWidth: "55%", overflow: "hidden",
                                         textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
        {meta}
      </span>
    </div>
  );
}

/** One device: its bindings when it has more than one, and their leaves. */
function DeviceBranch({ device, open, onToggle, shown }: {
  device: Device; open: boolean; onToggle: () => void; shown: (b: Binding) => Item[];
}) {
  const single = device.bindings.length === 1;
  return (
    <>
      <Row depth={1} open={open} onToggle={onToggle}
           drag={single ? `binding:${device.bindings[0].id}` : undefined}
           icon={classIcon(device.bindings[0]?.kind ?? "", 13)}
           label={device.name}
           meta={device.bindings.map((b) => b.state).filter((s) => s !== "—")[0] ?? ""} />
      {open && device.bindings.map((b) => (
        <div key={b.id}>
          {!single && (
            <Row depth={2} drag={`binding:${b.id}`} icon={classIcon(b.kind, 12)}
                 label={b.name} meta={b.kind} />
          )}
          {shown(b).map((l) => (
            <Row key={l.drag} depth={single ? 2 : 3} drag={l.drag} title={l.title}
                 icon={<span style={{ color: "var(--dim)" }}>·</span>}
                 label={l.label} meta={l.sub} />
          ))}
        </div>
      ))}
    </>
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
                  onChange={(e) => onChange({
                    ...trigger, key: e.target.value,
                    to: typeOf(binding, e.target.value) === "bool" ? true : undefined,
                  })}>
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
              onChange={(e) => onChange({
                ...condition, key: e.target.value,
                equals: typeOf(binding, e.target.value) === "bool" ? true : "",
              })}>
        {(binding?.states ?? [{ key: condition.key, type: "bool" }]).map((s) => (
          <option key={s.key} value={s.key}>{s.key}</option>
        ))}
      </select>
      <span style={{ color: "var(--dim)" }}>is</span>
      {/* A condition has to test something; an empty box is a half-typed value, not "any". */}
      <ValueInput type={typeOf(binding, condition.key)} value={condition.equals}
                  placeholder="value"
                  onChange={(v) => onChange({ ...condition, equals: v ?? "" })} />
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

function ValueInput({ type, value, onChange, placeholder = "any" }: {
  type: string; value: unknown; onChange: (v: unknown) => void; placeholder?: string;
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
  // Empty means no particular value — for a trigger that is "whenever it changes", which is
  // what the engine does with a missing `to`.
  return (
    <input style={{ width: 90 }} type={numeric ? "number" : "text"} placeholder={placeholder}
           value={value === undefined || value === null ? "" : String(value)}
           onChange={(e) => onChange(
             e.target.value === "" ? undefined
               : numeric ? Number(e.target.value) : e.target.value,
           )} />
  );
}
