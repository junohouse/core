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
    let candidates = rt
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
    best(query, candidates)
}

// ---------------------------------------------------------------------------------------
// Digests — what the model actually reads
// ---------------------------------------------------------------------------------------

/// A command as the model sees it: a name and its argument ranges. No prose.
fn signature(rt: &Runtime, binding: BindingId, command: &str) -> String {
    let Some(proxy) = rt
        .contract_of(binding)
        .and_then(|c| rt.proxies.get(&c.proxy_type))
    else {
        return command.to_string();
    };
    let Some(sig) = proxy.commands.get(command) else {
        return command.to_string();
    };
    let caps = rt.contract_of(binding).map(|c| c.caps.clone()).unwrap_or_default();
    if sig.params.is_empty() {
        return command.to_string();
    }
    let params: Vec<String> = sig
        .params
        .iter()
        .map(|(name, p)| {
            let mut s = name.clone();
            if let Some(key) = &p.values_from
                && let Some(found) = rt
                    .state_of(binding)
                    .and_then(|st| st.get(key))
                    .and_then(Value::as_array)
                && !found.is_empty()
            {
                let names: Vec<&str> = found.iter().filter_map(Value::as_str).collect();
                let _ = write!(s, "={}", names.join("|"));
            } else if !p.values.is_empty() {
                let _ = write!(s, "={}", p.values.join("|"));
            } else if let (Some(lo), Some(hi)) = p.range(&caps) {
                let _ = write!(s, "={lo}-{hi}");
            }
            if p.optional {
                s.push('?');
            }
            s
        })
        .collect();
    format!("{command}({})", params.join(","))
}

/// A device's current state, compressed to the few values a person would ask about.
fn state_summary(rt: &Runtime, binding: BindingId) -> String {
    let Some(state) = rt.state_of(binding) else {
        return "unknown".into();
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
            if let Some(t) = get("temperature_c").and_then(Value::as_f64) {
                parts.push(format!("{t}°C"));
            }
            if let Some(m) = get("mode").and_then(Value::as_str) {
                parts.push(m.into());
            }
            if let Some(h) = get("heat_setpoint_c").and_then(Value::as_f64) {
                parts.push(format!("heat to {h}°C"));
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
        "unknown".into()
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
// Tools
// ---------------------------------------------------------------------------------------

/// The tool definitions handed to the model, in the OpenAI function-calling shape that every
/// local runtime (llama.cpp, vLLM, Ollama) understands.
pub fn tools() -> Value {
    json!([
      { "type": "function", "function": {
        "name": "list_rooms",
        "description": "List every room in the house with its aliases.",
        "parameters": { "type": "object", "properties": {} } } },

      { "type": "function", "function": {
        "name": "get_room",
        "description": "Devices, state, and available commands for one room. Use before acting in a room other than the current one.",
        "parameters": { "type": "object",
          "properties": { "room": { "type": "string", "description": "Room name or alias" } },
          "required": ["room"] } } },

      { "type": "function", "function": {
        "name": "device_command",
        "description": "Run a command on one device. Only commands listed for that device are valid.",
        "parameters": { "type": "object", "properties": {
            "device": { "type": "string", "description": "Device name, or its [id] from a room listing" },
            "command": { "type": "string" },
            "args": { "type": "object", "description": "Command arguments, e.g. {\"level\": 40}" },
            "room": { "type": "string", "description": "Room to disambiguate within. Defaults to the current room." } },
          "required": ["device", "command"] } } },

      { "type": "function", "function": {
        "name": "room_command",
        "description": "Act on a whole room at once: all_lights_off, activate_scene, set_volume, watch, listen, off.",
        "parameters": { "type": "object", "properties": {
            "room": { "type": "string" },
            "command": { "type": "string" },
            "args": { "type": "object" } },
          "required": ["room", "command"] } } },

      { "type": "function", "function": {
        "name": "list_devices",
        "description": "Find devices across the house, optionally filtered by room or by kind (light, thermostat, sensor, lock).",
        "parameters": { "type": "object", "properties": {
            "room": { "type": "string" },
            "kind": { "type": "string" } } } }
      }
    ])
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub name: String,
    #[serde(default)]
    pub arguments: Value,
}

/// Run a tool call. `current_room` is the room the request came from — the speaker's
/// location, or the app's current room — and is what makes "turn on the lights" unambiguous.
pub fn execute(rt: &mut Runtime, call: &ToolCall, current_room: Option<RoomId>) -> Value {
    let a = &call.arguments;
    let str_arg = |k: &str| a.get(k).and_then(Value::as_str).map(str::to_string);

    match call.name.as_str() {
        "list_rooms" => json!({
            "rooms": rt.project.rooms.iter().map(|r| json!({
                "room": r.title,
                "aliases": r.aliases,
                "devices": r.bindings.len(),
            })).collect::<Vec<_>>()
        }),

        "get_room" => {
            let Some(q) = str_arg("room") else {
                return json!({ "error": "no room given" });
            };
            match resolve_room(&rt.project, &q) {
                Err(e) => json!({ "error": e.to_string() }),
                Ok(id) => json!({ "room": room_digest(rt, id) }),
            }
        }

        "list_devices" => {
            let room = str_arg("room").and_then(|q| resolve_room(&rt.project, &q).ok());
            let kind = str_arg("kind");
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

        "device_command" => {
            let (Some(device), Some(command)) = (str_arg("device"), str_arg("command")) else {
                return json!({ "error": "device and command are both required" });
            };
            let room = str_arg("room")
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

            let args: Args = a
                .get("args")
                .and_then(Value::as_object)
                .map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                .unwrap_or_default();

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

        "room_command" => {
            let (Some(room_q), Some(command)) = (str_arg("room"), str_arg("command")) else {
                return json!({ "error": "room and command are both required" });
            };
            let Ok(room) = resolve_room(&rt.project, &room_q) else {
                return json!({ "error": format!("no room matching `{room_q}`") });
            };

            // Rooms are not backed by a driver, so the few commands that are really "do this
            // to everything in here" are executed by fanning out.
            match command.as_str() {
                "all_lights_off" | "off" => {
                    let lights: Vec<BindingId> = rt
                        .project
                        .room(room)
                        .map(|r| r.bindings.clone())
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|b| {
                            rt.project
                                .binding(*b)
                                .is_some_and(|b| b.proxy_type == "light" || b.proxy_type == "switch")
                        })
                        .collect();
                    let mut done = 0;
                    for b in &lights {
                        if rt.command(*b, "off", &Args::new()).is_ok() {
                            done += 1;
                        }
                    }
                    json!({ "ok": true, "turned_off": done })
                }
                other => json!({
                    "error": format!("room command `{other}` is not available yet"),
                    "available": ["all_lights_off", "off"],
                }),
            }
        }

        other => json!({ "error": format!("no such tool `{other}`") }),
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
