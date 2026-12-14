/** Every call the configurator makes to the controller.
 *
 *  One object rather than `fetch` scattered through the panes: the URL a panel talks to is a
 *  contract with core, and a contract nobody can list is one that drifts. The shapes these
 *  answer with are in `types.ts`.
 */

import type { Doc } from "../lib/doc";
import type {
  Adapter, AdapterNode, Automation, Candidate, CatalogDriver, ControlConn, ControlLink,
  DeviceWiring, Driver, DriverAction, DriverVersions, GitHubRepo, GitHubState, InspectedPackage, Project, Regret, Session, Sighting, SignalConn,
  SignalEnds, SpatialPreview, Suggestion, Unreviewed, AutomationAudit,
  AutomationVerification, LogEntry, HistoryRow, DriverLogLevel, Notification, Floorplan,
  AiTurn, AiConversation, AiSystemDocument, AiSystemTool, ContextGraph, InitialAutomationSetup, SuggestionRevision, HouseSettings, AddressMatch,
  WorldModel, HouseSnapshot, AiTestScenarioRevision, AiTestScenarioGeneration,
  WorkingMemory, Scene, SceneStep,
  Sighted, SystemStats, Agents, Person, Peer, AccessCode, AccessCodes, AiHealth, ReasoningHealth, VoicePosition,
  NativeGroupResponse, SourceRoute,
} from "./types";
// By filename: `client.check.ts` runs this under node, which needs the extension. See
// `allowImportingTsExtensions` in `tsconfig.json`.
import { enrolmentForm } from "../lib/people.ts";

/** How long a request gets before it is treated as wedged rather than slow.
 *
 *  Nothing on this surface is meant to take long: the work that genuinely does — a bridge
 *  probe, a pairing wait, a light list — is a job the controller answers for separately, see
 *  `awaitJob`. So a request still open after thirty seconds is not working, and a `fetch` has
 *  no ceiling of its own: it waits for as long as the socket stays open, which is for ever if
 *  nothing on the other end ever writes.
 *
 *  What that cost: a panel that spins for the rest of the afternoon, and on the connections
 *  canvas something worse — it dims itself and stops taking the pointer while a write is in
 *  flight, so a wedged POST left a canvas greyed out and dead until the page was reloaded. The
 *  cause of that one is fixed (`useHouseEvents` no longer takes a socket per pane), but a
 *  gesture whose failure mode is "the pane never comes back" should not depend on that.
 */
const PATIENCE = 30_000;

async function json<T>(path: string, init?: RequestInit, patience = PATIENCE): Promise<T> {
  let r: Response;
  try {
    // Native rather than an `AbortController` and a timer: same thing, three fewer lines.
    r = await fetch(path, { ...init, signal: AbortSignal.timeout(patience) });
  } catch (e) {
    // `TimeoutError: signal timed out` names neither the request nor the ceiling.
    if ((e as Error)?.name !== "TimeoutError") throw e;
    throw new Error(`${path} did not answer inside ${patience / 1_000}s`);
  }
  if (!r.ok) {
    // The body, when there is one. A 502 from the configurator's proxy says which controller
    // address it could not reach, and that sentence is the whole answer — `/project: 502` on
    // its own sends somebody looking for a bug in the page they are staring at.
    const said = await r.text().catch(() => "");
    throw new Error(said.trim() ? said.trim().slice(0, 300) : `${path}: ${r.status}`);
  }
  return r.json() as Promise<T>;
}

/** A model thinking about it. Whole-house analysis, a scenario written from a sentence, an
 *  enrolment training on three clips: real work on a controller with no GPU, and minutes rather
 *  than seconds. Still a ceiling — an answer nobody is going to get should say so. */
const THINKING = 5 * 60_000;

/** A call to one of the sibling services — AI on 7101, Voice on 7100.
 *
 *  Thirteen of these were written out longhand, each with the same five lines around the
 *  `fetch` turning the browser's "Failed to fetch" into a sentence naming the box. None of them
 *  had a ceiling, so a sibling that accepted a connection and then said nothing hung the panel
 *  that asked — the same failure `PATIENCE` fixes for core, on a service that is more likely to
 *  be missing than core is.
 */
async function reach(what: string, base: string, path: string,
                     init?: RequestInit, patience = PATIENCE): Promise<Response> {
  try {
    return await fetch(path, { ...init, signal: AbortSignal.timeout(patience) });
  } catch (error) {
    throw new Error((error as Error)?.name === "TimeoutError"
      ? `${what} at ${base} did not answer inside ${patience / 1_000}s`
      : `${what} unavailable at ${base}: ${String(error)}`);
  }
}

/** A write. Every one of these was three identical lines of headers and `JSON.stringify`; the
 *  one that got them subtly wrong would have failed at runtime with a shrug from core. */
const post = <T>(path: string, body: unknown) =>
  json<T>(path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });

const testJson = <T>(path: string, testSession: string) => json<T>(path, {
  headers: { "x-juno-test-session": testSession },
});

const testPost = <T>(path: string, body: unknown, testSession: string) => json<T>(path, {
  method: "POST",
  headers: { "content-type": "application/json", "x-juno-test-session": testSession },
  body: JSON.stringify(body),
});

/** The AI server is deliberately separate from both Core and Voice. It owns reasoning/model
 * weights and can move to a stronger host without moving microphone audio with it. */
function aiBase(): string {
  const selected = new URLSearchParams(window.location.search).get("ai");
  return (selected || `http://${window.location.hostname}:7101`).replace(/\/+$/, "");
}

async function reasoningHealth(): Promise<ReasoningHealth> {
  const path = `${aiBase()}/health`;
  const response = await reach("AI server", aiBase(), path);
  const answer = await response.json().catch(() => ({})) as Partial<ReasoningHealth> & { error?: string };
  if (!response.ok || answer.service !== "juno-ai") {
    throw new Error(answer.error || `${path} is not the Juno AI service`);
  }
  return {
    ok: answer.ok === true,
    service: answer.service,
    model_route: answer.model_route || "unknown",
    api_key_configured: answer.api_key_configured === true,
  };
}

/** Submit-only credential boundary. No companion method can retrieve the stored value. */
async function submitAiApiKey(api_key: string): Promise<{ ok?: boolean; configured?: boolean; error?: string }> {
  const path = `${aiBase()}/config/api-key`;
  const response = await reach("AI server", aiBase(), path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ api_key }),
  });
  const answer = await response.json().catch(() => ({})) as {
    ok?: boolean; configured?: boolean; error?: string;
  };
  if (!response.ok || answer.ok !== true) {
    throw new Error(answer.error || `${path}: ${response.status}`);
  }
  return answer;
}

/** Voice owns STT, TTS, speaker identity, enrolment and physical microphone arrays. It stays on
 * the public 7100 surface used by phones and supports `?voice=http://host:port` independently. */
function voiceBase(): string {
  const selected = new URLSearchParams(window.location.search).get("voice");
  return (selected || `http://${window.location.hostname}:7100`).replace(/\/+$/, "");
}

