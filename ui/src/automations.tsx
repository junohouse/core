import { Fragment, useEffect, useRef, useState, type ReactNode } from "react";
import {
  Braces, CalendarClock, Clock, PanelsTopLeft, Parentheses, Slash, Sunset,
} from "lucide-react";
import {
  api, type Automation, type Binding, type Device, type Project, type Regret, type Room,
  type Suggestion, type Unreviewed,
} from "./api";
import { CodeEditor } from "./code";
import { Tip } from "./dialog";
import { classIcon } from "./composer";
import {
  emptyDoc, fromServer, fromYaml, isGroup, parseSignature, toYaml,
  type Action, type Cmp, type Condition, type Doc, type SunEvent, type Trigger,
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

/** What to call a state key, a notification or a command in a rule. Falls back to the wire
 *  name for a device whose contract has not been titled. */
const stateName = (b: Binding | undefined, key: string) =>
  b?.states.find((s) => s.key === key)?.title ?? key;
const eventName = (b: Binding | undefined, name: string) =>
  b?.events.find((e) => e.name === name)?.title ?? name;
const commandName = (b: Binding | undefined, command: string) =>
  b?.commands.find((c) => c.name === command)?.title ?? command;

// ---------------------------------------------------------------------------------------
// Lists and condition trees. A path addresses a condition wherever it is nested: [1, 0] is
// the first thing inside the second condition.
// ---------------------------------------------------------------------------------------

const insert = <T,>(list: T[], index: number, item: T): T[] =>
  [...list.slice(0, index), item, ...list.slice(index)];

const drop = <T,>(list: T[], index: number): T[] => list.filter((_, i) => i !== index);

/** Move within a list. The index is where the line was drawn, which is one further along than
 *  the destination once the dragged node itself is taken out. */
function reorder<T>(list: T[], from: number, to: number): T[] {
  return insert(drop(list, from), from < to ? to - 1 : to, list[from]);
}

const childrenOf = (c: Condition): Condition[] =>
  isGroup(c) ? c.of : c.kind === "not" ? [c.of] : [];

const withChildren = (c: Condition, kids: Condition[]): Condition =>
  isGroup(c) ? { ...c, of: kids }
    : c.kind === "not" ? { ...c, of: kids[0] ?? { kind: "all", of: [] } }
      : c;

function condAt(list: Condition[], path: number[]): Condition | undefined {
  const [head, ...rest] = path;
  const here = list[head];
  return rest.length === 0 ? here : here && condAt(childrenOf(here), rest);
}

/** Rewrite the list with `edit` applied to the branch `path` points into. One recursion
 *  serves insert, remove and replace, so nesting cannot behave differently at depth. */
function editAt(
  list: Condition[], path: number[], edit: (kids: Condition[], index: number) => Condition[],
): Condition[] {
  const [head, ...rest] = path;
  if (rest.length === 0) return edit(list, head);
  const here = list[head];
  if (!here) return list;
  return list.map((c, i) =>
    i === head ? withChildren(here, editAt(childrenOf(here), rest, edit)) : c);
}

const insertCond = (list: Condition[], path: number[], item: Condition) =>
  editAt(list, path, (kids, i) => insert(kids, i, item));
const removeCond = (list: Condition[], path: number[]) =>
  editAt(list, path, (kids, i) => drop(kids, i));
const replaceCond = (list: Condition[], path: number[], next: Condition) =>
  editAt(list, path, (kids, i) => kids.map((c, j) => (j === i ? next : c)));

const samePath = (a: number[], b: number[]) =>
  a.length === b.length && a.every((x, i) => x === b[i]);

// ---------------------------------------------------------------------------------------

export function AutomationsPane({ project, refresh }: { project: Project; refresh: Refresh }) {
  const [doc, setDoc] = useState<Doc | null>(null);
  /** A new rule starts by finding the thing that sets it off; everything else follows. */
  const [picking, setPicking] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  const [noticed, setNoticed] = useState<Noticed | null>(null);
  const [waiting, setWaiting] = useState<Unreviewed[]>([]);
  const [regrets, setRegrets] = useState<Regret[]>([]);

  // What the house has noticed, and which existing rules keep being undone. Fetched here
  // rather than folded into `/project`, because mining reads a month of history and the
  // configurator's project poll runs constantly.
  useEffect(() => {
    let live = true;
    api.suggestions()
      .then((r) => live && setNoticed(r.error ? null : r))
      .catch(() => {});
    api.automations()
      .then((r) => live && setRegrets(r.regrets ?? []))
      .catch(() => {});
    api.unreviewed()
      .then((r) => live && setWaiting(r.routines ?? []))
      .catch(() => {});
    return () => { live = false; };
  }, [project.automations.length]);

  async function remove(a: Automation) {
    const r = await api.call("delete_automation", { automation: String(a.id) });
    if (r.error) setErr(String(r.error)); else refresh();
  }

  async function toggle(a: Automation) {
    const r = await api.saveAutomation({ ...a.doc, enabled: !a.enabled });
    if (r.error) setErr(r.error); else refresh();
  }

  function close() { setDoc(null); setPicking(false); setErr(null); }

  if (picking) {
    return (
      <TriggerPicker project={project}
                     onPick={(trigger) => {
                       setDoc({ ...(doc ?? emptyDoc()), trigger: [...(doc?.trigger ?? []), trigger] });
                       setPicking(false);
                     }}
                     onCancel={() => (doc ? setPicking(false) : close())} />
    );
  }

  return (
    <>
      <div className="row between">
        <h1>Automations</h1>
        <button className="act primary" onClick={() => {
          if (doc) return close();
          setErr(null); setDoc(null); setPicking(true);
        }}>
          {doc ? "Cancel" : "New rule"}
        </button>
      </div>
      {err && <p className="err" style={{ marginTop: 10 }}>{err}</p>}

      {doc && (
        <Editor project={project} doc={doc} setDoc={setDoc}
                onAddTrigger={() => setPicking(true)}
                onSaved={() => { close(); refresh(); }} onError={setErr} />
      )}

      {!doc && waiting.length > 0 && <AwaitingReview routines={waiting} />}

      {!doc && (
        <Noticing noticed={noticed}
                  onEdit={(d) => { setErr(null); setDoc(fromServer(d)); }}
                  onChanged={() => {
                    api.suggestions().then((r) => setNoticed(r.error ? null : r)).catch(() => {});
                    refresh();
                  }}
                  onError={setErr} />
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
            {/* A rule whose every firing is reversed by hand is a rule nobody wanted. Shown
                here rather than on a page of its own, because the place you decide to keep a
                rule is the place you are already looking at it. */}
            {regrets.filter((r) => r.automation === a.id).map((r) => (
              <p className="err" key={r.automation} style={{ marginTop: 8, fontSize: 12 }}>
                {r.note}
              </p>
            ))}
          </div>
        ))}
      </div>
    </>
  );
}

