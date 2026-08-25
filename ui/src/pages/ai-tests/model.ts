import type { AiTurn, ContextGraph, HouseSnapshot, WorkingMemory } from "../../api";
import { browserUuid } from "../../lib/uuid";

export type BenchmarkDefinition = {
  status: "draft" | "saved";
  revision: number;
  /** Human-authored ground truth. The reference agent materializes this into `expected`. */
  expected_result: string;
  setup_mode: "auditor" | "manual";
  materialized_at?: string;
  saved_at?: string;
  /** Durable benchmark storage is reserved for an explicit human approval of a completed run. */
  approved_by?: "human";
  approved_at?: string;
  approved_run_at?: string;
};

export type TestSetup = {
  id: string;
  room: string;
  state: "on" | "off";
  level?: number;
};

export type TestExpectation =
  | { id: string; type: "room_lights"; room: string; state: "on" | "off"; level?: number; tolerance?: number }
  | { id: string; type: "room_has_light_on"; room: string; level?: number; tolerance?: number }
  | { id: string; type: "room_lights_dimmer"; room: string }
  | { id: string; type: "scheduled_room_lights"; room: string; state: "on" | "off"; min_seconds?: number; max_seconds?: number }
  | { id: string; type: "room_unchanged"; room: string }
  | { id: string; type: "no_changes" }
  | { id: string; type: "asks" }
  | { id: string; type: "reply_contains"; text: string }
  | { id: string; type: "reply_excludes"; text: string }
  | { id: string; type: "room_context"; room: string }
  | { id: string; type: "tool_called"; tool: string; min_calls?: number; arguments_contain?: string }
  | { id: string; type: "tool_not_called"; tool: string; arguments_contain?: string }
  | { id: string; type: "memory_count"; delta: number }
  | { id: string; type: "memory_absent"; contains: string }
  | { id: string; type: "memory"; scope: "household" | "person";
      subject_kind: "house" | "room" | "device" | "scene" | "person"; subject: string;
      contains: string[]; excludes?: string[]; person?: string; projected?: boolean }
  | { id: string; type: "graph_schema" }
  | { id: string; type: "graph_relations" }
  | { id: string; type: "graph_node"; kind: string; subject: string;
      field: string; contains: string }
  | { id: string; type: "automation"; name_contains?: string;
      trigger_device?: string; trigger_time?: string; trigger_key?: string;
      trigger_becomes?: unknown; trigger_for_seconds?: number;
      condition_time_range?: [string, string]; action_target: string | string[];
      action_command: string | string[]; action_args_contains?: string;
      action_level_min?: number; action_level_max?: number };

export type TestCheck = { passed: boolean; label: string; detail: string };

/** The snapshot after this turn makes a multi-turn run a real timeline instead of collapsing
 * several actions into one final before/after jump. Optional only for browser-saved v1 runs. */
export type TestExchange = { prompt: string; turn: AiTurn; after?: HouseSnapshot };

export type TestRun = {
  ranAt: string;
  before: HouseSnapshot;
  after: HouseSnapshot;
  exchanges: TestExchange[];
  beforeMemories?: WorkingMemory[];
  afterMemories?: WorkingMemory[];
  beforeGraph?: ContextGraph;
  afterGraph?: ContextGraph;
  checks: TestCheck[];
  error?: string;
};

export type AiTestScenario = {
  id: string;
  title: string;
  complexity: 1 | 2 | 3 | 4 | 5;
  room: string;
  prompts: string[];
  /** Zero-based turns that begin a fresh conversation, proving knowledge came from Core rather
   * than the immediately preceding chat transcript. */
  freshSessionTurns?: number[];
  why: string;
  setup: TestSetup[];
  expected: TestExpectation[];
  benchmark: BenchmarkDefinition;
  result?: TestRun;
  custom?: boolean;
  person?: string;
};

export const uid = (prefix: string) => `${prefix}-${browserUuid()}`;