async function askAi(
  said: string,
  room: string,
  sessionId: string,
  surface = "configurator",
  person?: string,
  testSession?: string,
): Promise<AiTurn> {
  const path = `${aiBase()}/ask`;
  const response = await reach("AI server", aiBase(), path, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      ...(testSession ? { "x-juno-test-session": testSession } : {}),
    },
    body: JSON.stringify({ said, room, sessionId, surface, person, minimal: true }),
  }, THINKING);
  const body = await response.json().catch(() => ({})) as { error?: unknown } & AiTurn;
  if (!response.ok) throw new Error(typeof body.error === "string" ? body.error : `${path}: ${response.status}`);
  return body;
}

async function voiceHealth(): Promise<AiHealth> {
  const path = `${voiceBase()}/health`;
  const response = await reach("Voice server", voiceBase(), path);
  const answer = await response.json().catch(() => ({})) as Partial<AiHealth> & { error?: string };
  if (!response.ok || answer.service !== "juno") {
    throw new Error(answer.error || `${path} is not a Juno Voice service`);
  }
  return {
    ok: answer.ok === true,
    service: answer.service,
    speaker_model: answer.speaker_model === true,
    speaker_detail: answer.speaker_detail || "Speaker model status was not reported",
    voices: Array.isArray(answer.voices) ? answer.voices : [],
    respeakers: Array.isArray(answer.respeakers) ? answer.respeakers : [],
  };
}

async function recordReSpeaker(device: string, seconds = 5): Promise<Blob> {
  const path = `${voiceBase()}/respeaker/record`;
  const response = await reach("Voice server", voiceBase(), path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ device, seconds }),
  }, seconds * 1_000 + PATIENCE);
  if (!response.ok) {
    const answer = await response.json().catch(() => ({})) as { error?: string };
    throw new Error(answer.error || `${path}: ${response.status}`);
  }
  const clip = await response.blob();
  if (clip.size < 1_024) throw new Error("The ReSpeaker returned an empty recording");
  return clip.type === "audio/wav" ? clip : new Blob([clip], { type: "audio/wav" });
}

async function identifyReSpeaker(device: string, seconds = 5) {
  const path = `${voiceBase()}/respeaker/identify`;
  const response = await reach("Voice server", voiceBase(), path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ device, seconds }),
  }, seconds * 1_000 + PATIENCE);
  const answer = await response.json().catch(() => ({})) as {
    recognized?: boolean; person?: string; result?: string; position?: VoicePosition; error?: string;
  };
  if (!response.ok || answer.error) throw new Error(answer.error || `${path}: ${response.status}`);
  return {
    recognized: answer.recognized === true,
    person: answer.person || "",
    result: answer.result || (answer.recognized ? answer.person || "Recognized" : "Not recognized"),
    position: answer.position,
  };
}

async function enrolVoice(name: string, clips: readonly Blob[]) {
  const path = `${voiceBase()}/enrol`;
  const response = await reach(
    "Voice server", voiceBase(), path,
    { method: "POST", body: enrolmentForm(name, clips) }, THINKING);
  const answer = await response.json().catch(() => ({})) as {
    ok?: boolean; name?: string; clips?: number; voices?: string[]; error?: string;
  };
  if (!response.ok || answer.error) throw new Error(answer.error || `${path}: ${response.status}`);
  return { ...answer, voices: answer.voices ?? [] };
}

async function forgetAiConversation(sessionId: string, testSession?: string): Promise<void> {
  try {
    await fetch(`${aiBase()}/conversation/forget`, {
      // Nobody is waiting on this — but a request nobody is waiting on is exactly the one that
      // sits on a socket for the rest of the session.
      signal: AbortSignal.timeout(PATIENCE),
      method: "POST",
      headers: {
        "content-type": "application/json",
        ...(testSession ? { "x-juno-test-session": testSession } : {}),
      },
      body: JSON.stringify({ sessionId }),
    });
  } catch {
    // The local transcript is still cleared. Core remains authoritative and can remove an old
    // conversation once the AI endpoint is reachable again.
  }
}

let activeInitialSetup: Promise<InitialAutomationSetup> | null = null;

function initialAiSetup(): Promise<InitialAutomationSetup> {
  // The Automations page can be unmounted while a hosted whole-house analysis is still running.
  // Keep one module-scoped request so returning to the tab cannot start a second analysis that
  // races the first and reports a failure after the first already staged its review queue.
  if (activeInitialSetup) return activeInitialSetup;
  const request = runInitialAiSetup();
  activeInitialSetup = request;
  void request.finally(() => {
    if (activeInitialSetup === request) activeInitialSetup = null;
  });
  return request;
}

async function runInitialAiSetup(): Promise<InitialAutomationSetup> {
  const path = `${aiBase()}/setup/automations`;
  const response = await reach("AI server", aiBase(), path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: "{}",
  }, THINKING);
  const body = await response.json().catch(() => ({})) as InitialAutomationSetup;
  if (!response.ok) throw new Error(body.error ?? `${path}: ${response.status}`);
  return body;
}

async function reviseSuggestionWithAi(
  suggestion: number,
  request: string,
): Promise<SuggestionRevision> {
  const path = `${aiBase()}/setup/automations/revise`;
  const response = await reach("AI server", aiBase(), path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ suggestion, request }),
  }, THINKING);
  const body = await response.json().catch(() => ({})) as SuggestionRevision;
  if (!response.ok) throw new Error(body.error ?? `${path}: ${response.status}`);
  return body;
}

async function auditAiTestScenario(
  scenario: Record<string, unknown>,
  request: string,
  context: Record<string, unknown>,
): Promise<AiTestScenarioRevision> {
  const path = `${aiBase()}/tests/revise`;
  const response = await reach("AI server", aiBase(), path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ scenario, request, context }),
  }, THINKING);
  const body = await response.json().catch(() => ({})) as AiTestScenarioRevision;
  if (!response.ok || body.error) throw new Error(body.error ?? `${path}: ${response.status}`);
  return body;
}

async function materializeAiTestScenario(
  scenario: Record<string, unknown>,
  expectedResult: string,
  setupMode: "auditor" | "manual",
  context: Record<string, unknown>,
): Promise<AiTestScenarioRevision> {
  const path = `${aiBase()}/tests/materialize`;
  const response = await reach("AI server", aiBase(), path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ scenario, expected_result: expectedResult, setup_mode: setupMode, context }),
  }, THINKING);
  const body = await response.json().catch(() => ({})) as AiTestScenarioRevision;
  if (!response.ok || body.error) throw new Error(body.error ?? `${path}: ${response.status}`);
  return body;
}

async function saveAiBenchmarkCases(cases: Record<string, unknown>[]) {
  return post<{ ok?: boolean; count?: number; error?: string }>("/ai-benchmarks", { cases });
}

async function generateAiTestScenario(
  prompt: string,
  room: string,
  available: { rooms: string[]; devices: { name: string; room: string | null; kind: string }[] },
): Promise<AiTestScenarioGeneration> {
  const path = `${aiBase()}/tests/generate`;
  const response = await reach("AI server", aiBase(), path, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ prompt, room, available }),
  }, THINKING);
  const body = await response.json().catch(() => ({})) as AiTestScenarioGeneration;
  if (!response.ok || body.error) throw new Error(body.error ?? `${path}: ${response.status}`);
  return body;
}