type Noticed = {
  suggestions: Suggestion[];
  events: number;
  observed_days: number;
  window_days: number;
};

/** Routines the miner found that nothing has reviewed yet.
 *
 *  Shown so a silent house is legible. Without this panel, a controller whose reviewer is not
 *  configured looks exactly like a controller that has noticed nothing — and the difference is a
 *  missing API key rather than a household with no habits. */
function AwaitingReview({ routines }: { routines: Unreviewed[] }) {
  return (
    <div className="card" style={{ marginTop: 18 }}>
      <h3>
        Waiting to be reviewed
        <span className="tag">{routines.length}</span>
      </h3>
      <p>
        The house has noticed these and is holding them back until they have been checked against
        the rooms they touch. Nobody has been asked about them.
      </p>
      <div style={{ marginTop: 10 }}>
        {routines.map((r) => (
          <p key={r.id} style={{ fontSize: 12, marginTop: 6 }}>
            {r.rule}
            <span className="tag">{r.confidence}%</span>
            <br />
            <span style={{ color: "var(--dim)" }}>because {r.evidence}</span>
          </p>
        ))}
      </div>
    </div>
  );
}

/** What the house has worked out on its own.
 *
 *  Three things it must do, in order of how badly their absence hurts. **Say the evidence** —
 *  a suggestion without it is the controller telling somebody what they do. **Offer Edit as
 *  plainly as Accept** — the whole payoff of one automation format is that the miner's rule
 *  opens in the same editor as a hand-built one. And **explain an empty list**, because for
 *  the first fortnight of a new controller there is genuinely nothing to say, and a bare
 *  heading over blank space reads as broken rather than as patient.
 */
