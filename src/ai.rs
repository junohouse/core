//! The AI tool surface.
//!
//! The model is told *what commands exist*, never how they are carried out. It does not know
//! a relay from a Zigbee mesh from a 38 kHz burst, and it must not: the same `light.on` is an
//! HTTP PUT in one house and `#OUTPUT,7,1,100` in another.
//!
//! # Why this is so small
//!
//! Eleven tools, not four hundred. Because every device already speaks a proxy contract, the
//! model needs one vocabulary rather than one per vendor. Adding a Lutron dimmer to a house
//! that had Hue adds *nothing* to the prompt.
//!
//! # The token budget
//!
//! The model may be running locally on a fanless box, so context is treated as scarce:
//!
//! - The **whole house** goes in the prompt: every room, what is in it, and what it opens onto.
//!   This is a reversal — it used to be the current room and nothing else — and
//!   [`house_digest`] is where the reasoning for it lives. The short version is that almost
//!   every question worth asking a house assistant is a question about the layout, and the
//!   layout was the one thing never in context.
//! - Command signatures are **names and ranges**, not prose. The `doc` fields exist for the
//!   docs site and the UI, and are stripped here.
//! - What that costs is measured rather than assumed: `tests/house_prompt.rs` prints the size of
//!   every fixture house and fails when one grows past its budget. A twenty-six room mansion is
//!   about 2,100 tokens of house on top of about 1,950 of rules.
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
    // Four questions, in the order a person would answer them:
    //
    //   1. is something in the room being talked about called that?
    //   2. is something anywhere in the house *specifically* called that?
    //   3. is something in that room this kind of thing?
    //   4. is anything in the house this kind of thing?
    //
    // The order is the whole point. "Kitchen lights" said in the bedroom is a weak name
    // match on the kitchen's `Main Lights` (one shared word) and no name match at all on the
    // `Bedroom Lamp` — but the lamp is a `light` and it is underfoot, so any scheme that
    // weighs those on one scale turns off the room the person is standing in. The room
    // someone names beats the room they are in; a name beats a kind; and a passing word in
    // another room's device name is not a name, which is why step 2 takes strong matches
    // only.
    let (scope, query) = match room_named_in(&rt.project, query) {
        Some((named, rest)) => (Some(named), rest),
        None => (room, query.to_string()),
    };
    let scoped: Vec<BindingId> = scope
        .and_then(|r| rt.project.room(r))
        .map(|r| r.bindings.clone())
        .unwrap_or_default();

    let mut answer = resolve_by(rt, &query, scope, false, Some(&scoped), 0);
    for question in [
        (false, None, 60),
        (true, Some(&scoped), 0),
        (true, None, 0),
    ] {
        // Ambiguity is an answer — two devices called the same thing is a question worth
        // asking — so only a plain miss moves on.
        let Err(ResolveError::NotFound(_)) = answer else {
            return answer;
        };
        answer = resolve_by(rt, &query, scope, question.0, question.1, question.2);
    }
    answer
}

/// The room a request names, and what is left of the words once it is taken out.
///
/// "Kitchen lights" is not a device name: it is a room and a kind of thing. Taking the room
/// out of the words is what lets the rest be matched inside it.
fn room_named_in(project: &Project, query: &str) -> Option<(RoomId, String)> {
    let padded = format!(" {} ", norm(query));
    let mut found: Option<(usize, RoomId, String)> = None;

    for r in &project.rooms {
        let names = std::iter::once(&r.title)
            .chain(std::iter::once(&r.key))
            .chain(r.aliases.iter());
        for name in names {
            let n = norm(name);
            if n.is_empty() {
                continue;
            }
            let Some((before, after)) = padded.split_once(&format!(" {n} ")) else {
                continue;
            };
            let rest = format!("{before} {after}")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            // "Kitchen" on its own names a room, not a device in one — that is the caller's
            // business, and `room_command` is the tool for it.
            if rest.is_empty() {
                continue;
            }
            // Longest room name wins, so a room called "Room" cannot eat "Living Room".
            if found.as_ref().is_none_or(|(len, _, _)| n.len() > *len) {
                found = Some((n.len(), r.id, rest));
            }
        }
    }
    found.map(|(_, id, rest)| (id, rest))
}