/** A replace. There is exactly one of these and it is the floorplan: core takes the drawing
 *  whole because a plan is edited by one person at a board, and "move this wall 20 cm" is a diff
 *  nobody needs to express over HTTP when the entire document is a few kilobytes. */
const put = <T>(path: string, body: unknown) =>
  json<T>(path, {
    method: "PUT",
    headers: { "content-type": "application/json" },
    body: JSON.stringify(body),
  });

/** Bytes rather than a document — a `.junodrv` package or a project archive. */
const upload = <T>(path: string, file: File | Blob) =>
  json<T>(path, {
    method: "POST",
    headers: { "content-type": "application/octet-stream" },
    body: file,
    // A house archive over a phone's hotspot is minutes of honest work, not a wedged socket.
  }, 10 * 60_000);

/**
 * Wait for a job the controller started, and hand back what it produced.
 *
 * `POST /setup/start` and `/setup/advance` do not answer with a session any more — they answer
 * with a job id and get on with it, because a setup step talks to hardware and holding an HTTP
 * request open for a bridge that is thinking about it is how a page ends up looking frozen.
 * The session arrives as the job's `detail` once it is `done`.
 *
 * This lives here rather than in the wizard so there is one place that knows the job protocol,
 * and the wizard keeps asking for a session and getting one.
 */
async function awaitJob<T>(job: string): Promise<{ ok?: boolean; session?: T; error?: string }> {
  // Setup steps are seconds, not minutes: a bridge probe, a pairing wait, a light list. The
  // ceiling is generous enough for a slow bridge and short enough that a wedged job surfaces
  // as an error rather than a spinner nobody ever stops watching.
  const deadline = Date.now() + 180_000;
  while (Date.now() < deadline) {
    const r = await json<{ state?: string; detail?: unknown; error?: string }>(
      `/job?id=${encodeURIComponent(job)}`,
    );
    if (r.error) return { error: r.error };
    if (r.state === "done") return { ok: true, session: r.detail as T };
    if (r.state === "failed") return { error: String(r.detail ?? "the setup step failed") };
    if (r.state === "cancelled") return { error: "cancelled" };
    await new Promise((done) => setTimeout(done, 400));
  }
  return { error: "the controller is taking too long to answer" };
}

/** Start a job that installs drivers and wait for the list of what it installed. */
async function jobbed(path: string, body: unknown): Promise<{ ok?: boolean; installed?: string[]; error?: string }> {
  const started = await post<{ job?: string; error?: string }>(path, body);
  if (started.error || !started.job) return { error: started.error ?? "the controller started nothing" };
  const done = await awaitJob<{ installed?: string[] }>(started.job);
  if (done.error) return { error: done.error };
  return { ok: true, installed: done.session?.installed ?? [] };
}

/** Start a setup step and wait for the session it produces. The three entry points differ only
 *  in what they post, so they are one function with three doors. */
async function setupJob(path: string, body: unknown) {
  const started = await post<{ job?: string; session?: Session; error?: string }>(path, body);
  if (started.error) return started;
  // A controller that answered directly is still answered directly.
  if (!started.job) return started;
  return awaitJob<Session>(started.job);
}

