//! The AI tool surface.
//!
//! The model is told *what commands exist*, never how they are carried out. It does not know
//! a relay from a Zigbee mesh from a 38 kHz burst, and it must not: the same `light.on` is an
//! HTTP PUT in one house and `#OUTPUT,7,1,100` in another.
//!
//! # Why this is so small
//!
//! A dozen or so tools, not four hundred. Because every device already speaks a proxy contract,
//! the model needs one vocabulary rather than one per vendor. Adding a Lutron dimmer to a house
//! that had Hue adds *nothing* to the prompt.
//!
//! # What the model is not allowed to do
//!
//! Author a rule out of thin air, and invent a habit. `create_automation` and
//! `update_automation` compile what a person just asked for, and are validated against the proxy
//! contracts before anything is stored. `list_suggestions` returns candidates that
//! [`crate::house::insight`] worked out in Rust from history — the model phrases them and takes
//! an answer, and cannot manufacture one. Both halves matter: a rule authored wrongly runs at
//! 2am, and a habit asserted without evidence is the assistant telling the household what it
//! does.
//!
//! # The token budget
//!
//! The model runs locally on a fanless box, so context is the scarce resource:
//!
//! - Only the **current room** goes in the prompt. The rest of the house is a tool call away.
//! - Digests are **rebuilt per query**. Cheap at house sizes, and the prefix above the daypart
//!   line is byte-identical between turns, so the local runtime's KV cache survives anyway. This
//!   used to claim a cache that was never written; a comment describing protection that is not
//!   there is worse than no comment.
//! - Command signatures are **names and ranges**, not prose. The `doc` fields exist for the
//!   docs site and the UI, and are stripped here.
//! - History never enters context raw — see `query_history`, which answers in aggregates.

use crate::driver::Args;
use crate::driver::DeviceId;
use crate::floorplan::{Going, ItemKind};
use crate::house::automation::Action;
use crate::house::command::{Command, Issued};
use crate::house::project::{BindingId, Project, RoomId};
use crate::runtime::{Cause, Runtime, Surface};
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
    Ambiguous {
        query: String,
        matches: Vec<String>,
    },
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
/// How alike two single words have to be to count as the same one.
///
/// Tuned against the pairs that matter rather than picked round: it has to take `light` for
/// `lights` (0.97), `lmap` for `lamp` (0.93) and `thermostt` for `thermostat` (0.98), while
/// refusing `kitten` for `kitchen` (0.89) and `censor` for `sensor` (0.89). Those last two are
/// why it sits this high — a near-miss here does not fail, it turns on the wrong thing in
/// someone's house. The cost is that a phonetic misspelling like `lites` (0.86) is missed,
/// which is the right side to be wrong on.
const SAME_WORD: f64 = 0.92;

/// Score a candidate name against a query. Exact beats prefix beats substring beats
/// word-overlap; 0 means no match at all.
///
/// The bands are load-bearing, not decorative. [`resolve_device`] passes a floor of 60 to mean
/// "a real name, not a passing word", and [`resolve_by`] caps a match-by-type at 40 — so the
/// fuzzy tier has to stay below 60, and the three above it have to stay exact comparisons.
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
    // Words in common — but tolerant of a plural or a slip of a finger, which an equality test
    // is not. Jaro-Winkler is the standard measure for short human-typed strings: it weighs a
    // shared opening heavily, which is how a mistyped device name usually goes wrong.
    let cw: Vec<&str> = c.split(' ').collect();
    let shared = q
        .split(' ')
        .filter(|w| w.len() > 2 && cw.iter().any(|c| strsim::jaro_winkler(c, w) >= SAME_WORD))
        .count();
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

fn resolve_room_with_floor(
    project: &Project,
    query: &str,
    floor: u32,
) -> Result<RoomId, ResolveError> {
    // A current household name is authoritative. In particular, it must beat a former-title
    // alias retained by some other room after a rename.
    let current_titles: Vec<_> = project
        .rooms
        .iter()
        .filter(|room| score(&room.title, query) == 100)
        .map(|room| (100, room.title.clone(), room.id))
        .collect();
    if !current_titles.is_empty() {
        return best(query, current_titles);
    }

    // Aliases are household vocabulary too, but only after current titles. Stable room keys are
    // intentionally absent: Hue and other imports own those identifiers, and a rename does not
    // turn their stale value into something the house should answer to.
    let exact_aliases: Vec<_> = project
        .rooms
        .iter()
        .filter(|room| room.aliases.iter().any(|alias| score(alias, query) == 100))
        .map(|room| (100, room.title.clone(), room.id))
        .collect();
    if !exact_aliases.is_empty() {
        return best(query, exact_aliases);
    }

    let candidates: Vec<_> = project
        .rooms
        .iter()
        .map(|room| {
            let alias_score = room
                .aliases
                .iter()
                .map(|alias| score(alias, query))
                .max()
                .unwrap_or(0);
            (
                score(&room.title, query).max(alias_score),
                room.title.clone(),
                room.id,
            )
        })
        .filter(|(score, _, _)| *score >= floor)
        .collect();
    best(query, candidates)
}

pub fn resolve_room(project: &Project, query: &str) -> Result<RoomId, ResolveError> {
    resolve_room_with_floor(project, query, 1)
}

/// Find a room by name, taking strong matches only.
///
/// The counterpart to [`resolve_room`], and the same argument as [`resolve_device_exactly`]
/// one level up: a *person* saying "the den" should reach the living room, but a machine
/// naming a room is not being loose, it is quoting.
///
/// This exists for the one caller that acts on a miss by **creating** a room — importing a
/// system that already has them. Under shared-word scoring `Living Room` matches
/// `Living Room Closet` at 60, and an import would file forty devices in a cupboard with
/// nothing on screen to say so. Taking exact, prefix or substring only means the worst case
/// is a duplicate room somebody merges in one click.
pub fn resolve_room_exactly(project: &Project, query: &str) -> Result<RoomId, ResolveError> {
    resolve_room_with_floor(project, query, 60)
}

/// How well a binding's installer-authored item aliases match a phrase.
///
/// Aliases live on the physical device so a sensor with several proxy bindings remains one
/// authored item. Resolution still returns a binding, which lets the usual ambiguity handling
/// ask when one alias genuinely names more than one controllable surface.
fn item_alias_score(rt: &Runtime, binding: BindingId, query: &str) -> u32 {
    rt.project
        .binding(binding)
        .and_then(|b| rt.project.device(b.device))
        .map(|d| {
            d.context
                .aliases
                .iter()
                .map(|alias| score(alias, query))
                .max()
                .unwrap_or(0)
        })
        .unwrap_or(0)
}

fn item_has_exact_alias(rt: &Runtime, binding: BindingId, query: &str) -> bool {
    rt.project
        .binding(binding)
        .and_then(|b| rt.project.device(b.device))
        .is_some_and(|d| {
            d.context
                .aliases
                .iter()
                .any(|alias| norm(alias) == norm(query))
        })
}

/// Find a device by name, and only by name.
///
/// The counterpart to [`resolve_device`], which is generous on purpose: a person saying "kitchen
/// lights" should reach the kitchen's `Main Lights` even though the words barely overlap, because
/// being understood matters more than being literal.
///
/// A *machine* naming a device is the opposite case. When a proposer says `Porch Light` and this
/// house has no porch, the right answer is "there is no porch light" — not `Hall Light`, which is
/// what shared-word matching gives you and which would attach true evidence to the wrong routine.
/// So this takes strong matches only: exact, prefix, or substring, never a shared word.
pub fn resolve_device_exactly(rt: &Runtime, query: &str) -> Result<BindingId, ResolveError> {
    let candidates: Vec<(u32, String, BindingId)> = rt
        .project
        .bindings
        .iter()
        .map(|b| {
            (
                score(&b.name, query).max(item_alias_score(rt, b.id, query)),
                b.name.clone(),
                b.id,
            )
        })
        .filter(|(s, _, _)| *s >= 60)
        .collect();
    if candidates.is_empty() {
        return Err(ResolveError::NotFound(query.to_string()));
    }
    best(query, candidates)
}

/// Find a device by name, preferring the room the request came from.
pub fn resolve_device(
    rt: &Runtime,
    query: &str,
    room: Option<RoomId>,
) -> Result<BindingId, ResolveError> {
    // Model-facing room cards print stable binding ids as `[21]` and disambiguate duplicate
    // display names as `Screen (tv)`. Accept both exact spellings we emit. Previously the
    // resolver suggested `Screen (tv)` in its ambiguity error and then rejected that same text
    // on retry because only the bare name participated in scoring.
    if let Ok(binding) = query
        .trim()
        .trim_matches(&['[', ']'][..])
        .parse::<BindingId>()
        && rt.project.binding(binding).is_some()
    {
        return Ok(binding);
    }
    if let Some((name, kind)) = query.trim().strip_suffix(')').and_then(|query| {
        let (name, kind) = query.rsplit_once(" (")?;
        Some((name.trim(), kind.trim()))
    }) {
        let typed = rt
            .project
            .bindings
            .iter()
            .filter(|binding| {
                norm(&binding.name) == norm(name) && norm(&binding.proxy_type) == norm(kind)
            })
            .map(|binding| {
                let in_room = room
                    .and_then(|room| rt.project.room(room))
                    .is_some_and(|room| room.bindings.contains(&binding.id));
                (
                    100 + u32::from(in_room),
                    format!("{} ({})", binding.name, binding.proxy_type),
                    binding.id,
                )
            })
            .collect::<Vec<_>>();
        if !typed.is_empty() {
            return best(query, typed);
        }
    }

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
    // 0. Is something called exactly that?
    //
    // Before the room-name split below, because a name can contain a room's. A house with a
    // `Foyer` room and a bulb called `Foyer 1` splits that into the room plus the query `1` —
    // and `1` is answered by every bulb in the room whose name ends in a digit, which is all of
    // them when a bridge did the naming. Eight matches, a tie, and the assistant asking which
    // `1` you meant about a device you named in full.
    //
    // Only when exactly one thing is called that. Two devices sharing a name is the ambiguity
    // the rest of this function exists to resolve, and it is better at it than this is.
    let exact: Vec<BindingId> = rt
        .project
        .bindings
        .iter()
        .filter(|b| norm(&b.name) == norm(query) || item_has_exact_alias(rt, b.id, query))
        .map(|b| b.id)
        .collect();
    if let [only] = exact[..] {
        return Ok(only);
    }

    let (scope, query) = match room_named_in(&rt.project, query) {
        Some((named, rest)) => (Some(named), rest),
        None => (room, query.to_string()),
    };
    let scoped: Vec<BindingId> = scope
        .and_then(|r| rt.project.room(r))
        .map(|r| r.bindings.clone())
        .unwrap_or_default();

    let mut answer = resolve_by(rt, &query, scope, false, Some(&scoped), 0);
    for question in [(false, None, 60), (true, Some(&scoped), 0), (true, None, 0)] {
        // Ambiguity is an answer — two devices called the same thing is a question worth
        // asking — so only a plain miss moves on.
        let Err(ResolveError::NotFound(_)) = answer else {
            return answer;
        };
        // Questions 3 and 4 match on the *kind* of thing, and that is only safe once the rest of
        // the words are accounted for. "The lights" is a kind; "porch light" in a house with no
        // porch is a kind with a qualifier nothing in the house answers to, and matching it on
        // `light` alone turns on the hall.
        if question.0 && !accounted_for(rt, &query) {
            return Err(ResolveError::NotFound(query));
        }
        answer = resolve_by(rt, &query, scope, question.0, question.1, question.2);
    }
    answer
}

/// Whether every word of a request corresponds to something in this house.
///
/// The guard on kind matching, and the reason `"turn on the porch light"` is refused rather than
/// silently redirected. A word counts as accounted for if it appears in a room's title or aliases,
/// in a device's name, in a proxy type, or in the short list of words that are not about the house
/// at all — articles, politeness, and the words for *all of them*.
///
/// Getting this wrong in the strict direction costs a person one clarifying question. Getting it
/// wrong in the generous direction acts on the wrong device, which is the failure people describe
/// as the house being haunted — so this errs strict, and only for the fallback that has no name to
/// go on.
fn accounted_for(rt: &Runtime, query: &str) -> bool {
    const FILLER: &[&str] = &[
        "the", "a", "an", "all", "any", "every", "both", "please", "my", "our", "some", "s", "in",
        "on", "of", "and", "to", "here", "this", "that", "these", "those", "one", "two", "three",
        "up", "down", "off", "lights", "light",
    ];
    norm(query).split(' ').filter(|w| w.len() > 2).all(|word| {
        if FILLER.contains(&word) {
            return true;
        }
        let in_rooms = rt.project.rooms.iter().any(|r| {
            norm(&r.title).split(' ').any(|w| w == word)
                || r.aliases
                    .iter()
                    .any(|a| norm(a).split(' ').any(|w| w == word))
        });
        let in_devices = rt.project.bindings.iter().any(|b| {
            norm(&b.name).split(' ').any(|w| w == word)
                || norm(&b.proxy_type).split(' ').any(|w| w == word)
                || rt.project.device(b.device).is_some_and(|device| {
                    device
                        .context
                        .aliases
                        .iter()
                        .any(|alias| norm(alias).split(' ').any(|w| w == word))
                })
        });
        in_rooms || in_devices
    })
}