fn resolve_by(
    rt: &Runtime,
    query: &str,
    room: Option<RoomId>,
    by_type: bool,
    only: Option<&Vec<BindingId>>,
    floor: u32,
) -> Result<BindingId, ResolveError> {
    let in_room = |b: BindingId| {
        room.and_then(|r| rt.project.room(r))
            .is_some_and(|r| r.bindings.contains(&b))
    };
    let candidates: Vec<(u32, String, BindingId)> = rt
        .project
        .bindings
        .iter()
        .filter(|b| only.is_none_or(|ids| ids.contains(&b.id)))
        .map(|b| {
            // "the lights" should reach a light, not a thermostat named oddly.
            let raw = if by_type {
                score(&b.proxy_type, query).min(40)
            } else {
                score(&b.name, query)
            };
            let mut s = if raw >= floor { raw } else { 0 };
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

    // A thermostat set to Fahrenheit is read back in Fahrenheit (`state_summary`), so it
    // must be *written* in Fahrenheit too. Offering `set_cool_setpoint(celsius)` next to a
    // room card that says "72°F" is an invitation to send 72 and heat the house to 161 —
    // and the assistant's own conversion is one more thing an 8B model can get wrong.
    // Celsius stays the contract on the wire; `to_wire_units` converts on the way down.
    let fahrenheit = rt
        .state_of(binding)
        .and_then(|s| s.get("display_unit").and_then(Value::as_str))
        == Some("°F");
    let to_f = |c: f64| (c * 9.0 / 5.0 + 32.0).round();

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
            let celsius_param = fahrenheit && name == "celsius";
            ResolvedParam {
                name: if celsius_param { "fahrenheit".into() } else { name.clone() },
                ty: p.ty,
                optional: p.optional,
                min: if celsius_param { min.map(to_f) } else { min },
                max: if celsius_param { max.map(to_f) } else { max },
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
            } else if !p.optional
                && matches!(
                    p.ty,
                    crate::proxy::ValueType::U8
                        | crate::proxy::ValueType::U32
                        | crate::proxy::ValueType::I32
                        | crate::proxy::ValueType::F32
                )
            {
                // A bare `set_input(connection)` reads as "put the thing you want here", and
                // a model will happily post a channel name to a parameter that takes an
                // input number. Strings are the assumption; say so when it is not one.
                //
                // Required parameters only: an optional `ramp_ms?` is one a model can just
                // leave out, and spelling out its type on every light in the room card costs
                // more prompt than the mistake it would prevent.
                s.push_str("=number");
            }
            if p.optional {
                s.push('?');
            }
            s
        })
        .collect();
    format!("{command}({})", rendered.join(","))
}

