import { useCallback, useEffect, useMemo, useState } from "react";
import {
  Bot, Braces, CheckCircle2, CircleX, Clock3, GitBranch, MessagesSquare,
  RefreshCw, UserRound, Wrench,
} from "lucide-react";
import { api, type AiConversation, type AiConversationTurn, type AiToolCall } from "../../api";

/** Cross-client assistant transcripts with their observable execution trace.
 *
 * Core owns this history, including the routing and timing receipt written by the AI service.
 * The page polls because conversation writes are operational metadata rather than house events:
 * a voice question that only reads state should still appear here without manufacturing a state
 * change merely to wake the configurator.
 */
export function ConversationViewer() {
  const [conversations, setConversations] = useState<AiConversation[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [surface, setSurface] = useState("all");
  const [query, setQuery] = useState("");
  const [busy, setBusy] = useState(true);
  const [error, setError] = useState("");

  const refresh = useCallback(async (quiet = false) => {
    if (!quiet) setBusy(true);
    try {
      const answer = await api.conversations();
      if (answer.error) throw new Error(answer.error);
      setConversations(answer.conversations ?? []);
      setError("");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      if (!quiet) setBusy(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => void refresh(true), 5_000);
    return () => window.clearInterval(timer);
  }, [refresh]);

  const surfaces = useMemo(() => [...new Set(conversations.flatMap((conversation) =>
    conversation.turns.map((turn) => conversationSurface(turn, conversation.id))))].sort(),
  [conversations]);

  const visible = useMemo(() => {
    const wanted = query.trim().toLocaleLowerCase();
    return conversations.filter((conversation) => {
      const surfaceMatches = surface === "all" || conversation.turns.some((turn) =>
        conversationSurface(turn, conversation.id) === surface);
      return surfaceMatches && (!wanted || searchableConversation(conversation).includes(wanted));
    });
  }, [conversations, query, surface]);

  const selected = visible.find((conversation) => conversation.id === selectedId) ?? visible[0];

  return <div className="conversation-viewer">
    <div className="logs-controls conversation-controls">
      <select aria-label="Filter conversations by client" value={surface}
              onChange={(event) => setSurface(event.target.value)}>
        <option value="all">Every client</option>
        {surfaces.map((value) => <option key={value} value={value}>{surfaceLabel(value)}</option>)}
      </select>
      <input aria-label="Filter conversations" placeholder="Find a turn, reply, or tool call"
             value={query} onChange={(event) => setQuery(event.target.value)} />
      <button className="conversation-refresh" disabled={busy} onClick={() => void refresh()}>
        <RefreshCw size={12} className={busy ? "spin-icon" : ""} /> Refresh
      </button>
    </div>

    {error && <p className="conversation-view-error"><CircleX size={14} />{error}</p>}
    {!error && !busy && conversations.length === 0
      && <div className="conversation-view-empty">
        <MessagesSquare size={24} />
        <b>No retained conversations yet</b>
        <span>Turns from Voice, Web UI, Expo Go, and the Configurator will appear here.</span>
      </div>}
    {!error && conversations.length > 0 && visible.length === 0
      && <p className="empty conversation-view-no-match">No conversations match these filters.</p>}

    {!error && visible.length > 0 && <div className="conversation-browser">
      <aside className="conversation-index" aria-label="Conversations">
        <div className="conversation-index-count">
          {visible.length} conversation{visible.length === 1 ? "" : "s"}
        </div>
        {visible.map((conversation) => {
          const clients = [...new Set(conversation.turns.map((turn) =>
            surfaceLabel(conversationSurface(turn, conversation.id))))];
          const total = conversationTotal(conversation);
          return <button key={conversation.id}
            className={selected?.id === conversation.id ? "on" : ""}
            onClick={() => setSelectedId(conversation.id)}>
            <span className="conversation-index-title">
              <b>{clients.join(" · ") || "Unknown client"}</b>
              <code>{shortId(conversation.id)}</code>
            </span>
            <span className="conversation-index-preview">
              {conversation.turns.at(-1)?.said || "Empty conversation"}
            </span>
            <span className="conversation-index-meta">
              {conversation.turns.length} turn{conversation.turns.length === 1 ? "" : "s"}
              <i>·</i>{when(conversation.updated_at)}
              {total !== null && <><i>·</i><Clock3 size={10} />{duration(total)}</>}
            </span>
          </button>;
        })}
      </aside>
      {selected && <ConversationDetail conversation={selected} />}
    </div>}
  </div>;
}

function ConversationDetail({ conversation }: { conversation: AiConversation }) {
  const total = conversationTotal(conversation);
  const tools = conversation.turns.reduce((count, turn) => count + (turn.tool_calls?.length ?? 0), 0);
  return <section className="conversation-detail" aria-label={`Conversation ${conversation.id}`}>
    <header className="conversation-detail-head">
      <div>
        <span className="conversation-detail-kicker"><MessagesSquare size={13} />Conversation</span>
        <h2>{shortId(conversation.id)}</h2>
        <code title={conversation.id}>{conversation.id}</code>
      </div>
      <div className="conversation-detail-totals">
        <span><small>Turns</small><b>{conversation.turns.length}</b></span>
        <span><small>Tool calls</small><b>{tools}</b></span>
        <span><small>Total time</small><b>{total === null ? "Not recorded" : duration(total)}</b></span>
      </div>
    </header>
    <p className="conversation-trace-note">
      Observable routing and execution only. Tool calls occur inside the NLP or model stage, so
      their durations are part of the end-to-end total rather than additional time.
    </p>
    <div className="conversation-turn-list">
      {conversation.turns.map((turn, index) => <TurnTrace key={`${turn.at}-${index}`}
        turn={turn} index={index} conversationId={conversation.id} />)}
    </div>
  </section>;
}

function TurnTrace({ turn, index, conversationId }: {
  turn: AiConversationTurn;
  index: number;
  conversationId: string;
}) {
  const calls = turn.tool_calls ?? [];
  const stages = processingStages(turn);
  const client = surfaceLabel(conversationSurface(turn, conversationId));
  return <article className="conversation-trace-turn">
    <header className="conversation-turn-head">
      <span className="conversation-turn-number">{index + 1}</span>
      <div>
        <b>Turn {index + 1}</b>
        <span>{client}{turn.room ? ` · ${turn.room}` : ""}{turn.person ? ` · ${turn.person}` : ""}
          {turn.tier ? ` · ${turn.tier} tier` : ""} · {when(turn.at)}</span>
      </div>
      <span className="conversation-route"><GitBranch size={11} />{routeLabel(turn.route)}
        {(turn.timing?.rounds ?? 0) > 0
          ? ` · ${turn.timing?.rounds} round${turn.timing?.rounds === 1 ? "" : "s"}` : ""}</span>
      <strong><Clock3 size={12} />{duration(turn.seconds)}</strong>
    </header>

    <div className="conversation-exchange">
      <div><UserRound size={15} /><span><small>User</small><p>{turn.said}</p></span></div>
      <div><Bot size={15} /><span><small>Juno</small><p>{turn.reply || "No spoken response."}</p></span></div>
    </div>

    {stages.length > 0 ? <div className="conversation-processing" aria-label="Processing steps">
      {stages.map((stage, stageIndex) => <div className={`conversation-stage ${stage.kind}`}
          key={`${stage.label}-${stageIndex}`}>
        <span>{stageIndex + 1}</span>
        <div><small>{stage.kind === "nlp" ? "NLP" : stage.kind === "review" ? "Review" : "AI"}</small>
          <b>{stage.label}</b></div>
        <strong>{duration(stage.seconds)}</strong>
      </div>)}
    </div> : <p className="conversation-timing-missing">
      Processing timings were not retained for this older turn.
    </p>}

    {(turn.escalated || turn.escalation_reason) && <p className="conversation-escalation">
      <GitBranch size={13} /><span><b>Escalated</b>{turn.escalation_reason || "The lower tier deferred."}</span>
    </p>}

    {turn.completion_review && <p className={`conversation-verification ${
      turn.completion_review.complete === true ? "passed" :
      turn.completion_review.complete === false ? "failed" : "unchecked"
    }`}>
      {turn.completion_review.complete === true
        ? <CheckCircle2 size={13} /> : <CircleX size={13} />}
      <span><b>{turn.completion_review.complete === true ? "Verified" :
        turn.completion_review.complete === false ? "Verification gap" : "Verification unavailable"}</b>
        {turn.completion_review.complete === false
          ? turn.completion_review.missing || turn.completion_review.reason
          : turn.completion_review.reason}</span>
    </p>}

    <div className="conversation-tool-section">
      <div className="conversation-tool-heading">
        <Wrench size={13} /><b>Core tool calls</b><span>{calls.length}</span>
      </div>
      {calls.length === 0
        ? <p className="conversation-no-tools">No Core tools were called during this turn.</p>
        : calls.map((call, callIndex) => <ToolCall call={call} index={callIndex}
            key={`${call.name}-${callIndex}`} />)}
    </div>
  </article>;
}

function ToolCall({ call, index }: { call: AiToolCall; index: number }) {
  const failed = Boolean(call.result?.error);
  const read = call.result?.reading === true;
  return <details className={`conversation-tool-call${failed ? " failed" : ""}`}>
    <summary>
      <span><i>{index + 1}</i><code>{call.name}</code>{call.internal && <em>Internal</em>}</span>
      <span className={failed ? "failed" : "ok"}>
        {failed ? <CircleX size={12} /> : <CheckCircle2 size={12} />}
        {failed ? "Failed" : read ? "Read" : "Executed"}
      </span>
      <strong><Clock3 size={11} />{duration(call.seconds)}</strong>
    </summary>
    <div className="conversation-tool-body">
      <div><span><Braces size={11} />Arguments</span><pre>{prettyJson(call.arguments)}</pre></div>
      <div><span><Braces size={11} />Core result</span><pre>{prettyJson(call.result)}</pre></div>
    </div>
  </details>;
}

type Stage = { label: string; kind: "nlp" | "ai" | "review"; seconds?: number };

/** Stages are selected from what actually ran, not from a fixed idealized pipeline. */
export function processingStages(turn: AiConversationTurn): Stage[] {
  const timing = turn.timing;
  if (!timing) {
    return turn.route && typeof turn.seconds === "number"
      ? [{ label: routeLabel(turn.route), kind: turn.route === "nlp" ? "nlp" : "ai", seconds: turn.seconds }]
      : [];
  }
  const stages: Stage[] = [];
  const routedThroughParser = ["nlp", "nlp_repaired", "small", "small_deferred", "large", "learned"]
    .includes(turn.route ?? "");
  if ((timing.parse ?? 0) > 0 || routedThroughParser) {
    stages.push({ label: "Deterministic parser", kind: "nlp", seconds: timing.parse });
  }
  if ((timing.small ?? 0) > 0 || turn.route === "small" || turn.route === "small_deferred") {
    stages.push({ label: "Small model", kind: "ai", seconds: timing.small });
  }
  if ((timing.large ?? 0) > 0 || turn.route === "large") {
    stages.push({ label: "Whole-house model", kind: "ai", seconds: timing.large });
  }
  if ((timing.review ?? 0) > 0) {
    stages.push({ label: "Completion review", kind: "review", seconds: timing.review });
  }
  if (stages.length === 0 && turn.route) {
    stages.push({ label: routeLabel(turn.route), kind: turn.route === "nlp" ? "nlp" : "ai", seconds: turn.seconds });
  }
  return stages;
}

export function duration(seconds: number | undefined | null) {
  if (typeof seconds !== "number" || !Number.isFinite(seconds)) return "Not recorded";
  if (seconds < 1) return `${Math.round(seconds * 1_000)} ms`;
  return `${seconds.toFixed(seconds < 10 ? 2 : 1)} s`;
}

function conversationTotal(conversation: AiConversation) {
  const known = conversation.turns.map((turn) => turn.seconds)
    .filter((seconds): seconds is number => typeof seconds === "number" && Number.isFinite(seconds));
  // A partial sum looks like a real total. Older turns remain readable, but the aggregate stays
  // explicitly unavailable until every turn in that conversation carries a measurement.
  return known.length === 0 || known.length !== conversation.turns.length
    ? null
    : known.reduce((sum, seconds) => sum + seconds, 0);
}

function routeLabel(route?: string) {
  const labels: Record<string, string> = {
    nlp: "Deterministic NLP",
    nlp_repaired: "NLP + verified repair",
    small: "Small model",
    large: "Whole-house model",
    small_deferred: "Small model deferred",
    learned: "Learned intent",
    prepared: "Prepared follow-up",
    offer: "Offer response",
  };
  return route ? labels[route] ?? route.replaceAll("_", " ") : "Route not recorded";
}

function conversationSurface(turn: AiConversationTurn, conversationId: string) {
  if (turn.surface) return turn.surface;
  const id = conversationId.toLocaleLowerCase();
  if (id.startsWith("expo-")) return "expo";
  if (id.startsWith("respeaker:") || id.includes("voice")) return "voice";
  if (id.startsWith("ai-suite-") || id.startsWith("eval-")) return "ai_tests";
  return "unknown";
}

function surfaceLabel(surface: string) {
  const labels: Record<string, string> = {
    expo: "Expo Go", webui: "Web UI", command_tester: "Command Tester",
    configurator: "Configurator", ai_tests: "AI Tests", voice: "Voice", ui: "UI",
    unknown: "Unknown client",
  };
  return labels[surface] ?? surface.replaceAll("_", " ");
}

function searchableConversation(conversation: AiConversation) {
  return [conversation.id, ...conversation.turns.flatMap((turn) => [
    turn.said, turn.reply, turn.room, turn.person, turn.surface, turn.route, turn.tier,
    ...(turn.tool_calls ?? []).flatMap((call) => [
      call.name, prettyJson(call.arguments), prettyJson(call.result),
    ]),
  ])].filter(Boolean).join(" ").toLocaleLowerCase();
}

function shortId(id: string) {
  return id.length > 28 ? `${id.slice(0, 13)}…${id.slice(-9)}` : id;
}

function when(seconds: number) {
  if (!Number.isFinite(seconds) || seconds <= 0) return "time unknown";
  return new Date(seconds * 1_000).toLocaleString([], {
    month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", second: "2-digit",
  });
}

function prettyJson(value: unknown) {
  try {
    return JSON.stringify(value ?? {}, null, 2);
  } catch {
    return String(value);
  }
}
