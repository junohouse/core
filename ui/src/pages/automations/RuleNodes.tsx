import type { ReactNode } from "react";
import type { Binding, Room } from "../../api";
import {
  parseSignature, type Action, type Cmp, type Condition, type SunEvent, type Trigger,
} from "../../lib/doc";
import { Tip } from "../../components/Dialogs";
import { commandName, eventName, stateName, typeOf } from "./bindings";

/** One row of a rule: a trigger, a condition, a logic group or an action.
 *
 *  Every one of these is built from the device's own contract — what it reports, what it can
 *  be told, and the range each argument takes — so a proxy written tomorrow is editable the
 *  day it lands without anybody touching this file.
 */

function Node({ children, onRemove, drag }: {
  children: ReactNode; onRemove: () => void; drag: string;
}) {
  return (
    <div className="rule-node" draggable
         onDragStart={(e) => { e.stopPropagation(); e.dataTransfer.setData("text/plain", drag); }}>
      <Tip text="Drag to reorder"><span className="grip">⠿</span></Tip>
      {/* The fields wrap; the grip and the remove button do not, so a long node still reads
          as one row with its handle at one end and its ✕ at the other. */}
      <div className="rule-body">{children}</div>
      <button className="act danger" style={{ padding: "2px 8px" }} onClick={onRemove}>✕</button>
    </div>
  );
}

const DAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

export function TriggerNode({ trigger, binding, onChange, onRemove, drag }: {
  trigger: Trigger; binding: Binding | undefined;
  onChange: (t: Trigger) => void; onRemove: () => void; drag: string;
}) {
  // The scheduler: a time, and the days it applies to. No days at all means every day, which
  // is what most rules want and what the engine treats an empty list as.
  if (trigger.kind === "time") {
    const days = trigger.days ?? [];
    return (
      <Node onRemove={onRemove} drag={drag}>
        <b>At</b>
        <input type="time" style={{ width: 110 }} value={trigger.at}
               onChange={(e) => onChange({ ...trigger, at: e.target.value })} />
        <DayPicker days={days} onChange={(next) => onChange({ ...trigger, days: next })} />
      </Node>
    );
  }

  // Sunrise or sunset, give or take. The minute it means moves through the year, which is
  // exactly why a rule about dusk should say "sunset" rather than the time it is tonight.
  if (trigger.kind === "sun") {
    const days = trigger.days ?? [];
    const offset = trigger.offset ?? 0;
    return (
      <Node onRemove={onRemove} drag={drag}>
        <b>At</b>
        <input type="number" step={5} style={{ width: 70 }} value={offset}
               onChange={(e) => onChange({ ...trigger, offset: Number(e.target.value) || 0 })} />
        <span style={{ color: "var(--dim)" }}>
          minutes {offset < 0 ? "before" : "after"}
        </span>
        <select value={trigger.event}
                onChange={(e) => onChange({ ...trigger, event: e.target.value as SunEvent })}>
          <option value="sunset">sunset</option>
          <option value="sunrise">sunrise</option>
        </select>
        <DayPicker days={days}
                   onChange={(next) => onChange({ ...trigger, days: next })} />
      </Node>
    );
  }

  const name = binding?.name ?? `device ${trigger.binding}`;
  return (
    <Node onRemove={onRemove} drag={drag}>
      <b>{name}</b>
      {trigger.kind === "state" ? (
        <>
          <span style={{ color: "var(--dim)" }}>{stateName(binding, trigger.key)} becomes</span>
          <ValueInput type={typeOf(binding, trigger.key)} value={trigger.to}
                      onChange={(v) => onChange({ ...trigger, to: v })} />
          {/* A number can be crossed rather than hit. "Above 24" was previously unsayable as
              a trigger, so a thermostat rule had to fire on every reading and let a condition
              do the real work. Boolean keys keep the two that mean anything. */}
          {typeOf(binding, trigger.key) !== "bool" && (
            <select value={trigger.op ?? "eq"}
                    onChange={(e) => onChange({ ...trigger, op: e.target.value as Cmp })}>
              {OPS.map(([op, label]) => <option key={op} value={op}>{label}</option>)}
            </select>
          )}
        </>
      ) : trigger.kind === "state_for" ? (
        <>
          <span style={{ color: "var(--dim)" }}>{stateName(binding, trigger.key)} has been</span>
          <ValueInput type={typeOf(binding, trigger.key)} value={trigger.to}
                      onChange={(v) => onChange({ ...trigger, to: v ?? false })} />
          <span style={{ color: "var(--dim)" }}>for</span>
          <input type="number" min={1} step={1} style={{ width: 70 }}
                 value={Math.round(trigger.for_seconds / 60)}
                 onChange={(e) => onChange({
                   ...trigger,
                   for_seconds: Math.max(1, Number(e.target.value) || 1) * 60,
                 })} />
          <span style={{ color: "var(--dim)" }}>minutes</span>
        </>
      ) : (
        <span style={{ color: "var(--dim)" }}>{eventName(binding, trigger.name)}</span>
      )}
    </Node>
  );
}

/** The days a scheduled rule runs on. None selected means every day — what most rules want, and
 *  what the engine treats an empty list as. */