export const api = {
  project: () => json<Project>("/project"),

  /** Household identity belongs to Core; voiceprints remain in the replaceable AI service. */
  people: () => json<{ people: Person[]; roles: Person["role"][]; error?: string }>("/people"),

  addPerson: (person: Pick<Person, "name" | "email" | "role">) =>
    post<{ ok?: boolean; person?: Person; error?: string }>("/people", person),

  updatePerson: (person: Pick<Person, "id" | "name" | "email" | "role">) =>
    post<{ ok?: boolean; person?: Person; error?: string }>("/people/update", person),

  removePerson: (id: number) =>
    post<{ ok?: boolean; error?: string }>("/people/remove", { id }),

  /** Whether this person may reach the house from outside it. Absent reads as revoke on the
   *  controller, so the flag is always sent. */
  setRemoteAccess: (id: number, allowed: boolean) =>
    post<{ ok?: boolean; person?: Person; error?: string }>("/people/remote", { id, allowed }),

  /** Every phone and panel paired with this controller, whoever holds it. */
  peers: () => json<{ peers: Peer[]; error?: string }>("/peers"),

  /** Open a pairing window and get the number to read out. The app on the phone completes it
   *  itself against `/pair/complete` — the configurator never sees the phone's key. */
  beginPairing: (person: number, label: string) =>
    post<{ pin?: string; expires?: number; error?: string }>("/pair/begin", { person, label }),

  /** Unpair. Takes effect immediately rather than at the next ticket expiry. */
  forgetPeer: (fingerprint: string) =>
    post<{ ok?: boolean; error?: string }>("/peers/forget", { fingerprint }),

  /** Credentials are readable as policy and assignment metadata, never as their digits. */
  accessCodes: () => json<AccessCodes>("/access-codes"),

  addAccessCode: (request: {
    person: number; label: string; code: string; digits: 4 | 6;
    kind: AccessCode["kind"]; valid_from: number; valid_until: number; rotation_days: number;
  }) => post<{ ok?: boolean; access_code?: AccessCode; generated_code?: string; error?: string }>(
    "/access-codes", request,
  ),

  rotateAccessCode: (code: number) =>
    post<{ ok?: boolean; access_code?: AccessCode; generated_code?: string; error?: string }>(
      "/access-codes/rotate", { code },
    ),

  assignAccessCode: (code: number, panels: number[]) =>
    post<{ ok?: boolean; error?: string }>("/access-codes/assign", { code, panels }),

  reconcileAccessCodes: () =>
    post<{ ok?: boolean; checked?: number; error?: string }>("/access-codes/reconcile", {}),

  removeAccessCode: (code: number) =>
    post<{ ok?: boolean; error?: string }>("/access-codes/remove", { code }),

  voiceHealth,
  reasoningHealth,
  submitAiApiKey,
  recordReSpeaker,
  identifyReSpeaker,
  enrolVoice,

  // -- the two optional services beside the controller --------------------------------------
  //
  // Core finds them over mDNS and forwards, so these are ordinary paths on the controller and
  // this file never learns where a network monitor actually is. A missing one comes back as
  // `{error}` rather than a failed request: it is an ordinary state, not a fault.

  /** Which of them this controller can see, and at what address. */
  agents: () => json<Agents>("/agents"),

  /** What is on the network. */
  inventory: () => json<{ inventory?: Sighted[]; ports?: number[]; error?: string }>("/inventory"),

  /** Sweep now. Answers when it is done — tens of seconds. */
  scanNetwork: () => post<{ ok?: boolean; found?: number; error?: string }>("/inventory/scan", {}),

  /** A person's name for a device, and their notes. */
  noteDevice: (ip: string, label: string, note: string) =>
    post<{ ok?: boolean; error?: string }>("/inventory/note", { ip, label, note }),

  forgetDevice: (ip: string) =>
    post<{ ok?: boolean; error?: string }>("/inventory/forget", { ip }),

  /** What the controller's own hardware is doing. */
  system: () => json<{ stats?: SystemStats; error?: string }>("/system"),

  memories: () => json<{ memories: WorkingMemory[]; count: number }>("/memories"),

  saveMemory: (memory: Omit<WorkingMemory, "created_at" | "updated_at" | "evidence">) =>
    post<{ ok?: boolean; memory?: number; error?: string }>("/memory", memory),

  forgetMemory: (memory: number) =>
    post<{ ok?: boolean; error?: string }>("/memory/forget", { memory }),

  houseSettings: () => json<HouseSettings>("/house-settings"),

  saveHouseSettings: (patch: Partial<Pick<HouseSettings,
    "name" | "description" | "address" | "timezone">> & {
      latitude?: number; longitude?: number; clear_position?: boolean;
    }) => post<HouseSettings & { error?: string }>("/house-settings", patch),

  geocodeAddress: (address: string) =>
    post<{ ok?: boolean; provider?: string; matches?: AddressMatch[]; error?: string }>(
      "/geocode/address", { address },
    ),

  /** Add a real driver's device shape while keeping all I/O inside Core's simulator. */
  addSimulatedDriver: (driver_id: string, room?: number) =>
    post<{ ok?: boolean; device?: number; error?: string }>(
      "/device/simulated", room === undefined ? { driver_id } : { driver_id, room },
    ),

  /** Natural-language command entry point for the configurator.  This never bypasses Core's
   * tool validation; it only talks to the AI server's `POST /ask` front door. */
  askAi,
  forgetAiConversation,
  // This is a live management feed, not a document. Core intentionally keeps the URL stable as
  // turns arrive, so a browser may otherwise satisfy both the five-second poll and the manual
  // refresh from its HTTP cache and make a newly retained Voice turn look as though it was lost.
  conversations: () => json<{ conversations: AiConversation[]; count: number; error?: string }>(
    "/conversations", { cache: "no-store" },
  ),
  contextGraph: (person?: string) => json<ContextGraph>(
    `/context/graph${person ? `?person=${encodeURIComponent(person)}` : ""}`,
  ),
  aiSystem: (context: { scope: "room" | "house"; room?: string; daypart?: string; person?: string }) => {
    const query = new URLSearchParams({ scope: context.scope });
    if (context.room) query.set("room", context.room);
    if (context.daypart) query.set("daypart", context.daypart);
    if (context.person) query.set("person", context.person);
    return json<AiSystemDocument>(`/ai-system?${query}`);
  },
  saveAiSystem: (configuration: { scope: "room" | "house"; template: string;
    tools: Pick<AiSystemTool, "name" | "enabled" | "description" | "parameters">[];
    reset_all?: boolean }) => post<{ ok?: boolean; updated_at?: number; error?: string }>(
    "/ai-system", configuration,
  ),
  beginAiTestProject: () => post<{ ok?: boolean; token?: string; testing_mode?: boolean; error?: string }>(
    "/tests/project/begin", {},
  ),
  beginAiTestSession: () => post<{ ok?: boolean; session_id?: string; testing_mode?: boolean;
    live_testing_mode?: boolean; expires_in_seconds?: number; error?: string }>("/tests/sessions", {}),
  endAiTestSession: (testSession: string) => json<{ ok?: boolean; ended?: boolean; error?: string }>(
    "/tests/session", { method: "DELETE", headers: { "x-juno-test-session": testSession } },
  ),
  testSnapshot: (testSession: string) => testJson<HouseSnapshot>("/snapshot", testSession),
  testMemories: (testSession: string) => testJson<{ memories: WorkingMemory[]; count: number }>(
    "/memories", testSession,
  ),
  testContextGraph: (testSession: string, person?: string) => testJson<ContextGraph>(
    `/context/graph${person ? `?person=${encodeURIComponent(person)}` : ""}`, testSession,
  ),
  testCall: (testSession: string, name: string, args: unknown, room?: string) =>
    testPost<Record<string, unknown>>("/call", { name, arguments: args, room }, testSession),
  aiBenchmarks: () => json<{ cases: Record<string, unknown>[]; count: number; error?: string }>(
    "/ai-benchmarks",
  ),
  saveAiBenchmarkCases,

  /** Ask the accuracy tier to inspect and simulate the completed installation. Its only write
   * is a pending proposal queue; accepting one remains a separate installer action. */
  initialAiSetup,

  /** Ask the accuracy tier to revise one pending proposal. The AI only gets read/simulation
   * tools, and Core keeps the verified result staged until a separate approval. */
  reviseSuggestionWithAi,

  /** Give the isolated test auditor the whole house/test context. It may replace any scenario
   * field, but receives no Core control tools and cannot execute the situation. */
  auditAiTestScenario,

  /** Materialize human-authored ground truth into a previewable benchmark oracle. The reference
   * agent has whole-house read context but no candidate-AI or controller tools. */
  materializeAiTestScenario,

  /** Author editable scenario metadata from only the person's prompt and selected source room.
   * The auxiliary model receives no controller tools and cannot execute the situation. */
  generateAiTestScenario,

  logs: (limit = 1_000) => json<{ entries: LogEntry[]; error?: string }>(`/logs?limit=${limit}`),

  /** What the house *did*, durably — as opposed to `logs`, which is what the controller observed
   *  while doing it. Rooms and bindings in one feed; names are resolved by core so a page of five
   *  hundred rows is not five hundred lookups against the project. */
  history: (limit = 500) =>
    json<{ history: HistoryRow[]; error?: string }>(`/history?limit=${limit}`),

  logLevels: () => json<{ drivers: DriverLogLevel[]; error?: string }>("/log-levels"),

  /** `null` hands the driver back to whatever its manifest asked for, rather than pinning
   *  that value as though somebody had chosen it. */
  setLogLevel: (driver: string, level: string | null) =>
    json<{ ok?: boolean; level?: string; error?: string }>("/log-levels", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ driver, level }),
    }),

  /** Unread by default: that is what the count on the bell means. */
  notifications: (all = false) =>
    json<{ notifications: Notification[]; error?: string }>(`/notifications${all ? "?all=1" : ""}`),

  /** No id clears every unread one. */
  dismissNotification: (id?: number) =>
    post<{ ok?: boolean; error?: string }>("/notifications/dismiss", id === undefined ? {} : { id }),

  world: () => json<WorldModel>("/world-model"),

  snapshot: () => json<HouseSnapshot>("/snapshot"),

  saveWorld: (world: WorldModel) =>
    json<{ ok?: boolean; unplaced?: number[]; unattached?: number[]; problems?: string[]; error?: string }>("/world-model", {
      method: "PUT", headers: { "content-type": "application/json" }, body: JSON.stringify(world),
    }),

  importWorld: (world: unknown) =>
    post<{ ok?: boolean; report?: string[]; problems?: string[]; error?: string }>("/world-model/import", world),
  previewAutomation: (doc: unknown) =>
    post<SpatialPreview>("/automation/preview", doc),

  /** The rule verifier does not install anything. It combines structural validation, enabled
   *  rule conflicts, available historical replay, and the optional physical model in one result. */
  verifyAutomation: (doc: unknown) =>
    post<{ ok?: boolean; verification?: AutomationVerification; error?: string }>(
      "/automation/verify", doc),

  /** Every command the assistant can issue also works from here — one gate, not two. */
  call: (name: string, args: unknown, room?: string) =>
    post<Record<string, unknown>>("/call", { name, arguments: args, room }),

  /** What a room can be asked to do, and the scenes it could activate. Served rather than
   *  written down in the configurator — core owns the list. */
  roomCommands: () =>
    json<{
      commands: { name: string; title: string; args: string[] }[];
      scenes: { id: number; key: string; title: string; rooms: number[] }[];
    }>("/room/commands"),

  /** Save a rule. A `doc` carrying an id replaces that rule; without one it is new. */
  saveAutomation: (doc: Doc) =>
    post<{ ok?: boolean; automation?: number; verification?: AutomationVerification; error?: string }>("/automation", doc),

  automations: () => json<{ automations: Automation[]; regrets: Regret[] }>("/automations"),

  /** Small, newest-first lifecycle trail for proposal/review/activation/debugging. */
  automationAudit: (limit = 40) =>
    json<{ entries: AutomationAudit[]; error?: string }>(`/automations/audit?limit=${limit}`),

  adapters: () => json<{ adapters: Adapter[] }>("/adapters"),

  adapterNodes: () => json<{ nodes: AdapterNode[] }>("/adapter/nodes"),

  /** What a device's driver can be asked to do beyond its proxy contract.
   *
   *  Separate from commands on purpose: putting a mesh into pairing mode or writing a sensor's
   *  hold time is not something a `sensor` or a `bridge` contract can express, and it is not
   *  something every driver of that class has. Read per device, because the answer is the
   *  driver's manifest and two devices in one room can have different ones. */
  deviceActions: (device: number) =>
    json<{ actions?: DriverAction[]; error?: string }>(`/device/actions?device=${device}`),

  runAction: (device: number, action: string, args: Record<string, unknown> = {}) =>
    post<{ ok?: boolean; events?: number; error?: string }>(
      "/device/action", { device, action, args }),

  /** The driver's own settings page, as text. Fetched separately from the list because it is
   *  large and only the open one is ever shown. */
  /** Put an adapter's own device in the project. A protocol stack has no setup conversation —
   *  see the endpoint — so adding one is this rather than a flow. Idempotent. */
  adapterAdd: (driver_id: string) =>
    post<{ device?: number; error?: string }>("/adapter/add", { driver_id }),

  /** The panes this device's driver ships, resolved for it. See `Manifest::tab`. */
  deviceTabs: (device: number) =>
    json<{ tabs: { id: string; title: string; block?: unknown[] }[]; error?: string }>(
      `/device/tabs?device=${device}`),

  /** One declared pane, with its values resolved. See `Manifest::tab` and `BlockDecl`. */
  devicePane: (device: number, tab: string) =>
    json<{ id: string; title: string; blocks: unknown[]; error?: string }>(
      `/device/pane?device=${device}&tab=${encodeURIComponent(tab)}`),

  adapterUi: (driver_id: string) =>
    json<{ html?: string; error?: string }>(
      `/adapter/ui?driver_id=${encodeURIComponent(driver_id)}`,
    ),

  /** Take offered nodes into the project. Omitting `nodes` takes everything that coordinator
   *  has, which is what importing a system somebody already commissioned means. */
  adapterAdopt: (coordinator: number, room?: string, nodes?: string[]) =>
    post<{
      ok?: boolean;
      added?: { device: number; name: string }[];
      problems?: string[];
      error?: string;
    }>(
      "/adapter/adopt", { coordinator, room, nodes }),

  installDriver: (path: string) =>
    post<Record<string, unknown>>("/drivers/install", { path, origin: "sideloaded" }),

  /** Everything installed, with what the catalog is offering for each — see `GET /drivers`. */
  installedDrivers: () => json<{ drivers: Driver[] }>("/drivers"),

  removeDriver: (driver_id: string) =>
    post<Record<string, unknown>>("/drivers/remove", { driver_id }),

  /** Every build of one driver the catalog holds, newest first, with what each says about
   *  itself. A fetch per driver, so it is asked when a version pane opens and not before. */
  driverVersions: (driver_id: string, channel?: "stable" | "beta") =>
    json<DriverVersions & { error?: string }>(
      `/drivers/versions?driver_id=${encodeURIComponent(driver_id)}`
      + (channel ? `&channel=${channel}` : "")),

  /** What this controller follows on GitHub. */
  github: () => json<GitHubState & { error?: string }>("/github"),

  /** What one link finds: its repositories and the packages in each. A fetch per repository. */
  githubRepos: (owner: string, repo?: string | null) =>
    json<{ repos?: GitHubRepo[]; error?: string }>(
      `/github/repos?owner=${encodeURIComponent(owner)}`
      + (repo ? `&repo=${encodeURIComponent(repo)}` : "")),

  /** Follow an account or a repository, and wait for the first look at it — which installs
   *  what it finds when `auto` is on. `owner` may be `owner/repo`. */
  githubLink: (link: { owner: string; repo?: string; beta: boolean; auto: boolean; token?: string }) =>
    jobbed("/github/link", link),

  githubUnlink: (owner: string, repo?: string | null) =>
    post<{ ok?: boolean; error?: string }>("/github/unlink", { owner, repo: repo ?? undefined }),

  /** Keep a token for an account, or forget it with an empty one. Never read back. */
  githubToken: (owner: string, token: string) =>
    post<{ ok?: boolean; token?: boolean; error?: string }>("/github/token", { owner, token }),

  /** Install one package from a linked repository and wait for it. */
  githubInstall: (repo: string, package_: string) =>
    jobbed("/github/install", { repo, package: package_ }),

  /** Install what is new and take what is newer, now rather than at the next hourly look. */
  githubSync: () => jobbed("/github/sync", {}),

  /** Hold a driver at a version, or — with no version — let it follow the catalog again. */
  pinDriver: (driver_id: string, version?: string) =>
    post<{ ok?: boolean; error?: string }>("/drivers/pin", { driver_id, version: version ?? "" }),

  /** `icon` only when somebody picked one — left out, the room follows its name. */
  addRoom: (title: string, icon?: string) =>
    post<{ error?: string; id?: number }>("/room", { title, icon }),

  /** `address` is set when the flow was started from a row in Discovery: the controller
   *  seeds the session with what it already found there, so the flow does not open by
   *  searching the network for the device that is on screen. */
  /** `connection` is which of the driver's ways in was chosen, for one that offers more than
   *  one. It reaches the flow rather than only the device it produces, because for some drivers
   *  it decides what the flow asks for. */
  setupStart: (driver_id: string, address?: string, connection?: number) =>
    setupJob("/setup/start", { driver_id, address, connection }),

  /** Browse what is behind a bridge that is already set up — no pairing needed. */
  setupBrowse: (device: number) => setupJob("/setup/start", { device }),

  setupAdvance: (session: Session, input: Record<string, unknown>) =>
    setupJob("/setup/advance", { session, input }),

  /** `rules` are automations the far side already had. Core creates them disabled — see
   *  `ImportedRule` — and names back the ones it managed, so the wizard can say how many
   *  are waiting rather than leaving somebody to find them by accident. */
  setupAdopt: (
    driver_id: string,
    devices: Candidate[],
    room: string,
    parent?: number,
    rules?: unknown[],
    scenes?: unknown[],
    /** Which of the driver's connections these were set up on, when it offers more than one. */
    connection?: number,
  ) =>
    post<{
      ok?: boolean;
      added?: { device: number; name: string; verified: string; room?: string }[];
      /** The bridge to go on and browse, when the thing just adopted is one. Absent
       *  otherwise — and `null` from a controller older than that, which is why every
       *  reader coerces rather than testing `!== undefined` alone. */
      browse?: number | null;
      imported?: string[];
      scenes?: string[];
      problems?: string[];
      error?: string;
    }>("/setup/adopt", { driver_id, devices, room, parent, rules, scenes, connection }),

  /** Make a group out of devices that are already there. */
  addGroup: (name: string, members: number[]) =>
    post<{ ok?: boolean; group?: number; problems?: string[]; error?: string }>(
      "/group", { name, members }),

  /** Put one device in a group, or `null` to take it out. */
  setDeviceGroup: (device: number, group: number | null) =>
    post<{ ok?: boolean; error?: string }>("/device/group", { device, group }),

  /** Optional vendor-native control behind an ordinary logical group. */
  groupNative: (group: number) =>
    json<NativeGroupResponse>(`/group/native?group=${encodeURIComponent(group)}`),

  configureGroupNative: (
    group: number,
    mode: "existing" | "create" | "synchronize" | "detach",
    resource?: string,
  ) => post<NativeGroupResponse>("/group/native", { group, mode, resource }),

  /** Which of its driver's connections this device is reached over. Changing it changes which
   *  socket the controller opens, the moment it is saved. */
  setDeviceConnection: (device: number, connection: number) =>
    post<{ ok?: boolean; error?: string }>("/device/connection", { device, connection }),

  /** What a combo port is: one jack, and which of the contracts its driver offers. Refused
   *  while something is wired to it — the error names what to unplug. */
  setBindingType: (binding: number, proxy_type: string) =>
    post<{ ok?: boolean; error?: string }>("/device/binding/type", { binding, proxy_type }),

  setDeviceRoom: (device: number, room: string) =>
    post<{ ok?: boolean; error?: string }>("/device/room", { device, room }),

  setParent: (device: number, parent: number) =>
    post<{ ok?: boolean; error?: string }>("/device/parent", { device, parent }),

  /** `cascade` takes everything behind it as well, deepest first. Without it a bridge is
   *  refused — its children would be left pointing at a parent that is gone — and the error
   *  carries `children` so the caller can offer to take them rather than parse the sentence. */
  removeDevice: (device: number, cascade = false) =>
    post<{ ok?: boolean; error?: string; children?: number }>(
      "/device/remove", cascade ? { device, cascade } : { device }),

  /** The order rooms and devices are drawn in. A partial list reorders that subset among the
   *  positions it already occupies, so one room's devices can be reordered without saying
   *  anything about where the rest of the house sits. */
  reorder: (order: { rooms?: number[]; devices?: number[] }) =>
    post<{ ok?: boolean; error?: string }>("/project/order", order),

  setProperty: (device: number, name: string, value: unknown) =>
    post<{ ok?: boolean; error?: string }>("/device/property", { device, name, value }),

  updateDeviceContext: (device: number, patch: Record<string, unknown>) =>
    post<{ ok?: boolean; error?: string }>("/device/context", { device, ...patch }),

  /** Put a simulated device where the hardware would be: trip a sensor, open a contact, set a
   *  temperature. Only explicitly labelled dummies — core refuses anything else. */
  setDummyState: (binding: number, key: string, value: unknown) =>
    post<{ ok?: boolean; fired?: number; error?: string }>("/dev/set", { binding, key, value }),

  /** What this one device has actually said, newest first — state and events interleaved,
   *  because the question a driver bring-up asks is chronological. */
  activity: (binding: number, limit = 40) =>
    json<{ activity: { at: number; kind: "state" | "event"; name: string; value: unknown }[] }>(
      `/device/activity?binding=${binding}&limit=${limit}`,
    ),

  renameDevice: (device: number, name: string) =>
    post<{ ok?: boolean; error?: string }>("/device/rename", { device, name }),

  /** Which binding in a room the picture and the sound end at. `null` re-derives it. */
  setRoomEndpoints: (room: number, patch: Record<string, number | null>) =>
    post<{ ok?: boolean; error?: string; video_sink?: number; audio_sink?: number }>(
      "/room/endpoints", { room, ...patch }),

  /** Choose the room's voice endpoint and interruption mode atomically. Leaving `output`
   *  undefined changes only the wake policy; null chooses the speaker that heard the request. */
  setRoomVoice: (
    room: number,
    wake: boolean,
    output?: number | null,
    over_media?: "duck" | "pause" | null,
  ) => post<{ ok?: boolean; error?: string }>("/room/voice", {
    room,
    wake,
    ...(output !== undefined ? { output, over_media: over_media ?? null } : {}),
  }),

  /** Tick an output as somewhere voice may come out, and say what it does to the music.
   *  `null` unticks it. */
  setBindingVoice: (binding: number, over_media: "duck" | "pause" | null) =>
    post<{ ok?: boolean; error?: string }>("/binding/voice", { binding, over_media }),

  updateRoom: (room: number, patch: Record<string, unknown>) =>
    post<{ ok?: boolean; error?: string }>("/room/update", { room, ...patch }),

  /** Every source with a working path into this room, video and audio, with the exact hops
   *  core would switch — the sheet an installer reads to see what a room can actually reach. */
  roomSources: (room: number) =>
    json<{ sources: SourceRoute[]; error?: string }>(`/room/sources?room=${room}`),

  /** Show or hide one source from this room's own input list, without touching a cable. */
  setSourceHidden: (room: number, binding: number, hidden: boolean) =>
    post<{ ok?: boolean; sources?: SourceRoute[]; error?: string }>(
      "/room/sources", { room, binding, hidden }),

  /** Every service the catalog knows, plus what this room already offers and what its boxes
   *  could actually open. One request, because a picker that draws before it knows what is
   *  chosen shows every tile unselected and then flickers. */
  appCatalog: (room: number) =>
    json<{
      apps?: { slug: string; name: string; aliases?: string[]; icon: boolean }[];
      selected?: string[] | null;
      playable?: string[] | null;
      error?: string;
    }>(`/apps/catalog?room=${room}`),

  /** The picture drawn behind a room on the screens people live with. Raw bytes, sniffed by
   *  core rather than believed — so the `content-type` here is a courtesy, not the answer. */
  setRoomBackground: (room: number, file: Blob) =>
    json<{ ok?: boolean; mime?: string; error?: string }>(
      `/room/background?room=${room}`,
      { method: "POST", headers: { "content-type": file.type || "application/octet-stream" }, body: file },
    ),

  clearRoomBackground: (room: number) =>
    json<{ ok?: boolean; error?: string }>(`/room/background?room=${room}`, { method: "DELETE" }),

  removeRoom: (room: number) =>
    post<{ ok?: boolean; error?: string }>("/room/remove", { room }),

  /** Keep how a space is set right now. One room, several for a grouping the walls do not
   *  agree with, or neither for the whole house.
   *
   *  Capture rather than a form, because the way anybody arrives at a scene is by getting the
   *  room right and then wanting to keep it. Naming one room of an open plan captures the whole
   *  space — the floorplan is asked which rooms have no wall between them. */
  captureScene: (title: string, room?: string, rooms?: string[]) =>
    post<{ ok?: boolean; scene?: number; error?: string }>(
      "/scene/capture", { title, room, rooms }),

  /** Write a scene out, rather than keep the one a room is already in.
   *
   *  The other way round from `captureScene`: somebody at a drawing board deciding what a room
   *  *should* be, one fixture at a time, with nothing switched on. Same `put_scene` underneath, so
   *  the same name over the same rooms replaces rather than doubling — and core sorts the room
   *  list, so it does not matter which order the fixtures were clicked in.
   *
   *  `rooms` is room **ids** here and titles in `captureScene`. Not a slip: capture is the door a
   *  person's words come through and resolves names the way the assistant does, while this one is
   *  handed ids the drawing already knows. */
  saveScene: (title: string, rooms: number[],
              steps: SceneStep[],
              id?: number,
              animation?: Scene["animation"]) =>
    post<{ ok?: boolean; scene?: number; error?: string }>(
      "/scene", { id, title, rooms, steps, animation }),

  activateScene: (scene: number, mode: "static" | "dynamic" = "static") =>
    post<{ ok?: boolean; did?: string[]; problems?: string[]; error?: string }>(
      "/scene/activate", { scene, mode }),

  nativeScene: (scene: number, operation: "status" | "synchronize" | "detach") =>
    post<{ ok?: boolean; response?: {
      disposition: string;
      status: Record<string, unknown>;
      problem?: string;
    }; error?: string }>("/scene/native", { scene, operation }),

  removeScene: (scene: number) =>
    post<{ ok?: boolean; error?: string }>("/scene/remove", { scene }),

  /** The whole house as one file: the project, plus the driver packages it needs.
   *
   *  Bytes, not text — it is a zip now. A project restored without its drivers is a list of
   *  devices nothing can talk to, and the registry's newest build is not always the build
   *  that was running. */
  // Ten minutes, like `upload`: an archive carrying every driver is honest work over a slow
  // link, and this is the one call whose answer is measured in megabytes.
  exportProject: () => fetch("/export", { signal: AbortSignal.timeout(10 * 60_000) })
    .then((r) => r.blob()),

  /** Accepts an archive or a bare project.json — every export before archives existed was
   *  one, and refusing to read your own backups is not an upgrade. */
  importProject: (file: File | Blob) =>
    upload<{ ok?: boolean; error?: string; rooms?: number; devices?: number;
             problems?: string[]; installed?: string[] }>("/import", file),

  /** What a `.junodrv` contains, without installing it. What the drop prompt reads. */
  inspectPackage: (file: File) =>
    upload<InspectedPackage & { error?: string }>("/drivers/inspect", file),

  /** Send a `.junodrv` over the wire. `installDriver` takes a path on the controller, which
   *  is only useful to someone with a shell on it. */
  uploadPackage: (file: File) =>
    upload<{ ok?: boolean; installed?: string[]; file?: string; error?: string }>(
      "/drivers/upload", file),

  /** How one device is wired: the control connections its driver needs, its signal endpoints,
   *  and for each what it is joined to and what it could be joined to. Assembled by the
   *  controller because the manifests only exist there. */
  connections: (device: number) =>
    json<{ control: ControlConn[]; signal: SignalConn[]; error?: string }>(
      `/device/connections?device=${device}`),

  /** Every device's wiring in one answer — what the connections graph is drawn from. Names
   *  and rooms are not repeated here; they come from `/project`. */
  wiring: () =>
    json<{
      devices: DeviceWiring[]; control_links: ControlLink[]; signal_links: SignalEnds[];
      /** Where each device's box was left, by device id. Empty for one never moved. */
      layout: Record<string, { x: number; y: number }>;
    }>("/connections"),

  /** Save where the boxes sit. The arrangement of a wiring diagram is part of the drawing, so
   *  it lives in the project rather than in this browser. */
  saveLayout: (layout: Record<string, { x: number; y: number }>) =>
    post<{ ok?: boolean; error?: string }>("/connections/layout", { layout }),

  /** Join a control connection to a provider binding; `to: null` unplugs it. */
  wire: (device: number, control: number, to: number | null) =>
    post<{ ok?: boolean; error?: string }>("/device/wire", { device, control, to }),

  /** Draw or erase one cable. Provider end first, the way the signal travels. */
  signalLink: (link: SignalEnds, remove = false) =>
    post<{ ok?: boolean; error?: string }>("/device/signal", { ...link, remove }),

  /** Every driver that exists, installed or not, with `where` saying which. The merge is the
   *  controller's, so "installed" means what it means to the thing doing the installing. */
  catalog: (channel?: "stable" | "beta") =>
    json<{ drivers: CatalogDriver[] }>(
      `/catalog${channel === "beta" ? "?channel=beta" : ""}`),

  /** Whatever the last scan found, immediately. Never blocks on the network: a listen window
   *  is seconds long, so the controller scans in the background and this reads the result.
   *  `scanning` says one is in flight; `age_secs` how stale the answer is. */
  discover: (channel?: "stable" | "beta") =>
    json<{ found: Sighting[]; scanning: boolean; age_secs: number | null;
           /** Drivers in the catalog this matched against. `0` means there was nothing to
            *  match against, which is not the same as nothing being supported. */
           catalog: number | null }>(
      `/discover${channel === "beta" ? "?channel=beta" : ""}`),

  /** Ask again now. Returns as soon as the scan is started, not when it finishes. */
  rescan: (channel?: "stable" | "beta") =>
    post<{ ok: boolean; scanning: boolean; started: boolean }>("/discover/scan", { channel }),

  /** Adopt something a driver reported it can see — the Add button on a `via: "bridge"` row.
   *
   *  Its own call rather than the setup wizard, because there is no flow to run: the driver
   *  already knows what it found and said so. `id` is the row's `address`, which for these is
   *  a synthetic key rather than anything on a network. */
  adoptFound: (id: string, room?: string) =>
    post<{ device?: number; error?: string }>("/discover/adopt", { id, room }),

  /** Fetch and load one driver the survey offered. Separate from looking, deliberately.
   *  Distinct from `installDriver`, which sideloads a file already on the controller. */
  /** Fetch a driver from the catalog and wait until the controller is actually holding it.
   *
   *  `/discover/install` starts a job and answers with its id: fetching a package crosses the
   *  internet twice, and core never holds a request open for that. So the call returning is not
   *  the driver being installed, and every caller that treated it as one had the same bug —
   *  press add, watch the toast say Installed, watch nothing else happen. The wizard then opened
   *  only if the download had happened to finish inside whatever grace period that caller had
   *  invented, which is why a second press usually worked.
   *
   *  Resolves with every driver the package registered, which for a bridge is the bridge and
   *  everything that lives behind it.
   */
  /** `version` names a build off the list instead of taking the newest — a rollback, or an
   *  update somebody read the notes for first. Core pins the driver to a version taken by
   *  name, so the automatic update at the next start does not undo it. */
  installFromRegistry: async (driver_id: string, channel?: "stable" | "beta", version?: string) => {
    const started = await post<{ ok?: boolean; job?: string; installed?: string[];
                                error?: string }>("/discover/install", { driver_id, channel, version });
    if (started.error || !started.job) return started;
    const done = await awaitJob<{ installed?: string[]; cancelled?: boolean }>(started.job);
    if (done.error) return { error: done.error };
    if (done.session?.cancelled) return { error: "cancelled" };
    return { ok: true, installed: done.session?.installed ?? [driver_id] };
  },

  /** What the house has noticed, and how long it has been watching.
   *
   *  `events` and `observed_days` matter as much as the list: a new controller has nothing to
   *  suggest because nobody has lived in front of it yet, and a UI that cannot tell that from
   *  "no habits here" looks broken for the first fortnight. */
  suggestions: () =>
    json<{ suggestions: Suggestion[]; events: number; observed_days: number;
           window_days: number; initial_setup_started?: boolean; error?: string }>("/suggestions"),

  /** Routines waiting for a review. Nothing here has been shown to the household. */
  unreviewed: () =>
    json<{ routines: Unreviewed[]; error?: string }>("/suggestions/unreviewed"),

  /** Look again now rather than waiting for the hour. */
  refreshSuggestions: () =>
    post<{ ok?: boolean; suggestions?: Suggestion[]; error?: string }>(
      "/suggestions/refresh", {}),

  /** Turn a suggestion into a real rule. Re-validated on the way through, so one mined three
   *  weeks ago that names a device since removed fails here rather than installing broken. */
  acceptSuggestion: (suggestion: number) =>
    post<{ ok?: boolean; automation?: number; summary?: string; error?: string }>(
      "/suggestions/accept", { suggestion }),

  /** Save a manual edit back into the review queue without creating a live rule. */
  reviseSuggestion: (suggestion: number, automation: Doc, note: string) =>
    post<SuggestionRevision>(
      "/suggestions/revise", { suggestion, automation, note, source: "ui" }),

  /** Turn one down. Without `snooze_days` it is never offered again — which is the property
   *  that decides whether this feature is welcome or a nuisance. */
  dismissSuggestion: (suggestion: number, snooze_days?: number) =>
    post<{ ok?: boolean; status?: string; error?: string }>(
      "/suggestions/dismiss", { suggestion, snooze_days }),

  /** Where the house is, for the rules that are really about daylight. Answers with today's
   *  sunrise and sunset, because reading them back is how a mistyped longitude gets caught. */
  setPosition: (latitude: number, longitude: number) =>
    post<{ ok?: boolean; sunrise?: string; sunset?: string; error?: string }>(
      "/position", { latitude, longitude }),

  /** The house as somebody drew it. Not part of `/project`: it is a few kilobytes of geometry
   *  that changes only while a drawing board is open, and the project poll runs every 2 s. */
  floorplan: () => json<Floorplan>("/floorplan"),

  /** Save the drawing, whole.
   *
   *  `problems` is the interesting half and it is a list rather than one error: a plan is checked
   *  and refused in one piece, so an installer who pasted an export with three bad rooms gets all
   *  three. A refusal also means the editor's clamps and core's `check()` have drifted, which is
   *  a bug in this app and belongs on screen rather than in a toast that fades.
   *
   *  `unlinked` is shapes that claimed a room core no longer has — core unlinks them and says so
   *  rather than refusing the drawing over it. */
  saveFloorplan: (plan: Floorplan) =>
    put<{ ok?: boolean; unlinked?: number[]; error?: string;
          problems?: string[] }>("/floorplan", plan),

  /** Where the scan being traced over is served from.
   *
   *  A URL rather than a fetch, because what wants it is an `<image href>` inside the drawing's
   *  `<svg>` — the browser loads it, caches it and re-renders it without a data URL of a
   *  multi-megabyte photograph passing through React state sixty times a second during a pan.
   *  Core answers it with `X-Content-Type-Options: nosniff`, which is the half of the trust
   *  boundary that lives on this side of the wire. */
  underlayUrl: "/floorplan/underlay",

  /** Keep a scan to trace over. Raw bytes, sniffed by core — the `Content-Type` this sends is not
   *  believed, and a `.png` full of SVG is refused rather than stored.
   *
   *  This does **not** put the picture on the plan. Where it sits is a plan edit and rides the
   *  ordinary `PUT /floorplan`, so dropping an image and then closing the tab leaves the drawing
   *  exactly as it was. */
  putUnderlay: (file: File | Blob) =>
    upload<{ ok?: boolean; bytes?: number; mime?: string; error?: string }>(
      "/floorplan/underlay", file),

  removeUnderlay: () =>
    json<{ ok?: boolean; error?: string }>("/floorplan/underlay", { method: "DELETE" }),

  /** Whether the controller is holding a scan, and how big it is, without downloading it. `HEAD` on
   *  the same route, which axum answers from the `get` handler with the headers and no body — so the
   *  nudge to throw an 8 MB drafting aid away can say how big it is on a page that has only just
   *  been opened.
   *
   *  `held` is asked separately from `bytes` because they are different questions and the drawing
   *  board needs the first one. The picture and the rectangle on the plan that points at it are two
   *  writes, and anything that reverses only the second — an Undo, a refused save — leaves bytes in
   *  `config.db` that no document mentions, riding in every export from then on. A panel keyed on
   *  the rectangle cannot offer to delete those; one keyed on this can. `bytes` stays `null` when the
   *  controller does not send a length, which costs a number in a sentence and nothing else. */
  underlayHeld: async (): Promise<{ held: boolean; bytes: number | null }> => {
    const r = await fetch("/floorplan/underlay",
                          { method: "HEAD", signal: AbortSignal.timeout(PATIENCE) });
    const n = Number(r.headers.get("content-length"));
    return { held: r.ok, bytes: r.ok && Number.isFinite(n) && n > 0 ? n : null };
  },

  simulate: (device: number, sensor_id: string, detected: boolean) =>
    post<Record<string, unknown>>("/simulate", { device, sensor_id, detected }),
};
