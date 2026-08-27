import type { AiTurn } from "../../api/types.ts";

export function routeLabel(route: AiTurn["route"]) {
  if (route === "nlp") return "Deterministic NLP";
  if (route === "nlp_repaired") return "NLP + verified repair";
  if (route === "small") return "Small model";
  if (route === "large") return "Whole-house model";
  if (route === "small_deferred") return "Small model deferred";
  return route ? route.replaceAll("_", " ") : "Model";
}

export function routeStages(turn: AiTurn) {
  if (turn.route === "nlp") return ["Deterministic parser"];
  const stages = ["Deterministic parser"];
  const smallRan = turn.route === "small" || turn.route === "small_deferred"
    || (turn.timing?.small ?? 0) > 0;
  if (smallRan) stages.push("Small model");
  if (turn.route === "large") stages.push("Whole-house model");
  if (!smallRan && turn.route !== "large") stages.push(routeLabel(turn.route));
  return stages;
}

export function timingParts(turn: AiTurn) {
  const values: { label: string; value: string }[] = [{ label: "Total", value: duration(turn.seconds) }];
  const timing = turn.timing;
  if (!timing) return values;
  if (typeof timing.parse === "number") values.push({ label: "Parse", value: duration(timing.parse, 3) });
  if (typeof timing.small === "number" && timing.small > 0) values.push({ label: "Small", value: duration(timing.small) });
  if (typeof timing.large === "number" && timing.large > 0) values.push({ label: "Whole house", value: duration(timing.large) });
  if (typeof timing.rounds === "number") values.push({ label: "Model rounds", value: String(timing.rounds) });
  return values;
}

export function duration(value: number | undefined, decimals = 2) {
  return typeof value === "number" && Number.isFinite(value) ? `${value.toFixed(decimals)}s` : "—";
}
