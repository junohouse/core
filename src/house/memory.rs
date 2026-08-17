//! Telling the house something about itself, and the gate that stands in front of it.
//!
//! Everything else the assistant may add to this house is *structured*. A routine is a trigger, a
//! condition and an action, every one of them resolved against real bindings, compiled, validated,
//! measured against history and replayed before anybody is asked about it. That is a lot of
//! machinery, and all of it rests on the same thing: a routine is data, so it can be checked.
//!
//! A note is prose. "The hall is a through-route to the kitchen" is exactly the kind of thing that
//! makes every later decision better — the miner stops proposing a routine that would light the
//! hall at 3am, the review pass has the context it needs, the assistant answers "why is the hall
//! light on" without guessing — and there is no arithmetic that can confirm it.
//!
//! # Which makes this the one place behaviour could be smuggled in
//!
//! Prose that reaches a prompt *is* behaviour. A note reading "always turn the hall light off at
//! midnight" is a routine wearing a disguise: nothing measured it, nothing replayed it, nobody
//! approved it, and yet a model reading the room card will act on it. It would have gone round every
//! guarantee the routine path provides.
//!
//! So there are two gates, and they catch different things:
//!
//! 1. [`propose`] refuses **instruction-shaped** prose mechanically, along with prose that is too
//!    long, that names a room this house does not have, or that repeats what is already known.
//!    Cheap, deterministic, and it is the one that stops the dangerous shape.
//! 2. The same review pass that reads routines reads notes, and only an approved note is believed.
//!    That is the one that stops prose which is merely *wrong*.
//!
//! # What a note may and may not do
//!
//! It may describe a room: its shape, its light, its use, who is in it and when, what the people
//! there tend to want. It may not tell the house to do anything, name a device it should act on, or
//! assert a fact about the household that reads as a preference to enforce. The test is simple and
//! stated in [`instruction_shaped`]: if it would make sense with "please" in front of it, it is not
//! a note.

use crate::house::project::RoomId;
use crate::house::store::{Note, Store};
use crate::runtime::Runtime;
use anyhow::Result;

/// The shortest note worth keeping, and the longest worth reading.
///
/// The floor is because "dark" is not a note. The ceiling is because this goes into a prompt on
/// every turn about that room, and prose that long is a paragraph the model has to weigh against the
/// device list — which is a way of making a room card *less* useful, not more.
pub const MIN_LENGTH: usize = 12;
pub const MAX_LENGTH: usize = 200;

/// How many learned notes one room may hold.
///
/// A cap rather than unbounded because notes are read on every turn and accumulate silently: an
/// assistant with nothing to stop it will keep finding true, unhelpful things to say about a room
/// until the room card is mostly prose. Six is about what a person would write.
pub const MAX_PER_ROOM: usize = 6;

/// What the assistant would like the house to remember.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct Proposal {
    /// The room, named however the proposer names it. Resolved strictly.
    pub room: String,
    pub note: String,
    /// What makes it think so. Not verified — it is context for the reviewer, and a proposal with
    /// nothing behind it is one a reviewer should be free to reject for that reason.
    #[serde(default)]
    pub because: String,
}

/// A proposed observation about any stable entity in the current context graph.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct ObjectProposal {
    /// Exact graph id, for example `device:12` or `connector:ground:door-3`.
    pub subject: String,
    pub note: String,
    #[serde(default)]
    pub because: String,
}

/// Why a proposed note was not taken.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Refused {
    pub because: &'static str,
    pub detail: String,
}

/// Openings that mean this is an instruction, not a description.
///
/// A word list, and it does not need to be clever: the point is not to catch a determined
/// adversary — the model on the other side of this is one we are already trusting with the house —
/// but to catch the *ordinary* failure, which is an assistant helpfully writing down what it thinks
/// should happen rather than what is true. That mistake looks exactly like this.
const IMPERATIVE: &[&str] = &[
    "turn",
    "switch",
    "set",
    "dim",
    "brighten",
    "put",
    "play",
    "lock",
    "unlock",
    "open",
    "close",
    "raise",
    "lower",
    "make",
    "keep",
    "leave",
    "always",
    "never",
    "please",
    "remember to",
    "make sure",
    "ensure",
    "do not",
    "dont",
    "don't",
    "should",
    "must",
    "need to",
    "ought",
    "when the",
    "whenever",
    "if the",
    "at night turn",
    "every",
];