function Noticing({ noticed, onEdit, onChanged, onError }: {
  noticed: Noticed | null;
  onEdit: (doc: Doc) => void;
  onChanged: () => void;
  onError: (e: string) => void;
}) {
  const [busy, setBusy] = useState<number | null>(null);

  // No store, or the endpoint is not there. Nothing to say, and nothing worth an error.
  if (!noticed) return null;

  async function act(id: number, what: "accept" | "dismiss" | "snooze") {
    setBusy(id);
    try {
      const r = what === "accept"
        ? await api.acceptSuggestion(id)
        : await api.dismissSuggestion(id, what === "snooze" ? 30 : undefined);
      if (r.error) onError(String(r.error));
      else onChanged();
    } finally {
      setBusy(null);
    }
  }

  if (noticed.suggestions.length === 0) {
    // Watched long enough to have an opinion, and has none. Say so rather than showing nothing.
    if (noticed.observed_days < 7 || noticed.events < 100) {
      return (
        <div className="card" style={{ marginTop: 18 }}>
          <h3>Still learning this house</h3>
          <p>
            Juno watches what people do and offers rules they already follow by hand.
            {noticed.observed_days > 0
              ? ` It has ${noticed.observed_days} day${noticed.observed_days === 1 ? "" : "s"} of history so far`
              : " It has no history yet"}
              {" "}— about a fortnight is enough for the first suggestions.
          </p>
        </div>
      );
    }
    return null;
  }

  return (
    <div style={{ marginTop: 18 }}>
      <div className="row between">
        <h2>Noticed in this house</h2>
        <button className="act" onClick={() => {
          api.refreshSuggestions().then(onChanged).catch(() => {});
        }}>Look again</button>
      </div>
      {noticed.suggestions.map((s) => (
        <div className="card" key={s.id}>
          <h3>
            {s.summary}
            <span className="tag">{s.confidence}% of the time</span>
            <span className="spread row">
              <button className="act primary" disabled={busy === s.id}
                      onClick={() => act(s.id, "accept")}>
                Add this rule
              </button>
              {/* As prominent as Accept on purpose. A mined rule is a starting point, and the
                  delay or the room is exactly the kind of thing somebody will want to nudge
                  before living with it. */}
              <button className="act" disabled={busy === s.id}
                      onClick={() => onEdit({ ...s.doc, id: undefined })}>
                Edit first
              </button>
              <button className="act" disabled={busy === s.id}
                      onClick={() => act(s.id, "snooze")}>Not now</button>
              <button className="act danger" disabled={busy === s.id}
                      onClick={() => act(s.id, "dismiss")}>No</button>
            </span>
          </h3>
          {/* The reason it is being offered. Without this the panel is a machine issuing
              instructions; with it, it is showing its working. */}
          <p>Because {s.evidence}.</p>
          {/* What the reviewer made of it, and — when it amended something — the fact that what
              is on offer is not quite what the arithmetic produced. Worth showing: an installer
              debugging a detector wants to know which half made this decision. */}
          {s.review_notes && (
            <p style={{ marginTop: 6, fontSize: 12, color: "var(--dim)" }}>
              Reviewed{s.review === "amended" ? " and adjusted" : ""}: {s.review_notes}
            </p>
          )}
          {s.spoken && (
            <p style={{ marginTop: 6, fontSize: 12, color: "var(--dim)" }}>
              Out loud: <em>&ldquo;{s.spoken}&rdquo;</em>
            </p>
          )}
          <p style={{ marginTop: 6, fontSize: 12 }}>
            seen {s.support}× across {s.days} day{s.days === 1 ? "" : "s"} · {s.kind.replace(/_/g, " ")}
          </p>
        </div>
      ))}
    </div>
  );
}

/** Step one: what sets this rule off. Everything the house can report, in one place, because
 *  choosing the trigger is the decision the whole rule hangs from. */
