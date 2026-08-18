import { BrainCircuit, History, PlusCircle, RefreshCcw, Trash2 } from "lucide-react";
import type { Project, WorkingMemory } from "../../api";
import type { TestExchange } from "./model";
import {
  memoryApplicabilityLabel,
  memorySourceLabel,
  memorySubjectLabel,
  readableMemoryValue,
} from "./memory-view";

type MemoryStatus = "added" | "updated" | "unchanged" | "removed";

const meaningfulMemory = (memory: WorkingMemory) => JSON.stringify({
  scope: memory.scope,
  person: memory.person,
  subject: memory.subject,
  kind: memory.kind,
  key: memory.key,
  value: memory.value,
  summary: memory.summary,
  applies_to: memory.applies_to,
  source: memory.source,
});

function MemoryCard({ project, memory, status }: {
  project: Project;
  memory: WorkingMemory;
  status: MemoryStatus;
}) {
  const evidence = memory.evidence ?? [];
  return <article className={`ai-test-memory-card ${status}`}>
    <div className="ai-test-memory-tags">
      <span className={`ai-test-memory-status ${status}`}>{status}</span>
      <span>{memory.scope === "person" ? `Personal · ${memory.person || "Unknown person"}` : "Household"}</span>
      <span>{memory.kind === "preference" ? "Preference" : "Fact"}</span>
    </div>
    <strong>{memory.summary || "Untitled memory"}</strong>
    <p className="ai-test-memory-value"><small>Remembered value</small>{readableMemoryValue(memory.value)}</p>
    <dl className="ai-test-memory-facts">
      <div><dt>About</dt><dd>{memorySubjectLabel(project, memory.subject)}</dd></div>
      <div><dt>Source</dt><dd>{memorySourceLabel(memory.source)}</dd></div>
      <div><dt>Key</dt><dd><code>{memory.key}</code></dd></div>
    </dl>
    {!!memory.applies_to?.length && <div className="ai-test-memory-applies">
      <small>Used when</small>
      {memory.applies_to.map((item, index) => <span key={index}>{memoryApplicabilityLabel(item)}</span>)}
    </div>}
    {!!evidence.length && <details className="ai-test-memory-evidence">
      <summary>Why Juno remembers this · {evidence.length} audit revision{evidence.length === 1 ? "" : "s"}</summary>
      {evidence.slice().reverse().map((item, index) => <div key={`${item.at}-${index}`}>
        <small>{new Date(item.at * 1_000).toLocaleString()} · {item.surface}{item.person ? ` · ${item.person}` : ""}{item.room ? ` · ${item.room}` : ""}</small>
        {item.messages.map((message, messageIndex) => <p key={messageIndex}><b>{message.role === "user" ? "User" : "Juno"}</b>{message.content}</p>)}
      </div>)}
    </details>}
  </article>;
}

function MemoryActivity({ exchanges }: { exchanges: TestExchange[] }) {
  const calls = exchanges.flatMap((exchange, turn) => exchange.turn.tool_calls
    .filter((call) => call.name === "upsert_memory" || call.name === "forget_memory")
    .map((call) => ({ call, turn })));
  if (!calls.length) return null;
  return <div className="ai-test-memory-activity">
    <b><History size={14} /> Memory activity</b>
    {calls.map(({ call, turn }, index) => {
      const result = call.result ?? {};
      const failed = Boolean(result.error);
      const memoryId = result.memory ?? call.arguments.memory;
      const upsert = call.name === "upsert_memory";
      const summary = upsert
        ? String(call.arguments.summary || "Created or updated a structured memory")
        : `Forgot memory${memoryId == null ? "" : ` #${String(memoryId)}`}`;
      const detail = failed
        ? String(result.error)
        : upsert
          ? `Value: ${readableMemoryValue(call.arguments.value)}${memoryId == null ? "" : ` · Memory #${String(memoryId)}`}`
          : "Removed before the test snapshot was restored.";
      const Icon = failed ? RefreshCcw : upsert ? PlusCircle : Trash2;
      return <div className={failed ? "failed" : ""} key={`${turn}-${index}`}>
        <Icon size={15} />
        <span><strong>{summary}</strong><small>Turn {turn + 1} · {detail}</small></span>
      </div>;
    })}
  </div>;
}

export function TestMemoryViewer({ project, before, after, exchanges }: {
  project: Project;
  before: WorkingMemory[];
  after: WorkingMemory[];
  exchanges: TestExchange[];
}) {
  const beforeById = new Map(before.map((memory) => [memory.id, memory]));
  const afterIds = new Set(after.map((memory) => memory.id));
  const shown = [
    ...after.map((memory) => {
      const previous = beforeById.get(memory.id);
      const status: MemoryStatus = !previous ? "added"
        : meaningfulMemory(previous) === meaningfulMemory(memory) ? "unchanged" : "updated";
      return { memory, status };
    }),
    ...before.filter((memory) => !afterIds.has(memory.id)).map((memory) => ({ memory, status: "removed" as const })),
  ];
  const memoryCalls = exchanges.some((exchange) => exchange.turn.tool_calls
    .some((call) => call.name === "upsert_memory" || call.name === "forget_memory"));

  return <section className="ai-test-memory-viewer card">
    <div className="ai-test-section-head">
      <b><BrainCircuit size={16} /> Memory during this test</b>
      <span>{before.length} before → {after.length} at end</span>
    </div>
    <p className="ai-test-memory-note">This is the isolated memory state Core exposed to the scenario. Core restored the real project afterward, so these test changes do not carry into the next test.</p>
    <MemoryActivity exchanges={exchanges} />
    {!shown.length && <p className="ai-test-memory-empty">{memoryCalls
      ? "No active memories remained at the end of this test. See the activity above for temporary changes."
      : "No memories existed or were created during this test."}</p>}
    {!!shown.length && <div className="ai-test-memory-grid">
      {shown.map(({ memory, status }) => <MemoryCard project={project} memory={memory} status={status} key={`${status}-${memory.id}`} />)}
    </div>}
  </section>;
}
