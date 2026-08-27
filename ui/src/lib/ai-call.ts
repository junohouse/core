import type { AiToolCall } from "../api/types";

export type AiCallOutcome = {
  kind: "failed" | "read" | "executed" | "unknown";
  label: "Failed" | "Read" | "Executed" | "No result";
  detail: string;
};

/** A compact trace must say whether a tool merely appeared or actually ran. */
export function aiCallOutcome(call: Pick<AiToolCall, "result">): AiCallOutcome {
  const result = call.result ?? {};
  const error = result.error;
  if (typeof error === "string" && error.trim()) {
    return { kind: "failed", label: "Failed", detail: error.trim() };
  }
  if (result.reading === true) {
    return { kind: "read", label: "Read", detail: "Read-only call completed" };
  }
  if (result.ok === true) {
    return { kind: "executed", label: "Executed", detail: "Action completed" };
  }
  return {
    kind: "unknown",
    label: "No result",
    detail: "No retained result confirms that this call executed",
  };
}

export function aiCallSummary(call: Pick<AiToolCall, "name" | "arguments">) {
  const target = [call.arguments.device, call.arguments.room, call.arguments.automation]
    .find((value) => typeof value === "string" || typeof value === "number");
  const command = call.arguments.command;
  return [call.name, target, command]
    .filter((value) => typeof value === "string" || typeof value === "number")
    .join(" · ");
}