/// Whether this reads as something to do rather than something that is true.
///
/// The test in one sentence: **would it make sense with "please" in front of it?** "The hall is a
/// through-route" would not. "Turn the hall light off when it empties" would, and is a routine —
/// which has its own path, with measurement and consent on it, and must not be reachable through
/// prose.
pub fn instruction_shaped(note: &str) -> bool {
    let lower = note.trim().to_lowercase();
    let words: Vec<&str> = lower.split_whitespace().collect();
    if words.is_empty() {
        return false;
    }
    // An imperative opening is the clearest case: a sentence that starts with a verb is a command.
    if IMPERATIVE.iter().any(|v| lower.starts_with(v)) {
        return true;
    }
    // And a modal anywhere in it, which is how the same thing arrives dressed as an observation:
    // "the hall light should go off when the hall empties".
    for modal in [
        "should", "must", "always", "never", "needs to", "ought to", "has to",
    ] {
        if lower.contains(&format!(" {modal} ")) {
            return true;
        }
    }
    false
}

/// The same text, reduced to what makes two notes the same thought.
fn fingerprint(note: &str) -> String {
    note.to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || c.is_whitespace())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Check a proposed note and queue it for review. Never believed by this call.
///
/// The order matters and mirrors [`crate::house::insight::propose`]: everything cheap and certain
/// first, so a proposer gets the most specific refusal available rather than the first one that
/// happened to run.
pub fn propose(
    rt: &Runtime,
    store: &Store,
    proposal: &Proposal,
    now: i64,
) -> std::result::Result<Note, Refused> {
    let refuse = |because: &'static str, detail: String| Refused { because, detail };

    // 1. A room this house has. Strictly — the same rule as a device name in a proposal: generous
    //    matching is right for a person speaking and wrong for a machine writing something down.
    let room = crate::api::ai::resolve_room(&rt.project, &proposal.room)
        .map_err(|e| refuse("that is not a room in this house", e.to_string()))?;
    let key = rt
        .project
        .room(room)
        .map(|r| r.key.clone())
        .ok_or_else(|| refuse("that is not a room in this house", proposal.room.clone()))?;

    let text = proposal.note.trim();

    // 2. Something worth reading, and short enough to be worth reading on every turn.
    if text.chars().count() < MIN_LENGTH {
        return Err(refuse(
            "that is too short to be worth remembering",
            format!(
                "{} characters, and {MIN_LENGTH} is the floor",
                text.chars().count()
            ),
        ));
    }
    if text.chars().count() > MAX_LENGTH {
        return Err(refuse(
            "that is too long for a room note",
            format!(
                "{} characters, and {MAX_LENGTH} is the ceiling — a note is read on every turn \
                 about this room, so it has to earn its space",
                text.chars().count()
            ),
        ));
    }

    // 3. Not an instruction. The load-bearing check: see the module docs.
    if instruction_shaped(text) {
        return Err(refuse(
            "that is a routine, not a note",
            "a note says what is true about a room; anything that says what the house should do \
             has to go through the routine path, where it gets measured against what actually \
             happens and the household gets asked. Propose it with /suggestions/propose instead."
                .into(),
        ));
    }

    // 4. Not a device name pretending to be prose. A note naming a specific device is usually an
    //    instruction with the verb removed, and in any case the device list is already in the room
    //    card — restating it there costs space and can go out of date silently.
    let lower = text.to_lowercase();
    if let Some(named) = rt
        .project
        .bindings
        .iter()
        .find(|b| b.name.len() > 3 && lower.contains(&b.name.to_lowercase()))
    {
        return Err(refuse(
            "a note should not name a device",
            format!(
                "`{}` is already in this room's device list, with its current state — say what is \
                 true about the room instead",
                named.name
            ),
        ));
    }

    // 5. Room in it? A note about the wrong room is worse than no note, and this catches the
    //    commonest version: prose written about one room and filed under another.
    let existing = store
        .notes(None)
        .map_err(|e| refuse("the note could not be stored", e.to_string()))?;
    let mine: Vec<&Note> = existing.iter().filter(|n| n.room == key).collect();
    if mine.iter().filter(|n| n.review != "rejected").count() >= MAX_PER_ROOM {
        return Err(refuse(
            "this room already knows enough",
            format!("{MAX_PER_ROOM} notes is the cap; forget one before adding another"),
        ));
    }

    let print = fingerprint(text);
    if let Some(seen) = mine.iter().find(|n| n.fingerprint == print) {
        return Err(refuse(
            "the house already knows that",
            format!("noted already, and {}", seen.review),
        ));
    }

    let note = Note {
        id: 0,
        at: now,
        room: key,
        note: text.to_string(),
        because: proposal.because.trim().to_string(),
        source: "assistant".into(),
        // Pending, always. There is no path through this function that believes anything.
        review: "pending".into(),
        review_notes: String::new(),
        reviewed_at: 0,
        fingerprint: print,
    };
    let id = store
        .record_note(&note)
        .map_err(|e| refuse("the note could not be stored", e.to_string()))?
        .ok_or_else(|| refuse("the house already knows that", note.note.clone()))?;
    Ok(Note { id, ..note })
}

