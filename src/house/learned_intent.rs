//! High-precision, house-local shortcuts learned from completed assistant turns.
//!
//! This is intentionally an *intent* cache rather than a response cache. A retained entry is a
//! previously successful, typed Core call plus the context in which it meant what the person said.
//! Old prose and old device readings are never replayed. Similar phrases are shadow candidates
//! until ordinary model turns independently resolve them to the same call three times.

use crate::house::project::Project;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const ACTIVATION_HITS: u32 = 3;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ResolutionContext {
    #[serde(default)]
    pub room: String,
    #[serde(default)]
    pub person: String,
    #[serde(default)]
    pub daypart: String,
    #[serde(default)]
    pub standalone: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ResolutionRecord {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub at: i64,
    pub said: String,
    #[serde(default)]
    pub reply: String,
    #[serde(default)]
    pub surface: String,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub route: String,
    #[serde(default)]
    pub history: Vec<Value>,
    #[serde(default)]
    pub context: ResolutionContext,
    #[serde(default)]
    pub calls: Vec<Value>,
    #[serde(default)]
    pub cacheable: bool,
    #[serde(default)]
    pub shadow_candidate: Option<i64>,
    #[serde(default)]
    pub project_fingerprint: String,
    #[serde(default)]
    pub reviewed: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ResolutionReview {
    pub resolution: i64,
    #[serde(default)]
    pub cacheable: bool,
    #[serde(default = "yes")]
    pub room_sensitive: bool,
    #[serde(default = "yes")]
    pub person_sensitive: bool,
    #[serde(default = "yes")]
    pub daypart_sensitive: bool,
    #[serde(default)]
    pub reason: String,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LearnedPhrase {
    pub text: String,
    pub normalized: String,
    #[serde(default)]
    pub hits: u32,
    #[serde(default)]
    pub misses: u32,
}

impl LearnedPhrase {
    pub fn active(&self) -> bool {
        self.hits >= ACTIVATION_HITS && self.misses == 0
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LearnedConditions {
    #[serde(default)]
    pub room: Option<String>,
    #[serde(default)]
    pub person: Option<String>,
    #[serde(default)]
    pub daypart: Option<String>,
    pub project_fingerprint: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LearnedIntent {
    #[serde(default)]
    pub id: i64,
    pub fingerprint: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub phrases: Vec<LearnedPhrase>,
    #[serde(default)]
    pub rejected_phrases: Vec<String>,
    pub conditions: LearnedConditions,
    pub calls: Vec<Value>,
    #[serde(default)]
    pub support: u32,
    #[serde(default)]
    pub shadow_hits: u32,
    #[serde(default)]
    pub shadow_misses: u32,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub last_used_at: i64,
    #[serde(default)]
    pub review_reason: String,
}

impl LearnedIntent {
    pub fn enabled(&self) -> bool {
        self.status != "disabled" && self.status != "stale"
    }

    pub fn context_matches(&self, context: &ResolutionContext, project: &str) -> bool {
        self.enabled()
            && self.conditions.project_fingerprint == project
            && self
                .conditions
                .room
                .as_ref()
                .is_none_or(|wanted| wanted.eq_ignore_ascii_case(&context.room))
            && self
                .conditions
                .person
                .as_ref()
                .is_none_or(|wanted| wanted.eq_ignore_ascii_case(&context.person))
            && self
                .conditions
                .daypart
                .as_ref()
                .is_none_or(|wanted| wanted.eq_ignore_ascii_case(&context.daypart))
    }
}

pub fn normalize_phrase(value: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for character in value.chars().flat_map(char::to_lowercase) {
        if character.is_alphanumeric() || character == '%' || character == '\'' {
            if gap && !out.is_empty() {
                out.push(' ');
            }
            gap = false;
            out.push(character);
        } else {
            gap = true;
        }
    }
    out.trim().to_string()
}

pub fn phrase_similarity(left: &str, right: &str) -> f64 {
    let left = normalize_phrase(left);
    let right = normalize_phrase(right);
    if left == right {
        return 1.0;
    }
    let a = left
        .split_whitespace()
        .collect::<std::collections::BTreeSet<_>>();
    let b = right
        .split_whitespace()
        .collect::<std::collections::BTreeSet<_>>();
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let intersection = a.intersection(&b).count() as f64;
    let union = a.union(&b).count() as f64;
    intersection / union
}

/// A stable, inexpensive fingerprint. The complete calls are compared on every consequential
/// path too; this is an index key, not a cryptographic authorization token.
pub fn fingerprint(value: &Value) -> String {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    let mut hash = 0xcbf29ce484222325_u64;
    for byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

pub fn project_fingerprint(project: &Project) -> String {
    fingerprint(&serde_json::to_value(project).unwrap_or(Value::Null))
}

/// The first release is deliberately one-call and reversible. Core still validates and executes
/// it through the ordinary tool handler; this gate prevents a background reviewer from ever
/// making a lock, deletion, automation, memory write, or stale multi-step plan cacheable.
pub fn safe_calls(calls: &[Value]) -> bool {
    let [call] = calls else { return false };
    let Some(name) = call.get("name").and_then(Value::as_str) else {
        return false;
    };
    let arguments = call.get("arguments").unwrap_or(&Value::Null);
    let command = arguments
        .get("command")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match name {
        "room_command" => matches!(
            command,
            "all_lights_on" | "all_lights_off" | "activate_scene"
        ),
        "device_command" => matches!(command, "on" | "off" | "set_level"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::house::store::Store;
    use serde_json::json;

    #[test]
    fn normalization_preserves_negation_and_numbers() {
        assert_eq!(
            normalize_phrase(" Don't set it to 20%! "),
            "don't set it to 20%"
        );
    }

    #[test]
    fn only_single_reversible_calls_are_cacheable() {
        assert!(safe_calls(&[json!({
            "name": "room_command",
            "arguments": {"room": "Living Room", "command": "activate_scene",
                          "args": {"name": "Movie Time"}}
        })]));
        assert!(!safe_calls(&[json!({
            "name": "device_command",
            "arguments": {"device": "Front Door", "command": "unlock"}
        })]));
        assert!(!safe_calls(&[
            json!({"name": "room_command", "arguments": {"command": "all_lights_on"}}),
            json!({"name": "room_command", "arguments": {"command": "all_lights_off"}}),
        ]));
    }

    fn movie_record() -> ResolutionRecord {
        ResolutionRecord {
            said: "Movie time".into(),
            route: "large".into(),
            context: ResolutionContext {
                room: "Living Room".into(),
                person: "Sam".into(),
                daypart: "evening".into(),
                standalone: true,
            },
            calls: vec![json!({
                "name": "room_command",
                "arguments": {
                    "room": "Living Room", "command": "activate_scene",
                    "args": {"name": "Movie Time"}
                }
            })],
            cacheable: true,
            project_fingerprint: "project-a".into(),
            ..ResolutionRecord::default()
        }
    }

    #[test]
    fn three_independent_resolutions_activate_only_the_exact_context() {
        let store = Store::memory().unwrap();
        for _ in 0..3 {
            let record = store.record_resolution(movie_record()).unwrap();
            store
                .review_resolution(&ResolutionReview {
                    resolution: record.id,
                    cacheable: true,
                    room_sensitive: true,
                    person_sensitive: true,
                    daypart_sensitive: true,
                    reason: "standalone existing scene".into(),
                })
                .unwrap();
        }
        let context = movie_record().context;
        let (hit, _) = store
            .match_learned_intent("movie time!", &context, "project-a")
            .unwrap();
        assert!(hit.is_some());

        let mut other_room = context.clone();
        other_room.room = "Kitchen".into();
        assert!(
            store
                .match_learned_intent("movie time", &other_room, "project-a")
                .unwrap()
                .0
                .is_none()
        );
        assert!(
            store
                .match_learned_intent("movie time", &context, "project-b")
                .unwrap()
                .0
                .is_none()
        );
    }

    #[test]
    fn similar_phrasing_shadows_but_never_executes_without_evidence() {
        let store = Store::memory().unwrap();
        for _ in 0..3 {
            let record = store.record_resolution(movie_record()).unwrap();
            store
                .review_resolution(&ResolutionReview {
                    resolution: record.id,
                    cacheable: true,
                    room_sensitive: true,
                    person_sensitive: true,
                    daypart_sensitive: true,
                    reason: String::new(),
                })
                .unwrap();
        }
        let context = movie_record().context;
        let (hit, shadow) = store
            .match_learned_intent("movie time please", &context, "project-a")
            .unwrap();
        assert!(hit.is_none());
        assert!(shadow.is_some());
    }

    #[test]
    fn retrying_one_review_cannot_manufacture_activation_evidence() {
        let store = Store::memory().unwrap();
        let record = store.record_resolution(movie_record()).unwrap();
        let review = ResolutionReview {
            resolution: record.id,
            cacheable: true,
            room_sensitive: true,
            person_sensitive: true,
            daypart_sensitive: true,
            reason: String::new(),
        };
        assert!(store.review_resolution(&review).unwrap().is_some());
        assert!(store.review_resolution(&review).unwrap().is_none());
        let intents = store.learned_intents().unwrap();
        assert_eq!(intents.len(), 1);
        assert_eq!(intents[0].support, 1);
        assert_eq!(intents[0].status, "shadow");
    }

    #[test]
    fn a_shadow_disagreement_rejects_that_wording_instead_of_guessing() {
        let store = Store::memory().unwrap();
        for _ in 0..3 {
            let record = store.record_resolution(movie_record()).unwrap();
            store
                .review_resolution(&ResolutionReview {
                    resolution: record.id,
                    cacheable: true,
                    room_sensitive: true,
                    person_sensitive: true,
                    daypart_sensitive: true,
                    reason: String::new(),
                })
                .unwrap();
        }
        let context = movie_record().context;
        let candidate = store
            .match_learned_intent("movie time please", &context, "project-a")
            .unwrap()
            .1
            .unwrap()
            .0
            .id;
        let mut disagreement = movie_record();
        disagreement.said = "movie time please".into();
        disagreement.shadow_candidate = Some(candidate);
        disagreement.calls = vec![json!({
            "name": "room_command",
            "arguments": {"room": "Living Room", "command": "all_lights_off"}
        })];
        assert!(store.record_resolution(disagreement).unwrap().reviewed);

        let (hit, shadow) = store
            .match_learned_intent("movie time please", &context, "project-a")
            .unwrap();
        assert!(hit.is_none());
        assert!(shadow.is_none());
    }
}
