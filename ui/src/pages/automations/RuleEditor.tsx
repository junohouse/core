import { Fragment, Suspense, lazy, useEffect, useState, type ReactNode } from "react";
import { Braces, CalendarClock, Clock, Parentheses, Slash, Sunset } from "lucide-react";
import { api, type AutomationVerification, type Project } from "../../api";
import {
  fromYaml, isGroup, toYaml, type Condition, type Doc, type Trigger,
} from "../../lib/doc";
import { allBindings } from "../../lib/project";
import { animateAutomation } from "../../lib/simulation";
// Monaco is most of this application's weight and belongs to one tab of one panel. Split out,
// so opening the configurator does not pay for an editor most sessions never open.
const CodeEditor = lazy(() =>
  import("../../components/CodeEditor").then((m) => ({ default: m.CodeEditor })));
import { defaultKey, typeOf } from "./bindings";
import {
  childrenOf, condAt, drop, insert, insertCond, removeCond, reorder, replaceCond, samePath,
} from "./conditions";
import { ActionNode, ConditionNode, GroupNode, TriggerNode } from "./RuleNodes";
import { DeviceTree, Row } from "./DeviceTree";

/** Which of a rule's three parts something was dropped into. */
type Zone = "when" | "if" | "then";

/** The rule itself. Conditions and actions are dragged in from the right, and the
 *  same document is editable as text. */
export function RuleEditor({ project, doc, setDoc, onAddTrigger, onSaved, onError,
  saveDocument = api.saveAutomation, saveLabel }: {
  project: Project; doc: Doc; setDoc: (d: Doc) => void; onAddTrigger: () => void;
  onSaved: () => void; onError: (e: string | null) => void;
  saveDocument?: (doc: Doc) => Promise<{
    error?: string; verification?: AutomationVerification;
  }>;
  saveLabel?: string;
}) {
  const [over, setOver] = useState<{ zone: Zone; path: number[] } | null>(null);
  const [busy, setBusy] = useState(false);
  const [code, setCode] = useState<string | null>(null);
  const [codeError, setCodeError] = useState<string | null>(null);
  const [verification, setVerification] = useState<AutomationVerification | null>(null);

  // A verification is a statement about one exact document. Do not leave an old green result on
  // screen after somebody changes the trigger or adds another action.
  useEffect(() => { setVerification(null); }, [doc]);

  const bindings = allBindings(project);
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
      const r = await saveDocument({ ...doc, name: doc.name.trim() });
      if (r.verification) setVerification(r.verification);
      if (r.error) onError(r.error); else onSaved();
    } catch (e) { onError(String(e)); } finally { setBusy(false); }
  }

  async function previewImpact() {
    onError(null);
    try {
      const result = await api.verifyAutomation(doc);
      if (result.error) onError(result.error); else if (result.verification) setVerification(result.verification);
    } catch (e) { onError(String(e)); }
  }

  async function animateImpact() {
    onError(null); setBusy(true);
    try {
      const result = await api.verifyAutomation(doc);
      if (result.error || !result.verification) onError(result.error ?? "No simulation was returned.");
      else {
        setVerification(result.verification);
        animateAutomation(doc, result.verification.spatial);
      }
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
            {saveLabel ?? (doc.id ? "Save changes" : "Save rule")}
          </button>
          <button className="act" disabled={codeError !== null} onClick={() => void previewImpact()}>
            Verify rule
          </button>
          <button className="act" disabled={busy || codeError !== null} onClick={() => void animateImpact()}>
            Animate in world
          </button>
        </div>

        {verification && <div className="card" style={{ marginBottom: 12 }}>
          <h3>
            Verification
            <span className={"tag " + (verification.status === "verified" ? "on" : "")}>{verification.status}</span>
          </h3>
          {verification.problems.map((problem, i) => <p className="err" key={`problem-${i}`} style={{ marginTop: 7 }}>{problem}</p>)}
          {verification.warnings.map((warning, i) => <p key={`warning-${i}`} style={{ marginTop: 7, color: "var(--dim)" }}>{warning}</p>)}
          {verification.problems.length === 0 && verification.warnings.length === 0 &&
            <p style={{ marginTop: 7, color: "var(--on)" }}>Valid against the current device contracts and rule set.</p>}
          {verification.backtest && <>
            <h3 style={{ marginTop: 14 }}>History replay</h3>
            <p>{verification.backtest.summary}</p>
            <p style={{ marginTop: 6, fontSize: 12, color: "var(--dim)" }}>
              {verification.backtest.redundant} redundant · {verification.backtest.while_playing} while media played
              {verification.backtest.self_affecting ? " · upper-bound replay" : ""}
            </p>
          </>}
          <h3 style={{ marginTop: 14 }}>Physical impact</h3>
          <p>
            Sensor reaches: {verification.spatial.observed_spaces.length ? verification.spatial.observed_spaces.join(", ") : "not modelled"}
            {" · "}Light reaches: {verification.spatial.illuminated_spaces.length ? verification.spatial.illuminated_spaces.join(", ") : "not modelled"}
          </p>
          {verification.spatial.findings.map((finding, i) => <p key={i} className={finding.level === "warning" ? "err" : ""}
            style={{ marginTop: 7 }}>{finding.message}</p>)}
          {verification.spatial.findings.length === 0 && <p style={{ marginTop: 7, color: "var(--on)" }}>No spatial gaps found.</p>}
        </div>}

        {code !== null ? (
          <>
            <Suspense fallback={<p className="empty">Opening the editor…</p>}>
              <CodeEditor value={code} height={420} onChange={(next) => {
                setCode(next);
                const { doc: parsed, error } = fromYaml(next);
                setCodeError(error ?? null);
                if (parsed) setDoc(parsed);
              }} />
            </Suspense>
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
