/** Everything the configurator knows about the controller. */

import type { Doc } from "./doc";

/** One argument, already narrowed to what this device accepts: a bulb's real kelvin range,
 *  a Roku's actual channels. Controls are built from these, so they cannot offer something
 *  the hardware will refuse. */
export type Param = {
  name: string;
  type: "bool" | "u8" | "u32" | "i32" | "f32" | "string" | "string_list" | "bytes";
  optional: boolean;
  min: number | null;
  max: number | null;
  values: string[];
  doc: string;
};

export type Command = {
  name: string;
  /** What a person calls it — "Set brightness" for `set_level`. From the proxy contract. */
  title: string;
  /** `set_level(level=0-100,ramp_ms?)` — empty parens mean it takes nothing. */
  signature: string;
  params: Param[];
};

export type Binding = {
  id: number;
  name: string;
  kind: string;
  /** Prose for a person: `on 70%`. */
  state: string;
  /** The values behind that prose, so a control can start where the device is. */
  values: Record<string, unknown>;
  commands: Command[];
  /** State keys this device reports — what a rule can trigger on or test. */
  states: { key: string; type: string; title: string }[];
  /** Notifications it emits — a button press, rather than a value that changed. */
  events: { name: string; title: string }[];
  /** The contract as resolved for this device: how many keys a keypad has, what is printed
   *  on them, whether a bulb does colour. What button links and controls are built from. */
  capabilities?: Record<string, unknown>;
  room: string | null;
};

export type Device = {
  id: number;
  name: string;
  driver_id: string;
  properties: Record<string, unknown>;
  /** Own properties plus anything inherited from a bridge. */
  inherited: Record<string, unknown>;
  /** What this device still needs before it can work — the driver's own names for the
   *  properties nobody has filled in. Empty means finished; anything here is a device that
   *  was added without being set up. */
  missing: string[];
  parent: number | null;
  children: number[];
  /** The group this device is controlled as part of. Independent of `parent`, which is the
   *  bridge it is reached through — a Hue bulb usually has both. */
  group: number | null;
  /** Devices controlled as part of this one. Empty unless this *is* a group. */
  members: number[];
  is_group: boolean;
  bindings: Binding[];
};

/** A control connection a driver declares it needs — a relay, a contact, an IR emitter, a
 *  serial port — and the provider bindings that could satisfy it. `to` is the binding it is
 *  wired to now, null for a driver that cannot reach its hardware yet. */
export type ControlConn = {
  id: number;
  /** The provider proxy that satisfies it: `relay`, `contact`, `ir_out`, `serial_port`. */
  kind: string;
  name: string;
  required: boolean;
  to: number | null;
  options: { binding: number; name: string; device: number; device_name: string }[];
};

/** One AV endpoint on a device, and the cables into or out of it. A `provider` is an output,
 *  a `consumer` an input; `class` is what the cable is — HDMI, SPEAKER, DIGITAL_OPTICAL. */
export type SignalConn = {
  id: number;
  dir: "provider" | "consumer";
  class: string;
  name: string;
  links: { device: number; connection: number; device_name: string; name: string }[];
  options: { device: number; connection: number; device_name: string; name: string }[];
};

/** One cable, provider end first — the direction the signal travels. */
export type SignalEnds = {
  from_device: number; from_connection: number;
  to_device: number; to_connection: number;
};

/** What one device declares it can be wired to, without the options and links `ControlConn`
 *  and `SignalConn` carry — the graph works those out for itself from every device at once. */
export type DeviceWiring = {
  device: number;
  control: { id: number; kind: string; name: string; required: boolean }[];
  signal: { id: number; dir: "provider" | "consumer"; class: string; name: string }[];
};

/** A control connection joined to a provider binding somewhere else in the house. */
export type ControlLink = { device: number; control: number; to: number };

