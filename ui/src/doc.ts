import { parse, stringify } from "yaml";

/** The automation document — the one thing the editor, the assistant and a text file all
 *  write. These types mirror `core/src/automation.rs` exactly, including its key names
 *  (`trigger`, `condition`, `action`), so what the canvas builds is what gets stored.
 *
 *  The editor's state *is* this document. It is posted as JSON and shown as YAML, which is
 *  the same document — no second representation to drift.
 */

/** Sunrise or sunset. The minute each means moves through the year, which is the whole reason
 *  to prefer one over a clock time for anything about dusk. */
export type SunEvent = "sunrise" | "sunset";

export type Trigger =
  | { kind: "state"; binding: number; key: string; to?: unknown; op?: Cmp }
  /** "No motion for ten minutes" — the only way to say "when they leave", because leaving is
   *  not an event any sensor sends. Reset by the value changing back, not merely postponed. */
  | { kind: "state_for"; binding: number; key: string; to: unknown; for_seconds: number }
  /** `params` narrows it: `{key: 2}` is one key of a keypad, where the name alone is any key. */
  | { kind: "event"; binding: number; name: string; params?: Record<string, unknown> }
  /** The scheduler: `at` is HH:MM, `days` is 0 Sunday to 6 Saturday, empty for every day. */
  | { kind: "time"; at: string; days?: number[] }
  /** `offset` is minutes; negative is before. */
  | { kind: "sun"; event: SunEvent; offset?: number; days?: number[] };

/** How a state condition compares. `eq` is the default and is left out of the document. */
export type Cmp = "eq" | "ne" | "gt" | "gte" | "lt" | "lte";

export type Condition =
  | { kind: "state"; binding: number; key: string; op?: Cmp; value: unknown }
  | { kind: "time_range"; after: string; before: string }
  /** Sunset to sunrise is "while it is dark", and stays right all year without editing. */
  | { kind: "sun_range"; after: SunEvent; before: SunEvent;
      after_offset?: number; before_offset?: number }
  /** Groups nest, so a rule can say "A, and either B or C" without a second rule. */
  | { kind: "all"; of: Condition[] }
  | { kind: "any"; of: Condition[] }
  | { kind: "not"; of: Condition };

export const isGroup = (c: Condition): c is { kind: "all" | "any"; of: Condition[] } =>
  c.kind === "all" || c.kind === "any";

export type Action =
  | { kind: "device"; binding: number; command: string; args?: Record<string, unknown> }
  | { kind: "room"; room: number; command: string; args?: Record<string, unknown> };

export type Doc = {
  /** Present when editing a saved rule; the controller then replaces it in place. */
  id?: number;
  name: string;
  enabled: boolean;
  trigger: Trigger[];
  condition: Condition[];
  action: Action[];
  created_by: string;
};

export const emptyDoc = (): Doc => ({
  name: "",
  enabled: true,
  trigger: [],
  condition: [],
  action: [],
  created_by: "ui",
});

/** History is recorded against a rule but is not part of it. The controller keeps the run
 *  count when it replaces one, so reopening a rule should not carry it back. */
export function fromServer(d: Doc): Doc {
  const { runs, last_run, ...rule } = d as Doc & { runs?: number; last_run?: string | null };
  return rule;
}

/** JSON objects reach the browser alphabetised, which reads badly — `to` before `kind`. The
 *  document has its own order, and the editor writes it that way whether it came from the
 *  canvas or off the wire. */
const KEY_ORDER = [
  "kind", "id", "name", "enabled", "binding", "room", "key", "op", "to", "value",
  "for_seconds", "event", "offset",
  "at", "days", "after", "after_offset", "before", "before_offset", "command", "args", "of",
  "trigger", "condition", "action", "created_by",
];

function ordered(v: unknown): unknown {
  if (Array.isArray(v)) return v.map(ordered);
  if (!v || typeof v !== "object") return v;
  const rank = (k: string) => {
    const i = KEY_ORDER.indexOf(k);
    return i < 0 ? KEY_ORDER.length : i;
  };
  return Object.fromEntries(
    Object.entries(v)
      .filter(([, x]) => x !== undefined)
      .sort(([a], [b]) => rank(a) - rank(b))
      .map(([k, x]) => [k, ordered(x)]),
  );
}

export const toYaml = (v: unknown): string =>
  stringify(ordered(v), { lineWidth: 0, nullStr: "null" });

/** Read the editor's code pane back. Returns the problem rather than throwing, because a
 *  half-typed document is the normal state of a text editor, not an error. */
export function fromYaml(src: string): { doc?: Doc; error?: string } {
  let raw: unknown;
  try {
    raw = parse(src);
  } catch (e) {
    return { error: e instanceof Error ? e.message.split("\n")[0] : String(e) };
  }
  if (!raw || typeof raw !== "object") return { error: "a rule is a block of keys" };
  const d = raw as Partial<Doc>;
  // Only the shape the engine needs is checked here; the controller does the real validation
  // against the device contracts, and says so in the same words for every author.
  for (const list of ["trigger", "condition", "action"] as const) {
    if (d[list] !== undefined && !Array.isArray(d[list])) {
      return { error: `${list} must be a list` };
    }
  }
  if (typeof d.name !== "string") return { error: "name must be text" };
  return {
    doc: {
      ...d,
      name: d.name,
      enabled: d.enabled ?? true,
      trigger: d.trigger ?? [],
      condition: d.condition ?? [],
      action: d.action ?? [],
      created_by: d.created_by ?? "ui",
    },
  };
}

/** One parameter of a command, read back out of the signature the controller renders:
 *  `set_level(level=0-100,ramp_ms?)`. The contract is the source of truth for what a
 *  command accepts, so the editor asks for exactly that and nothing else. */
export type Param = {
  name: string;
  optional: boolean;
  /** Allowed values, when the contract fixes them. */
  values: string[];
  min?: number;
  max?: number;
};

export function parseSignature(signature: string): Param[] {
  const open = signature.indexOf("(");
  if (open < 0) return [];
  const inside = signature.slice(open + 1, signature.lastIndexOf(")"));
  return inside.split(",").filter((s) => s.trim() !== "").map((raw) => {
    let spec = raw.trim();
    const optional = spec.endsWith("?");
    if (optional) spec = spec.slice(0, -1);
    const eq = spec.indexOf("=");
    if (eq < 0) return { name: spec, optional, values: [] };
    const name = spec.slice(0, eq);
    const rest = spec.slice(eq + 1);
    if (rest.includes("|")) return { name, optional, values: rest.split("|") };
    const range = /^(-?[\d.]+)-(-?[\d.]+)$/.exec(rest);
    if (range) {
      return { name, optional, values: [], min: Number(range[1]), max: Number(range[2]) };
    }
    return { name, optional, values: [] };
  });
}