function TriggerPicker({ project, onPick, onCancel }: {
  project: Project; onPick: (t: Trigger) => void; onCancel: () => void;
}) {
  const bindings = project.devices.flatMap((d) => d.bindings);
  const bindingOf = (id: number) => bindings.find((b) => b.id === id);

  function pick(payload: string) {
    const [what, rawId, name] = payload.split(":");
    if (what === "schedule") return onPick({ kind: "time", at: "07:00" });
    if (what === "sun") return onPick({ kind: "sun", event: "sunset", offset: 0 });
    const b = bindingOf(Number(rawId));
    if (!b) return;
    if (what === "event") return onPick({ kind: "event", binding: b.id, name });
    const key = name || defaultKey(b);
    return onPick({
      kind: "state", binding: b.id, key,
      to: typeOf(b, key) === "bool" ? true : undefined,
    });
  }

  return (
    <>
      <div className="row between">
        <h1>What starts this rule?</h1>
        <button className="act" onClick={onCancel}>Cancel</button>
      </div>

      <div style={{ maxWidth: 620, marginTop: 14 }}>
        <div className="tw" style={{ marginBottom: 14 }}>
          <div className="tw-row" onClick={() => pick("schedule")} style={{ padding: "7px 0" }}>
            <span className="tw-tw" />
            <span className="tw-ic"><CalendarClock size={13} strokeWidth={1.8} /></span>
            <span className="tw-label">A time of day</span>
            <span className="tw-meta">schedule</span>
          </div>
          {/* Offered beside the clock, not buried behind it. Nearly every rule somebody means
              to write about the evening is really about dusk, and dusk is not a time. */}
          <div className="tw-row" onClick={() => pick("sun")} style={{ padding: "7px 0" }}>
            <span className="tw-tw" />
            <span className="tw-ic"><Sunset size={13} strokeWidth={1.8} /></span>
            <span className="tw-label">Sunset or sunrise</span>
            <span className="tw-meta">moves through the year</span>
          </div>
        </div>

        {/* Only what the house can report — a command is not something that happens to you. */}
        <DeviceTree project={project} reportsOnly onPick={pick} />
      </div>
    </>
  );
}

/** Step two: the rule itself. Conditions and actions are dragged in from the right, and the
 *  same document is editable as text. */