function DayPicker({ days, onChange }: {
  days: number[]; onChange: (next: number[] | undefined) => void;
}) {
  return (
    <>
      <span style={{ color: "var(--dim)" }}>{days.length === 0 ? "every day" : "on"}</span>
      <span className="row" style={{ gap: 4 }}>
        {DAYS.map((label, d) => (
          <Tip key={d} text={label}>
          <button className={"act" + (days.includes(d) ? " primary" : "")}
                  style={{ padding: "2px 7px", opacity: days.length === 0 || days.includes(d) ? 1 : .45 }}
                  onClick={() => {
                    const next = days.includes(d)
                      ? days.filter((x) => x !== d)
                      : [...days, d].sort();
                    onChange(next.length > 0 ? next : undefined);
                  }}>
            {label[0]}
          </button>
          </Tip>
        ))}
      </span>
    </>
  );
}

/** Written the way the rule reads: "temperature_c is above 21". */
const OPS: [Cmp, string][] = [
  ["eq", "is"], ["ne", "is not"], ["gt", "is above"], ["gte", "is at least"],
  ["lt", "is below"], ["lte", "is at most"],
];

export function ConditionNode({ condition, binding, onChange, onRemove, drag }: {
  condition: Condition; binding: Binding | undefined;
  onChange: (c: Condition) => void; onRemove: () => void; drag: string;
}) {
  if (condition.kind === "time_range") {
    return (
      <Node onRemove={onRemove} drag={drag}>
        <b>Time</b>
        <span style={{ color: "var(--dim)" }}>between</span>
        <input type="time" style={{ width: 110 }} value={condition.after}
               onChange={(e) => onChange({ ...condition, after: e.target.value })} />
        <span style={{ color: "var(--dim)" }}>and</span>
        <input type="time" style={{ width: 110 }} value={condition.before}
               onChange={(e) => onChange({ ...condition, before: e.target.value })} />
      </Node>
    );
  }
  // "While it is dark" is the window nearly every lighting rule wants, and the one a pair of
  // typed times gets wrong for half the year.
  if (condition.kind === "sun_range") {
    const pick = (which: "after" | "before") => (
      <select value={condition[which]}
              onChange={(e) => onChange({ ...condition, [which]: e.target.value as SunEvent })}>
        <option value="sunset">sunset</option>
        <option value="sunrise">sunrise</option>
      </select>
    );
    return (
      <Node onRemove={onRemove} drag={drag}>
        <b>Daylight</b>
        <span style={{ color: "var(--dim)" }}>between</span>
        {pick("after")}
        <span style={{ color: "var(--dim)" }}>and</span>
        {pick("before")}
      </Node>
    );
  }
  if (condition.kind !== "state") return null;
  return (
    <Node onRemove={onRemove} drag={drag}>
      <b>{binding?.name ?? `device ${condition.binding}`}</b>
      <span style={{ color: "var(--dim)" }}>{stateName(binding, condition.key)}</span>
      {/* Ordering only means something for a number: a temperature is never exactly 21.5. */}
      <select value={condition.op ?? "eq"}
              onChange={(e) => onChange({ ...condition, op: e.target.value as Cmp })}>
        {(typeOf(binding, condition.key) === "bool" ? OPS.slice(0, 2) : OPS).map(([op, label]) => (
          <option key={op} value={op}>{label}</option>
        ))}
      </select>
      {/* A condition has to test something; an empty box is a half-typed value, not "any". */}
      <ValueInput type={typeOf(binding, condition.key)} value={condition.value}
                  placeholder="value"
                  onChange={(v) => onChange({ ...condition, value: v ?? "" })} />
    </Node>
  );
}

/** A logic block: a box with its own drop zone, holding whatever is dragged inside it. */
export function GroupNode({ group, children, onChange, onRemove, drag, dropProps }: {
  group: Condition; children: ReactNode; onChange: (c: Condition) => void; onRemove: () => void;
  drag: string; over: number[] | null; dropProps: Record<string, unknown>;
}) {
  const kind = group.kind;
  return (
    <div className="rule-node group-node" draggable
         onDragStart={(e) => { e.stopPropagation(); e.dataTransfer.setData("text/plain", drag); }}
         {...dropProps}>
      <div className="group-head">
        <Tip text="Drag to reorder"><span className="grip">⠿</span></Tip>
        {kind === "not" ? <b>Not</b> : (
          <select value={kind} style={{ padding: "2px 7px" }}
                  onChange={(e) => onChange({ ...group, kind: e.target.value as "all" | "any" } as Condition)}>
            <option value="all">All of</option>
            <option value="any">Any of</option>
          </select>
        )}
        <span style={{ color: "var(--dim)", fontSize: 12 }}>
          {kind === "all" ? "every one must hold"
            : kind === "any" ? "one of these is enough" : "the opposite of what is inside"}
        </span>
        <button className="act danger spread" style={{ padding: "2px 8px" }} onClick={onRemove}>✕</button>
      </div>
      {children}
    </div>
  );
}

export function ActionNode({ action, binding, room, roomCommands, onChange, onRemove, drag }: {
  action: Action; binding: Binding | undefined; room: Room | undefined; roomCommands: string[];
  onChange: (a: Action) => void; onRemove: () => void; drag: string;
}) {
  // Only what this device actually supports — the same resolved contract a voice command is
  // held to, so a rule cannot be built that the hardware would refuse.
  const commands = action.kind === "device"
    ? (binding?.commands ?? [])
    : roomCommands.map((name) => ({ name, signature: name }));
  const signature = commands.find((c) => c.name === action.command)?.signature ?? action.command;
  const params = parseSignature(signature);

  return (
    <Node onRemove={onRemove} drag={drag}>
      <b>{action.kind === "device" ? binding?.name ?? `device ${action.binding}` : room?.title ?? "room"}</b>
      <span style={{ color: "var(--dim)" }}>
        {action.kind === "device" ? commandName(binding, action.command) : action.command}
      </span>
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
