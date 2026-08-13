import { useEffect, useRef, useState } from "react";
import { Check, CheckCircle2, LoaderCircle, Pencil, Play, Plus, RotateCcw, Sparkles, Trash2, X, XCircle } from "lucide-react";
import { toast } from "sonner";
import { api, type HouseSnapshot, type Project, type WorldModel } from "../../api";
import { evaluateExpectations, recheck } from "./evaluate";
import type { AiTestScenario, TestExchange, TestExpectation, TestSetup } from "./model";
import { uid } from "./model";
import { seedScenarios } from "./scenarios";
import { WorldDiff } from "./WorldDiff";

const STORAGE_KEY = "juno.ai-test-suite.v1";

function restore(project: Project): AiTestScenario[] {
  try {
    const parsed = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "null") as unknown;
    if (Array.isArray(parsed) && parsed.length > 0 && parsed.every((item) => item && typeof item === "object")) {
      const saved = parsed as AiTestScenario[];
      const delayedRoute = seedScenarios(project).find((scenario) => scenario.id === "seed-16");
      // Preserve review decisions and custom situations, but replace the one old built-in whose
      // immediate source shutdown became unsafe once the controller learned walking delays.
      return saved.map((scenario) => scenario.id === "seed-16" && scenario.title === "Moving between rooms" && delayedRoute
        ? delayedRoute : scenario);
    }
  } catch {
    // A corrupt local review file should not take the whole Configurator down.
  }
  return seedScenarios(project);
}