function Editor({ project, doc, setDoc, onAddTrigger, onSaved, onError }: {
  project: Project; doc: Doc; setDoc: (d: Doc) => void; onAddTrigger: () => void;
  onSaved: () => void; onError: (e: string | null) => void;
}) {
  const [over, setOver] = useState<{ zone: Zone; path: number[] } | null>(null);
  const [busy, setBusy] = useState(false);
  const [code, setCode] = useState<string | null>(null);
  const [codeError, setCodeError] = useState<string | null>(null);

  const bindings = project.devices.flatMap((d) => d.bindings);
  const bindingOf = (id: number) => bindings.find((b) => b.id === id);
  const roomOf = (id: number) => project.rooms.find((r) => r.id === id);
  const roomCommands = project.proxies.find((p) => p.name === "room")?.commands ?? [];

  /** One place decides what a dropped thing becomes, wherever it came from. Payloads are
   *  `<what>:<id>[:<name>]` for the tree, `block:<kind>` for the logic blocks, and
   *  `node:<zone>:<path>` for something already in the rule. */
  function add(zone: Zone, payload: string, path: number[]) {
    onError(null);
    const [what, rawId, name = ""] = payload.split(":");
    if (what === "node") return move(rawId as Zone, name.split(".").map(Number), zone, path);

    const index = path[path.length - 1];
    const id = Number(rawId);
    const b = ["binding", "state", "event", "cmd"].includes(what) ? bindingOf(id) : undefined;
    const r = what === "room" ? roomOf(id) : undefined;
    const value = (key: string) => typeOf(b, key) === "bool" ? true : undefined;

    if (what === "block") {
      const block: Condition | null =
        rawId === "all" ? { kind: "all", of: [] }
          : rawId === "any" ? { kind: "any", of: [] }
            : rawId === "not" ? { kind: "not", of: { kind: "all", of: [] } }
              : rawId === "time" ? { kind: "time_range", after: "22:00", before: "06:00" }
                // Sunset to sunrise says "while it is dark" and goes on meaning it in October,
                // which a pair of typed times does not.
                : rawId === "dark" ? { kind: "sun_range", after: "sunset", before: "sunrise" }
                  : null;
      if (rawId === "schedule" || rawId === "sun") {
        if (zone !== "when") return onError("A schedule starts a rule — drop it in When.");
        const trigger: Trigger = rawId === "sun"
          ? { kind: "sun", event: "sunset", offset: 0 }
          : { kind: "time", at: "07:00" };
        return setDoc({ ...doc, trigger: insert(doc.trigger, index, trigger) });
      }
      if (!block) return;
      if (zone !== "if") return onError("Logic blocks group conditions — drop them in If.");
      return setDoc({ ...doc, condition: insertCond(doc.condition, path, block) });
    }

    if (zone === "when") {
      if (what === "cmd") return onError(`\`${name}\` is something a device does, not something it reports — drop it in Then.`);
      if (!b) return onError("A rule starts with a device reporting something.");
      if (what === "event") {
        return setDoc({
          ...doc,
          trigger: insert(doc.trigger, index, { kind: "event", binding: b.id, name }),
        });
      }
      const key = name || defaultKey(b);
      return setDoc({
        ...doc,
        trigger: insert(doc.trigger, index, { kind: "state", binding: b.id, key, to: value(key) }),
      });
    }
    if (zone === "if") {
      // An event is a moment, not a state — there is nothing to still be true later.
      if (what === "event") return onError(`\`${name}\` happens and is over; a condition tests a state that lasts.`);
      if (what === "cmd" || !b) return onError("A condition tests a device's state, or a time window.");
      const key = name || defaultKey(b);
      return setDoc({
        ...doc,
        // A number has to be typed in; only a boolean has an obvious value to test for.
        condition: insertCond(doc.condition, path,
          { kind: "state", binding: b.id, key, value: value(key) ?? "" }),
      });
    }
    if (what === "state" || what === "event") {
      return onError(`\`${name}\` is something the house reports, not something it can do — drop it in When.`);
    }
    if (b) {
      const command = name || b.commands[0]?.name;
      if (!command) return onError(`${b.name} takes no commands, so nothing can be done to it.`);
      return setDoc({
        ...doc,
        action: insert(doc.action, index, { kind: "device", binding: b.id, command }),
      });
    }
    if (r) {
      const command = name || roomCommands[0];
      if (!command) return onError("The room contract declares no commands.");
      return setDoc({
        ...doc,
        action: insert(doc.action, index, { kind: "room", room: r.id, command }),
      });
    }
  }

  /** Dragging a node that is already in the rule: reorder it, carry it in or out of a group,
   *  or move it between When and If, which is the one place the same thing means something on
   *  both sides. */
  function move(from: Zone, at: number[], to: Zone, path: number[]) {
    const index = path[path.length - 1];
    if (from === "if" && to === "if") {
      const item = condAt(doc.condition, at);
      if (!item) return;
      // Dropping a group inside itself would take it out of the rule entirely.
      if (at.length < path.length && samePath(at, path.slice(0, at.length))) {
        return onError("A group cannot go inside itself.");
      }
      const parent = at.slice(0, -1);
      const target = samePath(parent, path.slice(0, -1)) && at[at.length - 1] < index
        ? [...path.slice(0, -1), index - 1]
        : path;
      return setDoc({
        ...doc,
        condition: insertCond(removeCond(doc.condition, at), target, item),
      });
    }
    if (from === to) {
      return setDoc(from === "when"
        ? { ...doc, trigger: reorder(doc.trigger, at[0], index) }
        : { ...doc, action: reorder(doc.action, at[0], index) });
    }
    if (from === "when" && to === "if") {
      const t = doc.trigger[at[0]];
      if (t?.kind !== "state") return onError("Only a device's state can also be a condition.");
      return setDoc({
        ...doc,
        trigger: drop(doc.trigger, at[0]),
        condition: insertCond(doc.condition, path,
          { kind: "state", binding: t.binding, key: t.key, value: t.to ?? true }),
      });
    }
    if (from === "if" && to === "when") {
      const c = condAt(doc.condition, at);
      if (c?.kind !== "state") return onError("Only a device's state can also be a trigger.");
      // A trigger fires on the value that arrived; there is no "above" about it.
      if ((c.op ?? "eq") !== "eq") return onError(`\`${c.key}\` is compared, not matched — a trigger can only fire on an exact value.`);
      return setDoc({
        ...doc,
        condition: removeCond(doc.condition, at),
        trigger: insert(doc.trigger, index, { kind: "state", binding: c.binding, key: c.key, to: c.value }),
      });
    }
    onError("An action only means anything in Then.");
  }

  async function save() {
    onError(null);
    setBusy(true);
    try {
      const r = await api.saveAutomation({ ...doc, name: doc.name.trim() });
      if (r.error) onError(r.error); else onSaved();
    } catch (e) { onError(String(e)); } finally { setBusy(false); }
  }

  /** Which slot the pointer is between, so the drop lands where the line is drawn. */
  const slotAt = (list: Element | null, y: number) => {
    const nodes = [...(list?.children ?? [])].filter((k) => k.classList.contains("rule-node"));
    const above = nodes.findIndex((k) => {
      const r = k.getBoundingClientRect();
      return y < r.top + r.height / 2;
    });
    return above === -1 ? nodes.length : above;
  };

  /** A drop target: the three zones and every group inside If share this behaviour. */
  const dropProps = (zone: Zone, prefix: number[]) => ({
    onDragOver: (e: React.DragEvent) => {
      e.preventDefault();
      e.stopPropagation();
      const list = (e.currentTarget as HTMLElement).querySelector(":scope > .zone-list");
      setOver({ zone, path: [...prefix, slotAt(list, e.clientY)] });
    },
    onDrop: (e: React.DragEvent) => {
      e.preventDefault();
      e.stopPropagation();
      const path = over?.zone === zone ? over.path : [...prefix, 0];
      setOver(null);
      add(zone, e.dataTransfer.getData("text/plain"), path);
    },
  });

  const line = (zone: Zone, path: number[]) =>
    over?.zone === zone && samePath(over.path, path) ? <div className="drop-line" /> : null;

  const list = (zone: Zone, prefix: number[], nodes: ReactNode[], blank: string) => (
    <div className="zone-list">
      {nodes.length === 0 && <p className="empty" style={{ fontSize: 13 }}>{blank}</p>}
      {nodes.map((n, i) => (
        <Fragment key={i}>{line(zone, [...prefix, i])}{n}</Fragment>
      ))}
      {line(zone, [...prefix, nodes.length])}
    </div>
  );

  const conditionNodes = (cs: Condition[], prefix: number[]): ReactNode[] =>
    cs.map((c, i) => {
      const path = [...prefix, i];
      const set = (next: Condition) => setDoc({ ...doc, condition: replaceCond(doc.condition, path, next) });
      const remove = () => setDoc({ ...doc, condition: removeCond(doc.condition, path) });
      if (isGroup(c) || c.kind === "not") {
        return (
          <GroupNode key={i} group={c} drag={`node:if:${path.join(".")}`} onChange={set}
                     onRemove={remove}
                     over={over?.zone === "if" ? over.path : null}
                     dropProps={dropProps("if", path)}>
            {list("if", path, conditionNodes(childrenOf(c), path), "Drop a condition here.")}
          </GroupNode>
        );
      }
      return (
        <ConditionNode key={i} condition={c} drag={`node:if:${path.join(".")}`}
                       binding={c.kind === "state" ? bindingOf(c.binding) : undefined}
                       onChange={set} onRemove={remove} />
      );
    });

  const zone = (id: Zone, title: string, hint: string, nodes: ReactNode[], blank: string,
                extra?: ReactNode) => (
    <div className={"room-drop" + (over?.zone === id ? " over" : "")} {...dropProps(id, [])}>
      <div className="room-head">
        <span className="room-title">{title}</span>
        <span style={{ color: "var(--dim)", fontSize: 12, whiteSpace: "nowrap" }}>{hint}</span>
        {extra}
      </div>
      {list(id, [], nodes, blank)}
    </div>
  );

  return (
    <div className="scaffold" style={{ marginTop: 16, gridTemplateColumns: "1fr 300px" }}>
      <div>
        <div className="row" style={{ marginBottom: 12 }}>
          <input style={{ flex: 1, minWidth: 200 }} value={doc.name} placeholder="Rule name"
                 onChange={(e) => setDoc({ ...doc, name: e.target.value })} />
          <label style={{ margin: 0, textTransform: "none", letterSpacing: 0 }}>
            <input type="checkbox" checked={doc.enabled}
                   onChange={(e) => setDoc({ ...doc, enabled: e.target.checked })} /> Enabled
          </label>
          {/* Two hands on one document: the canvas and the text. */}
          <span className="segmented">
            <button className={code === null ? "on" : ""}
                    onClick={() => { setCode(null); setCodeError(null); }}>Build</button>
            <button className={code !== null ? "on" : ""}
                    onClick={() => setCode(toYaml(doc))}>
              <Braces size={12} strokeWidth={2} /> Code
            </button>
          </span>
          <button className="act primary" disabled={busy || codeError !== null} onClick={save}>
            {doc.id ? "Save changes" : "Save rule"}
          </button>
        </div>

        {code !== null ? (
          <>
            <CodeEditor value={code} height={420} onChange={(next) => {
              setCode(next);
              const { doc: parsed, error } = fromYaml(next);
              setCodeError(error ?? null);
              if (parsed) setDoc(parsed);
            }} />
            {codeError && <p className="err" style={{ marginTop: 8 }}>{codeError}</p>}
          </>
        ) : (
          <>
            {zone("when", "When", "any of these", doc.trigger.map((t, i) => (
              <TriggerNode key={i} trigger={t} drag={`node:when:${i}`}
                           binding={"binding" in t ? bindingOf(t.binding) : undefined}
                           onChange={(next) => setDoc({ ...doc, trigger: doc.trigger.map((x, j) => j === i ? next : x) })}
                           onRemove={() => setDoc({ ...doc, trigger: drop(doc.trigger, i) })} />
            )), "Nothing starts this rule yet.",
              <button className="act spread" style={{ padding: "2px 9px" }}
                      onClick={onAddTrigger}>Find a trigger</button>)}

            {zone("if", "If", "all of these", conditionNodes(doc.condition, []),
              "Optional. Drop a device's state, a time window, or a logic block here.")}

            {zone("then", "Then", "in order", doc.action.map((a, i) => (
              <ActionNode key={i} action={a} drag={`node:then:${i}`}
                          binding={a.kind === "device" ? bindingOf(a.binding) : undefined}
                          room={a.kind === "room" ? roomOf(a.room) : undefined}
                          roomCommands={roomCommands}
                          onChange={(next) => setDoc({ ...doc, action: doc.action.map((x, j) => j === i ? next : x) })}
                          onRemove={() => setDoc({ ...doc, action: drop(doc.action, i) })} />
            )), "Drop a command here.")}
          </>
        )}
      </div>

      {/* The tree is taller than the canvas and you drag out of it constantly, so it scrolls
          on its own rather than dragging the whole page around. */}
      <aside style={{ position: "sticky", top: 0, maxHeight: "calc(100vh - 96px)",
                      overflowY: "auto" }}>
        <div className="group" style={{ padding: "0 0 4px" }}>Blocks</div>
        <div className="tw" style={{ marginBottom: 12 }}>
          <Row depth={0} drag="block:all" icon={<Parentheses size={13} strokeWidth={1.8} />}
               label="All of" meta="every one holds" title="Drag into If: group conditions" />
          <Row depth={0} drag="block:any" icon={<Parentheses size={13} strokeWidth={1.8} />}
               label="Any of" meta="one is enough" title="Drag into If: group conditions" />
          <Row depth={0} drag="block:not" icon={<Slash size={13} strokeWidth={1.8} />}
               label="Not" meta="the opposite" title="Drag into If: invert a condition" />
          <Row depth={0} drag="block:time" icon={<Clock size={13} strokeWidth={1.8} />}
               label="Time window" meta="between two times" title="Drag into If" />
          <Row depth={0} drag="block:dark" icon={<Sunset size={13} strokeWidth={1.8} />}
               label="While dark" meta="sunset to sunrise" title="Drag into If: right all year" />
          <Row depth={0} drag="block:schedule" icon={<CalendarClock size={13} strokeWidth={1.8} />}
               label="Schedule" meta="at a time of day" title="Drag into When" />
          <Row depth={0} drag="block:sun" icon={<Sunset size={13} strokeWidth={1.8} />}
               label="Sunset" meta="or sunrise" title="Drag into When: moves through the year" />
        </div>

        <div className="group" style={{ padding: "0 0 4px" }}>Rooms and devices</div>
        <DeviceTree project={project} />
      </aside>
    </div>
  );
}

