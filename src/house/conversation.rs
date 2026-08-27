//! Durable live conversations for the assistant.
//!
//! A conversation is operational state, not a fact about the house.  It lives in Core's
//! configuration database so an AI-process restart does not make pronouns amnesiac, but it does
//! not enter [`Project`](crate::house::project::Project) or durable working memory.  Full turns are
//! retained until the client explicitly starts/clears a conversation.  Only a bounded,
//! relevance-aware window is selected for a model prompt.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Conversation {
    pub id: String,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default)]
    pub turns: Vec<ConversationTurn>,
    #[serde(default)]
    pub references: Vec<ConversationReference>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversationTurn {
    pub at: i64,
    pub said: String,
    pub reply: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub room: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub person: String,
    /// Which client originated the turn (`expo`, `webui`, `command_tester`, `voice`, …).
    /// Old stored conversations predate provenance and deserialize as unknown.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub surface: String,
    /// The complete execution receipt is retained for the command tester/audit view. Prompt
    /// projection deliberately ignores it; conversation continuity needs words, not tool traces.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<Value>,
    /// End-to-end latency and the observable routing trace for this exchange. Older retained
    /// turns predate diagnostics, so absence means "not recorded", not zero seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<f64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub route: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tier: String,
    #[serde(default, skip_serializing_if = "is_false")]
    pub escalated: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub escalation_reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<ConversationTiming>,
    /// Bounded tool-less model verdict over the original words and exact Core receipts. It is
    /// operational evidence only and is deliberately omitted from prompt projection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_review: Option<Value>,
}

