/** The shapes the controller answers with.
 *
 *  One file for every type the configurator reads off the wire, so a change to what core
 *  serves is a change in one place rather than a hunt through the panes that read it. The
 *  calls that fetch them are in `client.ts`.
 */

import type { Doc } from "../lib/doc";

/** One durable household identity from Core's `/people` surface. */
export type Person = {
  id: number;
  name: string;
  email: string;
  role: "owner" | "resident" | "guest";
  created: number;
  remote: "" | "active" | "revoked";
  remote_at: number;
};

/** One device paired with this controller: a phone with the Juno app on it, or a wall panel.
 *  `person` is null for a shared panel, which belongs to the house rather than to anybody. */
export type Peer = {
  fingerprint: string;
  pubkey: string;
  label: string;
  person: number | null;
  paired: number;
  last_seen: number;
};

/** A write-only household credential. The digits are deliberately absent from every read. */
export type AccessCode = {
  id: number;
  person: number;
  label: string;
  kind: "permanent" | "temporary" | "rotating";
  digits: 4 | 6;
  valid_from: number;
  valid_until: number;
  rotation_days: number;
  rotate_at: number;
  created: number;
  updated: number;
};

export type AccessCodeAssignment = {
  code: number;
  panel: number;
  desired: boolean;
  status: "pending" | "sent" | "unsupported" | "failed" | string;
  detail: string;
  applied_at: number;
  updated: number;
};

export type AccessCodePanel = {
  id: number;
  name: string;
  driver_id: string;
  can_program: boolean;
  detail: string;
};

export type AccessCodes = {
  codes: AccessCode[];
  assignments: AccessCodeAssignment[];
  panels: AccessCodePanel[];
  kinds: AccessCode["kind"][];
  error?: string;
};

/** The AI service state needed by the configurator's People page. */
export type ReSpeaker = {
  device: string;
  address: string;
  rate: number;
  channels: number;
  format: string;
  busy: boolean;
  mode: string;
  position?: VoicePosition;
};

/** Spatial reading from the Seeed array during one captured utterance. */
export type VoicePosition = {
  device: string;
  angleDegrees: number;
  angleConfidence: number;
  angleReference: string;
  speechEnergy: number;
  levelRms: number;
  levelDbfs: number | null;
  distanceMeters: number | null;
  distanceMethod: "calibration_required" | "calibrated_rms_inverse_distance_low_confidence" | string;
  samples: number;
};

export type AiHealth = {
  ok: boolean;
  service: string;
  speaker_model: boolean;
  speaker_detail: string;
  voices: string[];
  respeakers: ReSpeaker[];
};

/** Reasoning-service status. Credential presence is visible; the credential never is. */
export type ReasoningHealth = {
  ok: boolean;
  service: string;
  model_route: string;
  api_key_configured: boolean;
};

/** One argument, already narrowed to what this device accepts: a bulb's real kelvin range,
 *  a Roku's actual channels. Controls are built from these, so they cannot offer something
 *  the hardware will refuse. */
export type Param = {
  name: string;
  type: "bool" | "u8" | "u32" | "i32" | "f32" | "string" | "string_list" | "bytes" | "json";
  optional: boolean;
  min: number | null;
  max: number | null;
  values: string[];
  /** What to call each of `values`, where the value is not something to show anybody: a
   *  television's inputs are ids a project was wired against, and the person picking one is
   *  looking for HDMI 2, not 1002. Absent when the values already read as words. */
  titles?: string[];
  doc: string;
};

export type Command = {
  name: string;
  /** What a person calls it — "Set brightness" for `set_level`. From the proxy contract. */
  title: string;
  /** `set_level(level=0-100,ramp_ms?)` — empty parens mean it takes nothing. */
  signature: string;
  params: Param[];
  /** Driven by the house, never by a person at a screen — see `internal` on the proxy contract.
   *  A media service's `play` takes a JSON array of its own private player ids, which is
   *  something a room works out and nobody can type. Not drawn as a control. */
  internal?: boolean;
};

export type Binding = {
  id: number;
  name: string;
  kind: string;
  /** Every contract this one jack can present, `kind` included — for a combo port that is an
   *  IR emitter or a serial lead depending on what somebody plugged into it. Empty for a port
   *  that is only ever one thing, which is nearly all of them, so the control that switches it
   *  appears only where there is a switch to make.
   *
   *  Titled by the proxy contract rather than by the browser: `ir_out` title-cased here reads
   *  `Ir out`, and the contract already says `IR Output`. */
  alternates?: { type: string; title: string }[];
  /** Prose for a person: `on 70%`. */
  state: string;
  /** The values behind that prose, so a control can start where the device is. */
  values: Record<string, unknown>;
  commands: Command[];
  /** State keys this device reports — what a rule can trigger on or test. */
  states: { key: string; type: string; title: string }[];
  /** Notifications it emits — a button press, rather than a value that changed.
   *
   *  `params` is the same shape a command's is, because firing a press by hand needs the same
   *  schema pressing one does: which key, how far a dial turned. */
  events: { name: string; title: string; params: Param[] }[];
  /** The contract as resolved for this device: how many keys a keypad has, what is printed
   *  on them, whether a bulb does color. What button links and controls are built from. */
  capabilities?: Record<string, unknown>;
  /** Whether a declared video source reaches a room display. Null/absent on bindings that are
   *  not video sources; false is a wiring problem, not an unreachable device. */
  connected?: boolean | null;
  /** Ticked as somewhere voice and announcements may come out, and what happens to the media
   *  already playing there. Absent means not ticked — see `POST /binding/voice`. */
  voice_out?: "duck" | "pause" | null;
  /** Whether this screen's HDMI-CEC link is what drives its television, and the sentence to show
   *  when it is not. Only a `navigator` with a CEC link has one; absent on everything else.
   *
   *  Computed by core from what else is in the room, so a television adopted this afternoon
   *  changes the answer without anything having been written to the screen. */
  cec?: { in_use: boolean; why: string } | null;
  /** The last page this binding was asked to list.
   *
   *  Results come back as a notification rather than as an answer to the `browse` that asked
   *  for them, because a command cannot return anything. Null until something has asked. */
  results?: {
    items: { id: string; name: string; subtitle?: string; art?: string;
             playable?: boolean; container?: boolean }[] | null;
    total: number | null;
    searched: boolean;
  } | null;
  room: string | null;
};

