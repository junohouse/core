/** The automation document — the one thing the editor, the assistant and a text file all
 *  write. These types mirror `core/src/automation.rs` exactly, including its key names
 *  (`trigger`, `condition`, `action`), so what the canvas builds is what gets stored.
 *
 *  The editor's state *is* this document. It is posted as JSON and shown as YAML, which is
 *  the same document — no second representation to drift.
 */

export type Trigger =
  | { kind: "state"; binding: number; key: string; to?: unknown }
  | { kind: "event"; binding: number; name: string }
  /** The scheduler: `at` is HH:MM, `days` is 0 Sunday to 6 Saturday, empty for every day. */
  | { kind: "time"; at: string; days?: number[] };

/** How a state condition compares. `eq` is the default and is left out of the document. */
export type Cmp = "eq" | "ne" | "gt" | "gte" | "lt" | "lte";

export type Condition =
  | { kind: "state"; binding: number; key: string; op?: Cmp; value: unknown }
  | { kind: "time_range"; after: string; before: string };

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

const pad = (depth: number) => "  ".repeat(depth);

/** JSON objects reach the browser alphabetised, which reads badly — `to` before `kind`. Emit
 *  the document's own order instead, so what is shown matches what is written by hand. */
const KEY_ORDER = [
  "kind", "id", "name", "enabled", "binding", "room", "key", "op", "to", "value",
  "at", "days", "after", "before", "command", "args",
  "trigger", "condition", "action", "created_by",
];
const rank = (k: string) => {
  const i = KEY_ORDER.indexOf(k);
  return i < 0 ? KEY_ORDER.length : i;
};

/** Quote only what YAML would otherwise read as something else. */
function scalar(v: unknown): string {
  if (typeof v !== "string") return JSON.stringify(v);
  const plain = /^[A-Za-z_][\w .:/-]*$/.test(v) &&
    !["true", "false", "null", "yes", "no", "on", "off"].includes(v.toLowerCase());
  return plain ? v : JSON.stringify(v);
}

const empty = (v: object) => (Array.isArray(v) ? v.length === 0 : Object.keys(v).length === 0);

function lines(v: unknown, depth: number): string[] {
  if (Array.isArray(v)) {
    return v.flatMap((item) => {
      const [first, ...rest] = lines(item, depth + 1);
      return [pad(depth) + "- " + first.trimStart(), ...rest];
    });
  }
  if (v && typeof v === "object") {
    return Object.entries(v).sort(([a], [b]) => rank(a) - rank(b)).flatMap(([k, x]) => {
      if (x === undefined) return [];
      if (x && typeof x === "object") {
        return empty(x)
          ? [pad(depth) + k + ": " + (Array.isArray(x) ? "[]" : "{}")]
          : [pad(depth) + k + ":", ...lines(x, depth + 1)];
      }
      return [pad(depth) + k + ": " + scalar(x)];
    });
  }
  return [pad(depth) + scalar(v)];
}

export const toYaml = (v: unknown): string => lines(v, 0).join("\n") + "\n";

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
