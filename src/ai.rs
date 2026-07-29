//! The AI tool surface.
//!
//! The model is told *what commands exist*, never how they are carried out. It does not know
//! a relay from a Zigbee mesh from a 38 kHz burst, and it must not: the same `light.on` is an
//! HTTP PUT in one house and `#OUTPUT,7,1,100` in another.
//!
//! # Why this is so small
//!
//! Ten tools, not four hundred. Because every device already speaks a proxy contract, the
//! model needs one vocabulary rather than one per vendor. Adding a Lutron dimmer to a house
//! that had Hue adds *nothing* to the prompt.
//!
//! # The token budget
//!
//! The model runs locally on a fanless box, so context is the scarce resource:
//!
//! - Only the **current room** goes in the prompt. The rest of the house is a tool call away.
//! - Digests are **pre-rendered and cached**, invalidated on config change, never rebuilt per
//!   query.
//! - Command signatures are **names and ranges**, not prose. The `doc` fields exist for the
//!   docs site and the UI, and are stripped here.
//! - History never enters context raw — see `query_history`, which answers in aggregates.

use crate::driver::Args;
use crate::driver::DeviceId;
use crate::project::{BindingId, Project, RoomId};
use crate::runtime::Runtime;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fmt::Write;

// ---------------------------------------------------------------------------------------
// Resolving what a person actually said
// ---------------------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
pub enum ResolveError {
    NotFound(String),
    /// Several things match. Returning the candidates lets the assistant ask rather than
    /// guess, which is the difference between helpful and alarming when the guess is a lock.
    Ambiguous { query: String, matches: Vec<String> },
}

impl std::fmt::Display for ResolveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ResolveError::NotFound(q) => write!(f, "nothing here matches `{q}`"),
            ResolveError::Ambiguous { query, matches } => {
                write!(f, "`{query}` could mean: {}", matches.join(", "))
            }
        }
    }
}

