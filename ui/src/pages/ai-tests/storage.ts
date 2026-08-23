import type { Project } from "../../api";
import type { AiTestScenario } from "./model";
import { seedScenarios } from "./scenarios.ts";

export const AI_TEST_STORAGE_KEY = "juno.ai-test-suite.v6";
const REVIEW_SUITE_KEY = "juno.ai-test-suite.v5";
const PERCENTAGE_SUITE_DRAFT_KEY = "juno.ai-test-suite.v4";
const HUMAN_SUITE_DRAFT_KEY = "juno.ai-test-suite.v3";
const REPRESENTATION_SUITE_KEY = "juno.ai-test-suite.v2";
const LEGACY_STORAGE_KEY = "juno.ai-test-suite.v1";
const SELECTED_IMPORT_KEY = "juno.ai-test-suite.selected-import.v1";

/** One browser-owned suite shared by the AI Tests page and Command Tester imports. */
export function restoreAiTestSuite(project: Project): AiTestScenario[] {
  try {
    const parsed = JSON.parse(localStorage.getItem(AI_TEST_STORAGE_KEY) ?? "null") as unknown;
    if (Array.isArray(parsed) && parsed.length > 0
      && parsed.every((item) => item && typeof item === "object")) {
      const current = parsed.map(normalizeBenchmark);
      const seeded = new Map(seedScenarios(project).map((scenario) => [scenario.id, scenario]));
      const refreshed = current.map((scenario) => {
        const replacement = seeded.get(scenario.id);
        // Source-owned cases are versioned code, not browser preferences. Refresh an untouched
        // seed when its oracle changes; a human edit or approval has a real timestamp and remains
        // the user's working revision instead of being overwritten here.
        return replacement && scenario.benchmark.materialized_at === "seed"
          && !scenario.benchmark.approved_at
          && replacement.benchmark.revision >= scenario.benchmark.revision
          ? replacement : scenario;
      });
      // A source rewrite may add new built-ins as well as revise existing ones. Insert those
      // before browser-authored cases so upgrading an older complete suite gains the new cases
      // without moving or discarding personal work.
      const present = new Set(refreshed.map((scenario) => scenario.id));
      const additions = [...seeded.values()].filter((scenario) => !present.has(scenario.id));
      const firstCustom = refreshed.findIndex((scenario) => scenario.custom === true);
      return firstCustom < 0 ? [...refreshed, ...additions]
        : [...refreshed.slice(0, firstCustom), ...additions, ...refreshed.slice(firstCustom)];
    }
    const reviewSuite = JSON.parse(localStorage.getItem(REVIEW_SUITE_KEY) ?? "null") as unknown;
    if (Array.isArray(reviewSuite) && reviewSuite.length > 0
      && reviewSuite.every((item) => item && typeof item === "object")) {
      return reviewSuite.map(normalizeBenchmark);
    }
    // Earlier drafts used implementation language, overly rigid oracles, or made people choose
    // percentages. Replace their built-ins while retaining scenarios authored or imported by the
    // user. The latest prior key comes first because it contains the fullest custom-test history.
    const previous = JSON.parse(localStorage.getItem(PERCENTAGE_SUITE_DRAFT_KEY)
      ?? localStorage.getItem(HUMAN_SUITE_DRAFT_KEY)
      ?? localStorage.getItem(REPRESENTATION_SUITE_KEY)
      ?? localStorage.getItem(LEGACY_STORAGE_KEY) ?? "null") as unknown;
    const custom = Array.isArray(previous)
      ? (previous as AiTestScenario[]).filter((scenario) => scenario?.custom === true)
        .map(normalizeBenchmark) : [];
    return [...seedScenarios(project), ...custom];
  } catch {
    // A corrupt local review file should not take the Configurator down.
  }
  return seedScenarios(project);
}

