import { useCallback, useEffect, useRef, useState } from "react";
import { Check, FlaskConical, LoaderCircle, MessagesSquare, RefreshCw, Send, XCircle } from "lucide-react";
import { toast } from "sonner";
import { api, type AiConversation, type AiConversationTurn, type AiToolCall, type AiTurn,
  type Project } from "../../api";
import { browserUuid } from "../../lib/uuid";
import { aiCallOutcome, aiCallSummary } from "../../lib/ai-call";
import { generatedScenario } from "../ai-tests/generated";
import { appendAiTestScenario } from "../ai-tests/storage";

type Entry = {
  id: string;
  said: string;
  source: string;
  state: "working" | "done" | "error";
  turn?: AiTurn;
  error?: string;
};

const STORAGE_KEY = "juno.command-tester.v2";
const LEGACY_STORAGE_KEY = "juno.command-tester.v1";

type SavedTester = {
  source: string;
  said: string;
  sessionId: string;
  entries: Entry[];
};

// App tabs unmount their page component, but they do not terminate the browser process or the
// request. Keep the promise at module scope so returning to Command Tester reattaches to the live
// turn instead of rewriting it as “Interrupted” while Core is actually creating the rule.
const activeRequests = new Map<string, Promise<AiTurn>>();

function persistFinishedEntry(id: string, update: Partial<Entry>) {
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return;
    const saved = JSON.parse(raw) as Partial<SavedTester>;
    if (!Array.isArray(saved.entries)) return;
    saved.entries = saved.entries.map((entry) => entry?.id === id ? { ...entry, ...update } : entry);
    localStorage.setItem(STORAGE_KEY, JSON.stringify(saved));
  } catch {
    // The visible component still receives the result; storage is only continuity.
  }
}

function trackRequest(id: string, request: Promise<AiTurn>) {
  activeRequests.set(id, request);
  void request.then(
    (turn) => persistFinishedEntry(id, { state: "done", turn, error: undefined }),
    (error) => persistFinishedEntry(id, {
      state: "error",
      error: error instanceof Error ? error.message : String(error),
    }),
  ).finally(() => activeRequests.delete(id));
  return request;
}

function restoreTester(): SavedTester {
  const empty = { source: "", said: "", sessionId: "", entries: [] };
  try {
    const current = localStorage.getItem(STORAGE_KEY);
    const raw = current ?? localStorage.getItem(LEGACY_STORAGE_KEY);
    if (!raw) return empty;
    const value = JSON.parse(raw) as Partial<SavedTester>;
    let entries = Array.isArray(value.entries) ? value.entries.filter((entry): entry is Entry =>
      Boolean(entry) && typeof entry.id === "string" && typeof entry.said === "string"
      && typeof entry.source === "string" && ["working", "done", "error"].includes(entry.state))
      .map((entry) => entry.state === "working" && !activeRequests.has(entry.id)
        ? { ...entry, state: "error" as const,
            error: "Result unavailable after page reload. Check Automations before retrying." }
        : entry) : [];
    // v1 appended entries (oldest first). v2 prepends them, so reverse exactly once while
    // migrating rather than making an existing conversation look randomly ordered.
    if (current === null) entries = entries.reverse();
    return {
      source: typeof value.source === "string" ? value.source : "",
      said: typeof value.said === "string" ? value.said : "",
      sessionId: typeof value.sessionId === "string" ? value.sessionId : "",
      entries,
    };
  } catch {
    return empty;
  }
}

/** A deliberately thin visual client for the same AI HTTP entry point the phone uses.
 *
 * This does not implement another command language or hand-craft automation documents. The AI
 * receives all of Core's current tool schemas, so a sentence can control any device, inspect the
 * physical model, or create/change a rule with the exact validation the rest of the house uses.
 */