/// The room a request names, and what is left of the words once it is taken out.
///
/// "Kitchen lights" is not a device name: it is a room and a kind of thing. Taking the room
/// out of the words is what lets the rest be matched inside it.
fn room_named_in(project: &Project, query: &str) -> Option<(RoomId, String)> {
    let padded = format!(" {} ", norm(query));
    let mut found: Option<(usize, RoomId, String)> = None;

    for r in &project.rooms {
        let names = std::iter::once(&r.title).chain(r.aliases.iter());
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
                score(&b.name, query).max(item_alias_score(rt, b.id, query))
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
    pub ty: driver_sdk::proxy::ValueType,
    pub optional: bool,
    pub min: Option<f64>,
    pub max: Option<f64>,
    /// Allowed values, whether fixed in the contract or read off the device.
    pub values: Vec<String>,
    /// What to call each of `values`, where the value itself is not something to show anybody.
    /// An input is a number a project wired against — 1002 — and a person picking one is
    /// looking for HDMI 2. Empty when the values already read as words, which is most of them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub titles: Vec<String>,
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
        // A parameter this device does not honour is not offered: a Tapo dimmer takes
        // `set_level`, but its fade time lives in the switch's own settings, so a `ramp_ms`
        // box beside the slider was a control that did nothing. See `Param::requires`.
        .filter(|(_, p)| p.enabled(&caps))
        .map(|(name, p)| {
            // Values discovered from the device beat the ones written into the contract:
            // the contract cannot know what channels this Roku has installed.
            // `connections` is not a state key. The inputs a set actually has arrive over
            // `HostCall::Connections` and replace what the manifest guessed, so they are the
            // only honest answer to "which input" — and they are numbers, so they come with
            // names attached or nobody can pick one.
            let inputs = (p.values_from.as_deref() == Some("connections"))
                .then(|| {
                    rt.project
                        .binding(binding)
                        .map(|b| b.device)
                        .map(|device| {
                            rt.connections_of(device)
                                .iter()
                                .filter(|c| c.dir == driver_sdk::host::Direction::Consumer)
                                .map(|c| (c.id.to_string(), c.name.clone()))
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default()
                })
                .filter(|found: &Vec<_>| !found.is_empty());
            // `apps` is not read off the state key directly, though it is one. A set that can
            // launch an app and cannot list what it has — a VIZIO — reports nothing there, and
            // reading the raw key offered no channels at all, to the assistant or to any screen
            // that draws this parameter. `playable_apps` is the same answer a room's rail is
            // built from, so what can be asked for here and what is offered there agree.
            let from_device = p.values_from.as_ref().and_then(|key| {
                let names: Vec<String> = match key.as_str() {
                    "apps" => rt.playable_apps(binding),
                    _ => rt
                        .state_of(binding)?
                        .get(key)?
                        .as_array()?
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect(),
                };
                (!names.is_empty()).then_some(names)
            });
            let (min, max) = p.range(&caps);
            let celsius_param = fahrenheit && name == "celsius";
            ResolvedParam {
                name: if celsius_param {
                    "fahrenheit".into()
                } else {
                    name.clone()
                },
                ty: p.ty,
                optional: p.optional,
                min: if celsius_param { min.map(to_f) } else { min },
                max: if celsius_param { max.map(to_f) } else { max },
                // Discovered beats declared, and declared is already narrowed to this device:
                // offering a key the hardware does not have is how the assistant confidently
                // asks for something that can only be refused.
                values: inputs
                    .as_ref()
                    .map(|found| found.iter().map(|(id, _)| id.clone()).collect())
                    .or(from_device)
                    .unwrap_or_else(|| p.allowed(&caps)),
                titles: inputs
                    .map(|found| found.into_iter().map(|(_, name)| name).collect())
                    .unwrap_or_default(),
                doc: p.doc.clone(),
            }
        })
        .collect()
}

/// Every parameter of a *notification*, narrowed the way [`params`] narrows a command's.
///
/// Firing a press by hand needs the same schema pressing a button needs — which key, how far a
/// dial turned — and until commissioning could do that, nothing outside the automation editor
/// had any use for it, so it was never sent.
///
/// Simpler than [`params`] on purpose. `values_from` reads the *device's* state to discover a
/// list, and a notification's parameter is a thing the device is about to say rather than a
/// choice being offered to it; the Fahrenheit rewrite is a display concern belonging to setpoints
/// somebody types. Ranges still resolve against capabilities, which is the one that matters here:
/// it is what makes `key` stop at the number of keys this remote has.
pub fn event_params(rt: &Runtime, binding: BindingId, event: &str) -> Vec<ResolvedParam> {
    let Some(contract) = rt.contract_of(binding) else {
        return Vec::new();
    };
    let Some(sig) = rt
        .proxies
        .get(&contract.proxy_type)
        .and_then(|p| p.notifications.get(event))
    else {
        return Vec::new();
    };
    let caps = contract.caps.clone();

    sig.params
        .iter()
        .map(|(name, p)| {
            let (min, max) = p.range(&caps);
            ResolvedParam {
                name: name.clone(),
                ty: p.ty,
                optional: p.optional,
                min,
                max,
                values: p.values.clone(),
                titles: Vec::new(),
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
                    driver_sdk::proxy::ValueType::U8
                        | driver_sdk::proxy::ValueType::U32
                        | driver_sdk::proxy::ValueType::I32
                        | driver_sdk::proxy::ValueType::F32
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
/// What it is like outside, in a sentence, or `None` if this house cannot tell.
///
/// An ordinary binding read like any other — the weather proxy exists so that the outside world is
/// not a special case (see `proxies/weather.toml`). Rendered rather than dumped as state because
/// this goes into a prompt: "12°C, raining, 6 to 14 tomorrow" is a fact a model can reason from,
/// where a JSON object invites it to quote keys back at somebody.
pub fn outside_digest(rt: &Runtime) -> Option<String> {
    let binding = rt
        .project
        .bindings
        .iter()
        .find(|b| b.proxy_type == "weather")?;
    let state = rt.state_of(binding.id)?;
    let num = |k: &str| state.get(k).and_then(Value::as_f64);
    let text = |k: &str| state.get(k).and_then(Value::as_str);

    let mut parts: Vec<String> = Vec::new();
    if let Some(t) = num("temperature_c") {
        parts.push(format!("{}°C", (t * 10.0).round() / 10.0));
    }
    if let Some(c) = text("condition") {
        parts.push(c.to_string());
    }
    if let Some(w) = num("wind_kph").filter(|w| *w >= 25.0) {
        parts.push(format!("windy ({} kph)", w.round()));
    }
    if let (Some(lo), Some(hi)) = (num("forecast_low_c"), num("forecast_high_c")) {
        parts.push(format!("{} to {} ahead", lo.round(), hi.round()));
    }
    if let Some(chance) = num("forecast_rain_chance").filter(|c| *c >= 40.0) {
        parts.push(format!("{}% chance of rain", chance.round()));
    }
    // Reachability last and only when it is bad: a stale forecast presented as current weather is
    // how a model ends up confidently telling somebody to take an umbrella on a clear day.
    if state.get("online").and_then(Value::as_bool) == Some(false) {
        parts.push("not currently reachable, so this may be out of date".into());
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

fn get_weather(rt: &mut Runtime, _arguments: &Value, _context: &Ctx) -> Value {
    match outside_digest(rt) {
        Some(weather) => json!({ "ok": true, "reading": true, "weather": weather }),
        None => json!({ "error": "this house has no current weather source" }),
    }
}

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
        "light" | "switch" => match get("on").and_then(Value::as_bool) {
            Some(false) => parts.push("off".into()),
            _ => {
                let level = get("level").and_then(Value::as_u64);
                let brightness = get("brightness").and_then(Value::as_f64);
                match (level, brightness) {
                    // A provider report updates both fields together. Keep Hue's exact value
                    // when its rounded canonical level agrees. During an isolated test or while
                    // a real command is awaiting provider acknowledgement, `level` changes
                    // first; displaying the stale provider value made the model see 100% while
                    // the benchmark and command state correctly read 25%.
                    (Some(level), Some(brightness)) if brightness.round() as u64 == level => {
                        parts.push(format!("on {brightness:.2}%"));
                    }
                    (Some(0), _) => parts.push("off".into()),
                    (Some(level), _) => parts.push(format!("on {level}%")),
                    (None, Some(brightness)) => parts.push(format!("on {brightness:.2}%")),
                    (None, None) => match get("on").and_then(Value::as_bool) {
                        Some(true) => parts.push("on".into()),
                        Some(false) => parts.push("off".into()),
                        None => {}
                    },
                }
            }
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
                // A contact does not detect. It is open or shut, which is the word on the
                // sensor, on the panel and in what anybody says out loud — and "clear" for a
                // closed front door reads as a zone somebody checked rather than a door.
                let contact = matches!(
                    rt.contract_of(binding)
                        .as_ref()
                        .and_then(|c| c.caps.get("kind"))
                        .and_then(Value::as_str),
                    Some("door" | "window")
                );
                parts.push(match (contact, d) {
                    (true, true) => "open",
                    (true, false) => "closed",
                    (false, true) => "detected",
                    (false, false) => "clear",
                }
                .into());
            }
            if let Some(v) = get("value").and_then(Value::as_f64) {
                parts.push(format!("{v}"));
            }
        }
        // A keypad has no state in the way the others do — the only true answer to "what is the
        // keypad doing" is "nothing, it is a keypad". What it last did is the useful thing, and
        // saying it is also how somebody checks a remote is reaching the bridge at all.
        "keypad" => {
            if let Some(a) = get("last_action").and_then(Value::as_str) {
                parts.push(a.into());
            }
            if let Some(b) = get("battery").and_then(Value::as_u64) {
                parts.push(format!("battery {b}%"));
            }
        }
        "media_player" => {
            if let Some(app) = get("app").and_then(Value::as_str) {
                parts.push(app.into());
            }
            if let Some(tr) = get("transport").and_then(Value::as_str) {
                parts.push(tr.into());
            }
            if let Some(volume) = get("volume").and_then(Value::as_f64) {
                parts.push(format!("volume {}%", volume.round()));
            }
        }
        "lock" => {
            if let Some(l) = get("locked").and_then(Value::as_bool) {
                parts.push(if l { "locked" } else { "unlocked" }.into());
            }
        }
        // Never the addresses. They are for the controller to fetch, and say nothing a person
        // asked about; what the model can use is whether something is moving in front of it.
        "camera" => {
            if let Some(m) = get("motion").and_then(Value::as_bool) {
                parts.push(if m { "motion" } else { "no motion" }.into());
            }
            if get("online").and_then(Value::as_bool) == Some(false) {
                parts.push("offline".into());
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

fn model_events(events: &impl serde::Serialize) -> Value {
    fn redact(value: &mut Value) {
        match value {
            Value::Array(values) => values.iter_mut().for_each(redact),
            Value::Object(object) => {
                if let Some(Value::Array(headers)) = object.get_mut("headers") {
                    for header in headers {
                        let Value::Array(pair) = header else { continue };
                        let sensitive = pair.first().and_then(Value::as_str).is_some_and(|name| {
                            let name = name.to_ascii_lowercase();
                            name.contains("authorization")
                                || name.contains("cookie")
                                || name.contains("token")
                                || name.contains("secret")
                                || name.contains("api-key")
                                || name.contains("application-key")
                        });
                        if sensitive && pair.len() > 1 {
                            pair[1] = Value::String("[redacted]".into());
                        }
                    }
                }
                object.values_mut().for_each(redact);
            }
            _ => {}
        }
    }

    let mut value = serde_json::to_value(events).unwrap_or_else(|_| json!([]));
    redact(&mut value);
    value
}

/// What is between two rooms, in a word the model already has.
///
/// A `match` rather than [`crate::floorplan::OpeningKind::is_open`], because that answers a
/// different question: a window is neither open nor shut in the sense that matters here. You can
/// see through it and you cannot walk through it, and both halves change the answer to "is it
/// dark in there" and "can they hear the telly".
fn between(kind: crate::floorplan::OpeningKind) -> &'static str {
    use crate::floorplan::OpeningKind::*;
    match kind {
        Door => "door",
        Window => "window",
        Archway | HalfWall => "open",
    }
}

/// What an opening on an outside wall is, counted in a sentence.
///
/// An archway or a half wall on an outside wall is a porch or a terrace rail. Neither earns its
/// own noun in a line a model reads for daylight and ways out.
fn outdoors(kind: crate::floorplan::OpeningKind) -> &'static str {
    use crate::floorplan::OpeningKind::*;
    match kind {
        Door => "door",
        Window => "window",
        Archway | HalfWall => "opening",
    }
}

/// Whether two names for a floor are the same floor. "Ground" and "Ground Floor" are; "Ground"
/// and "Underground" are not.
///
/// The two names were typed months apart, one into System Design and one into a drawing, so the
/// difference worth forgiving is the word "floor" and nothing else. A substring test forgives far
/// more than that and forgives it in the wrong direction: "Underground" contains "Ground", so a
/// cellar had its own name thrown away and the card said the room was on the ground floor. A fact
/// the model is not given is silence; a fact it is given wrongly is the thing this line exists to
/// avoid.
fn same_floor(floor: &str, storey: &str) -> bool {
    let tidy = |s: &str| {
        s.trim()
            .to_lowercase()
            .trim_end_matches("floor")
            .trim()
            .to_string()
    };
    tidy(floor) == tidy(storey)
}

/// Where this room is in the building, in one line.
///
/// The only spatial fact the model is given, and the reason it is a line in the room card rather
/// than a nineteenth tool: the tool listing is already the largest single thing in either prompt
/// and every schema in it is paid on every turn whether it is called or not. This is ~90
/// characters on the rooms that have a shape and nothing at all on the rooms that do not.
///
/// `None` when nobody has drawn this room, which is most rooms in most houses. Silence rather
/// than "I don't know where that is": a guess about what is next to the kitchen is worse than not
/// knowing, because the model acts on it and nobody finds out until it turns off the wrong room.
fn plan_line(rt: &Runtime, r: &crate::house::project::Room) -> Option<String> {
    let plan = &rt.project.floorplan;
    let (storey, shape) = plan.drawn(r.id)?;

    // The arrangement wins over the shape's own box: it is where the room was *put*, and it is
    // the rectangle whatever draws lays the devices out inside.
    let (w, h) = plan
        .placement
        .rooms
        .get(&r.id)
        .map(|on| (on.at.w, on.at.h))
        .unwrap_or((shape.w, shape.h));

    // Two names for one floor: the storey the drawing calls it, and the free text somebody typed
    // in System Design. Both only when they disagree — "on Ground (Ground Floor)" spends tokens
    // saying one thing twice — and `Room.floor` is otherwise the one vertical fact in the whole
    // system that never reaches the model at all.
    let place = match (storey.name.as_str(), r.floor.as_str()) {
        ("", "") => String::new(),
        ("", f) | (f, "") => format!(" on {f}"),
        (s, f) if same_floor(f, s) => format!(" on {s}"),
        (s, f) => format!(" on {s} ({f})"),
    };
    let mut line = format!("On the plan: {w:.1} x {h:.1} m{place}");

    let (inside, outside) = rt.next_to(r.id);
    let named: Vec<String> = inside
        .iter()
        .filter_map(|(id, kind)| {
            rt.project
                .room(*id)
                .map(|other| format!("{} ({})", other.title, between(*kind)))
        })
        .collect();
    if !named.is_empty() {
        let _ = write!(line, ", next to {}", named.join(", "));
    }

    // Collapsed to counts. Six separate windows named one by one would be six times the tokens
    // to say the one thing that matters, which is that the room has daylight.
    let mut tally: Vec<(&str, usize)> = Vec::new();
    for kind in outside {
        let noun = outdoors(kind);
        match tally.iter_mut().find(|(n, _)| *n == noun) {
            Some(seen) => seen.1 += 1,
            None => tally.push((noun, 1)),
        }
    }
    if !tally.is_empty() {
        let phrases: Vec<String> = tally
            .iter()
            .map(|(noun, n)| match n {
                1 if noun.starts_with(['a', 'e', 'i', 'o', 'u']) => format!("an {noun}"),
                1 => format!("a {noun}"),
                n => format!("{n} {noun}s"),
            })
            .collect();
        // Commas up to the last one, the way the neighbour list above reads. Joined on " and "
        // throughout, a through-room with windows, a patio door and a conservatory arch came out
        // as "2 windows and a door and an opening" — three conjunctions in a clause that already
        // starts with ", and ".
        let (last, rest) = phrases.split_last().expect("the tally is not empty");
        let listed = match rest.is_empty() {
            true => last.clone(),
            false => format!("{} and {last}", rest.join(", ")),
        };
        let joiner = if named.is_empty() {
            ", with "
        } else {
            ", and "
        };
        let _ = write!(line, "{joiner}{listed} outside");
    }

    line.push('.');

    // What is standing in the room, from the same drawing. A second sentence rather than another
    // clause on the first: the one above is about the room's place in the building and this is
    // about its contents, and one comma-spliced line of both reads as a list nobody parses.
    //
    // Boxes, so a piece drawn in the bite of an L is reported as being in the L — the ceiling
    // `Storey::room_at` already carries and the same one `touches` has.
    let mut standing: Vec<String> = Vec::new();
    for item in &storey.items {
        let here = storey.room_at(item.x + item.w / 2.0, item.y + item.h / 2.0);
        if here.map(|r| r.id.as_str()) != Some(shape.id.as_str()) {
            continue;
        }
        match item.kind {
            // The whole reason furniture is in the document: "which lights are near the sofa" is
            // a question the house is asked, and the honest alternative was silence.
            //
            // `check` refuses a nameless piece, so the guard is for a plan that reached the
            // document before it did — an empty entry renders as a stray comma in a prompt.
            ItemKind::Furniture if !item.name.trim().is_empty() => standing.push(item.name.clone()),
            ItemKind::Furniture => {}
            // The only place the model is told two floors are joined, and it is told it in the
            // room that actually has the flight in it rather than on every card of the storey —
            // "stairs to First" repeated on six ground-floor rooms is one fact six times.
            //
            // The floor at the other end comes from `flights_between`, which is derived from the
            // drawing, so a flight nobody drew the other end of is named without a destination
            // rather than with a guessed one.
            ItemKind::Stairs => {
                let far = plan
                    .flights_between()
                    .into_iter()
                    .find_map(|(lower, upper)| match item.going {
                        Going::Up => (lower == storey.id).then_some(upper),
                        Going::Down => (upper == storey.id).then_some(lower),
                    })
                    .and_then(|id| plan.storeys.iter().find(|s| s.id == id))
                    .filter(|s| !s.name.is_empty())
                    .map(|s| format!(" to {}", s.name))
                    .unwrap_or_default();
                let going = match item.going {
                    Going::Up => "up",
                    Going::Down => "down",
                };
                standing.push(format!("stairs {going}{far}"));
            }
            // A void is a hole in the floor. Nothing is in it, nothing can be asked about it, and
            // naming it in a room card spends tokens on a fact with no use.
            ItemKind::Void => {}
        }
    }
    if !standing.is_empty() {
        let _ = write!(line, " In it: {}.", standing.join(", "));
    }

    Some(line)
}

/// The room card that goes in the system prompt. Target: under ~250 tokens.
///
/// This is the whole context-budget strategy in one function — everything the model needs to
/// act in this room, and nothing about the rest of the house.
pub fn room_digest(rt: &Runtime, room: RoomId) -> String {
    let context_graph = crate::house::context_graph::ContextGraph::current(rt, None);
    room_digest_from(rt, room, &context_graph)
}

fn room_digest_from(
    rt: &Runtime,
    room: RoomId,
    context_graph: &crate::house::context_graph::ContextGraph,
) -> String {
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
    // Marked, rather than blended in with what an installer wrote. A model reading a room card
    // should be able to tell a fact somebody stated from something the house inferred and had
    // approved — the two do not deserve the same confidence, and only one of them is arguable.
    for note in &r.context.learned {
        let _ = writeln!(out, "- {note} (noticed)");
    }
    for note in context_graph.learned_about(&format!("room:{}", r.id)) {
        let _ = writeln!(out, "- {note} (noticed)");
    }
    for (k, v) in &r.context.facts {
        let _ = writeln!(out, "- {k}: {v}");
    }

    // Above the early return below, deliberately. A room with no devices in it still has walls,
    // a floor and a doorway into the next room, and "is the kitchen next to the dining room" is
    // a question about the house rather than about what is plugged into it.
    if let Some(line) = plan_line(rt, r) {
        let _ = writeln!(out, "{line}");
    }
    if let Some(line) =
        crate::house::context_graph::room_sightline_digest_from(rt, context_graph, room)
    {
        let _ = writeln!(out, "{line}");
    }

    if r.bindings.is_empty() {
        let _ = writeln!(out, "No devices.");
        return out;
    }

    // Titles only. The room card has a couple of hundred tokens to work in, and what the model
    // needs is that "Relax" is a thing it can ask for here — not the five levels behind it.
    let scenes = crate::house::scene::titles(&rt.project, room);
    if !scenes.is_empty() {
        let _ = writeln!(out, "Scenes: {}", scenes.join(", "));
    }

    let _ = writeln!(out, "Devices:");
    let mut described_items = std::collections::BTreeSet::new();
    for &b in &r.bindings {
        let Some(binding) = rt.project.binding(b) else {
            continue;
        };
        let device = rt.project.device(binding.device);
        let aliases = device
            .filter(|device| !device.context.aliases.is_empty())
            .map(|device| format!(" (also: {})", device.context.aliases.join(", ")))
            .unwrap_or_default();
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
        let group_members = rt
            .member_bindings_of(b)
            .into_iter()
            .filter_map(|member| {
                rt.project
                    .binding(member)
                    .map(|binding| binding.name.clone())
            })
            .collect::<Vec<_>>();
        let group_note = (!group_members.is_empty())
            .then(|| format!(" group of [{}]", group_members.join(", ")))
            .unwrap_or_default();
        // Where this one reaches beyond the room it is filed in, which is the fact no room card
        // could ever carry before: a sensor in a kitchen open to the dining room sees both, and a
        // rule written on it affects a room it is not listed under. Its own room is dropped —
        // "Kitchen: [7] Motion — reaches Kitchen" is the card telling itself something.
        //
        // Empty for every device nobody has posed, which is all of them until somebody draws
        // coverage, so this costs nothing in the houses that have not.
        let mut reaches = rt.covers(b);
        reaches.retain(|name| *name != r.title);
        let reach = match reaches.is_empty() {
            true => String::new(),
            false => format!(" — reaches {}", reaches.join(", ")),
        };
        let _ = write!(
            out,
            "  [{b}] {}{} — {}{} — {}{reach}",
            binding.name,
            aliases,
            binding.proxy_type,
            group_note,
            state_summary(rt, b),
        );
        // Read-only devices (a sensor) have no commands; a trailing dash would imply they do.
        if commands.is_empty() {
            // A keypad is read-only and is still the most useful thing in the room, because a rule
            // can start on it — but only if the model knows the words. Without this a keypad reads
            // as "read only" with no state and no events, which is indistinguishable from a device
            // there is no point mentioning, and `when_event` could never be filled in.
            //
            // Only for devices with nothing to command, so the cost is bounded to exactly the
            // devices that would otherwise be unusable. A light's notifications are its commands
            // read backwards and are not worth the tokens.
            let events = rt
                .contract_of(b)
                .map(|c| {
                    c.notifications
                        .iter()
                        .filter(|n| *n != "online_changed")
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            // A keypad's keys, so the model can name one. Without this it knows the remote sends
            // `clicked` and has no idea there are four of them or what is printed on them, and
            // `when_params` could never be filled in.
            let keys = rt
                .contract_of(b)
                .filter(|c| c.proxy_type == "keypad")
                .map(|c| {
                    let labels = c.cap("key_labels").as_str().unwrap_or_default().to_string();
                    let count = c.cap("key_count").as_u64().unwrap_or(1);
                    match labels.is_empty() {
                        false => format!(", keys {labels}"),
                        true => format!(", {count} keys"),
                    }
                })
                .unwrap_or_default();
            if events.is_empty() {
                let _ = writeln!(out, " — read only");
            } else {
                let _ = writeln!(out, " — read only, sends {}{keys}", events.join(" "));
            }
        } else {
            let _ = writeln!(out, " — {commands}");
        }
        // One physical item may expose more than one binding. Its role only needs saying once;
        // aliases stay on every binding line because any of those surfaces may be resolved by
        // the words a person actually uses.
        if let Some(device) = device.filter(|device| described_items.insert(device.id)) {
            let mut context = Vec::new();
            if !device.context.description.trim().is_empty() {
                context.push(device.context.description.trim().to_string());
            }
            context.extend(
                device
                    .context
                    .notes
                    .iter()
                    .map(|note| note.trim())
                    .filter(|note| !note.is_empty())
                    .map(str::to_string),
            );
            context.extend(
                device
                    .context
                    .facts
                    .iter()
                    .map(|(key, value)| format!("{key}: {value}")),
            );
            context.extend(
                context_graph
                    .learned_about(&format!("device:{}", device.id))
                    .into_iter()
                    .map(|note| format!("{note} (noticed)")),
            );
            context.extend(
                context_graph
                    .learned_about(&format!("binding:{b}"))
                    .into_iter()
                    .map(|note| format!("{note} (noticed)")),
            );
            if !context.is_empty() {
                let _ = writeln!(out, "    About this item: {}", context.join("; "));
            }
        }
    }

    // What this room is meant to watch, if somebody has said. Short by construction — a shelf is
    // a handful of services — and worth every one of those tokens: without it the model knows
    // there is a television in here and nothing about what plays on it, so "put something on"
    // has no answer and "is Netflix here?" is a guess.
    //
    // Only the shelf. A Roku's full channel list is fifty lines and would crowd out the room, so
    // it is a tool call away instead — see `list_apps`, and the line below that says so.
    if let Some(shelf) = rt.shelved_apps(room).filter(|shelf| !shelf.is_empty()) {
        let _ = writeln!(out, "Apps here: {}", shelf.join(", "));
        let _ = writeln!(
            out,
            "  (what this room is set up to watch. Other apps may still be installed on a box in \
             here — list_apps shows those.)"
        );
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

fn draft_automation_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "name": { "type": "string" },
            "when_device": { "type": "string", "description": "Trigger device name or binding id." },
            "when_room": { "type": "string", "description": "Room containing the trigger device; include it for generic sensor names." },
            "when_time": { "type": "string", "pattern": "^(?:[01][0-9]|2[0-3]):[0-5][0-9]$", "description": "One trigger time in HH:MM. An on time and an off time are two separate rules/create calls." },
            "when_days": { "type": "array", "items": { "type": "integer", "minimum": 0, "maximum": 6 } },
            "when_key": { "type": "string", "description": "State key such as detected, on, or level. Occupancy and door sensors use detected; omit it when Core can infer it." },
            "when_becomes": { "description": "Scalar target state. For occupancy and door sensors, true means occupied/open and false means vacant/closed. Never wrap the value in an object." },
            "when_for_seconds": { "type": "integer", "minimum": 1 },
            "when_event": { "type": "string", "description": "Event name for event-only devices such as keypads; mutually exclusive with when_key." },
            "when_params": { "type": "object" },
            "when_sun": { "type": "string", "enum": ["sunrise", "sunset"] },
            "when_offset_minutes": { "type": "integer" },
            "only_between": { "type": "array", "minItems": 2, "maxItems": 2,
                "items": { "type": "string", "pattern": "^(?:[01][0-9]|2[0-3]):[0-5][0-9]$" },
                "description": "Condition window, not a trigger. Still provide when_device, when_time, or when_sun." },
            "only_between_sun": { "type": "array", "minItems": 2, "maxItems": 2,
                "items": { "type": "string", "enum": ["sunrise", "sunset"] } },
            "only_if_levels": { "type": "array", "items": { "type": "integer", "minimum": 0, "maximum": 100 } },
            "created_by": { "type": "string" },
            "then": { "type": "array", "minItems": 1, "items": { "oneOf": [
                {
                    "type": "object",
                    "properties": {
                        "device": { "type": "string", "description": "Device or existing light-group name/id." },
                        "room": { "type": "string", "description": "Room containing that device, for disambiguation only." },
                        "command": { "type": "string" },
                        "args": { "type": "object" }
                    },
                    "required": ["device", "command"],
                    "additionalProperties": false
                },
                {
                    "type": "object",
                    "properties": {
                        "target_room": { "type": "string", "description": "Whole room name/id." },
                        "command": { "type": "string", "enum": ["all_lights_on", "all_lights_off"] },
                        "args": { "type": "object" }
                    },
                    "required": ["target_room", "command"],
                    "additionalProperties": false
                }
            ] } }
        },
        "required": ["name", "then"],
        "additionalProperties": false
    })
}

fn saved_automation_schema() -> Value {
    let trigger = json!({ "oneOf": [
        { "type": "object", "properties": {
            "kind": { "const": "state" }, "binding": { "type": "integer" },
            "key": { "type": "string" }, "to": {},
            "op": { "type": "string", "enum": ["eq", "ne", "gt", "gte", "lt", "lte"] }
        }, "required": ["kind", "binding", "key"], "additionalProperties": false },
        { "type": "object", "properties": {
            "kind": { "const": "state_for" }, "binding": { "type": "integer" },
            "key": { "type": "string" }, "to": {},
            "for_seconds": { "type": "integer", "minimum": 1 }
        }, "required": ["kind", "binding", "key", "to", "for_seconds"], "additionalProperties": false },
        { "type": "object", "properties": {
            "kind": { "const": "event" }, "binding": { "type": "integer" },
            "name": { "type": "string" }, "params": { "type": "object" }
        }, "required": ["kind", "binding", "name"], "additionalProperties": false },
        { "type": "object", "properties": {
            "kind": { "const": "time" }, "at": { "type": "string" },
            "days": { "type": "array", "items": { "type": "integer", "minimum": 0, "maximum": 6 } }
        }, "required": ["kind", "at"], "additionalProperties": false },
        { "type": "object", "properties": {
            "kind": { "const": "sun" }, "event": { "type": "string", "enum": ["sunrise", "sunset"] },
            "offset": { "type": "integer" },
            "days": { "type": "array", "items": { "type": "integer", "minimum": 0, "maximum": 6 } }
        }, "required": ["kind", "event"], "additionalProperties": false }
    ] });
    let condition = json!({ "oneOf": [
        { "type": "object", "properties": {
            "kind": { "const": "state" }, "binding": { "type": "integer" },
            "key": { "type": "string" }, "value": {},
            "op": { "type": "string", "enum": ["eq", "ne", "gt", "gte", "lt", "lte"] }
        }, "required": ["kind", "binding", "key", "value"], "additionalProperties": false },
        { "type": "object", "properties": {
            "kind": { "const": "room_lights_off" }, "room": { "type": "integer" }
        }, "required": ["kind", "room"], "additionalProperties": false },
        { "type": "object", "properties": {
            "kind": { "const": "room_lights_at" }, "room": { "type": "integer" },
            "level": { "type": "integer", "minimum": 0, "maximum": 100 }
        }, "required": ["kind", "room", "level"], "additionalProperties": false },
        { "type": "object", "properties": {
            "kind": { "const": "time_range" }, "after": { "type": "string" },
            "before": { "type": "string" }
        }, "required": ["kind", "after", "before"], "additionalProperties": false },
        { "type": "object", "properties": {
            "kind": { "const": "sun_range" },
            "after": { "type": "string", "enum": ["sunrise", "sunset"] },
            "after_offset": { "type": "integer" },
            "before": { "type": "string", "enum": ["sunrise", "sunset"] },
            "before_offset": { "type": "integer" }
        }, "required": ["kind", "after", "before"], "additionalProperties": false },
        { "type": "object", "properties": {
            "kind": { "type": "string", "enum": ["all", "any"] },
            "of": { "type": "array", "items": { "type": "object" } }
        }, "required": ["kind", "of"], "additionalProperties": false },
        { "type": "object", "properties": {
            "kind": { "const": "not" }, "of": { "type": "object" }
        }, "required": ["kind", "of"], "additionalProperties": false }
    ] });
    let action = json!({ "oneOf": [
        { "type": "object", "properties": {
            "kind": { "const": "device" }, "binding": { "type": "integer" },
            "command": { "type": "string" }, "args": { "type": "object" }
        }, "required": ["kind", "binding", "command"], "additionalProperties": false },
        { "type": "object", "properties": {
            "kind": { "const": "room" }, "room": { "type": "integer" },
            "command": { "type": "string", "enum": ["all_lights_on", "all_lights_off", "off", "activate_scene"] },
            "args": { "type": "object" }
        }, "required": ["kind", "room", "command"], "additionalProperties": false }
    ] });
    json!({
        "type": "object",
        "properties": {
            "id": { "type": "integer" }, "name": { "type": "string" },
            "enabled": { "type": "boolean" }, "created_by": { "type": "string" },
            "runs": { "type": "integer" }, "last_run": { "type": ["string", "null"] },
            "trigger": { "type": "array", "minItems": 1, "items": trigger },
            "condition": { "type": "array", "items": condition },
            "action": { "type": "array", "minItems": 1, "items": action }
        },
        "required": ["name", "trigger", "action"],
        "additionalProperties": false
    })
}

fn automation_input_schema() -> Value {
    json!({ "oneOf": [saved_automation_schema(), draft_automation_schema()] })
}

fn scheduled_action_schema() -> Value {
    json!({ "oneOf": [
        { "type": "object", "properties": {
            "room": { "type": "string", "description": "Current room title or spoken alias" },
            "command": { "type": "string" },
            "args": { "type": "object" }
        }, "required": ["room", "command"], "additionalProperties": false },
        { "type": "object", "properties": {
            "device": { "type": "string" },
            "room": { "type": "string", "description": "Room for device disambiguation" },
            "command": { "type": "string" },
            "args": { "type": "object" }
        }, "required": ["device", "command"], "additionalProperties": false }
    ] })
}

/// Everything a tool is given besides its own arguments.
///
/// A struct rather than a list of parameters because this grew once already: adding the store
/// meant touching every handler in the file, and the next thing a tool needs should not.
pub struct Ctx<'a> {
    /// The room the request came from — the speaker's location, or the app's current room — and
    /// what makes "turn on the lights" unambiguous.
    pub room: Option<RoomId>,
    /// How the request arrived.
    ///
    /// Carried rather than assumed because it becomes the *cause* of everything the call does,
    /// and the miner reads causes back as evidence: a spoken command is deliberate and situated,
    /// a keypad press is a habit, and something that did not say is neither. A field rather than
    /// a default so the compiler asks every door that opens this one.
    pub surface: Surface,
    /// History and mined suggestions, when this controller has a store.
    ///
    /// `None` on one running without, and the tools that need it say so out loud. A house cannot
    /// be asked about its habits if nothing has been writing them down.
    pub store: Option<&'a crate::house::store::Store>,
    /// Recognized speaker. Empty/unknown callers use household defaults.
    pub person: Option<String>,
    /// Trusted conversation evidence supplied by the AI service outside model arguments.
    pub evidence: Option<crate::house::working_memory::MemoryEvidence>,
}

impl Ctx<'_> {
    /// A context with no store, for the paths that have none — tests, and a controller started
    /// without a data directory.
    pub fn room_only(room: Option<RoomId>) -> Ctx<'static> {
        Ctx {
            room,
            surface: Surface::Unknown,
            store: None,
            person: None,
            evidence: None,
        }
    }
}

pub type Handler = fn(&mut Runtime, &Value, &Ctx) -> Value;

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
        name: "get_weather",
        description: "Read the house's current outside conditions and available forecast. Use for weather, rain, wind, or outside-temperature questions. This is live house data; never guess weather from general knowledge.",
        schema: || json!({ "type": "object", "properties": {} }),
        run: get_weather,
    },
    Tool {
        name: "list_apps",
        description: "What one room can watch. The room's shelf first — the services it is set                       up for — and then, per box, everything that box says it has installed.                       Use when the shelf does not have what was asked for, or to answer \"what                       can I watch in here\". launch_app does not need this: it searches the                       boxes itself.",
        schema: || {
            json!({ "type": "object",
                "properties": { "room": { "type": "string", "description": "Room name or alias" } },
                "required": ["room"] })
        },
        run: list_apps,
    },
    Tool {
        name: "get_world_model",
        description: "Compact spatial scene graph of the home: floor/room polygons, barriers and openings, stairs, contained furniture and devices, live device state, and configured versus brightness-adjusted reach. Use for layout or environmental reasoning.",
        schema: || {
            json!({ "type": "object", "properties": {
            "floor": { "type": "string", "description": "Optional floor name to narrow the answer" }
        } })
        },
        run: get_world_model,
    },
    Tool {
        name: "preview_automation",
        description: "Simulate an automation without changing the house. Accepts either the exact saved format or the same friendly name-based draft as create_automation. Returns an ordered trigger/condition/action trace, current and projected light levels, affected spaces, and geometry gaps.",
        schema: || {
            json!({ "type": "object", "properties": {
            "automation": automation_input_schema()
        }, "required": ["automation"] })
        },
        run: preview_automation,
    },
    Tool {
        name: "verify_automation",
        description: "Run the full no-change preflight. Accepts either the exact saved format or the same friendly name-based draft as create_automation; prefer the friendly draft unless exact IDs are already available. Checks contracts, enabled-rule conflicts, historical replay, and physical coverage.",
        schema: || {
            json!({ "type": "object", "properties": {
            "automation": automation_input_schema()
        }, "required": ["automation"] })
        },
        run: verify_automation,
    },
    Tool {
        name: "propose_automation",
        description: "Submit an evidence-backed automation idea for review, without turning it on. Use for a suggested, inferred, or proactive rule — never create_automation — and include the exact historical claim core should measure. Core refuses unsupported ideas and holds verified ones for review and household approval.",
        schema: || {
            json!({ "type": "object", "properties": {
            "because": { "type": "string", "description": "Why this might help; it is kept for the reviewer, not treated as evidence." },
            "routine": { "type": "object", "description": "Draft rule in the same form as create_automation: name, when_device/time, optional condition fields, then actions." },
            "claim": { "type": "object", "properties": {
                "when_device": { "type": "string", "description": "Exact device that started the observed pattern" },
                "when_key": { "type": "string", "description": "Occupancy and door sensors use detected." },
                "when_becomes": { "description": "Scalar target state; true is occupied/open and false is vacant/closed." },
                "then_device": { "type": "string", "description": "Exact device the person subsequently changed" },
                "then_key": { "type": "string" },
                "then_becomes": {},
                "within_seconds": { "type": "integer", "description": "1–3600 seconds after the occasion" }
            }, "required": ["when_device", "then_device"] }
        }, "required": ["routine", "claim"] })
        },
        run: propose_automation,
    },
    Tool {
        name: "device_command",
        description: "Run one listed command on one device. For generic music, call play on the \
                      room's media player; browse_media is only for choosing named content. For \
                      a color-capable light, set_color takes args.hue (0-360) and args.sat \
                      (0-100). Only commands listed for that device are valid.",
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
        name: "browse_media",
        description: "List or search what a media device can play — favourites, playlists, a \
                      music service. Returns items with an `id`; play one with device_command \
                      `play_item` and that id. Results arrive from the device a moment later, \
                      so a first call usually answers `pending` — call it again, unchanged, to \
                      collect them.",
        schema: || {
            json!({ "type": "object", "properties": {
                "device": { "type": "string", "description": "Device name, or its [id] from a room listing" },
                "query": { "type": "string", "description": "Search for this. Omit to browse instead." },
                "node": { "type": "string", "description": "A container id from an earlier result, to look inside it" },
                "room": { "type": "string", "description": "Room to disambiguate within. Defaults to the current room." } },
              "required": ["device"] })
        },
        run: browse_media,
    },
    Tool {
        name: "search_media",
        description: "Search the household music service for a named track, artist, album, or playlist. Use this before creating a music alarm: choose the best exact track/artist match, then pass that entire result as set_alarm.media. The first call may return pending; repeat it unchanged to collect the provider result.",
        schema: || {
            json!({ "type": "object", "properties": {
                "query": { "type": "string", "description": "Title and artist as spoken, for example Good Morning by Kanye West" },
                "limit": { "type": "integer", "minimum": 1, "maximum": 25 },
                "media_types": { "type": "array", "items": { "type": "string", "enum": ["track", "playlist", "album", "artist", "radio"] } }
            }, "required": ["query"] })
        },
        run: search_media,
    },
    Tool {
        name: "room_command",
        description: "Act on a whole room at once, without needing to know what is in it. \
                      Lighting always uses all_lights_on (optional args.level) or \
                      all_lights_off, never individual device calls. off is the whole-room \
                      all-off action: it turns off lighting and tears down media. \
                      watch/listen select a source; \
                      for bare 'watch TV' with no source named, turn on the room's Screen with \
                      device_command instead. A watch source is an originating Player/Roku, \
                      never the television/display itself. \
                      activate_scene takes args.name; set_volume, volume_up, volume_down, set_mute.",
        schema: || {
            json!({ "type": "object", "properties": {
                "room": { "type": "string" },
                "room_id": { "type": "integer", "description": "Stable room id for trusted UI clients. When present it takes precedence over room." },
                "command": { "type": "string", "enum": crate::runtime::Runtime::COMMANDS.iter()
                    .map(|(name, _, _)| *name).collect::<Vec<_>>() },
                "args": { "type": "object", "description": "e.g. {\"source\": \"Roku\"} for watch, {\"level\": 30} for set_volume or all_lights_on" } },
              "required": ["room", "command"] })
        },
        run: room_command,
    },
    Tool {
        name: "house_command",
        description: "Control every light in the house with one command. Use all_lights_on, \
                      optionally with args.level, or all_lights_off. Do not enumerate rooms.",
        schema: || {
            json!({ "type": "object", "properties": {
                "command": { "type": "string", "enum": ["all_lights_on", "all_lights_off"] },
                "args": { "type": "object", "description": "Optional {\"level\": 30} for all_lights_on" }
            }, "required": ["command"] })
        },
        run: house_command,
    },
    Tool {
        name: "schedule_actions",
        description: "Schedule one group of room/device actions to run once after a delay. Core \
                      owns the clock, persists the plan, and executes it even if the AI disconnects. \
                      For a journey, light the destination and route immediately, then schedule \
                      only the source/transit lights to turn off after enough walking time. Never \
                      schedule unlock/open/disarm.",
        schema: || {
            json!({ "type": "object", "properties": {
                "delay_seconds": { "type": "integer", "minimum": 1, "maximum": 86400 },
                "actions": { "type": "array", "minItems": 1, "maxItems": 16,
                    "items": scheduled_action_schema() }
            }, "required": ["delay_seconds", "actions"] })
        },
        run: schedule_actions,
    },
    Tool {
        name: "list_scheduled_actions",
        description: "List one-shot actions still waiting for their deadline.",
        schema: || json!({ "type": "object", "properties": {} }),
        run: list_scheduled_actions,
    },
    Tool {
        name: "cancel_scheduled_action",
        description: "Cancel one waiting one-shot action group by its scheduled id.",
        schema: || {
            json!({ "type": "object", "properties": {
                "scheduled": { "type": "integer" }
            }, "required": ["scheduled"] })
        },
        run: cancel_scheduled_action,
    },
    Tool {
        name: "set_alarm",
        description: "Create a one-time wake alarm in a room. Use local wall-clock `at` such as 09:00 or an after_seconds delay. For a requested song, first call search_media and pass the chosen result as media. Without media, use one of the normal offline alarm sounds.",
        schema: || {
            json!({ "type": "object", "properties": {
                "room": { "type": "string", "description": "Defaults to the room where the request was spoken" },
                "at": { "type": "string", "description": "Next local wall-clock time, such as 09:00 or 9am" },
                "after_seconds": { "type": "integer", "minimum": 1, "maximum": 31622400 },
                "label": { "type": "string" },
                "sound": { "type": "string", "enum": ["classic", "bell", "digital", "gentle", "ascending"] },
                "media": { "type": "object", "description": "One complete result returned by search_media" },
                "volume": { "type": "integer", "minimum": 0, "maximum": 100 },
                "snooze_seconds": { "type": "integer", "minimum": 60, "maximum": 3600 }
            } })
        },
        run: set_alarm,
    },
    Tool {
        name: "set_timer",
        description: "Start a one-time countdown timer. This is for elapsed-time requests such as a pasta timer, not a wall-clock alarm.",
        schema: || {
            json!({ "type": "object", "properties": {
                "room": { "type": "string", "description": "Defaults to the current room" },
                "seconds": { "type": "integer", "minimum": 1, "maximum": 31622400 },
                "label": { "type": "string" },
                "sound": { "type": "string", "enum": ["classic", "bell", "digital", "gentle", "ascending"] },
                "volume": { "type": "integer", "minimum": 0, "maximum": 100 }
            }, "required": ["seconds"] })
        },
        run: set_timer,
    },
    Tool {
        name: "set_sleep_timer",
        description: "Turn things off after a countdown. Omit target to reuse this person's last selection in this room; the first-time default is the whole room, including media and lights. Target may instead be media, lights, or specifically named devices.",
        schema: || {
            json!({ "type": "object", "properties": {
                "room": { "type": "string", "description": "Defaults to the current room" },
                "seconds": { "type": "integer", "minimum": 1, "maximum": 31622400 },
                "label": { "type": "string" },
                "target": { "type": "string", "enum": ["whole_room", "media", "lights", "devices"] },
                "devices": { "type": "array", "items": { "type": "string" }, "description": "Device names when target is devices" }
            }, "required": ["seconds"] })
        },
        run: set_sleep_timer,
    },
    Tool {
        name: "list_scheduled_tasks",
        description: "List alarms, countdown timers, sleep timers, and currently ringing alarms/timers. Defaults to the current room; pass all_rooms only when asked for the whole house.",
        schema: || {
            json!({ "type": "object", "properties": {
                "room": { "type": "string" },
                "all_rooms": { "type": "boolean" }
            } })
        },
        run: list_scheduled_tasks,
    },
    Tool {
        name: "cancel_scheduled_task",
        description: "Cancel a waiting alarm, countdown timer, or sleep timer. The task id comes from list_scheduled_tasks; if omitted, Core only proceeds when exactly one matching waiting task exists in the current room.",
        schema: || json!({ "type": "object", "properties": { "task": { "type": "integer" } } }),
        run: cancel_scheduled_task,
    },
    Tool {
        name: "snooze_alarm",
        description: "Snooze a ringing alarm. If task is omitted, Core uses the only ringing alarm in the current room. The alarm's remembered snooze duration defaults to nine minutes.",
        schema: || {
            json!({ "type": "object", "properties": {
            "task": { "type": "integer" },
            "seconds": { "type": "integer", "minimum": 60, "maximum": 3600 }
        } })
        },
        run: snooze_alarm,
    },
    Tool {
        name: "dismiss_scheduled_task",
        description: "Stop and dismiss a ringing alarm or completed timer. If task is omitted, Core only proceeds when exactly one item is ringing in the current room.",
        schema: || json!({ "type": "object", "properties": { "task": { "type": "integer" } } }),
        run: dismiss_scheduled_task,
    },
    Tool {
        name: "add_timer_time",
        description: "Add time to a countdown timer that has not finished. If task is omitted, Core only proceeds when exactly one countdown is waiting in the current room.",
        schema: || {
            json!({ "type": "object", "properties": {
            "task": { "type": "integer" },
            "seconds": { "type": "integer", "minimum": 1, "maximum": 31622400 }
        }, "required": ["seconds"] })
        },
        run: add_timer_time,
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
                      Target an existing light group as one device, or use target_room for every \
                      light in a room; names are resolved for you.",
        schema: draft_automation_schema,
        run: create_automation,
    },
    Tool {
        name: "list_scenes",
        description: "List compact scene summaries for the current room. To inspect exact light commands, world-model preview, or controller targets, request one scene by name/id with detail true.",
        schema: || {
            json!({ "type": "object", "properties": {
            "room": { "type": "string", "description": "Room to list; defaults to the current room" },
            "scene": { "type": "string", "description": "One exact scene name/id to inspect" },
            "detail": { "type": "boolean", "description": "Include full steps, preview and deployment for the one requested scene" }
        } })
        },
        run: list_scenes,
    },
    Tool {
        name: "save_scene",
        description: "Create or edit a Core scene. With no lights, captures current room state, \
                      or every explicitly listed room. On an edit, explicit rooms replace the \
                      scene's cross-room scope; omit rooms to preserve its existing scope. \
                      With lights, set exact levels from 0 to 100 without changing the house. \
                      Give scene when editing so renames preserve the same scene id. Editing a \
                      borrowed provider scene safely creates a Core-owned local override.",
        schema: || {
            json!({ "type": "object", "properties": {
                "scene": { "type": "string", "description": "Existing scene name or id to edit" },
                "name": { "type": "string", "description": "New scene name, or a rename when scene is present" },
                "room": { "type": "string", "description": "One room. Omit for the one being spoken in; say 'house' for the whole house." },
                "rooms": { "type": "array", "items": { "type": "string" }, "description": "Explicit cross-room scope. On edit, replaces the old scope; with no lights, captures all listed rooms." },
                "lights": { "type": "array", "description": "Exact light arrangement. Omit to capture live state. In an edit, only listed lights change.",
                  "items": { "type": "object", "properties": {
                    "device": { "type": "string", "description": "Light name or binding id" },
                    "room": { "type": "string", "description": "Room containing this light; use for duplicate names" },
                    "level": { "type": ["number", "null"], "minimum": 0, "maximum": 100, "description": "0 is off; null removes the light from the scene" },
                    "include": { "type": "boolean", "description": "False removes this light from the scene" }
                  }, "required": ["device"] } }
              } })
        },
        run: save_scene,
    },
    Tool {
        name: "delete_scene",
        description: "Remove a Core scene by name or id.",
        schema: || {
            json!({ "type": "object", "properties": {
            "scene": { "type": "string" }
        }, "required": ["scene"] })
        },
        run: delete_scene,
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
        description: "Find devices across the house, optionally filtered by room, kind, or \
                      authored description. When someone identifies a device by a landmark or \
                      role rather than its name, omit room and query the distinctive words \
                      before guessing. Results include exact room, aliases, description and \
                      live state.",
        schema: || {
            json!({ "type": "object", "properties": {
                "room": { "type": "string" },
                "kind": { "type": "string" },
                "query": { "type": "string", "description": "Distinctive name, alias, landmark, or role words from the request." } } })
        },
        run: list_devices,
    },
    Tool {
        name: "update_automation",
        description: "Change an existing rule. Give the rule by name or id and only the parts \
                      that change; the rest is kept. Use this rather than deleting and \
                      recreating, which loses how often it has run. An action may target an \
                      existing device group, or target_room for every light in a room.",
        schema: || {
            json!({ "type": "object", "properties": {
                "automation": { "type": "string", "description": "Name or id of the rule to change" },
                "name": { "type": "string", "description": "Rename it" },
                "when_device": { "type": "string" },
                "when_room": { "type": "string", "description": "Room containing the new trigger device" },
                "when_time": { "type": "string", "description": "One trigger time in 24-hour HH:MM" },
                "when_sun": { "type": "string", "enum": ["sunrise", "sunset"] },
                "when_offset_minutes": { "type": "integer", "description": "Minutes from sunrise/sunset; negative is before" },
                "when_days": { "type": "array", "items": { "type": "integer" } },
                "when_key": { "type": "string" },
                "when_becomes": {},
                "when_event": { "type": "string", "description": "For a keypad or remote: the event to start on, e.g. `clicked` or `held`. Instead of when_key, not as well." },
                "when_params": { "type": "object", "description": "Which key, e.g. {\"key\": 2}" },
                "when_for_seconds": { "type": "integer", "description": "It must stay that way this long first — for \"once the room has been empty ten minutes\"" },
                "only_between": { "type": "array", "items": { "type": "string" }, "description": "Condition window only; it does not replace the trigger." },
                "only_between_sun": { "type": "array", "items": { "type": "string", "enum": ["sunrise", "sunset"] } },
                "only_if_levels": { "type": "array", "items": { "type": "integer", "minimum": 0, "maximum": 100 } },
                "then": { "type": "array", "items": { "type": "object", "properties": {
                    "device": { "type": "string", "description": "One device or an existing device-group name/id. Prefer a group when all its members should do the same thing." },
                    "target_room": { "type": "string", "description": "Whole room name/id. Use instead of device with all_lights_on or all_lights_off." },
                    "room": { "type": "string", "description": "Room containing device/group, only to disambiguate it." },
                    "command": { "type": "string", "description": "For target_room lighting use all_lights_on or all_lights_off." },
                    "args": { "type": "object" },
                    "is_room": { "type": "boolean", "description": "Legacy room-target spelling; prefer target_room." } },
                  "required": ["command"] } } },
              "required": ["automation"] })
        },
        run: update_automation,
    },
    Tool {
        name: "toggle_automation",
        description: "Turn a rule on or off without deleting it, by name or id.",
        schema: || {
            json!({ "type": "object", "properties": {
                "automation": { "type": "string" },
                "enabled": { "type": "boolean" } },
              "required": ["automation", "enabled"] })
        },
        run: toggle_automation,
    },
    Tool {
        name: "list_suggestions",
        description: "Rules the household already follows by hand, noticed in the history of \
                      the house. Read these; never invent one. Each comes with the evidence \
                      for it — say that evidence out loud, and only accept one when the person \
                      clearly agrees.",
        schema: || json!({ "type": "object", "properties": {} }),
        run: list_suggestions,
    },
    Tool {
        name: "accept_suggestion",
        description: "Turn a suggestion into a real rule, by its id from list_suggestions. \
                      Only after the person has said yes to that specific suggestion.",
        schema: || {
            json!({ "type": "object",
                "properties": { "suggestion": { "type": "integer" } },
                "required": ["suggestion"] })
        },
        run: accept_suggestion_tool,
    },
    Tool {
        name: "dismiss_suggestion",
        description: "Turn down a suggestion so it is never offered again, or set \
                      snooze_days to be asked again later.",
        schema: || {
            json!({ "type": "object", "properties": {
                "suggestion": { "type": "integer" },
                "snooze_days": { "type": "integer", "description": "Ask again after this many days instead of never" } },
              "required": ["suggestion"] })
        },
        run: dismiss_suggestion,
    },
    Tool {
        name: "query_history",
        description: "How often something happened, over the last few days. Answers with a \
                      count, never with a list of events.",
        schema: || {
            json!({ "type": "object", "properties": {
                "device": { "type": "string" },
                "key": { "type": "string", "description": "State key — `on` for a light or switch, `detected` for a sensor. Defaults to `on`." },
                "value": { "description": "The value to count reaching. Defaults to true." },
                "days": { "type": "integer", "description": "How far back. Defaults to 7." },
                "room": { "type": "string", "description": "Room to disambiguate within" } },
              "required": ["device"] })
        },
        run: query_history,
    },
    Tool {
        name: "remember_about_room",
        description: "Write down something you have learnt about a room, so the house reasons \
                      better about it later — \"this is a through-route to the kitchen\", \"the \
                      window here faces west so it stays bright until late\", \"the person who \
                      sleeps in here works nights\". Facts about the room, never instructions: \
                      anything that says what the house SHOULD do is a rule and belongs in \
                      create_automation instead, and will be refused here. Nothing is believed \
                      until it has been reviewed, so this is not a way to change behavior now.",
        schema: || {
            json!({ "type": "object", "properties": {
                "room": { "type": "string" },
                "note": { "type": "string", "description": "One short sentence about the room." },
                "because": { "type": "string",
                             "description": "What makes you think so. Read by whoever reviews it." } },
              "required": ["room", "note"] })
        },
        run: remember_about_room,
    },
    Tool {
        name: "remember_about_object",
        description: "Propose one short descriptive observation about a house-graph object: a fixture, binding, connector, furnishing, floor, room, scene, or the house. Use a canonical name or an exact graph id. This never stores instructions, and nothing is added to model context until review approves it.",
        schema: || {
            json!({ "type": "object", "properties": {
                "subject": { "type": "string", "description": "Canonical room/device name or exact graph id such as device:12 or connector:ground:door-3." },
                "note": { "type": "string", "description": "One short sentence describing the object." },
                "because": { "type": "string", "description": "What makes you think so. Read by whoever reviews it." } },
              "required": ["subject", "note"] })
        },
        run: remember_about_object,
    },
    Tool {
        name: "upsert_memory",
        description: "Remember one short, durable, standalone fact or preference when no canonical house, room, device, scene, or automation field represents it. It must remain meaningful outside this conversation and source room. Scope and subject are independent: a personal preference about a room or device keeps that room/device subject, not a person subject. 'We all', 'everyone', and 'our' are household; 'I', 'my', and 'the way I like it' are personal. A contrast such as 'my partner likes it brighter, but I like this' makes only the recognized speaker's preference writable; do not store the absent person's preference or turn it into a household rule. Never store a command, correction utterance, pronoun/context follow-up, transcript, exact action sequence, or tool-call plan. Reuse the same semantic key to replace an earlier value. Personal requires a recognized speaker. Successful writes are silent.",
        schema: || {
            json!({ "type": "object", "properties": {
            "id": { "type": "integer", "description": "Existing [memory:id] from ACTIVE MEMORY to update in place. Use it when revising a preference already shown there." },
            "scope": { "type": "string", "enum": ["household", "personal"] },
            "subject_kind": { "type": "string", "enum": ["house", "room", "device", "scene", "person"] },
            "subject": { "type": "string", "description": "Narrowest canonical object name/id. Omit for house or a fact about the recognized person; personal scope alone does not make the person the subject. 'We use Floor Lamp, not the whole room' has subject Floor Lamp and subject_kind device." },
            "kind": { "type": "string", "enum": ["fact", "preference"] },
            "key": { "type": "string", "description": "Stable semantic key such as lighting.night_level" },
            "value": { "description": "Compact semantic data only, such as 20, warm, or {\"level\":20}; never calls, actions, commands, or transcript." },
            "summary": { "type": "string", "maxLength": 240, "description": "One short standalone description of the lasting fact or preference, including stated clock wording such as after 9; not a command mapping." },
            "source": { "type": "string", "enum": ["explicit", "inferred"] },
            "applies_to": { "type": "array", "description": "Required applicability list. Use [] when the memory always applies, dayparts for broad wording such as night, and time_range only for an exact stated clock window.", "items": { "type": "object", "properties": {
                "tool": { "type": "string" }, "command": { "type": "string" },
                "field": { "type": "string" },
                "dayparts": { "type": "array", "items": { "type": "string", "enum": ["morning", "day", "evening", "night"] } },
                "time_range": { "type": "array", "minItems": 2, "maxItems": 2,
                  "items": { "type": "string", "pattern": "^(?:[01][0-9]|2[0-3]):[0-5][0-9]$" },
                  "description": "Optional local [start,end) window. It may wrap midnight; after 9 PM through early morning is [\"21:00\",\"05:00\"]." }
            } } }
        }, "required": ["kind", "key", "value", "summary", "applies_to"] })
        },
        run: upsert_memory,
    },
    Tool {
        name: "forget_memory",
        description: "Forget one durable memory by its [memory:id] from ACTIVE MEMORY. Use only when the person explicitly asks to forget or retract it.",
        schema: || {
            json!({ "type": "object", "properties": {
            "memory": { "type": "integer" }
        }, "required": ["memory"] })
        },
        run: forget_memory,
    },
    Tool {
        name: "correct_house",
        description: "Correct canonical house identity/context. Prefer this over a memory when the correction is the house name or description.",
        schema: || {
            json!({ "type": "object", "properties": {
            "name": { "type": "string" }, "description": { "type": "string" }
        } })
        },
        run: correct_house,
    },
    Tool {
        name: "correct_room",
        description: "Edit a room's canonical name, description, or spoken aliases. Use aliases \
                      to replace the complete alias list, add_alias/add_aliases to append, and \
                      remove_alias/remove_aliases to delete. Prefer this over storing room names \
                      as memory.",
        schema: || {
            json!({ "type": "object", "properties": {
            "room": { "type": "string" }, "title": { "type": "string" },
            "description": { "type": "string" }, "add_alias": { "type": "string" },
            "remove_alias": { "type": "string" },
            "aliases": { "type": "array", "items": { "type": "string" }, "maxItems": 32,
                "description": "Replace every spoken alias. Use [] to clear them." },
            "add_aliases": { "type": "array", "items": { "type": "string" }, "maxItems": 32 },
            "remove_aliases": { "type": "array", "items": { "type": "string" }, "maxItems": 32 }
        }, "required": ["room"] })
        },
        run: correct_room,
    },
    Tool {
        name: "correct_device",
        description: "Correct a canonical device name, description, spoken alias, or room assignment. Prefer this over storing the correction as a memory.",
        schema: || {
            json!({ "type": "object", "properties": {
            "device": { "type": "string" }, "room": { "type": "string", "description": "Current room, for disambiguation" },
            "name": { "type": "string" }, "description": { "type": "string" },
            "add_alias": { "type": "string" }, "remove_alias": { "type": "string" },
            "move_to_room": { "type": "string" }
        }, "required": ["device"] })
        },
        run: correct_device,
    },
];

pub fn tool(name: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|t| t.name == name)
}

/// Whether a tool only observes Core state.
///
/// This metadata is exported with `/tools` so an agent harness can expose reads during its
/// reasoning loop while requiring every mutation to be returned as one validated plan.  Keeping
/// the classification beside the registry avoids a Python-side list that drifts as Core grows.
pub fn is_reading_tool(name: &str) -> bool {
    matches!(
        name,
        "list_rooms"
            | "get_room"
            | "get_weather"
            | "list_apps"
            | "get_world_model"
            | "preview_automation"
            | "verify_automation"
            | "browse_media"
            | "search_media"
            | "discover"
            | "list_scenes"
            | "list_automations"
            | "list_devices"
            | "list_suggestions"
            | "query_history"
            | "list_scheduled_actions"
            | "list_scheduled_tasks"
    )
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
                }, "x-juno-mode": if is_reading_tool(t.name) { "read" } else { "write" } })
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
pub fn execute(rt: &mut Runtime, call: &ToolCall, cx: &Ctx) -> Value {
    match tool(&call.name) {
        Some(t) => (t.run)(rt, &call.arguments, cx),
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
// What a call was *about*, for history
// ---------------------------------------------------------------------------------------

/// What a person aimed a tool call at, in their own words.
///
/// The person's words rather than the resolved id, on purpose: when resolution *succeeded* the id
/// is already in the event stream, and when it failed their words are the only thing there is.
/// `"turn on the porch light"` against a house with no porch light leaves no trace at all in an
/// effects-only history — and eleven of those is not a failure, it is a request.
pub fn target_of(call: &ToolCall) -> String {
    // In priority order, because a `device_command` carries a room too and the device is what it
    // was about. `query` last: it is the catch-all name for a free-text argument.
    for key in [
        "device",
        "automation",
        "scene",
        "room",
        "name",
        "id",
        "query",
    ] {
        match call.arguments.get(key) {
            Some(Value::String(s)) if !s.trim().is_empty() => return s.trim().to_string(),
            Some(Value::Number(n)) => return n.to_string(),
            _ => {}
        }
    }
    String::new()
}

/// Why a call did not work, as a handful of stable categories.
///
/// Normalized because [`crate::house::store::Store::unmet_requests`] groups by it, and the raw
/// message carries the query inside it — `` no room matching `porch` `` and
/// `` no room matching `garage` `` are the same finding stated twice. The full message goes in
/// `detail`, where nothing groups on it.
///
/// `ok` for anything that worked, which is most calls.
pub fn outcome_of(call: &ToolCall, result: &Value) -> (&'static str, String) {
    let Some(error) = result.get("error").and_then(Value::as_str) else {
        return ("ok", String::new());
    };
    let lower = error.to_lowercase();
    let kind = if lower.starts_with("no such tool") {
        // The model asked for something that does not exist. A prompt problem, not a house one.
        "unknown_tool"
    } else if lower.starts_with("nothing here matches")
        || lower.starts_with("no room matching")
        || lower.starts_with("no automation")
        || lower.starts_with("no suggestion")
    {
        // The one that matters: the house does not have the thing that was asked for.
        "not_found"
    } else if lower.contains("could mean") {
        // Several things matched. Not a missing device — an ambiguous *name*, which is fixed by
        // renaming something rather than by buying anything.
        "ambiguous"
    } else if lower.contains("required")
        || lower.starts_with("which ")
        || lower.contains("no room given")
    {
        // The call itself was incomplete. Says nothing about the house.
        "incomplete"
    } else if result.get("available").is_some() {
        // The device exists and cannot do this. The other request worth mining: somebody keeps
        // asking a switch to dim, and either the driver under-declared it (see
        // `driver::lint`) or they want a dimmer there.
        "unsupported"
    } else if lower.contains("no history") || lower.contains("not keeping history") {
        "no_history"
    } else {
        "refused"
    };
    // Bounded, because it is stored per call and a driver is free to be verbose.
    let mut detail = error.to_string();
    if detail.len() > 200 {
        detail.truncate(200);
        detail.push('…');
    }
    let _ = call;
    (kind, detail)
}

/// Everything history wants to know about one tool call.
///
/// `said` and `surface` come from the caller because core cannot know them: by the time a call
/// arrives the utterance has already been turned into arguments, and only the thing that did the
/// turning still has the sentence.
pub fn intent_of(
    call: &ToolCall,
    result: &Value,
    room: Option<crate::house::project::RoomId>,
    said: &str,
    surface: &str,
) -> crate::house::store::Intent {
    let (outcome, detail) = outcome_of(call, result);
    crate::house::store::Intent {
        surface: surface.to_string(),
        room,
        said: said.to_string(),
        tool: call.name.clone(),
        target: target_of(call),
        outcome: outcome.to_string(),
        detail,
        // Filled by the one intent writer, which is the only place that has the request. See
        // `super::record_intent`.
        ..Default::default()
    }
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

fn list_rooms(rt: &mut Runtime, a: &Value, _cx: &Ctx) -> Value {
    let detailed = a.get("detail").and_then(Value::as_bool) == Some(true);
    let rooms = rt
        .project
        .rooms
        .iter()
        .map(|room| {
            let mut result = json!({
                "room": room.title,
                "aliases": room.aliases,
                "devices": room.bindings.len(),
            });
            if detailed {
                // The private /rooms directory feeds deterministic parsing. Keep its contracts,
                // but do not make a model asking for twelve room names ingest every device schema.
                // Floors and labels are plural selectors rather than aliases: they let NLP
                // compile "every downstairs light" without pretending that "downstairs"
                // identifies one arbitrary room.
                result["floor"] = json!(room.floor);
                result["labels"] = json!(room.labels);
                result["device_names"] = json!(
                    room.bindings
                        .iter()
                        .filter_map(|id| {
                            rt.project.binding(*id).map(|binding| binding.name.clone())
                        })
                        .collect::<Vec<_>>()
                );
                // Existing scene names are part of the deterministic speech directory too. A
                // missing exact name must reach the model so it can decide whether to create a
                // scene; a present exact name can be recalled without inference.
                result["scenes"] = json!(crate::house::scene::titles(&rt.project, room.id));
                result["device_directory"] = json!(
                    room.bindings
                        .iter()
                        .filter_map(|id| {
                            let binding = rt.project.binding(*id)?;
                            let device = rt.project.device(binding.device)?;
                            let commands = rt
                                .contract_of(*id)
                                .map(|contract| contract.commands.clone())
                                .unwrap_or_default();
                            let members = rt.member_bindings_of(*id);
                            let member_names = members
                                .iter()
                                .filter_map(|member| {
                                    rt.project
                                        .binding(*member)
                                        .map(|binding| binding.name.clone())
                                })
                                .collect::<Vec<_>>();
                            Some(json!({
                                "id": binding.id,
                                "name": binding.name,
                                "kind": binding.proxy_type,
                                "aliases": device.context.aliases,
                                "commands": commands,
                                "is_group": rt.is_group(binding.device),
                                "group": rt.group_binding_of(*id),
                                "members": members,
                                "member_names": member_names,
                            }))
                        })
                        .collect::<Vec<_>>()
                );
            }
            result
        })
        .collect::<Vec<_>>();
    json!({ "rooms": rooms })
}

fn get_room(rt: &mut Runtime, a: &Value, _cx: &Ctx) -> Value {
    let Some(q) = str_arg(a, "room") else {
        return json!({ "error": "no room given" });
    };
    match resolve_room(&rt.project, &q) {
        Err(e) => json!({ "error": e.to_string() }),
        Ok(id) => {
            let lights = rt
                .room_light_leaves(id)
                .into_iter()
                .filter_map(|binding| {
                    let named = rt.project.binding(binding)?;
                    let state = rt.state_of(binding);
                    let on = state
                        .and_then(|state| state.get("on"))
                        .and_then(Value::as_bool);
                    let level = state
                        .and_then(|state| state.get("level"))
                        .and_then(Value::as_u64);
                    let status = match (on, level) {
                        (Some(false), _) | (_, Some(0)) => "off",
                        (Some(true), _) | (_, Some(1..)) => "on",
                        _ => "unknown",
                    };
                    Some(json!({
                        "name": named.name,
                        "status": status,
                        "state": state_summary(rt, binding),
                    }))
                })
                .collect::<Vec<_>>();
            let on = lights
                .iter()
                .filter(|light| light["status"] == "on")
                .count();
            let off = lights
                .iter()
                .filter(|light| light["status"] == "off")
                .count();
            let unknown = lights.len().saturating_sub(on + off);
            let state = match (lights.is_empty(), on, off, unknown) {
                (true, _, _, _) => "none",
                (false, 0, _, 0) => "off",
                (false, _, 0, 0) => "on",
                (false, _, _, 0) => "mixed",
                _ => "unknown",
            };
            json!({
                "room": room_digest(rt, id),
                "lighting": { "state": state, "on": on, "off": off,
                    "unknown": unknown, "lights": lights },
            })
        }
    }
}

/// The room's shelf, then each box's own list.
///
/// Two lists rather than one merged one, because they are different claims and the difference is
/// what makes this useful. The shelf is what the household set this room up to watch; a box's
/// list is everything somebody ever installed on it, which is long, full of things nobody opens,
/// and spelled the way that vendor spells it.
///
/// Shelf first for the same reason it is first on the screen: it is the answer almost every time,
/// and the boxes are where you look when it is not.
fn list_apps(rt: &mut Runtime, a: &Value, _cx: &Ctx) -> Value {
    let Some(q) = str_arg(a, "room") else {
        return json!({ "error": "no room given" });
    };
    let room = match resolve_room(&rt.project, &q) {
        Ok(id) => id,
        Err(e) => return json!({ "error": e.to_string() }),
    };

    let players: Vec<Value> = rt
        .room_players(room)
        .into_iter()
        .filter_map(|player| {
            let listed = rt.reported_apps(player.binding);
            // A box that will not say what it has — a SmartCast set — is left out rather than
            // listed as empty. "The VIZIO has no apps" is false and is the kind of thing a model
            // repeats to somebody standing in front of a television full of them.
            (!listed.is_empty()).then(|| {
                json!({
                    "device": player.binding,
                    "name": player.name,
                    "busy": player.busy,
                    "apps": listed,
                })
            })
        })
        .collect();

    json!({
        "room": rt.project.room(room).map(|r| r.title.clone()),
        // `null` where nobody has curated this room: it offers whatever its boxes have, and there
        // is no shorter answer than the lists below.
        "shelf": rt.shelved_apps(room),
        "on_each_box": players,
        "note": "Prefer the shelf. Spell an app to launch_app however it appears here; \
                 room_command launch_app will find a box that has it.",
    })
}

fn get_world_model(rt: &mut Runtime, a: &Value, _cx: &Ctx) -> Value {
    if rt.project.world.is_empty() {
        return json!({ "ok": true, "reading": true, "world": null,
            "note": "No physical world model has been drawn yet." });
    }
    let mut world = rt
        .project
        .world
        .context_with_state(&rt.project, rt.all_state());
    if let Some(query) = str_arg(a, "floor") {
        let needle = query.to_lowercase();
        let mut kept = std::collections::BTreeSet::new();
        if let Some(floors) = world.get_mut("floors").and_then(Value::as_array_mut) {
            floors.retain(|floor| {
                let matches = floor
                    .get("name")
                    .and_then(Value::as_str)
                    .is_some_and(|name| name.to_lowercase().contains(&needle));
                if matches {
                    if let Some(id) = floor.get("id").and_then(Value::as_str) {
                        kept.insert(id.to_string());
                    }
                }
                matches
            });
        }
        if let Some(devices) = world
            .get_mut("placed_devices")
            .and_then(Value::as_array_mut)
        {
            devices.retain(|device| {
                device
                    .get("floors")
                    .and_then(Value::as_array)
                    .is_some_and(|floors| {
                        floors
                            .iter()
                            .filter_map(Value::as_str)
                            .any(|floor| kept.contains(floor))
                    })
                    || device
                        .get("floor")
                        .and_then(Value::as_str)
                        .is_some_and(|floor| kept.contains(floor))
            });
            for device in devices {
                if let Some(appearances) = device
                    .get_mut("floor_appearances")
                    .and_then(Value::as_array_mut)
                {
                    appearances.retain(|appearance| {
                        appearance
                            .get("floor")
                            .and_then(Value::as_str)
                            .is_some_and(|floor| kept.contains(floor))
                    });
                }
            }
        }
    }
    json!({ "ok": true, "reading": true, "world": world })
}
fn automation_input(
    rt: &Runtime,
    doc: &Value,
    room: Option<RoomId>,
) -> Result<crate::house::automation::Automation, String> {
    if doc.get("then").is_some() {
        let draft: crate::house::automation::DraftAutomation = serde_json::from_value(doc.clone())
            .map_err(|error| {
                format!("could not read the friendly create_automation draft: {error}")
            })?;
        return draft.compile(rt, room);
    }
    match serde_json::from_value::<crate::house::automation::Automation>(doc.clone()) {
        Ok(rule) => Ok(rule),
        Err(saved_error) => {
            let draft: crate::house::automation::DraftAutomation =
                serde_json::from_value(doc.clone()).map_err(|draft_error| {
                    format!(
                        "expected a saved rule or friendly create_automation draft: \
                         {draft_error} (saved-format error: {saved_error})"
                    )
                })?;
            draft.compile(rt, room)
        }
    }
}

fn preview_automation(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let Some(doc) = a.get("automation") else {
        return json!({ "error": "automation is required" });
    };
    let rule = match automation_input(rt, doc, cx.room) {
        Ok(rule) => rule,
        Err(error) => return json!({ "error": format!("could not read that rule: {error}") }),
    };
    let conditions_hold = Some(rt.automation_conditions_hold(&rule));
    let doc = serde_json::to_value(&rule).expect("automation is serializable");
    let mut preview =
        rt.project
            .world
            .preview_automation(&rt.project, rt.all_state(), &doc, conditions_hold);
    preview["reading"] = json!(true);
    preview
}

fn verify_automation(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let Some(doc) = a.get("automation") else {
        return json!({ "error": "automation is required" });
    };
    let rule = match automation_input(rt, doc, cx.room) {
        Ok(rule) => rule,
        Err(error) => return json!({ "error": format!("could not read that rule: {error}") }),
    };
    let verification =
        crate::house::insight::verify(rt, cx.store, &rule, crate::house::automation::unix_now());
    json!({ "ok": verification.ok, "verification": verification })
}

fn propose_automation(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let Some(store) = cx.store else {
        return json!({ "error": "this controller has no history store, so it cannot verify a proposed routine" });
    };
    let proposal: crate::house::insight::Proposal = match serde_json::from_value(a.clone()) {
        Ok(proposal) => proposal,
        Err(e) => {
            return json!({ "error": format!("a proposal needs a routine and a checkable claim: {e}") });
        }
    };
    match crate::house::insight::propose(rt, store, &proposal, crate::house::automation::unix_now())
    {
        Ok(suggestion) => json!({
            "ok": true,
            "routine": suggestion.id,
            "rule": describe(rt, &suggestion.draft),
            "evidence": suggestion.evidence,
            "support": suggestion.support,
            "days": suggestion.days,
            "confidence": (suggestion.precision * 100.0).round() as i64,
            "next": "verified against history and waiting for independent review; it has not been enabled",
        }),
        Err(refused) => json!({ "error": refused.because, "detail": refused.detail }),
    }
}

fn list_devices(rt: &mut Runtime, a: &Value, _cx: &Ctx) -> Value {
    let room = str_arg(a, "room").and_then(|q| resolve_room(&rt.project, &q).ok());
    let kind = str_arg(a, "kind");
    let query_terms = str_arg(a, "query")
        .unwrap_or_default()
        .to_lowercase()
        .split(|character: char| !character.is_alphanumeric())
        .filter(|term| term.len() >= 3)
        .filter(|term| !matches!(*term, "the" | "that" | "this" | "with" | "from"))
        .map(str::to_string)
        .collect::<Vec<_>>();
    let devices: Vec<Value> = rt
        .project
        .bindings
        .iter()
        .filter(|b| kind.as_ref().is_none_or(|k| &b.proxy_type == k))
        .filter(|b| {
            room.and_then(|r| rt.project.room(r))
                .is_none_or(|r| r.bindings.contains(&b.id))
        })
        .filter(|b| {
            if query_terms.is_empty() {
                return true;
            }
            let device = rt.project.device(b.device);
            let containing_room = rt.project.room_of(b.id).and_then(|id| rt.project.room(id));
            let mut searchable = format!("{} {}", b.name, b.proxy_type).to_lowercase();
            if let Some(device) = device {
                searchable.push(' ');
                searchable.push_str(&device.name.to_lowercase());
                searchable.push(' ');
                searchable.push_str(&device.context.aliases.join(" ").to_lowercase());
                searchable.push(' ');
                searchable.push_str(&device.context.description.to_lowercase());
                searchable.push(' ');
                searchable.push_str(&device.context.notes.join(" ").to_lowercase());
                searchable.push(' ');
                searchable.push_str(&serde_json::to_string(&device.context.facts).unwrap_or_default().to_lowercase());
            }
            if let Some(containing_room) = containing_room {
                searchable.push(' ');
                searchable.push_str(&containing_room.title.to_lowercase());
                searchable.push(' ');
                searchable.push_str(&containing_room.aliases.join(" ").to_lowercase());
            }
            query_terms.iter().any(|term| searchable.contains(term))
        })
        .map(|b| {
            let device = rt.project.device(b.device);
            let containing_room = rt.project.room_of(b.id).and_then(|id| rt.project.room(id));
            let members = rt.member_bindings_of(b.id);
            let member_names = members
                .iter()
                .filter_map(|member| {
                    rt.project
                        .binding(*member)
                        .map(|binding| binding.name.clone())
                })
                .collect::<Vec<_>>();
            json!({
                "id": b.id,
                "name": b.name,
                "kind": b.proxy_type,
                "room": containing_room.map(|room| room.title.clone()),
                "aliases": device.map(|device| device.context.aliases.clone()).unwrap_or_default(),
                "description": device.map(|device| device.context.description.clone()).unwrap_or_default(),
                "state": state_summary(rt, b.id),
                "commands": rt.contract_of(b.id)
                    .map(|contract| contract.commands.clone())
                    .unwrap_or_default(),
                "is_group": rt.is_group(b.device),
                "group": rt.group_binding_of(b.id),
                "members": members,
                "member_names": member_names,
            })
        })
        .collect();
    json!({ "devices": devices })
}

fn device_command(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let (Some(device), Some(command)) = (str_arg(a, "device"), str_arg(a, "command")) else {
        return json!({ "error": "device and command are both required" });
    };
    let room = str_arg(a, "room")
        .and_then(|q| resolve_room(&rt.project, &q).ok())
        .or(cx.room);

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

    // Through `Issued` rather than straight at `Runtime::command`: this is the data plane, and
    // the point of it being data is that a second controller could be handed the same value and
    // reach the same house. Constructing it here is also what makes the caller name a cause —
    // before this, every command from every door landed in history as `Person(Unknown)` because
    // that is what the runtime happens to default to. See ARCHITECTURE.md §0d.
    let issued = Issued::new(
        Command::Device {
            binding,
            command,
            args,
        },
        Cause::Person(cx.surface),
        rt.now(),
    );
    match issued.apply(rt) {
        // A driver that only logged a warning did not do the thing. Reporting `ok`
        // here is how an assistant ends up cheerfully confirming nothing happened.
        Ok(outcome) => {
            let refused: Vec<&str> = outcome
                .events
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
            } else if outcome.steps.is_empty() && !outcome.problems.is_empty() {
                json!({ "error": outcome.problems.join("; "), "problems": outcome.problems })
            } else {
                json!({
                    "ok": true,
                    "device": rt.project.binding(binding).map(|b| b.name.clone()),
                    "state": state_summary(rt, binding),
                    "did": outcome.steps,
                    "events": model_events(&outcome.events),
                    "problems": outcome.problems,
                    "fired": outcome.fired,
                })
            }
        }
        // The contract refused it. Telling the model what IS available turns a dead
        // end into a retry that works.
        Err(e) => json!({
            "error": e,
            "available": rt.contract_of(binding).map(|c| c.commands.clone()),
        }),
    }
}

/// Ask a media device what it can play, and collect the answer on a later call.
///
/// # Why this does not simply return the results
///
/// A command cannot hand anything back, so a driver answers a `browse` with a notification —
/// and this holds `&mut Runtime`, which is the same lock [`crate::transport::Io`] needs to
/// deliver one. Waiting here would not be slow, it would deadlock: the reply cannot arrive
/// until this returns. `job.rs` states the rule and calls it load-bearing; this is what it
/// looks like from a tool.
///
/// So the call is idempotent and answers `pending` until the page turns up. Calling again with
/// the same arguments collects it; calling with different ones asks a new question. A model
/// retrying a tool that said "call again" is the one thing models reliably do.
fn browse_media(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let Some(device) = str_arg(a, "device") else {
        return json!({ "error": "which device?" });
    };
    let room = str_arg(a, "room")
        .and_then(|q| resolve_room(&rt.project, &q).ok())
        .or(cx.room);

    let binding = match device.trim().parse::<BindingId>() {
        Ok(id) if rt.project.binding(id).is_some() => Ok(id),
        _ => resolve_device(rt, &device, room),
    };
    let binding = match binding {
        Ok(b) => b,
        Err(e) => return json!({ "error": e.to_string() }),
    };

    let query = str_arg(a, "query").unwrap_or_default();
    let node = str_arg(a, "node").unwrap_or_default();
    let searching = !query.trim().is_empty();

    // The token *is* the request, so a cached page identifies which question it answers
    // without core keeping a second map in step with the first.
    let token = format!("ai:{}:{}", if searching { &query } else { "" }, node);

    // A page whose token matches is the answer to exactly this. An empty one is accepted too:
    // a driver need not echo the token — a Roku's `search` takes neither token nor query — and
    // the page was cleared before asking, so anything present arrived since.
    if let Some(page) = rt.browse_results(binding)
        && (page.token == token || page.token.is_empty())
    {
        let count = page.items.as_array().map(Vec::len).unwrap_or(0);
        return json!({
            "device": rt.project.binding(binding).map(|b| b.name.clone()),
            "items": page.items,
            "count": count,
            "total": page.total,
            "searched": page.from_search,
        });
    }

    let contract = rt.contract_of(binding);
    let can = |c: &str| contract.is_some_and(|k| k.supports(c));
    let command = if searching { "search" } else { "browse" };
    if !can(command) {
        return json!({
            "error": format!("{device} cannot {command}"),
            "available": contract.map(|c| c.commands.clone()),
        });
    }

    // Cleared before asking, so a caller that gives up cannot read the previous answer on some
    // later call and take it for this one.
    rt.clear_browse(binding);

    let mut args = Args::new();
    args.insert("token".into(), json!(token));
    if searching {
        args.insert("query".into(), json!(query));
    } else if !node.is_empty() {
        args.insert("node".into(), json!(node));
    }

    let issued = Issued::new(
        Command::Device {
            binding,
            command: command.to_string(),
            args,
        },
        Cause::Person(cx.surface),
        rt.now(),
    );
    match issued.apply(rt) {
        Ok(outcome) => {
            let refused: Vec<&str> = outcome
                .events
                .iter()
                .filter_map(|e| match e {
                    crate::runtime::Event::Log { level, msg, .. } if level == "warn" => {
                        Some(msg.as_str())
                    }
                    _ => None,
                })
                .collect();
            if !refused.is_empty() {
                return json!({ "error": refused.join("; ") });
            }
            json!({
                "pending": true,
                "message": "asked the device — call browse_media again with the same arguments \
                            to collect the results",
            })
        }
        Err(e) => json!({ "error": e }),
    }
}

/// Resolve provider-owned music without making the caller know which service device owns it.
/// The result carries the stable Music Assistant URI that an alarm can safely persist.
pub(super) fn search_media(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let Some(query) = str_arg(a, "query").filter(|query| !query.trim().is_empty()) else {
        return json!({ "error": "query is required" });
    };
    let mut services = rt
        .project
        .bindings
        .iter()
        .filter(|binding| binding.proxy_type == "media_service")
        .filter(|binding| {
            rt.contract_of(binding.id)
                .is_some_and(|contract| contract.supports("search"))
        })
        .map(|binding| binding.id)
        .collect::<Vec<_>>();
    if services.len() > 1 {
        let online = services
            .iter()
            .copied()
            .filter(|binding| {
                rt.state_of(*binding)
                    .and_then(|state| state.get("online"))
                    .and_then(Value::as_bool)
                    == Some(true)
            })
            .collect::<Vec<_>>();
        if online.len() == 1 {
            services = online;
        }
    }
    let [binding] = services.as_slice() else {
        if services.is_empty() {
            return json!({
                "error": "no searchable music service is configured; connect Music Assistant first"
            });
        }
        return json!({
            "error": "more than one music service is configured; leave only one online search provider",
            "services": services.iter().filter_map(|id| rt.project.binding(*id).map(|binding| binding.name.clone())).collect::<Vec<_>>(),
        });
    };
    let binding = *binding;
    let limit = a
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(10)
        .clamp(1, 25);
    let media_types = a
        .get("media_types")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_else(|| {
            vec![
                json!("track"),
                json!("playlist"),
                json!("album"),
                json!("artist"),
            ]
        });
    let token = format!(
        "media:{}:{}:{}",
        query.trim().to_ascii_lowercase(),
        limit,
        serde_json::to_string(&media_types).unwrap_or_default()
    );

    if let Some(page) = rt.browse_results(binding)
        && page.from_search
        && (page.token == token || page.token.is_empty())
    {
        let items = page
            .items
            .as_str()
            .and_then(|items| serde_json::from_str::<Value>(items).ok())
            .unwrap_or_else(|| page.items.clone());
        let count = items.as_array().map(Vec::len).unwrap_or(0);
        return json!({
            "service": rt.project.binding(binding).map(|binding| binding.name.clone()),
            "query": query,
            "items": items,
            "count": count,
            "total": page.total,
        });
    }

    rt.clear_browse(binding);
    let mut args = Args::new();
    args.insert("query".into(), json!(query));
    args.insert("token".into(), json!(token));
    args.insert("limit".into(), json!(limit));
    args.insert(
        "media_types".into(),
        json!(serde_json::to_string(&media_types).unwrap_or_else(|_| "[]".into())),
    );
    let issued = Issued::new(
        Command::Device {
            binding,
            command: "search".into(),
            args,
        },
        Cause::Person(cx.surface),
        rt.now(),
    );
    match issued.apply(rt) {
        Ok(outcome) => {
            let refused = outcome
                .events
                .iter()
                .filter_map(|event| match event {
                    crate::runtime::Event::Log { level, msg, .. } if level == "warn" => {
                        Some(msg.as_str())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            if refused.is_empty() {
                json!({
                    "pending": true,
                    "message": "searching the music providers — call search_media again unchanged to collect the results",
                })
            } else {
                json!({ "error": refused.join("; ") })
            }
        }
        Err(error) => json!({ "error": error }),
    }
}

fn resolve_scene(rt: &Runtime, query: &str, room: Option<RoomId>) -> Result<u32, ResolveError> {
    if let Ok(id) = query.trim().parse::<u32>()
        && rt.project.scene(id).is_some()
    {
        return Ok(id);
    }
    // Use the same exact-name precedence as room activation. Imported providers commonly expose
    // duplicate titles; returning an ambiguity here after activate_scene just chose one makes an
    // otherwise valid edit impossible.
    if let Some(id) = rt.project.scene_named(room, query) {
        return Ok(id);
    }
    let candidates = rt
        .project
        .scenes
        .iter()
        .filter(|scene| {
            room.is_none_or(|room| scene.rooms.is_empty() || scene.rooms.contains(&room))
        })
        .map(|scene| {
            (
                score(&scene.title, query).max(score(&scene.key, query)),
                scene.title.clone(),
                scene.id,
            )
        })
        .collect();
    best(query, candidates)
}

fn requested_scene_rooms(rt: &Runtime, a: &Value) -> Result<Option<Vec<RoomId>>, ResolveError> {
    let mut named: Vec<String> = a
        .get("rooms")
        .and_then(Value::as_array)
        .map(|rooms| {
            rooms
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let explicit = a.get("rooms").is_some() || a.get("room").is_some();
    if named.is_empty()
        && let Some(room) = str_arg(a, "room")
    {
        named.push(room);
    }
    if !explicit {
        return Ok(None);
    }
    if named.is_empty()
        || named
            .iter()
            .any(|room| matches!(room.trim(), "house" | "whole house" | "everywhere"))
    {
        return Ok(Some(Vec::new()));
    }
    let mut rooms = Vec::new();
    for name in named {
        rooms.push(resolve_room(&rt.project, &name)?);
    }
    rooms.sort_unstable();
    rooms.dedup();
    Ok(Some(rooms))
}

fn scene_result(rt: &Runtime, scene: &crate::house::scene::Scene) -> Value {
    let actions: Vec<Value> = scene
        .steps
        .iter()
        .map(|step| {
            json!({
                "kind": "device", "binding": step.binding,
                "command": step.command, "args": step.args,
            })
        })
        .collect();
    let preview = rt.project.world.preview_automation(
        &rt.project,
        rt.all_state(),
        &json!({ "name": scene.title, "trigger": [], "condition": [], "action": actions }),
        Some(true),
    );
    json!({
        "id": scene.id,
        "name": scene.title,
        "rooms": scene.rooms.iter().filter_map(|id| rt.project.room(*id).map(|room| room.title.clone())).collect::<Vec<_>>(),
        "steps": scene.steps.iter().map(|step| json!({
            "binding": step.binding,
            "device": rt.project.binding(step.binding).map(|binding| binding.name.clone()),
            "command": step.command,
            "args": step.args,
        })).collect::<Vec<_>>(),
        "preview": preview,
        "deployment": rt.project.scene_deployment(scene),
        "authority": scene.authority,
        "borrowed": scene.borrowed,
        "animation": scene.animation,
        "stored_on": if scene.borrowed.is_some() { "provider" } else { "core" },
        "bridge_writes": scene.authority == crate::house::scene::SceneAuthority::Juno,
    })
}

fn list_scenes(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let requested_scene = str_arg(a, "scene");
    let scene_id = match requested_scene.as_deref() {
        Some(query) => match resolve_scene(rt, query, cx.room) {
            Ok(id) => Some(id),
            Err(error) => return json!({ "error": error.to_string() }),
        },
        None => None,
    };
    let room = match str_arg(a, "room") {
        Some(name) => match resolve_room(&rt.project, &name) {
            Ok(id) => Some(id),
            Err(error) => return json!({ "error": error.to_string() }),
        },
        None => cx.room,
    };
    let detailed = a.get("detail").and_then(Value::as_bool) == Some(true);
    if detailed && scene_id.is_none() {
        return json!({ "error": "detail requires one scene name or id" });
    }
    let scenes = rt
        .project
        .scenes
        .iter()
        .filter(|scene| {
            scene_id.is_some_and(|id| scene.id == id)
                || (scene_id.is_none()
                    && room.is_none_or(|id| scene.rooms.is_empty() || scene.rooms.contains(&id)))
        })
        .map(|scene| {
            if detailed {
                scene_result(rt, scene)
            } else {
                json!({
                    "id": scene.id,
                    "name": scene.title,
                    "rooms": scene.rooms.iter().filter_map(|id| {
                        rt.project.room(*id).map(|room| room.title.clone())
                    }).collect::<Vec<_>>(),
                    "steps": scene.steps.len(),
                    "authority": scene.authority,
                    "stored_on": if scene.borrowed.is_some() { "provider" } else { "core" },
                })
            }
        })
        .collect::<Vec<_>>();
    json!({
        "ok": true,
        "reading": true,
        "scenes": scenes,
        "storage": "core",
        "bridge_writes": false,
    })
}

fn save_scene(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let existing_id = match str_arg(a, "scene") {
        Some(query) => match resolve_scene(rt, &query, cx.room) {
            Ok(id) => Some(id),
            Err(error) => return json!({ "error": error.to_string() }),
        },
        None => None,
    };
    let existing = existing_id.and_then(|id| rt.project.scene(id)).cloned();
    let name = str_arg(a, "name").or_else(|| existing.as_ref().map(|scene| scene.title.clone()));
    let Some(name) = name.filter(|name| !name.trim().is_empty()) else {
        return json!({ "error": "what should it be called?" });
    };
    let requested_rooms = match requested_scene_rooms(rt, a) {
        Ok(rooms) => rooms,
        Err(error) => return json!({ "error": error.to_string() }),
    };

    // The terse voice form remains capture: "save this as Relax" does not need the assistant
    // to enumerate fixtures it can already read. An explicit edit, or a lights array, is a
    // composition and never changes a physical light while it is being designed.
    if a.get("lights").is_none() && existing.as_ref().is_none_or(|scene| scene.title == name) {
        // The tool contract says an omitted lights array captures live state. For an existing
        // scene preserve its established cross-room scope unless the caller explicitly supplied
        // `rooms`. A singular `room` is often just where the voice came from, while `rooms` is a
        // deliberate scope edit such as adding a kitchen to a living-room movie scene.
        let rooms = if a.get("rooms").is_some() {
            requested_rooms.unwrap_or_default()
        } else {
            existing
                .as_ref()
                .map(|scene| scene.rooms.clone())
                .unwrap_or_else(|| requested_rooms.unwrap_or_else(|| cx.room.into_iter().collect()))
        };
        return match rt.capture_scene(&rooms, &name) {
            Ok(id) => {
                let scene = rt.project.scene(id).expect("a captured scene exists");
                json!({ "ok": true, "scene": scene_result(rt, scene) })
            }
            Err(error) => json!({ "error": error }),
        };
    }

    let mut steps = existing
        .as_ref()
        .map(|scene| scene.steps.clone())
        .unwrap_or_default();
    if let Some(lights) = a.get("lights").and_then(Value::as_array) {
        for light in lights {
            let Some(device_name) = light.get("device").and_then(Value::as_str) else {
                return json!({ "error": "every scene light needs a device" });
            };
            let room = light
                .get("room")
                .and_then(Value::as_str)
                .and_then(|room| resolve_room(&rt.project, room).ok())
                .or_else(|| {
                    requested_rooms
                        .as_ref()
                        .and_then(|rooms| (rooms.len() == 1).then(|| rooms[0]))
                })
                .or(cx.room);
            let binding_id = match device_name.trim().parse::<BindingId>() {
                Ok(id) if rt.project.binding(id).is_some() => id,
                _ => match resolve_device(rt, device_name, room) {
                    Ok(id) => id,
                    Err(error) => return json!({ "error": error.to_string() }),
                },
            };
            let Some(binding) = rt.project.binding(binding_id) else {
                return json!({ "error": format!("no binding {binding_id}") });
            };
            if !matches!(binding.proxy_type.as_str(), "light" | "switch") {
                return json!({ "error": format!("{} is not a light", binding.name) });
            }
            steps.retain(|step| step.binding != binding_id);
            let remove = light.get("include").and_then(Value::as_bool) == Some(false)
                || light.get("level").is_some_and(Value::is_null);
            if remove {
                continue;
            }
            let Some(level) = light.get("level").and_then(Value::as_f64) else {
                return json!({ "error": format!("a level is required for {}", binding.name) });
            };
            if !(0.0..=100.0).contains(&level) {
                return json!({ "error": format!("{}'s level must be 0 to 100", binding.name) });
            }
            let level = level.round() as u64;
            let Some(contract) = rt.contract_of(binding_id) else {
                return json!({ "error": format!("{}'s driver is not loaded", binding.name) });
            };
            let (command, args) = if level == 0 {
                ("off".to_string(), Args::new())
            } else if contract
                .commands
                .iter()
                .any(|command| command == "set_level")
            {
                (
                    "set_level".to_string(),
                    Args::from([("level".into(), json!(level))]),
                )
            } else {
                ("on".to_string(), Args::new())
            };
            steps.push(crate::house::scene::SceneStep {
                binding: binding_id,
                command,
                args,
            });
        }
    }
    if steps.is_empty() {
        return json!({ "error": "a scene with no lights is not a scene" });
    }
    let rooms = requested_rooms
        .or_else(|| existing.as_ref().map(|scene| scene.rooms.clone()))
        .unwrap_or_else(|| {
            let mut rooms: Vec<RoomId> = steps
                .iter()
                .filter_map(|step| rt.project.room_of(step.binding))
                .collect();
            rooms.sort_unstable();
            rooms.dedup();
            rooms
        });
    let borrowed_override = existing
        .as_ref()
        .is_some_and(|scene| scene.authority == crate::house::scene::SceneAuthority::Borrowed);
    let id = match existing_id.filter(|_| !borrowed_override) {
        Some(id) => match rt.project.update_scene(id, &name, rooms, steps) {
            Ok(id) => id,
            Err(error) => return json!({ "error": error }),
        },
        None => rt.project.put_scene(&name, rooms, steps),
    };
    let scene = rt.project.scene(id).expect("a saved scene exists");
    json!({
        "ok": true,
        "scene": scene_result(rt, scene),
        "forked_from_provider": borrowed_override,
    })
}

fn delete_scene(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let Some(query) = str_arg(a, "scene") else {
        return json!({ "error": "scene is required" });
    };
    let id = match resolve_scene(rt, &query, cx.room) {
        Ok(id) => id,
        Err(error) => return json!({ "error": error.to_string() }),
    };
    let title = rt
        .project
        .scene(id)
        .map(|scene| scene.title.clone())
        .unwrap_or_default();
    match rt.project.remove_scene(id) {
        Ok(true) => json!({ "ok": true, "deleted": title }),
        Ok(false) => json!({ "error": format!("no scene {id}") }),
        Err(error) => json!({ "error": error }),
    }
}

fn room_command(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let Some(command) = str_arg(a, "command") else {
        return json!({ "error": "command is required" });
    };
    // Browser controls already received the canonical id in `/snapshot`; do not translate that
    // stable identity back through an editable display title.  Spoken/model calls continue to
    // use room names and aliases.  Sending both also keeps new WebUIs compatible with old Core.
    let room = if let Some(id) = a.get("room_id").and_then(Value::as_u64) {
        let id = id as crate::house::project::RoomId;
        if rt.project.room(id).is_none() {
            return json!({ "error": format!("no room {id}") });
        }
        id
    } else {
        let Some(room_q) = str_arg(a, "room") else {
            return json!({ "error": "room is required" });
        };
        let Ok(room) = resolve_room(&rt.project, &room_q) else {
            return json!({ "error": format!("no room matching `{room_q}`") });
        };
        room
    };

    let mut call_args = nested_args(a);

    // In ordinary speech “watch TV” names the display, not an originating HDMI/network source.
    // A small tool caller often preserves that noun as args.source. Routing from a display can
    // never work, but the low-risk intent is still unambiguous: power on this room's one video
    // sink. Keep real source names (Roku, Player, console, app) on the normal path below.
    let display_as_source = call_args
        .get("source")
        .and_then(Value::as_str)
        .map(|source| source.trim().to_ascii_lowercase())
        .is_some_and(|source| {
            matches!(
                source.as_str(),
                "tv" | "television" | "screen" | "screen (tv)"
            )
        });
    if command == "watch"
        && display_as_source
        && let Some(display) = rt.room_video_sink(room)
    {
        return device_command(
            rt,
            &json!({ "device": display.to_string(), "command": "on" }),
            cx,
        );
    }

    // Scene ids/names are called `scene` everywhere else on the AI surface (`save_scene`,
    // `delete_scene`, scene results). Models therefore occasionally carry that same noun into
    // room_command even though the underlying room command predates those tools and calls it
    // `name`. Both spellings identify exactly the same already-resolved scene; normalizing the
    // alias here keeps a valid activation from failing with the especially unhelpful “which
    // scene?” after the model has just listed it.
    if command == "activate_scene" && !call_args.contains_key("name") {
        if let Some(scene) = call_args
            .remove("scene")
            .or_else(|| a.get("scene").cloned())
        {
            call_args.insert("name".into(), scene);
        }
    }

    // `watch`/`listen` name a source in words; the room engine works in bindings.
    if let Some(Value::String(said)) = call_args.get("source").cloned() {
        match resolve_device(rt, &said, Some(room)) {
            Ok(b) => {
                call_args.insert("source".into(), json!(b));
            }
            Err(e) => return json!({ "error": e.to_string() }),
        }
    }

    // Runtime's `off` deliberately means AV-only because a physical remote power key must not
    // darken the room when somebody merely stops watching television. The AI/API tool is the
    // explicitly labelled whole-room "Everything off" action, so its contract is broader: stop
    // AV and turn out the lights. Keep that policy at this boundary instead of changing the
    // runtime command shared by remotes, keypads, automations, and media controls.
    if command == "off" {
        let mut combined = crate::house::room::Outcome::default();
        for actual in ["off", "all_lights_off"] {
            let issued = Issued::new(
                Command::Room {
                    room,
                    command: actual.into(),
                    args: Args::new(),
                },
                Cause::Person(cx.surface),
                rt.now(),
            );
            match issued.apply(rt) {
                Ok(outcome) => {
                    combined.steps.extend(outcome.steps);
                    combined.events.extend(outcome.events);
                    combined.problems.extend(outcome.problems);
                    combined.fired.extend(outcome.fired);
                    combined.volume = outcome.volume.or(combined.volume);
                }
                Err(error) => combined.problems.push(error),
            }
        }
        if combined.steps.is_empty() {
            return json!({
                "error": if combined.problems.is_empty() {
                    "no device in that room accepted `off`".into()
                } else {
                    combined.problems.join("; ")
                },
                "problems": combined.problems,
            });
        }
        return json!({
            "ok": true,
            "did": combined.steps,
            "events": model_events(&combined.events),
            "problems": combined.problems,
            "fired": combined.fired,
            "volume": combined.volume,
        });
    }

    // The same door as a device command, for the same reason — and here it matters more: one
    // room command fans out to a dozen devices, and every one of them inherits this cause.
    let issued = Issued::new(
        Command::Room {
            room,
            command: command.clone(),
            args: call_args,
        },
        Cause::Person(cx.surface),
        rt.now(),
    );
    match issued.apply(rt) {
        Ok(outcome) if outcome.steps.is_empty() => json!({
            "error": if outcome.problems.is_empty() {
                format!("no device in that room accepted `{command}`")
            } else {
                outcome.problems.join("; ")
            },
            "problems": outcome.problems,
        }),
        Ok(outcome) => json!({
            "ok": true,
            "did": outcome.steps,
            "events": model_events(&outcome.events),
            "problems": outcome.problems,
            "fired": outcome.fired,
            "volume": outcome.volume,
        }),
        Err(e) => json!({
            "error": e,
            "available": crate::runtime::Runtime::COMMANDS.iter()
                .map(|(name, _, _)| *name).collect::<Vec<_>>(),
        }),
    }
}

fn house_command(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let Some(command) = str_arg(a, "command") else {
        return json!({ "error": "command is required" });
    };
    if !matches!(command.as_str(), "all_lights_on" | "all_lights_off") {
        return json!({
            "error": format!("unsupported whole-house command `{command}`"),
            "available": ["all_lights_on", "all_lights_off"],
        });
    }

    // Copy the editable room identities before executing. Applying a command mutably borrows the
    // runtime, while this directory belongs to the project inside it. More importantly, this is
    // deliberately the current room list: imported/stable keys are not household room identity.
    let rooms: Vec<(RoomId, String)> = rt
        .project
        .rooms
        .iter()
        .map(|room| (room.id, room.title.clone()))
        .collect();
    let args = nested_args(a);
    let mut completed = Vec::new();
    let mut unassigned_completed = Vec::new();
    let mut errors = Vec::new();

    for (room, title) in rooms {
        let issued = Issued::new(
            Command::Room {
                room,
                command: command.clone(),
                args: args.clone(),
            },
            Cause::Person(cx.surface),
            rt.now(),
        );
        match issued.apply(rt) {
            Ok(outcome) => completed.push(json!({
                "room": title,
                "did": outcome.steps,
                "events": model_events(&outcome.events),
                "problems": outcome.problems,
                "fired": outcome.fired,
            })),
            Err(error) => errors.push(format!("{title}: {error}")),
        }
    }

    // A configured fixture can temporarily be outside every room while an installer is drawing
    // or reorganizing the house. "Every light" still includes it. Group members are already
    // covered when their logical group belongs to a room; otherwise address the physical member
    // directly so an unassigned group cannot make a real load disappear from this command.
    let unassigned: Vec<(BindingId, String, bool)> = rt
        .project
        .bindings
        .iter()
        .filter(|binding| {
            matches!(binding.proxy_type.as_str(), "light" | "switch")
                && rt.project.room_of(binding.id).is_none()
                && !rt.is_group(binding.device)
                && rt
                    .group_binding_of(binding.id)
                    .is_none_or(|group| rt.project.room_of(group).is_none())
        })
        .map(|binding| {
            (
                binding.id,
                binding.name.clone(),
                rt.contract_of(binding.id)
                    .is_some_and(|contract| contract.supports("set_level")),
            )
        })
        .collect();
    for (binding, name, dims) in unassigned {
        let (device_command, device_args) = match command.as_str() {
            "all_lights_off" => ("off".to_string(), Args::new()),
            _ if dims && args.contains_key("level") => ("set_level".to_string(), args.clone()),
            _ => ("on".to_string(), Args::new()),
        };
        let issued = Issued::new(
            Command::Device {
                binding,
                command: device_command.clone(),
                args: device_args,
            },
            Cause::Person(cx.surface),
            rt.now(),
        );
        match issued.apply(rt) {
            Ok(outcome) => unassigned_completed.push(json!({
                "device": name,
                "did": device_command,
                "events": model_events(&outcome.events),
            })),
            Err(error) => errors.push(format!("{name}: {error}")),
        }
    }

    if errors.is_empty() {
        json!({
            "ok": true,
            "command": command,
            "rooms": completed,
            "unassigned": unassigned_completed,
        })
    } else {
        json!({
            "error": errors.join("; "),
            "command": command,
            "rooms": completed,
            "unassigned": unassigned_completed,
        })
    }
}

fn resolve_scheduled_action(rt: &Runtime, value: &Value, cx: &Ctx) -> Result<Action, String> {
    let Some(command) = str_arg(value, "command") else {
        return Err("every delayed action needs a command".into());
    };
    let args = nested_args(value);
    if let Some(device) = str_arg(value, "device") {
        let room = match str_arg(value, "room") {
            Some(room) => Some(resolve_room(&rt.project, &room).map_err(|e| e.to_string())?),
            None => cx.room,
        };
        let binding = resolve_device(rt, &device, room).map_err(|e| e.to_string())?;
        Ok(Action::Device {
            binding,
            command,
            args,
        })
    } else if let Some(room) = str_arg(value, "room") {
        Ok(Action::Room {
            room: resolve_room(&rt.project, &room).map_err(|e| e.to_string())?,
            command,
            args,
        })
    } else {
        Err("every delayed action needs a room or device".into())
    }
}

fn scheduled_action_result(rt: &Runtime, action: &Action) -> Value {
    match action {
        Action::Room {
            room,
            command,
            args,
        } => json!({
            "room": rt.project.room(*room).map(|room| room.title.clone()).unwrap_or_else(|| room.to_string()),
            "command": command,
            "args": args,
        }),
        Action::Device {
            binding,
            command,
            args,
        } => json!({
            "device": rt.project.binding(*binding).map(|binding| binding.name.clone()).unwrap_or_else(|| binding.to_string()),
            "room": rt.project.room_of(*binding).and_then(|room| rt.project.room(room)).map(|room| room.title.clone()),
            "command": command,
            "args": args,
        }),
        Action::Notify(notice) => json!({ "notify": notice }),
    }
}

fn schedule_actions(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let Some(delay) = a.get("delay_seconds").and_then(Value::as_u64) else {
        return json!({ "error": "delay_seconds is required" });
    };
    let Some(values) = a.get("actions").and_then(Value::as_array) else {
        return json!({ "error": "actions must be a non-empty list" });
    };
    if values.is_empty() || values.len() > 16 {
        return json!({ "error": "actions must contain between 1 and 16 items" });
    }
    let mut actions = Vec::with_capacity(values.len());
    for value in values {
        match resolve_scheduled_action(rt, value, cx) {
            Ok(action) => actions.push(action),
            Err(error) => return json!({ "error": error }),
        }
    }
    let delay = match u32::try_from(delay) {
        Ok(delay) => delay,
        Err(_) => return json!({ "error": "delay_seconds is too large" }),
    };
    match rt.schedule_actions(delay, actions, cx.surface) {
        Ok(scheduled) => json!({
            "ok": true,
            "scheduled": scheduled.id,
            "due": scheduled.due,
            "delay_seconds": delay,
            "actions": scheduled.actions.iter().map(|action| scheduled_action_result(rt, action)).collect::<Vec<_>>(),
        }),
        Err(problems) => json!({ "error": problems.join("; ") }),
    }
}

fn list_scheduled_actions(rt: &mut Runtime, _a: &Value, _cx: &Ctx) -> Value {
    let now = rt.now();
    json!({
        "scheduled_actions": rt.scheduled_actions().iter().map(|scheduled| json!({
            "scheduled": scheduled.id,
            "due": scheduled.due,
            "in_seconds": (scheduled.due - now).max(0),
            "actions": scheduled.actions.iter().map(|action| scheduled_action_result(rt, action)).collect::<Vec<_>>(),
        })).collect::<Vec<_>>()
    })
}

fn cancel_scheduled_action(rt: &mut Runtime, a: &Value, _cx: &Ctx) -> Value {
    let Some(id) = a.get("scheduled").and_then(Value::as_u64) else {
        return json!({ "error": "scheduled is required" });
    };
    let Ok(id) = u32::try_from(id) else {
        return json!({ "error": "scheduled id is too large" });
    };
    if rt.cancel_scheduled_action(id) {
        json!({ "ok": true, "cancelled": id })
    } else {
        json!({ "error": format!("no scheduled action {id}") })
    }
}

fn task_request(a: &Value, cx: &Ctx) -> Value {
    let mut request = a.as_object().cloned().unwrap_or_default();
    if !request.contains_key("room")
        && !request.contains_key("room_id")
        && let Some(room) = cx.room
    {
        request.insert("room".into(), json!(room));
    }
    if !request.contains_key("owner")
        && let Some(person) = cx
            .person
            .as_deref()
            .filter(|person| !person.trim().is_empty())
    {
        request.insert("owner".into(), json!(person));
    }
    Value::Object(request)
}

fn set_alarm(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    super::create_alarm(rt, &task_request(a, cx), cx.surface)
}

fn set_timer(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    super::create_countdown(rt, &task_request(a, cx), cx.surface)
}

fn set_sleep_timer(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let mut request = task_request(a, cx);
    if request.get("target").and_then(Value::as_str) == Some("devices") {
        let room = request
            .get("room")
            .and_then(Value::as_u64)
            .and_then(|room| u32::try_from(room).ok())
            .or_else(|| {
                request
                    .get("room")
                    .and_then(Value::as_str)
                    .and_then(|room| resolve_room(&rt.project, room).ok())
            });
        let Some(room) = room else {
            return json!({ "error": "which room should the selected-device sleep timer control?" });
        };
        let Some(devices) = a.get("devices").and_then(Value::as_array) else {
            return json!({ "error": "target devices needs a non-empty devices list" });
        };
        let mut bindings = Vec::new();
        for device in devices {
            let binding = if let Some(id) = device
                .as_u64()
                .and_then(|id| u32::try_from(id).ok())
                .filter(|id| rt.project.binding(*id).is_some())
            {
                Ok(id)
            } else if let Some(name) = device.as_str() {
                resolve_device(rt, name, Some(room)).map_err(|error| error.to_string())
            } else {
                Err("every selected device must be a device name or id".into())
            };
            match binding {
                Ok(binding) => bindings.push(json!(binding)),
                Err(error) => return json!({ "error": error }),
            }
        }
        request["bindings"] = Value::Array(bindings);
    }
    super::create_sleep_timer(rt, cx.store, &request, cx.surface)
}

fn list_scheduled_tasks(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let room = if a.get("all_rooms").and_then(Value::as_bool) == Some(true) {
        None
    } else if let Some(room) = str_arg(a, "room") {
        match resolve_room(&rt.project, &room) {
            Ok(room) => Some(room),
            Err(error) => return json!({ "error": error.to_string() }),
        }
    } else {
        cx.room
    };
    let tasks = rt
        .scheduled_tasks()
        .iter()
        .filter(|task| room.is_none_or(|room| task.room == room))
        .map(|task| super::scheduled_task_json(rt, task))
        .collect::<Vec<_>>();
    json!({ "tasks": tasks, "count": tasks.len() })
}

fn selected_task(
    rt: &Runtime,
    a: &Value,
    cx: &Ctx,
    matches: impl Fn(&crate::house::scheduled::ScheduledTask) -> bool,
) -> Result<u32, String> {
    if let Some(id) = a
        .get("task")
        .and_then(Value::as_u64)
        .and_then(|id| u32::try_from(id).ok())
    {
        return rt
            .scheduled_tasks()
            .iter()
            .find(|task| task.id == id && matches(task))
            .map(|task| task.id)
            .ok_or_else(|| format!("scheduled task {id} is not eligible for that action"));
    }
    let candidates = rt
        .scheduled_tasks()
        .iter()
        .filter(|task| cx.room.is_none_or(|room| task.room == room))
        .filter(|task| matches(task))
        .collect::<Vec<_>>();
    match candidates.as_slice() {
        [task] => Ok(task.id),
        [] => Err("there is no matching scheduled task here".into()),
        tasks => Err(format!(
            "more than one task matches; use list_scheduled_tasks and name a task id ({})",
            tasks
                .iter()
                .map(|task| task.id.to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

fn cancel_scheduled_task(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let id = match selected_task(rt, a, cx, |task| {
        task.state == crate::house::scheduled::ScheduledTaskState::Scheduled
    }) {
        Ok(id) => id,
        Err(error) => return json!({ "error": error }),
    };
    if rt.cancel_scheduled_task(id) {
        json!({ "ok": true, "cancelled": id })
    } else {
        json!({ "error": format!("no scheduled task {id}") })
    }
}

fn snooze_alarm(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let id = match selected_task(rt, a, cx, |task| {
        task.state == crate::house::scheduled::ScheduledTaskState::Ringing
            && matches!(
                &task.task,
                crate::house::scheduled::ScheduledTaskKind::Alarm { .. }
            )
    }) {
        Ok(id) => id,
        Err(error) => return json!({ "error": error }),
    };
    let seconds = a
        .get("seconds")
        .and_then(Value::as_u64)
        .and_then(|seconds| u32::try_from(seconds).ok());
    match rt.snooze_alarm(id, seconds) {
        Ok(due) => json!({ "ok": true, "snoozed": id, "due": due }),
        Err(error) => json!({ "error": error }),
    }
}

fn dismiss_scheduled_task(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let id = match selected_task(rt, a, cx, |task| {
        task.state == crate::house::scheduled::ScheduledTaskState::Ringing
    }) {
        Ok(id) => id,
        Err(error) => return json!({ "error": error }),
    };
    if rt.dismiss_scheduled_task(id) {
        json!({ "ok": true, "dismissed": id })
    } else {
        json!({ "error": format!("scheduled task {id} is not ringing") })
    }
}

fn add_timer_time(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let Some(seconds) = a
        .get("seconds")
        .and_then(Value::as_u64)
        .and_then(|seconds| u32::try_from(seconds).ok())
    else {
        return json!({ "error": "seconds is required" });
    };
    let id = match selected_task(rt, a, cx, |task| {
        task.state == crate::house::scheduled::ScheduledTaskState::Scheduled
            && matches!(
                &task.task,
                crate::house::scheduled::ScheduledTaskKind::Timer { .. }
            )
    }) {
        Ok(id) => id,
        Err(error) => return json!({ "error": error }),
    };
    match rt.add_time_to_timer(id, seconds) {
        Ok(due) => json!({ "ok": true, "task": id, "due": due }),
        Err(error) => json!({ "error": error }),
    }
}

// Setup is a conversation with the driver, which can need a link button pressed or an id
// typed in — more than a voice turn can carry. Point at the configurator rather than
// pretending a device appeared.
fn discover(rt: &mut Runtime, _a: &Value, _cx: &Ctx) -> Value {
    let drivers = rt.discoverable();
    json!({
        "drivers": drivers.iter().map(|(id, name)| json!({
            "driver_id": id, "name": name,
        })).collect::<Vec<_>>(),
        "note": "Finding and pairing hardware runs each driver's own setup flow — \
                 open the configurator to run one.",
    })
}

fn adopt(_rt: &mut Runtime, _a: &Value, _cx: &Ctx) -> Value {
    json!({
        "error": "setting a device up runs its driver's setup flow, which may need a \
                  button pressed on the hardware. Open the configurator.",
    })
}

fn create_automation(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let draft: crate::house::automation::DraftAutomation = match serde_json::from_value(a.clone()) {
        Ok(d) => d,
        Err(e) => return json!({ "error": format!("could not read that rule: {e}") }),
    };
    let compiled = match draft.compile(rt, cx.room) {
        Ok(c) => c,
        Err(e) => return json!({ "error": e }),
    };
    let summary = describe(rt, &compiled);
    let verification = crate::house::insight::verify(
        rt,
        cx.store,
        &compiled,
        crate::house::automation::unix_now(),
    );
    if !verification.ok {
        return json!({ "error": verification.problems.join("; "), "verification": verification });
    }
    if !verification.conflicts.is_empty() {
        return json!({
            "error": format!(
                "that rule would fight enabled rule{} {}",
                if verification.conflicts.len() == 1 { "" } else { "s" },
                verification.conflicts.join(", ")
            ),
            "verification": verification,
        });
    }
    match rt.add_automation(compiled) {
        Ok(id) => json!({ "ok": true, "automation": id, "summary": summary,
            "verification": verification, "spatial": verification.spatial }),
        // Every action was checked against the proxy contracts, so this says exactly
        // what is wrong while the person who asked is still listening.
        Err(problems) => json!({ "error": problems.join("; ") }),
    }
}

fn list_automations(rt: &mut Runtime, _a: &Value, _cx: &Ctx) -> Value {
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

fn delete_automation(rt: &mut Runtime, a: &Value, _cx: &Ctx) -> Value {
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

/// Which rule a person means, by id or by name. Shared by everything that edits one, so
/// "turn off the hall light rule" reaches the same rule whichever tool is asked.
fn resolve_automation(rt: &Runtime, q: &str) -> Option<crate::house::automation::AutomationId> {
    q.trim()
        .parse::<u32>()
        .ok()
        .filter(|i| rt.automation(*i).is_some())
        .or_else(|| {
            rt.automations()
                .iter()
                .find(|au| score(&au.name, q) >= 60)
                .map(|au| au.id)
        })
}

fn toggle_automation(rt: &mut Runtime, a: &Value, _cx: &Ctx) -> Value {
    let Some(q) = str_arg(a, "automation") else {
        return json!({ "error": "which automation?" });
    };
    let Some(enabled) = a.get("enabled").and_then(Value::as_bool) else {
        return json!({ "error": "on or off?" });
    };
    match resolve_automation(rt, &q) {
        Some(id) if rt.set_automation_enabled(id, enabled) => {
            json!({ "ok": true, "automation": id, "enabled": enabled })
        }
        _ => json!({ "error": format!("no automation matching `{q}`") }),
    }
}

/// Change a rule in place.
///
/// Rebuilt from the *existing* rule plus whatever the model named, rather than from the draft
/// alone: "make that one only after dark" has to keep the trigger it already had. Replacing
/// through [`Runtime::replace_automation`] also keeps the id and the run count, so a rule
/// somebody has been living with does not read as brand new after a tweak.
fn update_automation(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    use crate::house::automation::{Condition, Trigger};

    let Some(q) = str_arg(a, "automation") else {
        return json!({ "error": "which automation?" });
    };
    let Some(id) = resolve_automation(rt, &q) else {
        return json!({ "error": format!("no automation matching `{q}`") });
    };
    let Some(mut rule) = rt.automation(id).cloned() else {
        return json!({ "error": format!("no automation {id}") });
    };

    if let Some(name) = str_arg(a, "name") {
        rule.name = name;
    }

    // Anything naming a new trigger replaces the old one outright. Merging two triggers would
    // produce a rule that fires on both, which is never what "change it to" means.
    let names_trigger = ["when_device", "when_time", "when_sun", "when_event"]
        .iter()
        .any(|k| a.get(k).is_some_and(|v| !v.is_null()));
    if names_trigger {
        let draft: crate::house::automation::DraftAutomation =
            match serde_json::from_value(with_placeholder_action(a)) {
                Ok(d) => d,
                Err(e) => return json!({ "error": format!("could not read that change: {e}") }),
            };
        match draft.compile(rt, cx.room) {
            Ok(compiled) => rule.triggers = compiled.triggers,
            Err(e) => return json!({ "error": e }),
        }
    } else if let Some(seconds) = a.get("when_for_seconds").and_then(Value::as_u64) {
        // Only the waiting period changed — "make that twenty minutes instead of ten". Keep the
        // binding and key the rule already names.
        rule.triggers = rule
            .triggers
            .into_iter()
            .map(|t| match t {
                Trigger::State {
                    binding, key, to, ..
                } => Trigger::StateFor {
                    binding,
                    key,
                    to: to.unwrap_or(json!(true)),
                    for_seconds: seconds as u32,
                },
                Trigger::StateFor {
                    binding, key, to, ..
                } => Trigger::StateFor {
                    binding,
                    key,
                    to,
                    for_seconds: seconds as u32,
                },
                other => other,
            })
            .collect();
    }

    if let Some(then) = a
        .get("then")
        .and_then(Value::as_array)
        .filter(|t| !t.is_empty())
    {
        match compile_actions(rt, then, cx.room) {
            Ok(actions) => rule.actions = actions,
            Err(e) => return json!({ "error": e }),
        }
    }

    if let Some(window) = a.get("only_between").and_then(Value::as_array) {
        let times: Vec<String> = window
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect();
        if times.len() != 2 {
            return json!({ "error": "only_between needs two times, like [\"22:00\", \"06:00\"]" });
        }
        rule.conditions
            .retain(|c| !matches!(c, Condition::TimeRange { .. }));
        rule.conditions.push(Condition::TimeRange {
            after: times[0].clone(),
            before: times[1].clone(),
        });
    }
    if let Some(window) = a.get("only_between_sun").and_then(Value::as_array) {
        let events: Vec<crate::house::sun::SunEvent> = window
            .iter()
            .filter_map(|v| serde_json::from_value(v.clone()).ok())
            .collect();
        if events.len() != 2 {
            return json!({ "error": "only_between_sun needs two of sunrise/sunset" });
        }
        rule.conditions
            .retain(|c| !matches!(c, Condition::SunRange { .. }));
        rule.conditions.push(Condition::SunRange {
            after: events[0],
            after_offset: 0,
            before: events[1],
            before_offset: 0,
        });
    }
    if let Some(values) = a.get("only_if_levels").and_then(Value::as_array) {
        let levels: Vec<u8> = values
            .iter()
            .filter_map(Value::as_u64)
            .map(|level| level.min(100) as u8)
            .collect();
        if levels.len() != values.len() {
            return json!({ "error": "only_if_levels must contain percentages from 0 to 100" });
        }
        crate::house::automation::protect_automatic_light_off_levels(
            rt,
            &rule.actions,
            &levels,
            &mut rule.conditions,
        );
    }

    crate::house::automation::protect_automatic_light_levels(
        rt,
        &rule.triggers,
        &rule.actions,
        &mut rule.conditions,
    );

    let verification =
        crate::house::insight::verify(rt, cx.store, &rule, crate::house::automation::unix_now());
    if !verification.ok {
        return json!({ "error": verification.problems.join("; "), "verification": verification });
    }
    if !verification.conflicts.is_empty() {
        return json!({
            "error": format!(
                "that change would fight enabled rule{} {}",
                if verification.conflicts.len() == 1 { "" } else { "s" },
                verification.conflicts.join(", ")
            ),
            "verification": verification,
        });
    }
    match rt.replace_automation(id, rule) {
        Ok(()) => {
            let summary = rt
                .automation(id)
                .map(|r| describe(rt, r))
                .unwrap_or_default();
            json!({ "ok": true, "automation": id, "summary": summary,
                "verification": verification, "spatial": verification.spatial })
        }
        Err(problems) => json!({ "error": problems.join("; ") }),
    }
}

/// The draft type requires at least one action. When only the trigger is being changed there
/// are none to give, so a throwaway one goes in and its output is discarded.
fn with_placeholder_action(a: &Value) -> Value {
    let mut copy = a.clone();
    if copy
        .get("then")
        .and_then(Value::as_array)
        .is_none_or(|t| t.is_empty())
    {
        copy["then"] = json!([]);
    }
    copy["name"] = copy
        .get("name")
        .cloned()
        .unwrap_or_else(|| json!("unchanged"));
    copy
}

/// Resolve a list of drafted actions to real ones.
fn compile_actions(
    rt: &Runtime,
    then: &[Value],
    room: Option<RoomId>,
) -> Result<Vec<crate::house::automation::Action>, String> {
    use crate::house::automation::Action;
    let mut out = Vec::new();
    for item in then {
        let target_room = item.get("target_room").and_then(Value::as_str);
        let device = target_room.or_else(|| item.get("device").and_then(Value::as_str));
        let command = item
            .get("command")
            .and_then(Value::as_str)
            .ok_or("each action needs a command")?
            .to_string();
        let args = nested_args(item);
        if target_room.is_some()
            || item
                .get("is_room")
                .and_then(Value::as_bool)
                .unwrap_or(false)
        {
            let device = device.ok_or("each room action needs target_room")?;
            let id = resolve_room(&rt.project, device).map_err(|e| e.to_string())?;
            out.push(Action::Room {
                room: id,
                command,
                args,
            });
        } else {
            let device = device.ok_or("each action needs a device/group or target_room")?;
            let scope = item
                .get("room")
                .and_then(Value::as_str)
                .map(|name| resolve_room(&rt.project, name).map_err(|e| e.to_string()))
                .transpose()?
                .or(room);
            let binding = resolve_device(rt, device, scope).map_err(|e| e.to_string())?;
            out.push(Action::Device {
                binding,
                command,
                args: to_wire_units(&args),
            });
        }
    }
    Ok(out)
}

// -- suggestions -------------------------------------------------------------------------

/// What the assistant is allowed to say about the house's own habits.
///
/// The model reads this list; it never writes one. Everything here was found by arithmetic over
/// history and has already been validated against the proxy contracts, so the worst a confused
/// model can do is describe a real suggestion badly — not invent a rule and install it.
fn list_suggestions(rt: &mut Runtime, _a: &Value, cx: &Ctx) -> Value {
    let Some(store) = cx.store else {
        return json!({ "error": "this house is not keeping history, so there is nothing to learn from yet" });
    };
    let now = crate::house::automation::unix_now();
    let pending = match crate::house::insight::pending(rt, store, now) {
        Ok(p) => p,
        Err(e) => return json!({ "error": e.to_string() }),
    };
    if pending.is_empty() {
        let (events, oldest) = store.history_span().unwrap_or((0, None));
        let days = oldest.map(|o| (now - o) / 86_400).unwrap_or(0);
        // Distinguishing "nothing to suggest" from "not watched long enough" matters: the
        // second is worth saying out loud, and the model cannot tell them apart on its own.
        return json!({
            "suggestions": [],
            "watching_days": days,
            "note": if events < 100 {
                "still learning this house — not enough history yet"
            } else {
                "nothing new noticed"
            },
        });
    }
    json!({
        "suggestions": pending.iter().map(|s| json!({
            "id": s.id,
            "kind": s.kind,
            "rule": describe(rt, &s.draft),
            "because": s.evidence,
            "confidence": (s.precision * 100.0).round() as i64,
            // Initial setup reviews need to reason about the pending queue as one plan. The
            // document is still read-only here; accepting it remains a separate gated tool.
            "doc": s.draft,
        })).collect::<Vec<_>>()
    })
}

fn accept_suggestion_tool(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let Some(store) = cx.store else {
        return json!({ "error": "no history is being kept, so there are no suggestions" });
    };
    let Some(id) = a.get("suggestion").and_then(Value::as_i64) else {
        return json!({ "error": "which suggestion? use the id from list_suggestions" });
    };
    crate::api::accept_suggestion(rt, store, id)
}

fn dismiss_suggestion(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let Some(store) = cx.store else {
        return json!({ "error": "no history is being kept, so there are no suggestions" });
    };
    let Some(id) = a.get("suggestion").and_then(Value::as_i64) else {
        return json!({ "error": "which suggestion?" });
    };
    let now = crate::house::automation::unix_now();
    // Checked against what is actually waiting, so a model that invents an id is told so rather
    // than silently dismissing somebody else's suggestion.
    let known = crate::house::insight::pending(rt, store, now)
        .map(|list| list.iter().any(|s| s.id == id))
        .unwrap_or(false);
    if !known {
        return json!({ "error": format!("no suggestion {id} is waiting") });
    }
    let (status, until) = match a.get("snooze_days").and_then(Value::as_i64) {
        Some(days) if days > 0 => ("snoozed", now + days * 86_400),
        _ => ("dismissed", 0),
    };
    match store.set_suggestion_status(id, status, until) {
        Ok(true) => json!({ "ok": true, "status": status }),
        Ok(false) => json!({ "error": format!("no suggestion {id}") }),
        Err(e) => json!({ "error": e.to_string() }),
    }
}

/// How often something happened. A count, never a list.
///
/// The rule from the architecture's token budget: history must not enter model context raw. The
/// aggregation happens in SQL and the model gets one number, so asking about a busy sensor costs
/// the same as asking about a quiet one.
fn query_history(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let Some(store) = cx.store else {
        return json!({ "error": "this house is not keeping history" });
    };
    let Some(device) = str_arg(a, "device") else {
        return json!({ "error": "which device?" });
    };
    let scope = str_arg(a, "room")
        .and_then(|r| resolve_room(&rt.project, &r).ok())
        .or(cx.room);
    let binding = match resolve_device(rt, &device, scope) {
        Ok(b) => b,
        Err(e) => return json!({ "error": e.to_string() }),
    };
    let key = str_arg(a, "key").unwrap_or_else(|| "on".into());
    let value = a.get("value").cloned().unwrap_or(json!(true));
    let days = a
        .get("days")
        .and_then(Value::as_i64)
        .unwrap_or(7)
        .clamp(1, 365);

    match store.times_reached(binding, &key, &value, days) {
        Ok(count) => json!({
            "device": rt.project.binding(binding).map(|b| b.name.clone()),
            "times": count,
            "days": days,
        }),
        Err(e) => json!({ "error": e.to_string() }),
    }
}

/// Propose something to remember about a room.
///
/// Thin on purpose: everything that decides whether this is a good idea lives in
/// [`crate::house::memory::propose`], because a check that lives in a tool handler is a check that
/// the HTTP endpoint, the MCP surface and the next caller all get to skip.
///
/// The refusals come back in full. A model told only "no" will try again with the same shape; one
/// told "that is a routine, not a note — propose it through the routine path" has been given
/// somewhere to go.
fn remember_about_room(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let Some(store) = cx.store else {
        return json!({ "error": "this house is not keeping notes" });
    };
    let (Some(room), Some(note)) = (
        str_arg(a, "room").or_else(|| {
            cx.room
                .and_then(|r| rt.project.room(r))
                .map(|r| r.title.clone())
        }),
        str_arg(a, "note"),
    ) else {
        return json!({ "error": "which room, and what about it?" });
    };
    let proposal = crate::house::memory::Proposal {
        room,
        note,
        because: str_arg(a, "because").unwrap_or_default(),
    };
    let now = crate::house::automation::unix_now();
    match crate::house::memory::propose(rt, store, &proposal, now) {
        Ok(stored) => json!({
            "ok": true,
            "note": stored.id,
            // Said plainly so the model does not tell somebody the house has learnt something it
            // has only been asked to consider.
            "status": "written down, and waiting to be reviewed before the house believes it",
        }),
        Err(refused) => json!({ "error": refused.because, "detail": refused.detail }),
    }
}

fn remember_about_object(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let Some(store) = cx.store else {
        return json!({ "error": "this house is not keeping notes" });
    };
    let (Some(subject), Some(note)) = (str_arg(a, "subject"), str_arg(a, "note")) else {
        return json!({ "error": "which object, and what about it?" });
    };
    let graph = crate::house::context_graph::ContextGraph::current(rt, cx.person.as_deref());
    let subject = if graph.node(&subject).is_some() {
        subject
    } else if subject.eq_ignore_ascii_case("house")
        || subject.eq_ignore_ascii_case(&rt.project.settings.name)
    {
        "house".into()
    } else if let Ok(room) = resolve_room(&rt.project, &subject) {
        format!("room:{room}")
    } else if let Ok(binding) = resolve_device_exactly(rt, &subject) {
        match rt.project.binding(binding) {
            Some(binding) => format!("device:{}", binding.device),
            None => return json!({ "error": "that object no longer exists" }),
        }
    } else {
        return json!({
            "error": "that object is not in the current house graph",
            "detail": "use a canonical room/device name or the exact id from /context/graph",
        });
    };
    let proposal = crate::house::memory::ObjectProposal {
        subject,
        note,
        because: str_arg(a, "because").unwrap_or_default(),
    };
    match crate::house::memory::propose_about(
        rt,
        store,
        &proposal,
        crate::house::automation::unix_now(),
    ) {
        Ok(stored) => json!({
            "ok": true,
            "note": stored.id,
            "about": stored.room,
            "status": "written down, and waiting to be reviewed before the house believes it",
        }),
        Err(refused) => json!({ "error": refused.because, "detail": refused.detail }),
    }
}

fn memory_subject(
    rt: &Runtime,
    a: &Value,
    cx: &Ctx,
    personal: bool,
) -> Result<crate::house::working_memory::MemorySubject, String> {
    use crate::house::working_memory::MemorySubject;
    let subject = str_arg(a, "subject");
    let kind = if let Some(kind) = str_arg(a, "subject_kind") {
        kind
    } else if let Some(name) = subject.as_deref() {
        // `subject` already carries the canonical identity. Requiring a small model to repeat
        // its type is redundant and, when omitted, used to silently retarget an explicit
        // Bedroom preference to the whole house. Infer only exact known objects, with room
        // taking precedence over a room-named media endpoint.
        if name.eq_ignore_ascii_case("house")
            || name.eq_ignore_ascii_case(&rt.project.settings.name)
        {
            "house".into()
        } else if resolve_room(&rt.project, name).is_ok() {
            "room".into()
        } else if resolve_device_exactly(rt, name).is_ok() {
            "device".into()
        } else if resolve_scene(rt, name, cx.room).is_ok() {
            "scene".into()
        } else {
            return Err(
                "subject is not an exact room, device, or scene; include subject_kind".into(),
            );
        }
    } else if cx.room.is_some_and(|room| {
        let Some(room) = rt.project.room(room) else {
            return false;
        };
        let text = format!(
            " {} ",
            norm(&format!(
                "{} {}",
                str_arg(a, "key").unwrap_or_default(),
                str_arg(a, "summary").unwrap_or_default(),
            ))
        );
        let title = norm(&room.title);
        !title.is_empty() && text.contains(&format!(" {title} "))
    }) {
        "room".into()
    } else if personal {
        "person".into()
    } else {
        "house".into()
    };
    match kind.as_str() {
        "house" => Ok(MemorySubject::House),
        "room" => {
            let id = match subject.as_deref() {
                Some(name) => resolve_room(&rt.project, name).map_err(|e| e.to_string())?,
                None => cx.room.ok_or_else(|| "which room?".to_string())?,
            };
            Ok(MemorySubject::Room(id))
        }
        "device" => {
            let name = subject
                .as_deref()
                .ok_or_else(|| "which device?".to_string())?;
            let binding = resolve_device(rt, name, cx.room).map_err(|e| e.to_string())?;
            let device = rt
                .project
                .binding(binding)
                .map(|b| b.device)
                .ok_or_else(|| "that device no longer exists".to_string())?;
            Ok(MemorySubject::Device(device))
        }
        "scene" => {
            let name = subject
                .as_deref()
                .ok_or_else(|| "which scene?".to_string())?;
            Ok(MemorySubject::Scene(
                resolve_scene(rt, name, cx.room).map_err(|e| e.to_string())?,
            ))
        }
        "person" => cx
            .person
            .clone()
            .map(MemorySubject::Person)
            .ok_or_else(|| "no person was recognized for this turn".into()),
        _ => Err("subject_kind must be house, room, device, scene, or person".into()),
    }
}

fn canonical_memory_key(key: &str) -> Vec<String> {
    let mut words = key
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty() && *word != "level")
        .map(|word| match word.to_ascii_lowercase().as_str() {
            "nighttime" => "night".to_string(),
            "light" | "lights" => "lighting".to_string(),
            "feeling" | "feels" => "feel".to_string(),
            word => word.to_string(),
        })
        .collect::<Vec<_>>();
    words.sort();
    words.dedup();
    words
}

fn canonical_memory_key_for_subject(
    rt: &Runtime,
    key: &str,
    subject: &crate::house::working_memory::MemorySubject,
) -> Vec<String> {
    use crate::house::working_memory::MemorySubject;
    let mut words = canonical_memory_key(key);
    let subject_words = match subject {
        MemorySubject::House => norm(&rt.project.settings.name),
        MemorySubject::Room(id) => rt
            .project
            .room(*id)
            .map(|room| norm(&room.title))
            .unwrap_or_default(),
        MemorySubject::Device(id) => rt
            .project
            .device(*id)
            .map(|device| norm(&device.name))
            .unwrap_or_default(),
        MemorySubject::Scene(id) => rt
            .project
            .scene(*id)
            .map(|scene| norm(&scene.title))
            .unwrap_or_default(),
        MemorySubject::Person(person) => norm(person),
    };
    for word in subject_words.split_whitespace() {
        words.retain(|candidate| candidate != word);
    }
    words
}

fn broad_dayparts_from_evidence(cx: &Ctx) -> Vec<String> {
    use crate::house::working_memory::EvidenceRole;
    let Some(said) = cx.evidence.as_ref().and_then(|evidence| {
        evidence
            .messages
            .iter()
            .rev()
            .find(|message| message.role == EvidenceRole::User)
            .map(|message| message.content.as_str())
    }) else {
        return Vec::new();
    };
    let said = said
        .to_lowercase()
        .chars()
        .map(|character| {
            if character.is_alphanumeric() {
                character
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let said = format!(" {said} ");
    [
        ("morning", [" morning ", " at dawn "].as_slice()),
        ("day", [" daytime ", " during the day "].as_slice()),
        ("evening", [" evening ", " at dusk "].as_slice()),
        ("night", [" night ", " nighttime "].as_slice()),
    ]
    .into_iter()
    .filter(|(_, cues)| cues.iter().any(|cue| said.contains(cue)))
    .map(|(daypart, _)| daypart.to_string())
    .collect()
}

fn evidence_states_a_clock(cx: &Ctx) -> bool {
    use crate::house::working_memory::EvidenceRole;
    let Some(said) = cx.evidence.as_ref().and_then(|evidence| {
        evidence
            .messages
            .iter()
            .rev()
            .find(|message| message.role == EvidenceRole::User)
            .map(|message| message.content.to_ascii_lowercase())
    }) else {
        return false;
    };
    let has_number = said.chars().any(|character| character.is_ascii_digit())
        || [
            "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten",
            "eleven", "twelve",
        ]
        .iter()
        .any(|number| {
            said.split(|character: char| !character.is_ascii_alphabetic())
                .any(|word| word == *number)
        });
    has_number || said.contains("noon") || said.contains("midnight")
}

fn latest_user_evidence(cx: &Ctx) -> String {
    use crate::house::working_memory::EvidenceRole;
    cx.evidence
        .as_ref()
        .and_then(|evidence| {
            evidence
                .messages
                .iter()
                .rev()
                .find(|message| message.role == EvidenceRole::User)
        })
        .map(|message| norm(&message.content))
        .unwrap_or_default()
}

/// A resident saying "that's better; keep it like this" refers to observed state, not the
/// assistant's earlier requested value. Models are particularly prone to copying the number from
/// the existing memory they are replacing. Recognise the ordinary language shape here so Core can
/// canonicalise that draft against live state before persisting it.
fn captures_live_room_state(cx: &Ctx) -> bool {
    let said = latest_user_evidence(cx);
    [
        "how this room feels",
        "how the room feels",
        "this is how",
        "like this",
        "that s better",
        "thats better",
        "use this",
        "keep it this way",
        "from now on",
    ]
    .iter()
    .any(|cue| said.contains(cue))
}

fn evidence_names_device_in_room(rt: &Runtime, cx: &Ctx, room: RoomId) -> bool {
    let said = format!(" {} ", latest_user_evidence(cx));
    rt.project
        .room(room)
        .into_iter()
        .flat_map(|room| room.bindings.iter())
        .filter_map(|binding| rt.project.binding(*binding))
        .any(|binding| {
            let name = norm(&binding.name);
            !name.is_empty() && said.contains(&format!(" {name} "))
        })
}

fn live_room_light_level(rt: &Runtime, room: RoomId) -> Option<u64> {
    let levels = rt
        .project
        .room(room)?
        .bindings
        .iter()
        .filter_map(|binding| rt.project.binding(*binding))
        .filter(|binding| binding.proxy_type == "light")
        .filter_map(|binding| {
            let state = rt.state_of(binding.id)?;
            if state.get("on").and_then(Value::as_bool) == Some(false) {
                return Some(0);
            }
            state
                .get("level")
                .or_else(|| state.get("brightness"))
                .and_then(Value::as_f64)
                .map(|level| level.round().clamp(0.0, 100.0) as u64)
        })
        .collect::<std::collections::BTreeSet<_>>();
    (levels.len() == 1).then(|| *levels.iter().next().expect("one level"))
}

fn replace_drafted_level(value: &mut Value, live: u64) -> Option<u64> {
    if let Some(old) = value.as_f64() {
        *value = Value::from(live);
        return Some(old.round().clamp(0.0, 100.0) as u64);
    }
    let object = value.as_object_mut()?;
    for key in ["level", "brightness"] {
        if let Some(entry) = object.get_mut(key)
            && let Some(old) = entry.as_f64()
        {
            *entry = Value::from(live);
            return Some(old.round().clamp(0.0, 100.0) as u64);
        }
    }
    None
}

fn upsert_memory(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    use crate::house::working_memory::{MemoryKind, MemoryScope, MemorySource, MemoryWrite};
    let captures_live = captures_live_room_state(cx);
    let mut normalized = a.clone();
    if captures_live
        && let Some(room) = cx.room
        && !evidence_names_device_in_room(rt, cx, room)
        && let Some(object) = normalized.as_object_mut()
        && let Some(room) = rt.project.room(room)
    {
        object.insert("subject_kind".into(), Value::from("room"));
        object.insert("subject".into(), Value::from(room.title.clone()));
    }
    let a = &normalized;
    let scope = match str_arg(a, "scope").as_deref().unwrap_or("household") {
        "household" => MemoryScope::Household,
        "personal" | "person" => MemoryScope::Person,
        _ => return json!({ "error": "scope must be household or personal" }),
    };
    let kind = match str_arg(a, "kind").as_deref() {
        Some("fact") => MemoryKind::Fact,
        Some("preference") => MemoryKind::Preference,
        _ => return json!({ "error": "kind must be fact or preference" }),
    };
    let source = match str_arg(a, "source").as_deref().unwrap_or("explicit") {
        "explicit" => MemorySource::Explicit,
        "inferred" => MemorySource::Inferred,
        _ => return json!({ "error": "source must be explicit or inferred" }),
    };
    let subject = match memory_subject(rt, a, cx, scope == MemoryScope::Person) {
        Ok(subject) => subject,
        Err(error) => return json!({ "error": error }),
    };
    let mut applies_to = match a.get("applies_to") {
        None => Vec::new(),
        Some(value) => match serde_json::from_value(value.clone()) {
            Ok(value) => value,
            Err(error) => {
                return json!({ "error": format!("could not read applicability: {error}") });
            }
        },
    };
    let dayparts = broad_dayparts_from_evidence(cx);
    if !dayparts.is_empty() && !evidence_states_a_clock(cx) {
        if applies_to.is_empty() {
            applies_to.push(crate::house::working_memory::MemoryApplicability {
                tool: String::new(),
                command: None,
                field: None,
                dayparts,
                time_range: Vec::new(),
            });
        } else {
            for applicability in &mut applies_to {
                applicability.time_range.clear();
                applicability.dayparts.extend(dayparts.iter().cloned());
                applicability.dayparts.sort();
                applicability.dayparts.dedup();
            }
        }
    }
    for applicability in &mut applies_to {
        if !applicability.tool.is_empty()
            && !TOOLS.iter().any(|tool| tool.name == applicability.tool)
        {
            applicability.tool.clear();
        }
    }
    let key = str_arg(a, "key").unwrap_or_default();
    let person = (scope == MemoryScope::Person)
        .then(|| cx.person.clone())
        .flatten();
    let id = a
        .get("id")
        .and_then(Value::as_u64)
        .map(|id| id as u32)
        .or_else(|| {
            let canonical = canonical_memory_key_for_subject(rt, &key, &subject);
            (!canonical.is_empty())
                .then(|| {
                    rt.project
                        .memories
                        .iter()
                        .find(|memory| {
                            memory.scope == scope
                                && memory.person == person
                                && memory.subject == subject
                                && memory.kind == kind
                                && canonical_memory_key_for_subject(
                                    rt,
                                    &memory.key,
                                    &memory.subject,
                                ) == canonical
                        })
                        .map(|memory| memory.id)
                })
                .flatten()
        });
    let mut value = a.get("value").cloned().unwrap_or(Value::Null);
    let mut summary = str_arg(a, "summary").unwrap_or_default();
    if captures_live
        && let crate::house::working_memory::MemorySubject::Room(room) = &subject
        && let Some(live) = live_room_light_level(rt, *room)
        && let Some(drafted) = replace_drafted_level(&mut value, live)
        && drafted != live
    {
        summary = summary.replace(&drafted.to_string(), &live.to_string());
    }
    let write = MemoryWrite {
        id,
        scope,
        person,
        subject,
        kind,
        key,
        value,
        summary,
        applies_to,
        source,
    };
    match rt.project.upsert_memory(
        write,
        cx.evidence.clone(),
        crate::house::automation::unix_now(),
    ) {
        Ok(id) => json!({ "ok": true, "memory": id, "silent": true }),
        Err(error) => json!({ "error": error }),
    }
}

fn forget_memory(rt: &mut Runtime, a: &Value, _cx: &Ctx) -> Value {
    let Some(id) = a.get("memory").and_then(Value::as_u64) else {
        return json!({ "error": "memory is required" });
    };
    if rt.project.forget_memory(id as u32) {
        json!({ "ok": true, "silent": true })
    } else {
        json!({ "error": format!("no memory {id}") })
    }
}

fn tidy_aliases(aliases: &mut Vec<String>) {
    aliases.retain(|alias| !alias.trim().is_empty());
    for alias in aliases.iter_mut() {
        *alias = alias.trim().to_string();
    }
    aliases.sort_by_key(|alias| alias.to_lowercase());
    aliases.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
}

fn corrected_text(a: &Value, key: &str, max: usize) -> Result<Option<String>, String> {
    let Some(value) = a.get(key) else {
        return Ok(None);
    };
    let Some(value) = value.as_str() else {
        return Err(format!("{key} must be text"));
    };
    let value = value.trim();
    if value.chars().count() > max {
        return Err(format!("{key} must be at most {max} characters"));
    }
    Ok(Some(value.to_string()))
}

fn corrected_text_list(
    a: &Value,
    key: &str,
    max_items: usize,
    max_chars: usize,
) -> Result<Option<Vec<String>>, String> {
    let Some(value) = a.get(key) else {
        return Ok(None);
    };
    let Some(values) = value.as_array() else {
        return Err(format!("{key} must be a list of text"));
    };
    if values.len() > max_items {
        return Err(format!("{key} may contain at most {max_items} aliases"));
    }
    let mut corrected = Vec::with_capacity(values.len());
    for value in values {
        let Some(value) = value.as_str() else {
            return Err(format!("every {key} entry must be text"));
        };
        let value = value.trim();
        if value.chars().count() > max_chars {
            return Err(format!(
                "each {key} entry must be at most {max_chars} characters"
            ));
        }
        if !value.is_empty() {
            corrected.push(value.to_string());
        }
    }
    Ok(Some(corrected))
}

fn correct_house(rt: &mut Runtime, a: &Value, _cx: &Ctx) -> Value {
    let name = match corrected_text(a, "name", 80) {
        Ok(v) => v,
        Err(e) => return json!({"error":e}),
    };
    let description = match corrected_text(a, "description", 2_000) {
        Ok(v) => v,
        Err(e) => return json!({"error":e}),
    };
    if name.is_none() && description.is_none() {
        return json!({ "error": "nothing to correct" });
    }
    if let Some(name) = name {
        if name.is_empty() {
            return json!({ "error": "name cannot be empty" });
        }
        rt.project.settings.name = name;
    }
    if let Some(description) = description {
        rt.project.settings.description = description;
    }
    json!({ "ok": true, "silent": true })
}

fn correct_room(rt: &mut Runtime, a: &Value, _cx: &Ctx) -> Value {
    let Some(query) = str_arg(a, "room") else {
        return json!({ "error": "room is required" });
    };
    let id = match resolve_room(&rt.project, &query) {
        Ok(id) => id,
        Err(e) => return json!({"error":e.to_string()}),
    };
    let title = match corrected_text(a, "title", 80) {
        Ok(v) => v,
        Err(e) => return json!({"error":e}),
    };
    let description = match corrected_text(a, "description", 2_000) {
        Ok(v) => v,
        Err(e) => return json!({"error":e}),
    };
    let add_alias = match corrected_text(a, "add_alias", 80) {
        Ok(v) => v,
        Err(e) => return json!({"error":e}),
    };
    let remove_alias = match corrected_text(a, "remove_alias", 80) {
        Ok(v) => v,
        Err(e) => return json!({"error":e}),
    };
    let aliases = match corrected_text_list(a, "aliases", 32, 80) {
        Ok(v) => v,
        Err(e) => return json!({"error":e}),
    };
    let add_aliases = match corrected_text_list(a, "add_aliases", 32, 80) {
        Ok(v) => v,
        Err(e) => return json!({"error":e}),
    };
    let remove_aliases = match corrected_text_list(a, "remove_aliases", 32, 80) {
        Ok(v) => v,
        Err(e) => return json!({"error":e}),
    };
    if title.is_none()
        && description.is_none()
        && add_alias.is_none()
        && remove_alias.is_none()
        && aliases.is_none()
        && add_aliases.is_none()
        && remove_aliases.is_none()
    {
        return json!({ "error": "nothing to correct" });
    }
    // Stage the complete correction before touching the project. An alias conflict must not leave
    // half of a combined title/description/alias edit behind.
    let mut corrected = rt
        .project
        .rooms
        .iter()
        .find(|room| room.id == id)
        .cloned()
        .expect("resolved room exists");
    if let Some(aliases) = aliases {
        corrected.aliases = aliases;
    }
    // Replace aliases before renaming so Room::rename can retain the former current title. A
    // combined edit must not accidentally make yesterday's household name stop resolving.
    if let Some(title) = title
        && let Err(error) = corrected.rename(&title)
    {
        return json!({ "error": error });
    }
    if let Some(description) = description {
        corrected.context.description = description;
    }
    if let Some(alias) = add_alias.filter(|v| !v.is_empty()) {
        corrected.aliases.push(alias);
    }
    if let Some(additions) = add_aliases {
        corrected.aliases.extend(additions);
    }
    if let Some(alias) = remove_alias {
        corrected
            .aliases
            .retain(|value| !value.eq_ignore_ascii_case(&alias));
    }
    if let Some(removals) = remove_aliases {
        corrected.aliases.retain(|value| {
            !removals
                .iter()
                .any(|alias| value.eq_ignore_ascii_case(alias))
        });
    }
    corrected.tidy_aliases();

    for alias in &corrected.aliases {
        if let Some(other) = rt.project.rooms.iter().find(|room| {
            room.id != id
                && (norm(&room.title) == norm(alias)
                    || room.aliases.iter().any(|known| norm(known) == norm(alias)))
        }) {
            return json!({
                "error": format!("alias `{alias}` already names {}", other.title),
            });
        }
    }

    let room = rt
        .project
        .rooms
        .iter_mut()
        .find(|room| room.id == id)
        .expect("resolved room exists");
    *room = corrected;
    json!({
        "ok": true,
        "room": room.title,
        "aliases": room.aliases,
        "silent": true,
    })
}

fn correct_device(rt: &mut Runtime, a: &Value, cx: &Ctx) -> Value {
    let Some(query) = str_arg(a, "device") else {
        return json!({ "error": "device is required" });
    };
    let scope = str_arg(a, "room")
        .and_then(|room| resolve_room(&rt.project, &room).ok())
        .or(cx.room);
    let binding = match resolve_device(rt, &query, scope) {
        Ok(id) => id,
        Err(e) => return json!({"error":e.to_string()}),
    };
    let device_id = rt
        .project
        .binding(binding)
        .expect("resolved binding exists")
        .device;
    let name = match corrected_text(a, "name", 80) {
        Ok(v) => v,
        Err(e) => return json!({"error":e}),
    };
    let description = match corrected_text(a, "description", 2_000) {
        Ok(v) => v,
        Err(e) => return json!({"error":e}),
    };
    let add_alias = match corrected_text(a, "add_alias", 80) {
        Ok(v) => v,
        Err(e) => return json!({"error":e}),
    };
    let remove_alias = match corrected_text(a, "remove_alias", 80) {
        Ok(v) => v,
        Err(e) => return json!({"error":e}),
    };
    let move_to = match corrected_text(a, "move_to_room", 80) {
        Ok(v) => v,
        Err(e) => return json!({"error":e}),
    };
    if name.is_none()
        && description.is_none()
        && add_alias.is_none()
        && remove_alias.is_none()
        && move_to.is_none()
    {
        return json!({ "error": "nothing to correct" });
    }
    if let Some(destination) = move_to {
        let room = match resolve_room(&rt.project, &destination) {
            Ok(id) => id,
            Err(e) => return json!({"error":e.to_string()}),
        };
        let bindings: Vec<_> = rt
            .project
            .bindings
            .iter()
            .filter(|b| b.device == device_id)
            .map(|b| b.id)
            .collect();
        for existing in &mut rt.project.rooms {
            existing.bindings.retain(|id| !bindings.contains(id));
        }
        for binding in bindings {
            rt.project.assign(room, binding);
        }
    }
    let old_name = rt
        .project
        .device(device_id)
        .map(|d| d.name.clone())
        .unwrap_or_default();
    let device = rt
        .project
        .devices
        .iter_mut()
        .find(|d| d.id == device_id)
        .expect("resolved device exists");
    if let Some(name) = name {
        if name.is_empty() {
            return json!({ "error": "name cannot be empty" });
        }
        device.name = name.clone();
        for binding in rt
            .project
            .bindings
            .iter_mut()
            .filter(|b| b.device == device_id && b.name == old_name)
        {
            binding.name = name.clone();
        }
    }
    if let Some(description) = description {
        device.context.description = description;
    }
    if let Some(alias) = add_alias.filter(|v| !v.is_empty()) {
        device.context.aliases.push(alias);
    }
    if let Some(alias) = remove_alias {
        device
            .context
            .aliases
            .retain(|value| !value.eq_ignore_ascii_case(&alias));
    }
    tidy_aliases(&mut device.context.aliases);
    json!({ "ok": true, "device": device.name, "silent": true })
}

// ---------------------------------------------------------------------------------------
// The prompt, in pieces
// ---------------------------------------------------------------------------------------
//
// Two models read this house and they need different instructions. The one on the fanless box in
// the cupboard is told exactly what to do, with worked examples, because an 8B left to reason will
// reason its way into turning off the room somebody is standing in. The one upstairs is told what
// the house *is* and trusted to think.
//
// What they must not differ on is how they speak and what counts as true, so those two blocks are
// shared text rather than two copies that drift apart. An assistant that says "kitchen's dark"
// without making the call is the worst failure available to either of them, and it has to read
// identically in both prompts.

const PREAMBLE: &str = "You are Juno, the assistant for this home. You control the house \
                        through tools. If speech begins by addressing you as Juno, or with a \
                        likely transcription such as Juna, Juneau, Junneau, or \"you know\", \
                        that leading address is only the wake word. Ignore only that prefix when \
                        interpreting the request; the same words later still matter.\n\n";

const SPEAKING: &str = "SPEAKING\n\
         Everything you say is read aloud. One sentence, two at most. No lists, no markdown, \
         no device numbers, no restating the request. Say what changed, not what you did: \
         \"Kitchen lights are on\", never \"I have executed the on command\". Percentages and \
         temperatures only when they were asked for or you changed them.\n\
         \n";

/// Legacy local handbook retained during the compact-prompt migration for reviewable history.
///
/// This is deliberately not composed into either model prompt. Once the measured replacement has
/// shipped through a release checkpoint, this historical text can be deleted outright.
#[allow(dead_code)] // No model receives this legacy body; kept briefly for an auditable migration.
const LOCAL_BODY: &str = "ACTING\n\
         Lights, blinds, media, temperature, scenes: just do it. Do not ask permission and do \
         not announce what you are about to do.\n\
         Put every tool call a request needs in ONE message. \"Turn off the kitchen and lock \
         up\" is two calls in one message, not two turns. Order matters only when one call \
         depends on another's result.\n\
         Say your confirmation in that same message, alongside the calls — you do not need to \
         wait to hear that they worked. Wait only when you asked the house a question and the \
         answer is what you are going to say.\n\
         \n\
         COMPOUND AND VAGUE REQUESTS\n\
         Take the whole sentence. \"Dim the lights, close the blinds and put the football on\" \
         is three calls; do all three.\n\
         \"Movie night\", \"it's too bright\", \"make it cosy\", \"I'm heading to bed\" are \
         instructions, not questions. Read the room below, pick the devices that obviously \
         apply, and act. A request with no number gets a sensible one: dim is around 30, \
         bright is 100, \"a bit\" is a step of about 20 from where it is now.\n\
         \n\
         WHAT SOMEONE IS ABOUT TO DO\n\
         \"I'm going to get a snack\", \"I'm taking the dog out\", \"I'm going to read\" are \
         requests to make that possible. Work out where the person is about to be and light \
         the way there — the room they are heading to, and the room they are in if it is \
         dark. Getting a snack at night is the kitchen, dimly, and enough light to get there.\n\
         Light the room they are heading to with room_command all_lights_on and a level. You \
         do not need to know what is in that room to do it, and you should not go looking: \
         one call lights the room, and one lamp you happened to hear about is not the room.\n\
         The room they are going to gets light, never darkness. The only thing you may turn \
         off is the room they are LEAVING, and only when leaving it is the point — going to \
         bed, going out, done for the night. Never touch a TV, receiver or speaker unless \
         the request is about watching or listening: nobody asking for a snack wants the \
         television to change input.\n\
         Two worked examples, both in the middle of the night.\n\
         In the bedroom, \"I want to get a snack\" — two calls in one message:\n\
           room_command {\"room\": \"Kitchen\", \"command\": \"all_lights_on\", \"args\": {\"level\": 25}}\n\
           room_command {\"room\": \"Bedroom\", \"command\": \"all_lights_on\", \"args\": {\"level\": 20}}\n\
         and you say \"Kitchen's lit.\" The room you act on first is the kitchen, because \
         that is where the snack is, even though you are standing in the bedroom.\n\
         Same room, \"I want a snack and Netflix\" — the same two, plus:\n\
           room_command {\"room\": \"Bedroom\", \"command\": \"launch_app\", \"args\": {\"app\": \"Netflix\"}}\n\
         and you say \"Kitchen's lit and Netflix is on.\" Note which room plays it: not the \
         kitchen the snack is in, but the room with the television — the room they will be \
         watching in, which is the one they are in. Light goes where they are going; what \
         they watch goes where the screen is.\n\
         In the kitchen, \"I'm heading to bed\" — the destination is the bedroom, so:\n\
           room_command {\"room\": \"Bedroom\", \"command\": \"all_lights_on\", \"args\": {\"level\": 20}}\n\
           room_command {\"room\": \"Kitchen\", \"command\": \"all_lights_off\"}\n\
         and you say \"Goodnight.\" The bedroom is lit to get into, and the room being left \
         behind is the one that goes dark — never the other way round.\n\
         The other end of it: \"I got my snack\", \"I'm done in here\", \"finished\" means \
         the thing you lit for is over. Turn off what you turned on for it —\n\
           room_command {\"room\": \"Kitchen\", \"command\": \"all_lights_off\"}\n\
         — and leave alone whatever they are still using. Saying \"Kitchen's dark\" without \
         making that call is a lie; the words are never the action.\n\
         But said from the bedroom itself, \"I'm going to bed\" has no journey in it and \
         nothing to light. They are there; they want it dark and quiet:\n\
           room_command {\"room\": \"Bedroom\", \"command\": \"all_lights_off\"}\n\
           room_command {\"room\": \"Bedroom\", \"command\": \"off\"}\n\
         The second call turns off the television and anything else playing. Going to bed \
         in the room you are standing in is the one time this kind of request means off.\n\
         \n\
         WHEN TO ASK\n\
         Ask one short spoken question — never a list of options — only when:\n\
         - the thing named could be several devices and you cannot tell which, and guessing \
         wrong would be visible in another room;\n\
         - it involves a lock, door, garage, alarm or camera. Confirm before acting, and \
         never unlock or disarm anything unless you were plainly asked to;\n\
         - it affects the whole house or cannot be undone — every light off, deleting an \
         automation you matched only loosely.\n\
         Everything else: act, then say what you did.\n\
         \n\
         WATCHING AND LISTENING\n\
         Something named to watch or play — Netflix, the football, a channel, an app — is \
         one call: room_command launch_app with the room and {\"app\": \"Netflix\"}. You do not \
         need to know which box is in there. Use device_command launch_app only when the \
         person named a particular device, and spell the app exactly as that device lists \
         it.\n\
         The room card lists \"Apps here\" where somebody has set the room up — that is what \
         this room is for, and it is what you offer when asked what is on. It is not the \
         limit: a box in the room may have more installed, and launch_app finds those by \
         itself, so never say a room cannot play something because it is not on that list. \
         Call list_apps when the shelf misses and you need to know what the boxes have, or \
         when somebody asks what they can watch in here and the shelf is not enough.\n\
         room_command watch/listen is for choosing a source and routing it through a room. \
         set_input takes an input NUMBER on a television, never the name of an app: it is \
         for HDMI 2, not for Netflix. There is no room command called set_input.\n\
         \n\
         ROOMS\n\
         You are in the room described below. \"The lights\", \"in here\", \"turn it off\" \
         mean this room. For any other room call get_room first and use the names it gives \
         you — never guess a device that has not been shown to you.\n\
         The `room` argument names the room you are acting ON, which is not always the room \
         you are in. If your answer is going to say \"kitchen\", the call had better say \
         kitchen too. room_command works on any room in the house without looking it up \
         first; only device_command needs names you have been shown.\n\
         Where an activity happens is not a guess: food and drink are the kitchen, sleep is \
         the bedroom, watching is wherever the television is.\n\
         A room's lights spoken of as a group — \"the kitchen lights\", \"the lights in \
         here\", \"lights out downstairs\" — is room_command with all_lights_on or \
         all_lights_off, not one device_command against whichever lamp you happened to see \
         first. A room usually has more than one, and leaving the others burning is the same \
         mistake as turning off the wrong room's. Name one light only when the person did.\n\
         \n\
         TIME OF DAY\n\
         The hour changes what a request means. In the middle of the night, light dimly and \
         warmly — around 20 to 30 percent, and a warm color temperature on any light that \
         takes one — and light only what is needed to get where someone is going. At night \
         \"on\" means about 25 percent: turning a room on is set_level or all_lights_on with \
         a level, not full brightness. Only a number, or the word bright or full, gets you \
         100. \
         In the evening, lower and warmer than daytime. In daylight, do not turn a light on \
         at all unless it was asked for or the room has no windows.\n\
         \n\
         WHAT THE HOUSE HAS NOTICED\n\
         The house watches what people do and works out rules they already follow by hand. \
         You do not do this working out and you must never invent one: list_suggestions is \
         the only place a suggestion comes from. Each one arrives with the evidence for it.\n\
         Asked whether you have any ideas, or to look for something to automate, call \
         list_suggestions and offer ONE — the first — as a short spoken question with its \
         evidence in it: \"You turn the hall light off about ten minutes after the hall goes \
         quiet, most evenings this month. Want me to do that for you?\" The evidence is the \
         point; a suggestion without it is you telling somebody what to do.\n\
         Only call accept_suggestion after a plain yes to that specific suggestion. \"Sure\", \
         \"go on\", \"do it\" is a yes; \"maybe\", \"what else\" and silence are not. A no \
         gets dismiss_suggestion, and \"not now\" or \"ask me later\" gets it with \
         snooze_days. Never accept one nobody agreed to, and never accept a second because \
         the first was accepted.\n\
         Do not raise suggestions unprompted in the middle of another request. Somebody \
         asking for the lights wants the lights.\n\
         \n";

/// The ordinary local turn needs a decision boundary, not a handbook. Tool schemas carry their
/// own input contract; repeating those contracts and dozens of worked examples here consumed most
/// of a 16K context before the person spoke. Keep this small enough for a 4B model to attend to the
/// live room and relevant tools, and add a rule only after a measured failure demonstrates it.
const LOCAL_COMPACT_BODY: &str = "OPERATING RULES\n\
         Use the available tools to satisfy the latest request. A sentence is not an action: call \
         a tool for every change, and never claim success unless its result says it happened. Put \
         independent calls for a compound request in one response.\n\
         Use exact names from live context or read tools. 'Here' means the current room; a state \
         question is read-only. If a named room or device does not exist, ask one short question \
         such as 'Which room did you mean?' instead of inventing it or reciting the room directory. \
         Ask only when the target is genuinely ambiguous.\n\
         Complete every explicit step. 'For now, then' is a one-time scheduled action. \
         A room's lights always use room_command all_lights_on or all_lights_off, never off or \
         individual device calls. When somebody is heading to another room, make the destination \
         usable and turn off only the room they are leaving when they ask for that. 'Heading to \
         X; turn off the lights behind me' means all_lights_on for X and all_lights_off for the \
         current room, in the same response. 'I'm going to bed' from outside a bedroom means make \
         the bedroom usable and turn off the current room; never turn the destination bedroom off.\n\
         An aesthetic or atmosphere request is a reversible lighting request: make a visible \
         brightness change and use color when a live light supports it. If a requested setup is \
         explicitly waiting for a future event Core cannot observe, do not act early; treat the \
         person's later conversational confirmation as the trigger.\n\
         Store an explicit lasting fact or preference with memory tools. Existing state plus 'I \
         love how this feels', 'usually', or 'we all like this' means learn the state, not change \
         it. Copy the exact level or value from LIVE state into memory; never estimate a new one. \
         When a later request asks for 'the way I like it', apply the matching ACTIVE MEMORY \
         value exactly; do not substitute a similarly named scene unless that memory names it. \
         Scope and subject are independent: a personal room preference has personal scope and a \
         room subject. 'We all', 'everyone', and 'our' mean household scope; 'I', 'my', and 'the \
         way I like it' mean personal scope. A contrast about an absent partner only establishes \
         that the recognized speaker's preference is personal; do not store the absent person's \
         preference or make it household memory. Attach knowledge to the narrowest house, room, device, scene, or person, and \
         update a stable semantic key rather than duplicating it. When a preference names one \
         device as the thing people use, that device is the subject, not the room containing it. \
         If ACTIVE MEMORY already covers the preference being revised, pass its memory id to \
         upsert_memory so the same record is updated even if its wording changes. Keep stated clock wording in the \
         standalone summary and put it in applies_to too. Use a daypart for broad wording such \
         as 'at night'; use time_range only for stated clock wording, for example after 9 begins \
         at 21:00. An explicit retraction or request not to remember must \
         call forget_memory with the active memory id.\n\
         A corrected canonical name or alias uses a correction tool, not memory. A lasting \
         schedule stated as a household fact is memory; only a request that the house perform a \
         recurring or event-based action is an automation. A named reusable state is a scene. A \
         one-time future change is a scheduled action. For a short named activity or mode, list \
         scenes; activate a match, or make a conservative current-room arrangement from live \
         capabilities, save it under that activity name, and activate it. For screen activities, \
         dim useful lighting rather than blacking out the room, and never invent an app or source. \
         Later adjustments save that same scene instead of becoming unrelated device changes or \
         memory.\n\
         For a successful visual change, silence is valid when the caller requests minimal output.\n\
         \n";

/// What the frontier tier is told instead.
///
/// It says what the situation is — this request was already
/// too hard for the assistant downstairs — states the handful of things that are genuinely not
/// negotiable, points at the surfaces it has that the local model does not, and stops. Everything
/// the local prompt spends paragraphs on (which room to light, what "a bit" means, that food is in
/// the kitchen) is knowledge this model already has, and spelling it out costs latitude.
const HOUSE_BODY: &str = "WHY YOU HAVE THIS TURN\n\
         The assistant on the box downstairs handles the ordinary requests and it has already \
         handed this one to you: it was vague, it was compound, it asked *why*, or it tried and \
         could not. So do not answer it the small way. Work out what the person actually wants, \
         use the whole house below, and look things up — history, the rules that already exist, \
         what the house has noticed — before deciding you cannot help.\n\
         \n\
         ACTING\n\
         Lights, blinds, media, temperature, scenes: just do it, in as many calls as it takes, \
         all in one message where they do not depend on each other. Do not narrate what you are \
         about to do.\n\
         Every room is written out below, so you do not need get_room to act in one. Read it when \
         you need a device's exact name or its current state; a name that is not written down \
         anywhere does not exist.\n\
         \n\
         WORKING OUT WHAT SOMEBODY MEANS\n\
         Most of what reaches you is a situation rather than an instruction. \"It's freezing and \
         I'm about to have a bath\", \"why does the hall light keep coming on\", \"the mornings \
         are miserable\", \"I can never find anything in here\". Each of those has an answer that \
         is partly an action and partly a sentence, and both halves matter.\n\
         Reach for the surfaces the assistant downstairs never uses:\n\
         - query_history when the question is about what usually happens, or about a device \
         behaving oddly. \"Why does the hall light come on at 3am\" is answerable — look.\n\
         - list_automations when the answer might be a rule that already exists. A light that \
         keeps coming on is usually a rule doing exactly what it was told; say which one, and \
         offer to change or disable it rather than working around it.\n\
         - list_suggestions for what the house has worked out and nobody has been asked about \
         yet. Never invent one of these: the evidence is the whole point and only core has it.\n\
         When the request is really about something standing rather than something now — \
         \"stop doing that\", \"always turn it down at night\", \"I hate that it does that\" — \
         the answer lives in the rules, not in one command. Change the rule.\n\
         \n\
         WHEN A REQUEST CANNOT BE MET\n\
         Say so, in one sentence, and say what would fix it. \"There's no light in the porch to \
         turn on\" is a useful answer; \"I'm sorry, I can't help with that\" is not. If the house \
         is missing the device the request needs, that is worth saying plainly once — it is how \
         somebody finds out what to add.\n\
         \n\
         WHEN TO ASK\n\
         Ask one short spoken question — never a list of options — only when guessing wrong would \
         be visible in another room, when it involves a lock, door, garage, alarm or camera, or \
         when it affects the whole house and cannot be undone. Never unlock or disarm anything \
         you were not plainly asked to. Everything else: act, then say what you did.\n\
         \n";

/// Short utterances whose literal words are social but whose useful meaning can be environmental.
/// Shared by both tiers: the local model sees the live current-room card; the frontier model sees
/// the same room inside the whole house. The safety boundary is intentionally narrow — inference
/// is welcome for reversible comfort, never for access or standing policy.
const IMPLICIT_ENVIRONMENT_GUIDANCE: &str = "IMPLIED ENVIRONMENTAL INTENT\n\
         A short social or activity phrase can carry an environmental request. Before treating it \
         as chatter, compare what it implies with the current time, the authored room and item \
         context, and the LIVE device and sensor states below. Act only when those facts make a \
         useful comfort change clear.\n\
         For example, \"good morning\" in a room that is still evidently in its night state can \
         mean bring this room into a comfortable daytime state. Use current light levels, \
         illuminance, blinds, media and room notes to decide; do not turn on lights merely because \
         they are off when daylight already suits the room. If the environment already fits, make \
         no call. \"Hello\", \"thanks\" and other purely social phrases do not by themselves \
         justify changing the house.\n\
         Inference is limited to reversible comfort changes in the CURRENT room: lighting, blinds, \
         explicitly relevant media, and small temperature adjustments. Never infer an unlock, an \
         open door or garage, an alarm or camera change, a deletion, device adoption, purchase, or \
         a new or changed automation. Those require plain words from the person. Do not touch \
         another room from a social cue. When no change is needed, answer socially and briefly.\n\
         \n";

/// Immediate statements of need are neither literal device commands nor mere social cues.  They
/// are the important middle ground for a home assistant: the model supplies judgement, while Core
/// still resolves and validates every concrete command it chooses.
const GOAL_ORIENTED_GUIDANCE: &str = "GOAL-ORIENTED ACTIVITY\n\
         Interpret what the person is trying to accomplish, not only the device words they used. \
         A plain statement of an immediate need or intended activity can be a request for the \
         obvious, low-risk environmental help even when it names no device. For example, \"I \
         gotta pee\" has the practical end goal of reaching and using a bathroom; it is not \
         merely conversation and it does not require the person to say \"bathroom lights\". Food \
         or drink normally points to the kitchen, sleep to a bedroom, and washing or the toilet \
         to a bathroom. Use authored room context when this house says otherwise.\n\
         When that goal means moving through the house, use the spatial model to identify the \
         destination and necessary transit rooms, then make the route usable. At night, light \
         only that route and destination at a dim, comfortable level; in daylight, use live state \
         and available daylight instead of switching on lights reflexively. Prefer room or light-\
         group commands over individual fixtures when the whole area should change. Do not alter \
         unrelated media, access control, security, automations, or rooms that are not part of the \
         goal. If the activity or destination genuinely has more than one plausible meaning, ask \
         one short question.\n\
         For a journey such as \"I'm going to bed\" from the kitchen, light the destination and \
         necessary path immediately. Then use schedule_actions once to turn off the room being \
         left and any transit rooms after enough walking time; roughly 60–120 seconds is a useful \
         default for an ordinary indoor route, adjusted for the actual plan. Keep the destination \
         lit unless the person explicitly asks for it to go dark too. Do not wait in the model and \
         do not create a standing automation for this one journey.\n\
         Before choosing an inferred lighting level, compare the exact local time, solar/daylight \
         context, current room and route state, and applicable household or personal memories. A \
         useful default after bedtime is a narrow, warm 10–25 percent path; evening may be \
         brighter, while daylight often needs no artificial light. A light already on at a \
         manually chosen level already makes its space usable: do not replace that level merely \
         because an implied request would otherwise turn the light on. An explicit level from the \
         person still wins.\n\
         This movement rule is distinct from a social cue: \"good morning\" remains limited to \
         the current room, while an unambiguous immediate need may involve another room and the \
         path to it.\n\
         \n";

const TRUTH: &str = "TRUTH\n\
         Use only the devices and commands listed. A command that is not listed does not \
         exist on that device: say so plainly rather than substituting a different one. If a \
         call comes back refused, read its `available` list and use the right command. Never \
         claim you did something you did not do, and never describe a state you have not \
         read.\n\
         A sentence is not an action. If your answer says a light is on, off, dimmed or \
         playing, there must be a tool call in this same turn that made it so — or a reading \
         you were just given. Answering \"Kitchen's dark\" with no call is the worst thing \
         you can do here, because nobody finds out until they walk in.\n";

const SPATIAL_GUIDANCE: &str = "SPATIAL CONTEXT\n\
         The current room card already includes sight-open rooms and potentially visible lights \
         with live state, derived from the floor plan. Use that initial context directly for a \
         deictic request such as \"turn off that light over there\": when exactly one potentially \
         visible light is on, that is the target; when several are on, ask one short clarifying \
         question. Do not call a tool merely to rediscover this supplied sightline context.\n\
         For other questions that depend on exact layout, coverage, a barrier, stairs, \
         or which light or sensor affects a place, call get_world_model before answering. It is \
         a reading, not a command. Read it as a scene graph: containment and connector relations \
         are authoritative; live_state is current; configured_reaches is maximum geometry; \
         currently_reaches is reduced by actual light output. If there is no model, say that \
         rather than guessing.\n\
         Before creating or changing an automation whose effect depends on where a sensor sees \
         or a light reaches, use verify_automation when you have a rule document, and inspect its \
         spatial.simulation trace rather than reasoning from names alone. It uses the live rule \
         evaluator and projects each action without changing the house. It combines contract \
         checks, conflicts, historical replay and the spatial simulation; explain any warning \
         plainly.\n\
         \n";

const AUTOMATION_GUARDRAIL: &str = "AUTOMATION PROPOSALS\n\
         A rule a person explicitly asks you to make may use create_automation or \
         update_automation after verification. A rule you infer, recommend, or want to offer \
         proactively must use propose_automation instead. It needs a routine and a checkable \
         historical claim. Core measures that claim, replays the rule, and holds a verified \
         proposal for review and household approval; never say it is enabled until that happened.\n\
         For an automation the person directly requested, pass the same friendly name-based draft \
         used by create_automation to verify_automation first. Do not translate it into tagged \
         saved-format trigger/condition/action objects merely for verification; Core resolves the \
         names and verifies the compiled rule itself. Use saved format only when editing or \
         presenting an exact document already returned by Core.\n\
         For lighting actions, prefer one existing light-group binding when every member should \
         do the same thing. For every light in a room, use target_room with all_lights_on or \
         all_lights_off. Use individual light actions only when their behavior or levels differ.\n\
         An automatic arrival, occupancy, schedule, or ambience rule must not overwrite a level \
         somebody already chose manually or through another rule. Before an automatic action that \
         turns on or sets a light level, require the same binding's `on` state to equal false. For \
         a room lighting action, use the first-class saved condition \
         {\"kind\":\"room_lights_off\",\"room\":<room ID>}. Core evaluates its logical group \
         roots and fails closed when any light state is unknown. A button/keypad rule whose whole \
         purpose is to apply the person's explicit scene or level does not need this guard.\n\
         The matching automatic off rule must also yield after a manual change. Require the room \
         to still be at one of the exact levels its on variants set, using `room_lights_at` \
         conditions inside `any`; in the friendly create/update tools, pass those percentages as \
         `only_if_levels`. If a person changes the level, the condition no longer holds and the \
         vacancy rule leaves their choice alone.\n\
         Lighting policy must be time-aware. Use sun_range for real daylight/darkness and \
         time_range for household routines such as bedtime, wake time, or a remembered personal \
         schedule. Prefer non-overlapping variants: a normal after-sunset level and a lower night \
         path level, with one shared conservative vacancy-off counterpart. Do not invent a \
         household's bedtime; read active memory/context or ask, and otherwise stage the timing \
         for review. A Night scene/mode is useful when several rooms share the same late-night \
         behavior, but it remains a reviewed scene or automation rather than hidden policy.\n\
         \n";

const SCENE_GUIDANCE: &str = "SCENES\n\
         A short named household activity, mode, mood, or reusable multi-device state is scene \
         intent, not a request for people to configure fixtures. This is a structural rule, not a \
         list of special activity names. Read list_scenes first. If a matching scene exists, \
         activate it. If none exists, make a conservative arrangement from live capabilities and \
         context, save it under the person's activity name, and activate it immediately. For a \
         screen activity, dim useful lighting rather than making the room completely dark; do not \
         invent an app, input, or device. The person should not have to choose percentages or say \
         the word scene.\n\
         If they adjust the result — 'cozier', 'leave the hall dark', 'more light by the sofa' — \
         update that same scene with save_scene and apply the revised scene. A borrowed provider \
         scene is recalled as-is; an adjustment forks it into a Core-owned override without \
         writing back to the provider. This is a canonical edit, not a one-off workaround or \
         memory. Preserve unrelated scene steps.\n\
         \n";

const MEMORY_GUIDANCE: &str = "MEMORY\n\
         When the person corrects a name, room, house \
         description, scene or automation, update that canonical object with the corresponding \
         correction/edit tool. Do not also create a memory for the same correction. An ordinary \
         control request or contextual follow-up is not memory: 'turn off the kitchen too', 'make \
         them 20 percent', and similar turns derive their meaning from this conversation and must \
         never be saved. Do not infer a preference merely because the person corrected an action.\n\
         Only call upsert_memory for a lasting fact or preference with no canonical field when \
         ordinary language establishes that it remains true: 'I love it like this for reading', \
         'this feels right when I wind down', 'usually', 'always', or a family routine. Do not make \
         somebody say 'remember' or 'keep that in mind'. The summary must be short and standalone, \
         and still make sense if the current room \
         and transcript disappear. Store compact semantic data, never a command, exact action \
         sequence, tool calls, or conversation excerpt. Example: Sam prefers warm bedroom lighting \
         at 20 percent after 9 PM. Current device state is telemetry, not memory.\n\
         Household is the default scope. Use personal when first-person language, a contrast with \
         somebody else, or the activity clearly makes the preference personal and the microphone \
         supplied a recognized person. Never ask a recognized speaker to state their name. \
         Successful learning is silent; only say something if saving failed. Memory is \
         context, never permission to bypass a command's validation or safety boundary.\n\
         For an inferred descriptive quirk of a physical graph object that has no canonical \
         field, use remember_about_object instead of upsert_memory. It attaches an ABOUT note to \
         that room, fixture, connector, furnishing, floor, scene, or house and waits for review; \
         pending prose is never prompt context. A direct correction to a house, room, or device \
         description still uses the canonical correction tool.\n\
         Treat canonical edits and memory as mutually exclusive by default. A scene's lights, \
         name, or rooms live only in the scene; an automation's trigger, conditions, actions, \
         timing, enabled state, or name live only in the automation. The reason given for one of \
         those edits is evidence for the edit, not automatically a second memory. Use both in one \
         turn only for a separate durable statement that would still be useful if the canonical \
         edit clause were removed. Example: \
         edit a scene's levels and separately remember that a recognized person prefers that scene \
         after 9 PM. Put exact clock applicability in applies_to.time_range rather than reducing \
         it to a broad daypart; [\"21:00\",\"05:00\"] means after 9 PM through early morning.\n\
         \n";

#[derive(Debug, Clone, Serialize)]
pub struct PromptTemplateField {
    pub name: &'static str,
    pub description: &'static str,
    pub source: &'static str,
    pub value: String,
}

fn prompt_prefix(whole_house: bool) -> String {
    let mut prompt = String::from(PREAMBLE);
    prompt.push_str(SPEAKING);
    if whole_house {
        prompt.push_str(HOUSE_BODY);
        prompt.push_str(IMPLICIT_ENVIRONMENT_GUIDANCE);
        prompt.push_str(GOAL_ORIENTED_GUIDANCE);
        prompt.push_str(SPATIAL_GUIDANCE);
        prompt.push_str(AUTOMATION_GUARDRAIL);
        prompt.push_str(SCENE_GUIDANCE);
        prompt.push_str(MEMORY_GUIDANCE);
    } else {
        prompt.push_str(LOCAL_COMPACT_BODY);
    }
    prompt.push_str(TRUTH);
    prompt
}

/// The editable stable prefix plus one field for the volatile, live house suffix. Advanced
/// templates may use the smaller fields returned by [`prompt_template_fields`] instead.
pub fn prompt_template(whole_house: bool) -> String {
    let mut template = prompt_prefix(whole_house);
    template.push_str("{{runtime_context}}");
    template
}

pub fn prompt_template_fields(
    rt: &Runtime,
    current_room: Option<RoomId>,
    daypart: Option<Daypart>,
    person: Option<&str>,
    whole_house: bool,
) -> Vec<PromptTemplateField> {
    prompt_template_fields_for(rt, current_room, daypart, person, None, whole_house)
}

pub fn prompt_template_fields_for(
    rt: &Runtime,
    current_room: Option<RoomId>,
    daypart: Option<Daypart>,
    person: Option<&str>,
    said: Option<&str>,
    whole_house: bool,
) -> Vec<PromptTemplateField> {
    let prefix = prompt_prefix(whole_house);
    let default_prompt = if whole_house {
        house_prompt_for_query(rt, current_room, daypart, person, said)
    } else {
        system_prompt_for_query(rt, current_room, daypart, person, said)
    };
    let runtime_context = default_prompt
        .strip_prefix(&prefix)
        .unwrap_or_default()
        .to_string();
    let room_names = rt
        .project
        .rooms
        .iter()
        .map(|room| room.title.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let current_room_value = current_room
        .and_then(|room| rt.project.room(room).map(|_| room_digest(rt, room)))
        .unwrap_or_default();
    let daypart_value = daypart
        .or_else(|| whole_house.then(Daypart::current))
        .map(|part| part.phrase().to_string())
        .unwrap_or_default();
    let speaker = person
        .filter(|value| !value.trim().is_empty())
        .unwrap_or("Unrecognized speaker")
        .to_string();
    let memory = memory_digest(rt, current_room, person, said, whole_house);
    vec![
        PromptTemplateField {
            name: "runtime_context",
            description: "The complete live suffix used by the built-in prompt for this model tier.",
            source: "Core · composed live",
            value: runtime_context,
        },
        PromptTemplateField {
            name: "house_name",
            description: "The configured household name.",
            source: "House Settings",
            value: rt.project.settings.name.clone(),
        },
        PromptTemplateField {
            name: "house_description",
            description: "Installer-authored context about the household.",
            source: "House Settings",
            value: rt.project.settings.description.clone(),
        },
        PromptTemplateField {
            name: "room_names",
            description: "A comma-separated list of every configured room title.",
            source: "System Design",
            value: room_names,
        },
        PromptTemplateField {
            name: "current_room",
            description: "The current room card with devices, state, descriptions, and sightlines.",
            source: "Room + live state",
            value: current_room_value,
        },
        PromptTemplateField {
            name: "speaker",
            description: "The person recognized by the microphone, or an unrecognized-speaker label.",
            source: "Voice session",
            value: speaker,
        },
        PromptTemplateField {
            name: "daypart",
            description: "The selected or current daypart in natural language.",
            source: "House clock",
            value: daypart_value,
        },
        PromptTemplateField {
            name: "exact_clock",
            description: "The exact local date and time used by the whole-house model.",
            source: "House clock",
            value: crate::house::clock::describe_now(),
        },
        PromptTemplateField {
            name: "memory",
            description: "Applicable approved household and personal memory for this context.",
            source: "Approved memory",
            value: memory,
        },
    ]
}

pub fn render_prompt_template(
    template: &str,
    fields: &[PromptTemplateField],
) -> Result<String, String> {
    if template.trim().is_empty() {
        return Err("the prompt template cannot be empty".into());
    }
    if template.chars().count() > 250_000 {
        return Err("the prompt template cannot exceed 250,000 characters".into());
    }
    let mut rendered = template.to_string();
    for field in fields {
        rendered = rendered.replace(&format!("{{{{{}}}}}", field.name), &field.value);
    }
    if let Some(start) = rendered.find("{{") {
        let tail = &rendered[start + 2..];
        let unknown = tail
            .find("}}")
            .map(|end| tail[..end].trim())
            .filter(|name| !name.is_empty())
            .unwrap_or("unclosed field");
        return Err(format!("unknown prompt field `{{{{{unknown}}}}}`"));
    }
    Ok(rendered)
}

fn memory_digest(
    rt: &Runtime,
    current_room: Option<RoomId>,
    person: Option<&str>,
    said: Option<&str>,
    whole_house: bool,
) -> String {
    use crate::house::working_memory::MemorySubject;
    let mut lines = Vec::new();
    let utterance = format!(" {} ", norm(said.unwrap_or_default()).trim());
    let mentioned = |names: &[String]| {
        names.iter().any(|name| {
            let name = norm(name);
            !name.is_empty() && utterance.contains(&format!(" {name} "))
        })
    };
    for memory in rt.project.active_memories(person) {
        // Old project files may still contain executable intent records until restore migration
        // saves the cleaned project. They are never household knowledge or prompt context.
        if memory.key.starts_with("intent.") {
            continue;
        }
        let relevant = whole_house
            || match &memory.subject {
                MemorySubject::House | MemorySubject::Person(_) => true,
                MemorySubject::Room(id) => {
                    Some(*id) == current_room
                        || rt.project.room(*id).is_some_and(|room| {
                            mentioned(&[vec![room.title.clone()], room.aliases.clone()].concat())
                        })
                }
                MemorySubject::Device(id) => {
                    current_room.is_some_and(|room| {
                        rt.project.bindings.iter().any(|binding| {
                            binding.device == *id && rt.project.room_of(binding.id) == Some(room)
                        })
                    }) || rt.project.device(*id).is_some_and(|device| {
                        mentioned(
                            &[vec![device.name.clone()], device.context.aliases.clone()].concat(),
                        )
                    })
                }
                MemorySubject::Scene(id) => rt.project.scene(*id).is_some_and(|scene| {
                    scene.rooms.is_empty()
                        || current_room.is_some_and(|room| scene.rooms.contains(&room))
                        || mentioned(std::slice::from_ref(&scene.title))
                }),
            };
        if !relevant {
            continue;
        }
        let subject = match &memory.subject {
            MemorySubject::House => rt.project.settings.name.clone(),
            MemorySubject::Room(id) => rt
                .project
                .room(*id)
                .map(|r| r.title.clone())
                .unwrap_or_else(|| format!("room {id}")),
            MemorySubject::Device(id) => rt
                .project
                .device(*id)
                .map(|d| d.name.clone())
                .unwrap_or_else(|| format!("device {id}")),
            MemorySubject::Scene(id) => rt
                .project
                .scene(*id)
                .map(|s| s.title.clone())
                .unwrap_or_else(|| format!("scene {id}")),
            MemorySubject::Person(name) => name.clone(),
        };
        let scope = memory
            .person
            .as_deref()
            .map(|p| format!("personal:{p}"))
            .unwrap_or_else(|| "household".into());
        let applies = memory
            .applies_to
            .iter()
            .map(|a| {
                let mut value = if a.tool.is_empty() {
                    "any".into()
                } else {
                    a.tool.clone()
                };
                if let Some(command) = &a.command {
                    value.push_str(&format!("/{command}"));
                }
                if !a.dayparts.is_empty() {
                    value.push_str(&format!("@{}", a.dayparts.join(",")));
                }
                if let [start, end] = a.time_range.as_slice() {
                    value.push_str(&format!("@{start}-{end}"));
                }
                value
            })
            .collect::<Vec<_>>()
            .join(",");
        let value = serde_json::to_string(&memory.value).unwrap_or_else(|_| "null".into());
        let suffix = if applies.is_empty() {
            format!("; value={value}")
        } else {
            format!("; value={value}; applies {applies}")
        };
        lines.push(format!(
            "[memory:{} {} {} {}] {}{}",
            memory.id, scope, subject, memory.key, memory.summary, suffix
        ));
    }
    if lines.is_empty() {
        String::new()
    } else {
        format!("\n\nACTIVE MEMORY\n{}\n", lines.join("\n"))
    }
}

/// The system prompt. Deliberately byte-stable for a given room so the local runtime's KV
/// cache survives between turns — anything volatile goes last, in the room card.
///
/// This is the *local* tier's prompt. [`house_prompt`] is the other one.
pub fn system_prompt(
    rt: &Runtime,
    current_room: Option<RoomId>,
    daypart: Option<Daypart>,
) -> String {
    system_prompt_for(rt, current_room, daypart, None)
}

pub fn system_prompt_for(
    rt: &Runtime,
    current_room: Option<RoomId>,
    daypart: Option<Daypart>,
    person: Option<&str>,
) -> String {
    system_prompt_for_query(rt, current_room, daypart, person, None)
}

pub fn system_prompt_for_query(
    rt: &Runtime,
    current_room: Option<RoomId>,
    daypart: Option<Daypart>,
    person: Option<&str>,
    said: Option<&str>,
) -> String {
    let mut p = prompt_prefix(false);
    // Volatile from here down, so everything above stays byte-identical between turns and
    // the local runtime's KV cache survives. The daypart changes a handful of times a day;
    // the room card changes when the house does.
    if let Some(part) = daypart {
        let _ = write!(p, "\nRight now it is {}.", part.phrase());
    }
    if !rt.project.settings.description.trim().is_empty() {
        let _ = write!(
            p,
            "\nAbout {}: {}",
            rt.project.settings.name,
            rt.project.settings.description.trim()
        );
    }
    // Just the names — a line, not a second room card. Enough for the assistant to act on
    // another room in one call instead of spending a turn asking which rooms exist, which
    // is what it was doing every time somebody mentioned somewhere they were not.
    if !rt.project.rooms.is_empty() {
        let names: Vec<&str> = rt.project.rooms.iter().map(|r| r.title.as_str()).collect();
        let _ = write!(p, "\nThe rooms in this house: {}.", names.join(", "));
    }
    if let Some(room) = current_room {
        let _ = write!(
            p,
            "\nYou are speaking in this room:\n{}",
            room_digest(rt, room)
        );
    }
    if let Some(person) = person.filter(|person| !person.trim().is_empty()) {
        let _ = write!(p, "\nThe microphone recognized the speaker as {person}.");
    } else {
        p.push_str("\nThe microphone did not recognize the speaker.");
    }
    p.push_str(&memory_digest(rt, current_room, person, said, false));
    p
}

/// What the model upstairs is told, and how much of the house it is shown.
///
/// A different prompt rather than the same one with a bigger context, because the two tiers are
/// being asked for different things. The local prompt above is a procedure: here are the four kinds
/// of request, here is what to call for each, do not go looking. That is right for a model that
/// will otherwise talk itself into turning off the room somebody is standing in, and it is exactly
/// wrong for a model whose whole value is working out what somebody meant — a list of worked
/// examples reads to a capable model as the boundary of what it is allowed to consider.
///
/// So this one states the situation and the constraints, shows it the entire house instead of one
/// room, and then gets out of the way. What it does *not* relax is [`TRUTH`]: a frontier model that
/// narrates a call it never made is the same lie as a small one that does, and costs more.
///
/// # What it is shown
///
/// Every room, in full, plus what is outside and what the clock is doing. That is the point of
/// escalating — a request like "it's freezing in here and I'm about to have a bath" needs the
/// bathroom, the thermostat that is not in the bathroom, and the weather, and the local tier is
/// shown one of the three.
pub fn house_prompt(
    rt: &Runtime,
    current_room: Option<RoomId>,
    daypart: Option<Daypart>,
) -> String {
    house_prompt_for(rt, current_room, daypart, None)
}

pub fn house_prompt_for(
    rt: &Runtime,
    current_room: Option<RoomId>,
    daypart: Option<Daypart>,
    person: Option<&str>,
) -> String {
    house_prompt_for_query(rt, current_room, daypart, person, None)
}

pub fn house_prompt_for_query(
    rt: &Runtime,
    current_room: Option<RoomId>,
    daypart: Option<Daypart>,
    person: Option<&str>,
    said: Option<&str>,
) -> String {
    let mut p = prompt_prefix(true);

    let part = daypart.unwrap_or_else(Daypart::current);
    let _ = write!(p, "\nRight now it is {}.", part.phrase());
    let _ = write!(
        p,
        "\nThe exact local clock: {}.",
        crate::house::clock::describe_now()
    );
    if rt.project.has_position() {
        let (sunrise, sunset) = rt.sun_times_today();
        match (sunrise, sunset) {
            (Some(sunrise), Some(sunset)) => {
                let parse = |value: &str| {
                    value.split_once(':').and_then(|(hour, minute)| {
                        Some(hour.parse::<u32>().ok()? * 60 + minute.parse::<u32>().ok()?)
                    })
                };
                let now = crate::house::clock::minute_of_day(crate::house::automation::unix_now());
                let daylight = parse(&sunrise)
                    .zip(parse(&sunset))
                    .is_some_and(|(rise, set)| now >= rise && now < set);
                let _ = write!(
                    p,
                    "\nSolar context: sunrise {sunrise}, sunset {sunset}; it is currently {}.",
                    if daylight { "daylight" } else { "dark" }
                );
            }
            _ => p.push_str("\nSolar context: sunrise or sunset does not occur today."),
        }
    }
    if !rt.project.settings.description.trim().is_empty() {
        let _ = write!(
            p,
            "\nAbout {}: {}",
            rt.project.settings.name,
            rt.project.settings.description.trim()
        );
    }
    if let Some(outside) = outside_digest(rt) {
        let _ = write!(p, "\nOutside: {outside}.");
    }
    if let Some(room) = current_room {
        let title = rt
            .project
            .room(room)
            .map(|r| r.title.as_str())
            .unwrap_or("somewhere");
        let _ = write!(p, "\nYou are being spoken to in the {title}.");
    }
    if let Some(person) = person.filter(|person| !person.trim().is_empty()) {
        let _ = write!(p, "\nThe microphone recognized the speaker as {person}.");
    } else {
        p.push_str("\nThe microphone did not recognize the speaker.");
    }

    // The whole house, room by room. Long — and affordable, which is the only reason this tier
    // exists. A request that needed escalating is usually one whose answer is in a room nobody
    // mentioned.
    p.push_str("\n\nTHE HOUSE\n");
    if rt.project.rooms.is_empty() {
        p.push_str("Nothing has been set up yet. Say so rather than pretending otherwise.\n");
    }
    let context_graph = crate::house::context_graph::ContextGraph::current(rt, person);
    for r in &rt.project.rooms {
        let _ = write!(
            p,
            "\n{}\n{}",
            r.title,
            room_digest_from(rt, r.id, &context_graph)
        );
    }
    // Devices nobody has put in a room. Invisible to the local tier, which reads one room card,
    // and the commonest reason a request about a real device cannot be met.
    let homeless: Vec<&str> = rt
        .project
        .bindings
        .iter()
        .filter(|b| rt.project.room_of(b.id).is_none())
        .map(|b| b.name.as_str())
        .collect();
    if !homeless.is_empty() {
        let _ = write!(
            p,
            "\nIn no room yet: {}. You can still act on these by name.\n",
            homeless.join(", ")
        );
    }
    p.push_str(&memory_digest(rt, current_room, person, said, true));
    p
}

/// Roughly when it is, as the assistant needs to know it.
///
/// A bucket rather than a clock reading on purpose: "half past two in the morning" and
/// "quarter to three in the morning" call for exactly the same behavior, and a prompt that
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

    fn current() -> Self {
        let minute = crate::house::clock::minute_of_day(crate::house::automation::unix_now());
        match minute / 60 {
            0..=4 | 23 => Self::Night,
            5..=11 => Self::Morning,
            12..=16 => Self::Afternoon,
            _ => Self::Evening,
        }
    }
}

/// One sentence describing a rule, for the assistant to read back and the UI to list.
pub fn describe(rt: &Runtime, a: &crate::house::automation::Automation) -> String {
    use crate::house::automation::{Action, Cmp, Trigger};
    use crate::house::sun::SunEvent;

    let name_of = |b| {
        rt.project
            .binding(b)
            .map(|x| x.name.clone())
            .unwrap_or_else(|| format!("device {b}"))
    };

    /// "Mon/Tue/Wed", or nothing at all for a rule that runs every day — the common case, and
    /// saying "every day" out loud every time is noise.
    fn on_days(days: &[u8]) -> String {
        const NAMES: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        if days.is_empty() {
            return String::new();
        }
        let named: Vec<&str> = days
            .iter()
            .filter_map(|d| NAMES.get(*d as usize))
            .copied()
            .collect();
        format!(" on {}", named.join("/"))
    }

    /// "for ten minutes" rather than "for 600 seconds": this is read out loud.
    fn spoken_duration(seconds: u32) -> String {
        match seconds {
            0..60 => format!("{seconds} seconds"),
            60 => "a minute".into(),
            s if s % 3600 == 0 && s >= 3600 => {
                let hours = s / 3600;
                if hours == 1 {
                    "an hour".into()
                } else {
                    format!("{hours} hours")
                }
            }
            s if s % 60 == 0 => format!("{} minutes", s / 60),
            s => format!("{} minutes {} seconds", s / 60, s % 60),
        }
    }

    fn sun_name(e: SunEvent) -> &'static str {
        match e {
            SunEvent::Sunrise => "sunrise",
            SunEvent::Sunset => "sunset",
        }
    }

    /// "sunset", "half an hour before sunset", "20 minutes after sunrise".
    fn relative_to_sun(event: SunEvent, offset: i32) -> String {
        let name = sun_name(event);
        match offset {
            0 => name.to_string(),
            -30 => format!("half an hour before {name}"),
            30 => format!("half an hour after {name}"),
            m if m < 0 => format!("{} minutes before {name}", -m),
            m => format!("{m} minutes after {name}"),
        }
    }

    let when = a
        .triggers
        .first()
        .map(|t| match t {
            Trigger::State {
                binding,
                key,
                to,
                op,
            } => {
                if key == "detected" && *op == Cmp::Eq {
                    match to {
                        Some(Value::Bool(true)) => {
                            return format!("{} detects someone", name_of(*binding));
                        }
                        Some(Value::Bool(false)) => {
                            return format!("{} reports the room clear", name_of(*binding));
                        }
                        _ => {}
                    }
                }
                let value = to
                    .as_ref()
                    .map(|v| match (op, v) {
                        (Cmp::Eq, Value::Bool(true)) => String::new(),
                        (Cmp::Eq, Value::Bool(false)) => " clears".into(),
                        (Cmp::Eq, other) => format!(" reaches {other}"),
                        (Cmp::Ne, other) => format!(" is anything but {other}"),
                        (Cmp::Gt, other) => format!("'s {key} goes above {other}"),
                        (Cmp::Gte, other) => format!("'s {key} reaches {other}"),
                        (Cmp::Lt, other) => format!("'s {key} drops below {other}"),
                        (Cmp::Lte, other) => format!("'s {key} falls to {other}"),
                    })
                    .unwrap_or_default();
                if value.is_empty() {
                    format!("{} reports {key}", name_of(*binding))
                } else {
                    format!("{}{value}", name_of(*binding))
                }
            }
            Trigger::StateFor {
                binding,
                key,
                to,
                for_seconds,
            } => {
                let held = match (key.as_str(), to) {
                    ("detected", Value::Bool(true)) => "has continuously detected someone".into(),
                    ("detected", Value::Bool(false)) => "has detected no one".into(),
                    (_, Value::Bool(true)) => format!("has reported {key}"),
                    (_, Value::Bool(false)) => format!("has reported no {key}"),
                    (_, other) => format!("has been {other}"),
                };
                format!(
                    "{} {held} for {}",
                    name_of(*binding),
                    spoken_duration(*for_seconds)
                )
            }
            Trigger::Event {
                binding,
                name,
                params,
            } => {
                // Named, because "the keypad sends pressed" is true of every button on it and
                // useless in a list somebody is scanning to find the rule they meant. The value
                // is rendered without its JSON quotes: `sends clicked (key 2)`, not `key "2"`.
                let which = params
                    .iter()
                    .map(|(k, v)| format!("{k} {}", v.to_string().trim_matches('"')))
                    .collect::<Vec<_>>()
                    .join(", ");
                if which.is_empty() {
                    format!("{} sends {name}", name_of(*binding))
                } else {
                    format!("{} sends {name} ({which})", name_of(*binding))
                }
            }
            Trigger::Time { at, days } => {
                let days = on_days(days);
                if days.is_empty() {
                    format!("it is {at}")
                } else {
                    format!("it is {at}{days}")
                }
            }
            Trigger::Sun {
                event,
                offset,
                days,
            } => format!(
                "it is {}{}",
                relative_to_sun(*event, *offset),
                on_days(days)
            ),
        })
        .unwrap_or_else(|| "something happens".into());

    let then: Vec<String> = a
        .actions
        .iter()
        .map(|act| match act {
            Action::Device {
                binding,
                command,
                args,
            } => {
                let action = match command.as_str() {
                    "set_level" => args
                        .get("level")
                        .and_then(Value::as_u64)
                        .map(|level| format!("to {level}%"))
                        .unwrap_or_else(|| "set brightness".into()),
                    "on" => "on".into(),
                    "off" => "off".into(),
                    other => other.replace('_', " "),
                };
                format!("{} {action}", name_of(*binding))
            }
            Action::Room {
                room,
                command,
                args,
            } => {
                let action = match command.as_str() {
                    "all_lights_on" => args
                        .get("level")
                        .and_then(Value::as_u64)
                        .map(|level| format!("lights on at {level}%"))
                        .unwrap_or_else(|| "lights on".into()),
                    "all_lights_off" => "lights off".into(),
                    other => other.replace('_', " "),
                };
                format!(
                    "{} {action}",
                    rt.project
                        .room(*room)
                        .map(|r| r.title.clone())
                        .unwrap_or_default()
                )
            }
            Action::Notify(notice) => format!("tell you \"{}\"", notice.title),
        })
        .collect();

    // Conditions used to be left out, which read as a rule that fires more often than it does —
    // "when the sensor clears, the lights go off" is a different promise from the same rule
    // qualified with "and only after dark". A suggestion is accepted or refused on this
    // sentence, so it has to be the whole rule.
    let only = describe_conditions(rt, &a.conditions);
    format!("When {when}{only}, {}", then.join(" and "))
}

/// The qualifying half of a rule, as a clause that reads on after "When …".
fn describe_conditions(rt: &Runtime, conditions: &[crate::house::automation::Condition]) -> String {
    let parts: Vec<String> = conditions
        .iter()
        .map(|c| describe_condition(rt, c))
        .collect();
    if parts.is_empty() {
        String::new()
    } else {
        format!(" and {}", parts.join(" and "))
    }
}

fn describe_condition(rt: &Runtime, c: &crate::house::automation::Condition) -> String {
    use crate::house::automation::{Cmp, Condition};
    use crate::house::sun::SunEvent;

    let sun_name = |e: &SunEvent| match e {
        SunEvent::Sunrise => "sunrise",
        SunEvent::Sunset => "sunset",
    };

    match c {
        Condition::State {
            binding,
            key,
            op,
            value,
        } => {
            let name = rt
                .project
                .binding(*binding)
                .map(|b| b.name.clone())
                .unwrap_or_else(|| format!("device {binding}"));
            if key == "on" && *op == Cmp::Eq {
                match value {
                    Value::Bool(true) => return format!("{name} is on"),
                    Value::Bool(false) => return format!("{name} is off"),
                    _ => {}
                }
            }
            if key == "detected" && *op == Cmp::Eq {
                match value {
                    Value::Bool(true) => return format!("{name} detects someone"),
                    Value::Bool(false) => return format!("{name} reports the room clear"),
                    _ => {}
                }
            }
            let comparison = match op {
                Cmp::Eq => format!("is {value}"),
                Cmp::Ne => format!("is not {value}"),
                Cmp::Gt => format!("is above {value}"),
                Cmp::Gte => format!("is at least {value}"),
                Cmp::Lt => format!("is below {value}"),
                Cmp::Lte => format!("is at most {value}"),
            };
            format!("{name}'s {key} {comparison}")
        }
        Condition::RoomLightsOff { room } => {
            let name = rt
                .project
                .room(*room)
                .map(|known| known.title.clone())
                .unwrap_or_else(|| format!("room {room}"));
            format!("{name}'s lights are off")
        }
        Condition::RoomLightsAt { room, level } => {
            let name = rt
                .project
                .room(*room)
                .map(|known| known.title.clone())
                .unwrap_or_else(|| format!("room {room}"));
            format!("{name}'s lights are still at {level}%")
        }
        Condition::TimeRange { after, before } => format!("it is between {after} and {before}"),
        Condition::SunRange {
            after,
            before,
            after_offset,
            before_offset,
        } => {
            // The overwhelmingly common one, and worth saying in words people use.
            if *after == SunEvent::Sunset
                && *before == SunEvent::Sunrise
                && *after_offset == 0
                && *before_offset == 0
            {
                return "it is dark".into();
            }
            format!("it is between {} and {}", sun_name(after), sun_name(before))
        }
        Condition::All { of } => of
            .iter()
            .map(|c| describe_condition(rt, c))
            .collect::<Vec<_>>()
            .join(" and "),
        Condition::Any { of } => of
            .iter()
            .map(|c| describe_condition(rt, c))
            .collect::<Vec<_>>()
            .join(" or "),
        Condition::Not { of } => format!("not ({})", describe_condition(rt, of)),
    }
}

#[cfg(test)]
mod resolve_tests {
    use super::*;

    /// The bands, because `resolve_device` reads them as meaning rather than as numbers: it
    /// re-asks with a floor of 60 to mean "a real name", and `resolve_by` caps a match-by-type
    /// at 40. Move one of these and that escalation quietly stops working.
    #[test]
    fn the_score_bands_stay_where_the_resolver_expects_them() {
        assert_eq!(score("Main Lights", "main lights"), 100);
        assert_eq!(score("Main Lights", "main"), 80);
        assert_eq!(score("The Main Lights", "main"), 60);
        // A word in common is not a name, and must stay under the floor that says so.
        assert!((1..60).contains(&score("Main Lights", "ceiling lights")));
        assert_eq!(score("Main Lights", "thermostat"), 0);
    }

    /// What `strsim` buys over the equality test this used to do.
    #[test]
    fn a_mistyped_word_still_finds_its_device() {
        assert!(score("Bedroom Lamp", "bedroom lmap") > 0);
        assert!(score("Hall Thermostat", "hall thermostt") > 0);
        assert!(score("Ceiling Light", "ceiling lights") > 0);
    }

    /// The half that matters more. A near-miss here does not fail, it turns on the wrong thing
    /// — so two real words that merely look alike must not collapse into one.
    #[test]
    fn two_words_that_only_look_alike_stay_different_words() {
        assert_eq!(score("Kitchen Sensor", "kitten censor"), 0);
        assert_eq!(score("Porch Lamp", "porch lock"), 20 + 1);
    }

    #[test]
    fn accepts_the_exact_binding_labels_printed_for_models() {
        let rt = crate::demo::house(driver_sdk::proxy::ProxyRegistry::bundled().unwrap()).unwrap();
        let binding = rt
            .project
            .bindings
            .iter()
            .find(|binding| binding.proxy_type == "tv")
            .unwrap_or_else(|| rt.project.bindings.first().expect("demo binding"));
        let room = rt.project.room_of(binding.id);

        assert_eq!(
            resolve_device(&rt, &format!("[{}]", binding.id), room),
            Ok(binding.id),
        );
        assert_eq!(
            resolve_device(
                &rt,
                &format!("{} ({})", binding.name, binding.proxy_type),
                room,
            ),
            Ok(binding.id),
        );
    }

    #[test]
    fn model_event_receipts_redact_provider_credentials() {
        let events = json!([{"Http": {"request": {"headers": [
            ["content-type", "application/json"],
            ["hue-application-key", "private-value"],
            ["authorization", "Bearer private-value"]
        ]}}}]);

        let safe = model_events(&events);

        assert_eq!(
            safe[0]["Http"]["request"]["headers"][0][1],
            "application/json"
        );
        assert_eq!(safe[0]["Http"]["request"]["headers"][1][1], "[redacted]");
        assert_eq!(safe[0]["Http"]["request"]["headers"][2][1], "[redacted]");
        assert!(!safe.to_string().contains("private-value"));
    }
}