export function AiTestsPage({ project, refresh, enterTesting }: {
  project: Project;
  refresh: () => Promise<void> | void;
  enterTesting: () => Promise<void> | void;
}) {
  const [initial] = useState(() => restore(project));
  const [scenarios, setScenarios] = useState(initial);
  const [selectedId, setSelectedId] = useState(initial[0]?.id ?? "");
  const [running, setRunning] = useState<string | null>(null);
  const [world, setWorld] = useState<WorldModel | null>(null);
  const [editing, setEditing] = useState(false);
  const [creating, setCreating] = useState(false);
  const [aiRequest, setAiRequest] = useState("");
  const [aiBusy, setAiBusy] = useState(false);
  const autoRunStarted = useRef(false);

  useEffect(() => {
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(scenarios));
    } catch {
      // Storage quotas/private mode should not stop a run that is already visible.
    }
  }, [scenarios]);
  useEffect(() => { void api.world().then(setWorld).catch(() => setWorld(null)); }, []);

  const selected = scenarios.find((scenario) => scenario.id === selectedId) ?? scenarios[0];
  const approved = scenarios.filter((scenario) => scenario.verdict === "approved").length;
  const denied = scenarios.filter((scenario) => scenario.verdict === "denied").length;
  const completed = approved + denied;
  const passed = selected?.result && !selected.result.error
    && selected.result.checks.length > 0 && selected.result.checks.every((check) => check.passed);
  const visibleChecks = selected?.result && !selected.result.error && selected.result.checks.length
    ? selected.result.checks
    : selected?.expected.map((condition) => ({ passed: false,
      label: expectationLabel(condition), detail: selected.result?.error ? "Run did not complete." : "Not run yet." })) ?? [];

  // Opening this workspace is an instruction to preview the selected case. Never cross the
  // physical boundary automatically: if Testing Mode is off, the safety card remains the only
  // next step. Once it is on, run exactly once for this page mount (StrictMode mounts included).
  useEffect(() => {
    if (autoRunStarted.current || !project.testing_mode || !selected) return;
    autoRunStarted.current = true;
    void runScenario(selected);
    // `runScenario` intentionally belongs to this render: page-load means the selected scenario
    // as it exists now, not every later edit or sidebar selection.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [project.testing_mode, selected?.id]);

  function replace(next: AiTestScenario) {
    setScenarios((current) => current.map((scenario) => scenario.id === next.id ? next : scenario));
  }

  async function runScenario(scenario: AiTestScenario) {
    if (!project.testing_mode) {
      toast.error("Enter Testing Mode before running an AI scenario.");
      return;
    }
    setRunning(scenario.id);
    window.dispatchEvent(new CustomEvent("juno:ai-test-running", { detail: true }));
    let before: HouseSnapshot = { rooms: [], testing_mode: true };
    const exchanges: TestExchange[] = [];
    const sessionId = crypto.randomUUID();
    try {
      before = await api.snapshot();
      for (const condition of scenario.setup) {
        const safety = await api.snapshot();
        if (!safety.testing_mode) throw new Error("Testing Mode ended; the scenario was stopped before its next action.");
        const result = await api.call("room_command", {
          room: condition.room,
          command: condition.state === "on" ? "all_lights_on" : "all_lights_off",
          ...(condition.state === "on" && condition.level != null ? { args: { level: condition.level } } : {}),
        }, condition.room);
        if (result.error) throw new Error(String(result.error));
      }
      before = await api.snapshot();
      let currentRoom = scenario.room;
      let after = before;
      for (const prompt of scenario.prompts) {
        const safety = await api.snapshot();
        if (!safety.testing_mode) throw new Error("Testing Mode ended; the scenario was stopped before its next AI turn.");
        const turn = await api.askAi(prompt, currentRoom, sessionId);
        after = await api.snapshot();
        exchanges.push({ prompt, turn, after });
        if (turn.room) currentRoom = turn.room;
      }
      if (scenario.prompts.length === 0) after = await api.snapshot();
      const checks = evaluateExpectations(scenario.expected, before, after, exchanges);
      replace({ ...scenario, verdict: "pending", result: {
        ranAt: new Date().toISOString(), before, after, exchanges, checks,
      } });
      toast.success(checks.length > 0 && checks.every((check) => check.passed)
        ? "Scenario matched every expected condition" : "Run complete — review the differences");
      void refresh();
    } catch (error) {
      const after = await api.snapshot().catch(() => before);
      replace({ ...scenario, verdict: "pending", result: {
        ranAt: new Date().toISOString(), before, after, exchanges, checks: [],
        error: error instanceof Error ? error.message : String(error),
      } });
      toast.error(error instanceof Error ? error.message : String(error));
    } finally {
      void api.forgetAiConversation(sessionId);
      window.dispatchEvent(new CustomEvent("juno:ai-test-running", { detail: false }));
      setRunning(null);
    }
  }

  async function reviseWithAi() {
    if (!selected || !aiRequest.trim() || aiBusy) return;
    setAiBusy(true);
    try {
      const available = {
        rooms: project.rooms.map((room) => room.title),
        devices: project.devices.flatMap((device) => device.bindings.map((binding) => ({
          name: binding.name, room: binding.room, kind: binding.kind,
        }))),
      };
      const response = await api.reviseAiTestExpectations(
        JSON.parse(JSON.stringify(selected)) as Record<string, unknown>, aiRequest.trim(), available,
      );
      const expected = normaliseExpected(response.expected, selected.room);
      replace({ ...recheck(selected, expected), verdict: "pending" });
      setAiRequest("");
      toast.success(response.summary || "Expected result updated");
    } catch (error) {
      toast.error(error instanceof Error ? error.message : String(error));
    } finally {
      setAiBusy(false);
    }
  }

  function resetSuite() {
    if (!window.confirm("Replace this browser’s suite and review decisions with the 20 current project scenarios?")) return;
    const next = seedScenarios(project);
    setScenarios(next);
    setSelectedId(next[0]?.id ?? "");
    setEditing(false);
    toast.success("Restored 20 current-title scenarios");
  }

  function removeScenario() {
    if (!selected || !selected.custom || !window.confirm(`Remove “${selected.title}”?`)) return;
    const index = scenarios.findIndex((scenario) => scenario.id === selected.id);
    const next = scenarios.filter((scenario) => scenario.id !== selected.id);
    setScenarios(next);
    setSelectedId(next[Math.min(index, next.length - 1)]?.id ?? "");
  }

  return <div className="ai-tests-page">
    <aside className="ai-tests-sidebar">
      <div className="ai-tests-sidebar-head">
        <div><b>AI controller suite</b><span>{completed} of {scenarios.length} reviewed</span></div>
        <button className="icon-btn" title="Add situation" onClick={() => setCreating(true)}><Plus size={17} /></button>
      </div>
      <div className="ai-tests-progress" aria-label={`${completed} of ${scenarios.length} reviewed`}>
        <i style={{ width: `${scenarios.length ? completed / scenarios.length * 100 : 0}%` }} />
      </div>
      <div className="ai-tests-totals"><span className="approved">{approved} approved</span><span className="denied">{denied} denied</span></div>
      <nav className="ai-test-list" aria-label="AI test scenarios">
        {scenarios.map((scenario, index) => {
          const autoPassed = scenario.result && !scenario.result.error && scenario.result.checks.length > 0
            && scenario.result.checks.every((check) => check.passed);
          return <button key={scenario.id} className={`${selected?.id === scenario.id ? "on" : ""} ${scenario.verdict}`}
            onClick={() => { setSelectedId(scenario.id); setCreating(false); setEditing(false); }}>
            <i>{index + 1}</i><span><b>{scenario.title}</b><small>Complexity {scenario.complexity}</small></span>
            {scenario.verdict === "approved" ? <CheckCircle2 size={15} />
              : scenario.verdict === "denied" ? <XCircle size={15} />
              : scenario.result ? autoPassed ? <Check size={15} /> : <X size={15} /> : null}
          </button>;
        })}
      </nav>
      <button className="ai-tests-reset" onClick={resetSuite}><RotateCcw size={13} /> Reset seeded suite</button>
    </aside>

    <main className="ai-tests-main">
      {creating ? <NewScenario project={project} onCancel={() => setCreating(false)} onCreate={(scenario) => {
        setScenarios((current) => [...current, scenario]);
        setSelectedId(scenario.id); setCreating(false); setEditing(true);
      }} /> : selected ? <>
        <header className="ai-test-head">
          <div>
            <div className="ai-test-kicker"><span>Complexity {selected.complexity}</span><span>{selected.prompts.length} turn{selected.prompts.length === 1 ? "" : "s"}</span>{selected.custom && <span>Custom</span>}</div>
            <h1>{selected.title}</h1>
            <p>{selected.why}</p>
          </div>
          <div className="ai-test-head-actions">
            {selected.custom && <button className="icon-btn" title="Remove custom situation" onClick={removeScenario}><Trash2 size={16} /></button>}
            <button className={`act quiet${editing ? " on" : ""}`} onClick={() => setEditing((value) => !value)}><Pencil size={14} /> Edit</button>
            <button className="act primary" disabled={Boolean(running) || !project.testing_mode}
              onClick={() => void runScenario(selected)}>
              {running === selected.id ? <LoaderCircle className="spin-icon" size={15} /> : <Play size={15} />}
              {running === selected.id ? "Running" : selected.result ? "Run again" : "Run scenario"}
            </button>
          </div>
        </header>

        {!project.testing_mode && <div className="ai-test-safety card">
          <div><b>Testing Mode is required</b><p>Physical bridges will be disconnected and every configured binding simulated before a scenario can run.</p></div>
          <button className="act primary" onClick={() => void enterTesting()}>Enter Testing Mode</button>
        </div>}

        {editing && <ScenarioEditor scenario={selected} rooms={project.rooms.map((room) => room.title)}
          onChange={(next, expectationOnly) => replace(expectationOnly
            ? { ...recheck(next, next.expected), verdict: "pending" }
            : { ...next, verdict: "pending", result: undefined })} />}

        <section className="ai-test-conversation card">
          <div className="ai-test-section-head"><b>Conversation</b><span>Source room · {selected.room}</span></div>
          {selected.prompts.map((prompt, index) => {
            const exchange = selected.result?.exchanges[index];
            return <div className="ai-test-exchange" key={`${index}-${prompt}`}>
              <div className="ai-test-bubble user"><small>User · turn {index + 1}</small><p>{prompt}</p></div>
              <div className={`ai-test-bubble ai${exchange ? "" : " waiting"}`}><small>Juno AI</small>
                <p>{exchange ? exchange.turn.reply || actionSummary(exchange.turn.tool_calls) : "Run the scenario to capture the response."}</p>
                {exchange && <span>{exchange.turn.route ?? "model"} · {exchange.turn.seconds.toFixed(2)}s · {exchange.turn.tool_calls.length} Core call{exchange.turn.tool_calls.length === 1 ? "" : "s"}</span>}
              </div>
            </div>;
          })}
          {selected.result?.error && <p className="ai-test-run-error"><XCircle size={15} />{selected.result.error}</p>}
        </section>

        {selected.result && <WorldDiff project={project} world={world}
          before={selected.result.before} after={selected.result.after}
          exchanges={selected.result.exchanges} />}

        <section className="ai-test-oracle card">
          <div className="ai-test-section-head"><b>Expected result</b>
            {selected.result && !selected.result.error && <span className={passed ? "pass" : "fail"}>{passed ? "All conditions matched" : "Needs review"}</span>}
          </div>
          <div className="ai-test-checks">
            {visibleChecks.map((check, index) =>
                <div key={index} className={`ai-test-check${selected.result && !selected.result.error ? check.passed ? " pass" : " fail" : ""}`}>
                  {selected.result && !selected.result.error ? check.passed ? <CheckCircle2 size={17} /> : <XCircle size={17} /> : <i />}
                  <span><b>{check.label}</b><small>{check.detail}</small></span>
                </div>)}
          </div>
          <div className="ai-test-ai-edit">
            <Sparkles size={16} />
            <textarea rows={2} value={aiRequest} onChange={(event) => setAiRequest(event.target.value)}
              placeholder={`Ask AI to change the oracle, e.g. “Require ${selected.room} at 40% and leave the kitchen unchanged.”`} />
            <button className="act" disabled={aiBusy || !aiRequest.trim()} onClick={() => void reviseWithAi()}>
              {aiBusy ? <LoaderCircle className="spin-icon" size={14} /> : <Sparkles size={14} />} Change expected result
            </button>
          </div>
          <p className="ai-test-ai-note">This AI action can only return test conditions. It has no controller tools and cannot run or change the house.</p>
        </section>

        <footer className={`ai-test-review ${selected.verdict}`}>
          <div><b>{selected.verdict === "approved" ? "Approved" : selected.verdict === "denied" ? "Denied" : "Review this AI output"}</b>
            <span>{selected.result ? `Last run ${new Date(selected.result.ranAt).toLocaleString()}` : "Run the scenario before deciding."}</span></div>
          <button className="act deny" disabled={!selected.result || Boolean(running)} onClick={() => replace({ ...selected, verdict: "denied" })}><XCircle size={16} /> Deny</button>
          <button className="act approve" disabled={!selected.result || Boolean(running)} onClick={() => replace({ ...selected, verdict: "approved" })}><CheckCircle2 size={16} /> Approve</button>
        </footer>
      </> : <p className="empty">Add a situation to begin.</p>}
    </main>
  </div>;
}

function ScenarioEditor({ scenario, rooms, onChange }: {
  scenario: AiTestScenario; rooms: string[];
  onChange: (scenario: AiTestScenario, expectationOnly: boolean) => void;
}) {
  const patch = (change: Partial<AiTestScenario>, expectationOnly = false) => onChange({ ...scenario, ...change }, expectationOnly);
  const updateSetup = (id: string, change: Partial<TestSetup>) => patch({ setup: scenario.setup.map((item) => item.id === id ? { ...item, ...change } : item) });
  const updateExpected = (id: string, change: Partial<TestExpectation>) => patch({ expected: scenario.expected.map((item) =>
    item.id === id ? { ...item, ...change } as TestExpectation : item) }, true);
  return <section className="ai-test-editor card">
    <div className="ai-test-section-head"><b>Manual scenario editor</b><span>Changes are saved in this browser</span></div>
    <div className="ai-test-editor-grid">
      <label>Title<input value={scenario.title} onChange={(event) => patch({ title: event.target.value })} /></label>
      <label>Complexity<select value={scenario.complexity} onChange={(event) => patch({ complexity: Number(event.target.value) as AiTestScenario["complexity"] })}>
        {[1, 2, 3, 4, 5].map((value) => <option key={value}>{value}</option>)}</select></label>
      <label>Source room<RoomSelect rooms={rooms} value={scenario.room} onChange={(room) => patch({ room })} /></label>
      <label className="wide">Purpose<input value={scenario.why} onChange={(event) => patch({ why: event.target.value })} /></label>
      <label className="wide">Conversation · one prompt per line<textarea rows={3} value={scenario.prompts.join("\n")}
        onChange={(event) => patch({ prompts: event.target.value.split("\n").map((line) => line.trim()).filter(Boolean) })} /></label>
    </div>
    <div className="ai-test-edit-block"><b>Starting world</b>
      {scenario.setup.map((item) => <div className="ai-test-condition-row" key={item.id}>
        <RoomSelect rooms={rooms} value={item.room} onChange={(room) => updateSetup(item.id, { room })} />
        <select value={item.state} onChange={(event) => updateSetup(item.id, { state: event.target.value as TestSetup["state"] })}><option value="off">lights off</option><option value="on">lights on</option></select>
        {item.state === "on" && <input type="number" min="1" max="100" aria-label="Starting level" value={item.level ?? 70}
          onChange={(event) => updateSetup(item.id, { level: Number(event.target.value) })} />}
        <button className="icon-btn" title="Remove starting condition" onClick={() => patch({ setup: scenario.setup.filter((candidate) => candidate.id !== item.id) })}><X size={14} /></button>
      </div>)}
      <button className="act quiet" onClick={() => patch({ setup: [...scenario.setup, { id: uid("setup"), room: scenario.room, state: "off" }] })}><Plus size={13} /> Add starting condition</button>
    </div>
    <div className="ai-test-edit-block"><b>Expected conditions</b>
      {scenario.expected.map((item) => <ExpectedRow key={item.id} item={item} rooms={rooms}
        onChange={(change) => updateExpected(item.id, change)}
        onRemove={() => patch({ expected: scenario.expected.filter((candidate) => candidate.id !== item.id) }, true)} />)}
      <button className="act quiet" onClick={() => patch({ expected: [...scenario.expected,
        { id: uid("expected"), type: "room_lights", room: scenario.room, state: "on" }] }, true)}><Plus size={13} /> Add expected condition</button>
    </div>
  </section>;
}

function ExpectedRow({ item, rooms, onChange, onRemove }: {
  item: TestExpectation; rooms: string[]; onChange: (change: Partial<TestExpectation>) => void; onRemove: () => void;
}) {
  function changeType(type: TestExpectation["type"]) {
    if (type === "room_lights") onChange({ type, room: rooms[0] ?? "", state: "on" } as Partial<TestExpectation>);
    else if (type === "scheduled_room_lights") onChange({ type, room: rooms[0] ?? "", state: "off",
      min_seconds: 60, max_seconds: 120 } as Partial<TestExpectation>);
    else if (type === "room_unchanged" || type === "room_context") onChange({ type, room: rooms[0] ?? "" } as Partial<TestExpectation>);
    else if (type === "reply_contains" || type === "reply_excludes") onChange({ type, text: "" } as Partial<TestExpectation>);
    else onChange({ type } as Partial<TestExpectation>);
  }
  return <div className="ai-test-condition-row expected">
    <select value={item.type} onChange={(event) => changeType(event.target.value as TestExpectation["type"])}>
      <option value="room_lights">room lights</option><option value="room_unchanged">room unchanged</option>
      <option value="scheduled_room_lights">scheduled room lights</option>
      <option value="no_changes">no device changes</option><option value="asks">asks a question</option>
      <option value="reply_contains">reply includes</option><option value="reply_excludes">reply excludes</option>
      <option value="room_context">conversation room</option>
    </select>
    {(item.type === "room_lights" || item.type === "scheduled_room_lights" || item.type === "room_unchanged" || item.type === "room_context") &&
      <RoomSelect rooms={rooms} value={item.room} onChange={(room) => onChange({ room } as Partial<TestExpectation>)} />}
    {item.type === "room_lights" && <>
      <select value={item.state} onChange={(event) => onChange({ state: event.target.value as "on" | "off" })}><option value="on">on</option><option value="off">off</option></select>
      <input type="number" min="0" max="100" aria-label="Expected level, blank for any" placeholder="any %" value={item.level ?? ""}
        onChange={(event) => onChange({ level: event.target.value === "" ? undefined : Number(event.target.value) })} />
    </>}
    {item.type === "scheduled_room_lights" && <>
      <select value={item.state} onChange={(event) => onChange({ state: event.target.value as "on" | "off" })}><option value="on">on</option><option value="off">off</option></select>
      <input type="number" min="1" max="86400" aria-label="Minimum delay in seconds" value={item.min_seconds ?? 60}
        onChange={(event) => onChange({ min_seconds: Number(event.target.value) } as Partial<TestExpectation>)} />
      <input type="number" min="1" max="86400" aria-label="Maximum delay in seconds" value={item.max_seconds ?? 120}
        onChange={(event) => onChange({ max_seconds: Number(event.target.value) } as Partial<TestExpectation>)} />
    </>}
    {(item.type === "reply_contains" || item.type === "reply_excludes") && <input value={item.text}
      placeholder="words" onChange={(event) => onChange({ text: event.target.value } as Partial<TestExpectation>)} />}
    <button className="icon-btn" title="Remove expected condition" onClick={onRemove}><X size={14} /></button>
  </div>;
}

function RoomSelect({ rooms, value, onChange }: { rooms: string[]; value: string; onChange: (value: string) => void }) {
  const missing = Boolean(value) && !rooms.includes(value);
  return <select className={missing ? "missing" : ""} value={value} onChange={(event) => onChange(event.target.value)}>
    {missing && <option value={value}>{value} · missing</option>}
    {rooms.map((room) => <option key={room} value={room}>{room}</option>)}
  </select>;
}

function NewScenario({ project, onCancel, onCreate }: {
  project: Project; onCancel: () => void; onCreate: (scenario: AiTestScenario) => void;
}) {
  const first = project.rooms[0]?.title ?? "";
  const [source, setSource] = useState(first);
  const [prompt, setPrompt] = useState("");
  const [busy, setBusy] = useState(false);
  async function create() {
    const said = prompt.trim();
    if (!source || !said || busy) return;
    setBusy(true);
    try {
      const available = {
        rooms: project.rooms.map((room) => room.title),
        devices: project.devices.flatMap((device) => device.bindings.map((binding) => ({
          name: binding.name, room: binding.room, kind: binding.kind,
        }))),
      };
      const generated = await api.generateAiTestScenario(said, source, available);
      if (!generated.title?.trim() || !generated.purpose?.trim()) {
        throw new Error("AI returned an incomplete situation");
      }
      const complexity = Math.max(1, Math.min(5, Math.round(generated.complexity ?? 3))) as AiTestScenario["complexity"];
      const setup: TestSetup[] = (generated.setup ?? []).map((item) => ({
        id: uid("setup"), room: item.room || source, state: item.state === "on" ? "on" : "off",
        ...(item.state === "on" && typeof item.level === "number" ? { level: item.level } : {}),
      }));
      onCreate({
        id: uid("scenario"), title: generated.title.trim(), complexity, room: source,
        prompts: [said], why: generated.purpose.trim(), custom: true, verdict: "pending", setup,
        expected: normaliseExpected(generated.expected, source),
      });
      toast.success("Situation generated — review or edit it before running");
    } catch (error) {
      toast.error(error instanceof Error ? error.message : String(error));
    } finally {
      setBusy(false);
    }
  }
  return <section className="ai-test-new card">
    <div className="ai-test-section-head"><b>Add a situation</b><button className="icon-btn" onClick={onCancel}><X size={16} /></button></div>
    <div className="ai-test-editor-grid">
      <label>Source room<RoomSelect rooms={project.rooms.map((room) => room.title)} value={source} onChange={setSource} /></label>
      <label className="wide">User prompt<textarea autoFocus rows={5} value={prompt}
        placeholder="e.g. I’m going to bed."
        onChange={(event) => setPrompt(event.target.value)} /></label>
    </div>
    <p className="hint">An isolated auxiliary AI will generate the title, purpose, complexity, starting world, and expected results. You can edit all of them afterward.</p>
    <div className="ai-test-new-actions"><button className="act quiet" disabled={busy} onClick={onCancel}>Cancel</button>
      <button className="act primary" disabled={busy || !source || !prompt.trim()} onClick={() => void create()}>
        {busy ? <LoaderCircle className="spin-icon" size={14} /> : <Sparkles size={14} />}
        {busy ? "Generating" : "Generate situation"}
      </button></div>
  </section>;
}

function actionSummary(calls: { name: string; arguments: Record<string, unknown> }[]) {
  if (!calls.length) return "No spoken response or Core calls.";
  return calls.map((call) => `${call.name}(${Object.entries(call.arguments).map(([key, value]) => `${key}: ${typeof value === "string" ? value : JSON.stringify(value)}`).join(", ")})`).join(" · ");
}

function expectationLabel(condition: TestExpectation) {
  if (condition.type === "room_lights") return `${condition.room} lights ${condition.state}${condition.level == null ? "" : ` at ${condition.level}%`}`;
  if (condition.type === "scheduled_room_lights") return `${condition.room} lights scheduled ${condition.state} in ${condition.min_seconds ?? 1}–${condition.max_seconds ?? 86400}s`;
  if (condition.type === "room_unchanged") return `${condition.room} stays unchanged`;
  if (condition.type === "no_changes") return "No device state changes";
  if (condition.type === "asks") return "AI asks for clarification";
  if (condition.type === "room_context") return `Conversation ends in ${condition.room}`;
  return `Reply ${condition.type === "reply_contains" ? "includes" : "excludes"} “${condition.text}”`;
}

function normaliseExpected(value: Record<string, unknown>[] | undefined, fallbackRoom: string): TestExpectation[] {
  if (!Array.isArray(value) || !value.length) throw new Error("AI returned no expected conditions");
  const allowed = new Set(["room_lights", "scheduled_room_lights", "room_unchanged", "no_changes", "asks", "reply_contains", "reply_excludes", "room_context"]);
  return value.map((row) => {
    const type = String(row.type ?? "");
    if (!allowed.has(type)) throw new Error(`AI returned an unsupported condition: ${type || "empty"}`);
    const id = uid("expected");
    if (type === "room_lights") return { id, type, room: String(row.room || fallbackRoom),
      state: row.state === "off" ? "off" : "on",
      ...(typeof row.level === "number" ? { level: Math.max(0, Math.min(100, row.level)) } : {}),
      ...(typeof row.tolerance === "number" ? { tolerance: Math.max(0, Math.min(20, row.tolerance)) } : {}) };
    if (type === "scheduled_room_lights") return { id, type, room: String(row.room || fallbackRoom),
      state: row.state === "on" ? "on" : "off",
      ...(typeof row.min_seconds === "number" ? { min_seconds: Math.max(1, Math.min(86400, row.min_seconds)) } : {}),
      ...(typeof row.max_seconds === "number" ? { max_seconds: Math.max(1, Math.min(86400, row.max_seconds)) } : {}) };
    if (type === "room_unchanged" || type === "room_context") return { id, type, room: String(row.room || fallbackRoom) } as TestExpectation;
    if (type === "reply_contains" || type === "reply_excludes") return { id, type, text: String(row.text ?? "") };
    return { id, type } as TestExpectation;
  });
}