/** The house as a tree, the same shape as System Design: rooms, the devices in them, and
 *  under each device everything it reports and everything it can be told to do. Every line is
 *  draggable — the leaves say exactly which state, event or command they are, so dropping one
 *  builds the rule directly rather than leaving you to pick it again. */
function DeviceTree({ project, reportsOnly, onPick }: {
  project: Project; reportsOnly?: boolean; onPick?: (drag: string) => void;
}) {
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
    // The name a person uses leads; the wire name stays visible, because a rule that says
    // "Brightness" still has to be findable by someone who knows it as `level`.
    ...b.states.map((s): Item => ({
      drag: `state:${b.id}:${s.key}`, label: s.title, sub: s.key, title: `${s.key} · ${s.type}`,
    })),
    ...b.events.map((e): Item => ({
      drag: `event:${b.id}:${e.name}`, label: e.title, sub: e.name, title: e.name,
    })),
    // Parameter names only: a contract's allowed values can be a dozen strings long, and the
    // node you drop this into offers them as a dropdown anyway. The full signature is the
    // hover text.
    ...(reportsOnly ? [] : b.commands.map((c): Item => {
      const params = parseSignature(c.signature);
      return {
        drag: `cmd:${b.id}:${c.name}`, label: c.title, title: c.signature,
        sub: params.length === 0 ? c.name
          : `${c.name}(${params.map((p) => p.name + (p.optional ? "?" : "")).join(", ")})`,
      };
    })),
  ];
  const hit = (s: string) => s.toLowerCase().includes(q);
  const shown = (b: Binding) =>
    q === "" ? leaves(b) : leaves(b).filter((l) => hit(l.label) || hit(l.sub));
  // A device stays in a filtered tree if it matches itself or anything under it.
  const keep = (d: Device) => q === "" || hit(d.name)
    || d.bindings.some((b) => hit(b.name) || shown(b).length > 0);

  const unplaced = project.devices.filter((d) => !roomOf(d)).filter(keep);

  const branch = (d: Device) => (
    <DeviceBranch key={d.id} device={d} open={isOpen(`dev:${d.id}`)}
                  onToggle={() => toggle(`dev:${d.id}`)} shown={shown} onPick={onPick} />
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
                   drag={onPick ? undefined : `room:${room.id}`}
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
      </div>
    </>
  );
}