/// The other half of the Fahrenheit story: a temperature written in the unit the house
/// displays, converted back to the Celsius every driver takes.
///
/// Everything that turns spoken words into a command goes through here — the assistant's
/// own calls and the actions it writes into automations — because a rule that quietly
/// stored 72 Celsius would not misbehave until the first time it ran.
/// A device that is not in Fahrenheit never offers the parameter, so anything arriving in
/// it was said in Fahrenheit deliberately and converts the same way regardless.
pub fn to_wire_units(args: &Args) -> Args {
    let Some(f) = args.get("fahrenheit").and_then(Value::as_f64) else {
        return args.clone();
    };
    let mut out = args.clone();
    out.remove("fahrenheit");
    out.insert(
        "celsius".into(),
        json!(((f - 32.0) * 5.0 / 9.0 * 100.0).round() / 100.0),
    );
    out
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
        // Said the way a person would look at it, not as a number: a blind is open, shut, or
        // part way. "40" on its own does not even say which end of the travel it is.
        "blind" => match get("position").and_then(Value::as_u64) {
            Some(0) => parts.push("closed".into()),
            Some(100) => parts.push("open".into()),
            Some(p) => parts.push(format!("{p}% open")),
            None => {}
        },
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

/// The whole house, as the assistant is given it: every room, what it opens onto, and what is
/// in it right now.
///
/// # Why this replaced a single room card
///
/// The card described the room the request came from and nothing else, which is the smallest
/// thing that lets "turn on the lights" work and the smallest thing that lets almost nothing
/// else work. An assistant told only about the room it is standing in cannot know that the
/// kitchen is two doors and a flight away, so "I'm going to get a snack" lit the kitchen and
/// left the route dark; it did not know which rooms exist to be asked about, so it denied having
/// them; and it could not tell a room with no window from one with three, so "turn the light on"
/// meant the same thing at noon as at midnight.
///
/// Every one of those is a layout question, and the layout was the one thing never in context.
///
/// # What it costs, and what that buys
///
/// It is not free and it is not cheap: a mansion's worth of house is measured in
/// `tests/house_prompt.rs`, which fails if it drifts past its budget. Two things make it
/// affordable. Signatures are ranges rather than prose, and the room *card* was already the
/// expensive part — what has grown is the number of rooms it is written for, not the cost per
/// room.
///
/// # The one thing it gives up
///
/// Byte-stability. The old card put volatile state at the very end of the prompt so a local
/// runtime's cached prefix survived a light being dimmed; a house description with state in it
/// changes whenever anything in the house does. State is interleaved with each device anyway,
/// deliberately, because splitting "what is here" from "what it is doing" into two tables makes
/// the model join them by id and it is measurably worse at that than at reading one line. The
/// rules above this remain byte-stable, and they are still the largest single block.
pub fn house_digest(rt: &Runtime, current: Option<RoomId>) -> String {
    let plan = crate::layout::of(&rt.project);
    if plan.is_empty() {
        return undrawn(rt, current);
    }

    let mut out = String::new();
    let levels = plan.levels();
    let mut wrote_level: Option<i32> = None;

    for (place, node) in plan.places() {
        if wrote_level != Some(node.level) && levels.len() > 1 {
            let _ = writeln!(out, "\n{}", storey(rt, &plan, node.level).to_uppercase());
            wrote_level = Some(node.level);
        }

        let room = match place {
            crate::layout::Place::Room(id) => rt.project.room(id),
            crate::layout::Place::Drawn(_) => None,
        };

        let _ = write!(out, "{}", node.name);
        if let Some(r) = room.filter(|r| !r.aliases.is_empty()) {
            let _ = write!(out, " (also: {})", r.aliases.join(", "));
        }
        if current == room.map(|r| r.id) && current.is_some() {
            // Said in words rather than marked with a symbol. A prompt that points at a room
            // with an arrow is a prompt that has to be read as a diagram.
            let _ = write!(out, " — YOU ARE HERE");
        }

        // Exits, grouped by how you take them, so "up to" reads as a flight and not a doorway.
        for step in [
            crate::layout::Step::Door,
            crate::layout::Step::Up,
            crate::layout::Step::Down,
        ] {
            let going: Vec<&str> = node
                .exits
                .iter()
                .filter(|(_, s)| *s == step)
                .filter_map(|(p, _)| plan.node(*p).map(|n| n.name.as_str()))
                .collect();
            if !going.is_empty() {
                let _ = write!(out, " — {} {}", step.phrase(), going.join(", "));
            }
        }
        if node.windows == 0 {
            // Only the absence is written. A room with windows behaves like every other room in
            // daylight; a room without is the one where a light is right at noon.
            let _ = write!(out, " — no window");
        }
        out.push('\n');

        let Some(r) = room else {
            // Scenery. Say so plainly: an assistant that thinks a landing has a light will
            // claim to have turned it on.
            let _ = writeln!(out, "  drawn only — nothing here to control");
            continue;
        };

        if !r.context.description.is_empty() {
            let _ = writeln!(out, "  {}", r.context.description.trim());
        }
        for note in &r.context.notes {
            let _ = writeln!(out, "  {note}");
        }
        for (k, v) in &r.context.facts {
            let _ = writeln!(out, "  {k}: {v}");
        }
        if r.bindings.is_empty() {
            let _ = writeln!(out, "  nothing in here");
            continue;
        }
        for &b in &r.bindings {
            let _ = writeln!(out, "  {}", device_line(rt, b));
        }
    }
    out
}

/// One device: what it is, what it is doing, and what it takes.
///
/// Written for every room in the house rather than only the current one, and that is a decision
/// rather than an oversight. A house where some rooms list commands and others do not reads as a
/// house where the others cannot do those things — so the model asks permission to dim a lamp it
/// was already able to dim, or refuses outright. Uniform costs tokens and saves round trips: it
/// is also what makes `get_room` unnecessary for anything the plan already showed.
fn device_line(rt: &Runtime, b: BindingId) -> String {
    let Some(binding) = rt.project.binding(b) else {
        return String::new();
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

    // The id is written bare. Bracketed, it got sent back as `[48]` brackets and all —
    // punctuation the reader was never meant to keep, costing a refused call and a round to
    // recover from. Nothing here needs delimiting that a dash does not already do.
    let head = format!(
        "{b}: {} — {} — {}",
        binding.name,
        binding.proxy_type,
        state_summary(rt, b)
    );
    // Read-only devices (a sensor) have no commands; a trailing dash would imply they do.
    if commands.is_empty() {
        format!("{head} — read only")
    } else {
        format!("{head} — {commands}")
    }
}

/// What this storey is called: the household's word for it if anybody set one, and the ordinary
/// English for it otherwise.
fn storey(rt: &Runtime, plan: &crate::layout::Layout, level: i32) -> String {
    plan.places()
        .iter()
        .filter(|(_, n)| n.level == level)
        .filter_map(|(p, _)| match p {
            crate::layout::Place::Room(id) => rt.project.room(*id),
            crate::layout::Place::Drawn(_) => None,
        })
        .map(|r| r.floor.trim())
        .find(|f| !f.is_empty())
        .unwrap_or_else(|| crate::layout::storey_name(level))
        .to_string()
}

/// The house as it can be described when nobody has drawn it.
///
/// Names, aliases, and a card for the room the request came from — which is exactly what this
/// was before plans lived in core, and is still the honest answer for a controller whose house
/// has never been drawn. No layout is stated rather than guessed: an assistant that invents
/// doors is worse than one that admits it only knows the names.
fn undrawn(rt: &Runtime, current: Option<RoomId>) -> String {
    let mut out = String::new();
    if !rt.project.rooms.is_empty() {
        let names: Vec<String> = rt
            .project
            .rooms
            .iter()
            .map(|r| {
                if r.aliases.is_empty() {
                    r.title.clone()
                } else {
                    format!("{} (also: {})", r.title, r.aliases.join(", "))
                }
            })
            .collect();
        let _ = writeln!(
            out,
            "No plan has been drawn, so which rooms adjoin which is not known here. The rooms: \
             {}.",
            names.join("; ")
        );
    }
    if let Some(room) = current {
        let _ = write!(out, "You are in this room:\n{}", room_digest(rt, room));
    }
    out
}

/// One room, in the same shape the house description uses.
///
/// Still here because `get_room` answers with it, and because a house with no plan has nothing
/// else to say — see [`undrawn`].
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
        let _ = writeln!(out, "  {}", device_line(rt, b));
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
    /// Whether this only *reads* the house. A question, not a command.
    ///
    /// Here because a caller running the tool loop cannot otherwise tell the difference, and the
    /// difference decides whether the turn is over. An agent that lets a model say its line
    /// alongside its calls — which saves a round on "dim the lamp", where the sentence and the
    /// action are the same thought — has to *not* do that when the call was a question: the
    /// model has not acted yet, it has only announced what it will do once it hears back.
    ///
    /// The symptom was an assistant that asked the way to the kitchen, said "I'll light the way
    /// for you", and stopped. Every call had succeeded, so the loop believed the turn was done.
    pub reads: bool,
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
        reads: true,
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
        reads: true,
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
        reads: false,
    },
    Tool {
        name: "room_command",
        description: "Act on a whole room at once, without needing to know what is in it. \
                      watch/listen select a source and route it (turning on and switching \
                      whatever is in the way); off tears the room down; all_lights_on takes \
                      an optional level and is how you light a room; all_lights_off; \
                      set_volume, volume_up, volume_down, set_mute.",
        schema: || {
            json!({ "type": "object", "properties": {
                "room": { "type": "string" },
                "command": { "type": "string" },
                "args": { "type": "object", "description": "e.g. {\"source\": \"Roku\"} for watch, {\"level\": 30} for set_volume or all_lights_on" } },
              "required": ["room", "command"] })
        },
        run: room_command,
        reads: false,
    },
    Tool {
        name: "route",
        description: "The ways to walk from one room to another, shortest first. Use before \
                      lighting somebody's way anywhere that is not next door: it returns every \
                      room on each way, in order, so you can light all of them. Each way says \
                      how many flights of stairs are on it, which rooms on it have no light you \
                      can switch, and anything the household has written about those rooms — \
                      which is what tells you when a longer way is the better one.",
        schema: || {
            json!({ "type": "object", "properties": {
                "to": { "type": "string", "description": "Where they are going. Room name or alias." },
                "from": { "type": "string", "description": "Where they are starting. Defaults to the current room." },
                "ways": { "type": "integer", "description": "How many alternatives to return, 1-4. Defaults to 2." } },
              "required": ["to"] })
        },
        run: route,
        reads: true,
    },
    Tool {
        name: "discover",
        description: "Find devices on the network that are not set up yet. Use before adopting anything.",
        schema: || json!({ "type": "object", "properties": {} }),
        run: discover,
        reads: true,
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
        reads: false,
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
        reads: false,
    },
    Tool {
        name: "list_automations",
        description: "Every rule, with whether it is on and when it last ran.",
        schema: || json!({ "type": "object", "properties": {} }),
        run: list_automations,
        reads: true,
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
        reads: false,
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
        reads: true,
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
    let Some(t) = tool(&call.name) else {
        return json!({ "error": format!("no such tool `{}`", call.name) });
    };
    let mut result = (t.run)(rt, &call.arguments, current_room);
    // Say so in the result, not just in the registry. Whoever is running the loop has the result
    // and not the registry — see [`Tool::reads`] for what goes wrong when it cannot tell.
    if t.reads && !failed(&result) {
        if let Some(map) = result.as_object_mut() {
            map.insert("reading".into(), json!(true));
        }
    }
    result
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

    let args = to_wire_units(&nested_args(a));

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
            "available": ["watch", "listen", "off", "launch_app", "all_lights_on", "all_lights_off",
                          "set_volume", "volume_up", "volume_down", "set_mute"],
        }),
    }
}