export function CommandTesterPage({ project, refresh, onOpenTests }: {
  project: Project;
  refresh: () => void;
  onOpenTests: () => void;
}) {
  const [restored] = useState(restoreTester);
  const [source, setSource] = useState(restored.source || project.rooms[0]?.title || "");
  const [said, setSaid] = useState(restored.said);
  const [entries, setEntries] = useState<Entry[]>(restored.entries);
  const [busy, setBusy] = useState(
    restored.entries.some((entry) => entry.state === "working" && activeRequests.has(entry.id)),
  );
  const [conversations, setConversations] = useState<AiConversation[]>([]);
  const [historyBusy, setHistoryBusy] = useState(true);
  const [historyError, setHistoryError] = useState("");
  const [importing, setImporting] = useState<string | null>(null);
  const sessionId = useRef(restored.sessionId || browserUuid());

  const loadConversations = useCallback(async (quiet = false) => {
    if (!quiet) setHistoryBusy(true);
    try {
      const answer = await api.conversations();
      if (answer.error) throw new Error(answer.error);
      setConversations(answer.conversations ?? []);
      setHistoryError("");
    } catch (error) {
      setHistoryError(error instanceof Error ? error.message : String(error));
    } finally {
      if (!quiet) setHistoryBusy(false);
    }
  }, []);

  // Core owns the cross-client transcript. Poll while this page is visible so a turn made in
  // Expo Go or Web UI appears here without reloading the Configurator.
  useEffect(() => {
    void loadConversations();
    const timer = window.setInterval(() => void loadConversations(true), 5_000);
    return () => window.clearInterval(timer);
  }, [loadConversations]);

  // The tester is a conversation, not a transient form. Keep its transcript, draft, selected
  // room and AI session together so changing tabs or reloading does not silently start over.
  useEffect(() => {
    try {
      localStorage.setItem(STORAGE_KEY, JSON.stringify({
        source, said, entries, sessionId: sessionId.current,
      } satisfies SavedTester));
    } catch {
      // Private browsing/storage quotas should not make the command surface unusable.
    }
  }, [source, said, entries]);

  // A project import or a room rename can invalidate the selected title. Keep the source valid,
  // but preserve it through ordinary live refreshes so several commands still have one context.
  useEffect(() => {
    if (!project.rooms.some((room) => room.title === source)) setSource(project.rooms[0]?.title ?? "");
  }, [project.rooms, source]);

  // Reattach when the user clicks to another configurator tab and comes back during a hosted
  // turn. The request owns the work; the page merely renders its eventual receipt.
  useEffect(() => {
    const pending = entries.filter((entry) => entry.state === "working")
      .map((entry) => ({ entry, request: activeRequests.get(entry.id) }))
      .filter((item): item is { entry: Entry; request: Promise<AiTurn> } => Boolean(item.request));
    if (pending.length === 0) return;
    setBusy(true);
    let mounted = true;
    for (const { entry, request } of pending) {
      void request.then((turn) => {
        if (!mounted) return;
        setEntries((current) => current.map((candidate) => candidate.id === entry.id
          ? { ...candidate, state: "done", turn, error: undefined }
          : candidate));
      }, (error) => {
        if (!mounted) return;
        setEntries((current) => current.map((candidate) => candidate.id === entry.id
          ? { ...candidate, state: "error",
              error: error instanceof Error ? error.message : String(error) }
          : candidate));
      }).finally(() => {
        if (mounted) setBusy(false);
      });
    }
    return () => { mounted = false; };
    // Only the entries restored for this mount need reattachment.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  async function submit() {
    const command = said.trim();
    if (!command || !source || busy) return;
    const id = browserUuid();
    setBusy(true);
    setSaid("");
    setEntries((current) => [{ id, said: command, source, state: "working" }, ...current]);
    try {
      const turn = await trackRequest(
        id,
        api.askAi(command, source, sessionId.current, "command_tester"),
      );
      setEntries((current) => current.map((entry) => entry.id === id
        ? { ...entry, state: "done", turn }
        : entry));
      if (turn.room && project.rooms.some((room) => room.title === turn.room)) setSource(turn.room);
      // Device state and automation counts are Core's truth. Refresh after every completed turn
      // rather than trying to infer a UI mutation from the model's words.
      void refresh();
      void loadConversations(true);
    } catch (error) {
      setEntries((current) => current.map((entry) => entry.id === id
        ? { ...entry, state: "error", error: error instanceof Error ? error.message : String(error) }
        : entry));
    } finally {
      setBusy(false);
    }
  }

  function clearConversation() {
    const previous = sessionId.current;
    sessionId.current = browserUuid();
    setEntries([]);
    void api.forgetAiConversation(previous);
    window.setTimeout(() => void loadConversations(true), 250);
  }

  async function importTurns(
    turns: AiConversationTurn[],
    origin: string,
    importId: string,
  ) {
    if (importing || project.rooms.length === 0) return;
    const prompts = turns.map((turn) => turn.said).filter(Boolean);
    const recordedRoom = turns.find((turn) => turn.room
      && project.rooms.some((room) => room.title === turn.room))?.room;
    const recordedPerson = turns.find((turn) => turn.person)?.person;
    const room = recordedRoom || source || project.rooms[0]?.title || "";
    setImporting(importId);
    try {
      const scenario = await generatedScenario(project, prompts, room, origin, recordedPerson);
      appendAiTestScenario(project, scenario);
      toast.success("Added as a benchmark draft — add or refine the human expected result before saving");
      onOpenTests();
    } catch (error) {
      toast.error(error instanceof Error ? error.message : String(error));
    } finally {
      setImporting(null);
    }
  }

  return <div className="commands-page pane">
    <header className="commands-head">
      <div>
        <h1>Command tester</h1>
        <p className="lede">Any device, room, floor-plan, or automation command. Results stay silent unless there is something to say.</p>
      </div>
      {entries.length > 0 && <button className="act quiet" onClick={clearConversation}>Clear</button>}
    </header>

    <form className="command-compose" onSubmit={(event) => { event.preventDefault(); void submit(); }}>
      <label htmlFor="command-source">Source room</label>
      <div className="command-source-row">
        <select id="command-source" value={source} onChange={(event) => setSource(event.target.value)}
                disabled={busy || project.rooms.length === 0}>
          {project.rooms.length === 0 && <option value="">No rooms available</option>}
          {project.rooms.map((room) => <option key={room.id} value={room.title}>{room.title}</option>)}
        </select>
      </div>
      {project.rooms.length === 0 && <p className="command-no-source">Add a room in System Design before issuing a located command.</p>}
      <label htmlFor="command-text">Command</label>
      <div className="command-input-row">
        <textarea id="command-text" rows={3} value={said} disabled={busy || !source}
                  placeholder="Turn on the lights, then create a rule…"
                  onChange={(event) => setSaid(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
                      event.preventDefault();
                      void submit();
                    }
                  }} />
        <button className="act primary command-send" type="submit" disabled={busy || !source || !said.trim()}>
          {busy ? <LoaderCircle className="spin-icon" size={16} aria-label="Working" /> : <Send size={16} />}
          <span>{busy ? "Working" : "Send"}</span>
        </button>
      </div>
    </form>

    <section className="command-history" aria-live="polite" aria-label="Command results">
      {entries.map((entry) => <CommandResult key={entry.id} entry={entry}
        importing={importing === `local:${entry.id}`}
        onImport={() => void importTurns([{
          at: Date.now() / 1000,
          said: entry.said,
          reply: entry.turn?.reply ?? entry.error ?? "",
          room: entry.source,
          surface: "command_tester",
          tool_calls: entry.turn?.tool_calls ?? [],
        }], "Command Tester history", `local:${entry.id}`)} />)}
      {entries.length === 0 && <p className="empty command-empty">Ready.</p>}
    </section>

    <section className="conversation-log card" aria-label="All client conversation logs">
      <header className="conversation-log-head">
        <div><MessagesSquare size={18} /><span><b>All client conversations</b>
          <small>Expo Go, Web UI, voice, Configurator, and AI test turns retained by Core</small></span></div>
        <button className="icon-btn" title="Refresh conversations" disabled={historyBusy}
          onClick={() => void loadConversations()}>
          <RefreshCw size={15} className={historyBusy ? "spin-icon" : ""} />
        </button>
      </header>
      {historyError && <p className="conversation-log-error"><XCircle size={14} />{historyError}</p>}
      {!historyError && conversations.length === 0 && !historyBusy
        && <p className="empty conversation-log-empty">No retained conversations yet.</p>}
      <div className="conversation-list">
        {conversations.map((conversation, conversationIndex) => {
          const surfaces = [...new Set(conversation.turns.map((turn) =>
            conversationSurface(turn, conversation.id)))];
          const wholeId = `conversation:${conversation.id}`;
          return <details className="conversation-item" key={conversation.id} open={conversationIndex === 0}>
            <summary>
              <span><b>{surfaces.map(surfaceLabel).join(" · ")}</b>
                <small>{conversation.turns.length} turn{conversation.turns.length === 1 ? "" : "s"} · {when(conversation.updated_at)}</small></span>
              <code>{shortId(conversation.id)}</code>
            </summary>
            <div className="conversation-actions">
              <button className="act quiet" disabled={Boolean(importing) || conversation.turns.length === 0}
                onClick={() => void importTurns(
                  conversation.turns,
                  `${surfaces.map(surfaceLabel).join(" / ")} conversation log`,
                  wholeId,
                )}>
                {importing === wholeId ? <LoaderCircle className="spin-icon" size={13} /> : <FlaskConical size={13} />}
                Import conversation
              </button>
            </div>
            <div className="conversation-turns">
              {conversation.turns.map((turn, turnIndex) => {
                const turnId = `turn:${conversation.id}:${turnIndex}`;
                return <article className="conversation-turn" key={`${turn.at}-${turnIndex}`}>
                  <div className="conversation-turn-meta"><span>{surfaceLabel(conversationSurface(turn, conversation.id))}</span>
                    {turn.room && <span>{turn.room}</span>}{turn.person && <span>{turn.person}</span>}
                    <span>{when(turn.at)}</span></div>
                  <div className="conversation-line user"><b>User</b><p>{turn.said}</p></div>
                  <div className="conversation-line ai"><b>Juno</b><p>{turn.reply || "No spoken reply."}</p></div>
                  {!!turn.tool_calls?.length && <div className="conversation-tools">
                    {turn.tool_calls.map((call, index) => {
                      const outcome = aiCallOutcome(call);
                      return <code className={outcome.kind} title={outcome.detail}
                        key={`${call.name}-${index}`}>
                        <span>{aiCallSummary(call)}</span><b>{outcome.label}</b>
                      </code>;
                    })}
                  </div>}
                  <button className="act quiet conversation-import-turn" disabled={Boolean(importing)}
                    onClick={() => void importTurns(
                      [turn], `${surfaceLabel(conversationSurface(turn, conversation.id))} conversation turn`, turnId,
                    )}>
                    {importing === turnId ? <LoaderCircle className="spin-icon" size={12} /> : <FlaskConical size={12} />}
                    Add turn to AI Tests
                  </button>
                </article>;
              })}
            </div>
          </details>;
        })}
      </div>
    </section>
  </div>;
}