fn norm(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Score a candidate name against a query. Exact beats prefix beats substring beats
/// word-overlap; 0 means no match at all.
fn score(candidate: &str, query: &str) -> u32 {
    let (c, q) = (norm(candidate), norm(query));
    if c == q {
        return 100;
    }
    if c.starts_with(&q) || q.starts_with(&c) {
        return 80;
    }
    if c.contains(&q) || q.contains(&c) {
        return 60;
    }
    let cw: Vec<&str> = c.split(' ').collect();
    let shared = q.split(' ').filter(|w| cw.contains(w) && w.len() > 2).count();
    if shared > 0 { 20 + shared as u32 } else { 0 }
}

/// Pick the single best match, or report the tie. `label` names the kind of thing for errors.
fn best<T: Clone>(query: &str, candidates: Vec<(u32, String, T)>) -> Result<T, ResolveError> {
    let top = candidates.iter().map(|(s, _, _)| *s).max().unwrap_or(0);
    if top == 0 {
        return Err(ResolveError::NotFound(query.to_string()));
    }
    let winners: Vec<_> = candidates.iter().filter(|(s, _, _)| *s == top).collect();
    if winners.len() > 1 {
        return Err(ResolveError::Ambiguous {
            query: query.to_string(),
            matches: winners.iter().map(|(_, n, _)| n.clone()).collect(),
        });
    }
    Ok(winners[0].2.clone())
}

pub fn resolve_room(project: &Project, query: &str) -> Result<RoomId, ResolveError> {
    let candidates = project
        .rooms
        .iter()
        .map(|r| {
            // A room answers to its title, its key, and anything the installer wrote in
            // `aliases` — which is how "the den" reaches the living room.
            let s = score(&r.title, query)
                .max(score(&r.key, query))
                .max(r.aliases.iter().map(|a| score(a, query)).max().unwrap_or(0));
            (s, r.title.clone(), r.id)
        })
        .collect();
    best(query, candidates)
}

/// Find a device by name, preferring the room the request came from.
pub fn resolve_device(
    rt: &Runtime,
    query: &str,
    room: Option<RoomId>,
) -> Result<BindingId, ResolveError> {
    let in_room = |b: BindingId| {
        room.and_then(|r| rt.project.room(r))
            .is_some_and(|r| r.bindings.contains(&b))
    };
    let candidates: Vec<(u32, String, BindingId)> = rt
        .project
        .bindings
        .iter()
        .map(|b| {
            let mut s = score(&b.name, query);
            // "the lights" should reach a light, not a thermostat named oddly.
            if s == 0 {
                s = score(&b.proxy_type, query).min(40);
            }
            // A tie between rooms resolves to the one being spoken in.
            if s > 0 && in_room(b.id) {
                s += 10;
            }
            (s, format!("{} ({})", b.name, b.proxy_type), b.id)
        })
        .collect();

    // A multi-proxy device ties with itself: "Bedroom Sensor" matches both its Occupancy and
    // its Temperature binding. That is not a real ambiguity — the person named the device, so
    // give them what the device primarily *is*. Ambiguity between different devices still
    // asks, which is the case that matters.
    let top = candidates.iter().map(|(s, _, _)| *s).max().unwrap_or(0);
    if top > 0 {
        let winners: Vec<BindingId> = candidates
            .iter()
            .filter(|(s, _, _)| *s == top)
            .map(|(_, _, b)| *b)
            .collect();
        let devices: Vec<DeviceId> = winners
            .iter()
            .filter_map(|b| rt.project.binding(*b).map(|x| x.device))
            .collect();
        if winners.len() > 1 && devices.windows(2).all(|w| w[0] == w[1]) {
            let device = devices[0];
            let primary = rt.manifest_of(device).and_then(|m| m.primary_proxy());
            if let Some(local) = primary
                && let Some(b) = rt.project.binding_of(device, local)
                && winners.contains(&b)
            {
                return Ok(b);
            }
            return Ok(winners[0]);
        }
    }

    best(query, candidates)
}

// ---------------------------------------------------------------------------------------
// Digests — what the model actually reads
// ---------------------------------------------------------------------------------------

/// One parameter of one command, resolved for one device.
///
/// The contract states what is true of the class; a device narrows it. `kelvin` spans
/// 1000-10000 across all lights but a given bulb declares `cct_min`/`cct_max`, and a Roku's
/// channels are not knowable until the box has been asked. Both the model's view and the
/// configurator's controls have to be built from the narrowed version or they offer something
/// the hardware will refuse.
#[derive(Debug, Clone, Serialize)]
pub struct ResolvedParam {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: crate::proxy::ValueType,
    pub optional: bool,
    pub min: Option<f64>,
    pub max: Option<f64>,
    /// Allowed values, whether fixed in the contract or read off the device.
    pub values: Vec<String>,
    pub doc: String,
}

/// Every parameter of a command, narrowed to what this device will actually accept.
pub fn params(rt: &Runtime, binding: BindingId, command: &str) -> Vec<ResolvedParam> {
    let Some(contract) = rt.contract_of(binding) else {
        return Vec::new();
    };
    let Some(sig) = rt
        .proxies
        .get(&contract.proxy_type)
        .and_then(|p| p.commands.get(command))
    else {
        return Vec::new();
    };
    let caps = contract.caps.clone();

    sig.params
        .iter()
        .map(|(name, p)| {
            // Values discovered from the device beat the ones written into the contract:
            // the contract cannot know what channels this Roku has installed.
            let from_device = p.values_from.as_ref().and_then(|key| {
                let found = rt.state_of(binding)?.get(key)?.as_array()?.clone();
                let names: Vec<String> = found
                    .iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect();
                (!names.is_empty()).then_some(names)
            });
            let (min, max) = p.range(&caps);
            ResolvedParam {
                name: name.clone(),
                ty: p.ty,
                optional: p.optional,
                min,
                max,
                values: from_device.unwrap_or_else(|| p.values.clone()),
                doc: p.doc.clone(),
            }
        })
        .collect()
}

/// A command as the model sees it: a name and its argument ranges. No prose.
pub fn signature(rt: &Runtime, binding: BindingId, command: &str) -> String {
    let resolved = params(rt, binding, command);
    if resolved.is_empty() {
        return command.to_string();
    }
    let rendered: Vec<String> = resolved
        .iter()
        .map(|p| {
            let mut s = p.name.clone();
            if !p.values.is_empty() {
                let _ = write!(s, "={}", p.values.join("|"));
            } else if let (Some(lo), Some(hi)) = (p.min, p.max) {
                let _ = write!(s, "={lo}-{hi}");
            }
            if p.optional {
                s.push('?');
            }
            s
        })
        .collect();
    format!("{command}({})", rendered.join(","))
}

/// A device's current state, compressed to the few values a person would ask about.
pub fn state_summary(rt: &Runtime, binding: BindingId) -> String {
    // A device that has not reported yet is not broken — it just has not been read.
    let Some(state) = rt.state_of(binding) else {
        return "—".into();
    };
    let b = rt.project.binding(binding);
    let kind = b.map(|b| b.proxy_type.as_str()).unwrap_or("");

    let get = |k: &str| state.get(k);
    let mut parts: Vec<String> = Vec::new();

    match kind {
        "light" | "switch" => match get("level").and_then(Value::as_u64) {
            Some(0) => parts.push("off".into()),
            Some(l) => parts.push(format!("on {l}%")),
            None => match get("on").and_then(Value::as_bool) {
                Some(true) => parts.push("on".into()),
                Some(false) => parts.push("off".into()),
                None => {}
            },
        },
        "thermostat" => {
            // Read back in whatever the thermostat itself displays. Celsius is the contract on
            // the wire; a person reading "21.5°C" off a device showing 71°F has to do arithmetic
            // to check the house agrees with the wall.
            let fahrenheit = get("display_unit").and_then(Value::as_str) == Some("°F");
            let show = |c: f64| {
                if fahrenheit {
                    format!("{}°F", (c * 9.0 / 5.0 + 32.0).round())
                } else {
                    format!("{}°C", (c * 10.0).round() / 10.0)
                }
            };

            if let Some(t) = get("temperature_c").and_then(Value::as_f64) {
                parts.push(show(t));
            }
            if let Some(m) = get("mode").and_then(Value::as_str) {
                parts.push(m.into());
            }
            // One setpoint when one is in force, the band when the thermostat is holding a
            // band. Which of these is set is the driver's statement about the mode.
            if let Some(s) = get("setpoint_c").and_then(Value::as_f64) {
                parts.push(format!("set to {}", show(s)));
            } else if let (Some(h), Some(c)) = (
                get("heat_setpoint_c").and_then(Value::as_f64),
                get("cool_setpoint_c").and_then(Value::as_f64),
            ) {
                parts.push(format!("{}–{}", show(h), show(c)));
            } else if let Some(h) = get("heat_setpoint_c").and_then(Value::as_f64) {
                parts.push(format!("heat to {}", show(h)));
            }
        }
        "sensor" => {
            if let Some(d) = get("detected").and_then(Value::as_bool) {
                parts.push(if d { "detected" } else { "clear" }.into());
            }
            if let Some(v) = get("value").and_then(Value::as_f64) {
                parts.push(format!("{v}"));
            }
        }
        "media_player" => {
            if let Some(app) = get("app").and_then(Value::as_str) {
                parts.push(app.into());
            }
            if let Some(tr) = get("transport").and_then(Value::as_str) {
                parts.push(tr.into());
            }
        }
        "lock" => {
            if let Some(l) = get("locked").and_then(Value::as_bool) {
                parts.push(if l { "locked" } else { "unlocked" }.into());
            }
        }
        _ => {
            if let Some(on) = get("on").and_then(Value::as_bool) {
                parts.push(if on { "on" } else { "off" }.into());
            }
        }
    }
    if parts.is_empty() {
        "—".into()
    } else {
        parts.join(" ")
    }
}

/// The room card that goes in the system prompt. Target: under ~250 tokens.
///
/// This is the whole context-budget strategy in one function — everything the model needs to
/// act in this room, and nothing about the rest of the house.
pub fn room_digest(rt: &Runtime, room: RoomId) -> String {
    let Some(r) = rt.project.room(room) else {
        return String::new();
    };
    let mut out = String::new();

    let _ = write!(out, "{}", r.title);
    if !r.aliases.is_empty() {
        let _ = write!(out, " (also: {})", r.aliases.join(", "));
    }
    out.push('\n');

    if !r.context.description.is_empty() {
        let _ = writeln!(out, "{}", r.context.description.trim());
    }
    for note in &r.context.notes {
        let _ = writeln!(out, "- {note}");
    }
    for (k, v) in &r.context.facts {
        let _ = writeln!(out, "- {k}: {v}");
    }

    if r.bindings.is_empty() {
        let _ = writeln!(out, "No devices.");
        return out;
    }

    let _ = writeln!(out, "Devices:");
    for &b in &r.bindings {
        let Some(binding) = rt.project.binding(b) else {
            continue;
        };
        let commands = rt
            .contract_of(b)
            .map(|c| {
                c.commands
                    .iter()
                    .map(|cmd| signature(rt, b, cmd))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .unwrap_or_default();
        let _ = write!(
            out,
            "  [{b}] {} — {} — {}",
            binding.name,
            binding.proxy_type,
            state_summary(rt, b),
        );
        // Read-only devices (a sensor) have no commands; a trailing dash would imply they do.
        if commands.is_empty() {
            let _ = writeln!(out, " — read only");
        } else {
            let _ = writeln!(out, " — {commands}");
        }
    }
    out
}

// ---------------------------------------------------------------------------------------
// Tools — the registry
// ---------------------------------------------------------------------------------------

/// One tool: what the model is told about it, and what actually runs.
///
/// Definition and handler sit in the same value on purpose. They used to be a JSON literal
/// and a `match` arm several hundred lines apart, which is a shape that drifts — a renamed
/// parameter, or a tool advertised with no arm behind it, reads as the model hallucinating
/// and is invisible until someone speaks the sentence that hits it.
pub struct Tool {
    pub name: &'static str,
    pub description: &'static str,
    /// JSON Schema for the arguments object. A function rather than a constant because
    /// `json!` is not const; it is called once per listing, not per turn.
    pub schema: fn() -> Value,
    pub run: Handler,
}

/// `current_room` is the room the request came from — the speaker's location, or the app's
/// current room — and is what makes "turn on the lights" unambiguous.
pub type Handler = fn(&mut Runtime, &Value, Option<RoomId>) -> Value;

/// Every tool the assistant has. This list *is* the AI surface — there is nowhere else to
/// look, and nothing else to keep in step.
pub const TOOLS: &[Tool] = &[
    Tool {
        name: "list_rooms",
        description: "List every room in the house with its aliases.",
        schema: || json!({ "type": "object", "properties": {} }),
        run: list_rooms,
    },
    Tool {
        name: "get_room",
        description: "Devices, state, and available commands for one room. Use before acting \
                      in a room other than the current one.",
        schema: || {
            json!({ "type": "object",
                "properties": { "room": { "type": "string", "description": "Room name or alias" } },
                "required": ["room"] })
        },
        run: get_room,
    },
    Tool {
        name: "device_command",
        description: "Run a command on one device. Only commands listed for that device are valid.",
        schema: || {
            json!({ "type": "object", "properties": {
                "device": { "type": "string", "description": "Device name, or its [id] from a room listing" },
                "command": { "type": "string" },
                "args": { "type": "object", "description": "Command arguments, e.g. {\"level\": 40}" },
                "room": { "type": "string", "description": "Room to disambiguate within. Defaults to the current room." } },
              "required": ["device", "command"] })
        },
        run: device_command,
    },
    Tool {
        name: "room_command",
        description: "Act on a whole room at once. watch/listen select a source and route it \
                      (turning on and switching whatever is in the way); off tears the room \
                      down; all_lights_off, set_volume, volume_up, volume_down, set_mute.",
        schema: || {
            json!({ "type": "object", "properties": {
                "room": { "type": "string" },
                "command": { "type": "string" },
                "args": { "type": "object", "description": "e.g. {\"source\": \"Roku\"} for watch, {\"level\": 30} for set_volume" } },
              "required": ["room", "command"] })
        },
        run: room_command,
    },
    Tool {
        name: "discover",
        description: "Find devices on the network that are not set up yet. Use before adopting anything.",
        schema: || json!({ "type": "object", "properties": {} }),
        run: discover,
    },
    Tool {
        name: "adopt",
        description: "Set up a discovered device and put it in a room. Use the exact `found` \
                      name from discover.",
        schema: || {
            json!({ "type": "object", "properties": {
                "found": { "type": "string", "description": "Name from the discover list" },
                "room": { "type": "string" },
                "name": { "type": "string", "description": "What the household will call it, e.g. 'Reading Light'" } },
              "required": ["found", "room"] })
        },
        run: adopt,
    },
    Tool {
        name: "create_automation",
        description: "Write a rule: when a device changes, or at a time of day, do something. \
                      Say the device in words; names are resolved for you.",
        schema: || {
            json!({ "type": "object", "properties": {
                "name": { "type": "string" },
                "when_device": { "type": "string", "description": "Device whose change starts it, e.g. 'Bedroom Sensor'. Omit for a rule that runs on the clock." },
                "when_time": { "type": "string", "description": "Time of day it runs, 24-hour HH:MM. Use this instead of when_device for \"every morning at seven\"." },
                "when_days": { "type": "array", "items": { "type": "integer" }, "description": "Days when_time applies to, 0 Sunday to 6 Saturday. Omit for every day." },
                "when_key": { "type": "string", "description": "State key. Omit to infer: sensors use `detected`, lights `on`." },
                "when_becomes": { "description": "Value it must become. Defaults to true." },
                "only_between": { "type": "array", "items": { "type": "string" },
                                  "description": "Optional [\"22:00\", \"06:00\"] window" },
                "then": { "type": "array", "description": "Actions to run",
                  "items": { "type": "object", "properties": {
                      "device": { "type": "string" },
                      "command": { "type": "string" },
                      "args": { "type": "object" },
                      "is_room": { "type": "boolean" } },
                    "required": ["device", "command"] } } },
              "required": ["name", "then"] })
        },
        run: create_automation,
    },
    Tool {
        name: "list_automations",
        description: "Every rule, with whether it is on and when it last ran.",
        schema: || json!({ "type": "object", "properties": {} }),
        run: list_automations,
    },
    Tool {
        name: "delete_automation",
        description: "Remove a rule by name or id.",
        schema: || {
            json!({ "type": "object",
                "properties": { "automation": { "type": "string" } },
                "required": ["automation"] })
        },
        run: delete_automation,
    },
    Tool {
        name: "list_devices",
        description: "Find devices across the house, optionally filtered by room or by kind \
                      (light, thermostat, sensor, lock).",
        schema: || {
            json!({ "type": "object", "properties": {
                "room": { "type": "string" },
                "kind": { "type": "string" } } })
        },
        run: list_devices,
    },
];

pub fn tool(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|t| t.name == name)
}

/// The tool definitions handed to the model, in the OpenAI function-calling shape that every
/// local runtime (llama.cpp, vLLM, Ollama) understands.
pub fn tools() -> Value {
    Value::Array(
        TOOLS
            .iter()
            .map(|t| {
                json!({ "type": "function", "function": {
                    "name": t.name,
                    "description": t.description,
                    "parameters": (t.schema)(),
                } })
            })
            .collect(),
    )
}

/// The same tools in MCP's shape. One registry, two renderings — the difference between the
/// protocols is a key name, not a second definition to maintain.
pub fn mcp_tools() -> Value {
    Value::Array(
        TOOLS
            .iter()
            .map(|t| {
                json!({
                    "name": t.name,
                    "description": t.description,
                    "inputSchema": (t.schema)(),
                })
            })
            .collect(),
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub name: String,
    #[serde(default)]
    pub arguments: Value,
}

/// Run a tool call.
pub fn execute(rt: &mut Runtime, call: &ToolCall, current_room: Option<RoomId>) -> Value {
    match tool(&call.name) {
        Some(t) => (t.run)(rt, &call.arguments, current_room),
        None => json!({ "error": format!("no such tool `{}`", call.name) }),
    }
}

/// Whether a result is a refusal. Every handler reports failure the same way — a top-level
/// `error` — so callers that need to know (MCP's `isError`, the batch endpoint) ask here
/// rather than each inventing its own guess.
pub fn failed(result: &Value) -> bool {
    result.get("error").is_some()
}

// ---------------------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------------------

fn str_arg(a: &Value, key: &str) -> Option<String> {
    a.get(key).and_then(Value::as_str).map(str::to_string)
}

/// The `args` sub-object of a command call, as the driver layer wants it.
fn nested_args(a: &Value) -> Args {
    a.get("args")
        .and_then(Value::as_object)
        .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        .unwrap_or_default()
}

fn list_rooms(rt: &mut Runtime, _a: &Value, _room: Option<RoomId>) -> Value {
    json!({
        "rooms": rt.project.rooms.iter().map(|r| json!({
            "room": r.title,
            "aliases": r.aliases,
            "devices": r.bindings.len(),
        })).collect::<Vec<_>>()
    })
}

fn get_room(rt: &mut Runtime, a: &Value, _room: Option<RoomId>) -> Value {
    let Some(q) = str_arg(a, "room") else {
        return json!({ "error": "no room given" });
    };
    match resolve_room(&rt.project, &q) {
        Err(e) => json!({ "error": e.to_string() }),
        Ok(id) => json!({ "room": room_digest(rt, id) }),
    }
}

fn list_devices(rt: &mut Runtime, a: &Value, _room: Option<RoomId>) -> Value {
    let room = str_arg(a, "room").and_then(|q| resolve_room(&rt.project, &q).ok());
    let kind = str_arg(a, "kind");
    let devices: Vec<Value> = rt
        .project
        .bindings
        .iter()
        .filter(|b| kind.as_ref().is_none_or(|k| &b.proxy_type == k))
        .filter(|b| {
            room.and_then(|r| rt.project.room(r))
                .is_none_or(|r| r.bindings.contains(&b.id))
        })
        .map(|b| {
            json!({
                "id": b.id,
                "name": b.name,
                "kind": b.proxy_type,
                "state": state_summary(rt, b.id),
            })
        })
        .collect();
    json!({ "devices": devices })
}

fn device_command(rt: &mut Runtime, a: &Value, current_room: Option<RoomId>) -> Value {
    let (Some(device), Some(command)) = (str_arg(a, "device"), str_arg(a, "command")) else {
        return json!({ "error": "device and command are both required" });
    };
    let room = str_arg(a, "room")
        .and_then(|q| resolve_room(&rt.project, &q).ok())
        .or(current_room);

    // A bare [id] from a listing resolves directly; anything else is a name.
    let binding = match device.trim().parse::<BindingId>() {
        Ok(id) if rt.project.binding(id).is_some() => Ok(id),
        _ => resolve_device(rt, &device, room),
    };
    let binding = match binding {
        Ok(b) => b,
        Err(e) => return json!({ "error": e.to_string() }),
    };

    let args = nested_args(a);

    match rt.command(binding, &command, &args) {
        // A driver that only logged a warning did not do the thing. Reporting `ok`
        // here is how an assistant ends up cheerfully confirming nothing happened.
        Ok(events) => {
            let refused: Vec<&str> = events
                .iter()
                .filter_map(|e| match e {
                    crate::runtime::Event::Log { level, msg, .. } if level == "warn" => {
                        Some(msg.as_str())
                    }
                    _ => None,
                })
                .collect();
            if !refused.is_empty() {
                json!({ "error": refused.join("; ") })
            } else {
                json!({
                    "ok": true,
                    "device": rt.project.binding(binding).map(|b| b.name.clone()),
                    "state": state_summary(rt, binding),
                })
            }
        }
        // The contract refused it. Telling the model what IS available turns a dead
        // end into a retry that works.
        Err(e) => json!({
            "error": e.to_string(),
            "available": rt.contract_of(binding).map(|c| c.commands.clone()),
        }),
    }
}

fn room_command(rt: &mut Runtime, a: &Value, _current_room: Option<RoomId>) -> Value {
    let (Some(room_q), Some(command)) = (str_arg(a, "room"), str_arg(a, "command")) else {
        return json!({ "error": "room and command are both required" });
    };
    let Ok(room) = resolve_room(&rt.project, &room_q) else {
        return json!({ "error": format!("no room matching `{room_q}`") });
    };

    let mut call_args = nested_args(a);

    // `watch`/`listen` name a source in words; the room engine works in bindings.
    if let Some(Value::String(said)) = call_args.get("source").cloned() {
        match resolve_device(rt, &said, Some(room)) {
            Ok(b) => {
                call_args.insert("source".into(), json!(b));
            }
            Err(e) => return json!({ "error": e.to_string() }),
        }
    }

    match rt.room_command(room, &command, &call_args) {
        Ok(outcome) => json!({
            "ok": true,
            "did": outcome.steps,
            "problems": outcome.problems,
        }),
        Err(e) => json!({
            "error": e,
            "available": ["watch", "listen", "off", "all_lights_off",
                          "set_volume", "volume_up", "volume_down", "set_mute"],
        }),
    }
}

// Setup is a conversation with the driver, which can need a link button pressed or an id
// typed in — more than a voice turn can carry. Point at the configurator rather than
// pretending a device appeared.
fn discover(rt: &mut Runtime, _a: &Value, _room: Option<RoomId>) -> Value {
    let drivers = rt.discoverable();
    json!({
        "drivers": drivers.iter().map(|(id, name)| json!({
            "driver_id": id, "name": name,
        })).collect::<Vec<_>>(),
        "note": "Finding and pairing hardware runs each driver's own setup flow — \
                 open the configurator to run one.",
    })
}

fn adopt(_rt: &mut Runtime, _a: &Value, _room: Option<RoomId>) -> Value {
    json!({
        "error": "setting a device up runs its driver's setup flow, which may need a \
                  button pressed on the hardware. Open the configurator.",
    })
}

fn create_automation(rt: &mut Runtime, a: &Value, current_room: Option<RoomId>) -> Value {
    let draft: crate::automation::DraftAutomation = match serde_json::from_value(a.clone()) {
        Ok(d) => d,
        Err(e) => return json!({ "error": format!("could not read that rule: {e}") }),
    };
    let compiled = match draft.compile(rt, current_room) {
        Ok(c) => c,
        Err(e) => return json!({ "error": e }),
    };
    let summary = describe(rt, &compiled);
    match rt.add_automation(compiled) {
        Ok(id) => json!({ "ok": true, "automation": id, "summary": summary }),
        // Every action was checked against the proxy contracts, so this says exactly
        // what is wrong while the person who asked is still listening.
        Err(problems) => json!({ "error": problems.join("; ") }),
    }
}

fn list_automations(rt: &mut Runtime, _a: &Value, _room: Option<RoomId>) -> Value {
    json!({
        "automations": rt.automations().iter().map(|au| json!({
            "id": au.id,
            "name": au.name,
            "enabled": au.enabled,
            "summary": describe(rt, au),
            "runs": au.runs,
            "last_run": au.last_run,
        })).collect::<Vec<_>>()
    })
}

fn delete_automation(rt: &mut Runtime, a: &Value, _room: Option<RoomId>) -> Value {
    let Some(q) = str_arg(a, "automation") else {
        return json!({ "error": "which automation?" });
    };
    let id = q
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|i| rt.automation(*i).is_some())
        .or_else(|| {
            rt.automations()
                .iter()
                .find(|au| score(&au.name, &q) >= 60)
                .map(|au| au.id)
        });
    match id {
        Some(id) if rt.remove_automation(id) => json!({ "ok": true, "removed": id }),
        _ => json!({ "error": format!("no automation matching `{q}`") }),
    }
}

/// The system prompt. Deliberately byte-stable for a given room so the local runtime's KV
/// cache survives between turns — anything volatile goes last, in the room card.
pub fn system_prompt(rt: &Runtime, current_room: Option<RoomId>) -> String {
    let mut p = String::from(
        "You are Juno, the assistant for this home. You control the house through tools.\n\
         Be brief — your replies are spoken aloud, so no lists, no markdown, usually one \
         sentence.\n\
         Act rather than asking permission for ordinary things like lights and temperature. \
         Ask first only when a request is ambiguous or affects locks or security.\n\
         Never invent a device or a command: use only what is listed. If a command is \
         refused, read the `available` list and try the right one.\n",
    );
    if let Some(room) = current_room {
        let _ = write!(p, "\nYou are speaking in this room:\n{}", room_digest(rt, room));
    }
    p
}


/// One sentence describing a rule, for the assistant to read back and the UI to list.
pub fn describe(rt: &Runtime, a: &crate::automation::Automation) -> String {
    use crate::automation::{Action, Trigger};

    let name_of = |b| {
        rt.project
            .binding(b)
            .map(|x| x.name.clone())
            .unwrap_or_else(|| format!("device {b}"))
    };

    let when = a
        .triggers
        .first()
        .map(|t| match t {
            Trigger::State { binding, key, to } => {
                let value = to
                    .as_ref()
                    .map(|v| match v {
                        Value::Bool(true) => String::new(),
                        Value::Bool(false) => " clears".into(),
                        other => format!(" reaches {other}"),
                    })
                    .unwrap_or_default();
                if value.is_empty() {
                    format!("{} reports {key}", name_of(*binding))
                } else {
                    format!("{}{value}", name_of(*binding))
                }
            }
            Trigger::Event { binding, name } => format!("{} sends {name}", name_of(*binding)),
            Trigger::Time { at, days } => {
                const NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
                let when = if days.is_empty() {
                    "every day".to_string()
                } else {
                    days.iter()
                        .filter_map(|d| NAMES.get(*d as usize))
                        .copied()
                        .collect::<Vec<_>>()
                        .join("/")
                };
                format!("it is {at} {when}")
            }
        })
        .unwrap_or_else(|| "something happens".into());

    let then: Vec<String> = a
        .actions
        .iter()
        .map(|act| match act {
            Action::Device { binding, command, .. } => format!("{} {command}", name_of(*binding)),
            Action::Room { room, command, .. } => format!(
                "{} {command}",
                rt.project
                    .room(*room)
                    .map(|r| r.title.clone())
                    .unwrap_or_default()
            ),
        })
        .collect();

    format!("When {when}, {}", then.join(" and "))
}