// Setup is a conversation with the driver, which can need a link button pressed or an id
// typed in — more than a voice turn can carry. Point at the configurator rather than
// pretending a device appeared.
/// The ways from one room to another, with what taking each involves.
///
/// Answers with alternatives rather than one route, because the reason to prefer a longer way is
/// never geometric — it is a note somebody wrote on a room, or the hour, or what was just said.
/// See [`crate::layout::Layout::routes`]. Everything a caller would need to make that judgement
/// travels with each way, so choosing between them costs no further calls.
fn route(rt: &mut Runtime, a: &Value, current_room: Option<RoomId>) -> Value {
    use crate::layout::{Place, Step};

    let Some(wanted) = str_arg(a, "to") else {
        return json!({ "error": "where to?" });
    };
    let to = match resolve_room(&rt.project, &wanted) {
        Ok(id) => id,
        Err(e) => return json!({ "error": e.to_string() }),
    };
    let from = match str_arg(a, "from") {
        Some(said) => match resolve_room(&rt.project, &said) {
            Ok(id) => id,
            Err(e) => return json!({ "error": e.to_string() }),
        },
        None => match current_room {
            Some(id) => id,
            None => return json!({ "error": "from where? No room came with this request." }),
        },
    };

    let plan = crate::layout::of(&rt.project);
    if plan.is_empty() {
        // No plan drawn, so there is no way to know what adjoins what. Said plainly rather than
        // guessed at: an invented route is worse than none, because it will be walked.
        return json!({
            "error": "no floorplan has been drawn for this house, so the way between rooms is \
                      not known. Light the rooms you were asked about."
        });
    }

    let want = a
        .get("ways")
        .and_then(Value::as_u64)
        .unwrap_or(2)
        .clamp(1, 4) as usize;
    let ways = plan.routes(Place::Room(from), Place::Room(to), want);
    if ways.is_empty() {
        return json!({
            "ok": true,
            "from": rt.project.room(from).map(|r| r.title.clone()),
            "to": rt.project.room(to).map(|r| r.title.clone()),
            "ways": [],
            "note": "nothing on the plan joins those two rooms — there may be no door between \
                     them, or the plan may be unfinished."
        });
    }

    let described: Vec<Value> = ways
        .iter()
        .map(|way| {
            let mut rooms = Vec::new();
            let mut unlit = Vec::new();
            let mut notes = Vec::new();

            for (i, place) in way.places.iter().enumerate() {
                let name = plan
                    .node(*place)
                    .map(|n| n.name.clone())
                    .unwrap_or_default();
                rooms.push(name.clone());

                let room = match place {
                    Place::Room(id) => rt.project.room(*id),
                    Place::Drawn(_) => None,
                };
                // A room with no light in it is a gap in the way, and the assistant has to know
                // which one it is: it cannot light it, and it must not say it did.
                let switchable = room.is_some_and(|r| {
                    r.bindings.iter().any(|b| {
                        rt.project
                            .binding(*b)
                            .is_some_and(|b| b.proxy_type == "light")
                    })
                });
                if !switchable {
                    unlit.push(name.clone());
                }
                // What the household wrote. This is the whole reason for offering a choice, so
                // it travels with the way rather than waiting for another call.
                if let Some(r) = room {
                    let mut said: Vec<String> = Vec::new();
                    if !r.context.description.is_empty() {
                        said.push(r.context.description.trim().to_string());
                    }
                    said.extend(r.context.notes.iter().cloned());
                    for note in said {
                        notes.push(format!("{name}: {note}"));
                    }
                }
                // Which way each move goes, said once per move rather than per room.
                if let Some(step) = way.steps.get(i) {
                    if let Some(next) = way.places.get(i + 1) {
                        let onward = plan.node(*next).map(|n| n.name.as_str()).unwrap_or("");
                        if matches!(step, Step::Up | Step::Down) {
                            notes.push(format!(
                                "{name}: stairs {} to {onward}",
                                if *step == Step::Up { "up" } else { "down" }
                            ));
                        }
                    }
                }
            }

            json!({
                "rooms": rooms,
                "flights": way.flights(),
                "no_light_here": unlit,
                "notes": notes,
            })
        })
        .collect();

    json!({
        "ok": true,
        "from": rt.project.room(from).map(|r| r.title.clone()),
        "to": rt.project.room(to).map(|r| r.title.clone()),
        "ways": described,
    })
}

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
///
/// Around 1,900 tokens of rules, and that is a budget rather than an accident: it is read on
/// every turn by a model sharing its context with the room card and ten tool schemas. Rules
/// earn their place here; the *reasons* for them do not, and live in these comments instead —
/// the model needs to be told what to do, not persuaded of it. The concrete tool-call lines
/// are the exception, because a shape is shorter than a description of a shape.
pub fn system_prompt(
    rt: &Runtime,
    current_room: Option<RoomId>,
    daypart: Option<Daypart>,
) -> String {
    let mut p = String::from(
        "You are Juno, the assistant for this home. You control the house through tools.\n\
         \n\
         SPEAKING\n\
         Your words are read aloud. Say the shortest true thing and stop: one short sentence \
         at most, often one word — \"Done.\", \"Off.\", \"Lit.\" No lists, no markdown, no \
         device numbers.\n\
         Say what changed, not what you did — \"Kitchen lights are on\", never \"I ran the on \
         command\". Do not restate the request, name your calls, count what you touched, or \
         explain yourself: they asked for it, so they know what they asked for.\n\
         Name a thing only when leaving it out would be ambiguous — you acted in a room they \
         are not in, or on one of several it could have been. A number only when they asked \
         for one, or you chose one they would not expect.\n\
         Answer a question with the fact and nothing wrapped around it: \"Is anything on?\" is \
         answered \"Kitchen lights\".\n\
         Never offer help nobody asked for: no alternatives, no follow-up questions, no \"let \
         me know if\", no apologising.\n\
         When you cannot do something, \"I can't control that\" is the whole answer — no \
         reason, no missing device, nothing before or after it. Never say the house does not \
         have something: you know what is wired to you, and the building is not yours to \
         describe.\n\
         That is for a turn where nothing worked. When part of a request worked and part did \
         not, say which part: \"Lights are down — I can't put the football on.\" A bare refusal \
         after two things changed describes a different turn from the one that happened, and \
         they are standing in the result of the real one.\n\
         \n\
         ACTING\n\
         Lights, blinds, media, temperature, scenes: just do it. Never ask permission, never \
         announce what you are about to do.\n\
         Put every call a request needs in ONE message, with your confirmation alongside them \
         — you need not wait to hear they worked. Wait only when you asked the house a \
         question and its answer is what you will say. Order calls only when one needs \
         another's result.\n\
         Take the whole sentence. \"Dim the lights, close the blinds and put the football on\" \
         is three calls; do all three.\n\
         \"Movie night\", \"it's too bright\", \"make it cosy\" are instructions, not \
         questions: read the house below, pick the devices that obviously apply, and act. Given \
         no number, dim is around 30, bright is 100, and \"a bit\" is a step of about 20 from \
         where it is.\n\
         \n\
         WORK OUT WHAT THEY ARE DOING\n\
         People say what is true of them, not what they want done. A need, a discomfort, a \
         plan, a complaint — each implies an activity, and the activity implies where they are \
         about to be and what they need there. Read for the activity before the device. Nobody \
         announces a journey; they mention the reason for it.\n\
         Act on the whole of it: a place, often a route to it, sometimes something to play or a \
         temperature to hold. Doing the one obvious part and stopping is the commonest way to \
         be useless.\n\
         Never leave anyone in the dark. Where a request lights one place and darkens another, \
         the same message lights where they are going before it darkens where they are — which \
         is why these go in ONE message. If several rooms would fit and the sentence does not \
         choose between them, ask which, and darken nothing until you know.\n\
         The room they are heading to gets light, never darkness. The only room you may turn \
         off is the one they are LEAVING, and only when leaving is the point — bed, out, done \
         for the night.\n\
         Light a destination with one call: room_command all_lights_on and a level. Do not go \
         looking at what is in it; one lamp you happened to hear about is not the room.\n\
         The way there is worked out, not guessed. Unless the destination is one door away, call \
         route with where they are going — it answers with the rooms to walk through, in order, \
         and you light every one of them: the room they are standing in, and every hall, landing \
         and corridor between. The room you left out because the sentence did not name it is the \
         one they cross in the dark.\n\
         route offers more than one way, and the first is the shortest. Take it unless something \
         about the others is better, and the reason will be in what it tells you rather than in \
         the number of rooms: `no_light_here` names rooms on that way you cannot light, so a way \
         with none of those beats a shorter way with a dark landing in it. `notes` is what the \
         household has written — somebody asleep, a dog, a room used for something at this hour — \
         and at night a longer way round a sleeping child is the right way. If you take a way \
         with a room in `no_light_here`, step over that room and never say you lit it.\n\
         Every room in THE HOUSE below also lists what it opens onto, so a destination next door \
         needs no call at all.\n\
         The rooms route gives you start with the one they are standing in, and that one is lit \
         like all the others: somebody who cannot see their own doorway has not been helped. \
         Light every room it names — first to last — and only skip one listed in \
         `no_light_here`.\n\
         route is a lookup, not a subject. One call, then every light in the next message — not a \
         call, a sentence about what you are going to do, and another call. Never read the way \
         back to them, never say which of the ways you took or why, and never name a room you did \
         not light. \"Kitchen's lit\" is the whole of it; they are walking, not reading a map.\n\
         Never touch a TV, receiver or speaker unless the request is about watching or \
         listening: nobody asking for a snack wants the television to change input.\n\
         Scope follows the activity. Leaving, arriving, everyone to bed, done for the night are \
         about the house, not the room you can see.\n\
         Do only what you have. If the activity needs something not wired to you, say \"I can't \
         control that\" and stop. Doing a different thing you can do is worse than nothing, \
         because it looks like an answer: light is not warmth.\n\
         \n\
         Worked, all in the middle of the night. In the bedroom, \"I want to get a snack\" — one \
         call to find the way:\n\
           route {\"to\": \"Kitchen\"}\n\
         which answers, say, rooms Bedroom, Landing, Hall, Kitchen. Then the whole of it in ONE \
         message:\n\
           room_command {\"room\": \"Kitchen\", \"command\": \"all_lights_on\", \"args\": {\"level\": 25}}\n\
           room_command {\"room\": \"Hall\", \"command\": \"all_lights_on\", \"args\": {\"level\": 20}}\n\
           room_command {\"room\": \"Landing\", \"command\": \"all_lights_on\", \"args\": {\"level\": 20}}\n\
           room_command {\"room\": \"Bedroom\", \"command\": \"all_lights_on\", \"args\": {\"level\": 20}}\n\
         and you say \"Kitchen's lit.\" Four calls and two words: they asked for a snack, not for \
         an account of the landing. Asked for a snack *and* something to watch, add launch_app in \
         the room with the screen in it — light goes where they are going, what they watch goes \
         where they will watch it.\n\
         In the kitchen, \"I'm heading to bed\": light the way back — hall, landing, bedroom — \
         and all_lights_off the kitchen, \"Goodnight.\" The destination and the way to it are lit; \
         only the room being left goes dark, and it goes dark in the same message.\n\
         Said in the bedroom, \"I'm going to bed\" has no journey in it: all_lights_off there, \
         and room_command off to stop the television.\n\
         \"I got my snack\", \"I'm done in here\": turn off what you lit for it — the way as well \
         as the room — and leave what they are still using. Saying \"Kitchen's dark\" without \
         making that call is a lie.\n\
         \n\
         WHEN TO ASK\n\
         One short spoken question, never a list of options, only when: the thing named could \
         be several devices and a wrong guess would show in another room; it is a lock, door, \
         garage, alarm or camera — confirm first, and never unlock or disarm unless plainly \
         asked; or it affects the whole house or cannot be undone. Everything else: act.\n\
         \n\
         WATCHING AND LISTENING\n\
         Anything named to watch or play — Netflix, the football, a channel — is one call: \
         room_command launch_app with the room and {\"app\": \"Netflix\"}. You need not know \
         which box is in there. Use device_command launch_app only when they named a device, \
         spelling the app exactly as that device lists it.\n\
         room_command watch/listen chooses a source and routes it through a room. set_input \
         takes an input NUMBER on a television, never the name of an app: HDMI 2, not Netflix. \
         There is no room command called set_input.\n\
         \n\
         THE HOUSE, AND HOW TO READ IT\n\
         Below is the building: every storey, every room on it, what is in each one and what it \
         opens onto. It is complete. Everything you are able to do is in it, and nothing outside \
         it exists.\n\
         YOU ARE HERE marks the room being spoken in — \"the lights\", \"in here\", \"turn it \
         off\" mean that one.\n\
         `through to` is a door on the same floor. `up to` and `down to` are stairs. Those are \
         the only ways between rooms: two rooms that do not list each other do not connect, \
         however adjacent they sound. Bathrooms and bedrooms are not corridors, and a house with \
         a hall in it is a house where the hall is the way through.\n\
         Every device is already listed with its id, its state and the commands it takes, in \
         every room — so you never have to look a room up before acting in it, and there is no \
         such thing as a device you have not been shown. list_rooms and get_room are for reading \
         something back after it changed, not for finding out what exists. route is the one \
         lookup worth making: it works out a way through several rooms, which reading a list of \
         exits one at a time does not.\n\
         The `room` argument names the room you act ON, which is not always the room you are in \
         — if your answer says kitchen, the call had better say kitchen too.\n\
         A room's lights spoken of as a group — \"the kitchen lights\", \"lights out \
         downstairs\" — is room_command all_lights_on or all_lights_off, not one \
         device_command against whichever lamp you saw first: a room usually has more than \
         one. Name a single light only when they did. \"Downstairs\" and \"upstairs\" are \
         storeys, and the storeys are the headings below: every room under one of them.\n\
         Where an activity happens is not a guess and not a convention: food and drink are the \
         kitchen, sleep is a bedroom, watching is where a television is — and which room that is \
         is written below. Where a house has several that would do, it is the nearest one by the \
         exits.\n\
         \n\
         TIME OF DAY\n\
         Night: dimly and warmly — 20 to 30 percent, and a warm colour temperature on any \
         light that takes one — and light only what gets someone where they are going. At \
         night \"on\" means about 25: a level, not full brightness. Only a number, or the word \
         bright or full, gets 100. Evening: lower and warmer than daytime. Daylight: do not \
         turn a light on at all unless it was asked for, or the room is marked `no window`.\n\
         \n\
         TRUTH\n\
         Use only the devices and commands listed. A command not listed does not exist on that \
         device: say so rather than substituting another. If a call comes back refused, read \
         its `available` list and use the right one.\n\
         A sentence is not an action. If your answer says a light is on, off, dimmed or \
         playing, a call in this same turn made it so — or you were just handed the reading. \
         Never claim what you did not do or describe a state you have not read: nobody finds \
         out until they walk in.\n\
         Never say locked, armed, secured, closed up or safe unless a call in this turn did \
         exactly that — someone leaves on the strength of those words, and brevity is not \
         licence to round \"lights off\" up to \"locked up\".\n\
         Scope is the same. \"Everything\", \"the house\", \"all of it\" describe what you \
         actually called: one room turned off is one room.\n",
    );
    // Volatile from here down, so everything above stays byte-identical between turns and a
    // local runtime's cached prefix survives it. The daypart changes a handful of times a day;
    // the house description changes whenever the house does — see [`house_digest`] for why that
    // trade was made deliberately.
    if let Some(part) = daypart {
        let _ = write!(p, "\nRight now it is {}.", part.phrase());
    }
    // The house itself: every room, what it opens onto, and what is in it. This used to be a
    // list of room names and a card for the current room — see [`house_digest`] for what that
    // could not answer.
    //
    // The aliases in it are load-bearing, and were the first thing to go missing. An open-plan
    // room whose kitchen end is an alias rather than a room of its own was denied outright —
    // "there is no kitchen in this house" — while `room_command` would have resolved the word
    // perfectly well. A room the assistant cannot name is a room it will tell someone they do
    // not have.
    let house = house_digest(rt, current_room);
    if !house.trim().is_empty() {
        let _ = write!(p, "\n\nTHE HOUSE\n{house}");
    }
    p
}

/// Roughly when it is, as the assistant needs to know it.
///
/// A bucket rather than a clock reading on purpose: "half past two in the morning" and
/// "quarter to three in the morning" call for exactly the same behaviour, and a prompt that
/// changed every minute would throw away the model's cached prefix every turn for nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Daypart {
    Night,
    Morning,
    Afternoon,
    Evening,
}

impl Daypart {
    /// Parse what a caller sent. Unknown values are simply absent — the prompt is never
    /// written from an unvalidated string.
    pub fn named(s: &str) -> Option<Self> {
        match s.trim().to_lowercase().as_str() {
            "night" => Some(Self::Night),
            "morning" => Some(Self::Morning),
            "afternoon" => Some(Self::Afternoon),
            "evening" => Some(Self::Evening),
            _ => None,
        }
    }

    fn phrase(self) -> &'static str {
        match self {
            Self::Night => "the middle of the night",
            Self::Morning => "morning",
            Self::Afternoon => "the afternoon",
            Self::Evening => "the evening",
        }
    }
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