function CommandResult({ entry, importing, onImport }: {
  entry: Entry;
  importing: boolean;
  onImport: () => void;
}) {
  const failure = entry.state === "done" ? firstError(entry.turn?.tool_calls ?? []) : undefined;
  const changed = entry.state === "done" && didChange(entry.turn?.tool_calls ?? []);
  const reply = entry.turn?.reply.trim() ?? "";

  return <article className={`command-result ${entry.state}${failure ? " failed" : ""}`}>
    <div className="command-result-summary">
      <div className="command-said"><span>{entry.source}</span>{entry.said}</div>
      <div className="command-outcome">
        {entry.state === "working" && <><LoaderCircle className="spin-icon" size={15} aria-label="Working" /><span className="sr-only">Working</span></>}
        {entry.state === "error" && <><XCircle size={16} aria-hidden="true" /><span>{entry.error}</span></>}
        {failure && <><XCircle size={16} aria-hidden="true" /><span>{failure}</span></>}
        {entry.state === "done" && !failure && changed && <Check size={17} aria-label="Completed" />}
        {entry.state === "done" && !failure && !changed && reply && <span>{reply}</span>}
        {entry.state === "done" && !failure && !changed && !reply && <Check size={17} aria-label="Completed" />}
        {entry.state !== "working" && <button className="act quiet command-import-test"
          disabled={importing} onClick={onImport}>
          {importing ? <LoaderCircle className="spin-icon" size={12} /> : <FlaskConical size={12} />}
          Add to AI Tests
        </button>}
      </div>
    </div>
    {entry.state === "done" && entry.turn && <ExecutionTrace turn={entry.turn} />}
  </article>;
}