type RowProps = {
  depth: number; icon: ReactNode; label: string; meta: string;
  drag?: string; open?: boolean; onToggle?: () => void; title?: string;
  onPick?: (drag: string) => void;
};

function Row({ depth, icon, label, meta, drag, open, onToggle, title, onPick }: RowProps) {
  // Hovering a closed device mid-drag opens it, the way a folder does: you cannot click to
  // expand while your hand is full.
  const spring = useRef<number | undefined>(undefined);
  const hold = () => {
    if (open === false && onToggle) spring.current = window.setTimeout(onToggle, 450);
  };
  const release = () => window.clearTimeout(spring.current);

  return (
    <Tip side="right" text={title ?? (drag ? "Drag into When, If or Then" : undefined)}>
    <div className="tw-row" style={{ paddingLeft: 4 + depth * 14 }}
         draggable={drag !== undefined}
         onDragStart={(e) => drag && e.dataTransfer.setData("text/plain", drag)}
         onDragEnter={hold} onDragLeave={release} onDrop={release} onDragEnd={release}
         onClick={onToggle ?? (drag && onPick ? () => onPick(drag) : undefined)}>
      <span className="tw-tw">{open === undefined ? "" : open ? "▾" : "▸"}</span>
      <span className="tw-ic">{icon}</span>
      <span className="tw-label">{label}</span>
      {/* A signature can be longer than the panel; the name matters more than the detail. */}
      <span className="tw-meta" style={{ maxWidth: "55%", overflow: "hidden",
                                         textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
        {meta}
      </span>
    </div>
    </Tip>
  );
}

/** One device: its bindings when it has more than one, and their leaves. */
function DeviceBranch({ device, open, onToggle, shown, onPick }: {
  device: Device; open: boolean; onToggle: () => void; shown: (b: Binding) => Item[];
  onPick?: (drag: string) => void;
}) {
  const single = device.bindings.length === 1;
  return (
    <>
      <Row depth={1} open={open} onToggle={onToggle}
           drag={single && !onPick ? `binding:${device.bindings[0].id}` : undefined}
           icon={classIcon(device.bindings[0]?.kind ?? "", 13)}
           label={device.name}
           meta={device.bindings.map((b) => b.state).filter((s) => s !== "—")[0] ?? ""} />
      {open && device.bindings.map((b) => (
        <div key={b.id}>
          {!single && (
            <Row depth={2} drag={onPick ? undefined : `binding:${b.id}`} icon={classIcon(b.kind, 12)}
                 label={b.name} meta={b.kind} />
          )}
          {shown(b).map((l) => (
            <Row key={l.drag} depth={single ? 2 : 3} drag={l.drag} title={l.title} onPick={onPick}
                 icon={<span style={{ color: "var(--dim)" }}>·</span>}
                 label={l.label} meta={l.sub} />
          ))}
        </div>
      ))}
    </>
  );
}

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

function TriggerNode({ trigger, binding, onChange, onRemove, drag }: {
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

function ConditionNode({ condition, binding, onChange, onRemove, drag }: {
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
function GroupNode({ group, children, onChange, onRemove, drag, dropProps }: {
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

function ActionNode({ action, binding, room, roomCommands, onChange, onRemove, drag }: {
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
