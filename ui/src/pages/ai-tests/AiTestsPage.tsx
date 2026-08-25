import { useEffect, useState } from "react";
import { Check, CheckCircle2, Database, LoaderCircle, Pencil, Play, Plus, RotateCcw, Save, Sparkles, Trash2, X, XCircle } from "lucide-react";
import { toast } from "sonner";
import { api, type HouseSnapshot, type Project, type WorldModel } from "../../api";
import { browserUuid } from "../../lib/uuid";
import { evaluateExpectations, recheck } from "./evaluate";
import type { AiTestScenario, TestExchange, TestExpectation, TestSetup } from "./model";
import { uid } from "./model";
import { normalizeAuditedScenario } from "./generated";
import { seedScenarios } from "./scenarios";
import { consumeImportedSelection, mergeSharedAiTestSuite, restoreAiTestSuite, saveAiTestSuite } from "./storage";
import { WorldDiff } from "./WorldDiff";
import { TestMemoryViewer } from "./TestMemoryViewer";
import { approveBenchmark, expectedStatePreview, markBenchmarkDraft } from "./benchmark";
import { AiTraceViewer } from "./AiTraceViewer";
import { useDialog } from "../../components/Dialogs";

export function AiTestsPage({ project, refresh }: {
  project: Project;
  refresh: () => Promise<void> | void;
}) {
  const dialog = useDialog();
  const [initial] = useState(() => restoreAiTestSuite(project));
  const [scenarios, setScenarios] = useState(initial);
  const [selectedId, setSelectedId] = useState(() =>
    consumeImportedSelection(initial[0]?.id ?? ""));
  const [running, setRunning] = useState<string | null>(null);
  const [world, setWorld] = useState<WorldModel | null>(null);
  const [editing, setEditing] = useState(false);
  const [editingExpected, setEditingExpected] = useState(false);
  const [creating, setCreating] = useState(false);
  const [aiRequest, setAiRequest] = useState("");
  const [aiBusy, setAiBusy] = useState(false);
  const [approving, setApproving] = useState(false);

  useEffect(() => {
    try {
      saveAiTestSuite(scenarios);
    } catch {
      // Storage quotas/private mode should not stop a run that is already visible.
    }
  }, [scenarios]);
  useEffect(() => {
    let active = true;
    void api.aiBenchmarks().then((answer) => {
      if (answer.error) throw new Error(answer.error);
      if (active) setScenarios((current) => mergeSharedAiTestSuite(current, answer.cases));
    }).catch((error) => {
      toast.error(`Could not load the shared benchmark: ${String(error)}`);
    });
    return () => { active = false; };
  }, []);
  useEffect(() => { void api.world().then(setWorld).catch(() => setWorld(null)); }, []);

  const selected = scenarios.find((scenario) => scenario.id === selectedId) ?? scenarios[0];
  const saved = scenarios.filter((scenario) => scenario.benchmark.status === "saved").length;
  const drafts = scenarios.length - saved;
  const passed = selected?.result && !selected.result.error
    && selected.result.checks.length > 0 && selected.result.checks.every((check) => check.passed);
  const visibleChecks = selected?.result && !selected.result.error && selected.result.checks.length
    ? selected.result.checks
    : selected?.expected.map((condition) => ({ passed: false,
      label: expectationLabel(condition), detail: selected.result?.error ? "Run did not complete." : "Not run yet." })) ?? [];

  function replace(next: AiTestScenario) {
    setScenarios((current) => current.map((scenario) => scenario.id === next.id ? next : scenario));
  }

  async function runScenario(scenario: AiTestScenario) {
    setRunning(scenario.id);
    window.dispatchEvent(new CustomEvent("juno:ai-test-running", { detail: true }));
    let before: HouseSnapshot = { rooms: [], testing_mode: true };
    const exchanges: TestExchange[] = [];
    const sessionIds = [browserUuid()];
    let sessionId = sessionIds[0];
    let testSession = "";
    let beforeMemories = [] as Awaited<ReturnType<typeof api.memories>>["memories"];
    let afterMemories = [] as Awaited<ReturnType<typeof api.memories>>["memories"];
    let beforeGraph = undefined as Awaited<ReturnType<typeof api.contextGraph>> | undefined;
    let afterGraph = undefined as Awaited<ReturnType<typeof api.contextGraph>> | undefined;
    async function cleanupSession() {
      if (!testSession) return;
      const current = testSession;
      for (const id of sessionIds) await api.forgetAiConversation(id, current);
      const ended = await api.endAiTestSession(current);
      if (ended.error || !ended.ended) {
        throw new Error(ended.error || "Core did not end the isolated AI test session");
      }
      testSession = "";
    }
    try {
      const sandbox = await api.beginAiTestSession();
      if (sandbox.error || !sandbox.session_id || sandbox.live_testing_mode) {
        throw new Error(sandbox.error || "Core did not create an isolated AI test session");
      }
      testSession = sandbox.session_id;
      before = await api.testSnapshot(testSession);
      for (const condition of scenario.setup) {
        const safety = await api.testSnapshot(testSession);
        if (!safety.testing_mode) throw new Error("The isolated test session ended before its next action.");
        const result = await api.testCall(testSession, "room_command", {
          room: condition.room,
          command: condition.state === "on" ? "all_lights_on" : "all_lights_off",
          ...(condition.state === "on" && condition.level != null ? { args: { level: condition.level } } : {}),
        }, condition.room);
        if (result.error) throw new Error(String(result.error));
      }
      [before, { memories: beforeMemories }, beforeGraph] = await Promise.all([
        api.testSnapshot(testSession), api.testMemories(testSession),
        api.testContextGraph(testSession, scenario.person),
      ]);
      let currentRoom = scenario.room;
      let after = before;
      for (const [turnIndex, prompt] of scenario.prompts.entries()) {
        if (scenario.freshSessionTurns?.includes(turnIndex)) {
          sessionId = browserUuid();
          sessionIds.push(sessionId);
        }
        const safety = await api.testSnapshot(testSession);
        if (!safety.testing_mode) throw new Error("The isolated test session ended before its next AI turn.");
        const turn = await api.askAi(
          prompt, currentRoom, sessionId, "ai_tests", scenario.person, testSession,
        );
        after = await api.testSnapshot(testSession);
        exchanges.push({ prompt, turn, after });
        if (turn.room) currentRoom = turn.room;
      }
      [after, { memories: afterMemories }, afterGraph] = await Promise.all([
        api.testSnapshot(testSession), api.testMemories(testSession),
        api.testContextGraph(testSession, scenario.person),
      ]);
      const knowledge = { beforeMemories, afterMemories, beforeGraph, afterGraph };
      const checks = evaluateExpectations(scenario.expected, before, after, exchanges, knowledge);
      await cleanupSession();
      replace({ ...scenario, result: {
        ranAt: new Date().toISOString(), before, after, exchanges, checks, ...knowledge,
      } });
      toast.success(checks.length > 0 && checks.every((check) => check.passed)
        ? "Scenario matched every expected condition" : "Run complete — review the differences");
      void refresh();
    } catch (error) {
      const after = testSession
        ? await api.testSnapshot(testSession).catch(() => before)
        : before;
      let cleanup = "";
      try {
        await cleanupSession();
      } catch (restoreError) {
        cleanup = ` Project cleanup also failed: ${restoreError instanceof Error ? restoreError.message : String(restoreError)}`;
      }
      replace({ ...scenario, result: {
        ranAt: new Date().toISOString(), before, after, exchanges, checks: [],
        beforeMemories, afterMemories, beforeGraph, afterGraph,
        error: `${error instanceof Error ? error.message : String(error)}${cleanup}`,
      } });
      toast.error(`${error instanceof Error ? error.message : String(error)}${cleanup}`);
    } finally {
      if (testSession) void cleanupSession();
      window.dispatchEvent(new CustomEvent("juno:ai-test-running", { detail: false }));
      setRunning(null);
    }
  }

  async function reviseWithAi() {
    if (!selected || !aiRequest.trim() || aiBusy) return;
    setAiBusy(true);
    try {
      const [contextGraph, { memories }, snapshot, houseWorld, { people }] = await Promise.all([
        api.contextGraph(selected.person), api.memories(), api.snapshot(), api.world(), api.people(),
      ]);
      const context = {
        project,
        context_graph: contextGraph,
        memories,
        snapshot,
        world: houseWorld,
        people,
        microphone: { room: selected.room, recognized_person: selected.person ?? null },
      };
      const response = await api.auditAiTestScenario(
        JSON.parse(JSON.stringify(selected)) as Record<string, unknown>, aiRequest.trim(), context,
      );
      replace(markBenchmarkDraft(normalizeAuditedScenario(response.scenario, selected, project)));
      setAiRequest("");
      toast.success(response.summary || "Auditor updated the test");
    } catch (error) {
      toast.error(error instanceof Error ? error.message : String(error));
    } finally {
      setAiBusy(false);
    }
  }

  async function resetSuite() {
    if (!await dialog.confirm({
      title: "Restore the benchmark set?",
      description: "This browser’s scenarios are replaced with the 20 current project ones.",
      confirmLabel: "Restore", danger: true,
    })) return;
    const next = seedScenarios(project);
    setScenarios(next);
    setSelectedId(next[0]?.id ?? "");
    setEditing(false);
    setEditingExpected(false);
    toast.success("Restored 24 benchmark scenarios");
  }

  function addScenario() {
    setCreating(true);
    setEditing(false);
    setEditingExpected(false);
  }

  function editScenario() {
    setEditing(true);
    setEditingExpected(false);
    requestAnimationFrame(() => document.getElementById("ai-test-editor")
      ?.scrollIntoView({ behavior: "smooth", block: "start" }));
  }

  async function removeScenario() {
    if (!selected?.custom) return;
    if (!await dialog.confirm({
      title: `Remove “${selected.title}”?`,
      confirmLabel: "Remove", danger: true,
    })) return;
    const index = scenarios.findIndex((scenario) => scenario.id === selected.id);
    const next = scenarios.filter((scenario) => scenario.id !== selected.id);
    setScenarios(next);
    setSelectedId(next[Math.min(index, next.length - 1)]?.id ?? "");
    setEditing(false);
  }

  async function approveSelectedBenchmark() {
    if (!selected?.prompts.length || !selected.expected.length
      || !selected.benchmark.expected_result.trim()) {
      return toast.error("A benchmark needs user input and a materialized expected result");
    }
    if (!selected.result || selected.result.error) {
      return toast.error("Run this scenario successfully before approving it");
    }
    setApproving(true);
    try {
      const approved = approveBenchmark(selected);
      const { result: _candidateRun, ...definition } = approved;
      const saved = await api.saveAiBenchmarkCases([
        JSON.parse(JSON.stringify(definition)) as Record<string, unknown>,
      ]);
      if (saved.error) throw new Error(saved.error);
      replace(approved);
      toast.success(`Human-approved revision ${approved.benchmark.revision} saved to Core`);
    } catch (error) {
      toast.error(`Could not save the approved benchmark: ${error instanceof Error ? error.message : String(error)}`);
    } finally {
      setApproving(false);
    }
  }

  return <div className="ai-tests-page">
    <aside className="ai-tests-sidebar">
      <div className="ai-tests-sidebar-head">
        <div><b>AI benchmark</b><span>{saved} saved case{saved === 1 ? "" : "s"}</span></div>
        <button className="icon-btn" title="Add situation" onClick={addScenario}><Plus size={17} /></button>
      </div>
      <div className="ai-tests-progress" aria-label={`${saved} of ${scenarios.length} saved to the benchmark`}>
        <i style={{ width: `${scenarios.length ? saved / scenarios.length * 100 : 0}%` }} />
      </div>
      <div className="ai-tests-totals"><span className="saved">{saved} benchmark</span><span>{drafts} draft{drafts === 1 ? "" : "s"}</span></div>
      <nav className="ai-test-list" aria-label="AI test scenarios">
        {scenarios.map((scenario, index) => {
          const autoPassed = scenario.result && !scenario.result.error && scenario.result.checks.length > 0
            && scenario.result.checks.every((check) => check.passed);
          return <button key={scenario.id} className={`${selected?.id === scenario.id ? "on" : ""} ${scenario.benchmark.status}`}
            onClick={() => { setSelectedId(scenario.id); setCreating(false); setEditing(false); setEditingExpected(false); }}>
            <i>{index + 1}</i><span><b>{scenario.title}</b><small>Complexity {scenario.complexity}</small></span>
            {scenario.result ? autoPassed ? <Check size={15} /> : <X size={15} />
              : scenario.benchmark.status === "saved" ? <Database size={14} /> : <Pencil size={14} />}
          </button>;
        })}
      </nav>
      <button className="ai-tests-reset" onClick={resetSuite}><RotateCcw size={13} /> Reset benchmark</button>
    </aside>

    <main className="ai-tests-main">
      {creating ? <NewScenario project={project} onCancel={() => setCreating(false)} onCreate={(scenario) => {
        setScenarios((current) => [...current, scenario]);
        setSelectedId(scenario.id); setCreating(false); setEditing(false);
      }} /> : selected ? <>
        <header className="ai-test-head">
          <div>
            <div className="ai-test-kicker"><span>Complexity {selected.complexity}</span><span>{selected.prompts.length} turn{selected.prompts.length === 1 ? "" : "s"}</span><span>{selected.benchmark.status === "saved" ? `Benchmark r${selected.benchmark.revision}` : `Draft r${selected.benchmark.revision}`}</span><span>Isolated simulation</span>{selected.custom && <span>Custom</span>}</div>
            <h1>{selected.title}</h1>
            <p>{selected.why}</p>
          </div>
          <div className="ai-test-head-actions">
            {selected.benchmark.status === "draft" && selected.result && !selected.result.error
              && <button className="act" disabled={Boolean(running) || approving}
                onClick={() => void approveSelectedBenchmark()}>
                {approving ? <LoaderCircle className="spin-icon" size={14} /> : <Save size={14} />}
                {approving ? "Saving" : "Approve & save"}
              </button>}
            <button className={`act quiet${editing ? " on" : ""}`} onClick={() => setEditing((value) => !value)}><Pencil size={14} /> Edit</button>
            <button className="act primary" disabled={Boolean(running)}
              onClick={() => void runScenario(selected)}>
              {running === selected.id ? <LoaderCircle className="spin-icon" size={15} /> : <Play size={15} />}
              {running === selected.id ? "Running" : selected.result ? "Run again" : "Run scenario"}
            </button>
          </div>
        </header>

        {editing && <ScenarioEditor scenario={selected} rooms={project.rooms.map((room) => room.title)}
          onChange={(next, expectationOnly) => replace(markBenchmarkDraft(expectationOnly
            ? recheck(next, next.expected)
            : { ...next, result: undefined }))} />}

        <section className="ai-test-conversation card">
          <div className="ai-test-section-head"><b>Conversation</b><span>Microphone · {selected.room} · {selected.person || "Unrecognized speaker"}</span></div>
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

        {selected.result?.exchanges.length ? <AiTraceViewer
          exchanges={selected.result.exchanges}
          microphoneRoom={selected.room}
          person={selected.person} /> : null}

        {selected.result && <WorldDiff project={project} world={world}
          before={selected.result.before} after={selected.result.after}
          exchanges={selected.result.exchanges} />}

        {selected.result?.beforeMemories && selected.result.afterMemories && <TestMemoryViewer
          project={project} before={selected.result.beforeMemories}
          after={selected.result.afterMemories} exchanges={selected.result.exchanges} />}

        <section className="ai-test-oracle card">
          <div className="ai-test-section-head"><b>Expected result</b><div className="ai-test-section-head-actions">
            <button className={`act quiet${editingExpected ? " on" : ""}`}
              onClick={() => setEditingExpected((value) => !value)}><Pencil size={13} /> Edit conditions</button>
            {selected.result && !selected.result.error && <span className={passed ? "pass" : "fail"}>{passed ? "All conditions matched" : "Needs review"}</span>}
          </div>
          </div>
          <p className="ai-test-ground-truth">{selected.benchmark.expected_result}</p>
          {editingExpected && <ExpectedConditionsEditor expected={selected.expected}
            rooms={project.rooms.map((room) => room.title)} defaultRoom={selected.room} onChange={(expected) =>
              replace(markBenchmarkDraft(recheck(selected, expected)))} />}
          <div className="ai-test-checks">
            {visibleChecks.map((check, index) =>
                <div key={index} className={`ai-test-check${selected.result && !selected.result.error ? check.passed ? " pass" : " fail" : ""}`}>
                  {selected.result && !selected.result.error ? check.passed ? <CheckCircle2 size={17} /> : <XCircle size={17} /> : <i />}
                  <span><b>{check.label}</b><small>{check.detail}</small></span>
                </div>)}
          </div>
        </section>

        <section className="ai-test-auditor card">
          <div className="ai-test-section-head"><b>Test auditor</b><span>Top-down editor</span></div>
          <div className="ai-test-ai-edit">
            <Sparkles size={16} />
            <textarea rows={2} value={aiRequest} onChange={(event) => setAiRequest(event.target.value)}
              placeholder="Ask the auditor to change anything about this test—its situation, microphone context, setup, prompts, or expected outcome." />
            <button className="act" disabled={aiBusy || !aiRequest.trim()} onClick={() => void reviseWithAi()}>
              {aiBusy ? <LoaderCircle className="spin-icon" size={14} /> : <Sparkles size={14} />} Ask auditor
            </button>
          </div>
          <p className="ai-test-ai-note">The auditor sees the complete test, house graph, state, memories, scenes, automations, people, and microphone context. It may rewrite any part of the test, but has no controller tools and cannot run or change the house.</p>
        </section>

        {selected.result && <footer className="ai-test-run-actions" aria-label="Scenario actions">
          {selected.benchmark.status === "draft" && !selected.result.error
            && <button className="act primary" disabled={approving}
              onClick={() => void approveSelectedBenchmark()}>
              {approving ? <LoaderCircle className="spin-icon" size={14} /> : <CheckCircle2 size={14} />}
              {approving ? "Saving" : "Approve & save"}
            </button>}
          <button className="act" onClick={addScenario}><Plus size={14} /> Add</button>
          <button className="act" onClick={editScenario}><Pencil size={14} /> Edit</button>
          <button className="act remove" onClick={removeScenario}><Trash2 size={14} /> Remove</button>
        </footer>}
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
  return <section id="ai-test-editor" className="ai-test-editor card">
    <div className="ai-test-section-head"><b>Manual scenario editor</b><span>Changes are saved in this browser</span></div>
    <div className="ai-test-editor-grid">
      <label>Title<input value={scenario.title} onChange={(event) => patch({ title: event.target.value })} /></label>
      <label>Complexity<select value={scenario.complexity} onChange={(event) => patch({ complexity: Number(event.target.value) as AiTestScenario["complexity"] })}>
        {[1, 2, 3, 4, 5].map((value) => <option key={value}>{value}</option>)}</select></label>
      <label>Source room<RoomSelect rooms={rooms} value={scenario.room} onChange={(room) => patch({ room })} /></label>
      <label>Microphone speaker<input value={scenario.person ?? ""} placeholder="Unrecognized"
        onChange={(event) => patch({ person: event.target.value.trim() || undefined })} /></label>
      <label className="wide">Purpose<input value={scenario.why} onChange={(event) => patch({ why: event.target.value })} /></label>
      <label className="wide">Human-authored expected result<textarea rows={3}
        value={scenario.benchmark.expected_result}
        onChange={(event) => patch({ benchmark: { ...scenario.benchmark,
          expected_result: event.target.value } })} /></label>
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
    <ExpectedConditionsEditor expected={scenario.expected} rooms={rooms} defaultRoom={scenario.room}
      onChange={(expected) => patch({ expected }, true)} />
  </section>;
}

function ExpectedConditionsEditor({ expected, rooms, defaultRoom = rooms[0] ?? "", onChange }: {
  expected: TestExpectation[]; rooms: string[]; defaultRoom?: string;
  onChange: (expected: TestExpectation[]) => void;
}) {
  return <div className="ai-test-edit-block ai-test-expected-editor"><b>Expected conditions · manually editable</b>
    {expected.map((item) => <ExpectedRow key={item.id} item={item} rooms={rooms}
      onChange={(change) => onChange(expected.map((candidate) => candidate.id === item.id
        ? { ...candidate, ...change } as TestExpectation : candidate))}
      onRemove={() => onChange(expected.filter((candidate) => candidate.id !== item.id))} />)}
    <button className="act quiet" onClick={() => onChange([...expected,
      { id: uid("expected"), type: "room_lights", room: defaultRoom, state: "on" }])}>
      <Plus size={13} /> Add expected condition
    </button>
  </div>;
}

function ExpectedRow({ item, rooms, onChange, onRemove }: {
  item: TestExpectation; rooms: string[]; onChange: (change: Partial<TestExpectation>) => void; onRemove: () => void;
}) {
  function changeType(type: TestExpectation["type"]) {
    if (type === "room_lights") onChange({ type, room: rooms[0] ?? "", state: "on" } as Partial<TestExpectation>);
    else if (type === "room_has_light_on") onChange({ type, room: rooms[0] ?? "" } as Partial<TestExpectation>);
    else if (type === "room_lights_dimmer") onChange({ type, room: rooms[0] ?? "" } as Partial<TestExpectation>);
    else if (type === "scheduled_room_lights") onChange({ type, room: rooms[0] ?? "", state: "off",
      min_seconds: 60, max_seconds: 120 } as Partial<TestExpectation>);
    else if (type === "room_unchanged" || type === "room_context") onChange({ type, room: rooms[0] ?? "" } as Partial<TestExpectation>);
    else if (type === "reply_contains" || type === "reply_excludes") onChange({ type, text: "" } as Partial<TestExpectation>);
    else if (type === "tool_called" || type === "tool_not_called") onChange({ type, tool: "upsert_memory" } as Partial<TestExpectation>);
    else if (type === "memory_count") onChange({ type, delta: 0 } as Partial<TestExpectation>);
    else if (type === "memory_absent") onChange({ type, contains: "" } as Partial<TestExpectation>);
    else if (type === "memory") onChange({ type, scope: "household", subject_kind: "house",
      subject: "", contains: [], projected: true } as Partial<TestExpectation>);
    else if (type === "graph_node") onChange({ type, kind: "room", subject: rooms[0] ?? "",
      field: "description", contains: "" } as Partial<TestExpectation>);
    else if (type === "automation") onChange({ type, trigger_device: "", action_target: "",
      action_command: "on" } as Partial<TestExpectation>);
    else onChange({ type } as Partial<TestExpectation>);
  }
  return <div className="ai-test-condition-row expected">
    <select value={item.type} onChange={(event) => changeType(event.target.value as TestExpectation["type"])}>
      <option value="room_lights">all room lights</option><option value="room_has_light_on">some useful light</option><option value="room_lights_dimmer">room becomes dimmer</option><option value="room_unchanged">room unchanged</option>
      <option value="scheduled_room_lights">scheduled room lights</option>
      <option value="no_changes">no device changes</option><option value="asks">asks a question</option>
      <option value="reply_contains">reply includes</option><option value="reply_excludes">reply excludes</option>
      <option value="room_context">conversation room</option>
      <option value="tool_called">tool is called</option><option value="tool_not_called">tool is not called</option>
      <option value="memory_count">memory count change</option><option value="memory">structured memory</option>
      <option value="memory_absent">memory absent</option><option value="graph_schema">context graph schema</option>
      <option value="graph_relations">context graph relations</option><option value="graph_node">context graph field</option>
      <option value="automation">saved automation</option>
    </select>
    {(item.type === "room_lights" || item.type === "room_has_light_on" || item.type === "room_lights_dimmer" || item.type === "scheduled_room_lights" || item.type === "room_unchanged" || item.type === "room_context") &&
      <RoomSelect rooms={rooms} value={item.room} onChange={(room) => onChange({ room } as Partial<TestExpectation>)} />}
    {item.type === "room_lights" && <>
      <select value={item.state} onChange={(event) => onChange({ state: event.target.value as "on" | "off" })}><option value="on">on</option><option value="off">off</option></select>
      <input type="number" min="0" max="100" aria-label="Expected level, blank for any" placeholder="any %" value={item.level ?? ""}
        onChange={(event) => onChange({ level: event.target.value === "" ? undefined : Number(event.target.value) })} />
    </>}
    {item.type === "room_has_light_on" && <input type="number" min="0" max="100" aria-label="Optional useful light level"
      placeholder="any level" value={item.level ?? ""} onChange={(event) => onChange({
        level: event.target.value === "" ? undefined : Number(event.target.value),
      } as Partial<TestExpectation>)} />}
    {item.type === "scheduled_room_lights" && <>
      <select value={item.state} onChange={(event) => onChange({ state: event.target.value as "on" | "off" })}><option value="on">on</option><option value="off">off</option></select>
      <input type="number" min="1" max="86400" aria-label="Minimum delay in seconds" value={item.min_seconds ?? 60}
        onChange={(event) => onChange({ min_seconds: Number(event.target.value) } as Partial<TestExpectation>)} />
      <input type="number" min="1" max="86400" aria-label="Maximum delay in seconds" value={item.max_seconds ?? 120}
        onChange={(event) => onChange({ max_seconds: Number(event.target.value) } as Partial<TestExpectation>)} />
    </>}
    {(item.type === "reply_contains" || item.type === "reply_excludes") && <input value={item.text}
      placeholder="words" onChange={(event) => onChange({ text: event.target.value } as Partial<TestExpectation>)} />}
    {(item.type === "tool_called" || item.type === "tool_not_called") && <input value={item.tool}
      placeholder="Core tool" onChange={(event) => onChange({ tool: event.target.value } as Partial<TestExpectation>)} />}
    {(item.type === "tool_called" || item.type === "tool_not_called") && <input
      value={item.arguments_contain ?? ""} placeholder="arguments contain"
      onChange={(event) => onChange({ arguments_contain: event.target.value.trim() || undefined } as Partial<TestExpectation>)} />}
    {item.type === "tool_called" && <input type="number" min="1" max="20" aria-label="Minimum matching calls"
      value={item.min_calls ?? 1} onChange={(event) => onChange({ min_calls: Number(event.target.value) } as Partial<TestExpectation>)} />}
    {item.type === "memory_count" && <input type="number" value={item.delta} aria-label="Memory count change"
      onChange={(event) => onChange({ delta: Number(event.target.value) } as Partial<TestExpectation>)} />}
    {item.type === "memory_absent" && <input value={item.contains} placeholder="record text"
      onChange={(event) => onChange({ contains: event.target.value } as Partial<TestExpectation>)} />}
    {item.type === "memory" && <>
      <select value={item.scope} onChange={(event) => onChange({ scope: event.target.value as "household" | "person" } as Partial<TestExpectation>)}>
        <option value="household">household</option><option value="person">person</option>
      </select>
      <select value={item.subject_kind} onChange={(event) => onChange({ subject_kind: event.target.value as typeof item.subject_kind } as Partial<TestExpectation>)}>
        <option value="house">house</option><option value="room">room</option><option value="device">device</option>
        <option value="scene">scene</option><option value="person">person</option>
      </select>
      {item.subject_kind === "room"
        ? <RoomSelect rooms={rooms} value={item.subject} onChange={(subject) => onChange({ subject } as Partial<TestExpectation>)} />
        : <input value={item.subject} placeholder="subject" onChange={(event) => onChange({ subject: event.target.value } as Partial<TestExpectation>)} />}
      <input value={item.contains.join(", ")} placeholder="record contains"
        onChange={(event) => onChange({ contains: event.target.value.split(",").map((part) => part.trim()).filter(Boolean) } as Partial<TestExpectation>)} />
    </>}
    {item.type === "graph_node" && <>
      <select value={item.kind} onChange={(event) => onChange({ kind: event.target.value } as Partial<TestExpectation>)}>
        <option value="house">house</option><option value="room">room</option><option value="device">device</option>
        <option value="scene">scene</option><option value="binding">binding</option><option value="furniture">furniture</option>
      </select>
      {item.kind === "room"
        ? <RoomSelect rooms={rooms} value={item.subject} onChange={(subject) => onChange({ subject } as Partial<TestExpectation>)} />
        : <input value={item.subject} placeholder="subject" onChange={(event) => onChange({ subject: event.target.value } as Partial<TestExpectation>)} />}
      <input value={item.field} placeholder="field" onChange={(event) => onChange({ field: event.target.value } as Partial<TestExpectation>)} />
      <input value={item.contains} placeholder="contains" onChange={(event) => onChange({ contains: event.target.value } as Partial<TestExpectation>)} />
    </>}
    {item.type === "automation" && <>
      <input value={item.trigger_device ?? ""} placeholder="trigger device"
        onChange={(event) => onChange({ trigger_device: event.target.value || undefined } as Partial<TestExpectation>)} />
      <input value={item.trigger_time ?? ""} placeholder="or HH:MM"
        onChange={(event) => onChange({ trigger_time: event.target.value || undefined } as Partial<TestExpectation>)} />
      <input value={item.trigger_key ?? ""} placeholder="trigger key"
        onChange={(event) => onChange({ trigger_key: event.target.value || undefined } as Partial<TestExpectation>)} />
      <select value={typeof item.trigger_becomes === "boolean" ? String(item.trigger_becomes) : ""}
        onChange={(event) => onChange(event.target.value === ""
          ? { trigger_becomes: undefined } as Partial<TestExpectation>
          : { trigger_becomes: event.target.value === "true" } as Partial<TestExpectation>)}>
        <option value="">any state</option><option value="true">true / occupied / open</option>
        <option value="false">false / vacant / closed</option>
      </select>
      <input type="number" min="1" max="86400" value={item.trigger_for_seconds ?? ""}
        placeholder="held seconds" aria-label="Trigger held seconds"
        onChange={(event) => onChange({ trigger_for_seconds: event.target.value === ""
          ? undefined : Number(event.target.value) } as Partial<TestExpectation>)} />
      <input value={item.condition_time_range?.join(", ") ?? ""} placeholder="window: 22:00, 06:00"
        onChange={(event) => {
          const values = event.target.value.split(",").map((part) => part.trim());
          onChange({ condition_time_range: values.length === 2 && values.every(Boolean)
            ? values as [string, string] : undefined } as Partial<TestExpectation>);
        }} />
      <input value={Array.isArray(item.action_target) ? item.action_target.join(", ") : item.action_target} placeholder="action target"
        onChange={(event) => onChange({ action_target: event.target.value } as Partial<TestExpectation>)} />
      <input value={Array.isArray(item.action_command) ? item.action_command.join(", ") : item.action_command} placeholder="action command"
        onChange={(event) => onChange({ action_command: event.target.value } as Partial<TestExpectation>)} />
      <input value={item.action_args_contains ?? ""} placeholder="action args contain"
        onChange={(event) => onChange({ action_args_contains: event.target.value || undefined } as Partial<TestExpectation>)} />
      <input type="number" min="0" max="100" value={item.action_level_min ?? ""}
        placeholder="min level" aria-label="Minimum action level"
        onChange={(event) => onChange({ action_level_min: event.target.value === ""
          ? undefined : Number(event.target.value) } as Partial<TestExpectation>)} />
      <input type="number" min="0" max="100" value={item.action_level_max ?? ""}
        placeholder="max level" aria-label="Maximum action level"
        onChange={(event) => onChange({ action_level_max: event.target.value === ""
          ? undefined : Number(event.target.value) } as Partial<TestExpectation>)} />
    </>}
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
  const [person, setPerson] = useState("AI Test Resident");
  const [prompts, setPrompts] = useState("");
  const [expectedResult, setExpectedResult] = useState("");
  const [setupMode, setSetupMode] = useState<"auditor" | "manual">("auditor");
  const [manualSetup, setManualSetup] = useState<TestSetup[]>([]);
  const [materialized, setMaterialized] = useState<{
    scenario: AiTestScenario; snapshot: HouseSnapshot; world: WorldModel | null; summary: string;
  } | null>(null);
  const [busy, setBusy] = useState(false);

  function change<T>(setter: (value: T) => void, value: T) {
    setter(value);
    setMaterialized(null);
  }

  function updateManualSetup(id: string, update: Partial<TestSetup>) {
    change(setManualSetup, manualSetup.map((item) => item.id === id ? { ...item, ...update } : item));
  }

  async function materialize() {
    const authoredPrompts = prompts.split("\n").map((prompt) => prompt.trim()).filter(Boolean);
    const desired = expectedResult.trim();
    if (!source || !authoredPrompts.length || !desired || busy) return;
    setBusy(true);
    try {
      const [contextGraph, { memories }, snapshot, houseWorld, { people }] = await Promise.all([
        api.contextGraph(person || undefined), api.memories(), api.snapshot(), api.world(), api.people(),
      ]);
      const draft: AiTestScenario = {
        id: uid("scenario"), title: "New benchmark case", complexity: 3, room: source,
        prompts: authoredPrompts, why: "Human-authored benchmark case.",
        setup: setupMode === "manual" ? manualSetup : [],
        expected: [{ id: uid("expected"), type: "no_changes" }],
        custom: true, person: person.trim() || undefined,
        benchmark: {
          status: "draft", revision: 1, expected_result: desired, setup_mode: setupMode,
        },
      };
      const context = {
        project, context_graph: contextGraph, memories, snapshot, world: houseWorld, people,
        microphone: { room: source, recognized_person: person.trim() || null },
      };
      const response = await api.materializeAiTestScenario(
        JSON.parse(JSON.stringify(draft)) as Record<string, unknown>, desired, setupMode, context,
      );
      const scenario = normalizeAuditedScenario(response.scenario, draft, project);
      scenario.benchmark = {
        status: "draft", revision: 1, expected_result: desired, setup_mode: setupMode,
        materialized_at: new Date().toISOString(),
      };
      setMaterialized({ scenario, snapshot, world: houseWorld, summary: response.summary || "Expected result materialized" });
      toast.success("Expected result materialized — inspect the preview before saving");
    } catch (error) {
      toast.error(error instanceof Error ? error.message : String(error));
    } finally {
      setBusy(false);
    }
  }

  function addDraft() {
    if (!materialized) return;
    onCreate(materialized.scenario);
    toast.success("Draft added locally — run and approve it before it is saved to Core");
  }

  return <section className="ai-test-new card">
    <div className="ai-test-section-head"><b>New benchmark case</b><button className="icon-btn" onClick={onCancel}><X size={16} /></button></div>
    <div className="ai-test-editor-grid">
      <label>Microphone room<RoomSelect rooms={project.rooms.map((room) => room.title)} value={source}
        onChange={(value) => change(setSource, value)} /></label>
      <label>Recognized speaker<input value={person} placeholder="Unrecognized"
        onChange={(event) => change(setPerson, event.target.value)} /></label>
      <label className="wide">User input · one turn per line<textarea autoFocus rows={4} value={prompts}
        placeholder={"Movie time.\nA little cozier, and keep the hallway dark when we do this."}
        onChange={(event) => change(setPrompts, event.target.value)} /></label>
      <label className="wide">Expected result<textarea rows={4} value={expectedResult}
        placeholder="A reusable Movie scene is created and activated. The follow-up updates that scene, and the hallway stays dark."
        onChange={(event) => change(setExpectedResult, event.target.value)} /></label>
    </div>
    <fieldset className="ai-test-setup-choice">
      <legend>Starting situation</legend>
      <label className={setupMode === "auditor" ? "on" : ""}><input type="radio" name="setup-mode"
        checked={setupMode === "auditor"} onChange={() => change(setSetupMode, "auditor")} />
        <span><b>Let the auditor choose</b><small>Recommended · chooses the minimum state needed to make success and failure observable.</small></span></label>
      <label className={setupMode === "manual" ? "on" : ""}><input type="radio" name="setup-mode"
        checked={setupMode === "manual"} onChange={() => change(setSetupMode, "manual")} />
        <span><b>Set it manually</b><small>The materializer must preserve these starting conditions exactly.</small></span></label>
    </fieldset>
    {setupMode === "manual" && <div className="ai-test-edit-block ai-test-manual-setup"><b>Manual starting world</b>
      {manualSetup.map((item) => <div className="ai-test-condition-row" key={item.id}>
        <RoomSelect rooms={project.rooms.map((room) => room.title)} value={item.room}
          onChange={(room) => updateManualSetup(item.id, { room })} />
        <select value={item.state} onChange={(event) => updateManualSetup(item.id,
          { state: event.target.value as TestSetup["state"] })}>
          <option value="off">lights off</option><option value="on">lights on</option>
        </select>
        {item.state === "on" && <input type="number" min="1" max="100" aria-label="Starting level"
          value={item.level ?? 70} onChange={(event) => updateManualSetup(item.id,
            { level: Number(event.target.value) })} />}
        <button className="icon-btn" title="Remove starting condition"
          onClick={() => change(setManualSetup, manualSetup.filter((candidate) => candidate.id !== item.id))}><X size={14} /></button>
      </div>)}
      <button className="act quiet" onClick={() => change(setManualSetup, [...manualSetup,
        { id: uid("setup"), room: source, state: "off" }])}><Plus size={13} /> Add starting condition</button>
    </div>}
    <p className="hint">The reference agent sees the whole house but cannot call the candidate AI or control anything. It converts your expected result into flexible benchmark conditions and a hypothetical preview.</p>
    <div className="ai-test-new-actions"><button className="act quiet" disabled={busy} onClick={onCancel}>Cancel</button>
      <button className="act primary" disabled={busy || !source || !prompts.trim() || !expectedResult.trim()} onClick={() => void materialize()}>
        {busy ? <LoaderCircle className="spin-icon" size={14} /> : <Sparkles size={14} />}
        {busy ? "Materializing" : materialized ? "Materialize again" : "Materialize expected result"}
      </button></div>
    {materialized && <MaterializedBenchmarkPreview project={project} materialized={materialized}
      onChange={(scenario) => setMaterialized({ ...materialized, scenario })} onAdd={addDraft} />}
  </section>;
}

function MaterializedBenchmarkPreview({ project, materialized, onChange, onAdd }: {
  project: Project;
  materialized: { scenario: AiTestScenario; snapshot: HouseSnapshot; world: WorldModel | null; summary: string };
  onChange: (scenario: AiTestScenario) => void;
  onAdd: () => void;
}) {
  const { scenario, snapshot, world, summary } = materialized;
  const preview = expectedStatePreview(snapshot, scenario.setup, scenario.expected);
  const exchange: TestExchange = {
    prompt: scenario.benchmark.expected_result,
    turn: { reply: "Reference expectation", room: scenario.room, tool_calls: [], seconds: 0 },
    after: preview.after,
  };
  return <div className="ai-test-materialized">
    <div className="ai-test-materialized-head"><div><Sparkles size={16} /><span><b>{scenario.title}</b><small>{summary}</small></span></div>
      <span>Complexity {scenario.complexity}</span></div>
    <p>{scenario.why}</p>
    <div className="ai-test-preview-setup"><b>Starting world · {scenario.benchmark.setup_mode === "auditor" ? "auditor chosen" : "manual"}</b>
      {scenario.setup.length ? scenario.setup.map((condition) => <span key={condition.id}>{condition.room} · lights {condition.state}{condition.level == null ? "" : ` at ${condition.level}%`}</span>)
        : <span>No starting device overrides</span>}
    </div>
    <div className="ai-test-preview-oracle"><b>Materialized expected result</b>
      <p>{scenario.benchmark.expected_result}</p>
      {scenario.expected.map((condition) => <span key={condition.id}><CheckCircle2 size={14} />{expectationLabel(condition)}</span>)}
    </div>
    <ExpectedConditionsEditor expected={scenario.expected}
      rooms={project.rooms.map((room) => room.title)} defaultRoom={scenario.room}
      onChange={(expected) => onChange(markBenchmarkDraft({ ...scenario, expected }))} />
    <div className="ai-test-preview-world-label"><b>Hypothetical state preview</b><span>Flexible constraints remain flexible; this is not a candidate-AI run.</span></div>
    <WorldDiff project={project} world={world} before={preview.before} after={preview.after} exchanges={[exchange]} />
    <div className="ai-test-materialized-save"><span><Pencil size={16} /> This stays in your browser as a draft. Run it, inspect the result, then approve it before Core stores it.</span>
      <button className="act primary" onClick={onAdd}><Plus size={15} /> Add draft</button></div>
  </div>;
}

function actionSummary(calls: { name: string; arguments: Record<string, unknown> }[]) {
  if (!calls.length) return "No spoken response or Core calls.";
  return calls.map((call) => `${call.name}(${Object.entries(call.arguments).map(([key, value]) => `${key}: ${typeof value === "string" ? value : JSON.stringify(value)}`).join(", ")})`).join(" · ");
}

function expectationLabel(condition: TestExpectation) {
  if (condition.type === "room_lights") return `${condition.room} lights ${condition.state}${condition.level == null ? "" : ` at ${condition.level}%`}`;
  if (condition.type === "room_has_light_on") return `${condition.room} has some light on${condition.level == null ? "" : ` near ${condition.level}%`}`;
  if (condition.type === "room_lights_dimmer") return `${condition.room} becomes softer without going dark`;
  if (condition.type === "scheduled_room_lights") return `${condition.room} lights scheduled ${condition.state} in ${condition.min_seconds ?? 1}–${condition.max_seconds ?? 86400}s`;
  if (condition.type === "room_unchanged") return `${condition.room} stays unchanged`;
  if (condition.type === "no_changes") return "No device state changes";
  if (condition.type === "asks") return "AI asks for clarification";
  if (condition.type === "room_context") return `Conversation ends in ${condition.room}`;
  if (condition.type === "tool_called" || condition.type === "tool_not_called") {
    const count = condition.type === "tool_called" && (condition.min_calls ?? 1) > 1
      ? ` at least ${condition.min_calls} times` : "";
    return `${condition.tool} ${condition.type === "tool_called" ? `is called${count}` : "is not called"}${condition.arguments_contain ? ` with “${condition.arguments_contain}”` : ""}`;
  }
  if (condition.type === "memory_count") return `Memory count ${condition.delta < 0 ? "" : "+"}${condition.delta}`;
  if (condition.type === "memory_absent") return `No active memory containing “${condition.contains}”`;
  if (condition.type === "memory") return `${condition.scope} memory ABOUT ${condition.subject || condition.subject_kind}`;
  if (condition.type === "graph_schema") return "Context graph uses juno.context_graph.v1";
  if (condition.type === "graph_relations") return "Only CONTAINS, CONNECTS, and ABOUT relations";
  if (condition.type === "graph_node") return `${condition.kind} ${condition.subject || "node"} · ${condition.field} includes “${condition.contains}”`;
  if (condition.type === "automation") return `${condition.trigger_device ?? condition.trigger_time ?? "trigger"} → ${condition.action_target} ${condition.action_command}`;
  return `Reply ${condition.type === "reply_contains" ? "includes" : "excludes"} “${condition.text}”`;
}
