//! Durable facts and preferences the assistant learned from the household.
//!
//! These records live in [`Project`](crate::house::project::Project), not in the AI process and
//! not in browser storage.  That makes one correction part of the house backup and keeps every
//! interface on the same truth.  Conversation excerpts are evidence for a record; they are never
//! prompt history and are only returned by the explicit memory API.

use crate::driver::DeviceId;
use crate::house::project::{Project, RoomId};
use crate::house::scene::SceneId;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub type MemoryId = u32;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum MemorySubject {
    House,
    Room(RoomId),
    Device(DeviceId),
    Scene(SceneId),
    Person(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryScope {
    Household,
    Person,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    Fact,
    Preference,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MemorySource {
    Explicit,
    Inferred,
    Manual,
}

fn manual_source() -> MemorySource {
    MemorySource::Manual
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryApplicability {
    /// Core tool name, such as `room_command`. Empty means any tool.
    #[serde(default)]
    pub tool: String,
    /// Optional command inside that tool, such as `all_lights_on`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Optional argument/state field the preference changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// Empty means every daypart.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dayparts: Vec<String>,
    /// Optional local [start, end) clock window. A start after end wraps midnight.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub time_range: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvidenceRole {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvidenceMessage {
    pub role: EvidenceRole,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryEvidence {
    pub at: i64,
    #[serde(default)]
    pub surface: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub room: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// At most six preceding exchanges plus the correction. Tool calls/results never enter here.
    #[serde(default)]
    pub messages: Vec<EvidenceMessage>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkingMemory {
    pub id: MemoryId,
    pub scope: MemoryScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    pub subject: MemorySubject,
    pub kind: MemoryKind,
    pub key: String,
    pub value: Value,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub applies_to: Vec<MemoryApplicability>,
    #[serde(default = "manual_source")]
    pub source: MemorySource,
    pub created_at: i64,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub evidence: Vec<MemoryEvidence>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryWrite {
    #[serde(default)]
    pub id: Option<MemoryId>,
    pub scope: MemoryScope,
    #[serde(default)]
    pub person: Option<String>,
    pub subject: MemorySubject,
    pub kind: MemoryKind,
    pub key: String,
    pub value: Value,
    pub summary: String,
    #[serde(default)]
    pub applies_to: Vec<MemoryApplicability>,
    #[serde(default = "manual_source")]
    pub source: MemorySource,
}

fn clean_token(value: &str, max: usize, label: &str) -> Result<String, String> {
    let clean = value.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() {
        return Err(format!("{label} is required"));
    }
    if clean.chars().count() > max {
        return Err(format!("{label} must be at most {max} characters"));
    }
    Ok(clean)
}

pub fn normal_key(value: &str) -> Result<String, String> {
    let key = clean_token(value, 64, "key")?
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '.' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect::<String>()
        .split('_')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("_");
    if key.is_empty() {
        Err("key is required".into())
    } else {
        Ok(key)
    }
}

fn clean_person(person: Option<String>, scope: MemoryScope) -> Result<Option<String>, String> {
    match (scope, person) {
        (MemoryScope::Household, _) => Ok(None),
        (MemoryScope::Person, Some(person)) => Ok(Some(clean_token(&person, 80, "person")?)),
        (MemoryScope::Person, None) => Err("a personal memory needs a person".into()),
    }
}

fn valid_subject(project: &Project, subject: &MemorySubject) -> bool {
    match subject {
        MemorySubject::House => true,
        MemorySubject::Room(id) => project.room(*id).is_some(),
        MemorySubject::Device(id) => project.device(*id).is_some(),
        MemorySubject::Scene(id) => project.scene(*id).is_some(),
        MemorySubject::Person(name) => !name.trim().is_empty() && name.chars().count() <= 80,
    }
}

fn parse_clock(value: &str) -> Option<u16> {
    let (hour, minute) = value.split_once(':')?;
    if hour.len() != 2 || minute.len() != 2 {
        return None;
    }
    let hour = hour.parse::<u16>().ok()?;
    let minute = minute.parse::<u16>().ok()?;
    (hour < 24 && minute < 60).then_some(hour * 60 + minute)
}

fn clean_evidence(mut evidence: MemoryEvidence) -> MemoryEvidence {
    evidence.surface = evidence.surface.trim().chars().take(40).collect();
    evidence.person = evidence.person.and_then(|p| {
        let p = p.trim().chars().take(80).collect::<String>();
        (!p.is_empty()).then_some(p)
    });
    evidence.room = evidence.room.and_then(|r| {
        let r = r.trim().chars().take(80).collect::<String>();
        (!r.is_empty()).then_some(r)
    });
    evidence.session_id = evidence.session_id.and_then(|s| {
        let s = s.trim().chars().take(120).collect::<String>();
        (!s.is_empty()).then_some(s)
    });
    // Six preceding user utterances plus the correcting line. Assistant output and tool traffic
    // are not evidence: they can contain generated text or sensitive device responses.
    evidence.messages = evidence
        .messages
        .into_iter()
        .filter(|message| message.role == EvidenceRole::User)
        .rev()
        .take(7)
        .collect::<Vec<_>>();
    evidence.messages.reverse();
    for message in &mut evidence.messages {
        message.content = message.content.trim().chars().take(1_000).collect();
    }
    evidence
        .messages
        .retain(|message| !message.content.is_empty());
    evidence
}

fn contains_executable_plan(value: &Value) -> bool {
    match value {
        Value::Object(object) => {
            let has_calls = object
                .get("calls")
                .and_then(Value::as_array)
                .is_some_and(|calls| {
                    calls.iter().any(|call| {
                        call.as_object().is_some_and(|call| {
                            call.get("name").and_then(Value::as_str).is_some()
                                && call.get("arguments").and_then(Value::as_object).is_some()
                        })
                    })
                });
            has_calls || object.values().any(contains_executable_plan)
        }
        Value::Array(values) => values.iter().any(contains_executable_plan),
        _ => false,
    }
}

fn is_executable_memory(memory: &WorkingMemory) -> bool {
    memory.key.starts_with("intent.") || contains_executable_plan(&memory.value)
}

impl Project {
    /// Add or replace one active memory. Identity is semantic rather than textual: the same
    /// scoped subject/kind/key is one belief, and a correction revises it in place.
    pub fn upsert_memory(
        &mut self,
        mut write: MemoryWrite,
        evidence: Option<MemoryEvidence>,
        now: i64,
    ) -> Result<MemoryId, String> {
        write.person = clean_person(write.person, write.scope)?;
        write.key = normal_key(&write.key)?;
        if write.key.starts_with("intent.") || contains_executable_plan(&write.value) {
            return Err(
                "memory stores short facts and preferences, not commands or executable plans"
                    .into(),
            );
        }
        write.summary = clean_token(&write.summary, 240, "summary")?;
        if serde_json::to_vec(&write.value)
            .map_err(|e| e.to_string())?
            .len()
            > 4_096
        {
            return Err("value must be at most 4096 bytes".into());
        }
        if !valid_subject(self, &write.subject) {
            return Err("memory subject does not exist".into());
        }
        if write.applies_to.len() > 16 {
            return Err("a memory can apply to at most 16 command shapes".into());
        }
        for applies in &mut write.applies_to {
            applies.tool = applies.tool.trim().chars().take(80).collect();
            applies.command = applies.command.take().and_then(|v| {
                let v = v.trim().chars().take(80).collect::<String>();
                (!v.is_empty()).then_some(v)
            });
            applies.field = applies.field.take().and_then(|v| {
                let v = v.trim().chars().take(80).collect::<String>();
                (!v.is_empty()).then_some(v)
            });
            applies.dayparts = applies
                .dayparts
                .iter()
                .map(|v| v.trim().to_lowercase())
                .filter(|v| matches!(v.as_str(), "morning" | "day" | "evening" | "night"))
                .collect();
            applies.dayparts.sort();
            applies.dayparts.dedup();
            if !applies.time_range.is_empty() {
                if applies.time_range.len() != 2 {
                    return Err("time_range must contain local start and end times".into());
                }
                let start = parse_clock(applies.time_range[0].trim())
                    .ok_or_else(|| "time_range start must be HH:MM".to_string())?;
                let end = parse_clock(applies.time_range[1].trim())
                    .ok_or_else(|| "time_range end must be HH:MM".to_string())?;
                if start == end {
                    return Err("time_range start and end must differ".into());
                }
                applies.time_range = vec![
                    format!("{:02}:{:02}", start / 60, start % 60),
                    format!("{:02}:{:02}", end / 60, end % 60),
                ];
            }
        }

        let existing = self.memories.iter().position(|memory| {
            write.id == Some(memory.id)
                || (memory.scope == write.scope
                    && memory.person.as_deref().map(str::to_lowercase)
                        == write.person.as_deref().map(str::to_lowercase)
                    && memory.subject == write.subject
                    && memory.kind == write.kind
                    && memory.key == write.key)
        });
        let evidence = evidence
            .map(clean_evidence)
            .filter(|e| !e.messages.is_empty());
        if let Some(index) = existing {
            let memory = &mut self.memories[index];
            memory.scope = write.scope;
            memory.person = write.person;
            memory.subject = write.subject;
            memory.kind = write.kind;
            memory.key = write.key;
            memory.value = write.value;
            memory.summary = write.summary;
            memory.applies_to = write.applies_to;
            memory.source = write.source;
            memory.updated_at = now;
            if let Some(evidence) = evidence {
                memory.evidence.push(evidence);
            }
            return Ok(memory.id);
        }

        let id = self.next_memory_id();
        self.memories.push(WorkingMemory {
            id,
            scope: write.scope,
            person: write.person,
            subject: write.subject,
            kind: write.kind,
            key: write.key,
            value: write.value,
            summary: write.summary,
            applies_to: write.applies_to,
            source: write.source,
            created_at: now,
            updated_at: now,
            evidence: evidence.into_iter().collect(),
        });
        Ok(id)
    }

    pub fn forget_memory(&mut self, id: MemoryId) -> bool {
        let before = self.memories.len();
        self.memories.retain(|memory| memory.id != id);
        self.memories.len() != before
    }

    /// Remove action-plan records produced by AI versions that treated a contextual turn as a
    /// reusable command. Import and startup restoration both pass through this migration.
    pub fn discard_executable_memories(&mut self) -> usize {
        let before = self.memories.len();
        self.memories.retain(|memory| !is_executable_memory(memory));
        before - self.memories.len()
    }

    /// Household defaults with any matching personal belief replaced for this person.
    pub fn active_memories<'a>(&'a self, person: Option<&str>) -> Vec<&'a WorkingMemory> {
        let person = person.map(str::trim).filter(|p| !p.is_empty());
        let mut active: Vec<&WorkingMemory> = self
            .memories
            .iter()
            .filter(|memory| match memory.scope {
                MemoryScope::Household => true,
                MemoryScope::Person => person.is_some_and(|p| {
                    memory
                        .person
                        .as_deref()
                        .is_some_and(|owner| owner.eq_ignore_ascii_case(p))
                }),
            })
            .collect();
        if person.is_some() {
            active.retain(|memory| {
                memory.scope == MemoryScope::Person
                    || !self.memories.iter().any(|candidate| {
                        candidate.scope == MemoryScope::Person
                            && candidate.person.as_deref().is_some_and(|owner| {
                                person.is_some_and(|p| owner.eq_ignore_ascii_case(p))
                            })
                            && candidate.subject == memory.subject
                            && candidate.kind == memory.kind
                            && candidate.key == memory.key
                    })
            });
        }
        active.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        active
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn write(scope: MemoryScope, person: Option<&str>, key: &str, summary: &str) -> MemoryWrite {
        MemoryWrite {
            id: None,
            scope,
            person: person.map(str::to_string),
            subject: MemorySubject::House,
            kind: MemoryKind::Preference,
            key: key.into(),
            value: json!(20),
            summary: summary.into(),
            applies_to: vec![MemoryApplicability {
                tool: "room_command".into(),
                command: Some("all_lights_on".into()),
                field: Some("level".into()),
                dayparts: vec!["night".into()],
                time_range: vec![],
            }],
            source: MemorySource::Explicit,
        }
    }

    #[test]
    fn an_old_project_loads_with_no_memory() {
        let mut value = serde_json::to_value(Project::default()).unwrap();
        value.as_object_mut().unwrap().remove("memories");
        let project: Project = serde_json::from_value(value).unwrap();
        assert!(project.memories.is_empty());
    }

    #[test]
    fn exact_local_time_applicability_is_normalized_and_invalid_windows_are_refused() {
        let mut project = Project::default();
        let mut timed = write(
            MemoryScope::Person,
            Some("Sam"),
            "scene.after_nine",
            "Sam prefers the scene after nine",
        );
        timed.applies_to[0].time_range = vec!["21:00".into(), "05:00".into()];
        let id = project.upsert_memory(timed, None, 1).unwrap();
        assert_eq!(
            project.memories[0].applies_to[0].time_range,
            vec!["21:00", "05:00"]
        );

        let mut invalid = write(
            MemoryScope::Household,
            None,
            "scene.bad_window",
            "Bad clock window",
        );
        invalid.applies_to[0].time_range = vec!["9 PM".into(), "05:00".into()];
        assert_eq!(
            project.upsert_memory(invalid, None, 2).unwrap_err(),
            "time_range start must be HH:MM"
        );
        assert_eq!(project.memories.len(), 1);
        assert_eq!(project.memories[0].id, id);
    }

    #[test]
    fn the_same_semantic_memory_is_revised_with_audit_intact() {
        let mut project = Project::default();
        let evidence = MemoryEvidence {
            at: 1,
            surface: "ui".into(),
            person: None,
            room: None,
            session_id: Some("turn".into()),
            messages: vec![EvidenceMessage {
                role: EvidenceRole::User,
                content: "too bright".into(),
            }],
        };
        let id = project
            .upsert_memory(
                write(
                    MemoryScope::Household,
                    None,
                    "lighting night level",
                    "Use 20% at night",
                ),
                Some(evidence.clone()),
                1,
            )
            .unwrap();
        let mut revision = write(
            MemoryScope::Household,
            None,
            "lighting night level",
            "Use 10% at night",
        );
        revision.value = json!(10);
        revision.source = MemorySource::Inferred;
        assert_eq!(
            project.upsert_memory(revision, Some(evidence), 2).unwrap(),
            id
        );
        assert_eq!(project.memories.len(), 1);
        assert_eq!(project.memories[0].value, json!(10));
        assert_eq!(project.memories[0].evidence.len(), 2);
        assert_eq!(project.memories[0].source, MemorySource::Inferred);
    }

    #[test]
    fn executable_plans_are_not_memories_and_legacy_plans_are_discarded() {
        let mut project = Project::default();
        let mut intent = write(
            MemoryScope::Household,
            None,
            "intent.deadbeef",
            "Replay a command",
        );
        assert_eq!(
            project.upsert_memory(intent.clone(), None, 1).unwrap_err(),
            "memory stores short facts and preferences, not commands or executable plans"
        );
        intent.key = "lighting.context".into();
        intent.value = json!({"plan": {"calls": [{
            "name": "room_command", "arguments": {
                "room": "Kitchen", "command": "all_lights_off"
            }
        }]}});
        assert!(project.upsert_memory(intent, None, 1).is_err());

        let good = write(
            MemoryScope::Household,
            None,
            "lighting.night_level",
            "Prefer 20 percent warm light at night",
        );
        project.upsert_memory(good, None, 1).unwrap();
        project.memories.push(WorkingMemory {
            id: 99,
            scope: MemoryScope::Household,
            person: None,
            subject: MemorySubject::House,
            kind: MemoryKind::Preference,
            key: "intent.legacy".into(),
            value: json!({"calls": [{"name": "room_command", "arguments": {}}]}),
            summary: "Legacy plan".into(),
            applies_to: vec![],
            source: MemorySource::Inferred,
            created_at: 1,
            updated_at: 1,
            evidence: vec![],
        });
        assert_eq!(project.discard_executable_memories(), 1);
        assert_eq!(project.memories.len(), 1);
        assert_eq!(project.memories[0].key, "lighting.night_level");
    }

    #[test]
    fn personal_memory_replaces_the_household_default_for_that_person() {
        let mut project = Project::default();
        project
            .upsert_memory(
                write(
                    MemoryScope::Household,
                    None,
                    "lighting.level",
                    "House uses 40%",
                ),
                None,
                20,
            )
            .unwrap();
        let mut personal = write(
            MemoryScope::Person,
            Some("Juno"),
            "lighting.level",
            "Juno uses 15%",
        );
        personal.value = json!(15);
        project.upsert_memory(personal, None, 10).unwrap();
        let active = project.active_memories(Some("juno"));
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].scope, MemoryScope::Person);
        assert_eq!(
            project.active_memories(Some("somebody else"))[0].scope,
            MemoryScope::Household
        );
    }

    #[test]
    fn forgetting_a_memory_forgets_its_evidence_too() {
        let mut project = Project::default();
        let id = project
            .upsert_memory(
                write(MemoryScope::Household, None, "x", "Remember x"),
                None,
                1,
            )
            .unwrap();
        assert!(project.forget_memory(id));
        assert!(project.memories.is_empty());
    }

    #[test]
    fn audit_evidence_keeps_only_the_correction_and_six_prior_user_utterances() {
        let mut project = Project::default();
        let mut messages = Vec::new();
        for n in 0..9 {
            messages.push(EvidenceMessage {
                role: EvidenceRole::User,
                content: format!("user {n}"),
            });
            messages.push(EvidenceMessage {
                role: EvidenceRole::Assistant,
                content: format!("assistant {n}"),
            });
        }
        project
            .upsert_memory(
                write(MemoryScope::Household, None, "bounded", "Bounded evidence"),
                Some(MemoryEvidence {
                    at: 1,
                    surface: "ui".into(),
                    person: None,
                    room: None,
                    session_id: None,
                    messages,
                }),
                1,
            )
            .unwrap();

        let kept = &project.memories[0].evidence[0].messages;
        assert_eq!(kept.len(), 7);
        assert!(
            kept.iter()
                .all(|message| message.role == EvidenceRole::User)
        );
        assert_eq!(kept.first().unwrap().content, "user 2");
        assert_eq!(kept.last().unwrap().content, "user 8");
    }
}