function normalizeBenchmark(value: unknown): AiTestScenario {
  const legacy = value as AiTestScenario & { verdict?: string };
  const existing = legacy.benchmark;
  const humanApproved = existing?.status === "saved" && existing.approved_by === "human"
    && Boolean(existing.approved_at) && Boolean(existing.approved_run_at);
  // Older clients marked generated/seeded cases saved before anyone ran or approved them. Those
  // copies return to local draft state and cannot be uploaded by this client.
  const status = humanApproved ? "saved" : "draft";
  const revision = Number.isInteger(existing?.revision) && existing.revision > 0
    ? existing.revision : 1;
  const { verdict: _verdict, ...scenario } = legacy;
  return {
    ...scenario,
    benchmark: {
      status,
      revision,
      expected_result: existing?.expected_result?.trim() || legacy.why || "Expected behavior",
      setup_mode: existing?.setup_mode === "auditor" || existing?.setup_mode === "manual"
        ? existing.setup_mode : legacy.setup?.length ? "manual" : "auditor",
      ...(existing?.materialized_at ? { materialized_at: existing.materialized_at } : {}),
      ...(humanApproved && existing?.saved_at ? { saved_at: existing.saved_at } : {}),
      ...(humanApproved ? {
        approved_by: "human" as const,
        approved_at: existing?.approved_at,
        approved_run_at: existing?.approved_run_at,
      } : {}),
    },
  };
}

/** Merge repository-imported ground truth into the browser's working set.
 *
 * Core retains every accepted revision, while this editor intentionally shows one working copy
 * per stable case id. The newest shared revision wins over a saved browser copy (including the
 * same revision, so reviewed Git content is authoritative), but an unsaved local draft is never
 * discarded. Cases authored on another machine are appended in stable id order.
 */
export function mergeSharedAiTestSuite(
  current: AiTestScenario[], shared: unknown[],
): AiTestScenario[] {
  const latest = new Map<string, AiTestScenario>();
  for (const value of shared) {
    if (!value || typeof value !== "object") continue;
    const scenario = normalizeBenchmark(value);
    if (!scenario.id || !scenario.title || !scenario.room || !scenario.why
      || !Array.isArray(scenario.prompts) || scenario.prompts.length < 1
      || !Array.isArray(scenario.setup) || !Array.isArray(scenario.expected)
      || scenario.expected.length < 1 || scenario.benchmark.status !== "saved") continue;
    const previous = latest.get(scenario.id);
    if (!previous || scenario.benchmark.revision > previous.benchmark.revision) {
      latest.set(scenario.id, scenario);
    }
  }

  const seen = new Set<string>();
  const merged = current.map((scenario) => {
    seen.add(scenario.id);
    const sharedScenario = latest.get(scenario.id);
    if (!sharedScenario || scenario.benchmark.status === "draft"
      || scenario.benchmark.revision > sharedScenario.benchmark.revision) return scenario;
    return sharedScenario;
  });
  const additions = [...latest.values()]
    .filter((scenario) => !seen.has(scenario.id))
    .sort((left, right) => left.id.localeCompare(right.id, undefined, { numeric: true }));
  return [...merged, ...additions];
}

export function saveAiTestSuite(scenarios: AiTestScenario[]) {
  localStorage.setItem(AI_TEST_STORAGE_KEY, JSON.stringify(scenarios));
}

/** Append an imported conversation atomically and mark it as the next scenario to open. */
export function appendAiTestScenario(project: Project, scenario: AiTestScenario) {
  const scenarios = [...restoreAiTestSuite(project), scenario];
  saveAiTestSuite(scenarios);
  localStorage.setItem(SELECTED_IMPORT_KEY, scenario.id);
}

export function consumeImportedSelection(fallback: string): string {
  try {
    const selected = localStorage.getItem(SELECTED_IMPORT_KEY) || fallback;
    localStorage.removeItem(SELECTED_IMPORT_KEY);
    return selected;
  } catch {
    return fallback;
  }
}