export type Room = {
  id: number;
  key: string;
  title: string;
  /** A chosen icon. Empty or absent means the tree reads it off the name. */
  icon?: string;
  floor: string;
  aliases: string[];
  description: string;
  notes: string[];
  bindings: number[];
};

export type Driver = {
  driver_id: string;
  name: string;
  manufacturer: string;
  version: string;
  runtime: string;
  proxies: string[];
  origin: string;
  /** Driver id of the bridge this driver's devices live behind, if any. */
  parent: string | null;
  devices: number;
  readme: string | null;
};

export type Automation = {
  id: number;
  name: string;
  enabled: boolean;
  summary: string;
  runs: number;
  last_run: string | null;
  created_by: string;
  /** The rule as stored. Reopening one in the editor loads this, not a rendering of it. */
  doc: Doc;
};

/** A rule the household already follows by hand, noticed in the history of the house.
 *
 *  `doc` is the compiled rule, and it is here for a reason: the point of one automation format
 *  is that you can open what the miner wrote in the same editor as anything else and change it
 *  before agreeing to it. A suggestion you can only accept or refuse is a black box. */
export type Suggestion = {
  id: number;
  /** Which detector found it, so a surprising suggestion can be understood. */
  kind: string;
  /** The rule in words — what gets read out loud. */
  summary: string;
  /** Why it is being offered: "9 times out of 11". The sentence that makes it credible. */
  evidence: string;
  support: number;
  days: number;
  /** Precision as a percentage, already rounded. */
  confidence: number;
  doc: Doc;
  /** `approved` or `amended` — nothing else reaches this list. */
  review?: string;
  /** Why the reviewer said so, and what about this house decided it. */
  review_notes?: string;
  /** The sentence the house will say when it raises this out loud. */
  spoken?: string;
};

/** A routine the miner found that nothing has reviewed yet.
 *
 *  Not offered to anybody in this state. Shown in the configurator so an installer can see the
 *  queue rather than wondering why a house that has been watched for a month is silent — and so a
 *  controller with no reviewer configured is visibly stuck rather than invisibly idle. */
export type Unreviewed = {
  id: number;
  kind: string;
  rule: string;
  evidence: string;
  support: number;
  days: number;
  confidence: number;
  doc: Doc;
};

/** A rule that keeps being reversed by hand. The honest answer to a suggestion that turned out
 *  to be wrong: not better mining, but noticing and offering to stop. */
export type Regret = {
  automation: number;
  name: string;
  fired: number;
  undone: number;
  note: string;
};

/** One screen of a driver's setup flow. The configurator renders these without knowing
 *  anything about the vendor — that is the whole point. */
export type PickRow = { value: string; cells: string[]; note: string };

export type SetupStep =
  | { step: "instruct"; title: string; body: string; continue_label: string }
  | { step: "form"; title: string; body: string; fields: SetupField[] }
  | { step: "pick"; title: string; body: string; columns: string[]; rows: PickRow[];
      field: string; manual: SetupField | null }
  | { step: "choose"; title: string; body: string; options: Candidate[]; multiple: boolean }
  | { step: "wait"; title: string; body: string; retry_ms: number }
  /** `rules` are automations the driver found already set up on the far side. Passed back to
   *  `/setup/adopt` untouched; core resolves them against what actually got adopted. */
  | { step: "done"; devices: Candidate[]; rules?: unknown[]; scenes?: unknown[] }
  | { step: "failed"; reason: string };

export type SetupField = {
  name: string;
  label: string;
  kind: string;
  help: string;
  default: unknown;
  options: string[];
  required: boolean;
};

export type Candidate = {
  label: string;
  kind: string;
  driver_id: string;
  properties: Record<string, unknown>;
  /** What the driver confirmed when it checked. Proof the device is really there. */
  verified: string;
  /** Where the system being set up says this lives — a Hue bridge knows its own rooms. A
   *  suggestion: core matches or creates it at adopt time, and it beats the batch dropdown. */
  room?: string;
};

export type Session = { id: number; driver_id: string; state: unknown; step: SetupStep };