function conversationSurface(turn: AiConversationTurn, conversationId: string) {
  if (turn.surface) return turn.surface;
  // Turns retained before provenance was added still have useful client-shaped session ids.
  // Recover only unambiguous prefixes; UUID-only browser histories remain honestly unknown.
  const id = conversationId.toLowerCase();
  if (id.startsWith("expo-")) return "expo";
  if (id.startsWith("respeaker:") || id.includes("voice")) return "voice";
  if (id.startsWith("ai-suite-") || id.startsWith("eval-")) return "ai_tests";
  return "unknown";
}

function surfaceLabel(surface: string) {
  const labels: Record<string, string> = {
    expo: "Expo Go",
    webui: "Web UI",
    command_tester: "Command Tester",
    configurator: "Configurator",
    ai_tests: "AI Tests",
    voice: "Voice",
    ui: "UI",
    unknown: "Unknown client",
  };
  return labels[surface] ?? surface.replaceAll("_", " ");
}

function shortId(id: string) {
  return id.length > 18 ? `${id.slice(0, 8)}…${id.slice(-6)}` : id;
}

function when(seconds: number) {
  if (!Number.isFinite(seconds) || seconds <= 0) return "time unknown";
  return new Date(seconds * 1000).toLocaleString();
}

/** Core's result is the receipt for an action. Keep it intact here: summaries are useful, but
 * hiding an event, a partial room failure, or an automation id behind a green check defeats the
 * purpose of a command tester. */