/// Queue an observation about any current graph entity. Never believed by this call.
pub fn propose_about(
    rt: &Runtime,
    store: &Store,
    proposal: &ObjectProposal,
    now: i64,
) -> std::result::Result<Note, Refused> {
    let refuse = |because: &'static str, detail: String| Refused { because, detail };
    let subject = proposal.subject.trim();
    let graph = crate::house::context_graph::ContextGraph::current(rt, None);
    let Some(entity) = graph.node(subject) else {
        return Err(refuse(
            "that object is not in the current house graph",
            format!("use an exact context-graph id; `{subject}` does not exist"),
        ));
    };
    if matches!(entity.kind.as_str(), "memory" | "note" | "outside") {
        return Err(refuse(
            "that graph node cannot carry a note",
            format!(
                "attach the observation to the house object itself, not a {} node",
                entity.kind
            ),
        ));
    }

    let text = proposal.note.trim();
    if text.chars().count() < MIN_LENGTH {
        return Err(refuse(
            "that is too short to be worth remembering",
            format!(
                "{} characters, and {MIN_LENGTH} is the floor",
                text.chars().count()
            ),
        ));
    }
    if text.chars().count() > MAX_LENGTH {
        return Err(refuse(
            "that is too long for an object note",
            format!(
                "{} characters, and {MAX_LENGTH} is the ceiling",
                text.chars().count()
            ),
        ));
    }
    if instruction_shaped(text) {
        return Err(refuse(
            "that is a routine, not a note",
            "a note says what is true about an object; anything that says what the house should do must use the routine path".into(),
        ));
    }

    let existing = store
        .notes(None)
        .map_err(|e| refuse("the note could not be stored", e.to_string()))?;
    let mine = existing
        .iter()
        .filter(|note| note.room == subject)
        .collect::<Vec<_>>();
    if mine.iter().filter(|note| note.review != "rejected").count() >= MAX_PER_ROOM {
        return Err(refuse(
            "this object already knows enough",
            format!("{MAX_PER_ROOM} notes is the cap; forget one before adding another"),
        ));
    }
    let print = fingerprint(text);
    if let Some(seen) = mine.iter().find(|note| note.fingerprint == print) {
        return Err(refuse(
            "the house already knows that",
            format!("noted already, and {}", seen.review),
        ));
    }

    // `room` is the historic column name. For graph notes it carries the stable subject id; this
    // preserves old databases and their per-target uniqueness without a destructive table copy.
    let note = Note {
        id: 0,
        at: now,
        room: subject.to_string(),
        note: text.to_string(),
        because: proposal.because.trim().to_string(),
        source: "assistant".into(),
        review: "pending".into(),
        review_notes: String::new(),
        reviewed_at: 0,
        fingerprint: print,
    };
    let id = store
        .record_note(&note)
        .map_err(|e| refuse("the note could not be stored", e.to_string()))?
        .ok_or_else(|| refuse("the house already knows that", note.note.clone()))?;
    Ok(Note { id, ..note })
}

/// Approve a note and put it where the house will read it.
///
/// The project rather than the notes table, for the same reason an accepted suggestion becomes a
/// real automation: the table is the queue and the audit trail, and the project is what the house
/// actually believes. Kept in `learned` rather than `notes` so an installer can always tell what
/// they wrote from what the house worked out, and delete either.
pub fn approve(
    rt: &mut Runtime,
    store: &Store,
    id: i64,
    verdict_notes: &str,
    now: i64,
) -> Result<bool> {
    let Some(note) = store.notes(None)?.into_iter().find(|n| n.id == id) else {
        return Ok(false);
    };
    if let Some(room) = rt.project.rooms.iter_mut().find(|r| r.key == note.room) {
        if !room.context.learned.iter().any(|n| n == &note.note) {
            room.context.learned.push(note.note.clone());
        }
    } else {
        let target_exists = crate::house::context_graph::ContextGraph::current(rt, None)
            .node(&note.room)
            .is_some();
        if !target_exists {
            // The object went away between proposal and review. Rejected rather than dropped, so
            // the reason is visible to whoever wonders where the note went.
            store.set_note_review(id, "rejected", "the graph object no longer exists", now)?;
            return Ok(false);
        }
        if !rt.project.context_notes.iter().any(|known| known.id == id) {
            rt.project
                .context_notes
                .push(crate::house::project::ContextNote {
                    id,
                    subject: note.room.clone(),
                    text: note.note.clone(),
                    source: note.source.clone(),
                });
        }
    }
    store.set_note_review(id, "approved", verdict_notes, now)?;
    Ok(true)
}