export type Proxy = { name: string; title: string; category: string; commands: string[] };

/** A named arrangement — "Relax". `rooms` is the set it covers: one for an ordinary room,
 *  several for an open plan where the walls and the space disagree, empty for the whole house.
 *  Flat, with ids, the same way a room carries its bindings; the client joins them. */
export type Scene = {
  id: number;
  key: string;
  title: string;
  rooms: number[];
  steps: { binding: number; command: string; args: Record<string, unknown> }[];
};

export type Project = {
  rooms: Room[];
  scenes: Scene[];
  devices: Device[];
  drivers: Driver[];
  automations: Automation[];
  discoverable: { driver_id: string; name: string }[];
  proxies: Proxy[];
  /** Dev mode: the dummy drivers exist and their state can be set by hand. On in the
   *  container, off on a real controller. */
  dev: boolean;
};

/** A driver the catalog says would claim a device found on the network.
 *  Not [`Candidate`], which is a *device* a driver's setup flow offers. */
export type DriverCandidate = {
  driver_id: string;
  name: string;
  manufacturer: string;
  /** The build *this* controller can run, which is not always the newest published. */
  version: string;
  /** `owner/name` — the provenance behind the Certified badge, shown before anything is
   *  fetched rather than after. */
  repo: string;
  size: number;
};

/** Something on the network, and what could drive it. */
export type Sighting = {
  name: string;
  address: string;
  via: "mdns" | "ssdp" | "sddp";
  service: string;
  /** A driver already installed that claims this — nothing to fetch. */
  installed: string | null;
  candidates: DriverCandidate[];
  /** What the device announced about itself. Only SDDP says much; it is here so an unclaimed
   *  row is still useful, because these are the fields a match rule is written against. */
  announced?: Record<string, string>;
};

/** A driver in the search list — one this controller has, or one it could fetch. */
export type CatalogDriver = {
  driver_id: string;
  name: string;
  manufacturer: string;
  proxies: string[];
  version: string;
  parent: string | null;
  devices: number;
  /** `local` is installed and draggable; `remote` has to be fetched first. */
  where: "local" | "remote";
  origin?: string;
  repo?: string;
  size?: number;
};

/** What is inside a package someone dropped, so they can be told before it is installed. */
export type InspectedPackage = {
  ok?: boolean;
  name: string;
  version: string;
  manufacturer: string;
  size: number;
  drivers: {
    driver_id: string;
    name: string;
    proxies: string[];
    /** Already installed — this would replace it. Worth saying out loud. */
    replaces: boolean;
  }[];
};

/** An adapter: a whole foreign system — a Zigbee mesh, a Control4 project — behind a child
 *  process. Everything here is about the process and the systems it holds, because that is
 *  what nothing else in this app could see. */
export type Adapter = {
  driver_id: string;
  name: string;
  manufacturer: string;
  version: string;
  devices: number;
  coordinators: { id: number; name: string; children: number; offering: number }[];
  /** False with no coordinator is the resting state, not a fault — nothing spawns until
   *  there is a system to talk to. False *with* one is the fault. */
  running: boolean;
  /** The number that gives away a crash loop, which a snapshot otherwise hides. */
  restarts: number;
  dropped: number;
  /** Nodes reported and not yet adopted, across every coordinator. */
  offering: number;
  has_ui: boolean;
};

/** One device an adapter has found and nobody has adopted. */
export type AdapterNode = {
  driver: string;
  coordinator: number;
  node: string;
  name: string;
  kind: string;
  manufacturer: string;
  model: string;
  online: boolean;
  /** Where the far side says it lives. A suggestion; the room picker still wins. */
  room: string | null;
};

async function json<T>(path: string, init?: RequestInit): Promise<T> {
  const r = await fetch(path, init);
  if (!r.ok) throw new Error(`${path}: ${r.status}`);
  return r.json() as Promise<T>;
}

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