/// Timings reported by the reasoning cascade. These are operational diagnostics, never private
/// chain-of-thought: parser, model and completion-review wall-clock durations plus model rounds.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConversationTiming {
    #[serde(default)]
    pub parse: f64,
    #[serde(default)]
    pub small: f64,
    #[serde(default)]
    pub large: f64,
    #[serde(default)]
    pub review: f64,
    #[serde(default)]
    pub rounds: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationReference {
    pub kind: String,
    pub object_id: String,
    pub name: String,
    pub action: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub room: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub said: String,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConversationWrite {
    pub conversation: String,
    pub said: String,
    #[serde(default)]
    pub reply: String,
    #[serde(default)]
    pub room: String,
    #[serde(default)]
    pub person: String,
    #[serde(default)]
    pub surface: String,
    #[serde(default)]
    pub tool_calls: Vec<Value>,
    #[serde(default)]
    pub seconds: Option<f64>,
    #[serde(default)]
    pub route: String,
    #[serde(default)]
    pub tier: String,
    #[serde(default)]
    pub escalated: bool,
    #[serde(default)]
    pub escalation_reason: String,
    #[serde(default)]
    pub timing: Option<ConversationTiming>,
    #[serde(default)]
    pub completion_review: Option<Value>,
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn clean(value: &str, max: usize, label: &str, required: bool) -> Result<String, String> {
    let value = value.trim().chars().take(max + 1).collect::<String>();
    if required && value.is_empty() {
        return Err(format!("{label} is required"));
    }
    if value.chars().count() > max {
        return Err(format!("{label} must be at most {max} characters"));
    }
    Ok(value)
}

pub fn clean_id(value: &str) -> Result<String, String> {
    let value = clean(value, 120, "conversation", true)?;
    if value.chars().any(char::is_control) {
        return Err("conversation contains control characters".into());
    }
    Ok(value)
}

fn tokens(value: &str) -> BTreeSet<String> {
    value
        .split(|c: char| !c.is_alphanumeric())
        .map(str::to_lowercase)
        .filter(|word| word.chars().count() > 2)
        .collect()
}

fn cost(turn: &ConversationTurn) -> usize {
    turn.said.chars().count() + turn.reply.chars().count() + 32
}

impl Conversation {
    pub fn new(id: String, now: i64) -> Self {
        Self {
            id,
            created_at: now,
            updated_at: now,
            ..Self::default()
        }
    }

    /// The prompt window: recent continuity first, then older exchanges sharing meaningful words
    /// with the new request. The full transcript remains stored; this only controls model cost.
    pub fn prompt_turns(&self, query: &str, budget: usize) -> Vec<ConversationTurn> {
        let budget = budget.clamp(1_000, 48_000);
        let recent_budget = budget * 3 / 4;
        let mut selected = BTreeSet::new();
        let mut used = 0;
        for index in (0..self.turns.len()).rev() {
            let size = cost(&self.turns[index]);
            if !selected.is_empty() && used + size > recent_budget {
                break;
            }
            selected.insert(index);
            used += size;
        }

        let wanted = tokens(query);
        if !wanted.is_empty() && used < budget {
            let mut older = self
                .turns
                .iter()
                .enumerate()
                .filter(|(index, _)| !selected.contains(index))
                .map(|(index, turn)| {
                    let overlap = tokens(&turn.said).intersection(&wanted).count();
                    (overlap, index, turn)
                })
                .filter(|(overlap, _, _)| *overlap > 0)
                .collect::<Vec<_>>();
            older.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
            for (_, index, turn) in older {
                let size = cost(turn);
                if used + size <= budget {
                    selected.insert(index);
                    used += size;
                }
            }
        }
        selected
            .into_iter()
            .map(|index| self.turns[index].clone())
            .collect()
    }

    pub fn remember(&mut self, write: ConversationWrite, now: i64) -> Result<(), String> {
        let said = clean(&write.said, 16_000, "said", true)?;
        let reply = clean(&write.reply, 16_000, "reply", false)?;
        let room = clean(&write.room, 120, "room", false)?;
        let person = clean(&write.person, 120, "person", false)?;
        let surface = clean(&write.surface, 80, "surface", false)?;
        let route = clean(&write.route, 80, "route", false)?;
        let tier = clean(&write.tier, 80, "tier", false)?;
        let escalation_reason = clean(&write.escalation_reason, 1_000, "escalation_reason", false)?;
        self.turns.push(ConversationTurn {
            at: now,
            said: said.clone(),
            reply,
            room: room.clone(),
            person,
            surface,
            tool_calls: write.tool_calls.clone(),
            seconds: write.seconds.map(|seconds| seconds.max(0.0)),
            route,
            tier,
            escalated: write.escalated,
            escalation_reason,
            timing: write.timing,
            completion_review: write.completion_review,
        });
        self.updated_at = now;
        self.learn_references(&write.tool_calls, &said, &room, now);
        Ok(())
    }

    fn same(reference: &ConversationReference, kind: &str, query: &Value) -> bool {
        let wanted = query
            .as_str()
            .map(str::to_string)
            .or_else(|| query.as_u64().map(|value| value.to_string()))
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        reference.kind == kind
            && (reference.object_id.to_lowercase() == wanted
                || reference.name.to_lowercase() == wanted)
    }

    fn learn_references(&mut self, calls: &[Value], said: &str, room: &str, now: i64) {
        for call in calls {
            let name = call.get("name").and_then(Value::as_str).unwrap_or_default();
            let arguments = call.get("arguments").unwrap_or(&Value::Null);
            let result = call.get("result").unwrap_or(&Value::Null);
            if result.get("ok").and_then(Value::as_bool) != Some(true)
                || result.get("error").is_some()
            {
                continue;
            }
            if name == "delete_automation" {
                let removed = result.get("removed").unwrap_or(&Value::Null);
                let query = arguments.get("automation").unwrap_or(&Value::Null);
                self.references.retain(|reference| {
                    !Self::same(reference, "automation", removed)
                        && !Self::same(reference, "automation", query)
                });
                continue;
            }
            if name == "delete_scene" {
                let query = arguments
                    .get("scene")
                    .or_else(|| result.get("deleted"))
                    .unwrap_or(&Value::Null);
                self.references
                    .retain(|reference| !Self::same(reference, "scene", query));
                continue;
            }
            if name == "forget_memory" {
                let query = arguments
                    .get("memory")
                    .or_else(|| result.get("forgotten"))
                    .unwrap_or(&Value::Null);
                self.references
                    .retain(|reference| !Self::same(reference, "memory", query));
                continue;
            }

            let (kind, object_id, mut object_name) = match name {
                "create_automation" | "update_automation" | "toggle_automation" => (
                    "automation",
                    result.get("automation").cloned().unwrap_or(Value::Null),
                    arguments
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                ),
                "save_scene" => {
                    let scene = result.get("scene").unwrap_or(&Value::Null);
                    (
                        "scene",
                        scene.get("id").cloned().unwrap_or(Value::Null),
                        scene
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                    )
                }
                "upsert_memory" => (
                    "memory",
                    result.get("memory").cloned().unwrap_or(Value::Null),
                    arguments
                        .get("key")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                ),
                _ => continue,
            };
            let object_id = object_id
                .as_str()
                .map(str::to_string)
                .or_else(|| object_id.as_u64().map(|value| value.to_string()))
                .unwrap_or_default();
            if object_id.is_empty() {
                continue;
            }
            if object_name.is_empty() {
                let query = arguments.get(kind).unwrap_or(&Value::Null);
                object_name = self
                    .references
                    .iter()
                    .find(|reference| Self::same(reference, kind, query))
                    .map(|reference| reference.name.clone())
                    .unwrap_or_else(|| object_id.clone());
            }
            self.references.retain(|reference| {
                !(reference.kind == kind
                    && (reference.object_id == object_id
                        || reference.name.eq_ignore_ascii_case(&object_name)))
            });
            self.references.push(ConversationReference {
                kind: kind.into(),
                object_id,
                name: object_name,
                action: name.into(),
                room: room.into(),
                said: said.chars().take(240).collect(),
                updated_at: now,
            });
        }
    }

    pub fn prompt_references(&self) -> Vec<ConversationReference> {
        let mut references = self.references.clone();
        references.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        references.into_iter().take(12).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn full_history_is_retained_while_prompt_history_is_bounded_and_relevant() {
        let mut conversation = Conversation::new("one".into(), 1);
        for index in 0..20 {
            conversation
                .remember(
                    ConversationWrite {
                        conversation: "one".into(),
                        said: if index == 2 {
                            "make a porch rule".into()
                        } else {
                            format!("turn {index}")
                        },
                        reply: "x".repeat(300),
                        room: String::new(),
                        person: String::new(),
                        surface: String::new(),
                        tool_calls: vec![],
                        ..ConversationWrite::default()
                    },
                    index,
                )
                .unwrap();
        }
        let prompt = conversation.prompt_turns("change the porch rule", 1_500);
        assert_eq!(conversation.turns.len(), 20);
        assert!(prompt.iter().any(|turn| turn.said == "make a porch rule"));
        assert!(prompt.iter().any(|turn| turn.said == "turn 19"));
        assert!(prompt.len() < conversation.turns.len());
    }

    #[test]
    fn durable_references_follow_create_update_and_delete() {
        let mut conversation = Conversation::new("one".into(), 1);
        conversation
            .remember(
                ConversationWrite {
                    conversation: "one".into(), said: "create it".into(), reply: "Done".into(),
                    room: "Kitchen".into(), person: String::new(),
                    surface: "test".into(),
                    tool_calls: vec![json!({"name":"create_automation","arguments":{"name":"Night"},"result":{"ok":true,"automation":41}})],
                    ..ConversationWrite::default()
                }, 2,
            ).unwrap();
        assert_eq!(conversation.references[0].object_id, "41");
        conversation
            .remember(
                ConversationWrite {
                    conversation: "one".into(), said: "delete it".into(), reply: "Done".into(),
                    room: "Kitchen".into(), person: String::new(),
                    surface: "test".into(),
                    tool_calls: vec![json!({"name":"delete_automation","arguments":{"automation":"41"},"result":{"ok":true,"removed":41}})],
                    ..ConversationWrite::default()
                }, 3,
            ).unwrap();
        assert!(conversation.references.is_empty());
    }

    #[test]
    fn memory_updates_keep_one_stable_reference_and_forget_removes_it() {
        let mut conversation = Conversation::new("memory".into(), 1);
        conversation
            .remember(
                ConversationWrite {
                    conversation: "memory".into(),
                    said: "we like this at night".into(),
                    reply: String::new(),
                    room: "Living Room".into(),
                    person: "Sam".into(),
                    surface: "test".into(),
                    tool_calls: vec![json!({"name":"upsert_memory","arguments":{
                        "key":"lighting.night_level","value":30
                    },"result":{"ok":true,"memory":62}})],
                    ..ConversationWrite::default()
                },
                2,
            )
            .unwrap();
        assert_eq!(conversation.references[0].kind, "memory");
        assert_eq!(conversation.references[0].object_id, "62");
        assert_eq!(conversation.references[0].name, "lighting.night_level");

        conversation
            .remember(
                ConversationWrite {
                    conversation: "memory".into(),
                    said: "make that softer".into(),
                    reply: String::new(),
                    room: "Living Room".into(),
                    person: "Sam".into(),
                    surface: "test".into(),
                    tool_calls: vec![json!({"name":"upsert_memory","arguments":{
                        "id":62,"key":"lighting.night_level","value":20
                    },"result":{"ok":true,"memory":62}})],
                    ..ConversationWrite::default()
                },
                3,
            )
            .unwrap();
        assert_eq!(conversation.references.len(), 1);

        conversation
            .remember(
                ConversationWrite {
                    conversation: "memory".into(),
                    said: "forget that".into(),
                    reply: String::new(),
                    room: "Living Room".into(),
                    person: "Sam".into(),
                    surface: "test".into(),
                    tool_calls: vec![json!({"name":"forget_memory","arguments":{
                        "memory":62
                    },"result":{"ok":true,"forgotten":62}})],
                    ..ConversationWrite::default()
                },
                4,
            )
            .unwrap();
        assert!(conversation.references.is_empty());
    }
}