export type Device = {
  id: number;
  name: string;
  driver_id: string;
  /** Persistent simulation (compatibility field name); no hardware is contacted. */
  dummy: boolean;
  /** This device is handled by a persistent simulator or a tagged test-session simulator. */
  simulated: boolean;
  /** Real driver whose contract shapes this persistent simulation. */
  simulated_from: string | null;
  /** Words and meaning authored for people and the assistant, never sent to the driver. */
  aliases: string[];
  description: string;
  notes: string[];
  facts: Record<string, unknown>;
  properties: Record<string, unknown>;
  /** The values a property is meant to be one of, where its driver named some. A property with
   *  no list is not in here — a Hue application key has no options and should not grow an empty
   *  dropdown. */
  property_options?: Record<string, string[]>;
  /** Own properties plus anything inherited from a bridge. */
  inherited: Record<string, unknown>;
  /** Whether the controller can reach it — a different question from what it is doing. False
   *  when a request to it failed at the transport, or when its driver says so itself (an
   *  adapter reports each Zigbee node's reachability). Absent from an older controller. */
  reachable?: boolean;
  /** The HTTP status a device answered with while refusing this controller — 401 or 403.
   *
   *  Distinct from `reachable`, and it has to be: the request reached the hardware and came
   *  back, so every other signal reads as health. What is wrong is the credential. */
  refused?: number | null;
  /** Values reported by Hue `effects_v2.status.effect_values` during the bridge startup scan. */
  hue_effects_v2?: string[];
  /** What this device still needs before it can work — the driver's own names for the
   *  properties nobody has filled in. Empty means finished; anything here is a device that
   *  was added without being set up. */
  missing: string[];
  /** Which of the driver's connections this unit is reached over, when the driver offers more
   *  than one and somebody has said. */
  connection?: number | null;
  /** Every way in the driver declares. More than one means the device was set up on one of
   *  them, and changing it changes which socket the controller opens. `patched` is a
   *  connection an installer wires to a port on another device rather than one core dials. */
  connections?: { id: number; kind: string; name: string; patched: boolean }[];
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

export type NativeGroupZone = {
  resource: string;
  name: string;
  members: string[];
  exact_match: boolean;
  controllable: boolean;
  juno_owned: boolean;
};

export type NativeGroupLink = {
  ownership: "external" | "juno";
  bridge_id: string;
  zone: string;
  grouped_light: string;
  name: string;
  valid: boolean;
};

export type NativeGroupStatus = {
  bridge_ready: boolean;
  linked: NativeGroupLink | null;
  zones: NativeGroupZone[];
  problem: string | null;
};

export type NativeGroupResponse = {
  ok?: boolean;
  supported?: boolean;
  disposition?: "unsupported" | "handled" | "queued" | "refused";
  status?: NativeGroupStatus;
  problem?: string | null;
  error?: string;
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
  /** Which binding in the room the picture ends at, and which the sound does. Inferred by core
   *  when a device is added and settable by hand; see `POST /room/endpoints`. */
  video_sink?: number | null;
  audio_sink?: number | null;
  /** Whether a spoken reply may wake this room's audio. Off means it comes out of the endpoint
   *  that heard it, and the room is left alone — see `POST /room/voice`. */
  voice_wake?: boolean;
  /** A chosen icon. Empty or absent means the tree reads it off the name. */
  icon?: string;
  /** Kept off the room lists in the apps people live with — webui, the OSD, mobile. Everywhere
   *  else, including this screen, a hidden room is an ordinary one. */
  hidden?: boolean;
  /** What the navigators draw for this room, in the order they draw it. `null` or absent is a
   *  room nobody has arranged, which draws everything it has. */
  tiles?: string[] | null;
  /** Which on-screen display draws this room, worked out from the wiring — the nearest screen
   *  that can reach it. Nothing to choose, so there is only the answer. `null` means no screen
   *  reaches this room at all, and there is nothing to arrange. */
  navigator?: number | null;
  floor: string;
  aliases: string[];
  labels: string[];
  description: string;
  notes: string[];
  learned: string[];
  facts: Record<string, unknown>;
  bindings: number[];
};

/** One device a routed signal passes through, and the cable it leaves that device on. `via` and
 *  `class` are absent at the sink, where the path ends. See `GET /room/sources`. */
export type PathHop = { device: string; via?: string; class?: string };

/** One source with a resolved, drivable path into a room — video, audio, or both. See
 *  `Runtime::room_source_paths`; `enabled` reflects `Room::hidden_sources` and is what
 *  `POST /room/sources` flips. */
export type SourceRoute = {
  binding: number;
  device: number;
  name: string;
  kind: "navigator" | "input" | "media_player";
  enabled: boolean;
  video?: PathHop[];
  audio?: PathHop[];
};

export type WorldPoint = { x: number; y: number };
export type WorldRect = { x: number; y: number; w: number; h: number };
export type WorldOpening = {
  id: string; kind: "door" | "window" | "archway"; at: number; width: number;
  style: string; height: number; sill_height: number; swing: string; flip_side: boolean;
  contact_binding?: number;
};
export type WorldBoundary = {
  id: string; start: WorldPoint; end: WorldPoint;
  kind: "wall" | "half_wall" | "open"; height: number; thickness: number;
  curve?: WorldPoint; color: string; texture: string; interior_color: string;
  interior_texture: string; exterior_color: string; exterior_texture: string;
  openings: WorldOpening[];
};
export type WorldSpace = {
  id: string; name: string; room_id?: number; points: WorldPoint[]; color: string;
  floor_texture: string; category: string; label_offset?: WorldPoint;
};
export type WorldConnector = {
  id: string; kind: "stairs" | "void" | "double_height"; rect: WorldRect; to_floor?: string;
  to_connector?: string;
  heading_deg: number; riser_count: number; direction: string; style: string;
};
export type WorldFurniture = {
  id: string; kind: string; x: number; y: number; width: number; depth: number;
  height: number; heading_deg: number; color: string; material: string; locked: boolean;
};
export type WorldColumn = {
  id: string; x: number; y: number; shape: string; diameter: number; height: number;
  heading_deg: number; color: string;
};
export type WorldGuide = { id: string; orientation: string; position: number };
export type WorldMeasurement = { id: string; start: WorldPoint; end: WorldPoint };
export type WorldAnnotation = { id: string; start: WorldPoint; end: WorldPoint; label: string; offset: number };
export type WorldTextAnnotation = {
  id: string; x: number; y: number; text: string; font_size: number; color: string; heading_deg: number;
};
export type WorldEntourage = {
  id: string; def_id: string; x: number; y: number; width: number; heading_deg: number;
  opacity: number; locked: boolean;
};
export type WorldEntourageDef = { id: string; name: string; data_url: string; aspect: number };
export type WorldBackground = {
  data_url: string; position: WorldPoint; scale: number; opacity: number; heading_deg: number; locked: boolean;
};
export type WorldElementGroup = { id: string; element_ids: string[] };
export type WorldFloor = {
  id: string; name: string; elevation: number; width: number; depth: number;
  origin: WorldPoint; heading_deg: number;
  ceiling_height: number; spaces: WorldSpace[]; boundaries: WorldBoundary[];
  connectors: WorldConnector[]; furniture: WorldFurniture[]; columns: WorldColumn[];
  guides: WorldGuide[]; measurements: WorldMeasurement[]; annotations: WorldAnnotation[];
  text_annotations: WorldTextAnnotation[]; entourage: WorldEntourage[];
  background?: WorldBackground; groups: WorldElementGroup[];
};
export type WorldCoverage = {
  kind: "omni" | "cone"; range: number; beam_deg: number;
};
export type DevicePose = {
  floor_id: string; additional_floor_ids?: string[]; x: number; y: number;
  mount: "unspecified" | "ceiling" | "wall" | "floor_lamp" | "tabletop" | "freestanding";
  height: number; heading_deg: number; coverage: WorldCoverage;
};
/** Fixed ReSpeaker location. `usb_heading_deg` points from the array center toward its USB/notched
 * edge, which is the hardware's zero-degree voice-beam reference. */
export type MicrophonePose = {
  floor_id: string; x: number; y: number; height: number; usb_heading_deg: number;
};
export type WorldModel = {
  version: number; north_bearing_deg: number; floors: WorldFloor[]; placements: Record<string, DevicePose>;
  microphones: Record<string, MicrophonePose>;
  entourage_defs: WorldEntourageDef[];
};
export type LogEntry = {
  at: number; device?: number; level: string; message: string;
  /** Which driver said it, where one did. Present without a `device` for anything a driver
   *  says on its own account — an adapter's stderr, a package that would not load. */
  driver?: string;
  /** The controller module it came from, `junod::discovery::mdns`. The same string `JUNO_LOG`
   *  filters on, which is why it is worth showing. */
  target: string;
};

/** One thing the house did, out of its durable history — a different question from a `LogEntry`,
 *  which is what the controller observed while doing it.
 *
 *  `binding` and `room` are each null on the rows that are not about one: a state change names a
 *  binding, a room resolving its source names a room, a rule firing names neither. `subject` is
 *  what to call whichever it was, resolved by core. */
export type HistoryRow = {
  at: number;
  /** `state` a value moved | `event` something happened | `fired` a rule ran | `room` a room
   *  resolved what it was on. */
  kind: string;
  key: string | null;
  value: unknown;
  /** `person` | `automation` | `device`, where it was recorded. Null on rows written before the
   *  provenance columns existed. */
  cause: string | null;
  actor: number | null;
  binding: number | null;
  room: number | null;
  /** Which room it happened in, on every row rather than only the rows that are *about* a room:
   *  a light's row names no room, but the light is in one. Empty for whatever belongs to no room
   *  — a bridge in a cupboard, a rule about the whole house. */
  room_name: string;
  subject: string;
};

/** One driver's logging, as the Logs page sets it. `adjustable` is the driver's manifest
 *  having declared a `log_level` at all; the rest are shown but left alone. */
export type DriverLogLevel = {
  driver_id: string; name: string; level: string;
  adjustable: boolean; chosen: boolean; devices: number;
};

/** Something the house wants to say to somebody. `device` is who it is about, when there is
 *  one — for `device_added` that is the hub the new hardware turned up on, which is what
 *  browsing it for what is new takes. */
export type Notification = {
  id: number; at: number; kind: string; device?: number;
  title: string; body: string; seen: boolean;
};

/** One tool result from the separate Juno AI service.  Core still executes and validates the
 * command; this shape is only what the command tester needs to render its outcome. */
export type AiToolCall = {
  name: string;
  arguments: Record<string, unknown>;
  result: Record<string, unknown>;
  /** Core execution wall time. Absent on receipts retained before timing was recorded. */
  seconds?: number;
  /** Internal supporting reads/actions are visible in an audit trace but not user-facing work. */
  internal?: boolean;
};

export type AiSystemField = {
  name: string;
  description: string;
  source: string;
  value: string;
};

export type AiSystemTool = {
  name: string;
  mode: "read" | "write";
  enabled: boolean;
  description: string;
  parameters: Record<string, unknown>;
  default_description: string;
  default_parameters: Record<string, unknown>;
  customized: boolean;
};

export type AiSystemDocument = {
  scope: "room" | "house";
  template: string;
  default_template: string;
  customized: boolean;
  active_prompt: string;
  fields: AiSystemField[];
  tools: AiSystemTool[];
  updated_at: number;
  error?: string;
};

export type AiTurn = {
  reply: string;
  room: string | null;
  tool_calls: AiToolCall[];
  seconds: number;
  /** Older running AI servers omit this; current cascade servers identify the winning tier. */
  route?: "nlp" | "small" | "large" | string;
  timing?: { parse?: number; small?: number; large?: number; review?: number; rounds?: number };
  /** Observable routing diagnostics. These explain which execution path was selected without
   * exposing or pretending to expose a model's private chain-of-thought. */
  tier?: string;
  escalated?: boolean;
  escalation_reason?: string;
  completion_review?: AiCompletionReview;
};

export type AiCompletionReview = {
  checked: boolean;
  complete: boolean | null;
  missing?: string;
  reason?: string;
  seconds?: number;
};

/** A full Core-retained transcript. Unlike prompt history this management shape is not truncated;
 * it lets the Logs viewer audit any client conversation and the command tester import it. */
export type AiConversationTurn = {
  at: number;
  said: string;
  reply: string;
  room?: string;
  person?: string;
  surface?: string;
  tool_calls?: AiToolCall[];
  /** Observable processing diagnostics. Older retained turns legitimately omit these fields. */
  seconds?: number;
  route?: "nlp" | "small" | "large" | string;
  tier?: string;
  escalated?: boolean;
  escalation_reason?: string;
  timing?: { parse?: number; small?: number; large?: number; review?: number; rounds?: number };
  completion_review?: AiCompletionReview;
};

export type AiConversation = {
  id: string;
  created_at: number;
  updated_at: number;
  turns: AiConversationTurn[];
  references: { kind: string; object_id: string; name: string; action: string;
    room?: string; said?: string; updated_at: number }[];
};

export type ContextGraphNode = {
  id: string;
  kind: string;
  attributes?: Record<string, unknown>;
};

export type ContextGraph = {
  schema: "juno.context_graph.v1" | string;
  nodes: ContextGraphNode[];
  edges: { from: string; relation: "CONTAINS" | "CONNECTS" | "ABOUT" | string; to: string }[];
};

/** One binding in Core's live/simulated dashboard snapshot. The AI test runner compares the
 * raw state, not the prose summary, so an unchanged expectation can catch subtle level changes. */
export type HouseSnapshotDevice = {
  id: number;
  device: number;
  name: string;
  kind: string;
  state: string;
  active: boolean;
  dummy: boolean;
  raw: Record<string, unknown> | null;
  is_group?: boolean;
  group?: number | null;
  members?: number[];
};

/** One media player a room could use. Not the same list as the devices *in* the room: on a
 *  distributed-video house the players live in a rack and reach the room through the wiring. */
export type HouseSnapshotPlayer = {
  binding: number;
  name: string;
  device: number;
  here: boolean;
  signal: "video" | "audio" | null;
  busy: boolean;
  /** The one the room is currently on. At most one is, and none is until somebody asks. */
  feeding: boolean;
  app: string | null;
  app_count?: number;
};

export type HouseSnapshot = {
  rooms: {
    id: number;
    key: string;
    title: string;
    aliases: string[];
    video_sink?: number | null;
    state?: Record<string, unknown>;
    devices: HouseSnapshotDevice[];
    /** What the room is offering to watch — its shelf, or everything its players can reach. */
    apps?: {
      name: string;
      slug: string | null;
      /** Where to get its picture, as a path on the controller — resolve it against the API
       *  base. Both sources already decided by core: the catalog's artwork for the service, and
       *  a box's own where the catalog has none. Empty where there is no picture to be had. */
      icon?: string;
      available: boolean;
    }[];
    players?: HouseSnapshotPlayer[];
    /** What the room can be switched to — its boxes *and* the house's own screen, which is not
     *  a player and would otherwise be missing from the only list somebody chooses from. */
    inputs?: {
      binding: number;
      device: number;
      name: string;
      kind: string;
      here: boolean;
      busy: boolean;
      /** What the room is on now, and where a d-pad press is going. */
      current: boolean;
      app: string | null;
    }[];
  }[];
  testing_mode: boolean;
};

export type AiTestScenarioRevision = {
  ok?: boolean;
  scenario?: Record<string, unknown>;
  summary?: string;
  route?: string;
  seconds?: number;
  error?: string;
};
export type AiTestScenarioGeneration = {
  ok?: boolean;
  title?: string;
  purpose?: string;
  complexity?: number;
  setup?: { room: string; state: "on" | "off"; level?: number }[];
  expected?: Record<string, unknown>[];
  route?: string;
  seconds?: number;
  error?: string;
};
export type SpatialPreview = {
  ok?: boolean; observed_spaces: string[]; illuminated_spaces: string[];
  findings: { level: "warning" | "info"; binding?: number; spaces?: string[]; message: string }[];
  simulation?: AutomationSimulation;
  error?: string;
};

export type AutomationSimulationStep = {
  order: number; phase: "trigger" | "condition" | "action"; status: string;
  summary: string; binding?: number | null; name?: string; kind?: string;
  room?: string | null; target_kind?: "device" | "group" | "room" | string;
  floor?: string | null; floors?: string[]; space?: string | null; command?: string;
  args?: Record<string, unknown>; state?: Record<string, unknown>; before?: Record<string, unknown>;
  level_before?: number | null; level_after?: number | null; effective_range_m?: number | null;
  reaches?: string[];
  /** Physical effects contained by one logical group action. */
  effects?: AutomationSimulationEffect[];
};
export type AutomationSimulationEffect = {
  binding: number; name?: string; kind?: string; room?: string | null;
  floor?: string | null; floors?: string[]; space?: string | null;
  command?: string; level_before?: number | null; level_after?: number | null;
  effective_range_m?: number | null; reaches?: string[];
};
export type AutomationSimulation = {
  name: string; condition_status: boolean | null; steps: AutomationSimulationStep[]; affected_floors: string[];
};

/** What a rule would have done against the recorded household timeline. The counts are a
 *  preflight, not a simulated promise: actions are never fed back into the history replay. */
export type AutomationBacktest = {
  fired: number; days: number; while_playing: number; small_hours: number; redundant: number;
  observed_days: number; self_affecting: boolean; summary: string;
};

/** One consistent no-change rule preflight. `ok` is runtime validity; warnings are visible,
 *  advisory decisions such as thin history, a conflict, or physical coverage uncertainty. */
export type AutomationVerification = {
  ok: boolean; status: "verified" | "advisory" | "invalid";
  problems: string[]; warnings: string[]; conflicts: string[];
  backtest: AutomationBacktest | null; spatial: SpatialPreview;
};

/** An append-only automation lifecycle record, newest first. */
export type AutomationAudit = {
  id: number; at: number; phase: string; source: string; automation: number | null;
  suggestion: number | null; name: string; outcome: string; detail: Record<string, unknown> | null;
};

/** What a controller should do about a build that is not the one it is running.
 *
 *  Core's `catalog::Update`, verbatim. The rule is semver and it is decided there, once: the
 *  check that runs at start installs what it may, and this page badges the same answer. A
 *  second reading of "is this an update" here would be an update installing itself under a
 *  house the page told nothing about.
 */
export type DriverUpdate =
  /** Running what the catalog offers — or unable to tell, which calls for the same nothing. */
  | { kind: "current" }
  /** Same major: a drop-in, and the controller takes it on its own at the next start. */
  | { kind: "automatic"; version: string }
  /** A new major. The author is saying something does not carry over, so it waits. */
  | { kind: "manual"; version: string; why: string }
  /** Newer, and this controller is too old to run it. */
  | { kind: "blocked"; version: string; needs_core: string };

/** One build of one driver, as the catalog holds it. */
export type DriverRelease = {
  version: string;
  commit: string;
  size: number;
  /** What changed, as Markdown. Always empty on beta — a rolling build of `main` has no
   *  released version for a changelog section to be about. */
  notes: string;
  needs_core: string;
  runs_on: boolean;
  installed: boolean;
  update: DriverUpdate | null;
};

export type DriverVersions = {
  driver_id: string;
  channel: string;
  installed: { version: string; commit: string };
  pinned: string;
  releases: DriverRelease[];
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
  /** What a catalog calls the product this driver leads — see `CatalogDriver.product`. */
  product?: string;
  /** What that product is, as a device class — see `CatalogDriver.kind`. */
  kind?: string;
  /** Another way into the same hardware — see `CatalogDriver.variant_of`. Read when adding:
   *  a product with more than one way in may be a question, not a default. */
  variant_of?: string;
  /** Every way into this driver's hardware, in the order its manifest declares them. More
   *  than one is a device somebody has to choose a connection for. `patched` means an
   *  installer wires it to a port on another device; the rest core opens itself. */
  connections?: { id: number; kind: string; name: string; patched: boolean }[];
  devices: number;
  readme: string | null;
  /** The driver repository's commit this build came from, when it is known. Empty for a
   *  sideload or a hand-built package — and then whether it is current is unanswerable. */
  commit?: string;
  /** What the catalog is currently offering for it. Empty when the registry was unreachable. */
  latest_commit?: string;
  /** The newest version published, runnable or not. */
  latest_version?: string;
  /** What should happen about the difference, decided by core — see `DriverUpdate`. Absent
   *  when the registry could not be reached, which is not the same as "current". */
  update?: DriverUpdate;
  /** The version this driver is held at by hand, if any. What a rollback leaves behind: a
   *  pinned driver is not moved by the automatic update at start. */
  pinned?: string;
  /** The `.junodrv` it came out of, by file name — the same string for every driver in it.
   *  A package is a product line and can only be installed or removed whole. */
  package?: string;
  /** The GitHub repository it follows, `owner/name`, when it came from a link — see
   *  `GitHubState`. Its updates come from that repository's releases, not the registry. */
  github?: string;
};

/** What this controller follows on GitHub — `GET /github`. */
export type GitHubState = {
  /** The topic an account link looks for on a repository. */
  topic: string;
  links: GitHubLink[];
  /** Driver id → the repository and package it follows. */
  installed: Record<string, { repo: string; package: string }>;
};

export type GitHubLink = {
  owner: string;
  /** One repository; absent, every repository of the account carrying the topic. */
  repo?: string | null;
  beta: boolean;
  /** Install what is found without asking. */
  auto: boolean;
  /** Whether a token is kept for this account. The token itself is never sent back. */
  token: boolean;
};

/** A repository a link found, with the newest build of each package in it. */
export type GitHubRepo = {
  full_name: string;
  description: string;
  private: boolean;
  error?: string;
  packages: {
    package: string;
    /** Absent when nothing is published on this link's channel. */
    version?: string | null;
    size?: number | null;
    /** Driver ids installed from it. Empty: not installed. */
    installed: string[];
    /** Removed by somebody, so not reinstalled on its own. */
    declined: boolean;
  }[];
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
  /** What this would have done against the actual recent house timeline. */
  replay?: AutomationBacktest;
};

/** Result of the dedicated post-installation reasoning pass. Candidates have already gone
 * through Core's no-change verifier, but remain suggestions until an installer accepts them. */
export type InitialAutomationSetup = {
  ok?: boolean;
  proposals?: Array<Suggestion & { verification?: AutomationVerification }>;
  rejected?: Array<{ index: number; name?: string; error: string }>;
  rounds?: number;
  seconds?: number;
  route?: "small" | "large";
  error?: string;
  detail?: string;
};

/** A staged suggestion after either an installer edit or a read-only AI revision pass. */
export type SuggestionRevision = {
  ok?: boolean;
  suggestion?: Suggestion;
  verification?: AutomationVerification;
  change?: string;
  rounds?: number;
  seconds?: number;
  route?: "small" | "large" | string;
  error?: string;
  detail?: string;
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
export type SceneStep = {
  binding: number;
  command: string;
  args: Record<string, unknown>;
};

export type Scene = {
  id: number;
  key: string;
  title: string;
  rooms: number[];
  steps: SceneStep[];
  authority: "juno" | "borrowed";
  borrowed?: {
    controller: number;
    resource: string;
    dynamic_palette: boolean;
  } | null;
  animation: {
    enabled: boolean;
    palette: { x: number; y: number; brightness?: number }[];
    speed?: number;
    auto_dynamic: boolean;
    effects: { binding: number; effect: string }[];
  };
};

export type Project = {
  /** Whole-house identity, clock, location and operational summary. */
  house: HouseSettings;
  /** Physical adapters are stopped and every configured binding is simulated temporarily. */
  testing_mode: boolean;
  memory_count: number;
  rooms: Room[];
  scenes: Scene[];
  devices: Device[];
  drivers: Driver[];
  automations: Automation[];
  discoverable: { driver_id: string; name: string }[];
  proxies: Proxy[];
  /** Compatibility flag for older configurators; simulated drivers are no longer advertised. */
  dev: boolean;
};

export type HouseSettings = {
  ok?: boolean;
  name: string;
  description: string;
  address: string;
  timezone: string;
  timezone_configured: boolean;
  position: { latitude: number; longitude: number } | null;
  local_time: string;
  sunrise: string | null;
  sunset: string | null;
  testing_mode: boolean;
  counts: { rooms: number; devices: number; automations: number; scenes: number; memories: number };
};

export type MemorySubject =
  | { kind: "house" }
  | { kind: "room"; id: number }
  | { kind: "device"; id: number }
  | { kind: "scene"; id: number }
  | { kind: "person"; id: string };

export type MemoryApplicability = {
  tool: string; command?: string; field?: string; dayparts?: string[];
  time_range?: [string, string];
};

export type MemoryEvidence = {
  at: number; surface: string; person?: string; room?: string; session_id?: string;
  messages: { role: "user" | "assistant"; content: string }[];
};

export type WorkingMemory = {
  id: number; scope: "household" | "person"; person?: string;
  subject: MemorySubject; kind: "fact" | "preference"; key: string; value: unknown;
  summary: string; applies_to: MemoryApplicability[];
  source: "explicit" | "inferred" | "manual"; created_at: number; updated_at: number;
  evidence: MemoryEvidence[];
};

export type AddressMatch = {
  address: string;
  latitude: number;
  longitude: number;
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
  /** How it was found. `bridge` is the second stage — not heard on the network at all, but
   *  reported by a driver that can see behind its own hub. A bulb paired in the Hue app has no
   *  network of its own and will never announce itself; its bridge is the only thing that
   *  knows. Same list, because "a new light appeared" is one thought either way. */
  via: "mdns" | "ssdp" | "sddp" | "probe" | "udp" | "bridge";
  service: string;
  /** The advertised port, where the announcement carried one. */
  port?: number;
  /** A driver already installed that claims this — nothing to fetch. */
  installed: string | null;
  /** Something browses for the service type this answered to.
   *
   *  False means the mDNS meta-query turned it up and no driver anywhere asked about it — a
   *  laptop on `_raop._tcp`, a phone on `_remotepairing._tcp`. Kept in the survey rather than
   *  dropped, because a device answering on two types may be claimed on only one of them, and
   *  the two arrive in different listen windows. Absent from an older controller. */
  browsed?: boolean;
  /** What this would be, as a device class — of whichever driver the row would use. Resolved
   *  by core, because only core holds the manifests: a page can see a driver id and not that
   *  the thing behind it is a television. Empty when nothing claims it. */
  kind?: string;
  candidates: DriverCandidate[];
  /** What the device announced about itself: an SDDP announcement's fields, or an mDNS TXT.
   *  Here so an unclaimed row is still useful, because these are the fields a match rule is
   *  written against — including a `{ service, txt = { … } }` mDNS rule. */
  announced?: Record<string, string>;
  /** The device that reported this, when a driver did rather than the network. Its presence is
   *  what says this row is adopted directly instead of by opening a setup flow — the driver
   *  already found it, so there is nothing left to ask. */
  reported_by?: number;
  /** The mesh node this row is, when it is one. */
  node?: string;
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
  /** Whether this is core's own plumbing rather than something somebody adds. Absent means
   *  decide from `runtime` — shipping inside core says how a driver arrives, not what it is.
   *  See `DriverDecl::internal`. */
  internal?: boolean | null;
  /** `local` is installed and draggable; `remote` has to be fetched first. */
  where: "local" | "remote";
  origin?: string;
  repo?: string;
  size?: number;
  /** What a catalog calls the whole product this driver leads, when that is not its own name.
   *  A Hue package leads with a driver called `Philips Hue Bridge`; the product is Philips
   *  Hue. Absent means the driver's name is the product's. */
  product?: string;
  /** What the product *is*, as a device class — the proxy the shelf should draw it as.
   *  Resolved by core: what the manifest declared, else the proxy the driver leads with. Not
   *  the same as `proxies[0]` for a hub, which is the whole reason it is sent. */
  kind?: string;
  /** What `kind` is called — the proxy contract's own `title`. The shelf's name. */
  title?: string;
  /** Which family of shelves `kind` belongs to — the proxy contract's own `category`. Sent
   *  rather than worked out here, because the contracts are core's and a new proxy must not
   *  need a change in the browser to be filed somewhere. Orders the shelves; the shelf itself
   *  is the kind, because a television and a streamer are not one shelf. */
  group?: string;
  /** Another way into the same hardware: this driver reaches what `variant_of` reaches, over
   *  a different wire. One product, not two rows. */
  variant_of?: string;
  /** The connections this driver declares, by kind — `["mqtt"]`, `["ir_out"]`,
   *  `["tcp", "mqtt"]`. What tells one variant from another; see `connectedDifferently`. */
  connections?: string[];
  /** How core runs it. `builtin` is core's own — a light group, the voice endpoint — which
   *  is not something anybody adds to a house from a catalog. */
  runtime?: string;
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
  coordinators: {
    id: number;
    name: string;
    children: number;
    offering: number;
    /** Radio-level health and phase, distinct from the adapter process being alive. */
    online: boolean | null;
    detail: string | null;
  }[];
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
/** Something a driver can be asked to do that no proxy contract covers.
 *
 *  Mirrors `ActionDecl` in core. These are deliberately not commands: "open the mesh for 60
 *  seconds" and "hold presence for 30 seconds" belong to a particular driver, not to the
 *  `bridge` or `sensor` class, and a contract that grew them would be promising them of every
 *  device in the class.
 */
export type DriverAction = {
  name: string;
  label: string;
  description: string;
  /** Ask first. Set for anything that changes the world rather than reading it. */
  confirm: boolean;
  /** Ask *and* make it look dangerous — losing a device off the mesh, say. */
  danger: boolean;
  arg: DriverActionArg[];
};

export type DriverActionArg = {
  name: string;
  label: string;
  /** Shown on hover, so the label can stay short enough to sit in a row of controls. */
  tooltip: string;
  /** `number`, `string`, `bool`, or a string with `values` filled in for a choice. */
  type: string;
  min: number | null;
  max: number | null;
  default: unknown;
  required: boolean;
  /** A fixed set to pick from. Empty means free entry. */
  values: string[];
};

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

/* ------------------------------------------------------------------ the drawing */

/**
 * The floorplan, field for field off `core/src/floorplan.rs`.
 *
 * Everything below is meters. Feet and centimeters are a display concern that never reaches the
 * wire — see `lib/units.ts`.
 *
 * `PlanRoom` is the only type in that Rust file carrying `#[serde(rename_all = "camelCase")]`,
 * which is why `roomId` is the one name here spelled differently from the field it stands for.
 * Everything else serializes verbatim and happens to be one word each. Getting a key wrong is
 * not a type error on this side and does not fail quietly either: core deserializes the whole
 * document or refuses it, so one wrong spelling means every save comes back "that is not a
 * floorplan" and no drawing is ever stored.
 *
 * The optional fields are optional because core leaves them out when they hold their default —
 * `skip_serializing_if`, so that a plan drawn before the field existed round-trips byte for
 * byte. They arrive absent, not null.
 */
export type PlanShape = "rect" | "l" | "u" | "t";

/** How wide the eye is. `omni` ignores the heading — a ceiling lamp and a thermometer do not
 *  care which way they are turned. */
export type CoverageKind = "omni" | "cone";

/**
 * What a device can see, or light, from where it stands.
 *
 * Advisory and deliberately crude: a radius, and for anything pointed the angle it is pointed
 * through. Not a lux calculation and it knows nothing about the wall in the way — core reads
 * that off the openings, which is what makes a 6 m sensor a different thing in a bedroom than
 * in an open plan.
 */
export type Coverage = {
  kind: CoverageKind;
  /** Meters from where the device stands. */
  range: number;
  /** How wide the cone is, in degrees. Ignored by `omni`. */
  beam_deg: number;
};

/**
 * Where a device stands, how high, which way it faces and what it reaches.
 *
 * One entry and not a point here with a pose in a map beside it — two records of where a device
 * is are two answers that drift the first time one is edited. Everything past `x`/`y` is left
 * out by core when it is unset, so a dot nobody has posed is the `{x, y}` it always was.
 */
export type Pose = PlanPoint & {
  /** Meters above this floor. Absent or zero means nobody has said, which is not "on the floor". */
  height?: number;
  /** Degrees clockwise from the page's x axis, 0–360. Only read for a cone. */
  heading_deg?: number;
  /** Absent means nobody has modelled it — a different answer from a range of zero. */
  coverage?: Coverage;
};

/**
 * What is in a wall. Four, not two.
 *
 * An `archway` is a doorway with no door in it and a `halfwall` stops at waist height; both are
 * permanently open, and core's `is_open()` turns on exactly that to decide which rooms are one
 * space. Drawing a kitchen that flows into a living room as two rooms joined by a `door` says
 * something false about the house, and what it goes on to decide is what a captured scene keeps
 * and what "here" means to a voice command.
 */
export type OpeningKind = "door" | "window" | "archway" | "halfwall";
/** A flight, a hole in the floor, or a thing standing on it. All three are a box drawn over a
 *  floor rather than a floor of its own, which is why furniture is a third kind here and not a
 *  list of its own on `Storey`. */
export type PlanItemKind = "stairs" | "void" | "furniture";
/** Which way a wall runs. A door in a north wall is horizontal. */
export type Along = "h" | "v";
export type Going = "up" | "down";
/** A straight run, or a quarter turn at a landing. */
export type StairShape = "straight" | "l";
/** Which way a flight turns at its landing, facing the way you are walking. */
export type Handed = "right" | "left";

export type PlanPoint = { x: number; y: number };
export type PlanRect = { x: number; y: number; w: number; h: number };

/**
 * The bite out of a shape's box, as a fraction of it. Meaningless for a rectangle — but core
 * validates it into 0.1–0.9 for every room including a plain rect, so a rectangle still has to
 * carry one. See `DEFAULT_CUT` in `lib/plan.ts`.
 */
export type PlanCut = { w: number; h: number };

export type PlanOpening = {
  id: string;
  kind: OpeningKind;
  /** The mid-point of the opening, in meters. */
  x: number;
  y: number;
  /** How wide, measured along the wall. */
  width: number;
  along: Along;
  /** How high the sill stands. Only a half wall may have one — core refuses a height on
   *  anything else — and zero means "whatever the drawing uses by default". */
  height?: number;
};

export type PlanRoom = {
  id: string;
  name: string;
  shape: PlanShape;
  x: number;
  y: number;
  /** The bounding box **after** rotation: what you see and what a dimension chain measures. */
  w: number;
  h: number;
  cut: PlanCut;
  /** Quarter turns clockwise, 0–3. */
  turn: number;
  /** The core room this shape *is*, when somebody has said so. Drawing a room called "Kitchen"
   *  does not create a kitchen; this link is what makes the live plan use the shape. */
  roomId?: number;
};

/** Something on a floor that is not a room: a flight of stairs, or a hole in it. */
export type PlanItem = {
  id: string;
  kind: PlanItemKind;
  /** What this one is, when the kind does not already say it: "Sofa", "Dining table". Core
   *  refuses furniture without one — a box in the corner called nothing answers no question —
   *  and leaves the key out when it is empty. */
  name?: string;
  x: number;
  y: number;
  w: number;
  h: number;
  /** Quarter turns clockwise, 0–3. For stairs, which way the flight runs. */
  turn: number;
  steps: number;
  going: Going;
  /** Stairs only — core refuses a shape on a void. */
  stair?: StairShape;
  handed?: Handed;
  /** How far along the run the landing sits, as a fraction. Zero means halfway. */
  landing?: number;
};

/**
 * One floor of the building, drawn.
 *
 * The canvas and the wall thickness are not here: they belong to the building, because a first
 * floor drawn to a different wall thickness than the ground floor is a mistake somebody made
 * rather than a fact about the house.
 */
export type Storey = {
  /** Stable, and named by `Placement`. Core never reuses one. */
  id: string;
  /** What the household calls it: "Ground", "First", "Basement". */
  name: string;
  /** Where it sits in the stack — ground is 0, a basement negative. An integer: core's field is
   *  an `i32` and a fractional level fails to deserialize, taking the whole save with it. */
  level: number;
  /** Floor to ceiling, in meters. Absent or zero means nobody has measured it, which is most
   *  houses — and it is what a device's mounting height is bounded against, so a floor that has
   *  not said gets the tallest a ceiling may be rather than a refusal. */
  ceiling_height?: number;
  /** How far above the ground-floor datum this floor stands. `level` is still the stack order;
   *  this is the measurement, and it is absent rather than zero because zero is the one
   *  elevation that is certainly true of a ground floor. */
  elevation?: number;
  rooms: PlanRoom[];
  openings: PlanOpening[];
  items: PlanItem[];
};

/**
 * Which storey something is arranged on, and where on it.
 *
 * The floor rides on the entry, flattened into it, exactly as core serializes it. A room is on
 * one storey, so nesting the maps per floor would make "which floor is the kitchen on" a search
 * and would let the same room be arranged on two floors at once.
 */
export type On<T> = T & { storey: string };

/**
 * Where core's own rooms and bindings sit on the plan.
 *
 * Distinct from `PlanRoom` deliberately: a `PlanRoom` is a wall somebody drew, this is the
 * rectangle a room *occupies* and the point a device stands at. Sparse — a missing entry means
 * "put me somewhere sensible", not an error — which is why nothing may write an entry nobody
 * dragged.
 */
export type Placement = {
  rooms: Record<number, On<PlanRect>>;
  /** Keyed by binding id — the thing every command names — not by device. */
  devices: Record<number, On<Pose>>;
};

/**
 * A scan or a photograph to trace over, and where it sits on the canvas.
 *
 * The picture itself is not here and never travels in this document: core re-serializes the whole
 * project into `config.db` after every request that changes anything, so a two-megabyte photograph
 * riding along would put a two-megabyte write on the path of pressing a light switch. The bytes are
 * `GET /floorplan/underlay`; this is the rectangle they are drawn into.
 */
export type Underlay = {
  x: number;
  y: number;
  w: number;
  h: number;
  /** Quarter turns clockwise, 0–3. A photograph of a paper plan is often sideways; it is almost
   *  never three degrees off, and a picture at three degrees is one to straighten before importing
   *  rather than a rotation to model. */
  turn?: number;
  /** How faint, 0.05–1. Zero means whatever the drawing uses by default. */
  fade?: number;
};

/** The whole building's drawing: one document, one GET, one PUT, refused or accepted whole. */
export type Floorplan = {
  /** The canvas, in meters. The building's, not a floor's. */
  w: number;
  h: number;
  wall: number;
  storeys: Storey[];
  placement: Placement;
  /** Absent for the overwhelming majority of plans, and core leaves the key out entirely rather
   *  than sending `null` — every byte-equality test on both sides depends on that. */
  underlay?: Underlay;
};

/** Something `netmon` found on the network. Not necessarily anything Juno drives — a managed
 *  switch, a UPS, a NAS, a camera NVR and a router are none of them Juno devices and all of them
 *  things somebody has to reach at two in the morning. */
export type Sighted = {
  ip: string;
  mac: string;
  /** Read off the MAC's OUI. Blank when the prefix is not one the scanner knows. */
  vendor: string;
  hostname: string;
  ports: number[];
  /** `https`, `http`, or blank when nothing web-shaped answered. */
  scheme: string;
  /** What a person called it, and what they wrote. Never touched by a scan. */
  label: string;
  note: string;
  first_seen: number;
  last_seen: number;
};

/** One reading of one machine, from `sysmon`. Every byte count is a byte count. */
export type SystemStats = {
  at: number;
  host: { name: string; os: string; kernel: string; arch: string; uptime_s: number };
  cpu_pct: number;
  cpu_cores: number;
  load: [number, number, number];
  memory: { total: number; used: number; available: number; swap_total: number; swap_used: number };
  disks: { mount: string; fs: string; total: number; available: number }[];
  networks: { interface: string; rx_bytes: number; tx_bytes: number; rx_bps?: number; tx_bps?: number }[];
  temperatures?: { label: string; celsius: number; max_celsius?: number }[];
};

/** Which optional services this controller can currently see, and where. `null` for one it
 *  cannot find — which is an ordinary state, not an error: both are optional. */
export type Agents = { system: string | null; network: string | null };
