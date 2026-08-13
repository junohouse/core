import type { AiTurn, HouseSnapshot } from "../../api";

export type TestVerdict = "pending" | "approved" | "denied";

export type TestSetup = {
  id: string;
  room: string;
  state: "on" | "off";
  level?: number;
};

export type TestExpectation =
  | { id: string; type: "room_lights"; room: string; state: "on" | "off"; level?: number; tolerance?: number }
  | { id: string; type: "scheduled_room_lights"; room: string; state: "on" | "off"; min_seconds?: number; max_seconds?: number }
  | { id: string; type: "room_unchanged"; room: string }
  | { id: string; type: "no_changes" }
  | { id: string; type: "asks" }
  | { id: string; type: "reply_contains"; text: string }
  | { id: string; type: "reply_excludes"; text: string }
  | { id: string; type: "room_context"; room: string };

export type TestCheck = { passed: boolean; label: string; detail: string };

/** The snapshot after this turn makes a multi-turn run a real timeline instead of collapsing
 * several actions into one final before/after jump. Optional only for browser-saved v1 runs. */
export type TestExchange = { prompt: string; turn: AiTurn; after?: HouseSnapshot };

export type TestRun = {
  ranAt: string;
  before: HouseSnapshot;
  after: HouseSnapshot;
  exchanges: TestExchange[];
  checks: TestCheck[];
  error?: string;
};

export type AiTestScenario = {
  id: string;
  title: string;
  complexity: 1 | 2 | 3 | 4 | 5;
  room: string;
  prompts: string[];
  why: string;
  setup: TestSetup[];
  expected: TestExpectation[];
  verdict: TestVerdict;
  result?: TestRun;
  custom?: boolean;
};

export const uid = (prefix: string) => `${prefix}-${crypto.randomUUID()}`;
