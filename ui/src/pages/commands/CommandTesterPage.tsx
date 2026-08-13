import { useEffect, useRef, useState } from "react";
import { Check, LoaderCircle, Send, XCircle } from "lucide-react";
import { api, type AiToolCall, type AiTurn, type Project } from "../../api";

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
export function CommandTesterPage({ project, refresh }: { project: Project; refresh: () => void }) {
  const [restored] = useState(restoreTester);
  const [source, setSource] = useState(restored.source || project.rooms[0]?.title || "");
  const [said, setSaid] = useState(restored.said);
  const [entries, setEntries] = useState<Entry[]>(restored.entries);
  const [busy, setBusy] = useState(
    restored.entries.some((entry) => entry.state === "working" && activeRequests.has(entry.id)),
  );
  const sessionId = useRef(restored.sessionId || crypto.randomUUID());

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
    const id = crypto.randomUUID();
    setBusy(true);
    setSaid("");
    setEntries((current) => [{ id, said: command, source, state: "working" }, ...current]);
    try {
      const turn = await trackRequest(id, api.askAi(command, source, sessionId.current));
      setEntries((current) => current.map((entry) => entry.id === id
        ? { ...entry, state: "done", turn }
        : entry));
      if (turn.room && project.rooms.some((room) => room.title === turn.room)) setSource(turn.room);
      // Device state and automation counts are Core's truth. Refresh after every completed turn
      // rather than trying to infer a UI mutation from the model's words.
      void refresh();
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
    sessionId.current = crypto.randomUUID();
    setEntries([]);
    void api.forgetAiConversation(previous);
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
      {entries.map((entry) => <CommandResult key={entry.id} entry={entry} />)}
      {entries.length === 0 && <p className="empty command-empty">Ready.</p>}
    </section>
  </div>;
}

function CommandResult({ entry }: { entry: Entry }) {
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
      </div>
    </div>
    {entry.state === "done" && entry.turn && <ExecutionTrace turn={entry.turn} />}
  </article>;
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
    </div>
    {turn.tool_calls.length === 0
      ? <div className="command-no-calls">No Core tool calls.</div>
      : turn.tool_calls.map((call, index) => <div className="command-call" key={`${call.name}-${index}`}>
          <div className="command-call-head">
            <code>{callSummary(call)}</code>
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

function callSummary(call: AiToolCall) {
  const target = [call.arguments.device, call.arguments.room, call.arguments.automation]
    .find((value) => typeof value === "string" || typeof value === "number");
  const command = call.arguments.command;
  return [call.name, target, command]
    .filter((value) => typeof value === "string" || typeof value === "number")
    .join(" · ");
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