export const api = {
  project: () => json<Project>("/project"),

  /** Every command the assistant can issue also works from here — one gate, not two. */
  call: (name: string, args: unknown, room?: string) =>
    json<Record<string, unknown>>("/call", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ name, arguments: args, room }),
    }),

  /** What a room can be asked to do, and the scenes it could activate. Served rather than
   *  written down in the configurator — core owns the list. */
  roomCommands: () =>
    json<{
      commands: { name: string; title: string; args: string[] }[];
      scenes: { id: number; key: string; title: string; rooms: number[] }[];
    }>("/room/commands"),

  /** Save a rule. A `doc` carrying an id replaces that rule; without one it is new. */
  saveAutomation: (doc: Doc) =>
    json<{ ok?: boolean; automation?: number; error?: string }>("/automation", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(doc),
    }),

  adapters: () => json<{ adapters: Adapter[] }>("/adapters"),

  adapterNodes: () => json<{ nodes: AdapterNode[] }>("/adapter/nodes"),

  /** The driver's own settings page, as text. Fetched separately from the list because it is
   *  large and only the open one is ever shown. */
  adapterUi: (driver_id: string) =>
    json<{ html?: string; error?: string }>(
      `/adapter/ui?driver_id=${encodeURIComponent(driver_id)}`,
    ),

  /** Take offered nodes into the project. Omitting `nodes` takes everything that coordinator
   *  has, which is what importing a system somebody already commissioned means. */
  adapterAdopt: (coordinator: number, room?: string, nodes?: string[]) =>
    json<{ ok?: boolean; adopted?: number; error?: string }>("/adapter/adopt", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ coordinator, room, nodes }),
    }),

  installDriver: (path: string) =>
    json<Record<string, unknown>>("/drivers/install", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ path, origin: "sideloaded" }),
    }),

  removeDriver: (driver_id: string) =>
    json<Record<string, unknown>>("/drivers/remove", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ driver_id }),
    }),

  /** `icon` only when somebody picked one — left out, the room follows its name. */
  addRoom: (title: string, icon?: string) =>
    json<{ error?: string; id?: number }>("/room", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ title, icon }),
    }),

  setupStart: async (driver_id: string) => {
    const started = await json<{ job?: string; session?: Session; error?: string }>(
      "/setup/start",
      {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ driver_id }),
      },
    );
    if (started.error) return started;
    // A controller that answered directly is still answered directly.
    if (!started.job) return started;
    return awaitJob<Session>(started.job);
  },

  /** Browse what is behind a bridge that is already set up — no pairing needed. */
  setupBrowse: async (device: number) => {
    const started = await json<{ job?: string; session?: Session; error?: string }>(
      "/setup/start",
      {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ device }),
      },
    );
    if (started.error) return started;
    if (!started.job) return started;
    return awaitJob<Session>(started.job);
  },

  setupAdvance: async (session: Session, input: Record<string, unknown>) => {
    const started = await json<{ job?: string; session?: Session; error?: string }>(
      "/setup/advance",
      {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ session, input }),
      },
    );
    if (started.error) return started;
    if (!started.job) return started;
    return awaitJob<Session>(started.job);
  },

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
  ) =>
    json<{
      ok?: boolean;
      added?: { name: string; verified: string; room?: string }[];
      imported?: string[];
      scenes?: string[];
      problems?: string[];
      error?: string;
    }>("/setup/adopt", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ driver_id, devices, room, parent, rules, scenes }),
    }),

  /** Make a group out of devices that are already there. */
  addGroup: (name: string, members: number[]) =>
    json<{ ok?: boolean; group?: number; problems?: string[]; error?: string }>("/group", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ name, members }),
    }),

  /** Put one device in a group, or `null` to take it out. */
  setDeviceGroup: (device: number, group: number | null) =>
    json<{ ok?: boolean; error?: string }>("/device/group", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ device, group }),
    }),

  setDeviceRoom: (device: number, room: string) =>
    json<{ ok?: boolean; error?: string }>("/device/room", {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ device, room }),
    }),

  setParent: (device: number, parent: number) =>
    json<{ ok?: boolean; error?: string }>("/device/parent", {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ device, parent }),
    }),

  removeDevice: (device: number) =>
    json<{ ok?: boolean; error?: string }>("/device/remove", {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ device }),
    }),

  setProperty: (device: number, name: string, value: unknown) =>
    json<{ ok?: boolean; error?: string }>("/device/property", {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ device, name, value }),
    }),

  /** Put a dummy device where the hardware would be: trip a sensor, open a contact, set a
   *  temperature. Dev mode only, and only dummies — core refuses anything else. */
  setDummyState: (binding: number, key: string, value: unknown) =>
    json<{ ok?: boolean; fired?: number; error?: string }>("/dev/set", {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ binding, key, value }),
    }),

  renameDevice: (device: number, name: string) =>
    json<{ ok?: boolean; error?: string }>("/device/rename", {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ device, name }),
    }),

  updateRoom: (room: number, patch: Record<string, unknown>) =>
    json<{ ok?: boolean; error?: string }>("/room/update", {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ room, ...patch }),
    }),

  removeRoom: (room: number) =>
    json<{ ok?: boolean; error?: string }>("/room/remove", {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ room }),
    }),

  /** Keep how a space is set right now. One room, several for a grouping the walls do not
   *  agree with, or neither for the whole house.
   *
   *  Capture rather than a form, because the way anybody arrives at a scene is by getting the
   *  room right and then wanting to keep it. Naming one room of an open plan captures the whole
   *  space — the floorplan is asked which rooms have no wall between them. */
  captureScene: (title: string, room?: string, rooms?: string[]) =>
    json<{ ok?: boolean; scene?: number; error?: string }>("/scene/capture", {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ title, room, rooms }),
    }),

  activateScene: (scene: number) =>
    json<{ ok?: boolean; did?: string[]; problems?: string[]; error?: string }>("/scene/activate", {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ scene }),
    }),

  removeScene: (scene: number) =>
    json<{ ok?: boolean; error?: string }>("/scene/remove", {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ scene }),
    }),

  /** The whole house as one file: the project, plus the driver packages it needs.
   *
   *  Bytes, not text — it is a zip now. A project restored without its drivers is a list of
   *  devices nothing can talk to, and the registry's newest build is not always the build
   *  that was running. */
  exportProject: () => fetch("/export").then((r) => r.blob()),

  /** Accepts an archive or a bare project.json — every export before archives existed was
   *  one, and refusing to read your own backups is not an upgrade. */
  importProject: (file: File | Blob) =>
    json<{ ok?: boolean; error?: string; rooms?: number; devices?: number;
           problems?: string[]; installed?: string[] }>("/import", {
      method: "POST", headers: { "content-type": "application/octet-stream" }, body: file,
    }),

  /** What a `.junodrv` contains, without installing it. What the drop prompt reads. */
  inspectPackage: (file: File) =>
    json<InspectedPackage & { error?: string }>("/drivers/inspect", {
      method: "POST", headers: { "content-type": "application/octet-stream" }, body: file,
    }),

  /** Send a `.junodrv` over the wire. `installDriver` takes a path on the controller, which
   *  is only useful to someone with a shell on it. */
  uploadPackage: (file: File) =>
    json<{ ok?: boolean; installed?: string[]; file?: string; error?: string }>(
      "/drivers/upload", {
        method: "POST", headers: { "content-type": "application/octet-stream" }, body: file,
      }),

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
    json<{ ok?: boolean; error?: string }>("/connections/layout", {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ layout }),
    }),

  /** Join a control connection to a provider binding; `to: null` unplugs it. */
  wire: (device: number, control: number, to: number | null) =>
    json<{ ok?: boolean; error?: string }>("/device/wire", {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ device, control, to }),
    }),

  /** Draw or erase one cable. Provider end first, the way the signal travels. */
  signalLink: (link: SignalEnds, remove = false) =>
    json<{ ok?: boolean; error?: string }>("/device/signal", {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ ...link, remove }),
    }),

  /** Every driver that exists, installed or not, with `where` saying which. The merge is the
   *  controller's, so "installed" means what it means to the thing doing the installing. */
  catalog: (channel?: "stable" | "beta") =>
    json<{ drivers: CatalogDriver[] }>(
      `/catalog${channel === "beta" ? "?channel=beta" : ""}`),

  /** Whatever the last scan found, immediately. Never blocks on the network: a listen window
   *  is seconds long, so the controller scans in the background and this reads the result.
   *  `scanning` says one is in flight; `age_secs` how stale the answer is. */
  discover: (channel?: "stable" | "beta") =>
    json<{ found: Sighting[]; scanning: boolean; age_secs: number | null }>(
      `/discover${channel === "beta" ? "?channel=beta" : ""}`),

  /** Ask again now. Returns as soon as the scan is started, not when it finishes. */
  rescan: (channel?: "stable" | "beta") =>
    json<{ ok: boolean; scanning: boolean; started: boolean }>("/discover/scan", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ channel }),
    }),

  /** Fetch and load one driver the survey offered. Separate from looking, deliberately.
   *  Distinct from `installDriver`, which sideloads a file already on the controller. */
  installFromRegistry: (driver_id: string, channel?: "stable" | "beta") =>
    json<{ ok?: boolean; installed?: string[]; error?: string }>("/discover/install", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ driver_id, channel }),
    }),

  /** What the house has noticed, and how long it has been watching.
   *
   *  `events` and `observed_days` matter as much as the list: a new controller has nothing to
   *  suggest because nobody has lived in front of it yet, and a UI that cannot tell that from
   *  "no habits here" looks broken for the first fortnight. */
  suggestions: () =>
    json<{ suggestions: Suggestion[]; events: number; observed_days: number;
           window_days: number; error?: string }>("/suggestions"),

  /** Routines waiting for a review. Nothing here has been shown to the household. */
  unreviewed: () =>
    json<{ routines: Unreviewed[]; error?: string }>("/suggestions/unreviewed"),

  /** Look again now rather than waiting for the hour. */
  refreshSuggestions: () =>
    json<{ ok?: boolean; suggestions?: Suggestion[]; error?: string }>("/suggestions/refresh", {
      method: "POST", headers: { "content-type": "application/json" }, body: "{}",
    }),

  /** Turn a suggestion into a real rule. Re-validated on the way through, so one mined three
   *  weeks ago that names a device since removed fails here rather than installing broken. */
  acceptSuggestion: (suggestion: number) =>
    json<{ ok?: boolean; automation?: number; summary?: string; error?: string }>(
      "/suggestions/accept", {
        method: "POST", headers: { "content-type": "application/json" },
        body: JSON.stringify({ suggestion }),
      }),

  /** Turn one down. Without `snooze_days` it is never offered again — which is the property
   *  that decides whether this feature is welcome or a nuisance. */
  dismissSuggestion: (suggestion: number, snooze_days?: number) =>
    json<{ ok?: boolean; status?: string; error?: string }>("/suggestions/dismiss", {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ suggestion, snooze_days }),
    }),

  /** Where the house is, for the rules that are really about daylight. Answers with today's
   *  sunrise and sunset, because reading them back is how a mistyped longitude gets caught. */
  setPosition: (latitude: number, longitude: number) =>
    json<{ ok?: boolean; sunrise?: string; sunset?: string; error?: string }>("/position", {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ latitude, longitude }),
    }),

  automations: () => json<{ automations: Automation[]; regrets: Regret[] }>("/automations"),

  simulate: (device: number, sensor_id: string, detected: boolean) =>
    json<Record<string, unknown>>("/simulate", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ device, sensor_id, detected }),
    }),
};