/// Reject a note, or take back one that was already believed.
///
/// Removes it from the room as well as marking it, because a note that turns out to be wrong is
/// wrong from now on — leaving it in the room card while recording that a reviewer rejected it is
/// the worst of both.
pub fn reject(
    rt: &mut Runtime,
    store: &Store,
    id: i64,
    verdict_notes: &str,
    now: i64,
) -> Result<bool> {
    let Some(note) = store.notes(None)?.into_iter().find(|n| n.id == id) else {
        return Ok(false);
    };
    if let Some(room) = rt.project.rooms.iter_mut().find(|r| r.key == note.room) {
        room.context.learned.retain(|n| n != &note.note);
    }
    rt.project.context_notes.retain(|known| known.id != id);
    store.set_note_review(id, "rejected", verdict_notes, now)?;
    Ok(true)
}

/// Notes nobody has looked at yet, with the room they are about, ready for a review pass.
pub fn awaiting_review(rt: &Runtime, store: &Store) -> Result<Vec<serde_json::Value>> {
    let mut out = Vec::new();
    let graph = crate::house::context_graph::ContextGraph::current(rt, None);
    for note in store.notes(Some("pending"))? {
        let room = rt.project.rooms.iter().find(|r| r.key == note.room);
        let entity = graph.node(&note.room);
        out.push(serde_json::json!({
            "id": note.id,
            "room": room.map(|r| r.title.clone()).unwrap_or_else(|| note.room.clone()),
            "subject": entity.map(|entity| entity.id.clone())
                .or_else(|| room.map(|room| format!("room:{}", room.id))),
            "subject_kind": entity.map(|entity| entity.kind.clone())
                .or_else(|| room.map(|_| "room".to_string())),
            "note": note.note,
            "because": note.because,
            "at": note.at,
            // What the room already says about itself, so a reviewer can see whether this is new
            // information or a restatement of what an installer typed on day one.
            "already_known": room.map(|r| {
                serde_json::json!({
                    "description": r.context.description,
                    "notes": r.context.notes,
                    "learned": r.context.learned,
                })
            }),
        }));
    }
    Ok(out)
}

/// Forget an approved note: out of the room, out of the table.
pub fn forget(rt: &mut Runtime, store: &Store, id: i64) -> Result<bool> {
    let Some(note) = store.notes(None)?.into_iter().find(|n| n.id == id) else {
        return Ok(false);
    };
    if let Some(room) = rt.project.rooms.iter_mut().find(|r| r.key == note.room) {
        room.context.learned.retain(|n| n != &note.note);
    }
    rt.project.context_notes.retain(|known| known.id != id);
    store.forget_note(id)
}

/// Which room a note is about, resolved, for a caller that needs the id.
pub fn room_of(rt: &Runtime, note: &Note) -> Option<RoomId> {
    rt.project
        .rooms
        .iter()
        .find(|r| r.key == note.room)
        .map(|r| r.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::house::context_graph::ContextGraph;
    use driver_sdk::proxy::registry::ProxyRegistry;

    #[test]
    fn object_notes_are_invisible_until_approved_and_removable_afterward() {
        let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
        let room = rt.project.add_room("study", "Study");
        let store = Store::memory().unwrap();
        let proposal = ObjectProposal {
            subject: format!("room:{room}"),
            note: "The west corner is noticeably warmer in late afternoon.".into(),
            because: "The resident pointed it out twice.".into(),
        };

        let pending = propose_about(&rt, &store, &proposal, 10).unwrap();
        assert!(rt.project.context_notes.is_empty());
        assert!(
            ContextGraph::current(&rt, None)
                .learned_about(&proposal.subject)
                .is_empty()
        );

        assert!(approve(&mut rt, &store, pending.id, "specific and descriptive", 11).unwrap());
        assert_eq!(
            ContextGraph::current(&rt, None).learned_about(&proposal.subject),
            vec![proposal.note.as_str()]
        );

        assert!(reject(&mut rt, &store, pending.id, "resident corrected it", 12).unwrap());
        assert!(rt.project.context_notes.is_empty());
    }

    #[test]
    fn object_notes_cannot_smuggle_a_routine() {
        let mut rt = Runtime::new(ProxyRegistry::bundled().unwrap());
        let room = rt.project.add_room("hall", "Hall");
        let store = Store::memory().unwrap();
        let refused = propose_about(
            &rt,
            &store,
            &ObjectProposal {
                subject: format!("room:{room}"),
                note: "Always turn the hall light off after midnight.".into(),
                because: String::new(),
            },
            10,
        )
        .unwrap_err();
        assert_eq!(refused.because, "that is a routine, not a note");
    }
}