function ExecutionTrace({ turn }: { turn: AiTurn }) {
  const route = routeLabel(turn.route);
  return <div className="command-trace">
    <div className="command-trace-meta">
      <span>{route}</span>
      <span>{Number.isFinite(turn.seconds) ? `${turn.seconds.toFixed(2)}s` : "—"}</span>
      {timingSummary(turn).map((part) => <span key={part}>{part}</span>)}
      {turn.completion_review && <span title={turn.completion_review.missing || turn.completion_review.reason}>
        {turn.completion_review.complete === true ? "verified" :
          turn.completion_review.complete === false ? "verification gap" : "verification unavailable"}
      </span>}
    </div>
    {turn.tool_calls.length === 0
      ? <div className="command-no-calls">No Core tool calls.</div>
      : turn.tool_calls.map((call, index) => <div className="command-call" key={`${call.name}-${index}`}>
          <div className="command-call-head">
            <code>{aiCallSummary(call)}</code>
            <span className={call.result.error ? "failed" : "ok"}>
              {call.result.error ? "Failed" : call.result.reading === true ? "Read" : "Executed"}
            </span>
          </div>
          <div className="command-call-arguments"><span>Arguments</span><code>{compactJson(call.arguments)}</code></div>
          <div className="command-call-result"><span>Core result</span><pre>{prettyJson(call.result)}</pre></div>
        </div>)}
  </div>;
}

function routeLabel(route: AiTurn["route"]) {
  if (route === "nlp") return "Deterministic NLP";
  if (route === "nlp_repaired") return "NLP + verified repair";
  if (route === "small") return "Small LLM";
  if (route === "large") return "Large LLM";
  return route ? route.replaceAll("_", " ") : "LLM";
}

function timingSummary(turn: AiTurn) {
  const timing = turn.timing;
  if (!timing) return [];
  const parts: string[] = [];
  if (typeof timing.parse === "number" && timing.parse > 0) parts.push(`parse ${timing.parse.toFixed(3)}s`);
  if (typeof timing.small === "number" && timing.small > 0) parts.push(`small ${timing.small.toFixed(2)}s`);
  if (typeof timing.large === "number" && timing.large > 0) parts.push(`large ${timing.large.toFixed(2)}s`);
  if (typeof timing.rounds === "number" && timing.rounds > 0) parts.push(`${timing.rounds} round${timing.rounds === 1 ? "" : "s"}`);
  return parts;
}

function compactJson(value: unknown) {
  try {
    return JSON.stringify(value);
  } catch {
    return String(value);
  }
}

function prettyJson(value: unknown) {
  try {
    return JSON.stringify(value, null, 2);
  } catch {
    return String(value);
  }
}

function firstError(calls: AiToolCall[]) {
  for (const call of calls) {
    if (typeof call.result.error === "string" && call.result.error) return call.result.error;
  }
  return undefined;
}

function didChange(calls: AiToolCall[]) {
  return calls.some((call) => call.result.ok === true && call.result.reading !== true);
}
