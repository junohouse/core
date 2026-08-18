import { ArrowRight, Bot, Braces, CheckCircle2, CircleX, GitBranch, Wrench } from "lucide-react";
import type { AiToolCall } from "../../api";
import type { TestExchange } from "./model";
import { duration, routeLabel, routeStages, timingParts } from "./trace";

export function AiTraceViewer({ exchanges, microphoneRoom, person }: {
  exchanges: TestExchange[];
  microphoneRoom: string;
  person?: string;
}) {
  if (!exchanges.length) return null;
  return <section className="ai-test-traces card">
    <div className="ai-test-section-head">
      <b><GitBranch size={15} /> AI traces</b>
      <span>Observable routing and execution · not private chain-of-thought</span>
    </div>
    <div className="ai-test-trace-list">
      {exchanges.map((exchange, index) => <details open className="ai-test-trace" key={`${index}-${exchange.prompt}`}>
        <summary>
          <span><i>{index + 1}</i><b>{exchange.prompt}</b></span>
          <small>{routeLabel(exchange.turn.route)} · {duration(exchange.turn.seconds)}</small>
        </summary>
        <div className="ai-test-trace-body">
          <div className="ai-test-trace-context">
            <span><small>Microphone</small><b>{microphoneRoom}</b></span>
            <span><small>Speaker</small><b>{person || "Unrecognised"}</b></span>
            <span><small>Conversation room after turn</small><b>{exchange.turn.room || microphoneRoom}</b></span>
          </div>

          <div className="ai-test-route-trace" aria-label={`Execution route: ${routeStages(exchange.turn).join(" then ")}`}>
            {routeStages(exchange.turn).map((stage, stageIndex) => <span key={`${stage}-${stageIndex}`}>
              {stageIndex > 0 && <ArrowRight size={12} />}
              <i>{stage}</i>
            </span>)}
          </div>

          <div className="ai-test-trace-metrics">
            {timingParts(exchange.turn).map(({ label, value }) => <span key={label}><small>{label}</small><b>{value}</b></span>)}
          </div>

          {(exchange.turn.escalated || exchange.turn.escalation_reason) && <p className="ai-test-escalation">
            <GitBranch size={14} />
            <span><b>Escalated</b>{exchange.turn.escalation_reason || "The lower tier deferred to whole-house reasoning."}</span>
          </p>}

          <div className="ai-test-tool-trace">
            <div className="ai-test-trace-label"><Wrench size={14} /><b>Core tool calls</b><span>{exchange.turn.tool_calls.length}</span></div>
            {exchange.turn.tool_calls.length === 0
              ? <p className="ai-test-no-tool-calls">No Core tools were called during this turn.</p>
              : exchange.turn.tool_calls.map((call, callIndex) =>
                <ToolTrace call={call} index={callIndex} key={`${call.name}-${callIndex}`} />)}
          </div>

          <div className="ai-test-final-trace">
            <Bot size={15} />
            <span><small>Final response</small><p>{exchange.turn.reply || "No spoken response."}</p></span>
          </div>
        </div>
      </details>)}
    </div>
  </section>;
}

function ToolTrace({ call, index }: { call: AiToolCall; index: number }) {
  const failed = Boolean(call.result?.error);
  const read = call.result?.reading === true;
  return <article className={`ai-test-tool-call${failed ? " failed" : ""}`}>
    <header>
      <span><i>{index + 1}</i><code>{call.name}</code></span>
      <b>{failed ? <CircleX size={13} /> : <CheckCircle2 size={13} />}{failed ? "Failed" : read ? "Read" : "Executed"}</b>
    </header>
    <div><span><Braces size={12} /> Arguments</span><pre>{prettyJson(call.arguments)}</pre></div>
    <div><span><Braces size={12} /> Core result</span><pre>{prettyJson(call.result)}</pre></div>
  </article>;
}

function prettyJson(value: unknown) {
  try {
    return JSON.stringify(value ?? {}, null, 2);
  } catch {
    return String(value);
  }
}
